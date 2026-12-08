//! 以数据库授权版本约束 Redis 快照的可用性，将当前用户映射为角色和语义权限码集合。
use crate::modules::query as pg;
use sea_orm::ColumnTrait as _;
use sea_orm::sea_query::{Asterisk, Expr, Order, Query};
use sn_db::entities::permissions::Column as PermissionColumn;
use sn_db::entities::roles::Column as RoleColumn;
use sn_db::entities::user_roles::Column as UserRoleColumn;
use sn_db::entities::{
    permissions as permissions_table, role_permissions, roles as roles_table, user_roles,
};

use crate::{AppState, extractors::AuthUser};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use serde::{Deserialize, Serialize};
use sn_core::error::AppError;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

/// 授权判断和用户详情使用的活跃角色摘要。
#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RoleInfo {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_super_admin: bool,
}

/// 一个用户在给定 rbac_version 下的权限快照，包含角色及精确权限码。
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserPermissions {
    revision: i64,
    pub subject: Uuid,
    pub roles: Vec<RoleInfo>,
    pub permissions: Vec<String>,
    pub is_super_admin: bool,
}
impl UserPermissions {
    /// 所有角色只使用活跃叶子授权，超管的快照包含全部有效叶子。
    pub fn require(&self, code: &str) -> Result<(), AppError> {
        if self.permissions.iter().any(|p| p == code) {
            Ok(())
        } else {
            Err(AppError::Forbidden)
        }
    }
    /// 授权缓存同时匹配账号版本和全局权限版本。冷读在身份共享锁内构造完整授权视图。
    pub async fn for_user(state: &AppState, id: Uuid) -> Result<Self, AppError> {
        Self::read(state, id, true).await
    }
    /// 管理员查看停用账号时仍可展示其角色，调用方已经独立校验读用户权限。
    pub(crate) async fn for_profile(state: &AppState, id: Uuid) -> Result<Self, AppError> {
        Self::read(state, id, false).await
    }
    async fn read(state: &AppState, id: Uuid, active_only: bool) -> Result<Self, AppError> {
        use crate::modules::auth::state as account;
        let key = format!("rbac:user:{id}");
        let keys = [
            &*format!("auth:state:{id}"),
            &key,
            "rbac:epoch",
            "rbac:pending",
        ];
        type Cached = (Option<String>, Option<String>, Option<i64>, Option<i64>);
        if let Ok((Some(row), Some(grants), epoch, None)) = sn_cache::bounded(
            state
                .cache
                .eval::<Cached>("return redis.call('MGET',unpack(KEYS))", &keys, &[]),
        )
        .await
            && let Ok(row) = serde_json::from_str::<account::AccountState>(&row)
            && let Ok((version, grants)) = serde_json::from_str::<(i64, Self)>(&grants)
            && grants.subject == id
            && grants.revision == row.rbac_version
            && version == epoch.unwrap_or(0)
        {
            return if row.active || !active_only {
                Ok(grants)
            } else {
                Err(AppError::Unauthorized)
            };
        }
        let mut tx = account::read_tx(state).await?;
        let row = account::load(state, &mut tx, id).await?;
        if active_only && !row.active {
            return Err(AppError::Unauthorized);
        }
        let revision = row.rbac_version;
        let epoch = account::epoch(state).await.ok();
        let fill = crate::cache_fill::Fill::reserve(&state.cache, key.clone()).await;
        let roles: Vec<RoleInfo> = pg::build(
            Query::select()
                .column((roles_table::Entity, Asterisk))
                .from(roles_table::Entity)
                .inner_join(
                    user_roles::Entity,
                    Expr::col(UserRoleColumn::RoleId.as_column_ref())
                        .equals(RoleColumn::Id.as_column_ref()),
                )
                .and_where(Expr::col(UserRoleColumn::UserId.as_column_ref()).eq(id))
                .and_where(Expr::col(RoleColumn::DeletedAt.as_column_ref()).is_null())
                .order_by(RoleColumn::Code.as_column_ref(), Order::Asc),
        )
        .all(&mut *tx)
        .await?;
        let is_super_admin = roles.iter().any(|r| r.is_super_admin);
        let permissions = pg::build(
            Query::select()
                .column(PermissionColumn::Code.as_column_ref())
                .from(permissions_table::Entity)
                .and_where(Expr::col(PermissionColumn::NodeType.as_column_ref()).eq(1))
                .and_where(Expr::col(PermissionColumn::IsStale.as_column_ref()).eq(false))
                .and_where(Expr::col(PermissionColumn::DeletedAt.as_column_ref()).is_null())
                .and_where(
                    Expr::value(is_super_admin).or(Expr::exists(
                        Query::select()
                            .expr(Expr::value(1))
                            .from(role_permissions::Entity)
                            .inner_join(
                                roles_table::Entity,
                                Expr::col(RoleColumn::Id.as_column_ref()).eq(Expr::col((
                                    role_permissions::Entity,
                                    role_permissions::Column::RoleId,
                                ))),
                            )
                            .inner_join(
                                user_roles::Entity,
                                Expr::col(UserRoleColumn::RoleId.as_column_ref())
                                    .equals(RoleColumn::Id.as_column_ref()),
                            )
                            .and_where(
                                Expr::col((
                                    role_permissions::Entity,
                                    role_permissions::Column::PermissionId,
                                ))
                                .equals(PermissionColumn::Id.as_column_ref()),
                            )
                            .and_where(Expr::col(RoleColumn::DeletedAt.as_column_ref()).is_null())
                            .and_where(Expr::col(UserRoleColumn::UserId.as_column_ref()).eq(id))
                            .to_owned(),
                    )),
                )
                .order_by(PermissionColumn::Code.as_column_ref(), Order::Asc),
        )
        .scalars(&mut *tx)
        .await?;
        let grants = Self {
            subject: id,
            revision,
            roles,
            permissions,
            is_super_admin,
        };
        if let Some(fill) = fill
            && let Some(epoch) = epoch
        {
            fill.publish(&state.cache, &(epoch, &grants)).await;
        }
        tx.commit().await?;
        Ok(grants)
    }
}
impl FromRequestParts<AppState> for UserPermissions {
    type Rejection = AppError;
    /// 先取得有效会话的用户 ID，再加载该用户当前版本的授权快照。
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        let matched = parts
            .extensions
            .get::<axum::extract::MatchedPath>()
            .ok_or(AppError::Forbidden)?;
        let code = super::catalog::directory()
            .matched(&parts.method, matched.as_str())
            .ok_or(AppError::Forbidden)?;
        let grants = Self::for_user(state, user.0.sub).await?;
        grants.require(code)?;
        Ok(grants)
    }
}
