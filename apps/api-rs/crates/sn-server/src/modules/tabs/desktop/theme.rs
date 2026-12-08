//! 维护亮色和暗色主题配置、预览及分类关联，并提供启用主题供前台选择。

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的桌面主题记录。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config", tag = "desktop_theme", operation_id = "desktop_theme_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Theme>)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"查询主题配置列表","legacy":"desktop.theme.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<Theme>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取桌面主题详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config/{id}", tag = "desktop_theme", operation_id = "desktop_theme_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Theme)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"查询主题配置详情","legacy":"desktop.theme.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Theme> {
    store::detail(&state, id).await
}
/// 校验输入后创建桌面主题记录。
#[utoipa::path(
    post, path = "/tabs/desktop/theme-config", tag = "desktop_theme", operation_id = "desktop_theme_create",
    request_body = ThemeInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Theme)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"新增主题配置","legacy":"desktop.theme.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ThemeInput>,
) -> Api<Theme> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的桌面主题记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/desktop/theme-config/{id}", tag = "desktop_theme", operation_id = "desktop_theme_update",
    params(("id" = Uuid, Path)),
    request_body = ThemeInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Theme)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"修改主题配置","legacy":"desktop.theme.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<ThemeInput>,
) -> Api<Theme> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的桌面主题记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/desktop/theme-config/{id}", tag = "desktop_theme", operation_id = "desktop_theme_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"删除主题配置","legacy":"desktop.theme.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存桌面主题，由调用方指定新建或更新。
async fn save(state: &AppState, actor: Uuid, id: Option<Uuid>, input: ThemeInput) -> Api<Theme> {
    let mut tx = store::locked(state, Theme::TABLE).await?;

    let row = store::save::<Theme>(&mut tx, id, store::fields(input)?, Some(actor)).await?;

    tx.commit().await?;
    Ok(Json(row))
}
/// 执行桌面主题的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, Theme::TABLE).await?;

    store::remove::<Theme>(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}
/// 只列出当前启用的主题。
#[utoipa::path(
    get, path = "/tabs/desktop/theme-config/active", tag = "desktop_theme", operation_id = "desktop_theme_active",
    params(Search),
    responses((status = 200, body = Vec<Theme>))
)]
async fn active(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<Search>,
) -> Api<Vec<Theme>> {
    let scope = store::filter::<Theme>(query).add(Expr::col(Alias::new("is_active")).eq(true));
    store::all(&state, scope).await
}

/// 调整桌面主题的启用状态，返回变更后的记录。
#[utoipa::path(
    put, path = "/tabs/desktop/theme-config/{id}/toggle", tag = "desktop_theme", operation_id = "desktop_theme_toggle",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Theme)),
    extensions(("x-rbac" = json!({"group":"tabs.themes","name":"切换主题配置启用状态","legacy":"desktop.theme.manage"})))
)]
async fn toggle(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<Theme> {
    store::switch(
        &state,
        grants.subject,
        id,
        "is_active",
        input.and_then(|v| v.enabled),
    )
    .await
}

/// 挂载 `/tabs/desktop/theme-config` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(active))
        .routes(routes!(toggle))
}
