//! 维护应用目录、运行配置、文件与预览关联。包安装和活跃版本切换交由 package 模块处理。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Query};
use sn_db::entities::app_resources::Column as AppResourceColumn;
use sn_db::entities::resource_associations::Column as AssociationColumn;
use sn_db::entities::{app_resources, resource_associations};

mod classify;
mod collection;
pub(crate) mod models;
mod package;
use super::prelude::*;
use models::*;

/// 分页列出活跃的应用记录。
#[utoipa::path(
    get, path = "/tabs/app", tag = "apps", operation_id = "apps_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<App>)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"查询应用列表","legacy":"app.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<App>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取应用详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/app/{id}", tag = "apps", operation_id = "apps_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = App)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"查询应用详情","legacy":"app.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<App> {
    store::detail(&state, id).await
}
/// 校验输入后创建应用记录。
#[utoipa::path(
    post, path = "/tabs/app", tag = "apps", operation_id = "apps_create",
    request_body = AppInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = App)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"新增应用","legacy":"app.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<AppInput>,
) -> Api<App> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的应用记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/app/{id}", tag = "apps", operation_id = "apps_update",
    params(("id" = Uuid, Path)),
    request_body = AppInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = App)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"修改应用","legacy":"app.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<AppInput>,
) -> Api<App> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的应用记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/app/{id}", tag = "apps", operation_id = "apps_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"删除应用","legacy":"app.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 设置或切换应用的启用状态。
#[utoipa::path(
    put, path = "/tabs/app/{id}/enable", tag = "apps", operation_id = "apps_enable",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = App)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"设置应用启用状态","legacy":"app.manage"})))
)]
async fn enable(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<App> {
    store::switch(
        &state,
        grants.subject,
        id,
        "enabled",
        input.and_then(|v| v.enabled),
    )
    .await
}

/// 替换应用的文件或预览资源关系，同时维护资源侧的业务关联。
async fn resources(
    db: &mut sqlx::PgConnection,
    app: Uuid,
    kind: &str,
    ids: &[Uuid],
) -> Result<(), AppError> {
    if ids.len() > 1001 {
        return Err(bad("应用资源过多"));
    }
    pg::build(
        Query::delete()
            .from_table(app_resources::Entity)
            .and_where(Expr::col(AppResourceColumn::AppId).eq(app))
            .and_where(Expr::col(AppResourceColumn::Kind).eq(kind)),
    )
    .execute(&mut *db)
    .await?;
    pg::build(
        Query::delete()
            .from_table(resource_associations::Entity)
            .and_where(Expr::col(AssociationColumn::TargetId).eq(app))
            .and_where(Expr::col(AssociationColumn::TargetType).eq(format!("app_{kind}"))),
    )
    .execute(&mut *db)
    .await?;
    let count: i64 = pg::locked_ids(sn_db::entities::resources::Entity, ids)
        .scalar(&mut *db)
        .await?;
    if count as usize != ids.len() {
        return Err(bad("资源不存在或重复"));
    }
    let mut files = Query::insert();
    files
        .into_table(app_resources::Entity)
        .columns([
            AppResourceColumn::AppId,
            AppResourceColumn::ResourceId,
            AppResourceColumn::Kind,
            AppResourceColumn::SortOrder,
        ])
        .select_from(
            Query::select()
                .expr(Expr::value(app))
                .expr(pg::unnest_ids(ids))
                .expr(Expr::value(kind))
                .expr(pg::positions(ids.len()))
                .to_owned(),
        )
        .expect("文件与排序投影匹配");
    pg::build(&files).execute(&mut *db).await?;
    let associations: Vec<_> = ids.iter().map(|_| new_id()).collect();
    let mut links = Query::insert();
    links
        .into_table(resource_associations::Entity)
        .columns([
            AssociationColumn::Id,
            AssociationColumn::ResourceId,
            AssociationColumn::TargetType,
            AssociationColumn::TargetId,
        ])
        .select_from(
            Query::select()
                .expr(pg::unnest_ids(&associations))
                .expr(pg::unnest_ids(ids))
                .expr(Expr::value(format!("app_{kind}")))
                .expr(Expr::value(app))
                .to_owned(),
        )
        .expect("资源关联投影匹配")
        .on_conflict(
            sea_orm::sea_query::OnConflict::new()
                .do_nothing()
                .to_owned(),
        );
    pg::build(&links).execute(db).await?;
    Ok(())
}
/// 校验尺寸选项和默认尺寸引用，防止默认布局指向不存在的规格。
fn check_sizes(sizes: &[Value], default: &str) -> Result<(), AppError> {
    let mut ids = std::collections::HashSet::new();
    for size in sizes {
        let id = size["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| bad("缺少尺寸 ID"))?;
        if !ids.insert(id)
            || size["row"].as_u64().unwrap_or(0) == 0
            || size["col"].as_u64().unwrap_or(0) == 0
        {
            return Err(bad("尺寸 ID 重复或行列数无效"));
        }
    }
    if !ids.contains(default) {
        return Err(bad("默认尺寸不存在"));
    }
    Ok(())
}
/// 在事务内校验并保存应用，由调用方指定新建或更新。
async fn save(state: &AppState, actor: Uuid, id: Option<Uuid>, mut input: AppInput) -> Api<App> {
    let mut tx = store::locked(state, "apps").await?;
    let previous = if let Some(id) = id {
        Some(store::get::<App>(&mut tx, id).await?)
    } else {
        None
    };
    if let Some(Some(dir)) = &input.dir {
        sn_storage::sanitize_dir(dir).map_err(crate::modules::resource::storage_error)?;
    }
    let (files, previews) = (input.file_ids.take(), input.preview_ids.take());
    let row = store::save::<App>(&mut tx, id, store::fields(input)?, Some(actor)).await?;
    check_sizes(
        row.size_configs
            .as_array()
            .ok_or_else(|| bad("sizeConfigs 须为数组"))?,
        &row.default_size_id,
    )?;
    if !row.settings_schema.is_array() || !row.screenshots.is_array() {
        return Err(bad("截图和设置定义须为数组"));
    }
    super::asset_ref(
        &mut tx,
        previous.and_then(|r| r.icon_resource_id),
        row.icon_resource_id,
        "app_icon",
        row.id,
    )
    .await?;
    if let Some(ids) = files {
        resources(&mut tx, row.id, "file", &ids).await?
    }
    if let Some(ids) = previews {
        resources(&mut tx, row.id, "preview", &ids).await?
    }
    let result = store::get(&mut tx, row.id).await?;
    tx.commit().await?;
    Ok(Json(result))
}
/// 执行应用的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, "apps").await?;
    store::remove::<App>(&mut tx, id).await?;
    pg::build(
        Query::delete()
            .from_table(resource_associations::Entity)
            .and_where(Expr::col(AssociationColumn::TargetId).eq(id))
            .and_where(Expr::col(AssociationColumn::TargetType).is_in([
                "app_icon",
                "app_file",
                "app_preview",
            ])),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
/// 分页读取启用的应用，供前台目录展示。
#[utoipa::path(
    get, path = "/tabs/app/public", tag = "apps", operation_id = "apps_public",
    params(Paging,Search),
    responses((status = 200, body = PageResponse<App>))
)]
async fn public(
    State(state): State<AppState>,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<App>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("enabled")).eq(true),
    )
    .await
}
/// 只读取对外启用的应用详情。
#[utoipa::path(
    get, path = "/tabs/app/public/{id}", tag = "apps", operation_id = "apps_public_detail",
    params(("id" = Uuid, Path)),
    responses((status = 200, body = App))
)]
async fn public_detail(State(state): State<AppState>, ApiPath(id): ApiPath<Uuid>) -> Api<App> {
    let row = store::detail::<App>(&state, id).await?;
    if !row.enabled {
        return Err(AppError::NotFound);
    }
    Ok(row)
}
/// 查询指定应用的版本记录，供管理端查看发布历史。
#[utoipa::path(
    get, path = "/tabs/app/{id}/versions", tag = "apps", operation_id = "apps_versions",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<AppVersion>)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"查询应用版本","legacy":"app.manage"})))
)]
async fn versions(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Vec<AppVersion>> {
    store::active(&mut *state.db.pool.acquire().await?, "apps", id).await?;
    store::all(&state, Expr::col(Alias::new("app_id")).eq(id)).await
}

/// 合并应用目录、分类、合集、包安装与版本文件读取路由。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(classify::router())
        .merge(collection::router())
        .merge(package::router())
        .merge(package::assets_router())
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(enable))
        .routes(routes!(public))
        .routes(routes!(public_detail))
        .routes(routes!(versions))
}
