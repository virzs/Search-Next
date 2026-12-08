//! 以数据库时间确定回收站保留期，逐批委托资源服务删除过期记录与物理对象。
use crate::modules::query as pg;
use sea_orm::sea_query::{Alias, Expr, ExprTrait, Order, Query, SimpleExpr};
use sn_db::entities::resources as resources_table;
use sn_db::entities::resources::Column as ResourceColumn;

use super::service;
use crate::AppState;
use chrono::{DateTime, Utc};
use sn_core::error::AppError;
use std::time::Duration;
use uuid::Uuid;

/// 以数据库时间计算截止点，清除达到保留期且仍在回收站的资源，返回实际删除数。
pub async fn cleanup_expired_resources(
    state: &AppState,
    retention_days: u32,
) -> Result<u64, AppError> {
    if retention_days == 0 {
        return Err(AppError::BadRequest("保留天数须大于零".into()));
    }
    let age = chrono::Duration::try_days(i64::from(retention_days))
        .ok_or_else(|| AppError::BadRequest("保留天数过大".into()))?;
    let database_time: DateTime<Utc> = pg::build(Query::select().expr(Expr::current_timestamp()))
        .scalar(&state.db.pool)
        .await?;
    let cutoff = database_time
        .checked_sub_signed(age)
        .ok_or_else(|| AppError::BadRequest("保留天数过大".into()))?;
    let mut cursor: Option<(DateTime<Utc>, Uuid)> = None;
    let mut deleted = 0;
    let mut failure = None;
    loop {
        let (after_time, after_id) = cursor.unzip();
        let rows: Vec<(DateTime<Utc>, Uuid)> = pg::build(
            Query::select()
                .columns([ResourceColumn::DeletedAt, ResourceColumn::Id])
                .from(resources_table::Entity)
                .and_where(Expr::col(ResourceColumn::DeletedAt).lt(cutoff))
                .and_where(
                    Expr::value(after_time.to_owned())
                        .cast_as(Alias::new("timestamptz"))
                        .is_null()
                        .or(Expr::tuple([
                            SimpleExpr::from(Expr::col(ResourceColumn::DeletedAt)),
                            SimpleExpr::from(Expr::col(ResourceColumn::Id)),
                        ])
                        .gt(Expr::tuple([
                            Expr::value(after_time.to_owned()),
                            Expr::value(after_id),
                        ]))),
                )
                .order_by(ResourceColumn::DeletedAt, Order::Asc)
                .order_by(ResourceColumn::Id, Order::Asc)
                .limit(100),
        )
        .all(&state.db.pool)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (time, id) in rows {
            if state.shutdown.is_cancelled() {
                return Ok(deleted);
            }
            cursor = Some((time, id));
            match service::purge(state, id, Some(cutoff)).await {
                Ok(true) => deleted += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(resource_id=%id,"resource cleanup failed");
                    failure = Some(error);
                }
            }
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(deleted)
}
/// 启用清理时立即执行首轮，成功后每小时运行，失败后一分钟重试。停服时完成当前对象的清理后退出。
pub fn start(state: AppState) -> Option<tokio::task::JoinHandle<()>> {
    state.config.cleanup_enabled.then(|| {
        state.background.clone().spawn(async move {
            while !state.shutdown.is_cancelled() {
                let delay = match cleanup_expired_resources(
                    &state,
                    state.config.cleanup_retention_days.get(),
                )
                .await
                {
                    Ok(deleted) => {
                        tracing::info!(deleted, "resource cleanup completed");
                        Duration::from_secs(3600)
                    }
                    Err(_) => {
                        tracing::warn!("resource cleanup will retry in a minute");
                        Duration::from_secs(60)
                    }
                };
                tokio::select!{_=state.shutdown.cancelled()=>break, _=tokio::time::sleep(delay)=>{}}
            }
        })
    })
}
