//! 面向 HTTP 业务投影的分页、PostgreSQL 表达式和错误映射。
use super::{Api, Paging};
use crate::AppState;
use sea_orm::sea_query::{
    Alias, Asterisk, Expr, Func, FunctionCall, IntoTableRef, Query, SelectStatement, SimpleExpr,
    extension::postgres::PgFunc,
};
use sea_orm::{
    DbErr, EntityTrait, FromQueryResult, PaginatorTrait, PrimaryKeyTrait, QueryFilter, RuntimeErr,
    Select,
};
use sn_core::error::AppError;
pub(super) use sn_db::statement::{Built, build, insert};
use sn_db::{
    PageQuery, PageResponse,
    orm::{SoftDeleteEntity, paginate},
};
use sqlx::{FromRow, postgres::PgRow};
use uuid::Uuid;

/// PostgreSQL 的空值安全比较，用于可空字段的乐观更新与唯一范围匹配。
pub(super) fn null_safe_eq(
    left: impl Into<SimpleExpr>,
    right: impl Into<SimpleExpr>,
) -> SimpleExpr {
    Expr::cust_with_exprs("$1 IS NOT DISTINCT FROM $2", [left.into(), right.into()])
}

/// 标量子查询保留独立的参数绑定与外层相关列。
pub(super) fn subquery(select: SelectStatement) -> SimpleExpr {
    SimpleExpr::SubQuery(None, Box::new(select.into_sub_query_statement()))
}

/// PostgreSQL ARRAY(SELECT ...) 在没有成员时返回空数组，并保留子查询指定的顺序。
pub(super) fn array_subquery(select: SelectStatement) -> SimpleExpr {
    Expr::cust_with_expr("ARRAY $1", subquery(select))
}

/// 固定的 SQL 文本常量保留 PostgreSQL 的上下文类型推断，例如 JSONB 默认值。
pub(super) fn literal(value: &'static str) -> SimpleExpr {
    SimpleExpr::Constant(value.into())
}

/// 按不区分大小写的字面子串搜索，输入中的 % 和 _ 不充当通配符。
pub(super) fn contains_text(haystack: impl Into<SimpleExpr>, needle: String) -> SimpleExpr {
    use sea_orm::sea_query::extension::postgres::PgExpr;
    // LIKE 的转义符本身也要先转义，保留原接口对用户输入的字面子串语义。
    let needle = needle
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    haystack.into().ilike(format!("%{needle}%"))
}

/// 将 ORM 的驱动错误交回既有 HTTP 映射，保留唯一约束、外键和连接池错误的语义。
pub(super) fn orm_error(error: DbErr) -> AppError {
    match error {
        DbErr::Conn(RuntimeErr::SqlxError(e))
        | DbErr::Query(RuntimeErr::SqlxError(e))
        | DbErr::Exec(RuntimeErr::SqlxError(e)) => e.into(),
        DbErr::RecordNotFound(_) | DbErr::RecordNotUpdated => AppError::NotFound,
        DbErr::ConnectionAcquire(_) => AppError::Unavailable("数据库暂不可用".into()),
        other => {
            tracing::error!(error = %other, "ORM operation failed");
            AppError::Internal
        }
    }
}

/// 实体分页保留业务 DTO 的序列化约定，使用调用方提供的稳定排序。
pub(super) async fn entity_page<E, T>(
    state: &AppState,
    paging: &Paging,
    query: Select<E>,
) -> Api<PageResponse<T>>
where
    E: EntityTrait,
    E::Model: Sync,
    T: TryFrom<E::Model>,
{
    let page = paginate(
        query,
        state.db.orm(),
        &PageQuery {
            page: paging.page.unwrap_or(1),
            page_size: paging.limit() as u32,
        },
    )
    .await
    .map_err(orm_error)?;
    Ok(paging.result(
        page.data
            .into_iter()
            .map(T::try_from)
            .collect::<Result<_, _>>()
            .map_err(|_| AppError::Internal)?,
        page.total,
    ))
}

/// 通过受影响行数区分首次软删除与目标缺失，时间使用数据库事务时钟。
pub(super) async fn soft_delete<E>(state: &AppState, id: Uuid) -> Result<(), AppError>
where
    E: SoftDeleteEntity,
    E::PrimaryKey: PrimaryKeyTrait<ValueType = Uuid>,
{
    let updated = E::update_many()
        .col_expr(E::DELETED_AT, Expr::current_timestamp().into())
        .filter(E::active_condition())
        .filter(Expr::col(Alias::new("id")).eq(id))
        .exec(state.db.orm())
        .await
        .map_err(orm_error)?;
    if updated.rows_affected == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// 一次数组绑定展开全部主键，批量关联写入的 SQL 大小与成员数量无关。
pub(super) fn unnest_ids(ids: &[Uuid]) -> FunctionCall {
    Func::cust(Alias::new("unnest")).arg(ids.to_vec())
}

/// 与同一 SELECT 中的 UNNEST 一一对应，生成从零开始的顺序。
pub(super) fn positions(length: usize) -> FunctionCall {
    Func::cust(Alias::new("generate_series"))
        .arg(0)
        .arg(length as i32 - 1)
}
/// 在共享锁内统计活跃目标，与输入长度比较可同时拒绝重复和不存在的 ID。
pub(super) fn locked_ids(table: impl IntoTableRef, ids: &[Uuid]) -> Built {
    let rows = Query::select()
        .column(Alias::new("id"))
        .from(table)
        .and_where(Expr::col(Alias::new("id")).eq(PgFunc::any(ids.to_vec())))
        .and_where(Expr::col(Alias::new("deleted_at")).is_null())
        .lock_shared()
        .to_owned();
    build(
        Query::select()
            .expr(Expr::col(Asterisk).count())
            .from_subquery(rows, Alias::new("valid")),
    )
}

/// 直接在共享 ORM 连接上统计并读取 DTO 投影，查询保留调用方给出的筛选与排序。
pub(super) async fn projection_page<E, T>(
    state: &AppState,
    paging: &Paging,
    query: Select<E>,
) -> Api<PageResponse<T>>
where
    E: EntityTrait,
    T: FromQueryResult + Send + Sync,
{
    let pages = query
        .into_model::<T>()
        .paginate(state.db.orm(), paging.limit() as u64);
    let total = pages.num_items().await.map_err(orm_error)?;
    let rows = pages
        .fetch_page(u64::from(paging.page.unwrap_or(1).max(1) - 1))
        .await
        .map_err(orm_error)?;
    Ok(paging.result(rows, total as i64))
}

/// PostgreSQL 的过滤聚合在一个扫描中计算互相独立的统计指标。
pub(super) fn count_if(test: SimpleExpr) -> SimpleExpr {
    Expr::cust_with_expr("count(*) FILTER (WHERE $1)", test)
}

/// 用相同的 FROM、关联和条件统计总数；派生投影和排序只用于数据页。
pub(super) async fn page<T>(
    state: &AppState,
    paging: &Paging,
    mut data: SelectStatement,
) -> Api<PageResponse<T>>
where
    T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
{
    let mut db = state.db.pool.acquire().await?;
    let mut count = data.clone();
    count
        .clear_order_by()
        .clear_selects()
        .expr(Expr::col(Asterisk).count());
    let total = build(&count).scalar(&mut *db).await?;
    data.limit(paging.limit() as u64)
        .offset(paging.offset() as u64);
    Ok(paging.result(build(&data).all(&mut *db).await?, total))
}
