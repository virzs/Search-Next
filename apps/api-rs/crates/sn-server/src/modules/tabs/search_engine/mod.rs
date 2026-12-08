//! 维护搜索及建议 URL 模板和启用状态，支持带版本的导入导出以及按名称更新或恢复。

pub(crate) mod models;
use super::{imports::*, prelude::*};
use crate::modules::public_cache::PublicCache;
use models::*;

/// 分页列出活跃的搜索引擎记录。
#[utoipa::path(
    get, path = "/tabs/search-engine", tag = "engines", operation_id = "engines_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<SearchEngine>)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"查询搜索引擎列表","legacy":"search.engine.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<SearchEngine>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取搜索引擎详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/search-engine/{id}", tag = "engines", operation_id = "engines_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchEngine)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"查询搜索引擎详情","legacy":"search.engine.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<SearchEngine> {
    store::detail(&state, id).await
}
/// 校验输入后创建搜索引擎记录。
#[utoipa::path(
    post, path = "/tabs/search-engine", tag = "engines", operation_id = "engines_create",
    request_body = SearchEngineInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchEngine)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"新增搜索引擎","legacy":"search.engine.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<SearchEngineInput>,
) -> Api<SearchEngine> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的搜索引擎记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/search-engine/{id}", tag = "engines", operation_id = "engines_update",
    params(("id" = Uuid, Path)),
    request_body = SearchEngineInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchEngine)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"修改搜索引擎","legacy":"search.engine.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<SearchEngineInput>,
) -> Api<SearchEngine> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的搜索引擎记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/search-engine/{id}", tag = "engines", operation_id = "engines_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"删除搜索引擎","legacy":"search.engine.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 设置或切换搜索引擎的启用状态。
#[utoipa::path(
    put, path = "/tabs/search-engine/{id}/enable", tag = "engines", operation_id = "engines_enable",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchEngine)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"设置搜索引擎启用状态","legacy":"search.engine.manage"})))
)]
async fn enable(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<SearchEngine> {
    let mut tx = state.db.pool.begin().await?;
    let row = store::switch_in(
        &mut tx,
        grants.subject,
        id,
        "is_enabled",
        input.and_then(|v| v.enabled),
    )
    .await?;
    PublicCache::Engines.commit(&state, tx).await?;
    Ok(Json(row))
}

/// 校验引擎名称与 URL 模板，然后保存可写字段。
async fn write(
    db: &mut sqlx::PgConnection,
    id: Option<Uuid>,
    input: SearchEngineInput,
) -> Result<SearchEngine, AppError> {
    if let Some(url) = &input.search_url {
        super::outbound::url(&url.replace("{query}", "test").replace("%s", "test"))?;
    }
    if let Some(Some(url)) = &input.suggest_url {
        super::outbound::url(&url.replace("{query}", "test").replace("%s", "test"))?;
    }
    store::save(db, id, store::fields(input)?, None).await
}
/// 在事务内校验并保存搜索引擎，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    _actor: Uuid,
    id: Option<Uuid>,
    input: SearchEngineInput,
) -> Api<SearchEngine> {
    let mut tx = store::locked(state, "search_engines").await?;
    let row = write(&mut tx, id, input).await?;
    PublicCache::Engines.commit(state, tx).await?;
    Ok(Json(row))
}
/// 执行搜索引擎的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = state.db.pool.begin().await?;
    store::remove::<SearchEngine>(&mut tx, id).await?;
    PublicCache::Engines.commit(state, tx).await
}
/// 列出启用的引擎供前台选择。
#[utoipa::path(
    get, path = "/tabs/search-engine/enabled", tag = "engines", operation_id = "engines_enabled",
    responses((status = 200, body = Vec<SearchEngine>))
)]
async fn enabled(State(state): State<AppState>) -> Api<Vec<SearchEngine>> {
    PublicCache::Engines
        .read(&state, |db| {
            Box::pin(
                async move { store::rows(db, Expr::col(Alias::new("is_enabled")).eq(true)).await },
            )
        })
        .await
}
/// 导出活跃引擎配置，保留再次导入所需的字段。
#[utoipa::path(
    get, path = "/tabs/search-engine/export", tag = "engines", operation_id = "engines_export",
    security(("bearerAuth" = [])),
    responses((status = 200, body = ExportBundle<SearchEngineInput>)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"导出搜索引擎","legacy":"search.engine.manage"})))
)]
async fn export(
    State(state): State<AppState>,
    _grants: UserPermissions,
) -> Api<ExportBundle<SearchEngineInput>> {
    let items = store::all::<SearchEngine>(&state, Condition::all())
        .await?
        .0
        .into_iter()
        .map(|r| SearchEngineInput {
            name: Some(r.name),
            description: Some(r.description),
            search_url: Some(r.search_url),
            suggest_url: Some(r.suggest_url),
            jsonp_code: Some(r.jsonp_code),
            is_enabled: Some(r.is_enabled),
            icon: Some(r.icon),
            sort_order: Some(r.sort_order),
        })
        .collect();
    Ok(Json(ExportBundle::new("search-engine", items)))
}
/// 按名称匹配引擎并在独立事务内新建、更新或恢复。
async fn import_one(state: &AppState, raw: Value) -> Result<Action, AppError> {
    let input: SearchEngineInput =
        serde_json::from_value(raw).map_err(|_| bad("搜索引擎字段无效"))?;
    let name = input
        .name
        .as_deref()
        .ok_or_else(|| bad("缺少搜索引擎名称"))?;
    let mut tx = store::locked(state, "search_engines").await?;
    let (id, action) = target::<SearchEngine>(&mut tx, "name", name, true).await?;
    write(&mut tx, id, input).await?;
    PublicCache::Engines.commit(state, tx).await?;
    Ok(action)
}
/// 校验包格式后逐项导入，返回各操作计数和逐行错误。
#[utoipa::path(
    post, path = "/tabs/search-engine/import", tag = "engines", operation_id = "engines_import",
    request_body = ImportBundle,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ImportReport)),
    extensions(("x-rbac" = json!({"group":"tabs.engines","name":"导入搜索引擎","legacy":"search.engine.manage"})))
)]
async fn import(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ImportBundle>,
) -> Api<ImportReport> {
    input.check("search-engine")?;
    let mut report = ImportReport::default();
    for item in input.items {
        let key = item["name"].as_str().unwrap_or("").to_owned();
        report.record(&key, import_one(&state, item).await);
    }
    Ok(Json(report))
}

/// 挂载 `/tabs/search-engine` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(enable))
        .routes(routes!(enabled))
        .routes(routes!(export))
        .routes(routes!(import))
}
