//! 分别存储管理员模板和用户布局。写入事务维护全局单活跃模板与每个用户的默认配置，并在创建时执行配额检查。
use crate::modules::public_cache::PublicCache;
use crate::modules::query as pg;
use sea_orm::sea_query::{Asterisk, Expr, Query};
use sn_db::entities::admin_desktop_configs::Column as AdminConfigColumn;
use sn_db::entities::user_desktop_configs::Column as UserConfigColumn;
use sn_db::entities::{admin_desktop_configs, user_desktop_configs};

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的管理桌面配置记录。
#[utoipa::path(
    get, path = "/tabs/desktop/config/admin", tag = "desktop_config", operation_id = "desktop_config_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<AdminDesktop>)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_config","name":"查询桌面配置列表","legacy":"desktop.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<AdminDesktop>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取管理桌面配置详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/desktop/config/admin/{id}", tag = "desktop_config", operation_id = "desktop_config_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = AdminDesktop)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_config","name":"查询桌面配置详情","legacy":"desktop.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<AdminDesktop> {
    store::detail(&state, id).await
}
/// 校验输入后创建管理桌面配置记录。
#[utoipa::path(
    post, path = "/tabs/desktop/config/admin", tag = "desktop_config", operation_id = "desktop_config_create",
    request_body = AdminDesktopInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AdminDesktop)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_config","name":"新增桌面配置","legacy":"desktop.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<AdminDesktopInput>,
) -> Api<AdminDesktop> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的管理桌面配置记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/desktop/config/admin/{id}", tag = "desktop_config", operation_id = "desktop_config_update",
    params(("id" = Uuid, Path)),
    request_body = AdminDesktopInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = AdminDesktop), (status = 409, description = "配置版本已变化")),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_config","name":"修改桌面配置","legacy":"desktop.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<AdminDesktopInput>,
) -> Api<AdminDesktop> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的管理桌面配置记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/desktop/config/admin/{id}", tag = "desktop_config", operation_id = "desktop_config_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_config","name":"删除桌面配置","legacy":"desktop.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 锁住目标行后校验客户端看到的版本。个人配置先限定归属，避免泄露其他用户的版本。
async fn check_version(
    db: &mut sqlx::PgConnection,
    id: Uuid,
    user: Option<Uuid>,
    expected: Option<i32>,
) -> Result<(), AppError> {
    let mut query = Query::select();
    if let Some(user) = user {
        query
            .column(UserConfigColumn::Version)
            .from(user_desktop_configs::Entity)
            .and_where(Expr::col(UserConfigColumn::UserId).eq(user))
            .and_where(Expr::col(UserConfigColumn::Id).eq(id))
            .and_where(Expr::col(UserConfigColumn::DeletedAt).is_null());
    } else {
        query
            .column(AdminConfigColumn::Version)
            .from(admin_desktop_configs::Entity)
            .and_where(Expr::col(AdminConfigColumn::Id).eq(id))
            .and_where(Expr::col(AdminConfigColumn::DeletedAt).is_null());
    }
    let version: i32 = pg::build(query.lock_exclusive()).scalar(db).await?;
    if expected.is_some_and(|v| v != version) {
        return Err(AppError::Conflict(
            "桌面配置已更新，请重新读取后再保存".into(),
        ));
    }
    Ok(())
}

/// 在事务内校验并保存管理桌面配置，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    mut input: AdminDesktopInput,
) -> Api<AdminDesktop> {
    let expected = input.expected_version.take();
    let mut tx = store::locked(state, "admin_desktop_configs").await?;
    if let Some(id) = id {
        check_version(&mut tx, id, None, expected).await?;
    }
    if input.is_active == Some(true) {
        let mut demote = Query::update();
        if let Some(id) = id {
            demote.and_where(Expr::col(AdminConfigColumn::Id).ne(id));
        }
        pg::build(
            demote
                .table(admin_desktop_configs::Entity)
                .value(AdminConfigColumn::IsActive, Expr::value(false))
                .and_where(Expr::col(AdminConfigColumn::DeletedAt).is_null())
                .and_where(Expr::col(AdminConfigColumn::IsActive).eq(true)),
        )
        .execute(&mut *tx)
        .await?;
    }
    let row = store::save(&mut tx, id, store::fields(input)?, Some(actor)).await?;
    PublicCache::Desktop.commit(state, tx).await?;
    Ok(Json(row))
}
/// 执行管理桌面配置的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, "admin_desktop_configs").await?;
    if store::get::<AdminDesktop>(&mut tx, id).await?.is_active {
        return Err(AppError::Conflict("请先切换当前激活的桌面配置".into()));
    }
    store::remove::<AdminDesktop>(&mut tx, id).await?;
    PublicCache::Desktop.commit(state, tx).await?;
    Ok(())
}
/// 读取当前启用的管理模板，尚未设置时允许为空。
#[utoipa::path(
    get, path = "/tabs/desktop/config/admin/active", tag = "desktop_config", operation_id = "desktop_config_active",
    responses((status = 200, body = Option<AdminDesktop>))
)]
async fn active(State(state): State<AppState>) -> Api<Option<AdminDesktop>> {
    PublicCache::Desktop
        .read(&state, |db| {
            Box::pin(async move {
                Ok(pg::build(
                    Query::select()
                        .column(Asterisk)
                        .from(admin_desktop_configs::Entity)
                        .and_where(Expr::col(AdminConfigColumn::IsActive).eq(true))
                        .and_where(Expr::col(AdminConfigColumn::DeletedAt).is_null()),
                )
                .optional(&mut *db)
                .await?)
            })
        })
        .await
}
/// 在事务内停用其他模板并启用指定模板。
#[utoipa::path(
    put, path = "/tabs/desktop/config/admin/{id}/active", tag = "desktop_config", operation_id = "desktop_config_activate",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = AdminDesktop)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_config","name":"激活桌面配置","legacy":"desktop.manage"})))
)]
async fn activate(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<AdminDesktop> {
    save(
        &state,
        grants.subject,
        Some(id),
        AdminDesktopInput {
            is_active: Some(true),
            ..Default::default()
        },
    )
    .await
}
/// 以当前用户 ID 限定目标布局，避免跨用户读取或修改。
async fn owned(db: &mut sqlx::PgConnection, user: Uuid, id: Uuid) -> Result<UserDesktop, AppError> {
    Ok(pg::build(
        Query::select()
            .column(Asterisk)
            .from(user_desktop_configs::Entity)
            .and_where(Expr::col(UserConfigColumn::UserId).eq(user))
            .and_where(Expr::col(UserConfigColumn::Id).eq(id))
            .and_where(Expr::col(UserConfigColumn::DeletedAt).is_null()),
    )
    .one(db)
    .await?)
}
/// 取得用户级写锁后检查配额并保存布局，同一事务维护唯一默认项。
async fn save_user(
    state: &AppState,
    user: Uuid,
    id: Option<Uuid>,
    mut input: UserDesktopInput,
) -> Api<UserDesktop> {
    let expected = input.expected_version.take();
    let mut tx = super::limits::user_tx(state, user).await?;
    if let Some(id) = id {
        check_version(&mut tx, id, Some(user), expected).await?;
    } else {
        let n: i64 = pg::build(
            Query::select()
                .expr(Expr::col(Asterisk).count())
                .from(user_desktop_configs::Entity)
                .and_where(Expr::col(UserConfigColumn::UserId).eq(user))
                .and_where(Expr::col(UserConfigColumn::DeletedAt).is_null()),
        )
        .scalar(&mut *tx)
        .await?;
        if n >= i64::from(
            super::limits::effective(&mut tx, Some(user))
                .await?
                .max_desktop_configs,
        ) {
            return Err(AppError::Conflict("已达到桌面配置数量上限".into()));
        }
        if n == 0 && input.is_default.is_none() {
            input.is_default = Some(true);
        }
    }
    if input.is_default == Some(true) {
        let mut demote = Query::update();
        if let Some(id) = id {
            demote.and_where(Expr::col(UserConfigColumn::Id).ne(id));
        }
        pg::build(
            demote
                .table(user_desktop_configs::Entity)
                .value(UserConfigColumn::IsDefault, Expr::value(false))
                .and_where(Expr::col(UserConfigColumn::UserId).eq(user))
                .and_where(Expr::col(UserConfigColumn::DeletedAt).is_null())
                .and_where(Expr::col(UserConfigColumn::IsDefault).eq(true)),
        )
        .execute(&mut *tx)
        .await?;
    }
    let mut fields = store::fields(input)?;
    fields.insert("user_id".into(), json!(user));
    let row = store::save(&mut tx, id, fields, None).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 列出当前用户的活跃桌面布局。
#[utoipa::path(
    get, path = "/tabs/desktop/config/user", tag = "desktop_config", operation_id = "desktop_config_user_list",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<UserDesktop>)),
    extensions(("x-rbac" = json!({"group":"tabs.user_desktop","name":"查询我的桌面配置","userDefault":true})))
)]
async fn user_list(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<UserDesktop>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("user_id")).eq(grants.subject),
    )
    .await
}
/// 返回默认布局及其来源，便于区分本人配置和管理员模板。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct DefaultDesktop {
    version: i32,
    id: Uuid,
    name: String,
    config: Value,
    source: String,
}
/// 优先返回本人的默认布局，匿名用户或未设置默认布局时回退到当前启用的管理模板。
#[utoipa::path(get,path="/tabs/desktop/config/user/default",tag="desktop_config",operation_id="desktop_config_user_default",responses((status=200,body=Option<DefaultDesktop>)))]
async fn user_default(
    State(state): State<AppState>,
    auth: crate::extractors::OptionalAuthUser,
) -> Api<Option<DefaultDesktop>> {
    let user = auth.0.map(|u| u.0.sub);
    use admin_desktop_configs::Column as A;
    use sea_orm::sea_query::UnionType;
    use user_desktop_configs::Column as U;
    let global = Query::select()
        .columns([A::Id, A::Name, A::Config, A::Version])
        .expr_as(pg::literal("admin"), Alias::new("source"))
        .expr_as(Expr::value(1), Alias::new("priority"))
        .from(admin_desktop_configs::Entity)
        .and_where(Expr::col(A::IsActive).eq(true))
        .and_where(Expr::col(A::DeletedAt).is_null())
        .to_owned();
    let choices = Query::select()
        .columns([U::Id, U::Name, U::Config, U::Version])
        .expr_as(pg::literal("user"), Alias::new("source"))
        .expr_as(Expr::value(0), Alias::new("priority"))
        .from(user_desktop_configs::Entity)
        .and_where(Expr::col(U::UserId).eq(user))
        .and_where(Expr::col(U::IsDefault).eq(true))
        .and_where(Expr::col(U::DeletedAt).is_null())
        .union(UnionType::All, global)
        .to_owned();
    Ok(Json(
        pg::build(
            Query::select()
                .columns(["id", "name", "config", "source", "version"].map(Alias::new))
                .from_subquery(choices, Alias::new("choices"))
                .order_by(Alias::new("priority"), Order::Asc)
                .limit(1),
        )
        .optional(&state.db.pool)
        .await?,
    ))
}
/// 读取本人名下的指定桌面配置。
#[utoipa::path(
    get, path = "/tabs/desktop/config/user/{id}", tag = "desktop_config", operation_id = "desktop_config_user_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserDesktop)),
    extensions(("x-rbac" = json!({"group":"tabs.user_desktop","name":"查看我的桌面配置","userDefault":true})))
)]
async fn user_detail(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<UserDesktop> {
    Ok(Json(
        owned(&mut *state.db.pool.acquire().await?, grants.subject, id).await?,
    ))
}
/// 在个人配额允许时新建布局，支持将其设为默认。
#[utoipa::path(
    post, path = "/tabs/desktop/config/user", tag = "desktop_config", operation_id = "desktop_config_user_create",
    request_body = UserDesktopInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserDesktop)),
    extensions(("x-rbac" = json!({"group":"tabs.user_desktop","name":"新增我的桌面配置","userDefault":true})))
)]
async fn user_create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<UserDesktopInput>,
) -> Api<UserDesktop> {
    save_user(&state, grants.subject, None, input).await
}
/// 只更新本人名下的布局，涉及默认项时与其他布局一起调整。
#[utoipa::path(
    put, path = "/tabs/desktop/config/user/{id}", tag = "desktop_config", operation_id = "desktop_config_user_update",
    params(("id" = Uuid, Path)),
    request_body = UserDesktopInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserDesktop), (status = 409, description = "配置版本已变化")),
    extensions(("x-rbac" = json!({"group":"tabs.user_desktop","name":"修改我的桌面配置","userDefault":true})))
)]
async fn user_update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<UserDesktopInput>,
) -> Api<UserDesktop> {
    save_user(&state, grants.subject, Some(id), input).await
}
/// 在同一事务内切换当前用户的默认布局。
#[utoipa::path(
    put, path = "/tabs/desktop/config/user/{id}/default", tag = "desktop_config", operation_id = "desktop_config_set_default",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserDesktop)),
    extensions(("x-rbac" = json!({"group":"tabs.user_desktop","name":"设置我的默认桌面","userDefault":true})))
)]
async fn set_default(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<UserDesktop> {
    save_user(
        &state,
        grants.subject,
        Some(id),
        UserDesktopInput {
            is_default: Some(true),
            ..Default::default()
        },
    )
    .await
}
/// 仅从当前用户的布局集合中软删除指定记录。
#[utoipa::path(
    delete, path = "/tabs/desktop/config/user/{id}", tag = "desktop_config", operation_id = "desktop_config_user_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.user_desktop","name":"删除我的桌面配置","userDefault":true})))
)]
async fn user_delete(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let mut tx = super::limits::user_tx(&state, grants.subject).await?;
    owned(&mut tx, grants.subject, id).await?;
    store::remove::<UserDesktop>(&mut tx, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/tabs/desktop/config` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(active))
        .routes(routes!(activate))
        .routes(routes!(user_list))
        .routes(routes!(user_default))
        .routes(routes!(user_detail))
        .routes(routes!(user_create))
        .routes(routes!(user_update))
        .routes(routes!(set_default))
        .routes(routes!(user_delete))
}
