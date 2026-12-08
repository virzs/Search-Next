//! 组装 Axum 应用、共享状态与全局中间件。路由使用相同的数据库和 Redis 连接池，AI 后台任务由进程统一等待。

mod cache_fill;
pub mod crypto;
pub mod extractors;
mod middleware;
pub mod modules;
mod routes;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{Method, header},
    middleware::{from_fn, from_fn_with_state, map_response},
};
use sn_cache::Cache;
use sn_core::{config::AppConfig, security::JwtManager};
use sn_db::Database;
use tower::Layer;
use tower_http::{cors::CorsLayer, normalize_path::NormalizePathLayer};

use middleware::{REQUEST_ID_HEADER, RateLimits};

/// 每个请求都可克隆的服务句柄集合。事件广播、连接池和任务跟踪器在同一进程内共享。
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: Database,
    pub cache: Cache,
    pub jwt: JwtManager,
    /// 只用于 OAuth 客户端凭据，沿用独立的密钥派生域。
    pub(crate) oauth_cipher: crate::crypto::SecretCipher,
    /// 停止新一轮后台工作，并唤醒长连接订阅者。
    pub shutdown: tokio_util::sync::CancellationToken,
    /// 跟踪后台循环及已开始的资源写入，关机时等待当前事务和物理文件操作完成。
    pub(crate) background: tokio_util::task::TaskTracker,
    pub(crate) bus: Arc<modules::message::bus::Bus>,
    pub events: tokio::sync::broadcast::Sender<modules::message::Message>,
    pub http: reqwest::Client,
    pub ai_tasks: tokio_util::task::TaskTracker,
    pub(crate) bifrost: modules::ai::bifrost::BifrostClient,
    pub(crate) ai_user_cipher: crate::crypto::SecretCipher,
    pub public_network: modules::tabs::outbound::PublicNetwork,
    pub(crate) storage: modules::resource::config::StorageDefaults,
}

impl AppState {
    /// 创建连接池和各服务所需的客户端，检查网页壁纸运行目录与公开上传目录的边界。
    pub fn new(config: AppConfig) -> Result<Self> {
        // 网页壁纸必须经运行时入口附加 CSP。若目录位于公开上传目录下，就会出现另一条静态访问路径。
        let runtime = std::path::absolute(&config.wallpaper_application_storage_path)?;
        let uploads = std::path::absolute(&config.local_storage_path)?;
        anyhow::ensure!(
            !runtime.starts_with(&uploads)
                && !runtime
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "网页壁纸目录须独立于公开上传目录"
        );
        Ok(Self {
            oauth_cipher: crate::crypto::InstallationKey::new(
                config.ai_secret_key.as_deref(),
                &config.jwt_secret,
            )
            .oauth_client_cipher(),
            ai_tasks: tokio_util::task::TaskTracker::new(),
            bifrost: modules::ai::bifrost::BifrostClient::new(&config)?,
            ai_user_cipher: crate::crypto::InstallationKey::new(
                config.ai_secret_key.as_deref(),
                &config.jwt_secret,
            )
            .user_ai_cipher(),
            public_network: Default::default(),
            storage: modules::resource::config::StorageDefaults::from_env()?,
            shutdown: Default::default(),
            background: Default::default(),
            bus: Default::default(),
            events: tokio::sync::broadcast::channel(256).0,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .user_agent("Search-Next")
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            db: Database::new(&config.database_url, config.auto_migrate)?
                .with_route_permissions(modules::rbac::catalog::directory().catalog.clone()),
            cache: Cache::new(&config.redis_url, &config.redis_prefix)?,
            jwt: JwtManager::new(&config.jwt_secret, config.jwt_access_ttl_seconds),
            config: Arc::new(config),
        })
    }

    /// 种子数据与在线管理操作使用相同的授权缓存失效规则。
    async fn initialize_db(&self) -> Result<()> {
        self.db
            .initialize_with_invalidation(
                |ids| async move {
                    modules::auth::state::prepare(self, &ids, true)
                        .await
                        .map_err(|_| anyhow::anyhow!("无法清除账号授权缓存"))
                },
                || async move {
                    modules::auth::state::published(self, &[], true).await;
                    Ok(())
                },
            )
            .await
    }

    /// 懒连接模式在后台重试数据库初始化。严格启动模式等待 PostgreSQL 与 Redis 的检查均成功。
    pub async fn initialize(&self) -> Result<()> {
        if self.config.lazy_connect {
            // 初始化错误通过 Database 暴露给就绪探针。重试留在后台，存活探针仍可响应。
            let state = self.clone();
            self.background.spawn(async move {
                while !state.shutdown.is_cancelled() {
                    let result=tokio::select!{
                        biased;
                        _=state.shutdown.cancelled()=>break,
                        result=state.initialize_db()=>result,
                    };
                    match result {
                        Ok(()) => break,
                        Err(error) => {
                            tracing::warn!(%error, "PostgreSQL initialization will retry in 5 seconds")
                        }
                    }
                    tokio::select!{_=state.shutdown.cancelled()=>break, _=tokio::time::sleep(Duration::from_secs(5))=>{}}

                }
            });
        } else {
            tokio::try_join!(self.initialize_db(), async {
                tokio::time::timeout(Duration::from_secs(3), self.cache.ping())
                    .await
                    .context("Redis startup probe timed out")?
            })?;
        }
        modules::ai::bifrost::start_release_checks(self);
        self.bus.start(self).await;
        Ok(())
    }
    /// HTTP 停止接受新请求后等待已登记的后台工作，包括下游断开后的 AI 流式结算。
    pub async fn drain(&self) {
        self.shutdown.cancel();
        self.background.close();
        self.ai_tasks.close();
        tokio::join!(self.background.wait(), self.ai_tasks.wait());
    }
}

/// 组装静态文件、Swagger 和业务路由，并为请求统一应用来源控制、大小限制、限流及日志。
pub fn app(state: AppState) -> Router {
    const MAX_BODY: usize = 50 * 1024 * 1024;
    let cors = CorsLayer::new()
        .allow_origin(state.config.cors_origins.clone())
        .allow_credentials(tower_http::cors::AllowCredentials::predicate(|_, parts| {
            parts.uri.path().starts_with("/auth/oauth/")
        }))
        .allow_methods([
            Method::GET,
            Method::HEAD,
            Method::PUT,
            Method::PATCH,
            Method::POST,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            REQUEST_ID_HEADER,
        ])
        .expose_headers([REQUEST_ID_HEADER]);
    let limiter = Arc::new(RateLimits::new(&state));
    let static_files = Router::new()
        .route(
            "/static/{*key}",
            axum::routing::get(modules::resource::static_files::serve),
        )
        .with_state(state.clone());
    let api = routes::api().with_state(state);
    Router::new()
        .merge(routes::swagger())
        .merge(static_files)
        // 只有业务路由在匹配前去掉尾斜杠，Swagger 与静态文件保留自己的路径和相对资源地址。
        .fallback_service(NormalizePathLayer::trim_trailing_slash().layer(api))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn(middleware::limit_body))
        .layer(map_response(middleware::body_limit_error))
        .layer(from_fn_with_state(limiter, middleware::rate_limit))
        .layer(cors)
        .layer(from_fn(middleware::request_context))
}
