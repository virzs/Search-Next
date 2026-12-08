//! 处理注册、验证码和登录。账号及角色写入 PostgreSQL，令牌签发和撤销由会话模块与 Redis 协作完成。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, ExprTrait, Func, Query};
use sn_db::entities::users::Column as UserColumn;
use sn_db::entities::{user_roles, users as users_table};

pub mod session;
pub(crate) mod state;
mod throttle;
use super::{
    Api, bad, setup,
    system::{
        email,
        legal::{self, ConsentItem},
        project::{self, Project},
    },
    users::{self, NewAccount, User},
};
use crate::{
    AppState,
    extractors::{AuthUser, UserPermissions, ValidatedJson},
};
use axum::{Json, extract::State, http::StatusCode};
use rand::{Rng, rngs::OsRng};
use serde::Deserialize;
use serde_json::{Value, json};
use session::{Refresh, Tokens};
use sn_core::{
    error::AppError,
    new_id,
    security::{hash_password, verify_password},
};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use validator::Validate;

/// 依据项目配置向验证服务核对人机验证凭据，未启用时跳过。
async fn turnstile(state: &AppState, p: &Project, token: Option<&str>) -> Result<(), AppError> {
    if !p.turnstile_config.enabled {
        return Ok(());
    }
    let token = token
        .filter(|t| !t.is_empty() && t.len() <= 2048)
        .ok_or_else(|| bad("请完成人机验证"))?;
    let response = state
        .http
        .post("https://challenges.cloudflare.com/turnstile/v0/siteverify")
        .json(&json!({"secret":p.turnstile_config.secret_key,"response":token}))
        .send()
        .await
        .map_err(|_| AppError::Unavailable("人机验证服务连接失败".into()))?;
    let data: Value = response
        .json()
        .await
        .map_err(|_| AppError::Unavailable("人机验证服务返回无效响应".into()))?;
    if data["success"] != true {
        return Err(bad("人机验证失败"));
    }
    Ok(())
}
/// 申请注册验证码的邮箱地址。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Captcha {
    #[validate(email, length(max = 254))]
    email: String,
    turnstile_token: Option<String>,
}
/// 为邮箱生成限时验证码并设置冷却时间，根据邮件配置选择投递方式。
#[utoipa::path(
    post,
    path = "/auth/register/captcha",
    tag = "auth",
    operation_id = "auth_captcha",
    request_body = Captcha,
    responses((status = 204, description = "完成"))
)]
async fn captcha(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Captcha>,
) -> Result<StatusCode, AppError> {
    let p = project::current(&state).await?;
    if !p.register_config.allow_register {
        return Err(AppError::Forbidden);
    }
    turnstile(&state, &p, input.turnstile_token.as_deref()).await?;
    let addr = input.email.to_lowercase();
    let key = format!("auth:captcha:{addr}");
    let cool = format!("auth:captcha-cooldown:{addr}");
    let code = format!("{:06}", OsRng.gen_range(0..1_000_000));
    let ok:i32=state.cache.eval("if not redis.call('SET',KEYS[2],1,'EX',60,'NX') then return 0 end; redis.call('SET',KEYS[1],ARGV[1],'EX',300); return 1",&[&key,&cool],&[&code]).await?;
    if ok == 0 {
        return Err(AppError::TooManyRequests);
    }
    if state.config.smtp_host.is_none() && state.config.env == "development" {
        tracing::info!(email=%addr,captcha=%code,"development registration code");
    } else if let Err(e) = email::deliver(
        &state,
        &addr,
        "Search Next 注册验证码",
        &format!("您的验证码为 {code}，5 分钟内有效。"),
    )
    .await
    {
        state.cache.eval::<i32>("if redis.call('GET',KEYS[1])==ARGV[1] then return redis.call('DEL',KEYS[1],KEYS[2]) end; return 0",&[&key,&cool],&[&code]).await?;
        return Err(e);
    }
    Ok(StatusCode::NO_CONTENT)
}
/// 注册资料及可选验证码、邀请码和法务确认，由项目策略决定哪些必填。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Registration {
    #[serde(flatten)]
    #[validate(nested)]
    account: NewAccount,
    #[serde(alias = "emailCaptcha")]
    captcha: Option<String>,
    invitation_code: Option<String>,
    turnstile_token: Option<String>,
    #[serde(default)]
    legal_confirmations: Vec<ConsentItem>,
    locale: Option<String>,
}
/// 校验项目注册策略，在同一事务内建立账号、绑定角色并处理邀请及协议确认。
#[utoipa::path(
    post,
    path = "/auth/register",
    tag = "auth",
    operation_id = "auth_register",
    request_body = Registration,
    responses((status = 200, body = User))
)]
async fn register(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Registration>,
) -> Api<User> {
    input.account.check()?;
    if !setup::initialized(&state.db.pool).await? {
        return Err(AppError::PreconditionRequired("请先初始化系统".into()));
    }
    let p = project::current(&state).await?;
    let policy = &p.register_config;
    if !policy.allow_register {
        return Err(AppError::Forbidden);
    }
    turnstile(&state, &p, input.turnstile_token.as_deref()).await?;
    if policy.force_invitation_code && input.invitation_code.as_deref().unwrap_or("").is_empty() {
        return Err(bad("请提供邀请码"));
    }
    let addr = input.account.email.to_lowercase();
    let captcha_key = format!("auth:captcha:{addr}");
    if policy.force_email_captcha
        && (input.captcha.is_none() || state.cache.get(&captcha_key).await? != input.captcha)
    {
        return Err(bad("验证码错误或已过期"));
    }
    let hash = hash_password(&input.account.password).await?;
    let mut tx = state.db.pool.begin().await?;
    let id = new_id();
    let user = pg::build(
        pg::insert(
            users_table::Entity,
            [
                (UserColumn::Id, Expr::value(id)),
                (UserColumn::Username, Expr::value(input.account.username)),
                (UserColumn::Email, Expr::value(addr)),
                (UserColumn::PasswordHash, Expr::value(hash)),
            ],
        )
        .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    let role = users::admin::default_role(&mut tx).await?;
    pg::build(&pg::insert(
        user_roles::Entity,
        [
            (user_roles::Column::UserId, Expr::value(id)),
            (user_roles::Column::RoleId, Expr::value(role)),
        ],
    ))
    .execute(&mut *tx)
    .await?;
    if let Some(code) = input.invitation_code {
        users::invitations::redeem(&mut tx, &code, id).await?;
    }
    legal::confirm_items(
        &mut tx,
        id,
        &input.legal_confirmations,
        input.locale.as_deref().unwrap_or("zh-CN"),
        "register",
    )
    .await?;
    if policy.force_email_captcha {
        let used:i32=state.cache.eval("if redis.call('GET',KEYS[1])==ARGV[1] then return redis.call('DEL',KEYS[1]) end; return 0",&[&captcha_key],&[input.captcha.as_deref().unwrap_or("")]).await?;
        if used == 0 {
            return Err(bad("验证码错误或已过期"));
        }
    }
    tx.commit().await?;
    crate::modules::auth::state::published(&state, &[id], false).await;
    Ok(Json(user))
}
/// 接受邮箱或用户名的登录凭据，可附带站点启用的人机验证令牌。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Login {
    #[serde(alias = "email", alias = "username")]
    #[validate(length(min = 1, max = 254))]
    identifier: String,
    #[validate(length(min = 1, max = 256))]
    password: String,
    turnstile_token: Option<String>,
}
/// 验证账号状态和密码，必要时升级哈希。管理端登录额外校验后台访问资格。
async fn sign_in(
    state: &AppState,
    input: Login,
    admin: bool,
    ip: Option<std::net::IpAddr>,
) -> Api<Tokens> {
    let attempts = throttle::Attempts::new(&input.identifier, ip);
    attempts.check(state, false).await?;
    let outcome = verify_login(state, input, admin).await;
    match &outcome {
        Err(AppError::Unauthorized) => attempts.check(state, true).await?,
        Ok(_) => attempts.success(state).await?,
        _ => {}
    }
    outcome
}
/// 只在速率与失败次数检查通过后验证账号密码和后台登录资格。
async fn verify_login(state: &AppState, input: Login, admin: bool) -> Api<Tokens> {
    let p = project::current(state).await?;
    turnstile(state, &p, input.turnstile_token.as_deref()).await?;
    let credential: Option<(uuid::Uuid, Option<String>, i32)> = pg::build(
        Query::select()
            .columns([
                UserColumn::Id,
                UserColumn::PasswordHash,
                UserColumn::SessionVersion,
            ])
            .from(users_table::Entity)
            .and_where(
                Expr::col(UserColumn::Email)
                    .eq(Func::lower(Expr::value(input.identifier.trim())))
                    .or(Func::lower(Expr::col(UserColumn::Username))
                        .eq(Func::lower(Expr::value(input.identifier.trim())))),
            )
            .and_where(Expr::col(UserColumn::DeletedAt).is_null())
            .and_where(Expr::col(UserColumn::Status).eq(1))
            .and_where(Expr::col(UserColumn::Enabled).eq(true)),
    )
    .optional(&state.db.pool)
    .await?;
    // 无密码、停用和不存在的账号也执行同成本的 Argon2id 校验，统一错误和主要计算耗时。
    let Some((id, Some(stored), sv)) = credential else {
        const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c25fZmFpbGVkX2xvZ2luIQ$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        verify_password(&input.password, DUMMY_HASH).await?;
        return Err(AppError::Unauthorized);
    };
    let result = verify_password(&input.password, &stored).await?;
    if !result.valid {
        return Err(AppError::Unauthorized);
    }
    let user = users::get(state, id).await?;
    if admin && user.user_type != 0 {
        let g = UserPermissions::for_user(state, id).await?;
        if !p.admin_access.allows(user.user_type, &g) {
            return Err(AppError::Forbidden);
        }
    }
    // 迁移密码哈希时还要匹配原哈希，以免覆盖并发改密产生的新记录。
    if result.needs_rehash {
        let hash = hash_password(&input.password).await?;
        pg::build(
            Query::update()
                .table(users_table::Entity)
                .value(UserColumn::PasswordHash, Expr::value(hash))
                .and_where(Expr::col(UserColumn::Id).eq(id))
                .and_where(Expr::col(UserColumn::PasswordHash).eq(stored))
                .and_where(Expr::col(UserColumn::SessionVersion).eq(sv)),
        )
        .execute(&state.db.pool)
        .await?;
    }
    session::validate_version(state, id, sv).await?;
    Ok(Json(session::issue(state, user, sv, None).await?))
}
/// 验证站点用户凭据并签发访问令牌和可轮换的刷新凭据。
#[utoipa::path(
    post,
    path = "/auth/login",
    tag = "auth",
    operation_id = "auth_login",
    request_body = Login,
    responses((status = 200, body = Tokens))
)]
async fn login(
    State(state): State<AppState>,
    peer: Option<axum::Extension<crate::middleware::ClientIp>>,
    ValidatedJson(input): ValidatedJson<Login>,
) -> Api<Tokens> {
    sign_in(&state, input, false, peer.map(|ip| ip.0.0)).await
}
/// 在密码验证之外检查管理员身份或后台登录角色，然后建立会话。
#[utoipa::path(
    post,
    path = "/auth/admin/login",
    tag = "auth",
    operation_id = "auth_admin_login",
    request_body = Login,
    responses((status = 200, body = Tokens))
)]
async fn admin_login(
    State(state): State<AppState>,
    peer: Option<axum::Extension<crate::middleware::ClientIp>>,
    ValidatedJson(input): ValidatedJson<Login>,
) -> Api<Tokens> {
    sign_in(&state, input, true, peer.map(|ip| ip.0.0)).await
}
/// 用一次有效的刷新凭据换取新的令牌对，重复使用旧凭据会失败。
#[utoipa::path(
    post,
    path = "/auth/refresh-token",
    tag = "auth",
    operation_id = "auth_refresh",
    request_body = Refresh,
    responses((status = 200, body = Tokens))
)]
async fn refresh(
    State(state): State<AppState>,
    ValidatedJson(input): ValidatedJson<Refresh>,
) -> Api<Tokens> {
    Ok(Json(session::rotate(&state, &input.refresh_token).await?))
}
/// 撤销提交的刷新凭据，同时将本次访问令牌加入限时黑名单。
#[utoipa::path(
    post,
    path = "/auth/logout",
    tag = "auth",
    operation_id = "auth_logout",
    request_body = Refresh,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-access" = json!("self-service")))
)]
async fn logout(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ValidatedJson(input): ValidatedJson<Refresh>,
) -> Result<StatusCode, AppError> {
    session::logout(&state, &claims, &input.refresh_token).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载注册、登录、令牌刷新与登出接口，账号资料查询由用户模块提供。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(captcha))
        .routes(routes!(register))
        .routes(routes!(login))
        .routes(routes!(admin_login))
        .routes(routes!(refresh))
        .routes(routes!(logout))
}
