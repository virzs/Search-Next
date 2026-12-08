//! 缓存四个不依赖登录身份的公开投影。冷读持共享锁，写入在提交前后清理同一缓存键。
use super::{Api, Tx, query::orm_error};
use crate::AppState;
use axum::Json;
use futures_util::future::BoxFuture;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde::{Serialize, de::DeserializeOwned};
use sn_cache::bounded;
use sn_core::error::AppError;
use sqlx::PgConnection;

/// 锁使用独立的两段式键，每项配置的冷读互不影响。
#[derive(Clone, Copy)]
pub(crate) enum PublicCache {
    Project = 1,
    Engines,
    Providers,
    Desktop,
}
impl PublicCache {
    fn key(self) -> &'static str {
        match self {
            Self::Project => "public:project",
            Self::Engines => "public:search-engines",
            Self::Providers => "public:oauth-providers",
            Self::Desktop => "public:desktop",
        }
    }
    /// 只缓存成功的公开 DTO，未配置的默认桌面也可缓存为 JSON null。
    pub async fn read<T: Serialize + DeserializeOwned>(
        &self,
        state: &AppState,
        load: impl for<'c> FnOnce(&'c mut PgConnection) -> BoxFuture<'c, Result<T, AppError>>,
    ) -> Api<T> {
        let key = self.key();
        if let Ok(Some(value)) = bounded(state.cache.get(key)).await
            && let Ok(row) = serde_json::from_str(&value)
        {
            return Ok(Json(row));
        }
        let mut tx = state.db.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock_shared(51521,$1)")
            .bind(*self as i32)
            .execute(&mut *tx)
            .await?;
        let fill = crate::cache_fill::Fill::reserve(&state.cache, key.to_owned()).await;
        let row = load(&mut tx).await?;
        if let Some(fill) = fill {
            fill.publish(&state.cache, &row).await;
        }
        tx.commit().await?;
        Ok(Json(row))
    }
    /// 公共缓存仅含四个固定键。写入持锁期间清除已发布值和未完成回填凭据。
    async fn evict(self, state: &AppState) -> Result<(), AppError> {
        let key = self.key();
        bounded(state.cache.eval::<i32>(
            "return redis.call('DEL',KEYS[1],KEYS[2])",
            &[key, &format!("{key}:fill")],
            &[],
        ))
        .await
        .map_err(|_| AppError::Unavailable("公开配置缓存暂不可用".into()))?;
        Ok(())
    }
    /// 提交前的清理已排除旧值，提交后的重复清理失败无需让客户端重复执行写入。
    async fn after_commit(self, state: &AppState) {
        if self.evict(state).await.is_err() {
            tracing::warn!(key = self.key(), "公开缓存提交后清理延迟");
        }
    }
    /// 提交前删除数据和回填凭据，提交后再次清理。
    pub async fn commit(self, state: &AppState, mut tx: Tx<'_>) -> Result<(), AppError> {
        sqlx::query("SELECT pg_advisory_xact_lock(51521,$1)")
            .bind(self as i32)
            .execute(&mut *tx)
            .await?;
        self.evict(state).await?;
        tx.commit().await?;
        self.after_commit(state).await;
        Ok(())
    }
    /// SeaORM 写事务与 SQLx 冷读使用相同的 PostgreSQL 锁键。
    pub async fn commit_orm(
        self,
        state: &AppState,
        tx: DatabaseTransaction,
    ) -> Result<(), AppError> {
        tx.execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_advisory_xact_lock(51521,$1)",
            [(self as i32).into()],
        ))
        .await
        .map_err(orm_error)?;
        self.evict(state).await?;
        tx.commit().await.map_err(orm_error)?;
        self.after_commit(state).await;
        Ok(())
    }
}
