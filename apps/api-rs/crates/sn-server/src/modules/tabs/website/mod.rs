//! 维护目录、所有者和标签关系，分别提供管理、个人与公开视图。导入按业务键匹配，逐行报告创建、更新或恢复。
use crate::modules::query as pg;
use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Expr, ExprTrait, Func, Order, Query};
use sn_db::entities::website_classifies::Column as CategoryColumn;
use sn_db::entities::websites::Column as WebsiteColumn;
use sn_db::entities::{website_classifies, website_tags, websites as websites_table};

mod classify;
mod collection;
pub(crate) mod models;
mod parse;
mod tag;
use crate::modules::tabs::{imports::*, prelude::*};
use models::*;

/// 分页列出活跃的网站记录。
#[utoipa::path(
    get, path = "/tabs/website", tag = "websites", operation_id = "websites_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Website>)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"查询网站列表","legacy":"website.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<Website>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取网站详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/website/{id}", tag = "websites", operation_id = "websites_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Website)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"查询网站详情","legacy":"website.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Website> {
    store::detail(&state, id).await
}
/// 校验输入后创建网站记录。
#[utoipa::path(
    post, path = "/tabs/website", tag = "websites", operation_id = "websites_create",
    request_body = WebsiteInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Website)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"新增网站","legacy":"website.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WebsiteInput>,
) -> Api<Website> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的网站记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/website/{id}", tag = "websites", operation_id = "websites_update",
    params(("id" = Uuid, Path)),
    request_body = WebsiteInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Website)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"修改网站","legacy":"website.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WebsiteInput>,
) -> Api<Website> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的网站记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/website/{id}", tag = "websites", operation_id = "websites_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"删除网站","legacy":"website.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 校验网站字段与关联目标，在同一事务内保存网站及标签关系。
async fn write(
    db: &mut sqlx::PgConnection,
    actor: Uuid,
    id: Option<Uuid>,
    mut input: WebsiteInput,
) -> Result<Website, AppError> {
    if let Some(url) = input.url.as_mut() {
        *url = super::outbound::url(url)?.to_string();
    }
    let tags = input.tag_ids.take();
    let mut fields = store::fields(input)?;
    if id.is_none() {
        fields.insert("owner_user_id".into(), json!(actor));
    }
    let row = store::save::<Website>(db, id, fields, Some(actor)).await?;
    if let Some(tags) = tags {
        store::replace_links(
            db,
            "website_tag_links",
            ("website_id", row.id),
            ("tag_id", "website_tags"),
            &tags,
            false,
        )
        .await?;
    }
    store::get(db, row.id).await
}
/// 在事务内校验并保存网站，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: WebsiteInput,
) -> Api<Website> {
    let mut tx = store::locked(state, "websites").await?;
    let row = write(&mut tx, actor, id, input).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 执行网站的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, "websites").await?;
    store::remove::<Website>(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}
/// 分页展示启用且公开的网站，并应用目录筛选。
#[utoipa::path(
    get, path = "/tabs/website/public", tag = "websites", operation_id = "websites_public",
    params(Paging,Search),
    responses((status = 200, body = PageResponse<Website>))
)]
async fn public(
    State(state): State<AppState>,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<Website>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("enabled"))
            .eq(true)
            .and(Expr::col(Alias::new("is_public")).eq(true)),
    )
    .await
}
/// 分页读取启用的网站，其中包括公开条目以及当前账号自己的私有条目。
#[utoipa::path(
    get, path = "/tabs/website/user", tag = "websites", operation_id = "websites_user",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Website>)),
    extensions(("x-rbac" = json!({"group":"tabs.user_catalog","name":"浏览用户网站目录","userDefault":true})))
)]
async fn user(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<Website>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("enabled")).eq(true).and(
            Expr::col(Alias::new("is_public"))
                .eq(true)
                .or(Expr::col(Alias::new("owner_user_id")).eq(grants.subject)),
        ),
    )
    .await
}
/// 将网站查询限定到当前账号拥有的记录。
#[utoipa::path(
    get, path = "/tabs/website/my", tag = "websites", operation_id = "websites_mine",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Website>)),
    extensions(("x-rbac" = json!({"group":"tabs.user_catalog","name":"查询我的网站","userDefault":true})))
)]
async fn mine(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<Website>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("owner_user_id")).eq(grants.subject),
    )
    .await
}
/// 从启用且公开的网站中按点击量选取前 50 条。
#[utoipa::path(
    get, path = "/tabs/website/top50", tag = "websites", operation_id = "websites_top",
    responses((status = 200, body = Vec<Website>))
)]
async fn top(State(state): State<AppState>) -> Api<Vec<Website>> {
    let mut query = store::select::<Website>();
    query
        .and_where(Expr::col(WebsiteColumn::Enabled).eq(true))
        .and_where(Expr::col(WebsiteColumn::IsPublic).eq(true))
        .order_by(WebsiteColumn::ClickCount, Order::Desc);
    Website::order(&mut query);
    query.limit(50);
    Ok(Json(
        pg::build(Website::project(&mut query))
            .all(&state.db.pool)
            .await?,
    ))
}
/// 批量更改公开状态的网站 ID 集合和目标值。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Visibility {
    #[validate(length(min = 1, max = 1000))]
    ids: Vec<Uuid>,
    is_public: bool,
}
/// 批量设置指定网站的公开状态。
#[utoipa::path(
    put, path = "/tabs/website/public", tag = "websites", operation_id = "websites_visibility",
    request_body = Visibility,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"批量修改网站公开状态","legacy":"website.manage"})))
)]
async fn visibility(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<Visibility>,
) -> Result<StatusCode, AppError> {
    let mut tx = store::locked(&state, "websites").await?;
    let n = pg::build(
        Query::update()
            .table(websites_table::Entity)
            .value(WebsiteColumn::IsPublic, Expr::value(input.is_public))
            .value(WebsiteColumn::UpdatedBy, Expr::value(grants.subject))
            .and_where(
                Expr::col(WebsiteColumn::Id).eq(PgFunc::any(Expr::value(input.ids.to_vec()))),
            )
            .and_where(Expr::col(WebsiteColumn::DeletedAt).is_null()),
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n as usize != input.ids.len() {
        return Err(bad("网站不存在或重复"));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 用于导入导出的单站点字段，以稳定的内容标识匹配目标。
#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct SiteTransfer {
    #[serde(flatten)]
    site: WebsiteInput,
    classify_path: Option<Vec<String>>,
    tag_names: Option<Vec<String>>,
}
/// 导出活跃站点及导入所需字段，生成带版本的 JSON 包。
#[utoipa::path(
    get, path = "/tabs/website/export", tag = "websites", operation_id = "websites_export",
    security(("bearerAuth" = [])),
    responses((status = 200, body = ExportBundle<SiteTransfer>)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"导出网站","legacy":"website.manage"})))
)]
async fn export(
    State(state): State<AppState>,
    _grants: UserPermissions,
) -> Api<ExportBundle<SiteTransfer>> {
    let mut tx = state.db.pool.begin().await?;
    // 导出包含多次关联查询，显式开启可重复读只读事务使它们看到同一份快照。
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let sites = store::rows::<Website>(&mut tx, Condition::all()).await?;
    let tags = pg::build(
        Query::select()
            .columns([website_tags::Column::Id, website_tags::Column::Name])
            .from(website_tags::Entity)
            .and_where(Expr::col(website_tags::Column::DeletedAt).is_null()),
    )
    .all::<(Uuid, String)>(&mut *tx)
    .await?
    .into_iter()
    .collect::<std::collections::HashMap<_, _>>();
    let categories = pg::build(
        Query::select()
            .columns([
                CategoryColumn::Id,
                CategoryColumn::Name,
                CategoryColumn::ParentId,
            ])
            .from(website_classifies::Entity)
            .and_where(Expr::col(CategoryColumn::DeletedAt).is_null()),
    )
    .all::<(Uuid, String, Option<Uuid>)>(&mut *tx)
    .await?
    .into_iter()
    .map(|(id, n, p)| (id, (n, p)))
    .collect::<std::collections::HashMap<_, _>>();
    tx.commit().await?;
    let mut items = Vec::new();
    for site in sites {
        let mut path = Vec::new();
        let mut current = site.classify_id;
        while let Some((name, parent)) = current.and_then(|id| categories.get(&id)) {
            path.push(name.clone());
            current = *parent;
            if path.len() > categories.len() {
                return Err(AppError::Internal);
            }
        }
        path.reverse();
        items.push(SiteTransfer {
            classify_path: Some(path),
            tag_names: Some(
                site.tag_ids
                    .iter()
                    .filter_map(|id| tags.get(id).cloned())
                    .collect(),
            ),
            site: WebsiteInput {
                classify_id: Some(site.classify_id),
                tag_ids: Some(site.tag_ids.clone()),
                name: Some(site.name),
                url: Some(site.url),
                description: Some(site.description),
                icon: Some(site.icon),
                theme_color: Some(site.theme_color),
                enabled: Some(site.enabled),
                is_public: Some(site.is_public),
                sort_order: Some(site.sort_order),
            },
        });
    }
    Ok(Json(ExportBundle::new("website", items)))
}
/// 在单行事务内匹配业务键并新增、更新或恢复一个网站。
async fn import_one(state: &AppState, actor: Uuid, raw: Value) -> Result<Action, AppError> {
    let mut item: SiteTransfer =
        serde_json::from_value(raw).map_err(|_| bad("网站导入字段无效"))?;
    let url = super::outbound::url(
        item.site
            .url
            .as_deref()
            .ok_or_else(|| bad("缺少网站 URL"))?,
    )?
    .to_string();
    let mut tx = store::locked(state, "websites").await?;
    let (id, action) = target::<Website>(&mut tx, "url", &url, false).await?;
    let known_category = if let Some(Some(category)) = item.site.classify_id {
        pg::build(
            Query::select().expr(Expr::exists(
                Query::select()
                    .expr(Expr::value(1))
                    .from(website_classifies::Entity)
                    .and_where(Expr::col(CategoryColumn::Id).eq(category))
                    .and_where(Expr::col(CategoryColumn::DeletedAt).is_null())
                    .to_owned(),
            )),
        )
        .scalar::<bool>(&mut *tx)
        .await?
    } else {
        false
    };
    if let Some(path) = item.classify_path
        && !known_category
    {
        if path.len() > 64 {
            return Err(bad("分类层级过深"));
        }
        store::lock(&mut tx, "website_classifies").await?;
        let mut parent: Option<Uuid> = None;
        for name in path {
            let found = pg::build(
                Query::select()
                    .column(CategoryColumn::Id)
                    .from(website_classifies::Entity)
                    .and_where(
                        Func::lower(Expr::col(CategoryColumn::Name))
                            .eq(Func::lower(Expr::value(name.to_owned()))),
                    )
                    .and_where(pg::null_safe_eq(
                        Expr::col(CategoryColumn::ParentId),
                        Expr::value(parent),
                    ))
                    .and_where(Expr::col(CategoryColumn::DeletedAt).is_null())
                    .order_by(CategoryColumn::Id, Order::Asc)
                    .limit(1),
            )
            .optional_scalar(&mut *tx)
            .await?;
            parent = Some(match found {
                Some(id) => id,
                None => {
                    store::save::<WebsiteClassify>(
                        &mut tx,
                        None,
                        store::fields(json!({"name":name,"parentId":parent}))?,
                        Some(actor),
                    )
                    .await?
                    .id
                }
            });
        }
        item.site.classify_id = Some(parent);
    }
    if let Some(names) = item.tag_names {
        let mut tags = Vec::new();
        for name in names {
            tags.push(tag::find_or_create(&mut tx, actor, &name).await?)
        }
        item.site.tag_ids = Some(tags);
    }
    write(&mut tx, actor, id, item.site).await?;
    tx.commit().await?;
    Ok(action)
}
/// 校验导入包后逐行处理，返回成功动作与失败原因。
#[utoipa::path(
    post, path = "/tabs/website/import", tag = "websites", operation_id = "websites_import",
    request_body = ImportBundle,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ImportReport)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"导入网站","legacy":"website.manage"})))
)]
async fn import(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ImportBundle>,
) -> Api<ImportReport> {
    input.check("website")?;
    let mut report = ImportReport::default();
    for item in input.items {
        let key = item["url"].as_str().unwrap_or("").to_owned();
        report.record(&key, import_one(&state, grants.subject, item).await);
    }
    Ok(Json(report))
}

/// 合并网站目录、标签分类、合集及元数据解析路由。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(classify::router())
        .merge(tag::router())
        .merge(parse::router())
        .merge(collection::router())
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(public))
        .routes(routes!(user))
        .routes(routes!(mine))
        .routes(routes!(top))
        .routes(routes!(visibility))
        .routes(routes!(export))
        .routes(routes!(import))
}
