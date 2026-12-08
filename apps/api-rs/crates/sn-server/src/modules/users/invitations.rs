//! 邀请码归创建者管理。注册事务通过条件更新扣减剩余次数，同时登记兑换人和授予的角色。
use crate::modules::query as pg;
use sea_orm::sea_query::{Asterisk, Expr, OnConflict, Order, Query};
use sea_orm::{ColumnTrait as _, QueryFilter as _, QueryOrder as _};
use sn_db::entities::invitation_codes::Column as InvitationColumn;
use sn_db::entities::invitation_redemptions::Column as RedemptionColumn;
use sn_db::entities::{
    invitation_codes, invitation_redemptions, roles as roles_table, user_roles,
    users as users_table,
};
use sn_db::orm::SoftDeleteEntity as _;

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::{Api, Paging, Tx, auth::session::random_secret, bad, identity_tx},
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sn_db::PageResponse;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;
/// 邀请码及其授予角色、有效期限和已用次数。
#[derive(sea_orm::FromQueryResult, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Invitation {
    id: Uuid,
    code: String,
    creator_id: Uuid,
    role_id: Uuid,
    max_uses: i32,
    use_count: i32,
    status: i16,
    expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}
/// 创建者指定的可用次数、到期时间和可选角色。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateInvitation {
    role_id: Option<Uuid>,
    #[validate(range(min = 1))]
    max_uses: Option<i32>,
    expires_at: Option<DateTime<Utc>>,
}
/// 分页读取当前用户创建且未删除的邀请码。
#[utoipa::path(
    get,
    path = "/users/invitation-codes",
    tag = "invitations",
    operation_id = "invitations_list",
    params(Paging),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Invitation>)),
    extensions(("x-rbac" = json!({"group":"users.invitations","name":"查询我的邀请码","userDefault":true})))
)]
async fn list(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Invitation>> {
    use invitation_codes::Column as C;
    let query = invitation_codes::Entity::active()
        .filter(C::CreatorId.eq(grants.subject))
        .order_by_desc(C::CreatedAt)
        .order_by_desc(C::Id);
    pg::projection_page(&state, &paging, query).await
}
/// 一次成功兑换关联的用户、邀请码与兑换时间。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Invited {
    /// 同次查询返回邀请码，展示不依赖邀请码列表的当前页。
    code: String,
    user_id: Uuid,
    username: String,
    invitation_code_id: Uuid,
    redeemed_at: DateTime<Utc>,
}
/// 查询当前用户所发邀请码的兑换记录。
#[utoipa::path(
    get,
    path = "/users/invitation-codes/invited-users",
    tag = "invitations",
    operation_id = "invitations_invited",
    params(Paging),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Invited>)),
    extensions(("x-rbac" = json!({"group":"users.invitations","name":"查询我的邀请记录","userDefault":true})))
)]
async fn invited(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Invited>> {
    pg::page(
        &state,
        &paging,
        Query::select()
            .column((invitation_redemptions::Entity, Asterisk))
            .column(invitation_codes::Column::Code)
            .column((users_table::Entity, users_table::Column::Username))
            .from(invitation_redemptions::Entity)
            .inner_join(
                invitation_codes::Entity,
                Expr::col(InvitationColumn::Id.as_column_ref()).eq(Expr::col(
                    RedemptionColumn::InvitationCodeId.as_column_ref(),
                )),
            )
            .inner_join(
                users_table::Entity,
                Expr::col((users_table::Entity, users_table::Column::Id))
                    .equals(RedemptionColumn::UserId.as_column_ref()),
            )
            .and_where(Expr::col(InvitationColumn::CreatorId.as_column_ref()).eq(grants.subject))
            .and_where(Expr::col((users_table::Entity, users_table::Column::DeletedAt)).is_null())
            .and_where(Expr::col(RedemptionColumn::DeletedAt.as_column_ref()).is_null())
            .order_by(RedemptionColumn::RedeemedAt.as_column_ref(), Order::Desc)
            .order_by(RedemptionColumn::Id.as_column_ref(), Order::Desc)
            .to_owned(),
    )
    .await
}
/// 默认授予普通角色。指定其他角色须有分配权限，邀请码始终不能授予超管角色。
#[utoipa::path(
    post,
    path = "/users/invitation-codes",
    tag = "invitations",
    operation_id = "invitations_create",
    request_body = CreateInvitation,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Invitation)),
    extensions(("x-rbac" = json!({"group":"users.invitations","name":"创建我的邀请码","userDefault":true})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<CreateInvitation>,
) -> Api<Invitation> {
    if input.expires_at.is_some_and(|t| t <= Utc::now()) {
        return Err(bad("到期时间须晚于当前时间"));
    }
    let mut tx = identity_tx(&state).await?;
    let default = super::admin::default_role(&mut tx).await?;
    let role = input.role_id.unwrap_or(default);
    if role != default {
        super::admin::assignable(&mut tx, &grants, &[role]).await?;
        if pg::build(
            Query::select()
                .column(roles_table::Column::IsSuperAdmin)
                .from(roles_table::Entity)
                .and_where(Expr::col(roles_table::Column::Id).eq(role)),
        )
        .scalar::<bool>(&mut *tx)
        .await?
        {
            return Err(AppError::Forbidden);
        }
    }
    let row = pg::build(
        pg::insert(
            invitation_codes::Entity,
            [
                (InvitationColumn::Id, Expr::value(new_id())),
                (
                    InvitationColumn::Code,
                    Expr::value(random_secret()[..24].to_owned()),
                ),
                (InvitationColumn::CreatorId, Expr::value(grants.subject)),
                (InvitationColumn::RoleId, Expr::value(role)),
                (
                    InvitationColumn::MaxUses,
                    Expr::value(input.max_uses.unwrap_or(1)),
                ),
                (InvitationColumn::ExpiresAt, Expr::value(input.expires_at)),
            ],
        )
        .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 仅允许创建者停用自己的邀请码，停用后不能继续兑换。
#[utoipa::path(
    put,
    path = "/users/invitation-codes/{id}/disable",
    tag = "invitations",
    operation_id = "invitations_disable",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Invitation)),
    extensions(("x-rbac" = json!({"group":"users.invitations","name":"停用我的邀请码","userDefault":true})))
)]
async fn disable(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Invitation> {
    Ok(Json(
        pg::build(
            Query::update()
                .table(invitation_codes::Entity)
                .value(InvitationColumn::Status, Expr::value(0))
                .and_where(Expr::col(InvitationColumn::Id).eq(id))
                .and_where(Expr::col(InvitationColumn::CreatorId).eq(grants.subject))
                .and_where(Expr::col(InvitationColumn::DeletedAt).is_null())
                .returning_all(),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 仅允许创建者软删除自己的邀请码，并同时停用。
#[utoipa::path(
    delete,
    path = "/users/invitation-codes/{id}",
    tag = "invitations",
    operation_id = "invitations_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"users.invitations","name":"删除我的邀请码","userDefault":true})))
)]
async fn delete(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    pg::build(
        Query::update()
            .table(invitation_codes::Entity)
            .value(InvitationColumn::DeletedAt, Expr::current_timestamp())
            .value(InvitationColumn::Status, Expr::value(0))
            .and_where(Expr::col(InvitationColumn::Id).eq(id))
            .and_where(Expr::col(InvitationColumn::CreatorId).eq(grants.subject))
            .and_where(Expr::col(InvitationColumn::DeletedAt).is_null())
            .returning_col(InvitationColumn::Id),
    )
    .scalar::<Uuid>(&state.db.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 在注册事务内条件递增使用次数并写入兑换关系，过期、满额或无效码会使注册回滚。
pub async fn redeem(tx: &mut Tx<'_>, code: &str, user: Uuid) -> Result<(), AppError> {
    use invitation_codes::Column as I;
    use roles_table::Column as R;
    // 次数、过期时间及角色资格均在同一个 UPDATE 内判定，最后一个名额只能成功兑换一次。
    let allowed = Query::select()
        .expr(Expr::value(1))
        .from(roles_table::Entity)
        .and_where(Expr::col(R::Id).equals((invitation_codes::Entity, I::RoleId)))
        .and_where(Expr::col(R::DeletedAt).is_null())
        .and_where(Expr::col(R::IsSuperAdmin).not())
        .to_owned();
    let (invite, role): (Uuid, Uuid) = pg::build(
        Query::update()
            .table(invitation_codes::Entity)
            .value(I::UseCount, Expr::col(I::UseCount).add(1))
            .and_where(Expr::col(I::Code).eq(code))
            .and_where(Expr::col(I::DeletedAt).is_null())
            .and_where(Expr::col(I::Status).eq(1))
            .and_where(Expr::col(I::UseCount).lt(Expr::col(I::MaxUses)))
            .and_where(
                Expr::col(I::ExpiresAt)
                    .is_null()
                    .or(Expr::col(I::ExpiresAt).gt(Expr::current_timestamp())),
            )
            .and_where(Expr::exists(allowed))
            .returning(Query::returning().columns([I::Id, I::RoleId])),
    )
    .optional(&mut **tx)
    .await?
    .ok_or_else(|| bad("邀请码无效、已到期或已用完"))?;
    pg::build(&pg::insert(
        invitation_redemptions::Entity,
        [
            (RedemptionColumn::Id, Expr::value(new_id())),
            (RedemptionColumn::InvitationCodeId, Expr::value(invite)),
            (RedemptionColumn::UserId, Expr::value(user)),
        ],
    ))
    .execute(&mut **tx)
    .await?;
    pg::build(
        pg::insert(
            user_roles::Entity,
            [
                (user_roles::Column::UserId, Expr::value(user)),
                (user_roles::Column::RoleId, Expr::value(role)),
            ],
        )
        .on_conflict(OnConflict::new().do_nothing().to_owned()),
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// 挂载 `/users/invitation-codes` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(invited))
        .routes(routes!(create))
        .routes(routes!(disable))
        .routes(routes!(delete))
}
