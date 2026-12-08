//! 共用 PostgreSQL 查询读取管理列表、公开公告和用户收件箱。对外展示时同时检查启用状态和生效时间范围。
use crate::modules::query as pg;
use sea_orm::sea_query::Expr;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use sn_db::{entities::system_notices as entity, orm::SoftDeleteEntity};

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{AuthUser, UserPermissions, ValidatedJson},
    modules::{Api, Paging},
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sn_core::{error::AppError, new_id};
use sn_db::PageResponse;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 公告正文、投放标识、来源及生效时间。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Notice {
    id: Uuid,
    notice_key: String,
    title: String,
    content: String,
    cover: Option<Value>,
    effective_start: Option<DateTime<Utc>>,
    effective_end: Option<DateTime<Utc>>,
    enabled: bool,
    source_key: Option<String>,
    source_url: Option<String>,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}
impl From<entity::Model> for Notice {
    fn from(model: entity::Model) -> Self {
        Self {
            id: model.id,
            notice_key: model.notice_key,
            title: model.title,
            content: model.content,
            cover: model.cover,
            effective_start: model.effective_start.map(|t| t.to_utc()),
            effective_end: model.effective_end.map(|t| t.to_utc()),
            enabled: model.enabled,
            source_key: model.source_key,
            source_url: model.source_url,
            created_by: model.created_by,
            created_at: model.created_at.to_utc(),
            updated_at: model.updated_at.to_utc(),
        }
    }
}

/// 创建或修改公告所需的内容和投放条件。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct NoticeInput {
    notice_key: Option<String>,
    #[validate(length(min = 1, max = 200))]
    title: String,
    #[validate(length(min = 1))]
    content: String,
    cover: Option<Value>,
    effective_start: Option<DateTime<Utc>>,
    effective_end: Option<DateTime<Utc>>,
    enabled: Option<bool>,
    source_key: Option<String>,
    source_url: Option<String>,
}
/// 按 noticeKey 区分不同公告投放范围，省略时不按标识过滤。
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
struct NoticeFilter {
    notice_key: Option<String>,
}
/// 在统计和分页查询中复用相同条件，公开模式仅返回生效中的公告。
async fn page(
    state: &AppState,
    paging: Paging,
    public: bool,
    scope: NoticeFilter,
) -> Api<PageResponse<Notice>> {
    let mut query = entity::Entity::active();
    if public {
        let now = Expr::current_timestamp();
        query = query
            .filter(entity::Column::Enabled.eq(true))
            .filter(
                entity::Column::EffectiveStart
                    .is_null()
                    .or(Expr::col(entity::Column::EffectiveStart).lte(now.clone())),
            )
            .filter(
                entity::Column::EffectiveEnd
                    .is_null()
                    .or(Expr::col(entity::Column::EffectiveEnd).gt(now)),
            );
    }
    if let Some(key) = scope.notice_key {
        query = query.filter(entity::Column::NoticeKey.eq(key));
    }
    pg::entity_page(
        state,
        &paging,
        query
            .order_by_desc(entity::Column::CreatedAt)
            .order_by_desc(entity::Column::Id),
    )
    .await
}
/// 公开读取符合投放标识和时间窗口的公告。
#[utoipa::path(
    get,
    path = "/system/notices/public",
    tag = "notices",
    operation_id = "notices_public",
    params(Paging, NoticeFilter),
    responses((status = 200, body = PageResponse<Notice>))
)]
async fn public(
    State(state): State<AppState>,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(scope): ApiQuery<NoticeFilter>,
) -> Api<PageResponse<Notice>> {
    page(&state, paging, true, scope).await
}
/// 为已登录用户返回当前生效的公告列表。
#[utoipa::path(
    get,
    path = "/system/notices/inbox",
    tag = "notices",
    operation_id = "notices_inbox",
    params(Paging, NoticeFilter),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Notice>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn inbox(
    State(state): State<AppState>,
    _: AuthUser,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(scope): ApiQuery<NoticeFilter>,
) -> Api<PageResponse<Notice>> {
    page(&state, paging, true, scope).await
}
/// 分页列出活跃的系统通知记录。
#[utoipa::path(
    get,
    path = "/system/notices",
    tag = "notices",
    operation_id = "notices_index",
    params(Paging, NoticeFilter),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Notice>)),
    extensions(("x-rbac" = json!({"group":"system.notices","name":"查询通知列表","legacy":"system.notice.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(scope): ApiQuery<NoticeFilter>,
) -> Api<PageResponse<Notice>> {
    page(&state, paging, false, scope).await
}
/// 按主键读取系统通知详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/system/notices/{id}",
    tag = "notices",
    operation_id = "notices_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Notice)),
    extensions(("x-rbac" = json!({"group":"system.notices","name":"查询通知详情","legacy":"system.notice.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Notice> {
    let row = entity::Entity::active()
        .filter(entity::Column::Id.eq(id))
        .one(state.db.orm())
        .await
        .map_err(pg::orm_error)?
        .ok_or(AppError::NotFound)?;
    Ok(Json(row.into()))
}
/// 在事务内保存系统公告的字段，创建和更新共用相同的校验。
async fn write(
    state: &AppState,
    grants: UserPermissions,
    id: Option<Uuid>,
    input: NoticeInput,
) -> Api<Notice> {
    let mut model = entity::ActiveModel {
        title: Set(input.title),
        content: Set(input.content),
        cover: Set(input.cover),
        effective_start: Set(input.effective_start.map(|t| t.fixed_offset())),
        effective_end: Set(input.effective_end.map(|t| t.fixed_offset())),
        source_key: Set(input.source_key),
        source_url: Set(input.source_url),
        ..Default::default()
    };
    if let Some(key) = input.notice_key {
        model.notice_key = Set(key);
    }
    if let Some(flag) = input.enabled {
        model.enabled = Set(flag);
    }
    let row = if let Some(id) = id {
        entity::Entity::update_many()
            .set(model)
            .filter(entity::Column::Id.eq(id))
            .filter(entity::Entity::active_condition())
            .exec_with_returning(state.db.orm())
            .await
            .map_err(pg::orm_error)?
            .pop()
            .ok_or(AppError::NotFound)?
    } else {
        let id = new_id();
        model.id = Set(id);
        model.created_by = Set(grants.subject);
        if model.notice_key.is_not_set() {
            model.notice_key = Set(id.to_string());
        }
        model.insert(state.db.orm()).await.map_err(pg::orm_error)?
    };
    state.bus.notices_changed(state).await;
    Ok(Json(row.into()))
}
/// 校验输入后创建系统通知记录。
#[utoipa::path(
    post,
    path = "/system/notices",
    tag = "notices",
    operation_id = "notices_create",
    request_body = NoticeInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Notice)),
    extensions(("x-rbac" = json!({"group":"system.notices","name":"新增通知","legacy":"system.notice.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<NoticeInput>,
) -> Api<Notice> {
    write(&state, grants, None, input).await
}
/// 更新指定的系统通知记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/system/notices/{id}",
    tag = "notices",
    operation_id = "notices_update",
    params(("id" = Uuid, Path)),
    request_body = NoticeInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Notice)),
    extensions(("x-rbac" = json!({"group":"system.notices","name":"修改通知","legacy":"system.notice.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<NoticeInput>,
) -> Api<Notice> {
    write(&state, grants, Some(id), input).await
}
/// 删除指定的系统通知记录，使其退出活跃集合。
#[utoipa::path(
    delete,
    path = "/system/notices/{id}",
    tag = "notices",
    operation_id = "notices_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"system.notices","name":"删除通知","legacy":"system.notice.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    pg::soft_delete::<entity::Entity>(&state, id).await?;
    state.bus.notices_changed(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/system/notices` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(public))
        .routes(routes!(inbox))
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
}
