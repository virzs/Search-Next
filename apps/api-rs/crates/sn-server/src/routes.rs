//! 提供存活、就绪和系统元信息端点，汇总业务模块的 OpenAPI，并为直接访问及代理访问提供 Swagger UI。

use std::{
    future::Future,
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sn_core::{
    error::{ApiResponse, AppError, ErrorBody, request_id},
    new_id,
};
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

use crate::AppState;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 进程存活信息，附带请求标识、服务器时间和一个 UUIDv7 样例。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Health {
    status: &'static str,
    engine: &'static str,
    version: &'static str,
    timestamp: DateTime<Utc>,
    request_id: String,
    sample_uuid_v7: Uuid,
}

/// 返回进程存活信息，探针不依赖 PostgreSQL 或 Redis 就绪。
#[utoipa::path(get, path = "/health", responses((status = 200, body = Health)))]
async fn health() -> ApiResponse<Health> {
    Json(Health {
        status: "ok",
        engine: "rust",
        version: VERSION,
        timestamp: Utc::now(),
        request_id: request_id(),
        sample_uuid_v7: new_id(),
    })
}

/// 单项依赖的探测结果，记录耗时并可附加失败原因。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Check {
    ok: bool,
    latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// 保留 PostgreSQL 和 Redis 各自的结果，便于定位未就绪的依赖。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Checks {
    postgres: Check,
    redis: Check,
}

/// 依赖就绪报告，任一必要检查失败时对应 HTTP 503。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Readiness {
    status: &'static str,
    checks: Checks,
}

/// 为一次异步依赖检查计时并施加超时，保留可展示的诊断信息。
async fn check(probe: impl Future<Output = anyhow::Result<()>>) -> Check {
    let start = Instant::now();
    let message = match tokio::time::timeout(Duration::from_secs(3), probe).await {
        Ok(result) => result.err().map(|e| format!("{e:#}")),
        Err(_) => Some("连接探测超过 3 秒".into()),
    };
    Check {
        ok: message.is_none(),
        latency_ms: start.elapsed().as_millis() as u64,
        message,
    }
}

/// 并发探测数据库初始化状态和 Redis，全部成功后返回就绪。
#[utoipa::path(get, path = "/health/ready", responses((status = 200, body = Readiness), (status = 503, body = Readiness)))]
async fn ready(State(state): State<AppState>) -> (StatusCode, Json<Readiness>) {
    let (postgres, redis) = tokio::join!(check(state.db.ping()), check(state.cache.ping()));
    let (code, status) = if postgres.ok && redis.ok {
        (StatusCode::OK, "ready")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "notReady")
    };
    (
        code,
        Json(Readiness {
            status,
            checks: Checks { postgres, redis },
        }),
    )
}

/// 服务技术栈、启用模块及初始化状态，供管理端识别目标后端。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Meta {
    engine: &'static str,
    framework: &'static str,
    database: &'static str,
    id_strategy: &'static str,
    version: &'static str,
    env: String,
    setup_initialized: bool,
    modules: Vec<&'static str>,
}

/// 报告已启用的模块、运行环境及站点初始化状态。
#[utoipa::path(get, path = "/system/meta", responses((status = 200, body = Meta)))]
async fn meta(State(state): State<AppState>) -> Result<ApiResponse<Meta>, AppError> {
    Ok(Json(Meta {
        engine: "rust",
        framework: "axum",
        database: "postgresql",
        id_strategy: "uuidv7",
        version: VERSION,
        env: state.config.env.clone(),
        setup_initialized: crate::modules::setup::initialized(&state.db.pool)
            .await
            .unwrap_or(state.config.setup_initialized),
        modules: vec![
            "global",
            "health",
            "setup",
            "auth",
            "oauth",
            "users",
            "rbac",
            "resource",
            "ai.providers",
            "ai.models",
            "ai.user",
            "ai.balances",
            "ai.presets",
            "ai.logs",
            "ai.bifrost",
            "ai.playground",
            "ai.comfyui",
            "ai.search",
            "tabs.website",
            "tabs.app",
            "tabs.desktop",
            "tabs.search-engine",
            "search-provider",
            "tabs.user-data",
            "project",
            "legal",
            "notices",
            "message",
            "versions",
            "releases",
            "email",
        ],
    }))
}

/// 全局端点的 OpenAPI 声明，业务模块的操作由路由装配阶段合并。
#[derive(OpenApi)]
#[openapi(
    info(title = "Search Next Rust API"),
    paths(health, ready, meta, schema, swagger),
    components(schemas(ErrorBody, sn_storage::StorageKind))
)]
struct ApiDoc;

/// 提供合并后的 OpenAPI 文档，供 Swagger UI 和管理端读取。
#[utoipa::path(get, path = "/openapi.json", responses((status = 200, description = "OpenAPI JSON")))]
async fn schema(
    axum::Extension(doc): axum::Extension<std::sync::Arc<utoipa::openapi::OpenApi>>,
) -> Json<utoipa::openapi::OpenApi> {
    Json((*doc).clone())
}

// SwaggerUi serves these routes and their bundled assets.
/// 挂载文档界面，使用相对地址定位规范以兼容反向代理前缀。
#[utoipa::path(get, path = "/doc", responses((status = 303, description = "Swagger UI at /doc/")))]
pub fn swagger() -> Router {
    use utoipa_swagger_ui::{Config, SwaggerUi};
    SwaggerUi::new("/doc")
        .config(Config::from("../openapi.json"))
        .into()
}

/// 权限同步与公开文档共用全量路由，历史管理接口移至公开基础端点时也能正确清理。
pub(crate) fn document_with_globals(spec: utoipa::openapi::OpenApi) -> utoipa::openapi::OpenApi {
    let mut doc = ApiDoc::openapi();
    doc.merge(spec);
    doc
}

/// 合并业务路由与 OpenAPI，并为未匹配路径和方法提供统一错误响应。
pub fn api() -> Router<AppState> {
    use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
    let (domains, spec) = crate::modules::router().split_for_parts();
    let mut doc = document_with_globals(spec);
    doc.servers = Some(vec![utoipa::openapi::Server::new(".")]);
    let error = utoipa::openapi::ResponseBuilder::new()
        .description("错误详情与请求 ID")
        .content(
            "application/json",
            utoipa::openapi::Content::new(Some(utoipa::openapi::Ref::from_schema_name(
                "ErrorBody",
            ))),
        )
        .build();
    for path in doc.paths.paths.values_mut() {
        for op in [
            &mut path.get,
            &mut path.post,
            &mut path.put,
            &mut path.delete,
        ]
        .into_iter()
        .flatten()
        {
            op.responses
                .responses
                .insert("default".into(), error.clone().into());
        }
    }
    doc.components
        .get_or_insert_with(Default::default)
        .add_security_scheme(
            "bearerAuth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    use utoipa::openapi::security::{ApiKey, ApiKeyValue};
    let components = doc.components.get_or_insert_with(Default::default);
    components.add_security_scheme(
        "relaySecret",
        SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::new("X-Relay-Secret"))),
    );
    Router::new()
        .merge(domains)
        .route("/health", get(health))
        .route("/health/ready", get(ready))
        .route("/system/meta", get(meta))
        .route(
            "/openapi.json",
            get(schema).layer(axum::Extension(std::sync::Arc::new(doc))),
        )
        .fallback(|| async { AppError::NotFound })
        .method_not_allowed_fallback(|| async { AppError::MethodNotAllowed })
}
