use futures_util::FutureExt;
use reqwest::{Client, Method};
use serde_json::{Value, json};
use sn_core::{config::AppConfig, new_id};
use sn_server::{AppState, app};
use sqlx::PgPool;
use std::{net::SocketAddr, panic::AssertUnwindSafe};

pub struct Fixture {
    pub state: AppState,
    pub client: Client,
    pub url: String,
}
impl Fixture {
    pub async fn call(&self, method: &str, path: &str, token: &str, body: Value) -> (u16, Value) {
        let mut request = self.client.request(
            Method::from_bytes(method.as_bytes()).unwrap(),
            format!("{}{path}", self.url),
        );
        if !token.is_empty() {
            request = request.bearer_auth(token)
        }
        if !body.is_null() {
            request = request.json(&body)
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.bytes().await.unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()))
        };
        (status, value)
    }
    pub async fn expect(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Value,
        status: u16,
    ) -> Value {
        let (actual, value) = self.call(method, path, token, body).await;
        assert_eq!(actual, status, "{method} {path}: {value}");
        value
    }
    pub fn admin_input() -> Value {
        json!({"username":"root-admin","email":"Admin@example.test","password":"AdminPass128"})
    }
    pub async fn bootstrap(&self) -> String {
        self.expect(
            "POST",
            "/setup/complete",
            "",
            json!({"storage":{"service":"local"},"admin":Self::admin_input()}),
            200,
        )
        .await;
        self.login("root-admin", "AdminPass128", true).await["accessToken"]
            .as_str()
            .unwrap()
            .into()
    }
    pub async fn login(&self, identifier: &str, password: &str, admin: bool) -> Value {
        self.expect(
            "POST",
            if admin {
                "/auth/admin/login"
            } else {
                "/auth/login"
            },
            "",
            json!({"identifier":identifier,"password":password}),
            200,
        )
        .await
    }
    pub async fn signup(&self, name: &str) -> Value {
        self.expect("POST","/auth/register","",json!({"username":name,"email":format!("{name}@example.test"),"password":"MemberPass128"}),200).await
    }
}

pub async fn isolated(test: impl AsyncFnOnce(&Fixture)) {
    isolated_with_origin(None, test).await;
}
pub async fn isolated_with_origin(origin: Option<SocketAddr>, test: impl AsyncFnOnce(&Fixture)) {
    isolated_configured(origin, |_| {}, test).await
}
pub async fn isolated_configured(
    origin: Option<SocketAddr>,
    configure: impl FnOnce(&mut AppConfig),
    test: impl AsyncFnOnce(&Fixture),
) {
    let mut config = AppConfig::from_env().unwrap();
    config.bifrost_releases_feed_url.clear();
    let storage_root = tempfile::tempdir().unwrap();
    config.local_storage_path = storage_root.path().join("uploads");
    std::fs::create_dir_all(&config.local_storage_path).unwrap();
    config.wallpaper_application_storage_path = storage_root.path().join("wallpaper-runtime");
    config.cleanup_enabled = false;
    let base = PgPool::connect(&config.database_url)
        .await
        .expect("连接本地测试 PostgreSQL");
    let schema = format!("sn_test_{}", new_id().simple());
    // 每个连接仅使用本次测试创建的 schema。
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&base)
        .await
        .unwrap();
    let mut url = reqwest::Url::parse(&config.database_url).unwrap();
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    config.database_url = url.into();
    config.redis_prefix = format!("{schema}:");
    let redis_url = config.redis_url.clone();
    config.env = "development".into();
    config.smtp_host = None;
    config.auto_migrate = true;
    config.lazy_connect = false;
    config.rate_limit_per_minute = 10_000.try_into().unwrap();
    config.refresh_device_limit = 3.try_into().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    config.comfyui_callback_url = url.clone();
    config.oauth_callback_base_url = Some(url.parse().unwrap());
    configure(&mut config);
    let mut state = AppState::new(config).unwrap();
    if let Some(address) = origin {
        state.public_network =
            sn_server::modules::tabs::outbound::PublicNetwork::loopback_fixture(address);
    }

    let result = AssertUnwindSafe(async {
        state.initialize().await.unwrap();
        let service = app(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        let fixture = Fixture {
            state: state.clone(),
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(12))
                .build()
                .unwrap(),
            url,
        };
        let outcome = AssertUnwindSafe(test(&fixture)).catch_unwind().await;
        server.abort();
        let _ = server.await;
        if let Err(e) = outcome {
            std::panic::resume_unwind(e)
        }
    })
    .catch_unwind()
    .await;
    state.drain().await;
    state.db.pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&base)
        .await
        .unwrap();
    let pool = deadpool_redis::Config::from_url(redis_url)
        .create_pool(Some(deadpool_redis::Runtime::Tokio1))
        .unwrap();
    let mut conn = pool.get().await.unwrap();
    let mut cursor = 0u64;
    loop {
        let (next, keys): (u64, Vec<String>) = deadpool_redis::redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(format!("{schema}:*"))
            .arg("COUNT")
            .arg(100)
            .query_async(&mut conn)
            .await
            .unwrap();
        if !keys.is_empty() {
            deadpool_redis::redis::cmd("DEL")
                .arg(keys)
                .query_async::<i64>(&mut conn)
                .await
                .unwrap();
        }
        cursor = next;
        if cursor == 0 {
            break;
        }
    }
    if let Err(error) = result {
        std::panic::resume_unwind(error)
    }
}
