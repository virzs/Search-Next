//! 管理应用分类的父子关系与图标资源引用，公开页面可查询启用的顶级分类。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Keyword, Query, SimpleExpr};
use sn_db::entities::{app_classifies, apps as apps_table};

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的应用分类记录。
#[utoipa::path(
    get, path = "/tabs/app-classify", tag = "app_classify", operation_id = "app_classify_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<AppClassify>)),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"查询应用分类列表","legacy":"app.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<AppClassify>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取应用分类详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/app-classify/{id}", tag = "app_classify", operation_id = "app_classify_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"查询应用分类详情","legacy":"app.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<AppClassify> {
    store::detail(&state, id).await
}
/// 校验输入后创建应用分类记录。
#[utoipa::path(
    post, path = "/tabs/app-classify", tag = "app_classify", operation_id = "app_classify_create",
    request_body = AppClassifyInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"新增应用分类","legacy":"app.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<AppClassifyInput>,
) -> Api<AppClassify> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的应用分类记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/app-classify/{id}", tag = "app_classify", operation_id = "app_classify_update",
    params(("id" = Uuid, Path)),
    request_body = AppClassifyInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"修改应用分类","legacy":"app.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<AppClassifyInput>,
) -> Api<AppClassify> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的应用分类记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/app-classify/{id}", tag = "app_classify", operation_id = "app_classify_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"删除应用分类","legacy":"app.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存应用分类，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: AppClassifyInput,
) -> Api<AppClassify> {
    let mut tx = store::locked(state, AppClassify::TABLE).await?;
    store::check_parent(&mut tx, AppClassify::TABLE, id, input.parent_id.flatten()).await?;
    let previous = if let Some(id) = id {
        store::get::<AppClassify>(&mut tx, id)
            .await?
            .icon_resource_id
    } else {
        None
    };
    let row = store::save::<AppClassify>(&mut tx, id, store::fields(input)?, Some(actor)).await?;
    crate::modules::tabs::asset_ref(
        &mut tx,
        previous,
        row.icon_resource_id,
        "app_classify",
        row.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 执行应用分类的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, AppClassify::TABLE).await?;
    let previous = store::get::<AppClassify>(&mut tx, id)
        .await?
        .icon_resource_id;
    crate::modules::tabs::asset_ref(&mut tx, previous, None, "app_classify", id).await?;
    store::remove::<AppClassify>(&mut tx, id).await?;
    pg::build(
        Query::update()
            .table(apps_table::Entity)
            .value(
                apps_table::Column::ClassifyId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .and_where(Expr::col(apps_table::Column::ClassifyId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    pg::build(
        Query::update()
            .table(app_classifies::Entity)
            .value(
                app_classifies::Column::ParentId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .and_where(Expr::col(app_classifies::Column::ParentId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
/// 返回已启用的顶级应用分类。
#[utoipa::path(
    get, path = "/tabs/app-classify/public/level1", tag = "app_classify", operation_id = "app_classify_level1",
    responses((status = 200, body = Vec<AppClassify>))
)]
async fn level1(State(state): State<AppState>) -> Api<Vec<AppClassify>> {
    store::all(
        &state,
        Expr::col(Alias::new("enabled"))
            .eq(true)
            .and(Expr::col(Alias::new("parent_id")).is_null()),
    )
    .await
}
/// 返回管理端可选择的全部活跃应用分类。
#[utoipa::path(
    get, path = "/tabs/app-classify/all", tag = "app_classify", operation_id = "app_classify_all",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<AppClassify>)),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"读取全部应用分类选项","legacy":"app.manage"})))
)]
async fn all(State(state): State<AppState>, _grants: UserPermissions) -> Api<Vec<AppClassify>> {
    store::all(&state, Condition::all()).await
}

/// 设置或切换应用分类的启用状态。
#[utoipa::path(
    put, path = "/tabs/app-classify/{id}/enable", tag = "app_classify", operation_id = "app_classify_enable",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AppClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.app_classify","name":"设置应用分类启用状态","legacy":"app.manage"})))
)]
async fn enable(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<AppClassify> {
    store::switch(
        &state,
        grants.subject,
        id,
        "enabled",
        input.and_then(|v| v.enabled),
    )
    .await
}

/// 挂载 `/tabs/app-classify` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(level1))
        .routes(routes!(all))
        .routes(routes!(enable))
}
