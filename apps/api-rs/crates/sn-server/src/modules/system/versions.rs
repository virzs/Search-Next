//! 管理各平台的客户端版本及下载信息。Web 和管理端的发布记录由 releases 模块维护。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{ColumnTrait, QueryFilter, QueryOrder};
use sn_db::{entities::versions as entity, orm::SoftDeleteEntity};

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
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
/// 客户端版本、所属平台、下载地址和更新策略。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Version {
    id: Uuid,
    version: String,
    platform: String,
    title: String,
    description: Option<String>,
    download_url: Option<String>,
    force_update: bool,
    metadata: Value,
    published_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}
impl From<entity::Model> for Version {
    fn from(model: entity::Model) -> Self {
        Self {
            id: model.id,
            version: model.version,
            platform: model.platform,
            title: model.title,
            description: model.description,
            download_url: model.download_url,
            force_update: model.force_update,
            metadata: model.metadata,
            published_at: model.published_at.map(|t| t.to_utc()),
            created_at: model.created_at.to_utc(),
        }
    }
}

/// 登记或更新客户端版本时允许写入的发布信息。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct VersionInput {
    #[validate(length(min = 1, max = 100))]
    version: String,
    #[validate(length(min = 1, max = 50))]
    platform: String,
    #[validate(length(min = 1, max = 200))]
    title: String,
    description: Option<String>,
    download_url: Option<String>,
    force_update: Option<bool>,
    metadata: Option<Value>,
    published_at: Option<DateTime<Utc>>,
}
/// 用于限定目标平台的查询参数。
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
struct Platform {
    platform: Option<String>,
}
/// 分页列出活跃的客户端版本记录。
#[utoipa::path(
    get,
    path = "/system/versions",
    tag = "versions",
    operation_id = "versions_index",
    params(Paging,Platform),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Version>)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"查询客户端版本列表","legacy":"system.version.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filter): ApiQuery<Platform>,
) -> Api<PageResponse<Version>> {
    let mut query = entity::Entity::active();
    if let Some(value) = filter.platform {
        query = query.filter(entity::Column::Platform.eq(value));
    }
    pg::entity_page(
        &state,
        &paging,
        query
            .order_by_desc(entity::Column::CreatedAt)
            .order_by_desc(entity::Column::Id),
    )
    .await
}
/// 查询符合平台条件的最新版本，尚无可用记录时允许为空。
#[utoipa::path(
    get,
    path = "/system/versions/latest",
    tag = "versions",
    operation_id = "versions_latest",
    params(Platform),
    responses((status = 200, body = Option<Version>))
)]
async fn latest(
    State(state): State<AppState>,
    ApiQuery(filter): ApiQuery<Platform>,
) -> Api<Option<Version>> {
    let mut query = entity::Entity::active()
        .filter(Expr::col(entity::Column::PublishedAt).lte(Expr::current_timestamp()));
    if let Some(value) = filter.platform {
        query = query.filter(entity::Column::Platform.eq(value));
    }
    let row = query
        .order_by_desc(entity::Column::PublishedAt)
        .order_by_desc(entity::Column::Id)
        .one(state.db.orm())
        .await
        .map_err(pg::orm_error)?;
    Ok(Json(row.map(Into::into)))
}
/// 按主键读取客户端版本详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/system/versions/{id}",
    tag = "versions",
    operation_id = "versions_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Version)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"查询客户端版本详情","legacy":"system.version.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Version> {
    let row = entity::Entity::active()
        .filter(entity::Column::Id.eq(id))
        .one(state.db.orm())
        .await
        .map_err(pg::orm_error)?
        .ok_or(AppError::NotFound)?;
    Ok(Json(row.into()))
}
/// 在事务内保存客户端版本的字段，创建和更新共用相同的校验。
async fn write(
    state: &AppState,
    _grants: UserPermissions,
    id: Option<Uuid>,
    input: VersionInput,
) -> Api<Version> {
    use entity::Column as C;
    use sea_orm::sea_query::{Func, SimpleExpr};
    let mut fields = vec![
        (C::Version, Expr::value(input.version)),
        (C::Platform, Expr::value(input.platform)),
        (C::Title, Expr::value(input.title)),
        (C::Description, Expr::value(input.description)),
        (C::DownloadUrl, Expr::value(input.download_url)),
    ];
    if let Some(flag) = input.force_update {
        fields.push((C::ForceUpdate, Expr::value(flag)));
    }
    if let Some(metadata) = input.metadata {
        fields.push((C::Metadata, Expr::value(metadata)));
    }
    let stmt = if let Some(id) = id {
        if let Some(time) = input.published_at {
            fields.push((C::PublishedAt, Expr::value(time)));
        }
        pg::build(
            Query::update()
                .table(entity::Entity)
                .values(fields)
                .and_where(C::Id.eq(id))
                .and_where(entity::Entity::active_condition())
                .returning_all(),
        )
    } else {
        fields.push((C::Id, Expr::value(new_id())));
        fields.push((
            C::PublishedAt,
            Func::coalesce([
                Expr::value(input.published_at),
                SimpleExpr::from(Expr::current_timestamp()),
            ])
            .into(),
        ));
        let (columns, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
        pg::build(
            Query::insert()
                .into_table(entity::Entity)
                .columns(columns)
                .values_panic(values)
                .returning_all(),
        )
    };
    Ok(Json(stmt.one(&state.db.pool).await?))
}
/// 校验输入后创建客户端版本记录。
#[utoipa::path(
    post,
    path = "/system/versions",
    tag = "versions",
    operation_id = "versions_create",
    request_body = VersionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Version)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"新增客户端版本","legacy":"system.version.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<VersionInput>,
) -> Api<Version> {
    write(&state, grants, None, input).await
}
/// 更新指定的客户端版本记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/system/versions/{id}",
    tag = "versions",
    operation_id = "versions_update",
    params(("id" = Uuid, Path)),
    request_body = VersionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Version)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"修改客户端版本","legacy":"system.version.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<VersionInput>,
) -> Api<Version> {
    write(&state, grants, Some(id), input).await
}
/// 删除指定的客户端版本记录，使其退出活跃集合。
#[utoipa::path(
    delete,
    path = "/system/versions/{id}",
    tag = "versions",
    operation_id = "versions_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"删除客户端版本","legacy":"system.version.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    pg::soft_delete::<entity::Entity>(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/system/versions` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(latest))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
}
