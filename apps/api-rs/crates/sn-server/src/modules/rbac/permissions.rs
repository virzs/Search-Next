//! 保存权限树和角色授权之间的约束，编辑或删除节点前检查父子关系和内置属性。
use crate::modules::query as pg;
use sea_orm::ColumnTrait as _;
use sea_orm::sea_query::{Asterisk, Expr, ExprTrait, Order, Query};
use sn_db::entities::permissions::Column as PermissionColumn;
use sn_db::entities::roles::Column as RoleColumn;
use sn_db::entities::users::Column as UserColumn;
use sn_db::entities::{
    permissions as permissions_table, role_permissions, roles as roles_table, user_roles,
    users as users_table,
};

use crate::extractors::ApiPath;
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::{Api, Tx, bad, identity_tx},
};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sqlx::FromRow;
use std::collections::HashMap;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 权限树中的分组或可授权节点，code 用于精确鉴权。
#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    id: Uuid,
    code: String,
    name: String,
    description: Option<String>,
    node_type: i16,
    parent_id: Option<Uuid>,
    method: Option<String>,
    path: Option<String>,
    is_system: bool,
    source: String,
    is_stale: bool,
    sort_order: i32,
}
/// 树形响应节点，将权限资料与直接子节点放在一起。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Node {
    #[serde(flatten)]
    permission: Permission,
    #[schema(no_recursion)]
    children: Vec<Node>,
}
/// 维护权限节点的输入，包含语义码、父节点及可选 HTTP 元数据。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PermissionInput {
    #[validate(length(min = 1, max = 100))]
    code: String,
    #[validate(length(min = 1, max = 150))]
    name: String,
    description: Option<String>,
    #[serde(default = "permission_node")]
    #[validate(range(min = 0, max = 1))]
    node_type: i16,
    parent_id: Option<Uuid>,
    method: Option<String>,
    path: Option<String>,
    #[serde(default)]
    sort_order: i32,
}
/// 未传入 nodeType 时，按可授权的权限节点创建。
fn permission_node() -> i16 {
    1
}

/// 按父节点组织已加载的权限记录，递归生成树形响应。
fn children(
    groups: &mut HashMap<Option<Uuid>, Vec<Permission>>,
    parent: Option<Uuid>,
) -> Vec<Node> {
    groups
        .remove(&parent)
        .unwrap_or_default()
        .into_iter()
        .map(|permission| Node {
            children: children(groups, Some(permission.id)),
            permission,
        })
        .collect()
}
/// 加载活跃节点并按父子关系组装角色授权界面使用的权限树。
#[utoipa::path(
    get,
    path = "/system/permissions/tree",
    tag = "permissions",
    operation_id = "permissions_tree",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<Node>)),
    extensions(("x-rbac" = json!({"group":"rbac.permissions","name":"查询权限树","legacy":"permission.manage"})))
)]
async fn tree(State(state): State<AppState>, _grants: UserPermissions) -> Api<Vec<Node>> {
    let all: Vec<Permission> = pg::build(
        Query::select()
            .column(Asterisk)
            .from(permissions_table::Entity)
            .and_where(Expr::col(PermissionColumn::DeletedAt).is_null())
            .order_by(PermissionColumn::SortOrder, Order::Asc)
            .order_by(PermissionColumn::Code, Order::Asc),
    )
    .all(&state.db.pool)
    .await?;
    let mut groups = HashMap::<_, Vec<_>>::new();
    for p in all {
        groups.entry(p.parent_id).or_default().push(p);
    }
    Ok(Json(children(&mut groups, None)))
}
/// 按主键读取权限节点详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/system/permissions/{id}",
    tag = "permissions",
    operation_id = "permissions_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Permission)),
    extensions(("x-rbac" = json!({"group":"rbac.permissions","name":"查询权限详情","legacy":"permission.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Permission> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(permissions_table::Entity)
                .and_where(Expr::col(PermissionColumn::Id).eq(id))
                .and_where(Expr::col(PermissionColumn::DeletedAt).is_null()),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 拒绝对内置权限执行受保护的变更。
async fn ensure_deletable(tx: &mut Tx<'_>, id: Uuid) -> Result<(), AppError> {
    let builtin: bool = pg::build(
        Query::select()
            .expr(
                Expr::col(PermissionColumn::IsSystem).and(
                    Expr::col(PermissionColumn::Source)
                        .ne("auto")
                        .or(Expr::col(PermissionColumn::IsStale).eq(false))
                        .or(Expr::col(PermissionColumn::NodeType).ne(1)),
                ),
            )
            .from(permissions_table::Entity)
            .and_where(Expr::col(PermissionColumn::Id).eq(id))
            .and_where(Expr::col(PermissionColumn::DeletedAt).is_null()),
    )
    .scalar(&mut **tx)
    .await?;
    if builtin {
        return Err(AppError::Forbidden);
    }
    Ok(())
}
/// 更新受影响用户的授权版本，防止旧快照继续按原权限码放行。
async fn bump(tx: &mut Tx<'_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(pg::build(
        Query::update()
            .table(users_table::Entity)
            .value(
                UserColumn::RbacVersion,
                Expr::col(UserColumn::RbacVersion).add(1),
            )
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .and_where(
                Expr::col(UserColumn::Id).in_subquery(
                    Query::select()
                        .column((user_roles::Entity, user_roles::Column::UserId))
                        .from(user_roles::Entity)
                        .inner_join(
                            roles_table::Entity,
                            Expr::col(RoleColumn::Id.as_column_ref())
                                .eq(Expr::col((user_roles::Entity, user_roles::Column::RoleId))),
                        )
                        .left_join(
                            role_permissions::Entity,
                            Expr::col((role_permissions::Entity, role_permissions::Column::RoleId))
                                .equals(RoleColumn::Id.as_column_ref()),
                        )
                        .and_where(Expr::col(RoleColumn::DeletedAt.as_column_ref()).is_null())
                        .and_where(
                            Expr::col(RoleColumn::IsSuperAdmin.as_column_ref()).or(Expr::col((
                                role_permissions::Entity,
                                role_permissions::Column::PermissionId,
                            ))
                            .eq(id)),
                        )
                        .to_owned(),
                ),
            )
            .returning_col(UserColumn::Id),
    )
    .scalars(&mut **tx)
    .await?)
}
/// 在身份事务中检查节点类型、父级和循环关系，然后持久化变更。
async fn save(
    state: &AppState,
    _grants: UserPermissions,
    id: Option<Uuid>,
    input: PermissionInput,
) -> Api<Permission> {
    let mut tx = identity_tx(state).await?;
    if let Some(id) = id {
        let existing: Permission = pg::build(
            Query::select()
                .column(Asterisk)
                .from(permissions_table::Entity)
                .and_where(Expr::col(PermissionColumn::Id).eq(id))
                .and_where(Expr::col(PermissionColumn::DeletedAt).is_null()),
        )
        .one(&mut *tx)
        .await?;
        if existing.source == "auto" {
            return Err(AppError::Forbidden);
        }
        if existing.is_system
            && (existing.code != input.code || existing.node_type != input.node_type)
        {
            return Err(AppError::Forbidden);
        }
        let in_use: bool = pg::build(
            Query::select().expr(Expr::exists(
                Query::select()
                    .expr(Expr::value(1))
                    .from(permissions_table::Entity)
                    .and_where(Expr::col(PermissionColumn::ParentId).eq(id))
                    .and_where(Expr::col(PermissionColumn::DeletedAt).is_null())
                    .to_owned(),
            )),
        )
        .scalar(&mut *tx)
        .await?;
        if in_use && input.node_type != 0 {
            return Err(bad("还有子节点的分组须保留分组类型"));
        }
    }
    // 自定义权限不能与现在或将来加入目录的接口同名。
    if input.code.split_once(":/").is_some_and(|(method, _)| {
        matches!(
            method,
            "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" | "TRACE" | "CONNECT"
        )
    }) {
        return Err(bad("接口权限码由系统维护"));
    }
    if let Some(parent) = input.parent_id {
        let group: bool = pg::build(
            Query::select()
                .expr(Expr::col(PermissionColumn::NodeType).eq(0))
                .from(permissions_table::Entity)
                .and_where(Expr::col(PermissionColumn::Id).eq(parent))
                .and_where(Expr::col(PermissionColumn::DeletedAt).is_null()),
        )
        .scalar(&mut *tx)
        .await?;
        // 递归遍历候选父节点的祖先，防止并发身份事务把权限树改成环。
        let cycle: bool = sqlx::query_scalar(
            "
            WITH RECURSIVE ancestors AS
                (SELECT id,parent_id
                 FROM permissions
                 WHERE id = $1
                 UNION ALL SELECT p.id,p.parent_id
                 FROM permissions p
                 JOIN ancestors a ON a.parent_id = p.id)
            SELECT EXISTS
                (SELECT 1
                 FROM ancestors
                 WHERE id = $2)
        ",
        )
        .bind(parent)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if !group || cycle {
            return Err(bad("上级分组无效"));
        }
    }
    use permissions_table::Column as C;
    let fields = [
        (C::Code, Expr::value(input.code)),
        (C::Name, Expr::value(input.name)),
        (C::Description, Expr::value(input.description)),
        (C::NodeType, Expr::value(input.node_type)),
        (C::ParentId, Expr::value(input.parent_id)),
        (C::Method, Expr::value(input.method)),
        (C::Path, Expr::value(input.path)),
        (C::SortOrder, Expr::value(input.sort_order)),
    ];
    let row_id = id.unwrap_or_else(new_id);
    let stmt = if id.is_some() {
        pg::build(
            Query::update()
                .table(permissions_table::Entity)
                .values(fields)
                .and_where(Expr::col(C::Id).eq(row_id))
                .returning_all(),
        )
    } else {
        let (cols, values): (Vec<_>, Vec<_>) = fields
            .into_iter()
            .chain([
                (C::Id, Expr::value(row_id)),
                (C::IsSystem, Expr::value(false)),
            ])
            .unzip();
        pg::build(
            Query::insert()
                .into_table(permissions_table::Entity)
                .columns(cols)
                .values_panic(values)
                .returning_all(),
        )
    };
    let p = stmt.one(&mut *tx).await?;
    let id = row_id;
    let affected = bump(&mut tx, id).await?;
    crate::modules::auth::state::commit(state, tx, &affected, true).await?;
    Ok(Json(p))
}
/// 校验输入后创建权限节点记录。
#[utoipa::path(
    post,
    path = "/system/permissions",
    tag = "permissions",
    operation_id = "permissions_create",
    request_body = PermissionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Permission)),
    extensions(("x-rbac" = json!({"group":"rbac.permissions","name":"新增权限","legacy":"permission.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<PermissionInput>,
) -> Api<Permission> {
    save(&state, grants, None, input).await
}
/// 更新指定的权限节点记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/system/permissions/{id}",
    tag = "permissions",
    operation_id = "permissions_update",
    params(("id" = Uuid, Path)),
    request_body = PermissionInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Permission)),
    extensions(("x-rbac" = json!({"group":"rbac.permissions","name":"修改权限","legacy":"permission.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<PermissionInput>,
) -> Api<Permission> {
    save(&state, grants, Some(id), input).await
}
/// 删除指定的权限节点记录，使其退出活跃集合。
#[utoipa::path(
    delete,
    path = "/system/permissions/{id}",
    tag = "permissions",
    operation_id = "permissions_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"rbac.permissions","name":"删除权限","legacy":"permission.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let mut tx = identity_tx(&state).await?;
    ensure_deletable(&mut tx, id).await?;
    if pg::build(
        Query::select().expr(Expr::exists(
            Query::select()
                .expr(Expr::value(1))
                .from(permissions_table::Entity)
                .and_where(Expr::col(PermissionColumn::ParentId).eq(id))
                .and_where(Expr::col(PermissionColumn::DeletedAt).is_null())
                .to_owned(),
        )),
    )
    .scalar::<bool>(&mut *tx)
    .await?
    {
        return Err(bad("请先移动或删除子节点"));
    }
    pg::build(
        Query::update()
            .table(permissions_table::Entity)
            .value(PermissionColumn::DeletedAt, Expr::current_timestamp())
            .and_where(Expr::col(PermissionColumn::Id).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    let affected = bump(&mut tx, id).await?;
    crate::modules::auth::state::commit(&state, tx, &affected, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/system/permissions` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(tree))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
}
