//! 管理壁纸分类、排序及展示状态。用户与管理端的可用分类视图各自限定查询范围。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Keyword, Query, SimpleExpr};
use sn_db::entities::wallpapers as wallpapers_table;

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的壁纸分类记录。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/category", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WallpaperCategory>)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"查询壁纸分类列表","legacy":"wallpaper.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WallpaperCategory>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取壁纸分类详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/category/{id}", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"查询壁纸分类详情","legacy":"wallpaper.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<WallpaperCategory> {
    store::detail(&state, id).await
}
/// 校验输入后创建壁纸分类记录。
#[utoipa::path(
    post, path = "/tabs/desktop/wallpaper/category", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_create",
    request_body = WallpaperCategoryInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"新增壁纸分类","legacy":"wallpaper.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WallpaperCategoryInput>,
) -> Api<WallpaperCategory> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的壁纸分类记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/category/{id}", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_update",
    params(("id" = Uuid, Path)),
    request_body = WallpaperCategoryInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"修改壁纸分类","legacy":"wallpaper.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WallpaperCategoryInput>,
) -> Api<WallpaperCategory> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的壁纸分类记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/desktop/wallpaper/category/{id}", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"删除壁纸分类","legacy":"wallpaper.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存壁纸分类，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: WallpaperCategoryInput,
) -> Api<WallpaperCategory> {
    let mut tx = store::locked(state, WallpaperCategory::TABLE).await?;

    let row =
        store::save::<WallpaperCategory>(&mut tx, id, store::fields(input)?, Some(actor)).await?;

    tx.commit().await?;
    Ok(Json(row))
}
/// 执行壁纸分类的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, WallpaperCategory::TABLE).await?;

    store::remove::<WallpaperCategory>(&mut tx, id).await?;
    pg::build(
        Query::update()
            .table(wallpapers_table::Entity)
            .value(
                wallpapers_table::Column::CategoryId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .and_where(Expr::col(wallpapers_table::Column::CategoryId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
/// 为用户读取可展示的壁纸分类。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/category/user", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_user",
    responses((status = 200, body = Vec<WallpaperCategory>))
)]
async fn user(State(state): State<AppState>) -> Api<Vec<WallpaperCategory>> {
    store::all(&state, Expr::col(Alias::new("is_active")).eq(true)).await
}
/// 为管理端选择器列出启用的壁纸分类。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/category/admin/enabled", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_admin_enabled",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<WallpaperCategory>)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"读取启用壁纸分类选项","legacy":"wallpaper.manage"})))
)]
async fn admin_enabled(
    State(state): State<AppState>,
    _grants: UserPermissions,
) -> Api<Vec<WallpaperCategory>> {
    store::all(&state, Expr::col(Alias::new("is_active")).eq(true)).await
}

/// 调整壁纸分类的启用状态，返回变更后的记录。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/category/{id}/toggle", tag = "desktop_wallpaper_category", operation_id = "desktop_wallpaper_category_toggle",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"切换壁纸分类启用状态","legacy":"wallpaper.manage"})))
)]
async fn toggle(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<WallpaperCategory> {
    store::switch(
        &state,
        grants.subject,
        id,
        "is_active",
        input.and_then(|v| v.enabled),
    )
    .await
}

/// 挂载 `/tabs/desktop/wallpaper/category` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(user))
        .routes(routes!(admin_enabled))
        .routes(routes!(toggle))
}
