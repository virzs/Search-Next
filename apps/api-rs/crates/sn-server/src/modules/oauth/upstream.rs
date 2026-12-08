//! OAuth2 生成授权请求并交换授权码。OIDC 始终从已配置的 issuer 发现端点和验证公钥。
use super::flow::Flight;
use crate::{AppState, modules::bad};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{AlgorithmParameters, EllipticCurve, JwkSet, KeyAlgorithm, KeyOperations, PublicKeyUse},
};
use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, Client, ClientId, ClientSecret, CsrfToken,
    ExtraTokenFields, HttpRequest, HttpResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl,
    Scope, StandardRevocableToken, StandardTokenResponse, TokenResponse, TokenUrl,
    basic::{
        BasicErrorResponse, BasicRevocationErrorResponse, BasicTokenIntrospectionResponse,
        BasicTokenType,
    },
};
use reqwest::{Client as Http, Method, Response, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sn_core::error::AppError;
use sn_db::entities::oauth_providers::Model;
use std::{net::IpAddr, time::Duration};
use validator::ValidateEmail;

/// 识别显式的本机测试目标，普通域名须经过公网地址核验。
fn loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    })
}

/// 外部服务仅使用 HTTPS。开发环境的本机身份服务可通过回环地址使用 HTTP。
pub(super) fn endpoint(app: &AppState, v: &str) -> Result<Url, AppError> {
    let url = Url::parse(v).map_err(|_| bad("OAuth 端点地址无效"))?;
    if v.trim() != v
        || v.chars().any(char::is_control)
        || v.contains('\\')
        || v.len() > 2048
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || app.config.env == "development" && url.scheme() == "http" && loopback(&url))
    {
        return Err(bad("OAuth 端点须使用 HTTPS，开发环境可使用本地回环地址"));
    }
    Ok(url)
}
/// 禁用系统代理与自动重定向，将网络连接固定到已检查的地址集合。
async fn client(app: &AppState, url: &Url) -> Result<Http, AppError> {
    if loopback(url) && app.config.env == "development" {
        let host = url
            .host_str()
            .ok_or(AppError::BadGateway)?
            .trim_matches(['[', ']']);
        let ip = if host == "localhost" {
            IpAddr::from([127, 0, 0, 1])
        } else {
            host.parse().map_err(|_| AppError::BadGateway)?
        };
        let addr =
            std::net::SocketAddr::new(ip, url.port_or_known_default().ok_or(AppError::BadGateway)?);
        return Http::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .user_agent("Search-Next/OAuth")
            .resolve_to_addrs(host, &[addr])
            .build()
            .map_err(|_| AppError::Internal);
    }
    tokio::time::timeout(Duration::from_secs(5), app.public_network.client(url))
        .await
        .map_err(|_| AppError::BadGateway)?
}
const MAX_BODY: usize = 1024 * 1024;
/// 按分块累计统计上游正文，约束无 Content-Length 响应的内存开销。
async fn bounded(mut r: Response) -> Result<Vec<u8>, AppError> {
    if r.content_length().is_some_and(|n| n > MAX_BODY as u64) {
        return Err(AppError::BadGateway);
    }
    let mut buf = vec![];
    while let Some(chunk) = r.chunk().await.map_err(|_| AppError::BadGateway)? {
        if chunk.len() > MAX_BODY - buf.len() {
            return Err(AppError::BadGateway);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
/// 以可选上游 Bearer 令牌获取有界 JSON，错误信息不携带响应正文。
async fn get<T: DeserializeOwned>(
    app: &AppState,
    url: &Url,
    token: Option<&str>,
) -> Result<T, AppError> {
    let r = get_response(app, url, token).await?;
    if !r.status().is_success() {
        return Err(AppError::BadGateway);
    }
    serde_json::from_slice(&bounded(r).await?).map_err(|_| AppError::BadGateway)
}
/// 所有用户资料和发现请求共用传输边界，只有资料端点会收到上游访问令牌。
async fn get_response(
    app: &AppState,
    url: &Url,
    token: Option<&str>,
) -> Result<Response, AppError> {
    let mut req = client(app, url)
        .await?
        .get(url.clone())
        .header("Accept", "application/json");
    if let Some(t) = token {
        req = req.bearer_auth(t)
    }
    req.send().await.map_err(|_| AppError::BadGateway)
}
/// OIDC 发现资料。issuer 须与注册配置逐字匹配后才使用其中的端点。
#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    userinfo_endpoint: Option<String>,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
}
/// 本次使用的授权、令牌、用户资料和可选密钥集地址。
struct Endpoints {
    auth: Url,
    token: Url,
    info: Option<Url>,
    jwks: Option<Url>,
    auth_type: AuthType,
}
/// OAuth2 使用后台登记的端点，OIDC 从配置的发行方发现服务端点与签名密钥集。
async fn endpoints(app: &AppState, provider: &Model) -> Result<Endpoints, AppError> {
    if provider.protocol == "oidc" {
        let issuer = provider.issuer_url.as_deref().ok_or(AppError::BadGateway)?;
        let base = endpoint(app, issuer)?;
        let endpoints: Discovery = get(
            app,
            &endpoint(
                app,
                &format!(
                    "{}/.well-known/openid-configuration",
                    issuer.trim_end_matches('/')
                ),
            )?,
            None,
        )
        .await?;
        if endpoints.issuer != issuer {
            return Err(bad("OIDC Discovery 返回的 issuer 不匹配"));
        }
        let discovered = |v: &str| {
            let url = endpoint(app, v)?;
            if !loopback(&base) && loopback(&url) {
                return Err(AppError::BadGateway);
            }
            Ok(url)
        };
        let auth_type = if endpoints
            .token_endpoint_auth_methods_supported
            .as_ref()
            .is_some_and(|xs| {
                !xs.iter().any(|x| x == "client_secret_basic")
                    && xs.iter().any(|x| x == "client_secret_post")
            }) {
            AuthType::RequestBody
        } else {
            AuthType::BasicAuth
        };
        Ok(Endpoints {
            auth: discovered(&endpoints.authorization_endpoint)?,
            token: discovered(&endpoints.token_endpoint)?,
            jwks: Some(discovered(&endpoints.jwks_uri)?),
            info: endpoints
                .userinfo_endpoint
                .as_deref()
                .map(discovered)
                .transpose()?,
            auth_type,
        })
    } else {
        Ok(Endpoints {
            auth: endpoint(
                app,
                provider.auth_url.as_deref().ok_or(AppError::BadGateway)?,
            )?,
            token: endpoint(
                app,
                provider.token_url.as_deref().ok_or(AppError::BadGateway)?,
            )?,
            info: Some(endpoint(
                app,
                provider
                    .userinfo_url
                    .as_deref()
                    .ok_or(AppError::BadGateway)?,
            )?),
            jwks: None,
            auth_type: AuthType::RequestBody,
        })
    }
}
/// 保留标准令牌响应之外的 OIDC id_token，仅在服务端使用。
#[derive(Clone, Debug, Serialize, Deserialize)]
struct TokenExtras {
    id_token: Option<String>,
}
impl ExtraTokenFields for TokenExtras {}
/// 复用 oauth2 的授权码客户端、PKCE 和令牌响应校验。
type OAuthClient = Client<
    BasicErrorResponse,
    StandardTokenResponse<TokenExtras, BasicTokenType>,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    BasicRevocationErrorResponse,
>;

/// 在上游授权 URL 中加入客户端、精确回调地址，以及本次请求的 PKCE 和 nonce。
pub(super) async fn authorize(
    app: &AppState,
    provider: &Model,
    flight: &Flight,
    state: &str,
) -> Result<Url, AppError> {
    let dest = endpoints(app, provider).await?;
    let client = OAuthClient::new(ClientId::new(provider.client_id.clone()))
        .set_auth_uri(AuthUrl::from_url(dest.auth))
        .set_redirect_uri(
            RedirectUrl::new(flight.callback.clone()).map_err(|_| AppError::Internal)?,
        );
    let mut auth = client.authorize_url(|| CsrfToken::new(state.into()));
    for scope in &provider.scopes {
        auth = auth.add_scope(Scope::new(scope.clone()))
    }
    if let Some(nonce) = &flight.nonce {
        if !provider.scopes.iter().any(|v| v == "openid") {
            auth = auth.add_scope(Scope::new("openid".into()))
        }
        auth = auth.add_extra_param("nonce", nonce);
    }
    if let Some(v) = &flight.verifier {
        auth = auth.set_pkce_challenge(PkceCodeChallenge::from_code_verifier_sha256(
            &PkceCodeVerifier::new(v.clone()),
        ))
    }
    Ok(auth.url().0)
}
/// 使用有界、禁止自动重定向的 HTTP 传输，避免把客户端凭据转交给另一个目标。
struct OAuthTransport<'a>(&'a AppState);
impl<'c> oauth2::AsyncHttpClient<'c> for OAuthTransport<'_> {
    type Error = std::io::Error;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, Self::Error>> + Send + 'c>,
    >;
    fn call(&'c self, r: HttpRequest) -> Self::Future {
        Box::pin(token_request(self.0, r))
    }
}
/// 将 oauth2 生成的表单和认证头交给受限的 HTTP 客户端。
async fn token_request(app: &AppState, req: HttpRequest) -> Result<HttpResponse, std::io::Error> {
    let fail = || std::io::Error::other("令牌端点请求失败");
    let url = endpoint(app, &req.uri().to_string()).map_err(|_| fail())?;
    let c = client(app, &url).await.map_err(|_| fail())?;
    let r = c
        .request(Method::POST, url)
        .headers(req.headers().clone())
        .body(req.into_body())
        .send()
        .await
        .map_err(|_| fail())?;
    let mut out = HttpResponse::new(Vec::new());
    *out.status_mut() = r.status();
    *out.headers_mut() = r.headers().clone();
    *out.body_mut() = bounded(r).await.map_err(|_| fail())?;
    Ok(out)
}

/// 已校验的身份和可持久化的资料快照，原始令牌及 nonce 不进入身份表。
pub(super) struct Profile {
    pub raw: serde_json::Map<String, Value>,
    pub subject: String,
    pub username: Option<String>,
    pub email: Option<String>,
    pub verified: bool,
    pub avatar: Option<String>,
}
/// 只提取长度可控且非空的文本资料。
fn string(v: &Value, k: &str) -> Option<String> {
    v.get(k)?
        .as_str()
        .filter(|value| !value.trim().is_empty() && value.len() <= 2048)
        .map(str::to_owned)
}
/// OIDC 必须提供 sub，普通 OAuth2 也可以使用提供商稳定的字符串或数值 id。
fn profile(v: &Value, oidc: bool) -> Result<Profile, AppError> {
    let sub = string(v, "sub")
        .or_else(|| {
            if oidc {
                None
            } else {
                string(v, "id").or_else(|| v["id"].as_u64().map(|n| n.to_string()))
            }
        })
        .filter(|id| id.len() <= 512)
        .ok_or_else(|| bad("提供商未返回有效的身份标识"))?;
    let email = string(v, "email")
        .map(|v| v.trim().to_lowercase())
        .filter(|v| v.len() <= 254 && v.validate_email());
    let avatar = string(v, "picture")
        .or_else(|| string(v, "avatar_url"))
        .filter(|v| {
            Url::parse(v).is_ok_and(|url| {
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
            })
        });
    // 只拷贝身份字段的标量值，保留 GitHub 数值 id 和 OIDC sub 等源字段的类型。
    let raw = [
        "id",
        "sub",
        "name",
        "login",
        "username",
        "preferred_username",
        "email",
        "email_verified",
        "verified_email",
        "avatar_url",
        "picture",
    ]
    .into_iter()
    .filter_map(|key| {
        let value = v.get(key)?;
        (value.is_boolean()
            || value.is_number()
            || value.as_str().is_some_and(|text| text.len() <= 2048))
        .then(|| (key.to_owned(), value.clone()))
    })
    .collect();
    Ok(Profile {
        raw,
        subject: sub,
        username: string(v, "preferred_username")
            .or_else(|| string(v, "login"))
            .or_else(|| string(v, "username"))
            .or_else(|| string(v, "name")),
        email,
        verified: v["email_verified"] == true || !oidc && v["verified_email"] == true,
        avatar,
    })
}
/// 只信任来自已配置发行方 JWKS 的签名密钥；算法、受众与 nonce 各自独立检查。
async fn oidc(
    app: &AppState,
    provider: &Model,
    endpoints: &Endpoints,
    id: &str,
    nonce: &str,
    access: &str,
) -> Result<Profile, AppError> {
    let invalid = || bad("OIDC 身份令牌校验失败");
    let header = decode_header(id).map_err(|_| invalid())?;
    let alg = match header.alg {
        Algorithm::RS256 => KeyAlgorithm::RS256,
        Algorithm::ES256 => KeyAlgorithm::ES256,
        _ => return Err(invalid()),
    };
    let jwks: JwkSet = get(app, endpoints.jwks.as_ref().ok_or_else(invalid)?, None).await?;
    let mut matching = jwks.keys.iter().filter(|k| {
        let compatible = match (&k.algorithm, header.alg) {
            (AlgorithmParameters::RSA(_), Algorithm::RS256) => true,
            (AlgorithmParameters::EllipticCurve(ec), Algorithm::ES256) => {
                ec.curve == EllipticCurve::P256
            }
            _ => false,
        };
        compatible
            && header
                .kid
                .as_ref()
                .is_none_or(|kid| k.common.key_id.as_ref() == Some(kid))
            && k.common.key_algorithm.as_ref().is_none_or(|a| *a == alg)
            && k.common
                .public_key_use
                .as_ref()
                .is_none_or(|v| *v == PublicKeyUse::Signature)
            && k.common
                .key_operations
                .as_ref()
                .is_none_or(|v| v.contains(&KeyOperations::Verify))
    });
    let key = matching.next().ok_or_else(invalid)?;
    if matching.next().is_some() {
        return Err(invalid());
    }
    let mut validation = Validation::new(header.alg);
    validation.leeway = 0;
    validation.validate_nbf = true;
    validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
    validation.set_issuer(&[provider.issuer_url.as_ref().ok_or_else(invalid)?]);
    validation.set_audience(&[&provider.client_id]);
    let claims = decode::<Value>(
        id,
        &DecodingKey::from_jwk(key).map_err(|_| invalid())?,
        &validation,
    )
    .map_err(|_| invalid())?
    .claims;
    if claims["exp"]
        .as_i64()
        .is_none_or(|exp| exp <= chrono::Utc::now().timestamp())
        || claims["nonce"].as_str() != Some(nonce)
        || claims["iat"]
            .as_i64()
            .is_none_or(|iat| iat > chrono::Utc::now().timestamp() + 60)
        || (claims.get("azp").is_some() || claims["aud"].as_array().is_some_and(|a| a.len() > 1))
            && claims["azp"].as_str() != Some(&provider.client_id)
    {
        return Err(invalid());
    }
    if let Some(hash) = claims.get("at_hash") {
        let expected = URL_SAFE_NO_PAD.encode(&Sha256::digest(access.as_bytes())[..16]);
        if hash.as_str() != Some(&expected) {
            return Err(invalid());
        }
    }
    let mut user = profile(&claims, true)?;
    if (user.email.is_none() || user.username.is_none() || user.avatar.is_none())
        && let Some(url) = &endpoints.info
    {
        let info = profile(&get::<Value>(app, url, Some(access)).await?, true)?;
        if info.subject != user.subject {
            return Err(invalid());
        }
        if user.email.is_none() {
            user.email = info.email;
            user.verified = info.verified;
        }
        for (name, value) in info.raw {
            user.raw.entry(name).or_insert(value);
        }
        user.username = user.username.or(info.username);
        user.avatar = user.avatar.or(info.avatar);
    }
    Ok(user)
}
/// GitHub 邮箱条目，优先采用已经验证的主邮箱。
#[derive(Deserialize)]
struct GithubEmail {
    email: String,
    verified: bool,
    primary: bool,
}
/// 兑换一次授权码，按协议验证上游返回的身份，然后丢弃上游令牌。
pub(super) async fn resolve(
    app: &AppState,
    provider: &Model,
    flight: &Flight,
    code: String,
) -> Result<Profile, AppError> {
    tokio::time::timeout(
        Duration::from_secs(20),
        resolve_inner(app, provider, flight, code),
    )
    .await
    .map_err(|_| AppError::BadGateway)?
}
/// 兑换请求使用最初保存的回调地址和 verifier，按协议选择身份可信来源。
async fn resolve_inner(
    app: &AppState,
    provider: &Model,
    flight: &Flight,
    code: String,
) -> Result<Profile, AppError> {
    let endpoints = endpoints(app, provider).await?;
    let mut c = OAuthClient::new(ClientId::new(provider.client_id.clone()))
        .set_token_uri(TokenUrl::from_url(endpoints.token.clone()))
        .set_auth_type(endpoints.auth_type.clone())
        .set_redirect_uri(
            RedirectUrl::new(flight.callback.clone()).map_err(|_| AppError::Internal)?,
        );
    if !provider.client_secret_encrypted.is_empty() {
        c = c.set_client_secret(ClientSecret::new(
            app.oauth_cipher
                .decrypt(&provider.client_secret_encrypted)?,
        ))
    }
    let mut exchange = c.exchange_code(AuthorizationCode::new(code));
    if let Some(v) = &flight.verifier {
        exchange = exchange.set_pkce_verifier(PkceCodeVerifier::new(v.clone()))
    }
    let token = exchange
        .request_async(&OAuthTransport(app))
        .await
        .map_err(|_| bad("第三方授权码兑换失败，请重新授权"))?;
    if token.token_type() != &BasicTokenType::Bearer {
        return Err(bad("提供商返回了不支持的令牌类型"));
    }
    let access = token.access_token().secret();
    if provider.protocol == "oidc" {
        return oidc(
            app,
            provider,
            &endpoints,
            token
                .extra_fields()
                .id_token
                .as_deref()
                .ok_or_else(|| bad("缺少 ID Token"))?,
            flight.nonce.as_deref().ok_or(AppError::Internal)?,
            access,
        )
        .await;
    }
    let url = endpoints.info.ok_or(AppError::BadGateway)?;
    let info: Value = get(app, &url, Some(access)).await?;
    let mut user = profile(&info, false)?;
    if url.path().trim_end_matches('/').ends_with("/user")
        && (url.host_str() == Some("api.github.com")
            || info.get("login").is_some()
                && provider.scopes.iter().any(|scope| scope == "user:email"))
    {
        let mut emails = url.clone();
        emails.set_path(&format!("{}/emails", url.path().trim_end_matches('/')));
        emails.set_query(None);
        let response = get_response(app, &emails, Some(access)).await?;
        // 邮箱权限可被用户拒绝。稳定的数值 ID 仍可认证，公开邮箱不能因此被当作已验证。
        if matches!(response.status().as_u16(), 403 | 404) {
            return Ok(user);
        }
        if !response.status().is_success() {
            return Err(AppError::BadGateway);
        }
        let addresses: Vec<GithubEmail> =
            serde_json::from_slice(&bounded(response).await?).map_err(|_| AppError::BadGateway)?;
        if let Some(addr) = addresses
            .iter()
            .filter(|a| a.email.validate_email() && a.email.len() <= 254)
            .max_by_key(|a| (a.verified, a.primary))
        {
            user.email = Some(addr.email.to_lowercase());
            user.raw
                .insert("email".into(), Value::String(addr.email.to_lowercase()));
            user.raw
                .insert("email_verified".into(), Value::Bool(addr.verified));
            user.verified = addr.verified
        }
    }
    Ok(user)
}
