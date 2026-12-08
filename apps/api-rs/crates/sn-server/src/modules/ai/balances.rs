//! 通过用户余额行锁串行处理调账和网关扣费，将新余额与积分流水写入调用方持有的同一事务。
use crate::modules::query as pg;
use sea_orm::sea_query::{Alias, Expr, Func, Query};
use sea_orm::{ColumnTrait as _, QueryFilter as _, QueryOrder as _, QuerySelect as _};
use sn_db::entities::integral_logs::Column as IntegralLogColumn;
use sn_db::entities::{integral_logs, users as users_table};
use sn_db::orm::SoftDeleteEntity as _;

use super::prelude::*;
use crate::modules::Tx;
/// 用户标识及当前积分余额，供后台分页展示。
#[derive(sea_orm::FromQueryResult, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Balance {
    user_id: Uuid,
    username: String,
    email: String,
    integral: i32,
}
/// 有符号的积分变动量与可选原因，正数增加余额。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(deny_unknown_fields)]
struct Adjustment {
    #[serde(alias = "integral")]
    delta: i32,
    #[validate(length(max = 500))]
    reason: Option<String>,
}
/// 一次已应用变动的前后余额和增减额，可供日志及接口回执使用。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    user_id: Uuid,
    delta: i32,
    pub balance_before: i32,
    pub balance_after: i32,
}
/// 积分流水及本次变动前后的余额。
#[derive(sea_orm::FromQueryResult, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct LedgerEntry {
    id: Uuid,
    user_id: Uuid,
    delta: i32,
    balance_before: i64,
    balance_after: i32,
    reason: String,
    created_at: DateTime<Utc>,
}
/// 在余额列表中按用户标识信息进行搜索。
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
struct BalanceFilter {
    search: Option<String>,
}
/// 分页查询用户及其积分余额。
#[utoipa::path(
    get, path="/ai/balances", tag="ai_balances", operation_id="ai_balances_list",
    params(Paging,BalanceFilter),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<Balance>)),
    extensions(("x-rbac" = json!({"group":"ai.balances","name":"查询用户余额列表","legacy":"ai.manage"})))
)]
async fn list(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(query): ApiQuery<BalanceFilter>,
) -> Api<PageResponse<Balance>> {
    use users_table::Column as C;
    let mut users = users_table::Entity::active()
        .select_only()
        .column_as(C::Id, "user_id")
        .columns([C::Username, C::Email, C::Integral]);
    if let Some(keyword) = query.search {
        let name = Func::cust(Alias::new("concat_ws"))
            .arg(pg::literal(" "))
            .arg(Expr::col(C::Username))
            .arg(Expr::col(C::Email));
        users = users.filter(pg::contains_text(name, keyword));
    }
    pg::projection_page(
        &state,
        &paging,
        users.order_by_desc(C::CreatedAt).order_by_desc(C::Id),
    )
    .await
}
/// 区分已应用的扣款与余额不足，后者携带锁内读到的余额。
pub enum Charge {
    Applied(Change),
    Insufficient(i32),
}
/// 锁住余额行后检查算术边界与余额，再将变动和流水写入当前事务。
async fn change(tx: &mut Tx<'_>, user: Uuid, delta: i32, reason: &str) -> Result<Charge, AppError> {
    // FOR NO KEY UPDATE 串行化同一用户的余额写入，又与外键检查取得的键共享锁兼容。
    let before: i32 =
        sqlx::query_scalar("SELECT integral FROM users WHERE id=$1 FOR NO KEY UPDATE")
            .bind(user)
            .fetch_one(&mut **tx)
            .await?;
    let after = before
        .checked_add(delta)
        .ok_or_else(|| bad("积分超出有效范围"))?;
    if delta < 0 && after < 0 {
        return Ok(Charge::Insufficient(before));
    }
    if delta != 0 {
        pg::build(
            Query::update()
                .table(users_table::Entity)
                .value(users_table::Column::Integral, Expr::value(after))
                .and_where(Expr::col(users_table::Column::Id).eq(user)),
        )
        .execute(&mut **tx)
        .await?;
        pg::build(&pg::insert(
            integral_logs::Entity,
            [
                (IntegralLogColumn::Id, Expr::value(new_id())),
                (IntegralLogColumn::UserId, Expr::value(user)),
                (IntegralLogColumn::Delta, Expr::value(delta)),
                (IntegralLogColumn::BalanceAfter, Expr::value(after)),
                (IntegralLogColumn::Reason, Expr::value(reason)),
            ],
        ))
        .execute(&mut **tx)
        .await?;
    }
    Ok(Charge::Applied(Change {
        user_id: user,
        delta,
        balance_before: before,
        balance_after: after,
    }))
}
/// 调用方传入非负费用及事务。余额不足时返回判定结果，由结算层决定如何记录。
pub async fn charge_integral_atomic(
    tx: &mut Tx<'_>,
    user_id: Uuid,
    cost: i32,
    reason: &str,
) -> Result<Charge, AppError> {
    if cost < 0 {
        return Err(AppError::Internal);
    }
    change(tx, user_id, -cost, reason).await
}
/// 手工调账并记录原因，零变动无效，扣减超过余额时回滚。
#[utoipa::path(
    put, path="/ai/balances/{userId}", tag="ai_balances", operation_id="ai_balances_adjust",
    params(("userId" = Uuid, Path)),
    request_body=Adjustment,
    security(("bearerAuth"=[])),
    responses((status=200,body=Change)),
    extensions(("x-rbac" = json!({"group":"ai.balances","name":"调整用户余额","legacy":"ai.manage"})))
)]
async fn adjust(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    AiJson(input): AiJson<Adjustment>,
) -> Api<Change> {
    if input.delta == 0 {
        return Err(bad("调整数量必须非零"));
    }
    let mut tx = state.db.pool.begin().await?;
    // 先锁定未删除的调账对象，保证同一事务内的余额调整与账号删除依次执行。
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users WHERE id=$1 AND deleted_at IS NULL FOR NO KEY UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let Charge::Applied(change) = change(
        &mut tx,
        id,
        input.delta,
        input.reason.as_deref().unwrap_or("AI 余额调整"),
    )
    .await?
    else {
        return Err(AppError::PaymentRequired);
    };
    tx.commit().await?;
    Ok(Json(change))
}
/// 分页查询目标用户的积分变动，依据余额与增减量还原每笔变动前余额。
#[utoipa::path(
    get, path="/ai/balances/{userId}/logs", tag="ai_balances", operation_id="ai_balances_ledger",
    params(("userId" = Uuid, Path), Paging),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<LedgerEntry>)),
    extensions(("x-rbac" = json!({"group":"ai.balances","name":"查询余额流水","legacy":"ai.manage"})))
)]
async fn ledger(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<LedgerEntry>> {
    use integral_logs::Column as C;
    let query = integral_logs::Entity::active()
        .select_only()
        .columns([
            C::Id,
            C::UserId,
            C::Delta,
            C::BalanceAfter,
            C::Reason,
            C::CreatedAt,
        ])
        .column_as(
            Expr::col(C::BalanceAfter)
                .cast_as(Alias::new("bigint"))
                .sub(Expr::col(C::Delta)),
            "balance_before",
        )
        .filter(C::UserId.eq(id))
        .order_by_desc(C::CreatedAt)
        .order_by_desc(C::Id);
    pg::projection_page(&state, &paging, query).await
}

/// 挂载 `/ai/balances` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(adjust))
        .routes(routes!(ledger))
}
