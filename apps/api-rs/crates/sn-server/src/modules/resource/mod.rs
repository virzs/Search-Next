//! 汇合资源上传、查询、派生和回收站接口。HTTP 层校验语义权限，物理文件与数据库的一致性由 service 处理。
use crate::modules::query as pg;
use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Alias, SimpleExpr};
use sea_orm::sea_query::{Asterisk, Expr, Func, Order, Query};
use sea_orm::{ColumnTrait as _, QueryFilter as _, QueryOrder as _};
use sn_db::entities::resource_associations::Column as AssociationColumn;
use sn_db::entities::resources::Column as ResourceColumn;
use sn_db::entities::{resource_associations, resources as resources_table};
use sn_db::orm::SoftDeleteEntity as _;

pub mod cleanup;
pub(crate) mod config;
mod direct;
pub mod service;
pub(crate) mod static_files;
pub(crate) mod upload;
use crate::{
    AppState,
    extractors::{ApiPath, ApiQuery, UserPermissions, ValidatedJson},
    modules::{Api, Paging, bad},
};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use service::{Association, Resource};
use sn_core::error::AppError;
use sn_db::PageResponse;
use sn_storage::{Storage, StorageKind, image_proc::ProcessOptions, sanitize_dir};
use std::collections::HashMap;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 将存储层的输入、容量、对象冲突和远端故障映射到 HTTP 错误。
pub(crate) fn storage_error(error: sn_storage::Error) -> AppError {
    use sn_storage::Error;
    match error {
        Error::Invalid(message) => bad(message),
        Error::Missing => AppError::NotFound,
        Error::Exists => AppError::Conflict("对象键已存在".into()),
        Error::Limit => AppError::PayloadTooLarge,
        Error::Io(ref io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::NotADirectory | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            bad("目录或文件不可访问")
        }
        Error::Worker => AppError::Internal,
        other => {
            tracing::warn!(error=%other,"storage operation failed");
            AppError::Unavailable("存储服务暂不可用，请检查配置".into())
        }
    }
}
/// 校验用于资源登记的媒体类型。
fn mime_type(value: &str) -> Result<(), AppError> {
    if value.len() > 255 || value.parse::<mime::Mime>().is_err() {
        return Err(bad("MIME 类型无效"));
    }
    Ok(())
}

/// 资源分页查询可用的驱动、目录、媒体类型前缀与搜索条件。
#[derive(Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
struct Filters {
    service: Option<StorageKind>,
    dir: Option<String>,
    mimetype_prefix: Option<String>,
    search: Option<String>,
}
/// 在同一筛选范围内查询总数和记录，按入口选择活跃资源或回收站。
async fn list(
    state: &AppState,
    _grants: UserPermissions,
    paging: Paging,
    filters: Filters,
    fixed: Option<StorageKind>,
    trash: bool,
) -> Api<PageResponse<Resource>> {
    if let (Some(a), Some(b)) = (fixed, filters.service)
        && a != b
    {
        return Err(bad("存储服务筛选条件冲突"));
    }
    let service = fixed.or(filters.service).map(StorageKind::as_str);
    if let Some(dir) = &filters.dir {
        sanitize_dir(dir).map_err(storage_error)?;
    }
    use resources_table::Column as C;
    let mut query = if trash {
        resources_table::Entity::deleted()
    } else {
        resources_table::Entity::active()
    };
    if let Some(service) = service {
        query = query.filter(C::StorageService.eq(service));
    }
    if let Some(dir) = filters.dir {
        query = query.filter(C::Dir.eq(dir));
    }
    if let Some(prefix) = filters.mimetype_prefix {
        query = query.filter(SimpleExpr::from(
            Func::cust(Alias::new("starts_with"))
                .arg(Expr::col(C::Mimetype))
                .arg(prefix),
        ));
    }
    if let Some(search) = filters.search {
        use sea_orm::sea_query::extension::postgres::PgExpr;
        query = query.filter(pg::contains_text(
            Expr::col(C::Name)
                .concatenate(pg::literal(" "))
                .concatenate(Expr::col(C::ObjectKey)),
            search,
        ));
    }
    let order = if trash { C::DeletedAt } else { C::CreatedAt };
    pg::projection_page(
        state,
        &paging,
        query.order_by_desc(order).order_by_desc(C::Id),
    )
    .await
}
/// 分页列出活跃的资源记录。
#[utoipa::path(
    get, path = "/resource", tag = "resource", operation_id = "resource_index",
    params(Paging, Filters),
    security(("bearerAuth" = [])), responses((status = 200, body = PageResponse<Resource>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"查询资源列表","legacy":"resource.read"})))
)]
async fn index(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Filters>,
) -> Api<PageResponse<Resource>> {
    list(&state, grants, paging, filters, None, false).await
}
/// 将活跃资源列表限定到本地驱动。
#[utoipa::path(
    get, path = "/resource/local", tag = "resource", operation_id = "resource_local",
    params(Paging, Filters),
    security(("bearerAuth" = [])), responses((status = 200, body = PageResponse<Resource>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"查询本地资源","legacy":"resource.read"})))
)]
async fn local(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Filters>,
) -> Api<PageResponse<Resource>> {
    list(
        &state,
        grants,
        paging,
        filters,
        Some(StorageKind::Local),
        false,
    )
    .await
}
/// 将活跃资源列表限定到 R2 驱动。
#[utoipa::path(
    get, path = "/resource/r2", tag = "resource", operation_id = "resource_r2",
    params(Paging, Filters),
    security(("bearerAuth" = [])), responses((status = 200, body = PageResponse<Resource>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"查询 R2 资源","legacy":"resource.read"})))
)]
async fn r2(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Filters>,
) -> Api<PageResponse<Resource>> {
    list(
        &state,
        grants,
        paging,
        filters,
        Some(StorageKind::R2),
        false,
    )
    .await
}
/// 分页列出软删除记录供恢复或彻底删除。
#[utoipa::path(
    get, path = "/resource/recycle", tag = "resource", operation_id = "resource_recycle",
    params(Paging, Filters),
    security(("bearerAuth" = [])), responses((status = 200, body = PageResponse<Resource>)),
    extensions(("x-rbac" = json!({"group":"resource.recycle","name":"查询回收站","legacy":"resource.read"})))
)]
async fn recycle(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Filters>,
) -> Api<PageResponse<Resource>> {
    list(&state, grants, paging, filters, None, true).await
}

/// 资源详情，附带关联数量和从原图派生的变体。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Detail {
    #[serde(flatten)]
    resource: Resource,
    association_count: i64,
    variants: Vec<Resource>,
}
/// 将资源 ID 与本次计算的访问地址配对。
#[derive(Serialize, ToSchema)]
struct ResourceUrl {
    id: Uuid,
    url: String,
}
/// 批量获取 URL 的资源主键集合，限制一次请求的数量。
#[derive(Deserialize, ToSchema, Validate)]
struct Ids {
    #[validate(length(min = 1, max = 100))]
    ids: Vec<Uuid>,
}
/// 使用资源所属驱动计算访问地址，私有对象使用限时签名。
fn signed(driver: &Storage, row: &Resource) -> Result<ResourceUrl, AppError> {
    Ok(ResourceUrl {
        id: row.id,
        url: driver
            .public_or_signed_get_url(&row.object_key, 900)
            .map_err(storage_error)?,
    })
}
/// 获取活跃资源、关联计数及派生资源列表。
#[utoipa::path(
    get, path = "/resource/objects/{id}", tag = "resource", operation_id = "resource_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])), responses((status = 200, body = Detail)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"查询资源详情","legacy":"resource.read"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Detail> {
    let resource = service::get(&state, id).await?;
    let association_count = pg::build(
        Query::select()
            .expr(Expr::col(Asterisk).count())
            .from(resource_associations::Entity)
            .and_where(Expr::col(AssociationColumn::ResourceId).eq(id)),
    )
    .scalar(&state.db.pool)
    .await?;
    let variants = pg::build(
        Query::select()
            .column(Asterisk)
            .from(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::ParentResourceId).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_null())
            .order_by(ResourceColumn::CreatedAt, Order::Asc)
            .order_by(ResourceColumn::Id, Order::Asc),
    )
    .all(&state.db.pool)
    .await?;
    Ok(Json(Detail {
        resource,
        association_count,
        variants,
    }))
}
/// 为指定资源取得可访问的公开或限时地址。
#[utoipa::path(
    get, path = "/resource/url/{id}", tag = "resource", operation_id = "resource_url",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])), responses((status = 200, body = ResourceUrl)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"获取资源链接","legacy":"resource.read"})))
)]
async fn url(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<ResourceUrl> {
    let row = service::get(&state, id).await?;
    let driver = config::driver(&state, Some(row.kind()?)).await?;
    signed(&driver, &row).map(Json)
}
/// 批量解析资源访问地址，按存储类型复用驱动。
#[utoipa::path(
    post, path = "/resource/urls", tag = "resource", operation_id = "resource_urls",
    request_body = Ids,
    security(("bearerAuth" = [])), responses((status = 200, body = Vec<ResourceUrl>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"批量获取资源链接","legacy":"resource.read"})))
)]
async fn urls(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<Ids>,
) -> Api<Vec<ResourceUrl>> {
    let rows: Vec<Resource> = pg::build(
        Query::select()
            .column(Asterisk)
            .from(resources_table::Entity)
            .and_where(
                Expr::col(ResourceColumn::Id).eq(PgFunc::any(Expr::value(input.ids.to_vec()))),
            )
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_null()),
    )
    .all(&state.db.pool)
    .await?;
    let by_id: HashMap<_, _> = rows.iter().map(|r| (r.id, r)).collect();
    let mut drivers = HashMap::new();
    let mut urls = Vec::with_capacity(input.ids.len());
    for id in input.ids {
        let row = by_id.get(&id).ok_or(AppError::NotFound)?;
        let kind = row.kind()?;
        if let std::collections::hash_map::Entry::Vacant(entry) = drivers.entry(kind.as_str()) {
            entry.insert(config::driver(&state, Some(kind)).await?);
        }
        urls.push(signed(&drivers[kind.as_str()], row)?);
    }
    Ok(Json(urls))
}
/// 列出资源与其他业务实体建立的关联。
#[utoipa::path(
    get, path = "/resource/association/{id}", tag = "resource", operation_id = "resource_associations",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])), responses((status = 200, body = Vec<Association>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"查询资源关联","legacy":"resource.read"})))
)]
async fn associations(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Vec<Association>> {
    service::get(&state, id).await?;
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(resource_associations::Entity)
                .and_where(Expr::col(AssociationColumn::ResourceId).eq(id))
                .order_by(AssociationColumn::CreatedAt, Order::Asc)
                .order_by(AssociationColumn::Id, Order::Asc),
        )
        .all(&state.db.pool)
        .await?,
    ))
}
/// 根据请求的图片规格生成派生资源，并记录父资源标识。
#[utoipa::path(
    post, path = "/resource/{id}/process-image", tag = "resource", operation_id = "resource_process",
    params(("id" = Uuid, Path)),
    request_body = ProcessOptions,
    security(("bearerAuth" = [])), responses((status = 200, body = Vec<Resource>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"生成派生图片","legacy":"resource.write"})))
)]
async fn process(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    body: Result<Json<ProcessOptions>, axum::extract::rejection::JsonRejection>,
) -> Api<Vec<Resource>> {
    let Json(input) = body.map_err(crate::extractors::json_error)?;
    Ok(Json(
        service::derive_images(&state, grants.subject, id, input).await?,
    ))
}
/// 将活跃资源移入回收站，物理文件保留供恢复。
#[utoipa::path(
    delete, path = "/resource/{id}", tag = "resource", operation_id = "resource_trash",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])), responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"将资源移入回收站","legacy":"resource.delete"})))
)]
async fn trash(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    service::soft_delete(&state, id, grants.subject).await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 恢复回收站中的记录，检查同键冲突和物理对象状态。
#[utoipa::path(
    put, path = "/resource/recycle/restore/{id}", tag = "resource", operation_id = "resource_restore",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])), responses((status = 200, body = Resource)),
    extensions(("x-rbac" = json!({"group":"resource.recycle","name":"恢复回收站资源","legacy":"resource.write"})))
)]
async fn restore(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Resource> {
    Ok(Json(service::restore(&state, id, grants.subject).await?))
}
/// 永久清除回收站资源，由服务层决定是否可删除对应物理文件。
#[utoipa::path(
    delete, path = "/resource/recycle/{id}", tag = "resource", operation_id = "resource_purge",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])), responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"resource.recycle","name":"彻底删除资源","legacy":"resource.delete"})))
)]
async fn purge(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    service::hard_delete(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 挂载资源目录、回收站和上传接口，原始文件内容由静态服务单独提供。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(direct::router())
        .merge(upload::router())
        .routes(routes!(index))
        .routes(routes!(local))
        .routes(routes!(r2))
        .routes(routes!(recycle))
        .routes(routes!(detail))
        .routes(routes!(url))
        .routes(routes!(urls))
        .routes(routes!(associations))
        .routes(routes!(process))
        .routes(routes!(trash))
        .routes(routes!(restore))
        .routes(routes!(purge))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
}
