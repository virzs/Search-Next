//! 根据数据库状态决定初始化阶段，限时探测连接，并在身份写事务中保存环境配置或创建首个管理员。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Func, OnConflict, Query, SimpleExpr};
use sn_db::entities::roles::Column as RoleColumn;
use sn_db::entities::users::Column as UserColumn;
use sn_db::entities::{
    projects as projects_table, roles as roles_table, system_settings, user_roles,
    users as users_table,
};

use super::resource::config::StorageConfig;
use super::{Api, Tx, bad, identity_tx, users::NewAccount};
use crate::{AppState, extractors::ValidatedJson};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sn_core::{error::AppError, new_id, security::hash_password};
use sqlx::{Connection, PgConnection, PgPool};
use std::{future::Future, time::Duration};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use validator::Validate;

/// 管理端引导页使用的状态，区分环境准备、管理员创建和初始化完成。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    pub initialized: bool,
    environment_configured: bool,
    can_setup: bool,
    mode: &'static str,
    stage: &'static str,
}

/// 设置值必须是 JSON 布尔值，避免把同名字符串识别成初始化标记。
fn setting_enabled(key: &'static str) -> SimpleExpr {
    use system_settings::Column as C;
    Expr::exists(
        Query::select()
            .expr(Expr::value(1))
            .from(system_settings::Entity)
            .and_where(Expr::col(C::Key).eq(key))
            .and_where(Expr::col(C::Value).eq(json!(true)))
            .and_where(Expr::col(C::DeletedAt).is_null())
            .to_owned(),
    )
}

/// 状态读取和持锁后的二次检查使用相同条件，已有管理员也会关闭安装入口。
fn initialized_query() -> pg::Built {
    use roles_table::Column as R;
    use user_roles::Column as Link;
    use users_table::Column as U;
    let super_role = Query::select()
        .expr(Expr::value(1))
        .from(user_roles::Entity)
        .inner_join(
            roles_table::Entity,
            Expr::col((roles_table::Entity, R::Id)).equals((user_roles::Entity, Link::RoleId)),
        )
        .and_where(
            Expr::col((user_roles::Entity, Link::UserId)).equals((users_table::Entity, U::Id)),
        )
        .and_where(Expr::col(R::IsSuperAdmin).eq(true))
        .and_where(Expr::col(R::DeletedAt).is_null())
        .to_owned();
    let admin = Query::select()
        .expr(Expr::value(1))
        .from(users_table::Entity)
        .and_where(Expr::col(U::DeletedAt).is_null())
        .and_where(Expr::col(U::UserType).eq(0).or(Expr::exists(super_role)))
        .to_owned();
    pg::build(Query::select().expr(setting_enabled("setup_initialized").or(Expr::exists(admin))))
}

/// 检查初始化标记或现有管理员，避免重复开放首次安装入口。
pub async fn initialized(pool: &PgPool) -> Result<bool, AppError> {
    Ok(initialized_query().scalar(pool).await?)
}

/// 查询持久化状态，为引导页决定下一步和是否允许继续初始化。
#[utoipa::path(
    get,
    path = "/setup/status",
    tag = "setup",
    operation_id = "setup_status",
    responses((status = 200, body = SetupStatus))
)]
async fn status(State(state): State<AppState>) -> Api<SetupStatus> {
    let initialized = initialized(&state.db.pool).await?;
    let configured = initialized
        || pg::build(Query::select().expr(setting_enabled("environment_configured")))
            .scalar::<bool>(&state.db.pool)
            .await?;
    Ok(Json(SetupStatus {
        initialized,
        environment_configured: configured,
        can_setup: !initialized,
        mode: if initialized { "app" } else { "setup" },
        stage: if initialized {
            "done"
        } else if configured {
            "admin"
        } else {
            "environment"
        },
    }))
}

/// 待验证的 PostgreSQL 与 Redis 目标，可使用连接字符串或结构化参数。
#[derive(Default, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Connections {
    database_url: Option<String>,
    redis_url: Option<String>,
    postgres: Option<PostgresTarget>,
    redis: Option<RedisTarget>,
}
/// 组成 PostgreSQL 连接地址所需的主机、库名和身份凭据。
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PostgresTarget {
    host: String,
    port: Option<u16>,
    database: String,
    username: String,
    password: Option<String>,
}
/// 组成 Redis 连接地址所需的主机、数据库编号和可选凭据。
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RedisTarget {
    host: String,
    port: Option<u16>,
    db: Option<u32>,
    username: Option<String>,
    password: Option<String>,
}

/// 分别编码主机、凭据和路径段，避免密码中的特殊字符改变连接目标。
fn connection_url(
    scheme: &str,
    host: &str,
    port: u16,
    username: &str,
    password: Option<&str>,
    database: &str,
) -> anyhow::Result<String> {
    let mut url = reqwest::Url::parse(&format!("{scheme}://localhost"))?;
    url.set_host(Some(host))?;
    url.set_port(Some(port))
        .map_err(|_| anyhow::anyhow!("invalid port"))?;
    url.set_username(username)
        .map_err(|_| anyhow::anyhow!("invalid username"))?;
    url.set_password(password)
        .map_err(|_| anyhow::anyhow!("invalid password"))?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("invalid database"))?
        .clear()
        .push(database);
    Ok(url.into())
}
/// 单个连接探测的公开结果，失败时给出不含凭据的提示。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct SetupCheck {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}
/// 为连接检查设置截止时间，将底层异常收敛为可展示的诊断。
async fn bounded(f: impl Future<Output = anyhow::Result<()>>, name: &str) -> SetupCheck {
    let message = match tokio::time::timeout(Duration::from_secs(3), f).await {
        Ok(Ok(())) => None,
        Ok(Err(_)) => Some(format!("{name} 连接失败，请检查地址与凭据")),
        Err(_) => Some(format!("{name} 连接超时")),
    };
    SetupCheck {
        ok: message.is_none(),
        message,
    }
}
impl Connections {
    /// 实际连接 PostgreSQL 并执行轻量查询，缺省使用当前服务配置。
    async fn postgres(&self, s: &AppState) -> SetupCheck {
        bounded(
            async {
                let url = match (&self.postgres, &self.database_url) {
                    (Some(_), Some(_)) => anyhow::bail!("ambiguous PostgreSQL target"),
                    (Some(p), None) => connection_url(
                        "postgres",
                        &p.host,
                        p.port.unwrap_or(5432),
                        &p.username,
                        p.password.as_deref(),
                        &p.database,
                    )?,
                    (None, url) => url.as_ref().unwrap_or(&s.config.database_url).clone(),
                };
                anyhow::ensure!(
                    url.starts_with("postgres://") || url.starts_with("postgresql://"),
                    "invalid scheme"
                );
                let mut connection = PgConnection::connect(&url).await?;
                // 在用户提交的连接上执行探活，空库也可完成环境检查。
                sqlx::query("SELECT 1").execute(&mut connection).await?;
                Ok(())
            },
            "PostgreSQL",
        )
        .await
    }
    /// 实际连接 Redis 并校验 PING，应答受连接探测超时约束。
    async fn redis(&self, s: &AppState) -> SetupCheck {
        bounded(
            async {
                let url = match (&self.redis, &self.redis_url) {
                    (Some(_), Some(_)) => anyhow::bail!("ambiguous Redis target"),
                    (Some(r), None) => connection_url(
                        "redis",
                        &r.host,
                        r.port.unwrap_or(6379),
                        r.username.as_deref().unwrap_or(""),
                        r.password.as_deref(),
                        &r.db.unwrap_or(0).to_string(),
                    )?,
                    (None, url) => url.as_ref().unwrap_or(&s.config.redis_url).clone(),
                };
                anyhow::ensure!(url.starts_with("redis://"), "invalid scheme");
                sn_cache::Cache::new(&url, "probe:")?.ping().await
            },
            "Redis",
        )
        .await
    }
    /// 并行探测两项依赖，保留各自结果并计算整体状态。
    async fn both(&self, s: &AppState) -> Checks {
        let (postgres, redis) = tokio::join!(self.postgres(s), self.redis(s));
        Checks {
            ok: postgres.ok && redis.ok,
            postgres,
            redis,
        }
    }
}
/// 同时检查两项依赖时返回的分项及汇总结果。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Checks {
    ok: bool,
    postgres: SetupCheck,
    redis: SetupCheck,
}
/// 构造重复初始化时使用的冲突错误。
fn closed() -> AppError {
    AppError::Conflict("系统已初始化".into())
}
/// 校验安装入口仍开放，用于在连接探测等操作前尽早拒绝请求。
async fn ensure_open(state: &AppState) -> Result<(), AppError> {
    if initialized(&state.db.pool).await? {
        Err(closed())
    } else {
        Ok(())
    }
}
/// 仅在初始化开放时探测传入的两项连接配置。
#[utoipa::path(
    post,
    path = "/setup/check",
    tag = "setup",
    operation_id = "setup_check",
    request_body = Connections,
    responses((status = 200, body = Checks))
)]
async fn check(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Connections>,
) -> Api<Checks> {
    ensure_open(&state).await?;
    Ok(Json(input.both(&state).await))
}
/// 在安装阶段单独验证 PostgreSQL 连接，返回限时检查结果。
#[utoipa::path(
    post,
    path = "/setup/check/postgres",
    tag = "setup",
    operation_id = "setup_check_pg",
    request_body = Connections,
    responses((status = 200, body = SetupCheck))
)]
async fn check_pg(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Connections>,
) -> Api<SetupCheck> {
    ensure_open(&state).await?;
    Ok(Json(input.postgres(&state).await))
}
/// 在安装阶段单独验证 Redis 连接，返回限时检查结果。
#[utoipa::path(
    post,
    path = "/setup/check/redis",
    tag = "setup",
    operation_id = "setup_check_redis",
    request_body = Connections,
    responses((status = 200, body = SetupCheck))
)]
async fn check_redis(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Connections>,
) -> Api<SetupCheck> {
    ensure_open(&state).await?;
    Ok(Json(input.redis(&state).await))
}
/// 环境步骤的连接探测参数及所选存储驱动配置。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Environment {
    #[serde(flatten)]
    connections: Connections,
    storage: StorageConfig,
}
/// 一步完成安装所用的环境配置和首个管理员资料。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Complete {
    #[serde(flatten)]
    environment: Environment,
    #[validate(nested)]
    admin: NewAccount,
}
/// 分步安装时提交的首个管理员账号资料。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Admin {
    #[validate(nested)]
    admin: NewAccount,
}
/// 引导步骤提交成功后的下一阶段。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Stage {
    stage: &'static str,
}

/// 在当前事务内按键更新设置，写入时可以恢复已软删除的设置。
async fn setting(tx: &mut Tx<'_>, key: &str, value: Value) -> Result<(), AppError> {
    use system_settings::Column as C;
    pg::build(
        pg::insert(
            system_settings::Entity,
            [
                (C::Id, Expr::value(new_id())),
                (C::Key, Expr::value(key)),
                (C::Value, Expr::value(value)),
            ],
        )
        .on_conflict(
            OnConflict::column(C::Key)
                .update_column(C::Value)
                .value(
                    C::DeletedAt,
                    sea_orm::sea_query::SimpleExpr::Keyword(sea_orm::sea_query::Keyword::Null),
                )
                .to_owned(),
        ),
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// 取得身份写锁后再次检查初始化状态，防止两个安装请求同时创建管理员。
async fn begin(state: &AppState) -> Result<Tx<'_>, AppError> {
    let mut tx = identity_tx(state).await?;
    if initialized_query().scalar::<bool>(&mut *tx).await? {
        return Err(closed());
    }
    Ok(tx)
}
impl Environment {
    /// 保存设置前验证存储驱动配置和两项依赖的连通性。
    async fn validate_connections(&self, s: &AppState) -> Result<(), AppError> {
        ensure_open(s).await?;
        self.storage.validate_setup(s)?;
        if !self.connections.both(s).await.ok {
            return Err(bad("数据库或缓存连接失败"));
        }
        Ok(())
    }
    /// 在安装事务内写入存储配置及环境就绪标记。
    async fn save(&self, tx: &mut Tx<'_>) -> Result<(), AppError> {
        setting(tx, "storage_config", json!(self.storage)).await?;
        setting(tx, "environment_configured", json!(true)).await
    }
}
/// 在同一事务中创建账号、授予内置管理员角色并写入完成标记。
async fn create_admin(
    tx: &mut Tx<'_>,
    admin: NewAccount,
    hash: String,
) -> Result<uuid::Uuid, AppError> {
    let id = new_id();
    pg::build(&pg::insert(
        users_table::Entity,
        [
            (UserColumn::Id, Expr::value(id)),
            (UserColumn::Username, Expr::value(admin.username)),
            (
                UserColumn::Email,
                SimpleExpr::from(Func::lower(Expr::value(admin.email))),
            ),
            (UserColumn::PasswordHash, Expr::value(hash)),
            (UserColumn::UserType, Expr::value(0)),
        ],
    ))
    .execute(&mut **tx)
    .await?;
    let role: uuid::Uuid = pg::build(
        Query::select()
            .column(RoleColumn::Id)
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::Code).eq(pg::literal("system_admin")))
            .and_where(Expr::col(RoleColumn::IsSuperAdmin).eq(true))
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
    )
    .scalar(&mut **tx)
    .await?;
    pg::build(&pg::insert(
        user_roles::Entity,
        [
            (user_roles::Column::UserId, Expr::value(id)),
            (user_roles::Column::RoleId, Expr::value(role)),
        ],
    ))
    .execute(&mut **tx)
    .await?;
    pg::build(
        pg::insert(
            projects_table::Entity,
            [(projects_table::Column::Id, Expr::value(new_id()))],
        )
        .on_conflict(OnConflict::new().do_nothing().to_owned()),
    )
    .execute(&mut **tx)
    .await?;
    setting(tx, "setup_initialized", json!(true)).await?;
    Ok(id)
}
/// 在一次事务中保存环境并建立初始管理员，提交前再次检查系统状态。
#[utoipa::path(
    post,
    path = "/setup/complete",
    tag = "setup",
    operation_id = "setup_complete",
    request_body = Complete,
    responses((status = 200, body = Stage))
)]
async fn complete(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Complete>,
) -> Api<Stage> {
    input.environment.validate_connections(&state).await?;
    input.admin.check()?;
    let hash = hash_password(&input.admin.password).await?;
    let mut tx = begin(&state).await?;
    input.environment.save(&mut tx).await?;
    let id = create_admin(&mut tx, input.admin, hash).await?;
    super::public_cache::PublicCache::Project
        .commit(&state, tx)
        .await?;
    super::auth::state::published(&state, &[id], false).await;
    Ok(Json(Stage { stage: "done" }))
}
/// 保存通过探测的环境配置，允许后续请求单独完成管理员步骤。
#[utoipa::path(
    post,
    path = "/setup/environment/complete",
    tag = "setup",
    operation_id = "setup_environment",
    request_body = Environment,
    responses((status = 200, body = Stage))
)]
async fn environment(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Environment>,
) -> Api<Stage> {
    input.validate_connections(&state).await?;
    let mut tx = begin(&state).await?;
    input.save(&mut tx).await?;
    tx.commit().await?;
    Ok(Json(Stage { stage: "admin" }))
}
/// 在已配置环境的基础上完成管理员创建，重复安装会被拒绝。
#[utoipa::path(
    post,
    path = "/setup/admin/complete",
    tag = "setup",
    operation_id = "setup_admin",
    request_body = Admin,
    responses((status = 200, body = Stage))
)]
async fn admin(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Admin>,
) -> Api<Stage> {
    ensure_open(&state).await?;
    input.admin.check()?;
    let hash = hash_password(&input.admin.password).await?;
    let mut tx = begin(&state).await?;
    if !pg::build(Query::select().expr(setting_enabled("environment_configured")))
        .scalar::<bool>(&mut *tx)
        .await?
    {
        return Err(AppError::PreconditionRequired("请先完成环境配置".into()));
    }
    let id = create_admin(&mut tx, input.admin, hash).await?;
    super::public_cache::PublicCache::Project
        .commit(&state, tx)
        .await?;
    super::auth::state::published(&state, &[id], false).await;
    Ok(Json(Stage { stage: "done" }))
}

/// 挂载 `/setup` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(status))
        .routes(routes!(check))
        .routes(routes!(check_pg))
        .routes(routes!(check_redis))
        .routes(routes!(complete))
        .routes(routes!(environment))
        .routes(routes!(admin))
}
