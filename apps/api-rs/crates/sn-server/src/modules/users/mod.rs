//! 维护用户本人资料、密码、头像资源关系及积分查询。账号删除与角色变更共享身份写锁，保护最后一名可用超管。
use crate::modules::query as pg;
use sea_orm::sea_query::extension::postgres::PgExpr;
use sea_orm::sea_query::{Asterisk, Expr, Func, Keyword, Query, SimpleExpr};
use sea_orm::{ColumnTrait as _, QueryFilter as _, QueryOrder as _};
use sn_db::entities::users::Column as UserColumn;
use sn_db::entities::{
    integral_logs, resource_associations, roles as roles_table, user_roles, users as users_table,
};
use sn_db::orm::SoftDeleteEntity as _;

use crate::extractors::ApiQuery;
pub mod admin;
pub(crate) mod invitations;

use super::{
    Api, Paging, Tx,
    auth::session,
    bad, identity_tx,
    rbac::access::RoleInfo,
    system::legal::{self, Confirmation},
};
use crate::{
    AppState,
    extractors::{AuthUser, UserPermissions, ValidatedJson},
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sn_core::{
    error::AppError,
    security::{hash_password, verify_password},
};
use sqlx::FromRow;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 新建账号的基本资料，注册、安装和管理员建号共用验证规则。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewAccount {
    #[validate(length(min = 2, max = 64))]
    pub username: String,
    #[validate(email, length(max = 254))]
    pub email: String,
    #[validate(length(min = 8, max = 128))]
    pub password: String,
    pub confirm_password: Option<String>,
}
/// 要求密码包含字母和 ASCII 数字，长度为 8 到 128 个字符。
pub fn password_policy(password: &str) -> Result<(), AppError> {
    if !(8..=128).contains(&password.chars().count())
        || !password.chars().any(char::is_alphabetic)
        || !password.chars().any(|c| c.is_ascii_digit())
    {
        return Err(bad("密码须为 8 至 128 个字符，包含字母和数字"));
    }
    Ok(())
}
/// 用户名限 2 到 64 个字符，拒绝首尾空白、控制字符及会与邮箱登录混淆的 @。
pub fn username_valid(name: &str) -> bool {
    name.trim() == name
        && !name.contains('@')
        && (2..=64).contains(&name.chars().count())
        && !name.chars().any(char::is_control)
}
impl NewAccount {
    /// 结合用户名和密码策略校验新账号，避免不同建号入口规则不一致。
    pub fn check(&self) -> Result<(), AppError> {
        self.validate()
            .map_err(crate::extractors::validation_error)?;
        if !username_valid(&self.username) {
            return Err(bad("用户名格式无效"));
        }
        if self
            .confirm_password
            .as_ref()
            .is_some_and(|v| v != &self.password)
        {
            return Err(bad("两次输入的密码不一致"));
        }
        password_policy(&self.password)
    }
}
/// 可对外返回的账号资料，省略密码哈希及会话内部状态。
#[derive(Clone, Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub avatar_resource_id: Option<Uuid>,
    pub status: i16,
    pub user_type: i16,
    pub enabled: bool,
    pub integral: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
/// 按 UUID 获取未删除的用户，供会话和资料查询复用。
pub async fn get(state: &AppState, id: Uuid) -> Result<User, AppError> {
    Ok(pg::build(
        Query::select()
            .column(Asterisk)
            .from(users_table::Entity)
            .and_where(Expr::col(UserColumn::Id).eq(id))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null()),
    )
    .one(&state.db.pool)
    .await?)
}
/// 用户资料及角色、权限、超管身份和法务确认记录。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserDetail {
    #[serde(flatten)]
    pub user: User,
    roles: Vec<RoleInfo>,
    permissions: Vec<String>,
    is_super_admin: bool,
    legal_confirmations: Vec<Confirmation>,
}
/// 合并账号资料、当前授权和法务确认，生成用户详情。
async fn detail(state: &AppState, id: Uuid) -> Api<UserDetail> {
    let user = get(state, id).await?;
    let grants = UserPermissions::for_profile(state, id).await?;
    Ok(Json(UserDetail {
        user,
        roles: grants.roles,
        permissions: grants.permissions,
        is_super_admin: grants.is_super_admin,
        legal_confirmations: legal::records(state, id).await?,
    }))
}
/// 返回当前访问令牌所属用户的完整资料。
#[utoipa::path(
    get,
    path = "/users/me",
    tag = "users",
    operation_id = "users_me",
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserDetail)),
    extensions(("x-access" = json!("self-service")))
)]
async fn me(State(state): State<AppState>, AuthUser(auth): AuthUser) -> Api<UserDetail> {
    detail(&state, auth.sub).await
}
/// 用户可修改的个人资料与头像资源引用。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Profile {
    #[validate(length(max = 100))]
    nickname: Option<String>,
    #[validate(length(max = 2048))]
    avatar_url: Option<String>,
    avatar_resource_id: Option<Uuid>,
}
/// 在资料写事务中同步维护头像引用及资源关联。
#[utoipa::path(
    put,
    path = "/users/me/profile",
    tag = "users",
    operation_id = "users_profile",
    request_body = Profile,
    security(("bearerAuth" = [])),
    responses((status = 200, body = User)),
    extensions(("x-access" = json!("self-service")))
)]
async fn profile(
    State(state): State<AppState>,
    AuthUser(auth): AuthUser,
    ValidatedJson(input): ValidatedJson<Profile>,
) -> Api<User> {
    let mut tx = state.db.pool.begin().await?;
    if let Some(resource) = input.avatar_resource_id {
        let previous: Option<Uuid> = pg::build(
            Query::select()
                .column(UserColumn::AvatarResourceId)
                .from(users_table::Entity)
                .and_where(Expr::col(UserColumn::Id).eq(auth.sub))
                .and_where(Expr::col(UserColumn::DeletedAt).is_null())
                .lock_exclusive(),
        )
        .scalar(&mut *tx)
        .await?;
        if let Some(old) = previous
            && old != resource
        {
            super::resource::service::unbind(&mut tx, old, "user_avatar", auth.sub).await?;
        }
        super::resource::service::bind(&mut tx, resource, "user_avatar", auth.sub).await?;
    }
    let user = pg::build(
        Query::update()
            .table(users_table::Entity)
            .value(
                UserColumn::Nickname,
                Func::coalesce([
                    Expr::value(input.nickname),
                    SimpleExpr::from(Expr::col(UserColumn::Nickname)),
                ]),
            )
            .value(
                UserColumn::AvatarUrl,
                Func::coalesce([
                    Expr::value(input.avatar_url),
                    SimpleExpr::from(Expr::col(UserColumn::AvatarUrl)),
                ]),
            )
            .value(
                UserColumn::AvatarResourceId,
                Func::coalesce([
                    Expr::value(input.avatar_resource_id),
                    SimpleExpr::from(Expr::col(UserColumn::AvatarResourceId)),
                ]),
            )
            .value(UserColumn::UpdatedBy, Expr::col(UserColumn::Id))
            .and_where(Expr::col(UserColumn::Id).eq(auth.sub))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(user))
}
/// 已有本地密码时必须验证旧密码，外部登录账号首次设密时省略旧密码。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct PasswordChange {
    old_password: Option<String>,
    new_password: String,
}
/// 核对旧密码后以会话版本为条件更新哈希，再清除旧版刷新凭据。
#[utoipa::path(
    put,
    path = "/users/me/password",
    tag = "users",
    operation_id = "users_password",
    request_body = PasswordChange,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-access" = json!("self-service")))
)]
async fn password(
    State(state): State<AppState>,
    AuthUser(auth): AuthUser,
    ValidatedJson(input): ValidatedJson<PasswordChange>,
) -> Result<StatusCode, AppError> {
    password_policy(&input.new_password)?;
    let stored: Option<String> = pg::build(
        Query::select()
            .column(UserColumn::PasswordHash)
            .from(users_table::Entity)
            .and_where(Expr::col(UserColumn::Id).eq(auth.sub))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null()),
    )
    .scalar(&state.db.pool)
    .await?;
    match (stored.as_deref(), input.old_password.as_deref()) {
        (None, None | Some("")) => {}
        (Some(hash), Some(plain)) if verify_password(plain, hash).await?.valid => {}
        _ => return Err(AppError::Unauthorized),
    }
    let hash = hash_password(&input.new_password).await?;
    let mut tx = identity_tx(&state).await?;
    let result = pg::build(
        Query::update()
            .table(users_table::Entity)
            .value(UserColumn::PasswordHash, Expr::value(hash))
            .value(
                UserColumn::SessionVersion,
                Expr::col(UserColumn::SessionVersion).add(1),
            )
            .value(UserColumn::UpdatedBy, Expr::col(UserColumn::Id))
            .and_where(Expr::col(UserColumn::Id).eq(auth.sub))
            .and_where(Expr::col(UserColumn::SessionVersion).eq(auth.session_version))
            .and_where(pg::null_safe_eq(
                Expr::col(UserColumn::PasswordHash),
                Expr::value(stored),
            ))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null()),
    )
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() != 1 {
        return Err(AppError::Unauthorized);
    }
    crate::modules::auth::state::commit(&state, tx, &[auth.sub], false).await?;
    session::revoke(&state, auth.sub, auth.session_version).await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 在身份写事务提交前确认仍有启用且可登录的超级管理员。
// 调用方须先持有 identity_tx 的锁，并在本次变更之后、提交之前检查。
pub async fn ensure_super_remains(tx: &mut Tx<'_>) -> Result<(), AppError> {
    let exists: bool = pg::build(
        Query::select().expr(Expr::exists(
            Query::select()
                .expr(Expr::value(1))
                .from(users_table::Entity)
                .inner_join(
                    user_roles::Entity,
                    Expr::col((user_roles::Entity, user_roles::Column::UserId))
                        .equals(UserColumn::Id.as_column_ref()),
                )
                .inner_join(
                    roles_table::Entity,
                    Expr::col((roles_table::Entity, roles_table::Column::Id))
                        .eq(Expr::col((user_roles::Entity, user_roles::Column::RoleId))),
                )
                .and_where(Expr::col(UserColumn::DeletedAt.as_column_ref()).is_null())
                .and_where(Expr::col(UserColumn::Enabled.as_column_ref()).eq(true))
                .and_where(Expr::col(UserColumn::Status.as_column_ref()).eq(1))
                .and_where(
                    Expr::col((roles_table::Entity, roles_table::Column::IsSuperAdmin)).eq(true),
                )
                .and_where(
                    Expr::col((roles_table::Entity, roles_table::Column::DeletedAt)).is_null(),
                )
                .to_owned(),
        )),
    )
    .scalar(&mut **tx)
    .await?;
    if !exists {
        return Err(AppError::Conflict(
            "至少需要保留一个可用的超级管理员".into(),
        ));
    }
    Ok(())
}
/// 在事务内脱敏并软删除账号，检查管理员保护条件并撤销旧会话。
async fn remove(
    state: &AppState,
    id: Uuid,
    actor: Uuid,
    super_actor: bool,
) -> Result<StatusCode, AppError> {
    let mut tx = identity_tx(state).await?;
    let kind: i16 = pg::build(
        Query::select()
            .column(UserColumn::UserType)
            .from(users_table::Entity)
            .and_where(Expr::col(UserColumn::Id).eq(id))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .lock_exclusive(),
    )
    .scalar(&mut *tx)
    .await?;
    let admin_account = kind == 0 || admin::is_super(&mut tx, id).await?;
    if admin_account && (id == actor || !super_actor) {
        return Err(AppError::Forbidden);
    }
    let old: i32 = pg::build(
        Query::update()
            .table(users_table::Entity)
            .value(UserColumn::DeletedAt, Expr::current_timestamp())
            .value(
                UserColumn::Username,
                pg::literal("deleted-").concatenate(Expr::col(UserColumn::Id)),
            )
            .value(
                UserColumn::Email,
                Expr::col(UserColumn::Id).concatenate(pg::literal("@deleted.invalid")),
            )
            .value(UserColumn::Nickname, SimpleExpr::Keyword(Keyword::Null))
            .value(UserColumn::AvatarUrl, SimpleExpr::Keyword(Keyword::Null))
            .value(
                UserColumn::AvatarResourceId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .value(UserColumn::PasswordHash, pg::literal("!"))
            .value(UserColumn::Enabled, Expr::value(false))
            .value(
                UserColumn::SessionVersion,
                Expr::col(UserColumn::SessionVersion).add(1),
            )
            .value(UserColumn::UpdatedBy, Expr::value(actor))
            .and_where(Expr::col(UserColumn::Id).eq(id))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .returning(Query::returning().exprs([Expr::col(UserColumn::SessionVersion).sub(1)])),
    )
    .scalar(&mut *tx)
    .await?;
    pg::build(
        Query::delete()
            .from_table(resource_associations::Entity)
            .and_where(
                Expr::col(resource_associations::Column::TargetType).eq(pg::literal("user_avatar")),
            )
            .and_where(Expr::col(resource_associations::Column::TargetId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    ensure_super_remains(&mut tx).await?;
    crate::modules::auth::state::commit(state, tx, &[id], false).await?;
    session::revoke(state, id, old).await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 对当前用户执行账号注销，沿用删除账号时的超管保护规则。
#[utoipa::path(
    delete,
    path = "/users/me",
    tag = "users",
    operation_id = "users_close",
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-access" = json!("self-service")))
)]
async fn close(
    State(state): State<AppState>,
    AuthUser(auth): AuthUser,
) -> Result<StatusCode, AppError> {
    remove(&state, auth.sub, auth.sub, true).await
}
/// 当前账号积分变动的时间、原因、增减额及余额记录。
#[derive(sea_orm::FromQueryResult, Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct IntegralLog {
    id: Uuid,
    delta: i32,
    balance_after: i32,
    reason: String,
    created_at: DateTime<Utc>,
}
/// 将当前余额和该用户的分页流水一并返回。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Integral {
    balance: i32,
    #[serde(flatten)]
    logs: sn_db::PageResponse<IntegralLog>,
}
/// 读取本人余额，并按时间分页查询对应的积分流水。
#[utoipa::path(
    get,
    path = "/users/integral",
    tag = "users",
    operation_id = "users_integral",
    params(Paging),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Integral)),
    extensions(("x-rbac" = json!({"group":"users.integral","name":"查询我的积分和流水","userDefault":true})))
)]
async fn integral(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<Integral> {
    let balance = get(&state, grants.subject).await?.integral;
    use integral_logs::Column as C;
    let query = integral_logs::Entity::active()
        .filter(C::UserId.eq(grants.subject))
        .order_by_desc(C::CreatedAt)
        .order_by_desc(C::Id);
    let page = pg::projection_page(&state, &paging, query).await?;
    Ok(Json(Integral {
        balance,
        logs: page.0,
    }))
}

/// 合并本人资料、后台账号及邀请码路由，沿用各自的鉴权提取器。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(admin::router())
        .merge(invitations::router())
        .routes(routes!(me))
        .routes(routes!(profile))
        .routes(routes!(password))
        .routes(routes!(close))
        .routes(routes!(integral))
}
