//! 将请求头、路径、查询参数和 JSON 转成处理器使用的类型。认证失败和输入错误统一交给 AppError。

use axum::{
    Json,
    extract::{FromRequest, FromRequestParts, Request, rejection::JsonRejection},
    http::{StatusCode, header::AUTHORIZATION, request::Parts},
};
use serde::de::DeserializeOwned;
use sn_core::{error::AppError, security::AccessClaims};
use validator::Validate;

use crate::AppState;

/// 只接受签名与期限有效且会话仍可用的 Bearer 访问令牌。
#[derive(Clone)]
pub struct AuthUser(pub AccessClaims);
/// 请求未带认证头时允许匿名访问。提交了无效凭据仍返回认证错误。
pub struct OptionalAuthUser(pub Option<AuthUser>);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    /// 验证 Bearer JWT 后还要校验 Redis 黑名单及数据库会话状态。
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        // 同一请求同时需要接口授权和令牌有效期时，共用本次已验证的会话。
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(user.clone());
        }
        let authorization = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(AppError::Unauthorized)?;
        let (scheme, token) = authorization
            .split_once(' ')
            .ok_or(AppError::Unauthorized)?;
        if !scheme.eq_ignore_ascii_case("Bearer") {
            return Err(AppError::Unauthorized);
        }
        let claims = state
            .jwt
            .verify_access(token)
            .map_err(|_| AppError::Unauthorized)?;
        crate::modules::auth::session::authenticate(state, &claims).await?;
        let user = Self(claims);
        parts.extensions.insert(user.clone());
        Ok(user)
    }
}

impl FromRequestParts<AppState> for OptionalAuthUser {
    type Rejection = AppError;
    /// 只有缺少 Authorization 请求头才产生匿名身份，验证错误继续上报。
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        if !parts.headers.contains_key(AUTHORIZATION) {
            return Ok(Self(None));
        }
        AuthUser::from_request_parts(parts, state)
            .await
            .map(|user| Self(Some(user)))
    }
}

pub use crate::modules::rbac::access::UserPermissions;

/// 对 JSON 先反序列化再执行 validator 校验，处理器拿到的是已校验的输入。
pub struct ValidatedJson<T>(pub T);

impl<T, S> FromRequest<S> for ValidatedJson<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;
    /// 将反序列化失败和字段校验失败分别映射为业务错误。
    async fn from_request(req: Request, state: &S) -> Result<Self, AppError> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(json_error)?;
        value.validate().map_err(validation_error)?;
        Ok(Self(value))
    }
}

/// 区分 JSON 语法、字段类型与请求体超限，保留相应 HTTP 错误语义。
pub(crate) fn json_error(e: JsonRejection) -> AppError {
    match e {
        JsonRejection::JsonDataError(_) => AppError::ValidationError(e.body_text()),
        _ if e.status() == StatusCode::PAYLOAD_TOO_LARGE => AppError::PayloadTooLarge,
        _ => AppError::BadRequest(e.body_text()),
    }
}

/// 整理验证失败的字段名，以稳定顺序返回给客户端。
pub(crate) fn validation_error(errors: validator::ValidationErrors) -> AppError {
    let mut fields: Vec<_> = errors.errors().keys().map(|key| key.as_ref()).collect();
    fields.sort_unstable();
    AppError::ValidationError(format!("参数校验失败: {}", fields.join(", ")))
}

/// 将路径变量解析为声明的类型，失败时返回统一的 400 响应。
pub struct ApiPath<T>(pub T);
impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for ApiPath<T> {
    type Rejection = AppError;
    /// 将框架的路径提取失败统一映射为 400，避免暴露不同格式的错误体。
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|path| Self(path.0))
            .map_err(|_| AppError::BadRequest("路径参数格式无效".into()))
    }
}

/// 将查询字符串解析为声明的类型，参数格式错误时返回统一的 400 响应。
pub struct ApiQuery<T>(pub T);
impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = AppError;
    /// 统一处理查询字符串解析错误，与路径参数采用相同的错误格式。
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|query| Self(query.0))
            .map_err(|_| AppError::BadRequest("查询参数格式无效".into()))
    }
}
