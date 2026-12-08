//! 汇合模型目录、密钥、网关、计费和各 AI 应用。共享 JSON 校验与有界网关响应读取。

pub mod balances;
pub mod bifrost;
mod chat;
mod comfy;
mod logs;
mod models;
mod prelude;
mod presets;
mod providers;
mod search;
mod stream;
mod types;
mod user_keys;

use crate::modules::query as pg;
use axum::extract::{FromRequest, Request};
use prelude::*;
use sea_orm::sea_query::{Alias, Asterisk, Expr, Query};
use serde::de::DeserializeOwned;
use sn_db::orm::SoftDeleteEntity;

/// 汇合 AI 管理端、兼容网关、Playground、搜索及中继接口。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(providers::router())
        .merge(models::router())
        .merge(user_keys::router())
        .merge(balances::router())
        .merge(presets::router())
        .merge(logs::router())
        .merge(chat::router())
        .merge(comfy::router())
        .merge(search::router())
}
/// AI 接口的 JSON 提取器，转换请求体大小错误并执行字段校验。
pub struct AiJson<T>(pub T);
impl<T: DeserializeOwned + Validate, S: Send + Sync> FromRequest<S> for AiJson<T> {
    type Rejection = AppError;
    async fn from_request(req: Request, state: &S) -> Result<Self, AppError> {
        let Json(value) = Json::<T>::from_request(req, state).await.map_err(|e| {
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                AppError::PayloadTooLarge
            } else {
                bad("AI 请求 JSON 格式或字段无效")
            }
        })?;
        value
            .validate()
            .map_err(crate::extractors::validation_error)?;
        Ok(Self(value))
    }
}
/// 按名称与启用状态筛选 AI 管理记录。
#[derive(Deserialize, Default, IntoParams)]
#[into_params(parameter_in=Query)]
pub struct Filters {
    pub search: Option<String>,
    pub enabled: Option<bool>,
}
/// 使用记录类型的静态投影分页查询活跃记录，结果与计数共用筛选条件。
pub(super) async fn page<R: records::Record>(
    state: &AppState,
    paging: Paging,
    filters: Filters,
) -> Api<PageResponse<R>> {
    let mut q = records::select::<R>();
    if let Some(search) = filters.search {
        q.and_where(pg::contains_text(Expr::col(Alias::new("name")), search));
    }
    if let Some(enabled) = filters.enabled {
        q.and_where(Expr::col(Alias::new("enabled")).eq(enabled));
    }
    let total = pg::build(q.clone().expr(Expr::col(Asterisk).count()))
        .scalar(&state.db.pool)
        .await?;
    R::order(&mut q);
    q.limit(paging.limit() as u64)
        .offset(paging.offset() as u64);
    let data = pg::build(R::project(&mut q)).all(&state.db.pool).await?;
    Ok(paging.result(data, total))
}
/// 调用方显式指定的目标启用状态。
#[derive(Deserialize, Validate, ToSchema)]
pub struct Toggle {
    pub enabled: bool,
}
/// 在单条更新中设置或反转启用状态，并在同一事务内读取结果。
pub(super) async fn toggle<R: records::Record>(
    s: &AppState,
    id: Uuid,
    actor: Uuid,
    input: Option<Json<Toggle>>,
) -> Api<R> {
    let mut tx = s.db.pool.begin().await?;
    let enabled = input.map_or_else(
        || Expr::col(Alias::new("enabled")).not(),
        |v| Expr::value(v.enabled),
    );
    pg::build(
        Query::update()
            .table(R::Entity::default())
            .value(Alias::new("enabled"), enabled)
            .value(Alias::new("updated_by"), actor)
            .and_where(Expr::col(Alias::new("id")).eq(id))
            .and_where(R::Entity::active_condition()),
    )
    .execute(&mut *tx)
    .await?;
    let row = records::get(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 校验上游基础地址，禁止在 URL 中嵌入身份凭据、查询参数或片段。
pub(super) fn endpoint(value: &str) -> Result<reqwest::Url, AppError> {
    let url = reqwest::Url::parse(value).map_err(|_| bad("上游地址无效"))?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad("上游地址须为不含凭据和查询参数的 HTTP(S) 地址"));
    }
    Ok(url)
}
/// 边读边检查上游响应体积，通过上限检查后才解析 JSON。
pub(super) async fn read_json(
    response: reqwest::Response,
    limit: usize,
) -> Result<Value, AppError> {
    serde_json::from_slice(&read_bytes(response, limit).await?).map_err(|_| AppError::BadGateway)
}

async fn read_bytes(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, AppError> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(AppError::BadGateway);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| AppError::BadGateway)? {
        if chunk.len() > limit - bytes.len() {
            return Err(AppError::BadGateway);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 检查携带密钥的上游请求能否使用该传输地址，限制明文 HTTP 的适用范围。
fn credential_transport(url: &reqwest::Url) -> Result<(), AppError> {
    let loopback = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if url.scheme() == "http" && !loopback {
        return Err(bad("携带凭据的上游需要 HTTPS，本机回环地址可用 HTTP"));
    }
    Ok(())
}

/// SeaORM 失败转换为统一错误，避免泄露查询参数。
fn db(err: sea_orm::DbErr) -> AppError {
    match err {
        sea_orm::DbErr::RecordNotFound(_) => AppError::NotFound,
        _ => AppError::Internal,
    }
}
fn slice<T>(p: Paging, rows: Vec<T>) -> Json<PageResponse<T>> {
    let n = rows.len() as i64;
    let data = rows
        .into_iter()
        .skip(p.offset() as usize)
        .take(p.limit() as usize)
        .collect();
    p.result(data, n)
}
