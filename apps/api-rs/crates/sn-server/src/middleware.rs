//! 在业务处理器之外建立请求日志上下文，按来源 IP 限流，并统一处理请求体大小和静态文件跨域响应。

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    num::NonZeroU32,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sn_core::{
    error::{AppError, REQUEST_ID},
    new_id,
};
use tracing::{Instrument, field};

/// 请求与响应共享的关联头，值同时用于错误体和日志。
pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");
const WINDOW: Duration = Duration::from_secs(60);
const MAX_IPS_PER_WINDOW: usize = 10_000;

/// 接受长度和字符集均有效的请求 ID，否则生成 UUIDv7。同一请求的响应头、日志和错误体共用此值。
pub async fn request_context(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get(&REQUEST_ID_HEADER)
        .filter(|value| {
            let bytes = value.as_bytes();
            (1..=128).contains(&bytes.len())
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .cloned()
        .unwrap_or_else(|| HeaderValue::from_str(&new_id().to_string()).unwrap());
    req.headers_mut().insert(REQUEST_ID_HEADER, id.clone());
    let request_id = id.to_str().unwrap().to_owned();
    let span = tracing::info_span!("http", method = %req.method(), path = %req.uri().path(), %request_id, status = field::Empty, latency_ms = field::Empty);
    let static_file = req.uri().path().starts_with("/static/");
    let start = Instant::now();
    REQUEST_ID
        .scope(
            request_id,
            async move {
                let mut response = next.run(req).await;
                response.headers_mut().insert(REQUEST_ID_HEADER, id);
                // 路由可指定更严格的来源策略，壁纸运行时的 no-referrer 仍然优先。
                response.headers_mut().insert(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                );
                response
                    .headers_mut()
                    .entry(header::REFERRER_POLICY)
                    .or_insert(HeaderValue::from_static("same-origin"));
                if response.headers().contains_key("x-ratelimit-limit") {
                    response.headers_mut().append(
                        header::ACCESS_CONTROL_EXPOSE_HEADERS,
                        HeaderValue::from_static("x-ratelimit-limit, x-ratelimit-remaining"),
                    );
                }
                if response.headers().contains_key("x-search-record-id") {
                    response.headers_mut().append(
                        header::ACCESS_CONTROL_EXPOSE_HEADERS,
                        HeaderValue::from_static("x-search-record-id"),
                    );
                }
                if static_file {
                    response.headers_mut().insert(
                        header::ACCESS_CONTROL_ALLOW_ORIGIN,
                        HeaderValue::from_static("*"),
                    );
                    response.headers_mut().insert(
                        "cross-origin-resource-policy",
                        HeaderValue::from_static("cross-origin"),
                    );
                }
                let span = tracing::Span::current();
                span.record("status", response.status().as_u16());
                span.record("latency_ms", start.elapsed().as_millis() as u64);
                tracing::info!("request completed");
                response
            }
            .instrument(span),
        )
        .await
}

/// 进程内按 IP 计数的固定时间窗口。代理信任策略决定选哪个地址作为计数键。
pub struct IpRateLimit {
    limit: NonZeroU32,
    window: Mutex<Window>,
}

/// 本窗口的单调起始时间及各 IP 已使用的配额，切换窗口时一起清空。
struct Window {
    started: Instant,
    requests: HashMap<IpAddr, u32>,
}

impl IpRateLimit {
    /// 创建独立的进程内计数窗口，按已解析的客户端地址扣减配额。
    pub fn new(limit: NonZeroU32) -> Self {
        Self {
            limit,
            window: Mutex::new(Window {
                started: Instant::now(),
                requests: HashMap::new(),
            }),
        }
    }
    /// 在同步锁内检查并递增计数。地址表已满时拒绝新地址，以限制内存占用。
    fn take(&self, ip: IpAddr) -> Option<u32> {
        let mut window = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        if window.started.elapsed() >= WINDOW {
            window.started = Instant::now();
            window.requests.clear();
        }
        // 表满时仍为已知 IP 保留剩余配额，新地址须等到下一窗口，避免计数表无限增长。
        if window.requests.len() >= MAX_IPS_PER_WINDOW && !window.requests.contains_key(&ip) {
            return None;
        }
        let count = window.requests.entry(ip).or_default();
        if *count >= self.limit.get() {
            return None;
        }
        *count += 1;
        Some(self.limit.get() - *count)
    }
}

/// 依次解析转发链中的首个有效地址和 X-Real-IP，调用方负责确认代理可信。
fn forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .flat_map(|value| value.as_bytes().split(|b| *b == b','))
        .find_map(|part| std::str::from_utf8(part.trim_ascii()).ok()?.parse().ok())
        .or_else(|| headers.get("x-real-ip")?.to_str().ok()?.trim().parse().ok())
}

/// 请求层选定的可信客户端地址，口令保护与限流使用相同来源。
#[derive(Clone, Copy)]
pub(crate) struct ClientIp(pub std::net::IpAddr);

/// Redis 限流覆盖所有实例，本地窗口在连接故障时维持本实例配额。
pub(crate) struct RateLimits {
    cache: Option<sn_cache::Cache>,
    global: IpRateLimit,
    read: IpRateLimit,
    auth: IpRateLimit,
    trust_proxy: bool,
}

const TAKE: &str = r"
local remaining = {}
local window = math.floor(tonumber(redis.call('TIME')[1]) / 60)
local keys = {}
for i,key in ipairs(KEYS) do keys[i] = key .. ':' .. window end
for i,key in ipairs(keys) do
    local used = tonumber(redis.call('GET',key) or '0')
    if used >= tonumber(ARGV[i]) then return {0, i, 0} end
    remaining[i] = tonumber(ARGV[i]) - used - 1
end
local tight = 1
for i,key in ipairs(keys) do
    if redis.call('INCR',key) == 1 then redis.call('EXPIRE',key,61) end
    if remaining[i] < remaining[tight] then tight = i end
end
return {1, tight, remaining[tight]}";

impl RateLimits {
    /// 读取与写入各用独立配额，认证写入还需独立认证配额。
    pub fn new(state: &crate::AppState) -> Self {
        Self {
            cache: state
                .config
                .rate_limit_use_redis
                .then(|| state.cache.clone()),
            read: IpRateLimit::new(state.config.read_rate_limit_per_minute),
            global: IpRateLimit::new(state.config.rate_limit_per_minute),
            auth: IpRateLimit::new(state.config.auth_rate_limit_per_minute),
            trust_proxy: state.config.trust_proxy,
        }
    }
    async fn take(&self, ip: IpAddr, sensitive: bool, read_only: bool) -> (bool, u32, u32) {
        // 两个本地计数均跟随本实例流量，Redis 暂时失联时不会凭空补满本地配额。
        let primary = if read_only { &self.read } else { &self.global };
        let global = primary.take(ip);
        let auth = sensitive.then(|| self.auth.take(ip));

        let bucket = if read_only { "read" } else { "global" };
        let global_key = format!("rl:{bucket}:{ip}");
        let auth_key = format!("rl:auth:{ip}");
        let limits = [primary.limit.get(), self.auth.limit.get()];
        let args = limits.map(|n| n.to_string());
        let len = if sensitive { 2 } else { 1 };
        if let Some(cache) = &self.cache {
            let result = sn_cache::bounded(cache.eval::<(bool, usize, u32)>(
                TAKE,
                &[global_key.as_str(), auth_key.as_str()][..len],
                &[args[0].as_str(), args[1].as_str()][..len],
            ))
            .await;
            if let Ok((accepted, bucket, remaining)) = result {
                return (accepted, limits[bucket - 1], remaining);
            }
        }
        let (limit, remaining) = match auth {
            Some(v) if global.is_some() && (v.is_none() || v < global) => (limits[1], v),
            _ => (limits[0], global),
        };
        (remaining.is_some(), limit, remaining.unwrap_or(0))
    }
}

/// 来源地址在可信代理边界解析一次，两类限流器共享该地址。
pub async fn rate_limit(
    State(limiter): State<Arc<RateLimits>>,
    mut req: Request,
    next: Next,
) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|peer| peer.0.ip());
    let ip = if limiter.trust_proxy {
        forwarded_ip(req.headers()).or(peer)
    } else {
        peer
    };
    let Some(ip) = ip else {
        return next.run(req).await;
    };
    req.extensions_mut().insert(ClientIp(ip));
    let sensitive = req.method() == axum::http::Method::POST
        && matches!(
            req.uri().path().trim_matches('/'),
            "auth/login" | "auth/admin/login" | "auth/register" | "auth/register/captcha"
        );
    let read_only = matches!(
        *req.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    );
    let (accepted, limit, remaining) = limiter.take(ip, sensitive, read_only).await;
    let mut response = if accepted {
        next.run(req).await
    } else {
        AppError::TooManyRequests.into_response()
    };
    response
        .headers_mut()
        .insert("x-ratelimit-limit", limit.into());
    response
        .headers_mut()
        .insert("x-ratelimit-remaining", remaining.into());
    response
}

/// 将下游产生的 413 响应转换为带请求 ID 的统一错误体。
pub async fn body_limit_error(response: Response) -> Response {
    if response.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return AppError::PayloadTooLarge.into_response();
    }
    response
}

/// 限制进入下游的请求正文，兼顾带 Content-Length 与分块传输的请求。
pub async fn limit_body(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let multipart = req.method() == axum::http::Method::POST
        && (path == "/resource/upload"
            || path.starts_with("/resource/upload/")
            || path.starts_with("/resource/batch/"));
    let tabs_package = req.method() == axum::http::Method::POST
        && path.trim_end_matches('/') == "/tabs/app/package";
    let limit = if tabs_package {
        51 * 1024 * 1024
    } else if multipart {
        crate::modules::resource::upload::MAX_UPLOAD_BODY
    } else {
        50 * 1024 * 1024
    };
    if req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|h| h.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|n| n > limit as u64)
    {
        return AppError::PayloadTooLarge.into_response();
    }
    next.run(req.map(|body| axum::body::Body::new(http_body_util::Limited::new(body, limit))))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn full_window_preserves_existing_limits_and_resets_next_minute() {
        let limiter = IpRateLimit::new(NonZeroU32::new(2).unwrap());
        for address in 1..=MAX_IPS_PER_WINDOW {
            assert!(
                limiter
                    .take(Ipv4Addr::from(address as u32).into())
                    .is_some()
            );
        }
        let new_ip = Ipv4Addr::LOCALHOST.into();
        let existing_ip = Ipv4Addr::from(1).into();
        assert!(limiter.take(new_ip).is_none());
        assert!(limiter.take(existing_ip).is_some());
        assert!(limiter.take(existing_ip).is_none());
        limiter.window.lock().unwrap().started -= WINDOW;
        assert!(limiter.take(new_ip).is_some());
        assert_eq!(limiter.window.lock().unwrap().requests.len(), 1);
    }
}
