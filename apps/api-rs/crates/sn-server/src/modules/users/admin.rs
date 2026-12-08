//! 后台账号管理。读取和写入分别鉴权，角色分配、撤销会话和最后一名超管的检查共用身份事务。
use crate::modules::query as pg;
use sea_orm::ColumnTrait as _;
use sea_orm::sea_query::Order;

use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Alias, Asterisk, Expr, Func, Query, SimpleExpr};
use sn_db::entities::integral_logs::Column as IntegralLogColumn;
use sn_db::entities::roles::Column as RoleColumn;
use sn_db::entities::user_roles::Column as UserRoleColumn;
use sn_db::entities::users::Column as UserColumn;
use sn_db::entities::{integral_logs, roles as roles_table, user_roles, users as users_table};

use super::{NewAccount, User, UserDetail};
use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::{Api, Paging, Tx, auth::session, bad, identity_tx},
};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id, security::hash_password};
use sn_db::PageResponse;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 管理列表与快速搜索的关键词、账号状态、启用状态及角色筛选。
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
struct Filters {
    #[serde(alias = "keyWords")]
    keyword: Option<String>,
    status: Option<i16>,
    enabled: Option<bool>,
    role_id: Option<Uuid>,
}
/// 列表中的公开用户资料和角色摘要，无需逐个请求用户详情。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct UserListItem {
    #[sqlx(flatten)]
    #[serde(flatten)]
    user: User,
    #[sqlx(json)]
    roles: Vec<super::RoleInfo>,
}
/// 对相同筛选条件计算总数和分页数据，并查询每个账号的活跃角色。
async fn rows(
    state: &AppState,
    paging: &Paging,
    filter: Filters,
) -> Api<PageResponse<UserListItem>> {
    use roles_table::Column as R;
    use user_roles::Column as UR;
    use users_table::Column as U;
    let roles_of_user = || {
        Query::select()
            .from(user_roles::Entity)
            .inner_join(
                roles_table::Entity,
                Expr::col((roles_table::Entity, R::Id)).equals((user_roles::Entity, UR::RoleId)),
            )
            .and_where(
                Expr::col((user_roles::Entity, UR::UserId)).equals((users_table::Entity, U::Id)),
            )
            .and_where(Expr::col((roles_table::Entity, R::DeletedAt)).is_null())
            .to_owned()
    };
    let mut query = Query::select();
    query
        .from(users_table::Entity)
        .and_where(Expr::col(U::DeletedAt).is_null());
    if let Some(keyword) = filter.keyword {
        use sea_orm::sea_query::extension::postgres::PgExpr;
        // 可空昵称缺失时不附加空格，保留原有跨字段匹配和通配符语义。
        let nickname = Func::coalesce([
            pg::literal(" ").concatenate(Expr::col(U::Nickname)),
            pg::literal(""),
        ]);
        let name = Expr::col(U::Username)
            .concatenate(pg::literal(" "))
            .concatenate(Expr::col(U::Email))
            .concatenate(nickname);
        let text = name.ilike(format!("%{keyword}%"));
        // 用户选择器可用已保存的 UUID 回显当前选项，已删除的账号仍由活跃范围排除。
        query.and_where(if let Ok(id) = keyword.parse::<Uuid>() {
            text.or(Expr::col(U::Id).eq(id))
        } else {
            text
        });
    }
    if let Some(status) = filter.status {
        query.and_where(Expr::col(U::Status).eq(status));
    }
    if let Some(enabled) = filter.enabled {
        query.and_where(Expr::col(U::Enabled).eq(enabled));
    }
    if let Some(role) = filter.role_id {
        query.and_where(Expr::exists(
            roles_of_user()
                .expr(Expr::value(1))
                .and_where(Expr::col(UR::RoleId).eq(role))
                .to_owned(),
        ));
    }
    let role = Func::cust(Alias::new("jsonb_build_object"))
        .arg(pg::literal("id"))
        .arg(Expr::col((roles_table::Entity, R::Id)))
        .arg(pg::literal("name"))
        .arg(Expr::col(R::Name))
        .arg(pg::literal("code"))
        .arg(Expr::col(R::Code))
        .arg(pg::literal("isSuperAdmin"))
        .arg(Expr::col(R::IsSuperAdmin));
    let array = Expr::cust_with_exprs(
        "coalesce(jsonb_agg($1 ORDER BY $2), '[]'::jsonb)",
        [SimpleExpr::from(role), Expr::col(R::Code).into()],
    );
    query
        .column((users_table::Entity, Asterisk))
        .expr_as(
            pg::subquery(roles_of_user().expr(array).to_owned()),
            Alias::new("roles"),
        )
        .order_by(U::CreatedAt, Order::Desc)
        .order_by(U::Id, Order::Desc);
    pg::page(state, paging, query).await
}
/// 分页列出活跃的用户账号记录。
#[utoipa::path(
    get,
    path = "/users",
    tag = "user_admin",
    operation_id = "user_admin_index",
    params(Paging,Filters),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<UserListItem>)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"查询全部用户列表","legacy":"user.read"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filter): ApiQuery<Filters>,
) -> Api<PageResponse<UserListItem>> {
    rows(&state, &paging, filter).await
}
/// 用默认分页大小快速查找匹配的用户，供后台选择器使用。
#[utoipa::path(
    get,
    path = "/users/search",
    tag = "user_admin",
    operation_id = "user_admin_search",
    params(Filters),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<UserListItem>)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"搜索用户","legacy":"user.read"})))
)]
async fn search(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(filter): ApiQuery<Filters>,
) -> Api<Vec<UserListItem>> {
    Ok(Json(rows(&state, &Paging::default(), filter).await?.0.data))
}
/// 用户总数、活跃数、管理员数及当日新增数的汇总。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Statistics {
    total: i64,
    active: i64,
    admins: i64,
    today: i64,
}
/// 按服务端的账号状态和创建时间统计用户分布。
#[utoipa::path(
    get,
    path = "/users/statistics",
    tag = "user_admin",
    operation_id = "user_admin_statistics",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Statistics)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"查询用户统计","legacy":"user.read"})))
)]
async fn statistics(State(state): State<AppState>, _grants: UserPermissions) -> Api<Statistics> {
    use users_table::Column as U;
    let super_role = Query::select()
        .expr(Expr::value(1))
        .from(user_roles::Entity)
        .inner_join(
            roles_table::Entity,
            Expr::col(UserRoleColumn::RoleId).equals(RoleColumn::Id.as_column_ref()),
        )
        .and_where(Expr::col(UserRoleColumn::UserId).equals((users_table::Entity, U::Id)))
        .and_where(Expr::col(RoleColumn::IsSuperAdmin).eq(true))
        .and_where(Expr::col(RoleColumn::DeletedAt).is_null())
        .to_owned();
    Ok(Json(
        pg::build(
            Query::select()
                .expr_as(Expr::col(Asterisk).count(), Alias::new("total"))
                .expr_as(
                    pg::count_if(
                        Expr::col(U::Enabled)
                            .eq(true)
                            .and(Expr::col(U::Status).eq(1)),
                    ),
                    Alias::new("active"),
                )
                .expr_as(
                    pg::count_if(Expr::col(U::UserType).eq(0).or(Expr::exists(super_role))),
                    Alias::new("admins"),
                )
                .expr_as(
                    pg::count_if(Expr::col(U::CreatedAt).gte(Expr::current_date())),
                    Alias::new("today"),
                )
                .from(users_table::Entity)
                .and_where(Expr::col(U::DeletedAt).is_null()),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 按主键读取用户账号详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/users/{id}",
    tag = "user_admin",
    operation_id = "user_admin_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserDetail)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"查询用户详情","legacy":"user.read"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<UserDetail> {
    super::detail(&state, id).await
}
/// 在当前事务中检查账号是否持有活跃的超管角色。
pub async fn is_super(tx: &mut Tx<'_>, id: Uuid) -> Result<bool, AppError> {
    Ok(pg::build(
        Query::select().expr(Expr::exists(
            Query::select()
                .expr(Expr::value(1))
                .from(roles_table::Entity)
                .inner_join(
                    user_roles::Entity,
                    Expr::col(UserRoleColumn::RoleId.as_column_ref())
                        .equals(RoleColumn::Id.as_column_ref()),
                )
                .and_where(Expr::col(UserRoleColumn::UserId.as_column_ref()).eq(id))
                .and_where(Expr::col(RoleColumn::IsSuperAdmin.as_column_ref()).eq(true))
                .and_where(Expr::col(RoleColumn::DeletedAt.as_column_ref()).is_null())
                .to_owned(),
        )),
    )
    .scalar(&mut **tx)
    .await?)
}
/// 读取普通用户内置角色的主键，用于未明确指定角色的建号流程。
pub async fn default_role(tx: &mut Tx<'_>) -> Result<Uuid, AppError> {
    Ok(pg::build(
        Query::select()
            .column(RoleColumn::Id)
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::Code).eq(pg::literal("user")))
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
    )
    .scalar(&mut **tx)
    .await?)
}
/// 检查目标角色可用，并限制非超管操作者授予特权角色。
pub async fn assignable(
    tx: &mut Tx<'_>,
    grants: &UserPermissions,
    ids: &[Uuid],
) -> Result<(), AppError> {
    grants.require("PUT:/system/roles/{id}")?;
    let count: i64 = pg::build(
        Query::select()
            .expr(Expr::col(Asterisk).count())
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::Id).eq(PgFunc::any(Expr::value(ids.to_vec()))))
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
    )
    .scalar(&mut **tx)
    .await?;
    if count as usize != ids.len() {
        return Err(bad("角色不存在或重复"));
    }
    if !grants.is_super_admin
        && ids
            .iter()
            .any(|id| !grants.roles.iter().any(|r| r.id == *id))
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}
/// 在同一事务内替换用户的角色关联，避免中间状态对其他请求可见。
async fn replace_roles(
    tx: &mut Tx<'_>,
    grants: &UserPermissions,
    id: Uuid,
    ids: &[Uuid],
) -> Result<(), AppError> {
    assignable(tx, grants, ids).await?;
    pg::build(
        Query::delete()
            .from_table(user_roles::Entity)
            .and_where(Expr::col(UserRoleColumn::UserId).eq(id)),
    )
    .execute(&mut **tx)
    .await?;
    pg::build(
        Query::insert()
            .into_table(user_roles::Entity)
            .columns([UserRoleColumn::UserId, UserRoleColumn::RoleId])
            .select_from(
                Query::select()
                    .expr(Expr::value(id))
                    .expr(pg::unnest_ids(ids))
                    .to_owned(),
            )
            .expect("两列关联"),
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// 管理员建号所需的基础资料及可选账号状态和角色。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct CreateUser {
    #[serde(flatten)]
    #[validate(nested)]
    account: NewAccount,
    role_ids: Option<Vec<Uuid>>,
    nickname: Option<String>,
    user_type: Option<i16>,
    enabled: Option<bool>,
    status: Option<i16>,
}
/// 校验输入后创建用户账号记录。
#[utoipa::path(
    post,
    path = "/users",
    tag = "user_admin",
    operation_id = "user_admin_create",
    request_body = CreateUser,
    security(("bearerAuth" = [])),
    responses((status = 200, body = User)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"新增用户","legacy":"user.write"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<CreateUser>,
) -> Api<User> {
    input.account.check()?;
    if input.user_type == Some(0) && !grants.is_super_admin {
        return Err(AppError::Forbidden);
    }
    let hash = hash_password(&input.account.password).await?;
    let id = new_id();
    let mut tx = identity_tx(&state).await?;
    let user = pg::build(
        pg::insert(
            users_table::Entity,
            [
                (UserColumn::Id, Expr::value(id)),
                (UserColumn::Username, Expr::value(input.account.username)),
                (
                    UserColumn::Email,
                    SimpleExpr::from(Func::lower(Expr::value(input.account.email))),
                ),
                (UserColumn::PasswordHash, Expr::value(hash)),
                (UserColumn::Nickname, Expr::value(input.nickname)),
                (
                    UserColumn::UserType,
                    Expr::value(input.user_type.unwrap_or(1)),
                ),
                (
                    UserColumn::Enabled,
                    Expr::value(input.enabled.unwrap_or(true)),
                ),
                (UserColumn::Status, Expr::value(input.status.unwrap_or(1))),
                (UserColumn::CreatedBy, Expr::value(grants.subject)),
            ],
        )
        .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    if let Some(ids) = input.role_ids {
        replace_roles(&mut tx, &grants, id, &ids).await?
    } else {
        let role = default_role(&mut tx).await?;
        pg::build(&pg::insert(
            user_roles::Entity,
            [
                (UserRoleColumn::UserId, Expr::value(id)),
                (UserRoleColumn::RoleId, Expr::value(role)),
            ],
        ))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    crate::modules::auth::state::published(&state, &[id], false).await;
    Ok(Json(user))
}
/// 可修改的账号字段，包括角色、密码和积分调整信息。
#[derive(Default, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateUser {
    username: Option<String>,
    #[validate(email)]
    email: Option<String>,
    nickname: Option<String>,
    status: Option<i16>,
    enabled: Option<bool>,
    user_type: Option<i16>,
    role_ids: Option<Vec<Uuid>>,
    password: Option<String>,
    integral_delta: Option<i32>,
    integral_reason: Option<String>,
}
/// 在身份事务中校验操作者与目标账号的权限关系，同步更新版本与角色关系。
async fn edit(state: &AppState, grants: UserPermissions, id: Uuid, input: UpdateUser) -> Api<User> {
    if input
        .username
        .as_deref()
        .is_some_and(|n| !super::username_valid(n))
    {
        return Err(bad("用户名格式无效"));
    }
    let hash = if let Some(p) = &input.password {
        super::password_policy(p)?;
        Some(hash_password(p).await?)
    } else {
        None
    };
    let mut tx = identity_tx(state).await?;
    let (old, kind): (i32, i16) = pg::build(
        Query::select()
            .columns([UserColumn::SessionVersion, UserColumn::UserType])
            .from(users_table::Entity)
            .and_where(Expr::col(UserColumn::Id).eq(id))
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .lock_exclusive(),
    )
    .one(&mut *tx)
    .await?;
    if !grants.is_super_admin
        && (kind == 0 || input.user_type == Some(0) || is_super(&mut tx, id).await?)
    {
        return Err(AppError::Forbidden);
    }
    if let Some(ids) = &input.role_ids {
        replace_roles(&mut tx, &grants, id, ids).await?
    }
    let revoke = hash.is_some()
        || input.enabled.is_some()
        || input.status.is_some()
        || input.user_type.is_some();
    let user: User = pg::build(
        Query::update()
            .table(users_table::Entity)
            .value(
                UserColumn::Username,
                Func::coalesce([
                    Expr::value(input.username),
                    SimpleExpr::from(Expr::col(UserColumn::Username)),
                ]),
            )
            .value(
                UserColumn::Email,
                Func::coalesce([
                    SimpleExpr::from(Func::lower(Expr::value(input.email))),
                    SimpleExpr::from(Expr::col(UserColumn::Email)),
                ]),
            )
            .value(
                UserColumn::Nickname,
                Func::coalesce([
                    Expr::value(input.nickname),
                    SimpleExpr::from(Expr::col(UserColumn::Nickname)),
                ]),
            )
            .value(
                UserColumn::Status,
                Func::coalesce([
                    Expr::value(input.status),
                    SimpleExpr::from(Expr::col(UserColumn::Status)),
                ]),
            )
            .value(
                UserColumn::Enabled,
                Func::coalesce([
                    Expr::value(input.enabled),
                    SimpleExpr::from(Expr::col(UserColumn::Enabled)),
                ]),
            )
            .value(
                UserColumn::UserType,
                Func::coalesce([
                    Expr::value(input.user_type),
                    SimpleExpr::from(Expr::col(UserColumn::UserType)),
                ]),
            )
            .value(
                UserColumn::PasswordHash,
                Func::coalesce([
                    Expr::value(hash),
                    SimpleExpr::from(Expr::col(UserColumn::PasswordHash)),
                ]),
            )
            .value(
                UserColumn::SessionVersion,
                Expr::col(UserColumn::SessionVersion).add(i32::from(revoke)),
            )
            .value(
                UserColumn::RbacVersion,
                Expr::col(UserColumn::RbacVersion).add(1),
            )
            .value(UserColumn::UpdatedBy, Expr::value(grants.subject))
            .value(
                UserColumn::Integral,
                Expr::col(UserColumn::Integral).add(input.integral_delta.unwrap_or(0)),
            )
            .and_where(Expr::col(UserColumn::Id).eq(id))
            .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    if let Some(delta) = input.integral_delta {
        let reason = input
            .integral_reason
            .filter(|r| !r.trim().is_empty())
            .ok_or_else(|| bad("调整积分时请填写原因"))?;
        pg::build(&pg::insert(
            integral_logs::Entity,
            [
                (IntegralLogColumn::Id, Expr::value(new_id())),
                (IntegralLogColumn::UserId, Expr::value(id)),
                (IntegralLogColumn::Delta, Expr::value(delta)),
                (IntegralLogColumn::BalanceAfter, Expr::value(user.integral)),
                (IntegralLogColumn::Reason, Expr::value(reason)),
            ],
        ))
        .execute(&mut *tx)
        .await?;
    }
    super::ensure_super_remains(&mut tx).await?;
    crate::modules::auth::state::commit(state, tx, &[id], false).await?;
    if revoke {
        session::revoke(state, id, old).await?
    }
    Ok(Json(user))
}
/// 更新指定的用户账号记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/users/{id}",
    tag = "user_admin",
    operation_id = "user_admin_update",
    params(("id" = Uuid, Path)),
    request_body = UpdateUser,
    security(("bearerAuth" = [])),
    responses((status = 200, body = User)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"修改用户","legacy":"user.write"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<UpdateUser>,
) -> Api<User> {
    edit(&state, grants, id, input).await
}
/// 以明确的目标值设置账号启用状态。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Enable {
    enabled: bool,
}
/// 通过账号编辑流程切换启用状态，沿用会话撤销和超管保护规则。
#[utoipa::path(
    put,
    path = "/users/{id}/enable",
    tag = "user_admin",
    operation_id = "user_admin_enable",
    params(("id" = Uuid, Path)),
    request_body = Enable,
    security(("bearerAuth" = [])),
    responses((status = 200, body = User)),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"设置用户启用状态","legacy":"user.write"})))
)]
async fn enable(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<Enable>,
) -> Api<User> {
    edit(
        &state,
        grants,
        id,
        UpdateUser {
            enabled: Some(input.enabled),
            ..Default::default()
        },
    )
    .await
}
/// 删除指定的用户账号记录，使其退出活跃集合。
#[utoipa::path(
    delete,
    path = "/users/{id}",
    tag = "user_admin",
    operation_id = "user_admin_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"users.accounts","name":"删除用户","legacy":"user.write"})))
)]
async fn delete(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    if grants.subject == id {
        return Err(bad("管理员不能删除自己"));
    }
    super::remove(&state, id, grants.subject, grants.is_super_admin).await
}

/// 挂载 `/users` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(search))
        .routes(routes!(statistics))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(enable))
        .routes(routes!(delete))
}
