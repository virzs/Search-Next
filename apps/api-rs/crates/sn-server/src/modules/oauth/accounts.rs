//! 将上游稳定标识映射到本地账户。绑定和解绑均锁定账户行，避免并发移除全部登录方式。
use super::{
    db,
    flow::{Context, Flight, Intent, Mode, Ticket},
    upstream::Profile,
};
use crate::{
    AppState,
    extractors::{ApiPath, AuthUser, UserPermissions},
    modules::{
        Api,
        auth::session,
        bad,
        system::project::{AdminAccess, RegisterConfig},
        users::User,
    },
};
use axum::{Json, extract::State, http::StatusCode};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, QuerySelect, Set, SqlErr,
    sea_query::{Expr, Func},
};
use serde::Serialize;
use sn_core::{error::AppError, new_id};
use sn_db::{
    entities::{oauth_providers, projects, roles, user_oauth_identities, user_roles, users},
    orm::SoftDeleteEntity,
};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

const EMAIL_CONFLICT: &str = "该邮箱已有账号，请先用原账号登录后在个人中心绑定该第三方账号";
/// 数据库索引按提供商编码的小写形式比较，外部 subject 保持原样。
fn code_filter(code: &str) -> sea_orm::sea_query::SimpleExpr {
    Expr::expr(Func::lower(Expr::col((
        user_oauth_identities::Entity,
        user_oauth_identities::Column::ProviderCode,
    ))))
    .eq(code.to_ascii_lowercase())
}
/// 检查本地账号仍然存在、启用且已激活。
fn usable(user: &users::Model) -> Result<(), AppError> {
    if user.enabled && user.status == 1 && user.deleted_at.is_none() {
        Ok(())
    } else {
        Err(AppError::Unauthorized)
    }
}
/// 锁住活跃用户，绑定与解绑用同一行锁协调登录方式的变更。
async fn user_lock<C: ConnectionTrait>(tx: &C, id: Uuid) -> Result<users::Model, AppError> {
    let user = users::Entity::active()
        .filter(users::Column::Id.eq(id))
        .lock_exclusive()
        .one(tx)
        .await
        .map_err(db)?
        .ok_or(AppError::Unauthorized)?;
    usable(&user)?;
    Ok(user)
}
/// 只返回会话层已有的公开用户字段。
fn public_user(m: users::Model) -> User {
    User {
        id: m.id,
        username: m.username,
        email: m.email,
        nickname: m.nickname,
        avatar_url: m.avatar_url,
        status: m.status,
        user_type: m.user_type,
        enabled: m.enabled,
        integral: m.integral,
        avatar_resource_id: m.avatar_resource_id,
        created_at: m.created_at.to_utc(),
        updated_at: m.updated_at.to_utc(),
    }
}
/// 在已有事务内检查邮箱碰撞和注册策略，再同时写入无密码用户与默认角色。
async fn register<C: ConnectionTrait>(
    tx: &C,
    provider: &oauth_providers::Model,
    profile: &Profile,
) -> Result<users::Model, AppError> {
    if let Some(email) = &profile.email
        && users::Entity::active()
            .filter(users::Column::Email.eq(email))
            .one(tx)
            .await
            .map_err(db)?
            .is_some()
    {
        return Err(AppError::Conflict(EMAIL_CONFLICT.into()));
    }
    let project = projects::Entity::active()
        .one(tx)
        .await
        .map_err(db)?
        .ok_or(AppError::Internal)?;
    let policy: RegisterConfig =
        serde_json::from_value(project.register_config).map_err(|_| AppError::Internal)?;
    if !provider.auto_register || !policy.allow_register {
        return Err(bad("该提供商未开放自动注册，请先登录已有账号并绑定"));
    }
    let id = new_id();
    // 未验证的邮箱仅保留在外部资料中，不能占用本地邮箱或作为所有权证明。
    let email = profile
        .email
        .as_ref()
        .filter(|_| profile.verified)
        .cloned()
        .unwrap_or_else(|| format!("oauth-{}@users.invalid", id.simple()));
    let stem: String = profile
        .username
        .as_deref()
        .unwrap_or("oauth")
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .take(24)
        .collect();
    let name = format!(
        "{}-{}",
        if stem.is_empty() { "oauth" } else { &stem },
        id.simple()
    );
    let user = users::ActiveModel {
        id: Set(id),
        username: Set(name),
        email: Set(email),
        nickname: Set(profile
            .username
            .as_deref()
            .map(|v| v.chars().take(100).collect())),
        avatar_url: Set(profile.avatar.clone()),
        password_hash: Set(None),
        ..Default::default()
    }
    .insert(tx)
    .await
    .map_err(|e| {
        if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) {
            AppError::Conflict(EMAIL_CONFLICT.into())
        } else {
            db(e)
        }
    })?;
    let role = roles::Entity::active()
        .filter(roles::Column::Code.eq("user"))
        .lock_shared()
        .one(tx)
        .await
        .map_err(db)?
        .ok_or(AppError::Internal)?;
    user_roles::ActiveModel {
        user_id: Set(id),
        role_id: Set(role.id),
    }
    .insert(tx)
    .await
    .map_err(db)?;
    Ok(user)
}
/// 回调时再次核对提供商版本和发起绑定的会话。所有账号、角色及绑定变更共同提交。
pub(super) async fn finish(
    app: &AppState,
    flight: &Flight,
    profile: Profile,
) -> Result<Option<Ticket>, AppError> {
    if let Intent::Bind {
        bind_user_id,
        bind_session_version,
        bind_jti,
        bind_exp,
    } = flight.intent
    {
        if bind_exp <= chrono::Utc::now().timestamp() as u64 {
            return Err(AppError::Unauthorized);
        }
        session::authenticate_parts(app, bind_user_id, bind_session_version, bind_jti).await?;
    }
    let tx = app.db.begin_orm_tx().await.map_err(db)?;
    let provider = oauth_providers::Entity::active()
        .filter(oauth_providers::Column::Id.eq(flight.provider_id))
        .filter(oauth_providers::Column::Enabled.eq(true))
        .lock_exclusive()
        .one(&tx)
        .await
        .map_err(db)?
        .ok_or(AppError::Forbidden)?;
    if provider.updated_at.timestamp_micros() != flight.revision {
        return Err(bad("提供商设置已更改，请重新授权"));
    }
    let by_subject = || {
        user_oauth_identities::Entity::active()
            .filter(code_filter(&provider.code))
            .filter(user_oauth_identities::Column::ProviderSubject.eq(&profile.subject))
    };
    let existing = by_subject().one(&tx).await.map_err(db)?;
    if existing
        .as_ref()
        .is_some_and(|m| m.provider_id != Some(provider.id))
    {
        return Err(AppError::Conflict(
            "该身份属于旧提供商配置，请从原账号重新绑定".into(),
        ));
    }
    let created = existing.is_none() && matches!(flight.intent, Intent::Login);
    let user = if let Intent::Bind {
        bind_user_id,
        bind_session_version,
        ..
    } = flight.intent
    {
        let user = user_lock(&tx, bind_user_id).await?;
        if bind_session_version != user.session_version {
            return Err(AppError::Unauthorized);
        }
        if existing.as_ref().is_some_and(|i| i.user_id != user.id) {
            return Err(AppError::Conflict("该第三方身份已绑定其他账号".into()));
        }
        user
    } else if let Some(binding) = &existing {
        user_lock(&tx, binding.user_id).await?
    } else {
        register(&tx, &provider, &profile).await?
    };
    let mut row = if let Some(binding) = existing {
        // 用户锁等待期间可能已经解绑，重新按活跃记录查找，避免用过期身份登录。
        by_subject()
            .filter(user_oauth_identities::Column::Id.eq(binding.id))
            .lock_exclusive()
            .one(&tx)
            .await
            .map_err(db)?
            .ok_or(AppError::Unauthorized)?
            .into_active_model()
    } else {
        if user_oauth_identities::Entity::active()
            .filter(user_oauth_identities::Column::UserId.eq(user.id))
            .filter(code_filter(&provider.code))
            .one(&tx)
            .await
            .map_err(db)?
            .is_some()
        {
            return Err(AppError::Conflict("该账号已绑定此提供商的另一身份".into()));
        }
        user_oauth_identities::ActiveModel {
            user_id: Set(user.id),
            provider_id: Set(Some(provider.id)),
            provider_code: Set(provider.code.clone()),
            provider_subject: Set(profile.subject.clone()),
            ..Default::default()
        }
    };
    row.raw_profile = Set(serde_json::Value::Object(profile.raw));
    row.provider_email = Set(profile.email);
    row.provider_username = Set(profile.username);
    row.avatar_url = Set(profile.avatar);
    if matches!(flight.intent, Intent::Login) {
        row.last_login_at = Set(Some(chrono::Utc::now().fixed_offset()))
    }
    let binding = if row.id.is_not_set() {
        row.id = Set(new_id());
        row.insert(&tx).await
    } else {
        row.update(&tx).await
    }
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    if created {
        crate::modules::auth::state::published(app, &[user.id], false).await;
    }
    if matches!(flight.intent, Intent::Bind { .. }) {
        return Ok(None);
    }
    Ok(Some(Ticket {
        mode: Mode::Login,
        user_id: user.id,
        session_version: user.session_version,
        provider_code: provider.code,
        provider_id: provider.id,
        identity_id: binding.id,
        context: flight.context,
    }))
}

/// 票据兑换时重查账号、绑定和后台登录资格，签发沿用已有的刷新令牌轮换机制。
pub(super) async fn issue(app: &AppState, t: Ticket, requested: Context) -> Api<session::Tokens> {
    let orm = app.db.orm();
    if t.mode != Mode::Login
        || oauth_providers::Entity::active()
            .filter(oauth_providers::Column::Id.eq(t.provider_id))
            .filter(oauth_providers::Column::Code.eq(&t.provider_code))
            .filter(oauth_providers::Column::Enabled.eq(true))
            .one(orm)
            .await
            .map_err(db)?
            .is_none()
    {
        return Err(AppError::Unauthorized);
    }
    user_oauth_identities::Entity::active()
        .filter(user_oauth_identities::Column::Id.eq(t.identity_id))
        .filter(user_oauth_identities::Column::UserId.eq(t.user_id))
        .filter(user_oauth_identities::Column::ProviderId.eq(t.provider_id))
        .one(orm)
        .await
        .map_err(db)?
        .ok_or(AppError::Unauthorized)?;
    let user = users::Entity::find_by_id(t.user_id)
        .one(orm)
        .await
        .map_err(db)?
        .ok_or(AppError::Unauthorized)?;
    usable(&user)?;
    if user.session_version != t.session_version {
        return Err(AppError::Unauthorized);
    }
    if t.context == Context::Admin || requested == Context::Admin {
        let provider = projects::Entity::active()
            .one(orm)
            .await
            .map_err(db)?
            .ok_or(AppError::Internal)?;
        let access: AdminAccess =
            serde_json::from_value(provider.admin_access).map_err(|_| AppError::Internal)?;
        if !access.allows(
            user.user_type,
            &UserPermissions::for_user(app, user.id).await?,
        ) {
            return Err(AppError::Forbidden);
        }
    }
    let sv = user.session_version;
    Ok(Json(
        session::issue(app, public_user(user), sv, None).await?,
    ))
}

/// 只向本人展示外部身份的基本信息，不发送原始资料和外部凭据。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = OauthIdentityView)]
struct IdentityView {
    id: Uuid,
    provider_code: String,
    provider_display_name: String,
    provider_username: Option<String>,
    provider_email: Option<String>,
    avatar_url: Option<String>,
    last_login_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    created_at: chrono::DateTime<chrono::FixedOffset>,
}
/// 本人绑定列表与本地密码状态，供个人中心展示可用登录方式。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = OauthIdentities)]
struct MyIdentities {
    has_password: bool,
    identities: Vec<IdentityView>,
}
/// 查看当前账号的第三方身份及密码状态，需要有效的本站访问令牌。
#[utoipa::path(get,path="/users/me/oauth-identities",tag="oauth",operation_id="oauth_identities_list",security(("bearerAuth"=[])),responses((status=200,body=MyIdentities)),
    extensions(("x-access" = json!("self-service")))
)]
async fn list(State(app): State<AppState>, AuthUser(c): AuthUser) -> Api<MyIdentities> {
    let orm = app.db.orm();
    let user = users::Entity::find_by_id(c.sub)
        .one(orm)
        .await
        .map_err(db)?
        .ok_or(AppError::Unauthorized)?;
    let rows = user_oauth_identities::Entity::active()
        .filter(user_oauth_identities::Column::UserId.eq(c.sub))
        .find_also_related(oauth_providers::Entity)
        .order_by_asc(user_oauth_identities::Column::CreatedAt)
        .all(orm)
        .await
        .map_err(db)?;
    Ok(Json(MyIdentities {
        has_password: user.password_hash.is_some(),
        identities: rows
            .into_iter()
            .map(|(r, provider)| IdentityView {
                id: r.id,
                provider_display_name: provider
                    .map_or_else(|| r.provider_code.clone(), |provider| provider.display_name),
                provider_code: r.provider_code,
                provider_username: r.provider_username,
                provider_email: r.provider_email,
                avatar_url: r.avatar_url,
                last_login_at: r.last_login_at,
                created_at: r.created_at,
            })
            .collect(),
    }))
}
/// 软删除本人的指定绑定，移除后仍须有密码或其他启用中的提供商。
#[utoipa::path(delete,path="/users/me/oauth-identities/{providerCode}",tag="oauth",operation_id="oauth_identities_unlink",params(("providerCode"=String,Path)),security(("bearerAuth"=[])),responses((status=204,description="已解绑"),(status=400,description="须保留一种登录方式")),
    extensions(("x-access" = json!("self-service")))
)]
async fn unlink(
    State(app): State<AppState>,
    AuthUser(c): AuthUser,
    ApiPath(code): ApiPath<String>,
) -> Result<StatusCode, AppError> {
    let tx = app.db.begin_orm_tx().await.map_err(db)?;
    let user = user_lock(&tx, c.sub).await?;
    if user.session_version != c.session_version {
        return Err(AppError::Unauthorized);
    }
    let rows = user_oauth_identities::Entity::active()
        .filter(user_oauth_identities::Column::UserId.eq(c.sub))
        .find_also_related(oauth_providers::Entity)
        .all(&tx)
        .await
        .map_err(db)?;
    let row = rows
        .iter()
        .find(|(i, _)| i.provider_code.eq_ignore_ascii_case(&code))
        .ok_or(AppError::NotFound)?;
    if user.password_hash.is_none()
        && !rows.iter().any(|(i, provider)| {
            i.id != row.0.id
                && provider
                    .as_ref()
                    .is_some_and(|provider| provider.enabled && provider.deleted_at.is_none())
        })
    {
        return Err(bad(
            "这是账号唯一可用的登录方式，请先设置密码或绑定其他提供商",
        ));
    }
    let mut a = row.0.clone().into_active_model();
    a.deleted_at = Set(Some(chrono::Utc::now().fixed_offset()));
    a.update(&tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(StatusCode::NO_CONTENT)
}
/// 注册当前用户的绑定查询与解除接口。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(unlink))
}
