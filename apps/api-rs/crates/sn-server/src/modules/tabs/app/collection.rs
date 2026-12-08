//! 组合应用及其展示顺序，支持手工选择和动态筛选。成员查询复用应用的公开可见条件。

use super::models::*;
use crate::modules::tabs::{
    collections::{self, Preview, PublicCollection},
    prelude::*,
};

/// 分页列出活跃的应用合集记录。
#[utoipa::path(
    get, path = "/tabs/app-collection", tag = "app_collection", operation_id = "app_collection_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<AppCollection>)),
    extensions(("x-rbac" = json!({"group":"tabs.app_collection","name":"查询应用合集列表","legacy":"app.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<AppCollection>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取应用合集详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/app-collection/{id}", tag = "app_collection", operation_id = "app_collection_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.app_collection","name":"查询应用合集详情","legacy":"app.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<AppCollection> {
    store::detail(&state, id).await
}
/// 校验输入后创建应用合集记录。
#[utoipa::path(
    post, path = "/tabs/app-collection", tag = "app_collection", operation_id = "app_collection_create",
    request_body = AppCollectionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.app_collection","name":"新增应用合集","legacy":"app.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<AppCollectionInput>,
) -> Api<AppCollection> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的应用合集记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/app-collection/{id}", tag = "app_collection", operation_id = "app_collection_update",
    params(("id" = Uuid, Path)),
    request_body = AppCollectionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.app_collection","name":"修改应用合集","legacy":"app.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<AppCollectionInput>,
) -> Api<AppCollection> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的应用合集记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/app-collection/{id}", tag = "app_collection", operation_id = "app_collection_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.app_collection","name":"删除应用合集","legacy":"app.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存应用合集，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    mut input: AppCollectionInput,
) -> Api<AppCollection> {
    let ids = input.item_ids.take();
    collections::save::<AppCollection, App>(state, actor, id, store::fields(input)?, ids).await
}
/// 执行应用合集的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    store::remove::<AppCollection>(&mut *state.db.pool.acquire().await?, id).await
}
/// 读取已启用且公开的应用合集摘要。
#[utoipa::path(
    get, path = "/tabs/app-collection/public/list", tag = "app_collection", operation_id = "app_collection_public",
    responses((status = 200, body = Vec<PublicCollection>))
)]
async fn public(State(state): State<AppState>) -> Api<Vec<PublicCollection>> {
    collections::public_list::<AppCollection>(&state).await
}
/// 按合集模式分页查询可展示的应用成员。
#[utoipa::path(
    get, path = "/tabs/app-collection/public/{id}/apps", tag = "app_collection", operation_id = "app_collection_members",
    params(("id" = Uuid, Path), Paging),
    responses((status = 200, body = PageResponse<App>))
)]
async fn members(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<App>> {
    collections::items::<AppCollection, App>(&state, id, paging).await
}
/// 以管理端提交的动态规则预览匹配的应用。
#[utoipa::path(
    post, path = "/tabs/app-collection/preview-dynamic", tag = "app_collection", operation_id = "app_collection_preview",
    params(Paging),
    request_body = Preview,
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<App>)),
    extensions(("x-rbac" = json!({"group":"tabs.app_collection","name":"预览应用合集动态规则","legacy":"app.manage"})))
)]
async fn preview(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ValidatedJson(input): ValidatedJson<Preview>,
) -> Api<PageResponse<App>> {
    collections::preview(&state, paging, input.filter_rules).await
}

/// 挂载 `/tabs/app-collection` 下的业务操作，并将这些操作合入服务端 OpenAPI。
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
