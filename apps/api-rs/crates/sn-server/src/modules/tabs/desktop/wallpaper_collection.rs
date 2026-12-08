//! 维护壁纸合集及手工成员关系，动态模式按分类和壁纸类型等规则生成展示列表。

use super::models::*;
use crate::modules::tabs::{
    collections::{self, Preview, PublicCollection},
    prelude::*,
};

/// 分页列出活跃的壁纸合集记录。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/collection", tag = "wallpaper_collection", operation_id = "wallpaper_collection_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WallpaperCollection>)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpaper_collection","name":"查询壁纸合集列表","legacy":"wallpaper.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WallpaperCollection>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取壁纸合集详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/collection/{id}", tag = "wallpaper_collection", operation_id = "wallpaper_collection_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpaper_collection","name":"查询壁纸合集详情","legacy":"wallpaper.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<WallpaperCollection> {
    store::detail(&state, id).await
}
/// 校验输入后创建壁纸合集记录。
#[utoipa::path(
    post, path = "/tabs/desktop/wallpaper/collection", tag = "wallpaper_collection", operation_id = "wallpaper_collection_create",
    request_body = WallpaperCollectionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpaper_collection","name":"新增壁纸合集","legacy":"wallpaper.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WallpaperCollectionInput>,
) -> Api<WallpaperCollection> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的壁纸合集记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/collection/{id}", tag = "wallpaper_collection", operation_id = "wallpaper_collection_update",
    params(("id" = Uuid, Path)),
    request_body = WallpaperCollectionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCollection)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpaper_collection","name":"修改壁纸合集","legacy":"wallpaper.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WallpaperCollectionInput>,
) -> Api<WallpaperCollection> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的壁纸合集记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/desktop/wallpaper/collection/{id}", tag = "wallpaper_collection", operation_id = "wallpaper_collection_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.wallpaper_collection","name":"删除壁纸合集","legacy":"wallpaper.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存壁纸合集，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    mut input: WallpaperCollectionInput,
) -> Api<WallpaperCollection> {
    let ids = input.item_ids.take();
    collections::save::<WallpaperCollection, Wallpaper>(
        state,
        actor,
        id,
        store::fields(input)?,
        ids,
    )
    .await
}
/// 执行壁纸合集的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    store::remove::<WallpaperCollection>(&mut *state.db.pool.acquire().await?, id).await
}
/// 列出可公开展示的壁纸合集摘要。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/collection/public/list", tag = "wallpaper_collection", operation_id = "wallpaper_collection_public",
    responses((status = 200, body = Vec<PublicCollection>))
)]
async fn public(State(state): State<AppState>) -> Api<Vec<PublicCollection>> {
    collections::public_list::<WallpaperCollection>(&state).await
}
/// 按成员顺序或动态规则读取公开合集内的可用壁纸。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/collection/public/{id}/wallpapers", tag = "wallpaper_collection", operation_id = "wallpaper_collection_members",
    params(("id" = Uuid, Path), Paging),
    responses((status = 200, body = PageResponse<Wallpaper>))
)]
async fn members(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Wallpaper>> {
    collections::items::<WallpaperCollection, Wallpaper>(&state, id, paging).await
}
/// 根据请求中的动态规则预览符合条件的壁纸。
#[utoipa::path(
    post, path = "/tabs/desktop/wallpaper/collection/preview-dynamic", tag = "wallpaper_collection", operation_id = "wallpaper_collection_preview",
    params(Paging),
    request_body = Preview,
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Wallpaper>)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpaper_collection","name":"预览壁纸合集动态规则","legacy":"wallpaper.manage"})))
)]
async fn preview(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ValidatedJson(input): ValidatedJson<Preview>,
) -> Api<PageResponse<Wallpaper>> {
    collections::preview(&state, paging, input.filter_rules).await
}

/// 挂载 `/tabs/desktop/wallpaper/collection` 下的业务操作，并将这些操作合入服务端 OpenAPI。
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
