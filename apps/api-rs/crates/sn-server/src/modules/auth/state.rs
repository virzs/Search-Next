//! 认证与授权共用账号快照。冷读持身份共享锁直至回填结束，写事务先清缓存再提交。
use super::super::{Tx, query as pg};
use crate::AppState;
use sea_orm::sea_query::{Expr, Query};
use serde::{Deserialize, Serialize};
use sn_cache::bounded;
use sn_core::error::AppError;
use sn_db::entities::users::{Column as C, Entity};
use uuid::Uuid;

/// 只缓存鉴权所需的三项数据；账号禁用与软删除都使 active 为假。
#[derive(Deserialize, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountState {
    /// 与访问令牌中的会话版本比较。
    pub session_version: i32,
    /// 与用户授权快照的版本共同校验。
    pub rbac_version: i64,
    /// 同时满足正常状态、启用和未删除。
    pub active: bool,
}

/// 冷读与角色修改、账号停用和改密遵循同一把数据库事务锁。
pub(crate) async fn read_tx(state: &AppState) -> Result<Tx<'_>, AppError> {
    let mut tx = state.db.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock_shared(5152001)")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// 在调用方持有的身份锁内读取并回填，Redis 不可用时仍以数据库结果为准。
pub(crate) async fn load(
    state: &AppState,
    tx: &mut Tx<'_>,
    id: Uuid,
) -> Result<AccountState, AppError> {
    let fill = crate::cache_fill::Fill::reserve(&state.cache, format!("auth:state:{id}")).await;
    let row: AccountState = pg::build(
        Query::select()
            .columns([C::SessionVersion, C::RbacVersion])
            .expr_as(
                Expr::col(C::Status)
                    .eq(1)
                    .and(Expr::col(C::Enabled).eq(true))
                    .and(Expr::col(C::DeletedAt).is_null()),
                sea_orm::sea_query::Alias::new("active"),
            )
            .from(Entity)
            .and_where(Expr::col(C::Id).eq(id)),
    )
    .optional(&mut **tx)
    .await?
    .ok_or(AppError::Unauthorized)?;
    if let Some(fill) = fill {
        fill.publish(&state.cache, &row).await;
    }
    Ok(row)
}

/// 命中快照时直接返回；缺失、数据损坏或缓存故障时从 PostgreSQL 读取。
pub(crate) async fn get(state: &AppState, id: Uuid) -> Result<AccountState, AppError> {
    if let Ok(Some(json)) = bounded(state.cache.get(&format!("auth:state:{id}"))).await
        && let Ok(row) = serde_json::from_str(&json)
    {
        return Ok(row);
    }
    let mut tx = read_tx(state).await?;
    let row = load(state, &mut tx, id).await?;
    tx.commit().await?;
    Ok(row)
}

/// 分批清除受影响账号，避免大角色变更逐人往返 Redis。
pub async fn invalidate_permissions(state: &AppState, users: &[Uuid]) -> Result<(), AppError> {
    for chunk in users.chunks(256) {
        let keys: Vec<_> = chunk
            .iter()
            .flat_map(|id| {
                [
                    format!("auth:state:{id}"),
                    format!("rbac:user:{id}"),
                    format!("auth:state:{id}:fill"),
                    format!("rbac:user:{id}:fill"),
                ]
            })
            .collect();
        let refs: Vec<_> = keys.iter().map(String::as_str).collect();
        bounded(
            state
                .cache
                .eval::<i64>("return redis.call('DEL',unpack(KEYS))", &refs, &[]),
        )
        .await
        .map_err(|_| AppError::Unavailable("授权缓存暂不可用".into()))?;
    }
    Ok(())
}
/// 在身份写锁内登记待发布的权限变更。进程在提交后退出时，下一次冷读也能完成发布。
pub(crate) async fn prepare(
    state: &AppState,
    ids: &[Uuid],
    definitions: bool,
) -> Result<(), AppError> {
    invalidate_permissions(state, ids).await?;
    if definitions {
        bounded(state.cache.eval::<i64>(
            "return redis.call('INCR',KEYS[1])",
            &["rbac:pending"],
            &[],
        ))
        .await
        .map_err(|_| AppError::Unavailable("权限版本暂不可用".into()))?;
    }
    Ok(())
}

/// 原子发布所有待处理的变更。同一份变更经提交回调和冷读重试也只计入一次。
pub(crate) async fn epoch(state: &AppState) -> anyhow::Result<i64> {
    const PUBLISH: &str = r"
        local n = tonumber(redis.call('GET',KEYS[2]) or '0')
        if n > 0 then
            redis.call('INCRBY', KEYS[1], n)
            redis.call('DEL',KEYS[2])
        end
        return tonumber(redis.call('GET',KEYS[1]) or '0')";
    bounded(
        state
            .cache
            .eval(PUBLISH, &["rbac:epoch", "rbac:pending"], &[]),
    )
    .await
}

/// 提交后的清理允许重试。提交前已删除旧值，冷读在待发布标记清除前不会信任旧权限。
pub(crate) async fn published(state: &AppState, ids: &[Uuid], definitions: bool) {
    if invalidate_permissions(state, ids).await.is_err() {
        tracing::warn!("账号缓存提交后清理延迟");
    }
    if definitions && epoch(state).await.is_err() {
        tracing::warn!("权限版本将在下一次冷读时发布");
    }
}

/// 提交前清除旧快照，冷读会等到本事务结束。即使进程在提交后退出，旧快照也无法继续放行。
pub(crate) async fn commit(
    state: &AppState,
    tx: Tx<'_>,
    ids: &[Uuid],
    definitions: bool,
) -> Result<(), AppError> {
    prepare(state, ids, definitions).await?;
    tx.commit().await?;
    published(state, ids, definitions).await;
    Ok(())
}
