//! 管理 PostgreSQL 连接池、迁移与种子数据。服务层可在后台重试初始化，并通过就绪探针观察结果。
//! 业务查询通常用 `deleted_at IS NULL` 选择活跃记录，回收站查询显式选择已删除记录。

use std::time::Duration;

use anyhow::{Result, bail};
use sea_orm::{DatabaseConnection, SqlxPostgresConnector};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::sync::watch;

pub mod entities;
pub mod orm;
pub mod route_permissions;
mod seed;
pub mod statement;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

/// 可克隆的连接池及初始化状态。探针需要同时确认数据库可连和初始化成功。
#[derive(Clone)]
pub struct Database {
    /// 供手写 SQL、迁移与种子初始化共用的 PostgreSQL 连接池。
    pub pool: PgPool,
    /// 包装同一个 PgPool 的 SeaORM 连接，可与现有 SQLx 调用并存。
    pub orm: DatabaseConnection,
    route_permissions: Option<std::sync::Arc<route_permissions::Catalog>>,
    migration_error: watch::Sender<Option<String>>,
    auto_migrate: bool,
}

impl Database {
    /// 创建懒连接池并记录待初始化状态，启动阶段无需先建立数据库连接。
    pub fn new(url: &str, auto_migrate: bool) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .acquire_timeout(Duration::from_secs(2))
            .connect_lazy(url)?;
        let initial = Some("数据库等待初始化".to_owned());
        let orm = SqlxPostgresConnector::from_sqlx_postgres_pool(pool.clone());
        Ok(Self {
            pool,
            orm,
            route_permissions: None,
            migration_error: watch::channel(initial).0,
            auto_migrate,
        })
    }

    /// 安装服务端编译出的完整接口目录，独立数据库工具不会把未知路由标记为失效。
    pub fn with_route_permissions(
        mut self,
        catalog: std::sync::Arc<route_permissions::Catalog>,
    ) -> Self {
        self.route_permissions = Some(catalog);
        self
    }
    /// 按配置运行迁移，再写入种子并发布初始化结果。失败后允许服务层重新调用。
    pub async fn initialize(&self) -> Result<()> {
        self.initialize_with_invalidation(
            |_| std::future::ready(Ok(())),
            || std::future::ready(Ok(())),
        )
        .await
    }

    /// 由服务层在种子事务提交前清除受影响账号的快照，并在提交后更新授权缓存版本。
    pub async fn initialize_with_invalidation<
        F: Future<Output = Result<()>> + Send,
        G: Future<Output = Result<()>> + Send,
    >(
        &self,
        before: impl FnOnce(Vec<uuid::Uuid>) -> F + Send,
        after: impl FnOnce() -> G + Send,
    ) -> Result<()> {
        let result: Result<()> = async {
            // SQLx 迁移持有会话级咨询锁。取消初始化时关闭这条连接，使事务和锁都不流入共享池。
            let mut connection = self.pool.acquire().await?;
            connection.close_on_drop();
            if self.auto_migrate {
                MIGRATOR.run_direct(&mut *connection).await?;
            }
            if seed::initialize(&mut connection, self.route_permissions.as_deref(), before).await? {
                after().await?;
            }
            Ok(())
        }
        .await;
        // 将最近一次初始化结果留给就绪探针。首次成功后的 None 也会清除此前重试留下的错误。
        self.migration_error.send_replace(
            result
                .as_ref()
                .err()
                .map(|e| format!("数据库初始化失败: {e}")),
        );
        result?;
        self.ping().await
    }

    /// 执行轻量查询并检查最近一次初始化结果，供就绪探针区分连通与可用。
    pub async fn ping(&self) -> Result<()> {
        // 就绪探针直接在共享池上验证往返，不依赖实体表或迁移完成。
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.pool)
            .await?;
        if let Some(reason) = self.migration_error.borrow().as_ref() {
            bail!("{reason}");
        }
        Ok(())
    }
}

/// 从 1 开始的分页参数，反序列化时将每页条数限制在 1 到 100。
#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PageQuery {
    #[serde(deserialize_with = "page_number")]
    pub page: u32,
    #[serde(deserialize_with = "page_size")]
    pub page_size: u32,
}

impl Default for PageQuery {
    fn default() -> Self {
        Self {
            page: 1,
            page_size: 20,
        }
    }
}

/// 将客户端传入的第 0 页归入首页。
fn page_number<'de, D: Deserializer<'de>>(de: D) -> Result<u32, D::Error> {
    Ok(u32::deserialize(de)?.max(1))
}

/// 将请求的单页条数限制在数据库列表接口允许的范围。
fn page_size<'de, D: Deserializer<'de>>(de: D) -> Result<u32, D::Error> {
    Ok(u32::deserialize(de)?.clamp(1, 100))
}

impl PageQuery {
    /// 使用较宽的整数计算 SQL 偏移量，页号小于 1 时从首行开始。
    pub fn offset(&self) -> i64 {
        i64::from(self.page.saturating_sub(1)) * i64::from(self.page_size)
    }
}

/// 列表结果及其分页信息，total 表示同一筛选条件下的记录总数。
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PageResponse<T> {
    pub data: Vec<T>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pagination_defaults_bounds_and_wire_format() {
        let default: PageQuery = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            (default.page, default.page_size, default.offset()),
            (1, 20, 0)
        );
        let query: PageQuery = serde_json::from_value(json!({"page":3,"pageSize":999})).unwrap();
        assert_eq!((query.page_size, query.offset()), (100, 200));
        let zero: PageQuery = serde_json::from_value(json!({"page":0,"pageSize":0})).unwrap();
        assert_eq!((zero.page, zero.page_size), (1, 1));
        let page = PageResponse {
            data: vec!["item"],
            total: 1,
            page: 1,
            page_size: 20,
        };
        assert_eq!(
            serde_json::to_value(page).unwrap(),
            json!({"data":["item"],"total":1,"page":1,"pageSize":20})
        );
    }
}
