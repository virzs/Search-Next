//! 在用户级事务内保存桌面快照，校验单次体积并按版本上限淘汰旧记录。后台查询提供汇总及版本级操作。
use crate::{extractors::AuthUser, modules::query as pg};
use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Alias, Asterisk, Expr, Func, Order, Query, SimpleExpr};
use sn_db::entities::apps::Column as AppColumn;
use sn_db::entities::user_data_syncs::Column as BackupColumn;
use sn_db::entities::{apps as apps_table, user_data_syncs, users as users_table};

mod fingerprint;
mod models;
use super::prelude::*;
use models::*;
/// 创建备份的用户数据与可选名称，服务端独立计算大小和摘要。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Snapshot {
    /// 可选的最新备份标识，过期时拒绝本次同步。
    expected_latest_id: Option<Uuid>,
    #[validate(length(min = 1, max = 150))]
    name: Option<String>,
    payload: Value,
}
/// 只修改备份的展示名称，保留原始快照内容。
#[derive(Deserialize, Validate, ToSchema)]
struct Rename {
    #[validate(length(min = 1, max = 150))]
    name: String,
}
/// 管理端版本列表所需的备份元数据，不加载整份用户快照。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct BackupSummary {
    id: Uuid,
    name: String,
    byte_size: i64,
    item_count: i32,
    plugin_summary: Value,
    last_synced_at: DateTime<Utc>,
}
/// 按用户汇总活跃备份的数量、总大小与最近同步时间。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct UserSyncStats {
    user_id: Uuid,
    username: String,
    email: String,
    versions: i64,
    total_bytes: i64,
    last_synced_at: DateTime<Utc>,
}
/// 备份中引用的应用、版本及出现次数，供生成插件摘要。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginUsage {
    app_id: Uuid,
    name: String,
    version: Option<String>,
    count: i32,
}
/// 遍历快照中的桌面条目，统计可识别应用的引用次数。
fn desktop_plugins(
    items: &serde_json::Map<String, Value>,
) -> std::collections::BTreeMap<Uuid, i32> {
    let mut counts = std::collections::BTreeMap::new();
    let Some(layout) = items.get("SEARCH_NEXT_DESKTOP_LIST") else {
        return counts;
    };
    let decoded;
    let root = if let Some(text) = layout.as_str() {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return counts;
        };
        decoded = value;
        &decoded
    } else {
        layout
    };
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if let Some(array) = node.as_array() {
            stack.extend(array);
            continue;
        }
        let id = [
            node.get("appId").and_then(Value::as_str),
            node.pointer("/data/appConfig/id").and_then(Value::as_str),
            node.get("type")
                .and_then(Value::as_str)
                .and_then(app_suffix),
            node.get("dataType")
                .and_then(Value::as_str)
                .and_then(app_suffix),
        ]
        .into_iter()
        .flatten()
        .find_map(|v| v.parse::<Uuid>().ok());
        if let Some(id) = id {
            *counts.entry(id).or_default() += 1;
        }
        if let Some(children) = node.get("children") {
            stack.push(children);
        }
    }
    counts
}
/// 从桌面应用标识中提取可匹配数据库主键的部分。
fn app_suffix(value: &str) -> Option<&str> {
    value
        .strip_prefix("app:")
        .or_else(|| value.strip_prefix("app-launcher:"))
}

/// 列出当前用户自己的活跃备份版本。
#[utoipa::path(
    get, path = "/tabs/user-data/sync", tag = "backups", operation_id = "backups_list",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<Backup>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn list(State(state): State<AppState>, AuthUser(claims): AuthUser) -> Api<Vec<Backup>> {
    store::all(&state, Expr::col(Alias::new("user_id")).eq(claims.sub)).await
}
/// 检查用户配额后写入新快照，并在同一事务内淘汰超出保留数量的旧版本。
#[utoipa::path(
    put, path = "/tabs/user-data/sync", tag = "backups", operation_id = "backups_sync",
    request_body = Snapshot,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Backup),(status = 409, description = "最新备份已变化或配额为零")),
    extensions(("x-access" = json!("self-service")))
)]
async fn sync(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ValidatedJson(input): ValidatedJson<Snapshot>,
) -> Api<Backup> {
    let (payload, size, hash, item_count, counts) = tokio::task::spawn_blocking(move || {
        let mut payload = input.payload;
        // 递归排序对象键，数组仍按客户端顺序保存；计量仍以快照原有 JSON 编码为准。
        payload.sort_all_objects();
        let object = payload
            .as_object()
            .ok_or_else(|| bad("快照须为 JSON 对象"))?;
        let items = match object.get("items") {
            Some(items) => items
                .as_object()
                .ok_or_else(|| bad("快照 items 须为对象"))?,
            None => object,
        };
        let size = serde_json::to_vec(&payload)
            .map_err(|_| AppError::Internal)?
            .len() as i64;
        let hash = fingerprint::digest(&payload)?;
        let count = items.len() as i32;
        let apps = desktop_plugins(items);
        Ok::<_, AppError>((payload, size, hash, count, apps))
    })
    .await
    .map_err(|_| AppError::Internal)??;
    let mut tx = super::desktop::limits::user_tx(&state, claims.sub).await?;
    let latest: Option<(Uuid, String, Option<String>)> = pg::build(
        Query::select()
            .columns([
                BackupColumn::Id,
                BackupColumn::Name,
                BackupColumn::ContentHash,
            ])
            .from(user_data_syncs::Entity)
            .and_where(Expr::col(BackupColumn::UserId).eq(claims.sub))
            .and_where(Expr::col(BackupColumn::DeletedAt).is_null())
            .order_by(BackupColumn::LastSyncedAt, Order::Desc)
            .order_by(BackupColumn::Id, Order::Desc)
            .limit(1)
            .lock_exclusive(),
    )
    .optional(&mut *tx)
    .await?;
    if input
        .expected_latest_id
        .is_some_and(|expected| latest.as_ref().is_none_or(|row| row.0 != expected))
    {
        return Err(AppError::Conflict("最新备份已变化，请重新同步".into()));
    }
    let limits = super::desktop::limits::effective(&mut tx, Some(claims.sub)).await?;
    if size > limits.max_sync_bytes {
        return Err(AppError::PayloadTooLarge);
    }
    if limits.max_sync_backups == 0 {
        return Err(AppError::Conflict("云备份配额为零".into()));
    }
    if let Some((id, name, previous)) = latest
        && input.name.as_ref().is_none_or(|n| n == &name)
        && previous.as_ref().is_none_or(|h| h == &hash)
    {
        let mut touch = Query::update();
        touch
            .table(user_data_syncs::Entity)
            .value(
                BackupColumn::LastSyncedAt,
                Func::cust(Alias::new("clock_timestamp")),
            )
            .and_where(Expr::col(BackupColumn::Id).eq(id));
        if previous.is_none() {
            // 旧记录没有摘要时由 JSONB 比较实际内容，相同才补写摘要，避免误合并已有历史。
            touch
                .and_where(Expr::col(BackupColumn::Payload).eq(payload.clone()))
                .value(BackupColumn::ContentHash, hash.as_str());
        }
        if let Some(row) = pg::build(touch.returning_all()).optional(&mut *tx).await? {
            tx.commit().await?;
            return Ok(Json(row));
        }
    }
    let ids: Vec<_> = counts.keys().copied().collect();
    let apps: Vec<(Uuid, String, Option<String>)> = pg::build(
        Query::select()
            .columns([AppColumn::Id, AppColumn::Name, AppColumn::Version])
            .from(apps_table::Entity)
            .and_where(Expr::col(AppColumn::Id).eq(PgFunc::any(Expr::value(ids.to_vec()))))
            .and_where(Expr::col(AppColumn::DeletedAt).is_null())
            .order_by(AppColumn::Id, Order::Asc),
    )
    .all(&mut *tx)
    .await?;
    let summary: Vec<_> = apps
        .into_iter()
        .map(|(app_id, name, version)| PluginUsage {
            app_id,
            name,
            version,
            count: counts[&app_id],
        })
        .collect();
    let row: Backup = pg::build(
        pg::insert(
            user_data_syncs::Entity,
            [
                (BackupColumn::Id, Expr::value(new_id())),
                (BackupColumn::UserId, Expr::value(claims.sub)),
                (
                    BackupColumn::Name,
                    Expr::value(input.name.unwrap_or_else(|| Utc::now().to_rfc3339())),
                ),
                (BackupColumn::Payload, Expr::value(payload)),
                (BackupColumn::ContentHash, Expr::value(hash)),
                (BackupColumn::ByteSize, Expr::value(size)),
                (BackupColumn::ItemCount, Expr::value(item_count)),
                (BackupColumn::PluginSummary, Expr::value(json!(summary))),
                (
                    BackupColumn::LastSyncedAt,
                    SimpleExpr::from(Func::cust(Alias::new("clock_timestamp"))),
                ),
            ],
        )
        .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    pg::build(
        Query::update()
            .table(user_data_syncs::Entity)
            .value(BackupColumn::DeletedAt, Expr::current_timestamp())
            .and_where(
                Expr::col(BackupColumn::Id).in_subquery(
                    Query::select()
                        .column(BackupColumn::Id)
                        .from(user_data_syncs::Entity)
                        .and_where(Expr::col(BackupColumn::UserId).eq(claims.sub))
                        .and_where(Expr::col(BackupColumn::DeletedAt).is_null())
                        .order_by(BackupColumn::LastSyncedAt, Order::Desc)
                        .order_by(BackupColumn::Id, Order::Desc)
                        .offset(i64::from(limits.max_sync_backups) as u64)
                        .to_owned(),
                ),
            ),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 在当前用户的备份范围内重命名指定版本。
#[utoipa::path(
    put, path = "/tabs/user-data/sync/{id}/name", tag = "backups", operation_id = "backups_rename",
    params(("id" = Uuid, Path)),
    request_body = Rename,
    security(("bearerAuth" = [])),
    responses((status = 200, body = BackupSummary)),
    extensions(("x-access" = json!("self-service")))
)]
async fn rename(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<Rename>,
) -> Api<BackupSummary> {
    Ok(Json(
        pg::build(
            Query::update()
                .table(user_data_syncs::Entity)
                .value(BackupColumn::Name, Expr::value(input.name))
                .and_where(Expr::col(BackupColumn::Id).eq(id))
                .and_where(Expr::col(BackupColumn::UserId).eq(claims.sub))
                .and_where(Expr::col(BackupColumn::DeletedAt).is_null())
                .returning_all(),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 管理端按用户汇总同步次数、体积与最近同步时间。
#[utoipa::path(
    get, path = "/tabs/user-data/sync/admin", tag = "backups", operation_id = "backups_stats",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<UserSyncStats>)),
    extensions(("x-rbac" = json!({"group":"tabs.backups","name":"查询云同步统计","legacy":"tabs.sync.manage"})))
)]
async fn stats(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<UserSyncStats>> {
    use user_data_syncs::Column as Sync;
    use users_table::Column as User;
    let user_id = (user_data_syncs::Entity, Sync::UserId);
    let mut query = Query::select();
    query
        .from(user_data_syncs::Entity)
        .inner_join(
            users_table::Entity,
            Expr::col(user_id).equals((users_table::Entity, User::Id)),
        )
        .and_where(Expr::col((users_table::Entity, User::DeletedAt)).is_null())
        .and_where(Expr::col((user_data_syncs::Entity, Sync::DeletedAt)).is_null());
    if let Some(search) = filters.search {
        let name_and_email = Func::cust(Alias::new("concat_ws"))
            .arg(pg::literal(" "))
            .arg(Expr::col(User::Username))
            .arg(Expr::col(User::Email));
        query.and_where(pg::contains_text(name_and_email, search));
    }
    let mut db = state.db.pool.acquire().await?;
    let total = pg::build(query.clone().expr(Expr::col(user_id).count_distinct()))
        .scalar(&mut *db)
        .await?;
    // 数据按用户分组，统计总数时也只计算不同的用户。
    query
        .column(user_id)
        .columns([User::Username, User::Email])
        .expr_as(Expr::col(Asterisk).count(), Alias::new("versions"))
        .expr_as(
            Expr::col(Sync::ByteSize)
                .sum()
                .cast_as(Alias::new("bigint")),
            Alias::new("total_bytes"),
        )
        .expr_as(Expr::col(Sync::LastSyncedAt).max(), Sync::LastSyncedAt)
        .group_by_col(user_id)
        .group_by_col((users_table::Entity, User::Id))
        .order_by(Sync::LastSyncedAt, Order::Desc)
        .order_by(user_id, Order::Asc)
        .limit(paging.limit() as u64)
        .offset(paging.offset() as u64);
    Ok(paging.result(pg::build(&query).all(&mut *db).await?, total))
}
/// 列出指定用户的备份摘要，供管理员逐个核对版本。
#[utoipa::path(
    get, path = "/tabs/user-data/sync/admin/{userId}/versions", tag = "backups", operation_id = "backups_versions",
    params(("userId" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<BackupSummary>)),
    extensions(("x-rbac" = json!({"group":"tabs.backups","name":"查询云同步备份版本","legacy":"tabs.sync.manage"})))
)]
async fn versions(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Vec<BackupSummary>> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(user_data_syncs::Entity)
                .and_where(Expr::col(BackupColumn::UserId).eq(id))
                .and_where(Expr::col(BackupColumn::DeletedAt).is_null())
                .order_by(BackupColumn::LastSyncedAt, Order::Desc)
                .order_by(BackupColumn::Id, Order::Desc),
        )
        .all(&state.db.pool)
        .await?,
    ))
}
/// 由管理员软删除指定备份版本。
#[utoipa::path(
    delete, path = "/tabs/user-data/sync/admin/versions/{id}", tag = "backups", operation_id = "backups_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.backups","name":"删除云同步备份","legacy":"tabs.sync.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    store::remove::<Backup>(&mut *state.db.pool.acquire().await?, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/tabs/user-data/sync` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(sync))
        .routes(routes!(rename))
        .routes(routes!(stats))
        .routes(routes!(versions))
        .routes(routes!(delete))
}
