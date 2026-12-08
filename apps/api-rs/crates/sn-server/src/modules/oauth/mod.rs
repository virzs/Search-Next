//! 第三方登录、账号绑定与服务商管理。PostgreSQL 保存长期身份，Redis 保存一次性授权上下文。
mod accounts;
mod flow;
mod providers;
mod upstream;

use crate::AppState;
use sea_orm::{ColumnTrait, DbErr, QueryFilter, SqlErr};
use sn_core::error::AppError;
use sn_db::{entities::oauth_providers as provider, orm::SoftDeleteEntity};
use utoipa_axum::router::OpenApiRouter;

/// 将约束冲突和记录缺失转换为统一业务错误，避免向客户端暴露数据库详情。
fn db(error: DbErr) -> AppError {
    if let Some(SqlErr::UniqueConstraintViolation(_)) = error.sql_err() {
        return AppError::Conflict("编码或身份绑定已存在".into());
    }
    match error {
        DbErr::RecordNotFound(_) => AppError::NotFound,
        _ => {
            tracing::error!("OAuth 数据库操作失败");
            AppError::Internal
        }
    }
}

/// 按不区分大小写的编码查找启用的活跃提供商。
async fn enabled(state: &AppState, code: &str) -> Result<provider::Model, AppError> {
    provider::Entity::active()
        .filter(
            sea_orm::sea_query::Expr::expr(sea_orm::sea_query::Func::lower(
                sea_orm::sea_query::Expr::col((provider::Entity, provider::Column::Code)),
            ))
            .eq(code.to_ascii_lowercase()),
        )
        .filter(provider::Column::Enabled.eq(true))
        .one(state.db.orm())
        .await
        .map_err(db)?
        .ok_or(AppError::NotFound)
}

/// 注册管理、授权回调、一次性票据及当前用户的身份接口。
pub fn router() -> OpenApiRouter<AppState> {
    providers::router()
        .merge(flow::router())
        .merge(accounts::router())
}
