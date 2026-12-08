//! 按用户的活跃角色计算有效上限，角色没有专属设置时回退到全局配置或内置默认值。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Query};
use sn_db::entities::user_config_limits;

use super::models::*;
use crate::modules::tabs::prelude::*;
/// 创建桌面配置与同步备份时实际执行的数量和字节数限制。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EffectiveLimits {
    pub max_desktop_configs: i32,
    pub max_sync_backups: i32,
    pub max_sync_bytes: i64,
    pub extra: Value,
}
/// 对匹配的角色上限逐项取最大值，再依次回退到全局值与默认值。
pub(crate) async fn effective(
    db: &mut sqlx::PgConnection,
    user: Option<Uuid>,
) -> Result<EffectiveLimits, AppError> {
    use sea_orm::sea_query::{Alias, Asterisk, CommonTableExpression, Func, Order, WithClause};
    use sn_db::entities::{roles, user_roles};
    use user_config_limits::Column as Limit;
    let global = Alias::new("global_limits");
    let matched = Alias::new("role_limits");
    let limits = user_config_limits::Entity;
    let defaults = Query::select()
        .column(Asterisk)
        .from(limits)
        .and_where(Expr::col(Limit::RoleId).is_null())
        .and_where(Expr::col(Limit::DeletedAt).is_null())
        .to_owned();
    let by_role = Query::select()
        .column((limits, Asterisk))
        .from(limits)
        .inner_join(
            user_roles::Entity,
            Expr::col((limits, Limit::RoleId))
                .equals((user_roles::Entity, user_roles::Column::RoleId)),
        )
        .inner_join(
            roles::Entity,
            Expr::col((roles::Entity, roles::Column::Id))
                .equals((user_roles::Entity, user_roles::Column::RoleId)),
        )
        .and_where(Expr::col(user_roles::Column::UserId).eq(user))
        .and_where(Expr::col((roles::Entity, roles::Column::DeletedAt)).is_null())
        .and_where(Expr::col((limits, Limit::DeletedAt)).is_null())
        .to_owned();
    let mut scope = WithClause::new();
    for (name, query) in [(global.clone(), defaults), (matched.clone(), by_role)] {
        scope.cte(
            CommonTableExpression::new()
                .table_name(name)
                .query(query)
                .to_owned(),
        );
    }
    // 各数值上限独立取最大值，扩展配置沿用角色 ID 最小的一条。全部读取在同一快照内完成。
    let default_value = |column| {
        pg::subquery(
            Query::select()
                .column(column)
                .from(global.clone())
                .to_owned(),
        )
    };
    let extra = Query::select()
        .column(Limit::Extra)
        .from(matched.clone())
        .order_by(Limit::RoleId, Order::Asc)
        .limit(1)
        .to_owned();
    let mut query = Query::select();
    query.with_cte(scope).from(matched);
    for (column, fallback) in [
        (Limit::MaxDesktopConfigs, Expr::value(5)),
        (Limit::MaxSyncBackups, Expr::value(10)),
        (Limit::MaxSyncBytes, Expr::value(5_242_880_i64)),
    ] {
        query.expr_as(
            Func::coalesce([Expr::col(column).max(), default_value(column), fallback]),
            column,
        );
    }
    query.expr_as(
        Func::coalesce([
            pg::subquery(extra),
            default_value(Limit::Extra),
            pg::literal("{}"),
        ]),
        Limit::Extra,
    );
    Ok(pg::build(&query).one(db).await?)
}
/// 按先配额后用户的顺序取锁，使并发备份和布局创建能一致地检查配额。
pub(crate) async fn user_tx(state: &AppState, user: Uuid) -> Result<Tx<'_>, AppError> {
    let mut tx = state.db.pool.begin().await?;
    // 共享配额锁与配置更新的排他锁使用同一键，再按用户串行校验与写入。
    sqlx::query(
        "SELECT pg_advisory_xact_lock_shared(hashtextextended('user_config_limits',5152004))",
    )
    .execute(&mut *tx)
    .await?;
    store::lock(&mut tx, &format!("desktop-user/{user}")).await?;
    Ok(tx)
}
/// 返回调用者的有效上限，匿名访问使用全局设置。
#[utoipa::path(
    get, path = "/tabs/desktop/user-limit/public", tag = "desktop_limits", operation_id = "desktop_limits_public",
    responses((status = 200, body = EffectiveLimits))
)]
async fn public(
    State(state): State<AppState>,
    auth: crate::extractors::OptionalAuthUser,
) -> Api<EffectiveLimits> {
    Ok(Json(
        effective(
            &mut *state.db.pool.acquire().await?,
            auth.0.map(|u| u.0.sub),
        )
        .await?,
    ))
}
/// 列出已配置的全局和角色级别的用户限制。
#[utoipa::path(
    get, path = "/tabs/desktop/user-limit", tag = "desktop_limits", operation_id = "desktop_limits_list",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<ConfigLimit>)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_limits","name":"查询用户限制","legacy":"desktop.limit.manage"})))
)]
async fn list(State(state): State<AppState>, _grants: UserPermissions) -> Api<Vec<ConfigLimit>> {
    store::all(&state, Condition::all()).await
}
/// 在配额写锁内按角色或全局范围新增或更新限制。
async fn upsert(state: &AppState, input: ConfigLimitInput) -> Api<ConfigLimit> {
    let mut tx = store::locked(state, "user_config_limits").await?;
    let role = input.role_id.flatten();
    let id = pg::build(
        Query::select()
            .column(user_config_limits::Column::Id)
            .from(user_config_limits::Entity)
            .and_where(pg::null_safe_eq(
                Expr::col(user_config_limits::Column::RoleId),
                Expr::value(role),
            ))
            .and_where(Expr::col(user_config_limits::Column::DeletedAt).is_null()),
    )
    .optional_scalar(&mut *tx)
    .await?;
    let row = store::save(&mut tx, id, store::fields(input)?, None).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 保存指定范围的用户限制。相同范围复用已有记录。
#[utoipa::path(
    post, path = "/tabs/desktop/user-limit", tag = "desktop_limits", operation_id = "desktop_limits_create",
    request_body = ConfigLimitInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ConfigLimit)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_limits","name":"新增用户限制","legacy":"desktop.limit.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ConfigLimitInput>,
) -> Api<ConfigLimit> {
    upsert(&state, input).await
}
/// 更新指定角色或全局的用户限制，沿用创建入口的校验。
#[utoipa::path(
    put, path = "/tabs/desktop/user-limit", tag = "desktop_limits", operation_id = "desktop_limits_update",
    request_body = ConfigLimitInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = ConfigLimit)),
    extensions(("x-rbac" = json!({"group":"tabs.desktop_limits","name":"修改用户限制","legacy":"desktop.limit.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ConfigLimitInput>,
) -> Api<ConfigLimit> {
    upsert(&state, input).await
}

/// 挂载 `/tabs/desktop/user-limit` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(public))
        .routes(routes!(list))
        .routes(routes!(create))
        .routes(routes!(update))
}
