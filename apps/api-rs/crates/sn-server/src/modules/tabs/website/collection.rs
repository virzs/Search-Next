//! 保存网站合集的手工成员顺序或动态规则，公开展示与管理预览复用通用合集查询。

use super::models::*;
use crate::modules::tabs::{
    collections::{self, Preview, PublicCollection},
    prelude::*,
};

/// 分页列出活跃的网站合集记录。
#[utoipa::path(
    get, path = "/tabs/website-collection", tag = "website_collection", operation_id = "website_collection_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WebsiteCollection>)),
    extensions(("x-rbac" = json!({"group":"tabs.website_collection","name":"查询网站合集列表","legacy":"website.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WebsiteCollection>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取网站合集详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/website-collection/{id}", tag = "website_collection", operation_id = "website_collection_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.website_collection","name":"查询网站合集详情","legacy":"website.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<WebsiteCollection> {
    store::detail(&state, id).await
}
/// 校验输入后创建网站合集记录。
#[utoipa::path(
    post, path = "/tabs/website-collection", tag = "website_collection", operation_id = "website_collection_create",
    request_body = WebsiteCollectionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.website_collection","name":"新增网站合集","legacy":"website.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WebsiteCollectionInput>,
) -> Api<WebsiteCollection> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的网站合集记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/website-collection/{id}", tag = "website_collection", operation_id = "website_collection_update",
    params(("id" = Uuid, Path)),
    request_body = WebsiteCollectionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.website_collection","name":"修改网站合集","legacy":"website.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WebsiteCollectionInput>,
) -> Api<WebsiteCollection> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的网站合集记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/website-collection/{id}", tag = "website_collection", operation_id = "website_collection_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.website_collection","name":"删除网站合集","legacy":"website.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存网站合集，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    mut input: WebsiteCollectionInput,
) -> Api<WebsiteCollection> {
    let ids = input.item_ids.take();
    collections::save::<WebsiteCollection, Website>(state, actor, id, store::fields(input)?, ids)
        .await
}
/// 执行网站合集的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    store::remove::<WebsiteCollection>(&mut *state.db.pool.acquire().await?, id).await
}
/// 读取当前启用且公开的网站合集摘要。
#[utoipa::path(
    get, path = "/tabs/website-collection/public/list", tag = "website_collection", operation_id = "website_collection_public",
    responses((status = 200, body = Vec<PublicCollection>))
)]
async fn public(State(state): State<AppState>) -> Api<Vec<PublicCollection>> {
    collections::public_list::<WebsiteCollection>(&state).await
}
/// 根据公开合集的模式查询其中可见的网站。
#[utoipa::path(
    get, path = "/tabs/website-collection/public/{id}/websites", tag = "website_collection", operation_id = "website_collection_members",
    params(("id" = Uuid, Path), Paging),
    responses((status = 200, body = PageResponse<Website>))
)]
async fn members(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Website>> {
    collections::items::<WebsiteCollection, Website>(&state, id, paging).await
}
/// 使用未保存的动态规则分页预览匹配的网站。
#[utoipa::path(
    post, path = "/tabs/website-collection/preview-dynamic", tag = "website_collection", operation_id = "website_collection_preview",
    params(Paging),
    request_body = Preview,
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Website>)),
    extensions(("x-rbac" = json!({"group":"tabs.website_collection","name":"预览网站合集动态规则","legacy":"website.manage"})))
)]
async fn preview(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ValidatedJson(input): ValidatedJson<Preview>,
) -> Api<PageResponse<Website>> {
    collections::preview(&state, paging, input.filter_rules).await
}

/// 挂载 `/tabs/website-collection` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(public))
        .routes(routes!(members))
        .routes(routes!(preview))
}
