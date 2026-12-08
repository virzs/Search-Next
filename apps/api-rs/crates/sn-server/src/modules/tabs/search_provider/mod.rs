//! 维护搜索服务配置及唯一默认项。实际检索使用受限网络客户端，公开摘要不携带提供商配置中的凭据。
use crate::modules::query as pg;
use sea_orm::sea_query::{Alias, Asterisk, Expr, ExprTrait, Func, Order, Query};
use sn_db::entities::search_providers;
use sn_db::entities::search_providers::Column as ProviderColumn;

pub(crate) mod models;
use super::prelude::*;
use models::*;

/// 分页列出活跃的搜索提供商记录。
#[utoipa::path(
    get, path = "/search-provider", tag = "providers", operation_id = "providers_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<SearchProvider>)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"查询搜索提供商列表","legacy":"search.provider.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<SearchProvider>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取搜索提供商详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/search-provider/{id}", tag = "providers", operation_id = "providers_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchProvider)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"查询搜索提供商详情","legacy":"search.provider.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<SearchProvider> {
    store::detail(&state, id).await
}
/// 校验输入后创建搜索提供商记录。
#[utoipa::path(
    post, path = "/search-provider", tag = "providers", operation_id = "providers_create",
    request_body = SearchProviderInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchProvider)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"新增搜索提供商","legacy":"search.provider.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<SearchProviderInput>,
) -> Api<SearchProvider> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的搜索提供商记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/search-provider/{id}", tag = "providers", operation_id = "providers_update",
    params(("id" = Uuid, Path)),
    request_body = SearchProviderInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchProvider)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"修改搜索提供商","legacy":"search.provider.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<SearchProviderInput>,
) -> Api<SearchProvider> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的搜索提供商记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/search-provider/{id}", tag = "providers", operation_id = "providers_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"删除搜索提供商","legacy":"search.provider.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内保存搜索提供商的字段，创建和更新共用相同的校验。
async fn write(
    db: &mut sqlx::PgConnection,
    id: Option<Uuid>,
    mut input: SearchProviderInput,
) -> Result<SearchProvider, AppError> {
    if let Some(Some(url)) = &input.base_url {
        super::outbound::url(url)?;
    }
    if input.config.as_ref().is_some_and(|v| !v.is_object()) {
        return Err(bad("提供商配置必须为对象"));
    }
    if input.is_default == Some(true) {
        if input.enabled == Some(false) {
            return Err(bad("停用的提供商无法设为默认"));
        }
        input.enabled = Some(true);
        pg::build(
            Query::update()
                .table(search_providers::Entity)
                .value(ProviderColumn::IsDefault, Expr::value(false))
                .and_where(Expr::col(ProviderColumn::IsDefault).eq(true))
                .and_where(Expr::col(ProviderColumn::DeletedAt).is_null()),
        )
        .execute(&mut *db)
        .await?;
    } else if input.enabled == Some(false) {
        input.is_default = Some(false);
    }
    store::save(db, id, store::fields(input)?, None).await
}
/// 当前缺少默认项时，从启用的提供商中选取一个补位。
async fn ensure_default(db: &mut sqlx::PgConnection) -> Result<(), AppError> {
    pg::build(
        Query::update()
            .table(search_providers::Entity)
            .value(ProviderColumn::IsDefault, Expr::value(true))
            .and_where(
                Expr::col(ProviderColumn::Id).eq(pg::subquery(
                    Query::select()
                        .column(ProviderColumn::Id)
                        .from(search_providers::Entity)
                        .and_where(Expr::col(ProviderColumn::Enabled).eq(true))
                        .and_where(Expr::col(ProviderColumn::DeletedAt).is_null())
                        .order_by_expr(
                            Expr::col(ProviderColumn::Name).eq(pg::literal("google-serper")),
                            Order::Desc,
                        )
                        .order_by(ProviderColumn::Name, Order::Asc)
                        .limit(1)
                        .to_owned(),
                )),
            )
            .and_where(
                Expr::exists(
                    Query::select()
                        .expr(Expr::value(1))
                        .from(search_providers::Entity)
                        .and_where(Expr::col(ProviderColumn::IsDefault).eq(true))
                        .and_where(Expr::col(ProviderColumn::DeletedAt).is_null())
                        .to_owned(),
                )
                .not(),
            ),
    )
    .execute(db)
    .await?;
    Ok(())
}
/// 在事务内校验并保存搜索提供商，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    _actor: Uuid,
    id: Option<Uuid>,
    input: SearchProviderInput,
) -> Api<SearchProvider> {
    let mut tx = store::locked(state, "search_providers").await?;
    let row = write(&mut tx, id, input).await?;
    ensure_default(&mut tx).await?;
    let row = store::get(&mut tx, row.id).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 执行搜索提供商的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, "search_providers").await?;
    store::remove::<SearchProvider>(&mut tx, id).await?;
    ensure_default(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}
/// 对外展示的提供商标识及默认状态，省略连接配置与凭据。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ProviderSummary {
    id: Uuid,
    name: String,
    display_name: String,
    provider_type: String,
    is_default: bool,
}
/// 返回已启用的提供商摘要，默认提供商优先排列。
#[utoipa::path(
    get, path = "/search-provider/enabled", tag = "providers", operation_id = "providers_enabled",
    responses((status = 200, body = Vec<ProviderSummary>))
)]
async fn enabled(State(state): State<AppState>) -> Api<Vec<ProviderSummary>> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(search_providers::Entity)
                .and_where(Expr::col(ProviderColumn::DeletedAt).is_null())
                .and_where(Expr::col(ProviderColumn::Enabled).eq(true))
                .order_by(ProviderColumn::IsDefault, Order::Desc)
                .order_by(ProviderColumn::Name, Order::Asc),
        )
        .all(&state.db.pool)
        .await?,
    ))
}
/// 读取当前启用的默认提供商。
#[utoipa::path(
    get, path = "/search-provider/default", tag = "providers", operation_id = "providers_default_provider",
    responses((status = 200, body = ProviderSummary))
)]
async fn default_provider(State(state): State<AppState>) -> Api<ProviderSummary> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(search_providers::Entity)
                .and_where(Expr::col(ProviderColumn::DeletedAt).is_null())
                .and_where(Expr::col(ProviderColumn::Enabled).eq(true))
                .and_where(Expr::col(ProviderColumn::IsDefault).eq(true)),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 按名称读取指定提供商，供管理端配置查询。
#[utoipa::path(
    get, path = "/search-provider/name/{name}", tag = "providers", operation_id = "providers_named",
    params(("name" = String, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchProvider)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"按名称查询搜索提供商","legacy":"search.provider.manage"})))
)]
async fn named(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(name): ApiPath<String>,
) -> Api<SearchProvider> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(search_providers::Entity)
                .and_where(
                    Func::lower(Expr::col(ProviderColumn::Name)).eq(Func::lower(Expr::value(name))),
                )
                .and_where(Expr::col(ProviderColumn::DeletedAt).is_null()),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 提供商总数、启用数量和累计使用量。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ProviderStats {
    total: i64,
    enabled: i64,
    usage_count: i64,
}
/// 汇总活跃提供商的启用情况与使用次数。
#[utoipa::path(
    get, path = "/search-provider/stats", tag = "providers", operation_id = "providers_stats",
    security(("bearerAuth" = [])),
    responses((status = 200, body = ProviderStats)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"查询搜索提供商统计","legacy":"search.provider.manage"})))
)]
async fn stats(State(state): State<AppState>, _grants: UserPermissions) -> Api<ProviderStats> {
    use search_providers::Column as C;
    Ok(Json(
        pg::build(
            Query::select()
                .expr_as(Expr::col(Asterisk).count(), Alias::new("total"))
                .expr_as(
                    pg::count_if(Expr::col(C::Enabled).eq(true)),
                    Alias::new("enabled"),
                )
                .expr_as(
                    Func::coalesce([Expr::col(C::UsageCount).sum(), Expr::value(0)])
                        .cast_as(Alias::new("bigint")),
                    Alias::new("usage_count"),
                )
                .from(search_providers::Entity)
                .and_where(Expr::col(C::DeletedAt).is_null()),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 在事务内将指定提供商设为默认并维护单默认约束。
#[utoipa::path(
    put, path = "/search-provider/{id}/set-default", tag = "providers", operation_id = "providers_select_default",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = SearchProvider)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"设置默认搜索提供商","legacy":"search.provider.manage"})))
)]
async fn select_default(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<SearchProvider> {
    save(
        &state,
        grants.subject,
        Some(id),
        SearchProviderInput {
            is_default: Some(true),
            ..Default::default()
        },
    )
    .await
}
/// 一次提供商连通性检查的状态与诊断消息。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Probe {
    success: bool,
    message: String,
    latency_ms: u64,
}
/// 使用受限出站客户端测试所选提供商的连接配置。
#[utoipa::path(
    post, path = "/search-provider/{id}/test", tag = "providers", operation_id = "providers_test",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Probe)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"测试搜索提供商","legacy":"search.provider.manage"})))
)]
async fn test(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Probe> {
    let row = store::detail::<SearchProvider>(&state, id).await?.0;
    let (url, method, headers, body) = request_parts(&row, "Search Next", 1)?;
    let start = std::time::Instant::now();
    let response = state
        .public_network
        .fetch(url, method, headers, body, 0)
        .await;
    let success = response.is_ok_and(|(_, bytes)| match row.provider_type.as_str() {
        "serper" | "bing" | "duckduckgo" => serde_json::from_slice::<Value>(&bytes)
            .is_ok_and(|doc| doc.is_object() && doc.get("error").is_none()),
        _ => true,
    });
    pg::build(
        Query::update()
            .table(search_providers::Entity)
            .value(
                ProviderColumn::UsageCount,
                Expr::col(ProviderColumn::UsageCount).add(1),
            )
            .and_where(Expr::col(ProviderColumn::Id).eq(id)),
    )
    .execute(&state.db.pool)
    .await?;
    Ok(Json(Probe {
        success,
        message: if success {
            "请求成功"
        } else {
            "提供商地址或响应无效"
        }
        .into(),
        latency_ms: start.elapsed().as_millis() as u64,
    }))
}
/// 在事务内维护内置提供商。由模式参数决定是否重置种子配置。
async fn seed(state: &AppState, reset: bool) -> Api<Vec<SearchProvider>> {
    let mut tx = store::locked(state, "search_providers").await?;
    if reset {
        pg::build(
            Query::update()
                .table(search_providers::Entity)
                .value(ProviderColumn::DeletedAt, Expr::current_timestamp())
                .value(ProviderColumn::IsDefault, Expr::value(false))
                .and_where(Expr::col(ProviderColumn::DeletedAt).is_null()),
        )
        .execute(&mut *tx)
        .await?;
    }
    for (name, title, kind, url) in [
        (
            "google-serper",
            "Google Serper",
            "serper",
            "https://google.serper.dev/search",
        ),
        (
            "bing-search",
            "Bing Search",
            "bing",
            "https://api.bing.microsoft.com/v7.0/search",
        ),
        (
            "duckduckgo",
            "DuckDuckGo",
            "duckduckgo",
            "https://api.duckduckgo.com/",
        ),
    ] {
        // 内置提供商按活跃记录的 lower(name) 局部索引去重，保留已配置的提供商。
        sqlx::query(
            "
            INSERT INTO search_providers(id,
                            name, display_name, provider_type, base_url, enabled)
            VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT (lower(name))
            WHERE deleted_at IS NULL DO NOTHING
        ",
        )
        .bind(new_id())
        .bind(name)
        .bind(title)
        .bind(kind)
        .bind(url)
        .bind(kind != "bing")
        .execute(&mut *tx)
        .await?;
    }
    ensure_default(&mut tx).await?;
    let rows = store::rows(&mut tx, Condition::all()).await?;
    tx.commit().await?;
    Ok(Json(rows))
}
/// 补齐内置搜索提供商及默认项。
#[utoipa::path(
    post, path = "/search-provider/seed/init", tag = "providers", operation_id = "providers_init",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<SearchProvider>)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"初始化搜索提供商","legacy":"search.provider.manage"})))
)]
async fn init(State(state): State<AppState>, _grants: UserPermissions) -> Api<Vec<SearchProvider>> {
    seed(&state, false).await
}
/// 根据内置种子重置提供商配置。
#[utoipa::path(
    post, path = "/search-provider/seed/reset", tag = "providers", operation_id = "providers_reset",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<SearchProvider>)),
    extensions(("x-rbac" = json!({"group":"tabs.providers","name":"重置搜索提供商","legacy":"search.provider.manage"})))
)]
async fn reset(
    State(state): State<AppState>,
    _grants: UserPermissions,
) -> Api<Vec<SearchProvider>> {
    seed(&state, true).await
}

/// 挂载 `/search-provider` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(enabled))
        .routes(routes!(default_provider))
        .routes(routes!(named))
        .routes(routes!(stats))
        .routes(routes!(select_default))
        .routes(routes!(test))
        .routes(routes!(init))
        .routes(routes!(reset))
}

/// 由提供商类型与配置组装的 HTTP 方法、请求头和可选正文等请求参数。
type SearchRequest = (
    reqwest::Url,
    reqwest::Method,
    reqwest::header::HeaderMap,
    Option<Value>,
);
/// 根据提供商协议生成搜索请求，将密钥放在相应的授权位置。
fn request_parts(
    row: &SearchProvider,
    query: &str,
    limit: usize,
) -> Result<SearchRequest, AppError> {
    let mut url = super::outbound::url(
        row.base_url
            .as_deref()
            .ok_or_else(|| bad("请先配置提供商地址"))?,
    )?;
    let mut headers = reqwest::header::HeaderMap::new();
    let (method, body) = if row.provider_type == "serper" {
        if let Some(key) = row.config["apiKey"].as_str() {
            headers.insert("x-api-key", key.parse().map_err(|_| bad("凭据格式无效"))?);
        }
        (reqwest::Method::POST, Some(json!({"q":query,"num":limit})))
    } else {
        if row.provider_type == "bing"
            && let Some(key) = row.config["apiKey"].as_str()
        {
            headers.insert(
                "ocp-apim-subscription-key",
                key.parse().map_err(|_| bad("凭据格式无效"))?,
            );
        }
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("count", &limit.to_string())
            .append_pair("format", "json");
        (reqwest::Method::GET, None)
    };
    if !headers.is_empty() && url.scheme() != "https" {
        return Err(bad("携带凭据的提供商请求需要 HTTPS"));
    }
    Ok((url, method, headers, body))
}
/// 选择启用的提供商，通过受限网络策略获取搜索资料并记录使用量。
pub(crate) async fn search_documents(
    state: &AppState,
    name: Option<&str>,
    query: &str,
    limit: usize,
) -> Result<(String, Value), AppError> {
    let row: SearchProvider = pg::build(
        Query::select()
            .column(Asterisk)
            .from(search_providers::Entity)
            .and_where(Expr::col(ProviderColumn::DeletedAt).is_null())
            .and_where(Expr::col(ProviderColumn::Enabled).eq(true))
            .and_where(
                Expr::value(name.to_owned())
                    .cast_as(Alias::new("text"))
                    .is_null()
                    .or(Func::lower(Expr::col(ProviderColumn::Name))
                        .eq(Func::lower(Expr::value(name.to_owned())))),
            )
            .order_by(ProviderColumn::IsDefault, Order::Desc)
            .order_by(ProviderColumn::Name, Order::Asc)
            .limit(1),
    )
    .optional(&state.db.pool)
    .await?
    .ok_or_else(|| bad("没有可用的搜索提供商"))?;
    let (url, method, headers, body) = request_parts(&row, query, limit)?;
    let response = state
        .public_network
        .fetch(url, method, headers, body, 0)
        .await;
    pg::build(
        Query::update()
            .table(search_providers::Entity)
            .value(
                ProviderColumn::UsageCount,
                Expr::col(ProviderColumn::UsageCount).add(1),
            )
            .and_where(Expr::col(ProviderColumn::Id).eq(row.id)),
    )
    .execute(&state.db.pool)
    .await?;
    let (_, bytes) = response?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| AppError::BadGateway)?;
    if value.get("error").is_some() {
        return Err(AppError::BadGateway);
    }
    let items = [
        Some(&value),
        value.get("organic"),
        value.pointer("/webPages/value"),
        value.get("results"),
        value.get("sources"),
        value.get("RelatedTopics"),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_array)
    .ok_or(AppError::BadGateway)?;
    let mut sources = Vec::new();
    let mut pending = items.iter().rev().collect::<Vec<_>>();
    while let Some(item) = pending.pop() {
        if sources.len() == limit {
            break;
        }
        if let Some(topics) = item["Topics"].as_array() {
            pending.extend(topics.iter().rev());
            continue;
        }
        let text = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| item[*key].as_str())
                .unwrap_or("")
                .chars()
                .take(4096)
                .collect::<String>()
        };
        sources.push(json!({"title":text(&["title","name","Text"]),"url":text(&["url","link","FirstURL"]),"snippet":text(&["snippet","description","Text"])}));
    }
    Ok((row.name, json!(sources)))
}
