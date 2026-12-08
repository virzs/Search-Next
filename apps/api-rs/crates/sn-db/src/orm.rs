//! SeaORM 查询约定。业务代码可将同一条查询交给共享连接或事务执行。

use crate::{Database, PageQuery, PageResponse};
use sea_orm::sea_query::SimpleExpr;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait,
    PaginatorTrait, QueryFilter, Select, TransactionTrait,
};

impl Database {
    /// 借用 SQLx 池对应的 ORM 连接，沿用同一组连接上限、超时与会话配置。
    pub fn orm(&self) -> &DatabaseConnection {
        &self.orm
    }

    /// 从共享连接池开始 SeaORM 事务，由调用方决定提交或回滚。
    pub async fn begin_orm_tx(&self) -> Result<DatabaseTransaction, DbErr> {
        self.orm.begin().await
    }
}

/// 仅由含 deleted_at 的实体实现，为普通列表和回收站提供互补的查询范围。
pub trait SoftDeleteEntity: EntityTrait {
    /// 当前实体实际映射到 deleted_at 的列。
    const DELETED_AT: Self::Column;

    /// 未删除条件，也可直接用于已有查询或关联表的过滤。
    fn active_condition() -> SimpleExpr {
        Self::DELETED_AT.is_null()
    }

    /// 已软删除条件，可复用于回收站的查询、计数和恢复操作。
    fn deleted_condition() -> SimpleExpr {
        Self::DELETED_AT.is_not_null()
    }

    /// 构造仅包含未删除行的查询，可继续追加业务筛选与排序。
    fn active() -> Select<Self> {
        Self::find().filter(Self::active_condition())
    }

    /// 构造仅包含回收站记录的查询。
    fn deleted() -> Select<Self> {
        Self::find().filter(Self::deleted_condition())
    }
}

/// 对已筛选的查询计数并取页，页号从 1 开始，每页限制为 1 到 100 条。
/// 调用方应指定稳定的排序。需要一致快照时可传入相应隔离级别的事务。
pub async fn paginate<E, C>(
    query: Select<E>,
    db: &C,
    paging: &PageQuery,
) -> Result<PageResponse<E::Model>, DbErr>
where
    E: EntityTrait,
    E::Model: Sync,
    C: ConnectionTrait,
{
    let page = paging.page.max(1);
    let page_size = paging.page_size.clamp(1, 100);
    let paginator = query.paginate(db, u64::from(page_size));
    let total = i64::try_from(paginator.num_items().await?)
        .map_err(|_| DbErr::Custom("分页记录数超出范围".into()))?;
    let data = paginator.fetch_page(u64::from(page - 1)).await?;
    Ok(PageResponse {
        data,
        total,
        page,
        page_size,
    })
}
