//! 汇集各业务域，并提供分页、身份写事务及权限缓存失效等共同约定。

pub mod ai;
pub mod auth;
pub use auth::state::invalidate_permissions;
pub mod message;
pub mod oauth;
mod public_cache;
mod query;
pub mod rbac;
mod records;
pub mod resource;
pub mod setup;
pub mod system;
pub mod tabs;
pub mod users;

use axum::Json;
use serde::Deserialize;
use sn_core::error::AppError;
use sn_db::PageResponse;
use sqlx::{Postgres, Transaction};
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;

use crate::AppState;

/// 处理器成功时返回 JSON，失败时由统一错误类型构造响应。
pub type Api<T> = Result<Json<T>, AppError>;
/// 供跨模块操作共享的 PostgreSQL 事务，提交权保留在业务边界。
pub type Tx<'a> = Transaction<'a, Postgres>;

/// 汇合身份、系统、资源、Tabs 和 AI 等业务路由，各域共享 AppState。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(setup::router())
        .merge(auth::router())
        .merge(oauth::router())
        .merge(ai::router())
        .merge(users::router())
        .merge(tabs::router())
        .merge(rbac::router())
        .merge(resource::router())
        .merge(system::router())
        .merge(message::router())
}

/// 列表处理器的可选分页参数，缺省和越界值在生成 SQL 参数时处理。
#[derive(Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
pub struct Paging {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}
impl Paging {
    /// 将每页数量限制为 1 到 100，缺省取 20。
    pub fn limit(&self) -> i64 {
        i64::from(self.page_size.unwrap_or(20).clamp(1, 100))
    }
    /// 将从 1 开始的页号与实际每页条数换算成数据库偏移量。
    pub fn offset(&self) -> i64 {
        i64::from(self.page.unwrap_or(1).max(1) - 1) * self.limit()
    }
    /// 用执行查询时的有效页号和条数组装分页响应。
    pub fn result<T>(&self, data: Vec<T>, total: i64) -> Json<PageResponse<T>> {
        Json(PageResponse {
            data,
            total,
            page: self.page.unwrap_or(1).max(1),
            page_size: self.limit() as u32,
        })
    }
}

/// 串行修改账号、角色及授权，保证最后一个超级管理员始终可用。
pub async fn identity_tx(state: &AppState) -> Result<Tx<'_>, AppError> {
    let mut tx = state.db.pool.begin().await?;
    // 删除账号与撤销角色可能作用在不同行。共用事务锁才能防止两个请求各自看到仍有另一名超管。
    sqlx::query("SELECT pg_advisory_xact_lock(5152001)")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
/// 将适合公开的输入错误消息包装为 BadRequest。
pub fn bad(message: &str) -> AppError {
    AppError::BadRequest(message.into())
}
