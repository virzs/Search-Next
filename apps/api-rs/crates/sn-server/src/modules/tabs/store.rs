//! 在通用记录层之上构建 Tabs 列表查询、启用状态切换、分类层级检查与中间表维护。

use super::prelude::*;
use crate::modules::query as pg;
pub(super) use crate::modules::records::*;
use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Alias, Asterisk, Condition, Expr, IntoCondition, Query, SelectStatement};
use sn_db::entities::{website_tag_links, website_tags};
use sn_db::orm::SoftDeleteEntity;
use sqlx::PgConnection;
/// 多类内容列表共用的筛选项，实际可用条件取决于记录声明的列和关系。
#[derive(Default, Serialize, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
pub struct Search {
    /// 管理端按合集成员主键批量读取，单次最多一页。省略时维持普通分页行为。
    #[serde(default, deserialize_with = "member_ids")]
    #[param(value_type=Option<String>)]
    pub ids: Option<Vec<Uuid>>,
    #[serde(alias = "keyword")]
    pub search: Option<String>,
    pub enabled: Option<bool>,
    pub classify_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    pub tag_id: Option<Uuid>,
    #[serde(alias = "type")]
    pub wallpaper_type: Option<String>,
    pub support_app_mode: Option<bool>,
    pub support_icon_mode: Option<bool>,
    pub is_public: Option<bool>,
}
/// 解析逗号分隔的 UUID，拒绝非法条件以免查询无意扩大到全部内容。
fn member_ids<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<Uuid>>, D::Error> {
    let raw = String::deserialize(d)?;
    let ids = raw
        .split(',')
        .map(str::parse)
        .take(101)
        .collect::<Result<Vec<Uuid>, _>>()
        .map_err(serde::de::Error::custom)?;
    if ids.len() > 100 {
        return Err(serde::de::Error::custom("一次最多查询 100 个主键"));
    }
    Ok(Some(ids))
}
/// 可选的目标状态。缺省时反转原值，支持不同管理表单的状态字段名。
#[derive(Default, Deserialize, Validate, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Switch {
    #[serde(alias = "active", alias = "isActive", alias = "isEnabled")]
    pub enabled: Option<bool>,
}
/// 用户输入始终作为独立参数。只为本次提供的筛选项添加条件。
pub(super) fn filter<R: Record>(search: Search) -> Condition {
    let mut scope = Condition::all();
    if let Some(ids) = search.ids {
        scope = scope.add(Expr::col(Alias::new("id")).eq(PgFunc::any(ids)));
    }
    if let Some(keyword) = search.search {
        let name = Expr::col(Alias::new("name"));
        let haystack = if R::TABLE == "websites" {
            use sea_orm::sea_query::extension::postgres::PgExpr;
            name.concatenate(pg::literal(" "))
                .concatenate(Expr::col(Alias::new("url")))
        } else {
            name.into()
        };
        scope = scope.add(pg::contains_text(haystack, keyword));
    }
    if let Some(enabled) = search.enabled
        && let Some(column) = ["enabled", "is_enabled", "is_active"]
            .into_iter()
            .find(|c| R::COLUMNS.contains(c))
    {
        scope = scope.add(Expr::col(Alias::new(column)).eq(enabled));
    }
    for (column, value) in [
        ("classify_id", search.classify_id),
        ("category_id", search.category_id),
    ] {
        if let Some(id) = value
            && R::COLUMNS.contains(&column)
        {
            scope = scope.add(Expr::col(Alias::new(column)).eq(id));
        }
    }
    for (column, value) in [
        ("support_app_mode", search.support_app_mode),
        ("support_icon_mode", search.support_icon_mode),
        ("is_public", search.is_public),
    ] {
        if let Some(flag) = value
            && R::COLUMNS.contains(&column)
        {
            scope = scope.add(Expr::col(Alias::new(column)).eq(flag));
        }
    }
    if R::TABLE == "wallpapers"
        && let Some(kind) = search.wallpaper_type
    {
        scope = scope.add(Expr::col(Alias::new("wallpaper_type")).eq(kind));
    }
    if R::TABLE == "websites"
        && let Some(tag) = search.tag_id
    {
        scope = scope.add(
            Expr::col(Alias::new("id")).in_subquery(
                Query::select()
                    .column(website_tag_links::Column::WebsiteId)
                    .from(website_tag_links::Entity)
                    .inner_join(
                        website_tags::Entity,
                        Expr::col(website_tag_links::Column::TagId)
                            .equals((website_tags::Entity, website_tags::Column::Id)),
                    )
                    .and_where(Expr::col(website_tags::Column::DeletedAt).is_null())
                    .and_where(Expr::col(website_tag_links::Column::TagId).eq(tag))
                    .to_owned(),
            ),
        );
    }
    scope
}

/// 计数和数据页共用 FROM 与筛选条件；合集中存在展示上限时，两者一起截断。
pub(super) async fn paged<R: Record>(
    state: &AppState,
    paging: Paging,
    mut query: SelectStatement,
    cap: Option<i64>,
) -> Api<PageResponse<R>> {
    let mut db = state.db.pool.acquire().await?;
    let mut count_query = query.clone();
    count_query.clear_order_by();
    let count: i64 = pg::build(count_query.expr(Expr::col(Asterisk).count()))
        .scalar(&mut *db)
        .await?;
    let total = cap.map_or(count, |cap| count.min(cap));
    let limit = if cap.is_some() {
        paging.limit().min((total - paging.offset()).max(0))
    } else {
        paging.limit()
    };
    query.limit(limit as u64).offset(paging.offset() as u64);
    Ok(paging.result(
        pg::build(R::project(&mut query)).all(&mut *db).await?,
        total,
    ))
}

/// 分页排序只用于数据页，计数不携带 ORDER BY。
pub(super) async fn page<R: Record>(
    state: &AppState,
    paging: Paging,
    search: Search,
    scope: impl IntoCondition,
) -> Api<PageResponse<R>> {
    let mut query = select::<R>();
    query.cond_where(filter::<R>(search)).cond_where(scope);
    R::order(&mut query);
    paged(state, paging, query, None).await
}

/// 在已有连接中读取活跃内容的完整列表，适用于导出或事务内读回。
pub(super) async fn rows<R: Record>(
    db: &mut PgConnection,
    scope: impl IntoCondition,
) -> Result<Vec<R>, AppError> {
    let mut q = select::<R>();
    q.cond_where(scope);
    R::order(&mut q);
    Ok(pg::build(R::project(&mut q)).all(db).await?)
}
pub(super) async fn all<R: Record>(state: &AppState, scope: impl IntoCondition) -> Api<Vec<R>> {
    Ok(Json(
        rows::<R>(&mut *state.db.pool.acquire().await?, scope).await?,
    ))
}

/// 状态的取反在 UPDATE 内完成，避免并发读后写丢失一次切换。
pub(super) async fn switch<R: Record>(
    state: &AppState,
    actor: Uuid,
    id: Uuid,
    column: &'static str,
    enabled: Option<bool>,
) -> Api<R> {
    let mut tx = state.db.pool.begin().await?;
    let row = switch_in(&mut tx, actor, id, column, enabled).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 在现有事务内切换状态，调用方可在提交时同步处理公开缓存。
pub(super) async fn switch_in<R: Record>(
    db: &mut PgConnection,
    actor: Uuid,
    id: Uuid,
    column: &'static str,
    enabled: Option<bool>,
) -> Result<R, AppError> {
    let col = Alias::new(column);
    let value = enabled.map_or_else(|| Expr::col(col.clone()).not(), Expr::value);
    let mut q = Query::update();
    q.table(R::Entity::default())
        .value(col, value)
        .and_where(Expr::col(Alias::new("id")).eq(id))
        .and_where(R::Entity::active_condition());
    if R::COLUMNS.contains(&"updated_by") {
        q.value(Alias::new("updated_by"), actor);
    }
    pg::build(&q).execute(&mut *db).await?;
    get(db, id).await
}
/// 校验父记录处于活跃状态并沿父链检查，防止建立循环分类。
pub(super) async fn check_parent(
    db: &mut PgConnection,
    table: &'static str,
    id: Option<Uuid>,
    parent: Option<Uuid>,
) -> Result<(), AppError> {
    if let Some(parent) = parent {
        // 递归查询同时检查祖先环和移动后子树的最大深度，动态表名仅来自内部分类定义。
        let query=format!("WITH RECURSIVE ancestors AS (
            SELECT id,parent_id,1 depth FROM {table} WHERE id=$1 AND deleted_at IS NULL
            UNION ALL SELECT c.id,c.parent_id,a.depth+1 FROM {table} c JOIN ancestors a ON a.parent_id=c.id WHERE a.depth<=64
        ), descendants AS (
            SELECT id,1 depth FROM {table} WHERE id=$2 AND deleted_at IS NULL UNION ALL
            SELECT c.id,d.depth+1 FROM {table} c JOIN descendants d ON d.id=c.parent_id WHERE c.deleted_at IS NULL AND d.depth<=64
        ) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=$2) OR
            coalesce((SELECT max(depth) FROM ancestors),0)+coalesce((SELECT max(depth) FROM descendants),1)>64");
        if sqlx::query_scalar::<_, bool>(&query)
            .bind(parent)
            .bind(id)
            .fetch_one(db)
            .await?
        {
            return Err(bad("分类不能成环或超过 64 层"));
        }
    }
    Ok(())
}
/// 在当前事务中替换关联集合，使主记录与中间表一并提交。
pub(super) async fn replace_links(
    db: &mut PgConnection,
    table: &'static str,
    owner: (&'static str, Uuid),
    target: (&'static str, &'static str),
    ids: &[Uuid],
    ordered: bool,
) -> Result<(), AppError> {
    if ids.len() > 5000 {
        return Err(bad("关联数量超出限制"));
    }
    let (owner_col, owner_id) = owner;
    let (col, source) = target;
    // 对有效目标加共享锁，确保校验与写入之间不会被软删除。重复 ID 的数量不相等。
    let count = pg::locked_ids(Alias::new(source), ids)
        .scalar::<i64>(&mut *db)
        .await?;
    if count as usize != ids.len() {
        return Err(bad("关联项重复或已删除"));
    }
    pg::build(
        Query::delete()
            .from_table(Alias::new(table))
            .and_where(Expr::col(Alias::new(owner_col)).eq(owner_id)),
    )
    .execute(&mut *db)
    .await?;
    if !ids.is_empty() {
        let mut select = Query::select();
        select.expr(Expr::value(owner_id)).expr(pg::unnest_ids(ids));
        let mut columns = vec![Alias::new(owner_col), Alias::new(col)];
        if ordered {
            columns.push(Alias::new("sort_order"));
            select.expr(pg::positions(ids.len()));
        }
        let mut insert = Query::insert();
        insert
            .into_table(Alias::new(table))
            .columns(columns)
            .select_from(select)
            .expect("关联列与投影匹配");
        pg::build(&insert).execute(db).await?;
    }
    Ok(())
}
