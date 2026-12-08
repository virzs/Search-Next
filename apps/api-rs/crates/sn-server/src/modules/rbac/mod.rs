//! 管理角色和角色权限关联。更改授权时在身份事务内更新受影响用户的版本，再清理其缓存。
use crate::modules::query as pg;
use sea_orm::ColumnTrait as _;
use sea_orm::sea_query::extension::postgres::PgFunc;
use sea_orm::sea_query::{Asterisk, Expr, Func, Order, Query, SimpleExpr};
use sn_db::entities::permissions::Column as PermissionColumn;
use sn_db::entities::role_permissions::Column as RolePermissionColumn;
use sn_db::entities::roles::Column as RoleColumn;
use sn_db::entities::users::Column as UserColumn;
use sn_db::entities::{
    permissions as permissions_table, role_permissions, roles as roles_table, user_roles,
    users as users_table,
};

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
pub mod access;
pub mod catalog;
mod permissions;
use super::{Api, Paging, Tx, bad, identity_tx};
use crate::{
    AppState,
    extractors::{AuthUser, UserPermissions, ValidatedJson},
};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sn_db::PageResponse;
use sqlx::FromRow;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 管理端角色记录，内置标记和超管标记决定可执行的操作。
#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Role {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub is_system: bool,
    pub is_super_admin: bool,
}
/// 角色的名称、编码及可选授权集合，写入前验证权限节点。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RoleInput {
    #[validate(length(min = 1, max = 100))]
    code: Option<String>,
    #[validate(length(min = 1, max = 100))]
    name: Option<String>,
    description: Option<String>,
    permission_ids: Option<Vec<Uuid>>,
}
/// 分页读取活跃角色，供角色管理列表使用。
#[utoipa::path(
    get,
    path = "/system/roles",
    tag = "roles",
    operation_id = "roles_index",
    params(Paging),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Role>)),
    extensions(("x-rbac" = json!({"group":"rbac.roles","name":"查询角色列表","legacy":"role.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Role>> {
    let total = pg::build(
        Query::select()
            .expr(Expr::col(Asterisk).count())
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
    )
    .scalar(&state.db.pool)
    .await?;
    let rows = pg::build(
        Query::select()
            .column(Asterisk)
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null())
            .order_by(RoleColumn::Code, Order::Asc)
            .limit(paging.limit() as u64)
            .offset(paging.offset() as u64),
    )
    .all(&state.db.pool)
    .await?;
    Ok(paging.result(rows, total))
}
/// 读取活跃角色供选择器使用，无需分页。
#[utoipa::path(
    get,
    path = "/system/roles/list",
    tag = "roles",
    operation_id = "roles_list",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<Role>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn list(State(state): State<AppState>, _: AuthUser) -> Api<Vec<Role>> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(roles_table::Entity)
                .and_where(Expr::col(RoleColumn::DeletedAt).is_null())
                .order_by(RoleColumn::Code, Order::Asc),
        )
        .all(&state.db.pool)
        .await?,
    ))
}
/// 按主键读取角色详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/system/roles/{id}",
    tag = "roles",
    operation_id = "roles_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Role)),
    extensions(("x-rbac" = json!({"group":"rbac.roles","name":"查询角色详情","legacy":"role.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Role> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(roles_table::Entity)
                .and_where(Expr::col(RoleColumn::Id).eq(id))
                .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 列出角色拥有的具体权限节点，超管角色覆盖所有活跃权限。
#[utoipa::path(
    get,
    path = "/system/roles/{id}/permissions",
    tag = "roles",
    operation_id = "roles_grants",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<permissions::Permission>)),
    extensions(("x-rbac" = json!({"group":"rbac.roles","name":"查询角色已授权限","legacy":"role.manage"})))
)]
async fn grants(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Vec<permissions::Permission>> {
    let super_role: bool = pg::build(
        Query::select()
            .column(RoleColumn::IsSuperAdmin)
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::Id).eq(id))
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
    )
    .scalar(&state.db.pool)
    .await?;
    Ok(Json(
        pg::build(
            Query::select()
                .column((permissions_table::Entity, Asterisk))
                .from(permissions_table::Entity)
                .and_where(Expr::col(PermissionColumn::DeletedAt.as_column_ref()).is_null())
                .and_where(Expr::col(PermissionColumn::IsStale.as_column_ref()).eq(false))
                .and_where(Expr::col(PermissionColumn::NodeType.as_column_ref()).eq(1))
                .and_where(
                    Expr::value(super_role).or(Expr::exists(
                        Query::select()
                            .expr(Expr::value(1))
                            .from(role_permissions::Entity)
                            .and_where(
                                Expr::col(RolePermissionColumn::PermissionId.as_column_ref())
                                    .equals(PermissionColumn::Id.as_column_ref()),
                            )
                            .and_where(
                                Expr::col(RolePermissionColumn::RoleId.as_column_ref()).eq(id),
                            )
                            .to_owned(),
                    )),
                )
                .order_by(PermissionColumn::Code.as_column_ref(), Order::Asc),
        )
        .all(&state.db.pool)
        .await?,
    ))
}
/// 在角色写事务中递增关联用户的授权版本，返回提交后需要清理缓存的用户。
pub async fn changed_role(tx: &mut Tx<'_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(pg::build(
        Query::update()
            .table(users_table::Entity)
            .value(
                UserColumn::RbacVersion,
                Expr::col(UserColumn::RbacVersion).add(1),
            )
            .and_where(
                Expr::col(UserColumn::Id).in_subquery(
                    Query::select()
                        .column(user_roles::Column::UserId)
                        .from(user_roles::Entity)
                        .and_where(Expr::col(user_roles::Column::RoleId).eq(id))
                        .to_owned(),
                ),
            )
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .returning_col(UserColumn::Id),
    )
    .scalars(&mut **tx)
    .await?)
}
/// 校验角色和权限节点，在同一事务内保存角色及授权变更。
async fn write(
    state: &AppState,
    grants: UserPermissions,
    id: Option<Uuid>,
    input: RoleInput,
) -> Api<Role> {
    let mut tx = identity_tx(state).await?;
    let role: Role = if let Some(id) = id {
        let old: Role = pg::build(
            Query::select()
                .column(Asterisk)
                .from(roles_table::Entity)
                .and_where(Expr::col(RoleColumn::Id).eq(id))
                .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
        )
        .one(&mut *tx)
        .await?;
        // 超管权限由接口目录决定。普通内置角色只锁定编码，授权仍走下方统一校验。
        if old.is_super_admin
            || (old.is_system && input.code.as_ref().is_some_and(|c| c != &old.code))
        {
            return Err(AppError::Forbidden);
        }
        pg::build(
            Query::update()
                .table(roles_table::Entity)
                .value(
                    RoleColumn::Code,
                    Func::coalesce([
                        Expr::value(input.code),
                        SimpleExpr::from(Expr::col(RoleColumn::Code)),
                    ]),
                )
                .value(
                    RoleColumn::Name,
                    Func::coalesce([
                        Expr::value(input.name),
                        SimpleExpr::from(Expr::col(RoleColumn::Name)),
                    ]),
                )
                .value(
                    RoleColumn::Description,
                    Func::coalesce([
                        Expr::value(input.description),
                        SimpleExpr::from(Expr::col(RoleColumn::Description)),
                    ]),
                )
                .and_where(Expr::col(RoleColumn::Id).eq(id))
                .returning_all(),
        )
        .one(&mut *tx)
        .await?
    } else {
        pg::build(
            pg::insert(
                roles_table::Entity,
                [
                    (RoleColumn::Id, Expr::value(new_id())),
                    (
                        RoleColumn::Code,
                        Expr::value(input.code.ok_or_else(|| bad("请填写角色代码"))?),
                    ),
                    (
                        RoleColumn::Name,
                        Expr::value(input.name.ok_or_else(|| bad("请填写角色名称"))?),
                    ),
                    (RoleColumn::Description, Expr::value(input.description)),
                ],
            )
            .returning_all(),
        )
        .one(&mut *tx)
        .await?
    };
    if let Some(ids) = input.permission_ids {
        let codes: Vec<String> = pg::build(
            Query::select()
                .column(PermissionColumn::Code)
                .from(permissions_table::Entity)
                .and_where(
                    Expr::col(PermissionColumn::Id).eq(PgFunc::any(Expr::value(ids.to_vec()))),
                )
                .and_where(Expr::col(PermissionColumn::DeletedAt).is_null())
                .and_where(Expr::col(PermissionColumn::IsStale).eq(false))
                .and_where(Expr::col(PermissionColumn::NodeType).eq(1)),
        )
        .scalars(&mut *tx)
        .await?;
        if codes.len() != ids.len() {
            return Err(bad("权限不存在、重复或为分组"));
        }
        if !grants.is_super_admin && codes.iter().any(|p| !grants.permissions.contains(p)) {
            return Err(AppError::Forbidden);
        }
        pg::build(
            Query::delete()
                .from_table(role_permissions::Entity)
                .and_where(Expr::col(RolePermissionColumn::RoleId).eq(role.id)),
        )
        .execute(&mut *tx)
        .await?;
        pg::build(
            Query::insert()
                .into_table(role_permissions::Entity)
                .columns([
                    RolePermissionColumn::RoleId,
                    RolePermissionColumn::PermissionId,
                ])
                .select_from(
                    Query::select()
                        .expr(Expr::value(role.id))
                        .expr(pg::unnest_ids(&ids))
                        .to_owned(),
                )
                .expect("两列关联"),
        )
        .execute(&mut *tx)
        .await?;
    }
    let affected = changed_role(&mut tx, role.id).await?;
    crate::modules::auth::state::commit(state, tx, &affected, true).await?;
    Ok(Json(role))
}
/// 校验输入后创建角色记录。
#[utoipa::path(
    post,
    path = "/system/roles",
    tag = "roles",
    operation_id = "roles_create",
    request_body = RoleInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Role)),
    extensions(("x-rbac" = json!({"group":"rbac.roles","name":"新增角色","legacy":"role.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<RoleInput>,
) -> Api<Role> {
    write(&state, grants, None, input).await
}
/// 更新指定的角色记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/system/roles/{id}",
    tag = "roles",
    operation_id = "roles_update",
    params(("id" = Uuid, Path)),
    request_body = RoleInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Role)),
    extensions(("x-rbac" = json!({"group":"rbac.roles","name":"修改角色","legacy":"role.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<RoleInput>,
) -> Api<Role> {
    write(&state, grants, Some(id), input).await
}
/// 删除指定的角色记录，使其退出活跃集合。
#[utoipa::path(
    delete,
    path = "/system/roles/{id}",
    tag = "roles",
    operation_id = "roles_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"rbac.roles","name":"删除角色","legacy":"role.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let mut tx = identity_tx(&state).await?;
    let system: bool = pg::build(
        Query::select()
            .column(RoleColumn::IsSystem)
            .from(roles_table::Entity)
            .and_where(Expr::col(RoleColumn::Id).eq(id))
            .and_where(Expr::col(RoleColumn::DeletedAt).is_null()),
    )
    .scalar(&mut *tx)
    .await?;
    if system {
        return Err(AppError::Forbidden);
    }
    pg::build(
        Query::update()
            .table(roles_table::Entity)
            .value(RoleColumn::DeletedAt, Expr::current_timestamp())
            .and_where(Expr::col(RoleColumn::Id).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    let affected = changed_role(&mut tx, id).await?;
    crate::modules::auth::state::commit(&state, tx, &affected, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 合并角色与权限树管理接口，授权变更在身份事务内完成。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(permissions::router())
        .routes(routes!(index))
        .routes(routes!(list))
        .routes(routes!(detail))
        .routes(routes!(grants))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
}
