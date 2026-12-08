//! 网站、应用和壁纸合集共享手工排序与动态筛选逻辑。公开查询同时约束合集可见性及成员可见性。

use super::prelude::*;
use crate::modules::query as pg;
use crate::modules::tabs::{
    app::models::App, desktop::models::Wallpaper, website::models::Website,
};
use sea_orm::sea_query::Query;
use sea_orm::sea_query::{SelectStatement, SimpleExpr, extension::postgres::PgFunc};
use sn_db::entities::apps::Column as AppColumn;
use sn_db::entities::websites::Column as WebsiteColumn;
use sn_db::entities::{wallpapers, website_tag_links, website_tags};
use sn_db::orm::SoftDeleteEntity;

/// 动态合集的筛选与排序输入，支持的列和规则取决于成员类型。
#[derive(Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FilterRules {
    pub search: Option<String>,
    pub classify_ids: Vec<Uuid>,
    pub category_ids: Vec<Uuid>,
    pub tag_ids: Vec<Uuid>,
    pub tags: Vec<String>,
    pub wallpaper_types: Vec<String>,
    pub support_icon_mode: Option<bool>,
    pub support_app_mode: Option<bool>,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
    pub limit: Option<u32>,
}
/// 管理端动态预览使用的筛选输入，无须先持久化合集。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Preview {
    pub filter_rules: FilterRules,
}
/// 对外列表使用的合集摘要，成员通过独立接口解析。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicCollection {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub mode: String,
    pub sort_order: i32,
}

/// 为成员类型指定关联表、外键以及公开可见条件，供通用查询使用。
pub trait Content: Record {
    const LINK: &'static str;
    const KEY: &'static str;
    fn visible() -> SimpleExpr;
    fn matching(rules: &FilterRules) -> Condition;
}
impl Content for Website {
    const LINK: &'static str = "website_collection_items";
    const KEY: &'static str = "website_id";
    fn visible() -> SimpleExpr {
        Expr::col(WebsiteColumn::Enabled)
            .eq(true)
            .and(Expr::col(WebsiteColumn::IsPublic).eq(true))
    }
    fn matching(rules: &FilterRules) -> Condition {
        let mut filter = Condition::all();
        if !rules.classify_ids.is_empty() {
            filter = filter.add(
                Expr::col(WebsiteColumn::ClassifyId).eq(PgFunc::any(rules.classify_ids.clone())),
            )
        }
        if !rules.tag_ids.is_empty() {
            let tags = Query::select()
                .column(website_tag_links::Column::WebsiteId)
                .from(website_tag_links::Entity)
                .inner_join(
                    website_tags::Entity,
                    Expr::col(website_tag_links::Column::TagId)
                        .equals((website_tags::Entity, website_tags::Column::Id)),
                )
                .and_where(Expr::col(website_tags::Column::Enabled).eq(true))
                .and_where(website_tags::Entity::active_condition())
                .and_where(
                    Expr::col(website_tag_links::Column::TagId)
                        .eq(PgFunc::any(rules.tag_ids.clone())),
                )
                .to_owned();
            filter = filter.add(Expr::col(WebsiteColumn::Id).in_subquery(tags));
        }
        filter
    }
}
impl Content for App {
    const LINK: &'static str = "app_collection_items";
    const KEY: &'static str = "app_id";
    fn visible() -> SimpleExpr {
        Expr::col(AppColumn::Enabled).eq(true)
    }
    fn matching(rules: &FilterRules) -> Condition {
        let mut filter = Condition::all();
        if !rules.classify_ids.is_empty() {
            filter = filter
                .add(Expr::col(AppColumn::ClassifyId).eq(PgFunc::any(rules.classify_ids.clone())))
        }
        if !rules.tags.is_empty() {
            filter = filter.add(Expr::col(AppColumn::Tags).binary(
                sea_orm::sea_query::extension::postgres::PgBinOper::Overlap,
                rules.tags.clone(),
            ))
        }
        if let Some(value) = rules.support_icon_mode {
            filter = filter.add(Expr::col(AppColumn::SupportIconMode).eq(value))
        }
        if let Some(value) = rules.support_app_mode {
            filter = filter.add(Expr::col(AppColumn::SupportAppMode).eq(value))
        }
        filter
    }
}
impl Content for Wallpaper {
    const LINK: &'static str = "wallpaper_collection_items";
    const KEY: &'static str = "wallpaper_id";
    fn visible() -> SimpleExpr {
        Expr::col(wallpapers::Column::IsActive).eq(true)
    }
    fn matching(rules: &FilterRules) -> Condition {
        let mut filter = Condition::all();
        if !rules.category_ids.is_empty() {
            filter = filter.add(
                Expr::col(wallpapers::Column::CategoryId)
                    .eq(PgFunc::any(rules.category_ids.clone())),
            )
        }
        if !rules.wallpaper_types.is_empty() {
            filter = filter.add(
                Expr::col(wallpapers::Column::WallpaperType)
                    .eq(PgFunc::any(rules.wallpaper_types.clone())),
            )
        }
        filter
    }
}
impl FilterRules {
    /// 校验排序字段与方向后生成静态 SQL 排序片段，同时限制动态规则的返回数。
    fn order<R: Content>(&self) -> Result<(&'static str, Order), AppError> {
        if self.limit.is_some_and(|n| n == 0 || n > 5000)
            || self
                .wallpaper_types
                .iter()
                .any(|t| !matches!(t.as_str(), "image" | "gradient" | "application"))
        {
            return Err(bad("动态规则中的数量或壁纸类型无效"));
        }
        let key = match self.sort_by.as_deref().unwrap_or("sortOrder") {
            "sortOrder" => "sort_order",
            "createdAt" => "created_at",
            "updatedAt" => "updated_at",
            "clickCount" | "click" if R::TABLE == "websites" => "click_count",
            _ => return Err(bad("排序字段无效")),
        };
        let direction = match self.sort_order.as_deref().unwrap_or("asc") {
            "asc" => Order::Asc,
            "desc" => Order::Desc,
            _ => return Err(bad("排序方向无效")),
        };
        Ok((key, direction))
    }
}
/// 保存合集配置并同步手工成员关联，动态规则在保存前校验。
pub async fn save<C: Record, R: Content>(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    mut data: store::Fields,
    ids: Option<Vec<Uuid>>,
) -> Api<C> {
    if let Some(v) = data.get_mut("filter_rules") {
        let rules: FilterRules =
            serde_json::from_value(v.clone()).map_err(|_| bad("动态筛选规则无效"))?;
        rules.order::<R>()?;
        *v = json!(rules);
    }
    let mut tx = store::locked(state, C::TABLE).await?;
    let id = store::save::<C>(&mut tx, id, data, Some(actor)).await?.id();
    let mode: String = pg::build(
        Query::select()
            .column(Alias::new("mode"))
            .from(C::Entity::default())
            .and_where(Expr::col(Alias::new("id")).eq(id)),
    )
    .scalar(&mut *tx)
    .await?;
    if mode == "dynamic" && ids.as_ref().is_some_and(|v| !v.is_empty()) {
        return Err(bad("动态合集不能写入手动成员"));
    }
    if let Some(ids) = ids.or_else(|| (mode == "dynamic").then(Vec::new)) {
        store::replace_links(
            &mut tx,
            R::LINK,
            ("collection_id", id),
            (R::KEY, R::TABLE),
            &ids,
            true,
        )
        .await?;
    }
    let result = store::get(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(result))
}
/// 只列出启用且允许公开的合集，按展示顺序排列。
pub async fn public_list<C: Record>(state: &AppState) -> Api<Vec<PublicCollection>> {
    let mut q = public_query::<C>();
    q.columns(["id", "name", "description", "mode", "sort_order"].map(Alias::new))
        .order_by(Alias::new("sort_order"), Order::Asc)
        .order_by(Alias::new("id"), Order::Asc);
    Ok(Json(pg::build(&q).all(&state.db.pool).await?))
}

/// 公开列表与成员查询使用相同的合集可见条件。
fn public_query<C: Record>() -> SelectStatement {
    let mut q = store::select::<C>();
    q.and_where(Expr::col(Alias::new("enabled")).eq(true))
        .and_where(Expr::col(Alias::new("is_public")).eq(true));
    q
}
/// 对给定规则运行动态成员查询，供管理端查看匹配效果。
pub async fn preview<R: Content>(
    state: &AppState,
    paging: Paging,
    rules: FilterRules,
) -> Api<PageResponse<R>> {
    let (column, direction) = rules.order::<R>()?;
    let mut q = store::select::<R>();
    q.cond_where(R::matching(&rules)).and_where(R::visible());
    if let Some(search) = rules.search {
        q.and_where(pg::contains_text(Expr::col(Alias::new("name")), search));
    }
    q.order_by(Alias::new(column), direction)
        .order_by(Alias::new("id"), Order::Asc);
    store::paged::<R>(
        state,
        paging,
        q,
        Some(i64::from(rules.limit.unwrap_or(200))),
    )
    .await
}
/// 读取目标合集并按其模式选择手工成员顺序或动态筛选规则。
pub async fn items<C: Record, R: Content>(
    state: &AppState,
    id: Uuid,
    paging: Paging,
) -> Api<PageResponse<R>> {
    let (mode, rules): (String, Value) = pg::build(
        public_query::<C>()
            .columns([Alias::new("mode"), Alias::new("filter_rules")])
            .and_where(Expr::col(Alias::new("id")).eq(id)),
    )
    .one(&state.db.pool)
    .await?;
    if mode == "dynamic" {
        return preview(
            state,
            paging,
            serde_json::from_value(rules).map_err(|_| AppError::Internal)?,
        )
        .await;
    }
    let link = Alias::new(R::LINK);
    let mut q = store::select::<R>();
    q.inner_join(
        link.clone(),
        Expr::col((link.clone(), Alias::new(R::KEY)))
            .equals((R::Entity::default(), Alias::new("id"))),
    )
    .and_where(Expr::col((link.clone(), Alias::new("collection_id"))).eq(id))
    .and_where(R::visible())
    .order_by((link, Alias::new("sort_order")), Order::Asc)
    .order_by((R::Entity::default(), Alias::new("id")), Order::Asc);
    store::paged::<R>(state, paging, q, None).await
}
