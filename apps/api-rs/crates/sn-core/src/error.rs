//! 将业务失败转换为统一的 HTTP 状态码和 JSON 错误体，通过请求 ID 关联客户端报错与服务端日志。

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

/// 成功响应的 JSON 包装，序列化时保留业务对象本身的字段结构。
pub type ApiResponse<T> = Json<T>;

// 请求中间件用 scope 绑定当前 future 的 ID。并发请求即使共用线程，也各自读取自己的标识。
tokio::task_local! { pub static REQUEST_ID: String; }

/// 读取当前请求作用域中的标识。在请求上下文之外调用时生成新标识。
pub fn request_id() -> String {
    REQUEST_ID
        .try_with(Clone::clone)
        .unwrap_or_else(|_| crate::new_id().to_string())
}

/// 公开错误信息。客户端可按稳定的业务码处理错误，并用 requestId 查询对应日志。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ErrorBody {
    pub status_code: u16,
    pub code: &'static str,
    pub message: String,
    pub request_id: String,
}

/// 业务层与 HTTP 层之间的错误分类。底层错误详情留在服务端日志中。
#[derive(Debug)]
pub enum AppError {
    BadRequest(String),
    PaymentRequired,
    BadGateway,
    Unauthorized,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    Conflict(String),
    PayloadTooLarge,
    ValidationError(String),
    PreconditionRequired(String),
    TooManyRequests,
    /// 同一账号或来源的口令失败达到阈值。
    LoginLocked,
    Unavailable(String),
    Internal,
}

impl AppError {
    /// 将错误映射为 HTTP 状态、业务码和可公开的消息，并关联当前请求。
    pub fn into_body(self) -> (StatusCode, ErrorBody) {
        use StatusCode as S;
        let (status, code, message) = match self {
            Self::BadRequest(m) => (S::BAD_REQUEST, "BAD_REQUEST", m),
            Self::PaymentRequired => (
                S::PAYMENT_REQUIRED,
                "INSUFFICIENT_BALANCE",
                "积分余额不足".into(),
            ),
            Self::BadGateway => (
                S::BAD_GATEWAY,
                "UPSTREAM_ERROR",
                "上游服务返回无效响应".into(),
            ),
            Self::Unauthorized => (
                S::UNAUTHORIZED,
                "UNAUTHORIZED",
                "登录凭据无效或已过期".into(),
            ),
            Self::Forbidden => (S::FORBIDDEN, "FORBIDDEN", "权限不足".into()),
            Self::NotFound => (S::NOT_FOUND, "NOT_FOUND", "接口不存在".into()),
            Self::MethodNotAllowed => (
                S::METHOD_NOT_ALLOWED,
                "METHOD_NOT_ALLOWED",
                "请求方法不受支持".into(),
            ),
            Self::Conflict(m) => (S::CONFLICT, "CONFLICT", m),
            Self::PayloadTooLarge => (
                S::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "请求体超过大小限制".into(),
            ),
            Self::ValidationError(m) => (S::UNPROCESSABLE_ENTITY, "VALIDATION_ERROR", m),
            Self::PreconditionRequired(m) => (S::PRECONDITION_REQUIRED, "PRECONDITION_REQUIRED", m),
            Self::LoginLocked => (
                S::TOO_MANY_REQUESTS,
                "TOO_MANY_REQUESTS",
                "登录尝试过于频繁，请稍后再试".into(),
            ),
            Self::TooManyRequests => (
                S::TOO_MANY_REQUESTS,
                "TOO_MANY_REQUESTS",
                "请求过于频繁，请稍后重试".into(),
            ),
            Self::Unavailable(m) => (S::SERVICE_UNAVAILABLE, "SERVICE_UNAVAILABLE", m),
            Self::Internal => (
                S::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "服务器内部错误".into(),
            ),
        };
        (
            status,
            ErrorBody {
                status_code: status.as_u16(),
                code,
                message,
                request_id: request_id(),
            },
        )
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, error) = self.into_body();
        (status, Json(error)).into_response()
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        use sqlx::Error;
        match error {
            Error::RowNotFound => Self::NotFound,
            Error::Database(ref e) if e.is_unique_violation() => {
                Self::Conflict("记录已存在".into())
            }
            Error::Database(ref e) if e.is_foreign_key_violation() || e.is_check_violation() => {
                Self::BadRequest("数据未通过约束检查".into())
            }
            Error::PoolTimedOut | Error::PoolClosed | Error::Io(_) => {
                Self::Unavailable("数据库暂不可用".into())
            }
            other => {
                tracing::error!(error=%other, "database operation failed");
                Self::Internal
            }
        }
    }
}
impl From<anyhow::Error> for AppError {
    fn from(error: anyhow::Error) -> Self {
        tracing::error!(%error,"service operation failed");
        Self::Internal
    }
}
