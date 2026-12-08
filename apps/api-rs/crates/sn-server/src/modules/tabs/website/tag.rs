//! 维护标签和网站的中间表关联，提供不区分名称大小写的快速创建及批量状态设置。
use crate::modules::query as pg;
use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Expr, OnConflict, Query};
use sn_db::entities::website_tag_links::Column as TagLinkColumn;
use sn_db::entities::{website_tag_links, website_tags};

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的网站标签记录。
#[utoipa::path(
    get, path = "/tabs/website-tag", tag = "website_tag", operation_id = "website_tag_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WebsiteTag>)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"查询网站标签列表","legacy":"website.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WebsiteTag>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取网站标签详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/website-tag/{id}", tag = "website_tag", operation_id = "website_tag_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteTag)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"查询网站标签详情","legacy":"website.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<WebsiteTag> {
    store::detail(&state, id).await
}
/// 校验输入后创建网站标签记录。
#[utoipa::path(
    post, path = "/tabs/website-tag", tag = "website_tag", operation_id = "website_tag_create",
    request_body = WebsiteTagInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteTag)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"新增网站标签","legacy":"website.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WebsiteTagInput>,
) -> Api<WebsiteTag> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的网站标签记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/website-tag/{id}", tag = "website_tag", operation_id = "website_tag_update",
    params(("id" = Uuid, Path)),
    request_body = WebsiteTagInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteTag)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"修改网站标签","legacy":"website.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WebsiteTagInput>,
) -> Api<WebsiteTag> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的网站标签记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/website-tag/{id}", tag = "website_tag", operation_id = "website_tag_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"删除网站标签","legacy":"website.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存网站标签，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: WebsiteTagInput,
) -> Api<WebsiteTag> {
    let mut tx = store::locked(state, "website_tags").await?;
    let row = store::save(&mut tx, id, store::fields(input)?, Some(actor)).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 执行网站标签的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, "website_tags").await?;
    store::remove::<WebsiteTag>(&mut tx, id).await?;
    pg::build(
        Query::delete()
            .from_table(website_tag_links::Entity)
            .and_where(Expr::col(TagLinkColumn::TagId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
/// 为用户入口返回启用的标签。
#[utoipa::path(
    get, path = "/tabs/website-tag/user", tag = "website_tag", operation_id = "website_tag_user",
    security(("bearerAuth"=[])),
    params(Paging,Search),
    responses((status = 200, body = PageResponse<WebsiteTag>)),
    extensions(("x-rbac" = json!({"group":"tabs.user_catalog","name":"浏览网站标签","userDefault":true})))
)]
async fn user(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WebsiteTag>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("enabled")).eq(true),
    )
    .await
}
/// 读取活跃标签全集，供管理端选择。
#[utoipa::path(
    get, path = "/tabs/website-tag/all", tag = "website_tag", operation_id = "website_tag_all",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<WebsiteTag>)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"读取全部网站标签选项","legacy":"website.manage"})))
)]
async fn all(State(state): State<AppState>, _grants: UserPermissions) -> Api<Vec<WebsiteTag>> {
    store::all(&state, Condition::all()).await
}
/// 按输入条件查询标签，供名称检索与选择器使用。
#[utoipa::path(
    get, path = "/tabs/website-tag/search", tag = "website_tag", operation_id = "website_tag_search",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WebsiteTag>)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"搜索网站标签","legacy":"website.manage"})))
)]
async fn search(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WebsiteTag>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按名称取得或新建标签的输入。
#[derive(Deserialize, Validate, ToSchema)]
struct QuickTag {
    #[validate(length(min = 1, max = 100))]
    name: String,
}
/// 在事务内查找名称匹配的活跃标签，缺失时创建。
pub(super) async fn find_or_create(
    db: &mut sqlx::PgConnection,
    actor: Uuid,
    name: &str,
) -> Result<Uuid, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(bad("标签名称不能为空"));
    }
    // 按活跃标签的名称表达式索引消除并发重复，并在创建或冲突时返回同一标签主键。
    Ok(sqlx::query_scalar(
        "
        INSERT INTO website_tags(id, name, created_by)
        VALUES($1,$2,$3) ON CONFLICT (lower(name))
        WHERE deleted_at IS NULL DO
            UPDATE
            SET name=website_tags.name RETURNING id
    ",
    )
    .bind(new_id())
    .bind(name)
    .bind(actor)
    .fetch_one(db)
    .await?)
}
/// 复用已有同名标签或添加新标签，返回实际记录。
#[utoipa::path(
    post, path = "/tabs/website-tag/quick", tag = "website_tag", operation_id = "website_tag_quick",
    request_body = QuickTag,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteTag)),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"快速创建网站标签","legacy":"website.manage"})))
)]
async fn quick(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<QuickTag>,
) -> Api<WebsiteTag> {
    let mut tx = state.db.pool.begin().await?;
    let id = find_or_create(&mut tx, grants.subject, &input.name).await?;
    let row = store::get(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 批量启停标签所需的主键集合和目标状态。
#[derive(Deserialize, Validate, ToSchema)]
struct BatchTags {
    #[validate(length(min = 1, max = 1000))]
    ids: Vec<Uuid>,
    enabled: bool,
}
/// 将指定标签统一更新到请求的启用状态。
#[utoipa::path(
    put, path = "/tabs/website-tag/batch-status", tag = "website_tag", operation_id = "website_tag_batch",
    request_body = BatchTags,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"批量设置标签状态","legacy":"website.manage"})))
)]
async fn batch(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<BatchTags>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.db.pool.begin().await?;
    let n = pg::build(
        Query::update()
            .table(website_tags::Entity)
            .value(website_tags::Column::Enabled, Expr::value(input.enabled))
            .and_where(
                Expr::col(website_tags::Column::Id)
                    .eq(PgFunc::any(Expr::value(input.ids.to_vec()))),
            )
            .and_where(Expr::col(website_tags::Column::DeletedAt).is_null()),
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n as usize != input.ids.len() {
        return Err(bad("标签不存在或重复"));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 由网站和标签两个主键标识的一条关联。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct TagLink {
    website_id: Uuid,
    tag_id: Uuid,
}
/// 校验两个活跃对象后建立网站标签关联。
#[utoipa::path(
    post, path = "/tabs/website-tag/relation", tag = "website_tag", operation_id = "website_tag_bind",
    request_body = TagLink,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"绑定网站标签","legacy":"website.manage"})))
)]
async fn bind(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<TagLink>,
) -> Result<StatusCode, AppError> {
    let mut tx = store::locked(&state, "websites").await?;
    store::active(&mut tx, "websites", input.website_id).await?;
    store::active(&mut tx, "website_tags", input.tag_id).await?;
    pg::build(
        pg::insert(
            website_tag_links::Entity,
            [
                (TagLinkColumn::WebsiteId, Expr::value(input.website_id)),
                (TagLinkColumn::TagId, Expr::value(input.tag_id)),
            ],
        )
        .on_conflict(OnConflict::new().do_nothing().to_owned()),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 移除指定网站与标签的关联，保留两端的内容记录。
#[utoipa::path(
    delete, path = "/tabs/website-tag/relation", tag = "website_tag", operation_id = "website_tag_unbind",
    request_body = TagLink,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.website_tag","name":"解绑网站标签","legacy":"website.manage"})))
)]
async fn unbind(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<TagLink>,
) -> Result<StatusCode, AppError> {
    let mut tx = store::locked(&state, "websites").await?;
    pg::build(
        Query::delete()
            .from_table(website_tag_links::Entity)
            .and_where(Expr::col(TagLinkColumn::WebsiteId).eq(input.website_id))
            .and_where(Expr::col(TagLinkColumn::TagId).eq(input.tag_id)),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/tabs/website-tag` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(user))
        .routes(routes!(all))
        .routes(routes!(search))
        .routes(routes!(quick))
        .routes(routes!(batch))
        .routes(routes!(bind))
        .routes(routes!(unbind))
}
