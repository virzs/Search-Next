//! 维护主题分类的展示顺序与可用状态，为前台和管理端提供分类集合。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Keyword, Query, SimpleExpr};
use sn_db::entities::theme_configs;

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的主题分类记录。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config-category", tag = "desktop_theme_category", operation_id = "desktop_theme_category_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<ThemeCategory>)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"查询主题分类列表","legacy":"desktop.theme.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<ThemeCategory>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取主题分类详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config-category/{id}", tag = "desktop_theme_category", operation_id = "desktop_theme_category_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = ThemeCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"查询主题分类详情","legacy":"desktop.theme.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<ThemeCategory> {
    store::detail(&state, id).await
}
/// 校验输入后创建主题分类记录。
#[utoipa::path(
    post, path = "/tabs/desktop/theme-config-category", tag = "desktop_theme_category", operation_id = "desktop_theme_category_create",
    request_body = ThemeCategoryInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ThemeCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"新增主题分类","legacy":"desktop.theme.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ThemeCategoryInput>,
) -> Api<ThemeCategory> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的主题分类记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/desktop/theme-config-category/{id}", tag = "desktop_theme_category", operation_id = "desktop_theme_category_update",
    params(("id" = Uuid, Path)),
    request_body = ThemeCategoryInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ThemeCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"修改主题分类","legacy":"desktop.theme.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<ThemeCategoryInput>,
) -> Api<ThemeCategory> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的主题分类记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/desktop/theme-config-category/{id}", tag = "desktop_theme_category", operation_id = "desktop_theme_category_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"删除主题分类","legacy":"desktop.theme.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存主题分类，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: ThemeCategoryInput,
) -> Api<ThemeCategory> {
    let mut tx = store::locked(state, ThemeCategory::TABLE).await?;

    let row = store::save::<ThemeCategory>(&mut tx, id, store::fields(input)?, Some(actor)).await?;

    tx.commit().await?;
    Ok(Json(row))
}
/// 执行主题分类的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, ThemeCategory::TABLE).await?;

    store::remove::<ThemeCategory>(&mut tx, id).await?;
    pg::build(
        Query::update()
            .table(theme_configs::Entity)
            .value(
                theme_configs::Column::CategoryId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .and_where(Expr::col(theme_configs::Column::CategoryId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
/// 返回已启用的主题分类。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config-category/active", tag = "desktop_theme_category", operation_id = "desktop_theme_category_active",
    responses((status = 200, body = Vec<ThemeCategory>))
)]
async fn active(State(state): State<AppState>) -> Api<Vec<ThemeCategory>> {
    store::all(&state, Expr::col(Alias::new("is_active")).eq(true)).await
}
/// 为用户选择器读取可用分类。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config-category/user", tag = "desktop_theme_category", operation_id = "desktop_theme_category_user",
    responses((status = 200, body = Vec<ThemeCategory>))
)]
async fn user(State(state): State<AppState>) -> Api<Vec<ThemeCategory>> {
    store::all(&state, Expr::col(Alias::new("is_active")).eq(true)).await
}

/// 调整主题分类的启用状态，返回变更后的记录。
#[utoipa::path(
    put, path = "/tabs/desktop/theme-config-category/{id}/toggle", tag = "desktop_theme_category", operation_id = "desktop_theme_category_toggle",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ThemeCategory)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"切换主题分类启用状态","legacy":"desktop.theme.manage"})))
)]
async fn toggle(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<ThemeCategory> {
    store::switch(
        &state,
        grants.subject,
        id,
        "is_active",
        input.and_then(|v| v.enabled),
    )
    .await
}

/// 挂载 `/tabs/desktop/theme-config-category` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(active))
        .routes(routes!(user))
        .routes(routes!(toggle))
}
