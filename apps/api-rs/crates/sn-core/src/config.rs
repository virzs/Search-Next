//! 将进程环境解析为启动配置，在创建连接池和中间件之前检查密钥、来源地址及数值边界。

use std::{
    env,
    num::{NonZeroU32, NonZeroU64},
    path::PathBuf,
    str::FromStr,
};

use anyhow::{Context, Result, bail};
use axum::http::{HeaderValue, Uri};

const DEV_SECRET: &str = "development-only-search-next-secret";
const ORIGINS: &str =
    "http://localhost:8132,http://127.0.0.1:8132,http://localhost:8133,http://127.0.0.1:8133";

/// 启动时读取的配置快照。数据库、Redis、JWT 及邮件配置可能包含凭据，应避免整体写入日志。
#[derive(Clone)]
pub struct AppConfig {
    pub env: String,
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub redis_url: String,
    pub redis_prefix: String,
    /// 允许 HTTP 服务先监听，由后台重试 PostgreSQL 初始化。就绪探针仍反映真实状态。
    pub lazy_connect: bool,
    /// 控制是否执行嵌入的 SQL 迁移，种子数据初始化独立执行。
    pub auto_migrate: bool,
    pub jwt_secret: String,
    /// 网关地址与管理凭据；管理密钥只随管理请求发送。
    pub bifrost_base_url: String,
    pub bifrost_releases_feed_url: String,
    pub bifrost_management_key: Option<String>,
    pub bifrost_timeout_seconds: NonZeroU64,
    pub ai_points_per_usd: rust_decimal::Decimal,
    pub ai_secret_key: Option<String>,
    pub comfyui_relay_secret: Option<String>,
    pub comfyui_relay_url: String,
    pub comfyui_callback_url: String,
    pub jwt_access_ttl_seconds: NonZeroU64,
    pub jwt_refresh_ttl_seconds: NonZeroU64,
    /// 对外回调基址，可包含反向代理前缀。
    pub oauth_callback_base_url: Option<url::Url>,
    /// 允许接收授权结果的前端来源，使用规范化后的协议、主机和端口比较。
    pub oauth_allowed_redirect_origins: Vec<String>,
    pub cors_origins: Vec<HeaderValue>,
    pub wallpaper_application_storage_path: PathBuf,
    pub local_storage_path: PathBuf,
    /// 同一账号或 IP 在锁定时间内允许的失败次数。
    pub auth_login_max_failures: NonZeroU32,
    /// 口令失败累计窗口和触发锁定后的等待秒数。
    pub auth_login_lock_seconds: NonZeroU32,
    /// 敏感认证入口共用的每 IP 每分钟配额。
    pub auth_rate_limit_per_minute: NonZeroU32,
    /// GET/HEAD 只读请求每 IP 每分钟配额，与写入隔离。
    pub read_rate_limit_per_minute: NonZeroU32,
    /// 非只读请求每 IP 每分钟配额。
    pub rate_limit_per_minute: NonZeroU32,
    /// 启用 Redis 跨实例限流，关闭时仅使用本地窗口。
    pub rate_limit_use_redis: bool,
    pub cleanup_enabled: bool,
    pub cleanup_retention_days: NonZeroU32,
    /// 启用后限流器采信代理提供的客户端地址，部署须保证转发头来自受信任的代理。
    pub trust_proxy: bool,
    pub setup_initialized: bool,
    /// 同一账号和会话版本允许保留的刷新摘要数量。
    pub refresh_device_limit: NonZeroU32,
    pub smtp_host: Option<String>,
    pub smtp_port: u16,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    pub smtp_from: Option<String>,
}

/// 缺少环境变量时采用默认值，显式传入的空值交给对应字段校验。
fn setting(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_owned())
}

/// 将环境变量转换为目标类型，解析错误只报告变量名。
fn parse<T: FromStr>(key: &str, default: &str) -> Result<T> {
    setting(key, default)
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid {key}"))
}

/// 验证配置中的回调基址与前端来源，凭据、查询和片段不能参与授权返回地址。
fn oauth_url(value: &str, origin_only: bool) -> Result<url::Url> {
    let u = url::Url::parse(value).context("无效的 OAuth 地址")?;
    if !matches!(u.scheme(), "http" | "https")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || (origin_only && u.path() != "/")
    {
        bail!("OAuth 地址必须使用 HTTP(S)，前端来源只能包含协议、主机和端口");
    }
    Ok(u)
}

impl AppConfig {
    /// 加载可选的 `.env` 后解析配置。文件缺失可继续启动，其他读取错误会中止启动。
    pub fn load() -> Result<Self> {
        match dotenvy::dotenv() {
            Err(dotenvy::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("Failed to read .env"),
            Ok(_) => {}
        }
        Self::from_env()
    }

    /// 解析进程环境，校验生产密钥、Redis 前缀和 CORS 来源，再构造各服务的配置。
    pub fn from_env() -> Result<Self> {
        let env = setting("APP_ENV", "development");
        let jwt_secret = setting("JWT_SECRET", DEV_SECRET);
        match env.as_str() {
            "development" => {}
            "production" if jwt_secret.trim().len() < 32 || jwt_secret.trim() == DEV_SECRET => {
                bail!("Production requires a private JWT_SECRET of at least 32 bytes");
            }
            "production" => {}
            _ => bail!("APP_ENV must be development or production"),
        }
        if jwt_secret.trim().is_empty() {
            bail!("JWT_SECRET must not be empty");
        }
        let redis_prefix = setting("REDIS_PREFIX", "sn:");
        if redis_prefix.trim().is_empty() {
            bail!("REDIS_PREFIX must not be empty");
        }
        let cors_origins = setting("CORS_ORIGINS", ORIGINS)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                let uri: Uri = s.parse().context("Invalid CORS_ORIGINS")?;
                if !matches!(uri.scheme_str(), Some("http" | "https"))
                    || uri.host().is_none()
                    || uri.query().is_some()
                    || uri.path() != "/"
                    || s.ends_with('/')
                {
                    bail!("CORS_ORIGINS expects origins without paths");
                }
                Ok(HeaderValue::from_str(s)?)
            })
            .collect::<Result<_>>()?;
        let oauth_callback_base_url = env::var("OAUTH_CALLBACK_BASE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| oauth_url(&v, false))
            .transpose()?;
        let redirect_origins = env::var("OAUTH_ALLOWED_REDIRECT_ORIGINS")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| setting("CORS_ORIGINS", ORIGINS));
        let oauth_allowed_redirect_origins = redirect_origins
            .split(',')
            .map(|s| oauth_url(s.trim(), true).map(|u| u.origin().ascii_serialization()))
            .collect::<Result<Vec<_>>>()?;
        let local_storage_path = PathBuf::from(setting("LOCAL_STORAGE_PATH", "./assets/uploads"));
        let wallpaper_application_storage_path = env::var_os("WALLPAPER_APPLICATION_STORAGE_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| local_storage_path.with_file_name("wallpaper-applications"));
        let ai_points_per_usd = parse::<rust_decimal::Decimal>("AI_POINTS_PER_USD", "1000")?;
        if ai_points_per_usd <= rust_decimal::Decimal::ZERO {
            bail!("AI_POINTS_PER_USD 须为正数")
        }
        Ok(Self {
            env,
            host: setting("HOST", "0.0.0.0"),
            port: parse("PORT", "5152")?,
            database_url: setting(
                "DATABASE_URL",
                "postgres://postgres:postgres@127.0.0.1:5432/search_next",
            ),
            redis_url: setting("REDIS_URL", "redis://127.0.0.1:6379/0"),
            redis_prefix,
            lazy_connect: parse("LAZY_CONNECT", "true")?,
            auto_migrate: parse("AUTO_MIGRATE", "true")?,
            bifrost_base_url: setting("BIFROST_BASE_URL", "http://127.0.0.1:8080"),
            bifrost_releases_feed_url: setting(
                "BIFROST_RELEASES_FEED_URL",
                "https://github.com/maximhq/bifrost/releases.atom",
            ),
            bifrost_management_key: env::var("BIFROST_MANAGEMENT_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            bifrost_timeout_seconds: parse("BIFROST_TIMEOUT_SECONDS", "120")?,
            ai_points_per_usd,
            ai_secret_key: env::var("AI_SECRET_KEY").ok().filter(|s| !s.is_empty()),
            comfyui_relay_secret: env::var("COMFYUI_RELAY_SECRET")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            comfyui_relay_url: setting("COMFYUI_RELAY_URL", "http://127.0.0.1:5252"),
            comfyui_callback_url: setting(
                "COMFYUI_CALLBACK_URL",
                &format!("http://127.0.0.1:{}", setting("PORT", "5152")),
            ),
            jwt_secret,
            jwt_access_ttl_seconds: parse("JWT_ACCESS_TTL_SECONDS", "900")?,
            jwt_refresh_ttl_seconds: parse("JWT_REFRESH_TTL_SECONDS", "604800")?,
            cors_origins,
            oauth_callback_base_url,
            oauth_allowed_redirect_origins,
            wallpaper_application_storage_path,
            local_storage_path,
            auth_login_max_failures: parse("AUTH_LOGIN_MAX_FAILURES", "5")?,
            auth_login_lock_seconds: parse("AUTH_LOGIN_LOCK_SECONDS", "300")?,
            auth_rate_limit_per_minute: parse("AUTH_RATE_LIMIT_PER_MINUTE", "20")?,
            read_rate_limit_per_minute: parse("READ_RATE_LIMIT_PER_MINUTE", "600")?,
            rate_limit_per_minute: parse("RATE_LIMIT_PER_MINUTE", "120")?,
            rate_limit_use_redis: parse("RATE_LIMIT_USE_REDIS", "true")?,
            cleanup_enabled: parse("CLEANUP_ENABLED", "true")?,
            cleanup_retention_days: parse("CLEANUP_RETENTION_DAYS", "60")?,
            trust_proxy: parse("TRUST_PROXY", "false")?,
            setup_initialized: parse("SETUP_INITIALIZED", "false")?,
            refresh_device_limit: parse("REFRESH_DEVICE_LIMIT", "3")?,
            smtp_host: env::var("SMTP_HOST").ok().filter(|v| !v.trim().is_empty()),
            smtp_port: parse("SMTP_PORT", "587")?,
            smtp_username: env::var("SMTP_USERNAME").ok().filter(|s| !s.is_empty()),
            smtp_password: env::var("SMTP_PASSWORD").ok().filter(|s| !s.is_empty()),
            smtp_from: env::var("SMTP_FROM").ok().filter(|s| !s.is_empty()),
        })
    }

    /// 判断是否使用公开的开发密钥，供启动日志提示。
    pub fn uses_development_secret(&self) -> bool {
        self.jwt_secret == DEV_SECRET
    }
}
