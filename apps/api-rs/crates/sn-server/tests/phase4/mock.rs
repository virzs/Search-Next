//! 启动独立回环端口及测试网关，每个用例有自己的密钥池和调用记录。
use super::support::{Fixture, isolated_configured};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
pub const RELAY_KEY: &str = "comfy-fixture";
pub const MANAGEMENT: &str = "bifrost-test-management";
#[derive(Default)]
pub struct Seen {
    pub jobs: Mutex<Vec<Value>>,
    pub search: AtomicUsize,
}
pub struct Upstream {
    pub base: String,
    addr: std::net::SocketAddr,
    pub seen: Arc<Seen>,
    child: Child,
    server: tokio::task::JoinHandle<()>,
}
impl Upstream {
    pub async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("origin");
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../admin/tests/mock-bifrost.mjs");
        let mut child = Command::new("node")
            .arg(script)
            .arg(&ready)
            .env("BIFROST_MANAGEMENT_KEY", MANAGEMENT)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let base = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Ok(origin) = std::fs::read_to_string(&ready)
                    && !origin.is_empty()
                {
                    break origin;
                }
                assert!(child.try_wait().unwrap().is_none());
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Seen::default());
        let app = Router::new()
            .route("/relay/comfyui/{kind}", post(comfy))
            .route("/search", get(search))
            .with_state(seen.clone());
        let server = tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        Self {
            addr,
            base,
            child,
            seen,
            server,
        }
    }
    pub fn url(&self, p: &str) -> String {
        format!("http://{}{p}", self.addr)
    }
    pub async fn run(&self, test: impl AsyncFnOnce(&Fixture)) {
        isolated_configured(
            Some(self.addr),
            |c| {
                c.ai_secret_key = Some("fixture-aes".into());
                c.bifrost_base_url = self.base.clone();
                c.bifrost_releases_feed_url = format!("{}/releases.atom", self.base);
                c.bifrost_management_key = Some(MANAGEMENT.into());
                c.comfyui_relay_url = self.url("");
                c.comfyui_relay_secret = Some(RELAY_KEY.into());
            },
            test,
        )
        .await
    }
    pub async fn calls(&self) -> Vec<Value> {
        let v: reqwest::Response = reqwest::Client::new()
            .get(format!("{}/__test", self.base))
            .bearer_auth(MANAGEMENT)
            .send()
            .await
            .unwrap();
        v.json::<Value>().await.unwrap()["calls"]
            .as_array()
            .unwrap()
            .clone()
    }
}
impl Drop for Upstream {
    fn drop(&mut self) {
        self.server.abort();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
async fn comfy(
    State(seen): State<Arc<Seen>>,
    Path(kind): Path<String>,
    headers: HeaderMap,
    Json(mut body): Json<Value>,
) -> Response {
    if headers.get("x-relay-secret").and_then(|v| v.to_str().ok()) != Some(RELAY_KEY) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    body["kind"] = json!(kind);
    seen.jobs.lock().unwrap().push(body.clone());
    if body["params"]["prompt"] == "fail" {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    (StatusCode::ACCEPTED, Json(json!({"accepted":true}))).into_response()
}
async fn search(
    State(seen): State<Arc<Seen>>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    seen.search.fetch_add(1, Ordering::SeqCst);
    Json(
        json!({"results":[{"title":q["q"],"url":"https://example.test/source","snippet":"mock evidence"}]}),
    )
}
