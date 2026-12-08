//! 维护可复用的提示词、上下文限制及生成参数，为调用方提供启用预设列表。
use crate::modules::query as pg;
use sea_orm::sea_query::{Asterisk, Expr, Order, Query};
use sn_db::entities::ai_presets;
use sn_db::entities::ai_presets::Column as PresetColumn;

use super::prelude::*;

/// 分页列出预设及生成参数，支持按名称和启用状态筛选。
#[utoipa::path(
    get, path="/ai/preset", tag="ai_presets", operation_id="ai_presets_list",
    params(Paging,Filters),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<Preset>)),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"查询模型预设列表","legacy":"ai.manage"})))
)]
async fn list(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Filters>,
) -> Api<PageResponse<Preset>> {
    super::page(&state, paging, filters).await
}
/// 按主键读取模型预设详情，记录缺失时返回 404。
#[utoipa::path(
    get, path="/ai/preset/{id}", tag="ai_presets", operation_id="ai_presets_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth"=[])),
    responses((status=200,body=Preset)),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"查询模型预设详情","legacy":"ai.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Preset> {
    records::detail(&state, id).await
}
/// 校验输入后创建模型预设记录。
#[utoipa::path(
    post, path="/ai/preset", tag="ai_presets", operation_id="ai_presets_create",
    request_body=PresetInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=Preset)),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"新增模型预设","legacy":"ai.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    AiJson(input): AiJson<PresetInput>,
) -> Api<Preset> {
    write(&state, grants.subject, None, input).await
}
/// 更新指定的模型预设记录，并返回保存后的状态。
#[utoipa::path(
    put, path="/ai/preset/{id}", tag="ai_presets", operation_id="ai_presets_update",
    params(("id" = Uuid, Path)),
    request_body=PresetInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=Preset)),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"修改模型预设","legacy":"ai.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    AiJson(input): AiJson<PresetInput>,
) -> Api<Preset> {
    write(&state, grants.subject, Some(id), input).await
}
/// 删除指定的模型预设记录，使其退出活跃集合。
#[utoipa::path(
    delete, path="/ai/preset/{id}", tag="ai_presets", operation_id="ai_presets_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth"=[])),
    responses((status=204,description="完成")),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"删除模型预设","legacy":"ai.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    records::remove::<Preset>(&mut *state.db.pool.acquire().await?, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 调整模型预设的启用状态，返回变更后的记录。
#[utoipa::path(
    put, path="/ai/preset/{id}/toggle", tag="ai_presets", operation_id="ai_presets_toggle",
    params(("id" = Uuid, Path)),
    request_body=Option<super::Toggle>,
    security(("bearerAuth"=[])),
    responses((status=200,body=Preset)),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"切换模型预设启用状态","legacy":"ai.manage"})))
)]
async fn toggle(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<super::Toggle>>,
) -> Api<Preset> {
    super::toggle(&state, id, grants.subject, input).await
}

/// 在事务内保存AI 预设的字段，创建和更新共用相同的校验。
async fn write(state: &AppState, actor: Uuid, id: Option<Uuid>, input: PresetInput) -> Api<Preset> {
    if input.config.as_ref().is_some_and(|v| !v.is_object()) {
        return Err(bad("预设配置须为 JSON 对象"));
    }
    let mut tx = state.db.pool.begin().await?;
    let row = records::save(&mut tx, id, records::fields(input)?, Some(actor)).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 读取当前启用的预设，供调用方选择。
#[utoipa::path(
    get, path="/ai/preset/list", tag="ai_presets", operation_id="ai_presets_enabled",
    security(("bearerAuth"=[])),
    responses((status=200,body=Vec<Preset>)),
    extensions(("x-rbac" = json!({"group":"ai.presets","name":"查询已启用模型预设","legacy":"ai.manage"})))
)]
async fn enabled(State(state): State<AppState>, _grants: UserPermissions) -> Api<Vec<Preset>> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(ai_presets::Entity)
                .and_where(Expr::col(PresetColumn::Enabled).eq(true))
                .and_where(Expr::col(PresetColumn::DeletedAt).is_null())
                .order_by(PresetColumn::Name, Order::Asc)
                .order_by(PresetColumn::Id, Order::Asc),
        )
        .all(&state.db.pool)
        .await?,
    ))
}

/// 挂载 `/ai/preset` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(toggle))
        .routes(routes!(enabled))
}
