//! 仅用于集成测试的本机授权服务器，实际交换授权码、校验 PKCE，并使用随机生成的 RSA / P-256 密钥签发 ID Token。
use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Url;
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sn_core::new_id;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Copy, Default)]
pub enum Fault {
    #[default]
    None,
    Nonce,
    Issuer,
    Audience,
    Expiry,
    Signature,
    Userinfo,
}
#[derive(Clone)]
pub struct Account {
    pub sub: String,
    pub email: String,
    pub verified: bool,
    pub alg: Algorithm,
    pub fault: Fault,
}
impl Default for Account {
    fn default() -> Self {
        Self {
            sub: "user-42".into(),
            email: "member@idp.test".into(),
            verified: true,
            alg: Algorithm::ES256,
            fault: Fault::None,
        }
    }
}
struct Keys {
    rsa: EncodingKey,
    ec: EncodingKey,
    jwks: Value,
}
fn keys() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(||{
        let private=RsaPrivateKey::new(&mut rand::rngs::OsRng,2048).unwrap();
        let rng=SystemRandom::new();
        let pkcs8=EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING,&rng).unwrap();
        let key=EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING,pkcs8.as_ref(),&rng).unwrap();
        let xy=key.public_key().as_ref();
        Keys{rsa:EncodingKey::from_rsa_der(private.to_pkcs1_der().unwrap().as_bytes()),ec:EncodingKey::from_ec_der(pkcs8.as_ref()),jwks:json!({"keys":[
            {"kid":"rsa","kty":"RSA","alg":"RS256","use":"sig","n":B64.encode(private.n().to_bytes_be()),"e":B64.encode(private.e().to_bytes_be())},
            {"kid":"ec","kty":"EC","alg":"ES256","crv":"P-256","use":"sig","x":B64.encode(&xy[1..33]),"y":B64.encode(&xy[33..])}
        ]})}
    })
}
struct Grant {
    redirect: String,
    challenge: Option<String>,
    nonce: Option<String>,
    account: Account,
}
#[derive(Clone)]
struct Idp {
    url: String,
    account: Arc<Mutex<Account>>,
    grants: Arc<Mutex<HashMap<String, Grant>>>,
    tokens: Arc<Mutex<HashMap<String, Account>>>,
}
pub struct Mock {
    pub url: String,
    state: Idp,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort()
    }
}
impl Mock {
    /// 启动签名服务前生成密钥，使首次密钥生成时间与 HTTP 请求超时独立。
    pub async fn prepare_signers() {
        tokio::task::spawn_blocking(keys).await.unwrap();
    }
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Idp {
            url: url.clone(),
            account: Default::default(),
            grants: Default::default(),
            tokens: Default::default(),
        };
        let app = Router::new()
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .route("/userinfo", get(user))
            .route("/user", get(github_user))
            .route("/user/emails", get(emails))
            .route("/oidc/.well-known/openid-configuration", get(discovery))
            .route("/jwks", get(|| async { Json(keys().jwks.clone()) }))
            .with_state(state.clone());
        Self {
            url,
            state,
            task: tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
        }
    }
    pub fn account(&self, change: impl FnOnce(&mut Account)) {
        change(&mut self.state.account.lock().unwrap())
    }
    pub fn config(&self, code: &str, oidc: bool) -> Value {
        let mut v = json!({"code":code,"displayName":"测试身份","protocol":if oidc{"oidc"}else{"oauth2"},"clientId":"local-client","clientSecret":"local-secret-128","enabled":true});
        if oidc {
            v["issuerUrl"] = json!(format!("{}/oidc", self.url))
        } else {
            v["authUrl"] = json!(format!("{}/authorize", self.url));
            v["tokenUrl"] = json!(format!("{}/token", self.url));
            v["userinfoUrl"] = json!(format!("{}/user", self.url));
            v["scopes"] = json!(["user:email"])
        }
        v
    }
}
async fn discovery(State(s): State<Idp>) -> Json<Value> {
    Json(
        json!({"issuer":format!("{}/oidc",s.url),"authorization_endpoint":format!("{}/authorize",s.url),"token_endpoint":format!("{}/token",s.url),"userinfo_endpoint":format!("{}/userinfo",s.url),"jwks_uri":format!("{}/jwks",s.url),"token_endpoint_auth_methods_supported":["client_secret_post"]}),
    )
}
async fn authorize(
    State(s): State<Idp>,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, [(header::HeaderName, String); 1]) {
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "local-client");
    if q.contains_key("code_challenge") {
        assert_eq!(q["code_challenge_method"], "S256")
    }
    let code = new_id().to_string();
    let mut callback = Url::parse(&q["redirect_uri"]).unwrap();
    s.grants.lock().unwrap().insert(
        code.clone(),
        Grant {
            redirect: callback.to_string(),
            challenge: q.get("code_challenge").cloned(),
            nonce: q.get("nonce").cloned(),
            account: s.account.lock().unwrap().clone(),
        },
    );
    callback
        .query_pairs_mut()
        .append_pair("state", &q["state"])
        .append_pair("code", &code);
    (StatusCode::FOUND, [(header::LOCATION, callback.into())])
}
async fn token(
    State(s): State<Idp>,
    Form(q): Form<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let g = s
        .grants
        .lock()
        .unwrap()
        .remove(&q["code"])
        .ok_or(StatusCode::BAD_REQUEST)?;
    if q.get("client_secret").map(String::as_str) != Some("local-secret-128")
        || q["redirect_uri"] != g.redirect
        || g.challenge.is_some_and(|c| {
            q.get("code_verifier")
                .is_none_or(|v| B64.encode(Sha256::digest(v.as_bytes())) != c)
        })
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let access = new_id().to_string();
    let mut body = json!({"token_type":"Bearer","access_token":access});
    if let Some(nonce) = g.nonce {
        let now = chrono::Utc::now().timestamp();
        let mut claims = json!({"sub":g.account.sub,"email":g.account.email,"email_verified":g.account.verified,"iss":format!("{}/oidc",s.url),"aud":"local-client","iat":now,"exp":now+120,"nonce":nonce});
        match g.account.fault {
            Fault::Nonce => claims["nonce"] = json!("different"),
            Fault::Issuer => claims["iss"] = json!("https://different.example"),
            Fault::Audience => claims["aud"] = json!("other-client"),
            Fault::Expiry => claims["exp"] = json!(now - 1),
            _ => {}
        }
        let mut header = Header::new(g.account.alg);
        let (kid, key) = if g.account.alg == Algorithm::RS256 {
            ("rsa", &keys().rsa)
        } else {
            ("ec", &keys().ec)
        };
        header.kid = Some(kid.into());
        let mut jwt = jsonwebtoken::encode(&header, &claims, key).unwrap();
        if matches!(g.account.fault, Fault::Signature) {
            let (content, sig) = jwt.rsplit_once('.').unwrap();
            let mut bytes = B64.decode(sig).unwrap();
            bytes[0] ^= 1;
            jwt = format!("{content}.{}", B64.encode(bytes))
        }
        body["id_token"] = json!(jwt);
    }
    s.tokens.lock().unwrap().insert(access, g.account);
    Ok(Json(body))
}
fn who(s: &Idp, h: &HeaderMap) -> Result<Account, StatusCode> {
    let token = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    s.tokens
        .lock()
        .unwrap()
        .get(token)
        .cloned()
        .ok_or(StatusCode::UNAUTHORIZED)
}
async fn user(State(s): State<Idp>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let a = who(&s, &h)?;
    Ok(Json(
        json!({"id":42,"sub":if matches!(a.fault,Fault::Userinfo){"other".into()}else{a.sub},"login":"campus-member","email":a.email,"email_verified":a.verified}),
    ))
}
async fn emails(State(s): State<Idp>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let a = who(&s, &h)?;
    Ok(Json(
        json!([{"email":a.email,"verified":a.verified,"primary":true}]),
    ))
}

/// GitHub 的稳定身份来自数值 id，私密邮箱单独在 emails 接口返回。
async fn github_user(State(s): State<Idp>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let a = who(&s, &h)?;
    Ok(Json(
        json!({"id":if a.sub=="user-42"{42}else{43},"login":"campus-member","email":if a.verified{Value::Null}else{json!(a.email)}}),
    ))
}
