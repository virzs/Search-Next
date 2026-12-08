//! 浏览器发起授权后，以短期 HttpOnly Cookie 关联本次回调。正式令牌只由一次性票据交换返回。
use super::{accounts, enabled, upstream};
use crate::{
    AppState,
    extractors::{ApiPath, ApiQuery, AuthUser, OptionalAuthUser, ValidatedJson},
    modules::{
        auth::session::{Tokens, random_secret},
        bad,
    },
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use oauth2::PkceCodeChallenge;
use reqwest::Url;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use sn_core::{error::AppError, security::AccessClaims};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 登录用途随授权请求和票据传递，后台用途在票据兑换时检查。
#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = OauthLoginContext)]
pub(super) enum Context {
    #[default]
    User,
    Admin,
}
/// 授权请求的用途，绑定模式需要有效的本站会话。
#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = OauthMode)]
pub(super) enum Mode {
    #[default]
    Login,
    Bind,
}
/// 返回 302 或向 SPA 提供 JSON 格式的授权地址。
#[derive(Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = OauthResponseFormat)]
enum Format {
    #[default]
    Redirect,
    Json,
}
/// 授权入口的返回地址、响应格式和登录用途。
#[derive(Default, Deserialize, IntoParams)]
#[serde(default, rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
struct Start {
    #[param(inline, required = false)]
    mode: Mode,
    #[param(inline, required = false)]
    format: Format,
    #[param(inline, required = false)]
    context: Context,
    redirect_to: Option<String>,
}
/// 登录用户发起绑定时可指定前端返回地址。
#[derive(Default, Deserialize, Validate, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = OauthBindStart)]
struct Bind {
    redirect_to: Option<String>,
}
/// 授权地址和防伪状态值，供浏览器发起跳转及核对返回结果。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = OauthAuthorization)]
struct Authorization {
    authorize_url: String,
    state: String,
}

/// 绑定意图保存原会话的最小快照。浏览器地址中不携带 Bearer 凭据。
#[derive(Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(super) enum Intent {
    Login,
    Bind {
        bind_user_id: Uuid,
        bind_session_version: i32,
        bind_jti: Uuid,
        bind_exp: u64,
    },
}

/// Redis 中保存实际回调地址、提供商版本和浏览器证明摘要。绑定时还保留发起请求的会话声明。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Flight {
    pub provider_id: Uuid,
    pub provider_code: String,
    pub revision: i64,
    pub callback: String,
    #[serde(rename = "pkceVerifier")]
    pub verifier: Option<String>,
    pub nonce: Option<String>,
    #[serde(flatten)]
    pub intent: Intent,
    pub context: Context,
    #[serde(rename = "redirectTo")]
    redirect: String,
    browser: String,
}
/// 票据只用于登录，包含签发时的账户与绑定版本信息，兑换请求不能降低后台权限要求。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Ticket {
    pub mode: Mode,
    pub user_id: Uuid,
    pub session_version: i32,
    pub identity_id: Uuid,
    pub provider_code: String,
    pub provider_id: Uuid,
    pub context: Context,
}

/// 将返回路径解析为绝对 URL，核对精确来源并排除会混淆回调处理的保留参数。
fn front(app: &AppState, headers: &HeaderMap, redirect: Option<&str>) -> Result<Url, AppError> {
    let allowed = &app.config.oauth_allowed_redirect_origins;
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin.is_some_and(|v| !allowed.iter().any(|x| x == v)) {
        return Err(bad("请求来源不在 OAuth 白名单中"));
    }
    let base = origin
        .or_else(|| allowed.first().map(String::as_str))
        .ok_or_else(|| bad("请配置 OAuth 前端来源"))?;
    let v = redirect.unwrap_or("/auth/oauth/callback");
    if v.is_empty()
        || v.len() > 2048
        || v.starts_with("//")
        || v.contains('\\')
        || v.trim() != v
        || v.chars().any(char::is_control)
    {
        return Err(bad("返回地址无效"));
    }
    // 以可信来源为基准解析相对路径，再按规范化 origin 比较；Location 总是输出绝对 URL。
    let u = Url::parse(base)
        .and_then(|root| root.join(v))
        .map_err(|_| bad("返回地址无效"))?;
    if !matches!(u.scheme(), "http" | "https")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || !allowed.contains(&u.origin().ascii_serialization())
    {
        return Err(bad("返回地址不在 OAuth 白名单中"));
    }
    if u.query_pairs().any(|(k, _)| {
        matches!(
            k.as_ref(),
            "state" | "ticket" | "bound" | "provider" | "error" | "accessToken" | "refreshToken"
        )
    }) {
        return Err(bad("返回地址包含保留参数"));
    }
    Ok(u)
}
/// 以服务端基址生成提供商登记的回调地址，保留部署前缀。
fn callback_url(app: &AppState, front: &Url, code: &str) -> Result<String, AppError> {
    let base = if let Some(config) = &app.config.oauth_callback_base_url {
        config.to_string()
    } else if app.config.env == "development" {
        let host = match front.host_str() {
            Some("localhost") => "localhost",
            Some("[::1]") => "[::1]",
            _ => "127.0.0.1",
        };
        format!("http://{host}:{}", app.config.port)
    } else {
        return Err(bad("请配置对外 OAuth 回调基址"));
    };
    if app.config.env == "production" && !base.starts_with("https://") {
        return Err(bad("生产回调必须使用 HTTPS"));
    }
    Ok(format!(
        "{}/auth/oauth/{code}/callback",
        base.trim_end_matches('/')
    ))
}
/// 每次授权使用独立 Cookie，HTTPS 下用浏览器强制的主机前缀限制作用域。
fn cookie_name(state: &str, secure: bool) -> String {
    format!("{}sn_oauth_{state}", if secure { "__Host-" } else { "" })
}
/// 签发或清除浏览器证明，禁止缓存包含 state 或票据的响应。
fn attach(
    mut response: Response,
    state: &str,
    secure: bool,
    value: &str,
    age: u16,
) -> Result<Response, AppError> {
    let cookie = format!(
        "{}={value}; Max-Age={age}; Path=/; HttpOnly; SameSite=Lax{}",
        cookie_name(state, secure),
        if secure { "; Secure" } else { "" }
    );
    let h = response.headers_mut();
    h.insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| AppError::Internal)?,
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    Ok(response)
}
/// 使用 302 返回已经校验过的跳转目标。
fn redirect(url: Url) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, url.as_str())]).into_response()
}
/// 在访问 Redis 前限制查询键的格式和大小。
fn valid_secret(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())
}
/// 在一次 Lua 执行内取值并删除，已消费和已过期的凭据返回相同错误。
async fn consume<T: DeserializeOwned>(
    app: &AppState,
    prefix: &str,
    value: &str,
) -> Result<T, AppError> {
    if !valid_secret(value) {
        return Err(bad("授权凭据无效、已使用或已过期"));
    }
    let v: Option<String> = app
        .cache
        .eval(
            "local v=redis.call('GET',KEYS[1]); if v then redis.call('DEL',KEYS[1]) end; return v",
            &[&format!("oauth:{prefix}:{value}")],
            &[],
        )
        .await?;
    serde_json::from_str(&v.ok_or_else(|| bad("授权凭据无效、已使用或已过期"))?)
        .map_err(|_| AppError::Internal)
}
/// 生成浏览器证明、PKCE 和 nonce，在 Redis 登记五分钟的授权意图。
async fn start(
    app: AppState,
    headers: HeaderMap,
    code: String,
    query: Start,
    bind: Option<AccessClaims>,
) -> Result<Response, AppError> {
    let provider = enabled(&app, &code).await?;
    let front = front(&app, &headers, query.redirect_to.as_deref())?;
    let callback = callback_url(&app, &front, &provider.code)?;
    let secure = callback.starts_with("https://");
    let state = random_secret();
    let browser = random_secret();
    let flight = Flight {
        provider_id: provider.id,
        provider_code: provider.code.clone(),
        revision: provider.updated_at.timestamp_micros(),
        callback,
        verifier: provider
            .pkce_enabled
            .then(|| PkceCodeChallenge::new_random_sha256().1.secret().clone()),
        nonce: (provider.protocol == "oidc").then(random_secret),
        intent: bind.map_or(Intent::Login, |c| Intent::Bind {
            bind_user_id: c.sub,
            bind_session_version: c.session_version,
            bind_jti: c.jti,
            bind_exp: c.exp,
        }),
        context: query.context,
        redirect: front.into(),
        browser: hex::encode(Sha256::digest(browser.as_bytes())),
    };
    let url = upstream::authorize(&app, &provider, &flight, &state).await?;
    app.cache
        .set_ex(
            &format!("oauth:state:{state}"),
            &serde_json::to_string(&flight).map_err(|_| AppError::Internal)?,
            300,
        )
        .await?;
    let response = if query.format == Format::Json {
        Json(Authorization {
            authorize_url: url.into(),
            state: state.clone(),
        })
        .into_response()
    } else {
        redirect(url)
    };
    attach(response, &state, secure, &browser, 300)
}
/// 发起第三方登录。绑定模式须携带 Bearer 凭据，SPA 可选择 JSON 响应。
#[utoipa::path(get,path="/auth/oauth/{code}/authorize",tag="oauth",operation_id="oauth_flow_authorize",params(("code"=String,Path),Start),responses((status=302,description="前往提供商授权"),(status=200,body=Authorization)))]
async fn authorize(
    State(app): State<AppState>,
    headers: HeaderMap,
    ApiPath(code): ApiPath<String>,
    ApiQuery(query): ApiQuery<Start>,
    OptionalAuthUser(auth): OptionalAuthUser,
) -> Result<Response, AppError> {
    let bind = if query.mode == Mode::Bind {
        Some(auth.ok_or(AppError::Unauthorized)?.0)
    } else {
        None
    };
    start(app, headers, code, query, bind).await
}
/// 为当前已登录用户保存短期绑定意图，浏览器可直接使用返回的授权 URL。
#[utoipa::path(post,path="/auth/oauth/{code}/bind/start",tag="oauth",operation_id="oauth_flow_bind_start",params(("code"=String,Path)),security(("bearerAuth"=[])),request_body=Option<Bind>,responses((status=200,body=Authorization)),
    extensions(("x-access" = json!("self-service")))
)]
async fn bind_start(
    State(app): State<AppState>,
    headers: HeaderMap,
    ApiPath(code): ApiPath<String>,
    AuthUser(c): AuthUser,
    body: Result<Option<Json<Bind>>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, AppError> {
    start(
        app,
        headers,
        code,
        Start {
            mode: Mode::Bind,
            format: Format::Json,
            redirect_to: body
                .map_err(crate::extractors::json_error)?
                .and_then(|Json(v)| v.redirect_to),
            ..Default::default()
        },
        Some(c),
    )
    .await
}
/// 回调只接收 state、授权码或上游错误标志，上游错误描述不透传。
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

/// 在原提供商配置上完成身份验证和事务写入，登录成功后签发 30 秒票据。
async fn complete(
    app: &AppState,
    flight: &Flight,
    query: &Callback,
) -> Result<Option<String>, AppError> {
    if query.error.is_some() {
        return Err(bad("第三方授权未完成"));
    }
    let code = query
        .code
        .as_ref()
        .filter(|v| !v.is_empty() && v.len() <= 8192)
        .ok_or_else(|| bad("未收到有效授权码"))?;
    let provider = enabled(app, &flight.provider_code).await?;
    if provider.id != flight.provider_id
        || provider.updated_at.timestamp_micros() != flight.revision
    {
        return Err(bad("提供商设置已更改，请重新授权"));
    }
    let profile = upstream::resolve(app, &provider, flight, code.clone()).await?;
    let Some(ticket) = accounts::finish(app, flight, profile).await? else {
        return Ok(None);
    };
    let secret = random_secret();
    app.cache
        .set_ex(
            &format!("oauth:ticket:{secret}"),
            &serde_json::to_string(&ticket).map_err(|_| AppError::Internal)?,
            30,
        )
        .await?;
    Ok(Some(secret))
}
/// 一次性消费 state 并校验发起浏览器，将成功或错误结果送回被批准的前端。
#[utoipa::path(get,path="/auth/oauth/{code}/callback",tag="oauth",operation_id="oauth_flow_callback",params(("code"=String,Path),Callback),responses((status=302,description="返回已校验的前端地址"),(status=400,description="授权上下文无效")))]
async fn callback(
    State(app): State<AppState>,
    headers: HeaderMap,
    ApiPath(code): ApiPath<String>,
    ApiQuery(query): ApiQuery<Callback>,
) -> Result<Response, AppError> {
    let flight: Flight = consume(&app, "state", &query.state).await?;
    let secure = flight.callback.starts_with("https://");
    let name = cookie_name(&query.state, secure);
    let browser = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|v| v.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v);
    if flight.provider_code != code
        || !browser.is_some_and(|v| {
            valid_secret(v) && hex::encode(Sha256::digest(v.as_bytes())) == flight.browser
        })
    {
        return Err(bad("授权来源或浏览器不匹配，请重新发起授权"));
    }
    let mut target = front(&app, &HeaderMap::new(), Some(&flight.redirect))?;
    let result = complete(&app, &flight, &query).await;
    let mut params = target.query_pairs_mut();
    params.append_pair("state", &query.state);
    match result {
        Ok(Some(ticket)) => {
            params.append_pair("ticket", &ticket);
        }
        Ok(None) => {
            params
                .append_pair("bound", "1")
                .append_pair("provider", &code);
        }
        Err(e) => {
            let reason = match e {
                AppError::BadRequest(m) | AppError::Conflict(m) => m,
                AppError::Forbidden | AppError::Unauthorized => "账号或绑定会话已失效".into(),
                _ => "第三方认证暂时不可用，请重新登录".into(),
            };
            params.append_pair("error", &reason);
        }
    }
    drop(params);
    attach(redirect(target), &query.state, secure, "", 0)
}
/// 票据兑换可要求更严格的后台登录上下文。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(deny_unknown_fields)]
#[schema(as = OauthExchange)]
struct Exchange {
    ticket: String,
    #[serde(default)]
    context: Context,
}
/// 一次性消费登录票据，复核账号状态和权限后返回本站令牌。
#[utoipa::path(post,path="/auth/oauth/exchange",tag="oauth",operation_id="oauth_flow_exchange",request_body=Exchange,responses((status=200,body=Tokens),(status=403,description="无后台登录权限")))]
async fn exchange(
    State(app): State<AppState>,
    ValidatedJson(v): ValidatedJson<Exchange>,
) -> Result<Response, AppError> {
    let t = consume(&app, "ticket", &v.ticket).await?;
    let response = accounts::issue(&app, t, v.context).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], response).into_response())
}
/// 挂载授权、提供商回调、绑定发起与票据兑换路由。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(authorize))
        .routes(routes!(bind_start))
        .routes(routes!(callback))
        .routes(routes!(exchange))
}
