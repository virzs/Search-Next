//! 通过真实 HTTP、PostgreSQL 和 Redis 验证 OAuth 生命周期、OIDC 密钥及账号绑定边界。
#[path = "stage2_oauth/mock.rs"]
mod mock;
#[allow(dead_code)]
mod support;
use jsonwebtoken::Algorithm;
use mock::{Fault, Mock};
use reqwest::{Client, Url, header};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::{Value, json};
use sn_db::entities::{oauth_providers as providers, user_oauth_identities, users};
use support::Fixture;

async fn isolated(test: impl AsyncFnOnce(&Fixture)) {
    support::isolated_configured(
        None,
        |config| config.oauth_allowed_redirect_origins = vec!["http://127.0.0.1:8133".into()],
        test,
    )
    .await;
}
use uuid::Uuid;

const LIST: &str = "/system/oauth-providers";
const RETURN: &str = "http://127.0.0.1:8133/auth/oauth/callback";
const MINE: &str = "/users/me/oauth-identities";
fn http() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}
struct Started {
    state: String,
    cookie: String,
    url: Url,
}
/// 手工保留浏览器关联 Cookie，同时让每一跳重定向都可被断言。
async fn start(f: &Fixture, p: &str, bind: Option<&str>, admin: bool) -> Started {
    let path = format!("{}/auth/oauth/{p}", f.url);
    let req = if let Some(token) = bind {
        http()
            .post(format!("{path}/bind/start"))
            .bearer_auth(token)
            .json(&json!({"redirectTo":RETURN}))
    } else {
        http().get(format!("{path}/authorize")).query(&[
            ("format", "json"),
            ("context", if admin { "admin" } else { "user" }),
            ("redirectTo", RETURN),
        ])
    };
    let r = req.send().await.unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let cookie = r.headers()[header::SET_COOKIE].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    let data: Value = r.json().await.unwrap();
    let state = data["state"].as_str().unwrap().to_owned();
    let ttl: i64 = f
        .state
        .cache
        .eval(
            "return redis.call('TTL',KEYS[1])",
            &[&format!("oauth:state:{state}")],
            &[],
        )
        .await
        .unwrap();
    assert!((1..=300).contains(&ttl));
    Started {
        state,
        cookie: cookie.split(';').next().unwrap().into(),
        url: Url::parse(data["authorizeUrl"].as_str().unwrap()).unwrap(),
    }
}
async fn approve(start: &Started) -> Url {
    let r = http().get(start.url.clone()).send().await.unwrap();
    assert_eq!(r.status(), 302);
    Url::parse(r.headers()[header::LOCATION].to_str().unwrap()).unwrap()
}
async fn callback(start: &Started, url: &Url) -> Url {
    let r = http()
        .get(url.clone())
        .header(header::COOKIE, &start.cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let target = Url::parse(r.headers()[header::LOCATION].to_str().unwrap()).unwrap();
    assert!(target.as_str().starts_with(RETURN));
    assert_eq!(param(&target, "state"), start.state);
    assert!(
        !target
            .query_pairs()
            .any(|(k, _)| matches!(&*k, "accessToken" | "refreshToken"))
    );
    target
}
fn param(u: &Url, k: &str) -> String {
    u.query_pairs()
        .find(|(key, _)| key == k)
        .unwrap_or_else(|| panic!("缺少 {k} 参数：{}", u.path()))
        .1
        .into_owned()
}
async fn finish(f: &Fixture, p: &str, bind: Option<&str>, admin: bool) -> Url {
    let start = start(f, p, bind, admin).await;
    callback(&start, &approve(&start).await).await
}
async fn exchange(f: &Fixture, ticket: &str, status: u16) -> Value {
    f.expect(
        "POST",
        "/auth/oauth/exchange",
        "",
        json!({"ticket":ticket}),
        status,
    )
    .await
}

#[tokio::test]
async fn provider_management_encryption_permissions_and_public_projection() {
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        f.signup("member").await;
        let regular = f.login("member", "MemberPass128", false).await;
        let member = regular["accessToken"].as_str().unwrap();
        f.expect("GET", LIST, member, Value::Null, 403).await;
        f.expect(
            "GET",
            "/system/oauth-providers/presets",
            member,
            Value::Null,
            403,
        )
        .await;
        assert_eq!(
            f.expect(
                "GET",
                "/system/oauth-providers/presets",
                &admin,
                Value::Null,
                200
            )
            .await
            .as_array()
            .unwrap()
            .len(),
            3
        );
        let spec = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
        for (path, methods) in [
            (LIST, &["get", "post"][..]),
            ("/system/oauth-providers/presets", &["get"]),
            ("/system/oauth-providers/{id}", &["get", "put", "delete"]),
            ("/system/oauth-providers/{id}/toggle", &["put"]),
            ("/auth/oauth/providers", &["get"]),
            ("/auth/oauth/{code}/authorize", &["get"]),
            ("/auth/oauth/{code}/callback", &["get"]),
            ("/auth/oauth/{code}/bind/start", &["post"]),
            ("/auth/oauth/exchange", &["post"]),
            (MINE, &["get"]),
            ("/users/me/oauth-identities/{providerCode}", &["delete"]),
        ] {
            for method in methods {
                assert!(spec["paths"][path][method].is_object(), "{method} {path}");
            }
        }
        assert!(spec["components"]["schemas"]["OauthProviderInput"].is_object());
        let config = idp.config("campus", false);
        let row = f.expect("POST", LIST, &admin, config.clone(), 200).await;
        let id = Uuid::parse_str(row["id"].as_str().unwrap()).unwrap();
        let path = format!("{LIST}/{id}");
        let entity = providers::Entity::find_by_id(id)
            .one(f.state.db.orm())
            .await
            .unwrap()
            .unwrap();
        assert!(entity.client_secret_encrypted.starts_with("v1:"));
        assert_eq!(row["clientSecretPreview"], "****-128");
        assert_eq!(row["hasClientSecret"], true);
        for data in [
            row.clone(),
            f.expect("GET", LIST, &admin, Value::Null, 200).await,
            f.expect("GET", &path, &admin, Value::Null, 200).await,
        ] {
            assert!(!data.to_string().contains("local-secret-128"));
            assert!(!data.to_string().contains("clientSecretEncrypted"));
        }
        let public = f
            .expect("GET", "/auth/oauth/providers", "", Value::Null, 200)
            .await;
        assert_eq!(
            public,
            json!([{"code":"campus","displayName":"测试身份","protocol":"oauth2","icon":null}])
        );
        f.expect("POST", LIST, &admin, config, 409).await;
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"displayName":"更新","clientSecret":""}),
            200,
        )
        .await;
        assert_eq!(
            providers::Entity::find_by_id(id)
                .one(f.state.db.orm())
                .await
                .unwrap()
                .unwrap()
                .client_secret_encrypted,
            entity.client_secret_encrypted
        );
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"clientSecret":"replacement-secret"}),
            200,
        )
        .await;
        assert_ne!(
            providers::Entity::find_by_id(id)
                .one(f.state.db.orm())
                .await
                .unwrap()
                .unwrap()
                .client_secret_encrypted,
            entity.client_secret_encrypted
        );
        f.expect("PUT", &format!("{path}/toggle"), &admin, json!({}), 200)
            .await;
        assert_eq!(
            f.expect("GET", "/auth/oauth/providers", "", Value::Null, 200)
                .await,
            json!([])
        );
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"tokenUrl":"javascript:alert(1)"}),
            400,
        )
        .await;
        f.expect("PUT", &path, &admin, json!({"tokenUrl":""}), 200)
            .await;
        f.expect("PUT", &format!("{path}/toggle"), &admin, json!({}), 400)
            .await;
        f.expect("DELETE", &path, &admin, Value::Null, 204).await;
        f.expect("GET", &path, &admin, Value::Null, 404).await;
    })
    .await;
}

#[tokio::test]
async fn oauth2_signup_one_time_state_ticket_and_first_password() {
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        f.expect("POST", LIST, &admin, idp.config("github", false), 200)
            .await;
        let start = start(f, "github", None, false).await;
        assert_eq!(param(&start.url, "code_challenge_method"), "S256");
        let url = approve(&start).await;
        let result = callback(&start, &url).await;
        let ticket = param(&result, "ticket");
        assert_eq!(
            http()
                .get(url)
                .header(header::COOKIE, start.cookie)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        let key = format!("oauth:ticket:{ticket}");
        let ttl: i64 = f
            .state
            .cache
            .eval("return redis.call('TTL',KEYS[1])", &[&key], &[])
            .await
            .unwrap();
        assert!((1..=30).contains(&ttl));
        let tokens = exchange(f, &ticket, 200).await;
        exchange(f, &ticket, 400).await;
        let access = tokens["accessToken"].as_str().unwrap();
        let me = f.expect("GET", "/users/me", access, Value::Null, 200).await;
        assert_eq!(me["email"], "member@idp.test");
        assert_eq!(me["roles"][0]["code"], "user");
        assert_eq!(me["permissions"].as_array().unwrap().len(), 25);
        f.expect("GET", "/users/integral", access, Value::Null, 200)
            .await;
        f.expect("GET", "/users", access, Value::Null, 403).await;
        let mine = f.expect("GET", MINE, access, Value::Null, 200).await;
        let binding = user_oauth_identities::Entity::find_by_id(
            Uuid::parse_str(mine["identities"][0]["id"].as_str().unwrap()).unwrap(),
        )
        .one(f.state.db.orm())
        .await
        .unwrap()
        .unwrap();
        assert_eq!(binding.provider_subject, "42");
        assert_eq!(binding.raw_profile["id"], 42);
        assert_eq!(binding.raw_profile["email_verified"], true);
        assert!(binding.last_login_at.is_some());
        assert_eq!(mine["hasPassword"], false);
        assert_eq!(mine["identities"][0]["providerCode"], "github");
        f.expect(
            "POST",
            "/auth/login",
            "",
            json!({"identifier":"member@idp.test","password":"UnusedPass128"}),
            401,
        )
        .await;
        f.expect(
            "DELETE",
            &format!("{MINE}/github"),
            access,
            Value::Null,
            400,
        )
        .await;
        f.expect(
            "PUT",
            "/users/me/password",
            access,
            json!({"newPassword":"MemberPass128"}),
            204,
        )
        .await;
        let pair = f.login("member@idp.test", "MemberPass128", false).await;
        let bearer = pair["accessToken"].as_str().unwrap();
        f.expect(
            "PUT",
            "/users/me/password",
            bearer,
            json!({"newPassword":"AnotherPass128"}),
            401,
        )
        .await;
        f.expect(
            "DELETE",
            &format!("{MINE}/github"),
            bearer,
            Value::Null,
            204,
        )
        .await;
        assert_eq!(
            f.expect("GET", MINE, bearer, Value::Null, 200).await["identities"],
            json!([])
        );
    })
    .await;
}

#[tokio::test]
async fn binding_does_not_merge_emails_and_admin_tickets_cannot_downgrade() {
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        let root = f.expect("GET", "/users/me", &admin, Value::Null, 200).await;
        f.expect("POST", LIST, &admin, idp.config("campus", false), 200)
            .await;
        idp.account(|a| {
            a.email = root["email"].as_str().unwrap().into();
            a.verified = false;
        });
        let conflict = finish(f, "campus", None, false).await;
        assert!(param(&conflict, "error").contains("请先用原账号登录"));
        assert_eq!(
            f.expect("GET", MINE, &admin, Value::Null, 200).await["identities"],
            json!([])
        );
        f.expect("POST", "/auth/oauth/campus/bind/start", "", json!({}), 401)
            .await;
        let bound = finish(f, "campus", Some(&admin), false).await;
        assert_eq!(param(&bound, "bound"), "1");
        let new = finish(f, "campus", None, true).await;
        let tokens = exchange(f, &param(&new, "ticket"), 200).await;
        assert_eq!(tokens["user"]["id"], root["id"]);
        let member = f.signup("other").await;
        let token = f.login("other", "MemberPass128", false).await;
        let bearer = token["accessToken"].as_str().unwrap();
        assert!(
            param(&finish(f, "campus", Some(bearer), false).await, "error").contains("其他账号")
        );
        idp.account(|a| a.sub = "second-subject".into());
        finish(f, "campus", Some(bearer), false).await;
        let denied = finish(f, "campus", None, true).await;
        exchange(f, &param(&denied, "ticket"), 403).await;
        let ok = finish(f, "campus", None, false).await;
        assert_eq!(
            exchange(f, &param(&ok, "ticket"), 200).await["user"]["id"],
            member["id"]
        );
    })
    .await;
}

#[tokio::test]
async fn redirect_cookie_expiry_provider_mismatch_and_denial() {
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        f.expect("POST", LIST, &admin, idp.config("campus", false), 200)
            .await;
        for target in [
            "https://evil.example",
            "//evil.example",
            "javascript:void(0)",
            "/\\evil.example",
            "https://name@evil.example",
        ] {
            assert_eq!(
                http()
                    .get(format!("{}/auth/oauth/campus/authorize", f.url))
                    .query(&[("redirectTo", target)])
                    .send()
                    .await
                    .unwrap()
                    .status(),
                400
            );
        }
        let a = start(f, "campus", Some(&admin), false).await;
        let url = approve(&a).await;
        assert_eq!(http().get(url).send().await.unwrap().status(), 400);
        let a = start(f, "campus", None, false).await;
        let mut url = approve(&a).await;
        url.set_path("/auth/oauth/other/callback");
        assert_eq!(
            http()
                .get(url)
                .header(header::COOKIE, a.cookie)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        let a = start(f, "campus", None, false).await;
        let mut url = Url::parse(&format!("{}/auth/oauth/campus/callback", f.url)).unwrap();
        url.query_pairs_mut()
            .append_pair("state", &a.state)
            .append_pair("error", "untrusted-upstream-details");
        let denied = callback(&a, &url).await;
        assert!(!denied.as_str().contains("untrusted"));
        assert!(!param(&denied, "error").is_empty());
        let ok = finish(f, "campus", None, false).await;
        let ticket = param(&ok, "ticket");
        f.state
            .cache
            .eval::<i32>(
                "return redis.call('EXPIRE',KEYS[1],0)",
                &[&format!("oauth:ticket:{ticket}")],
                &[],
            )
            .await
            .unwrap();
        exchange(f, &ticket, 400).await;
    })
    .await;
}

#[tokio::test]
async fn oidc_discovery_validates_rsa_ec_claims_and_userinfo_subject() {
    Mock::prepare_signers().await;
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        f.expect("POST", LIST, &admin, idp.config("oidc", true), 200)
            .await;
        for alg in [Algorithm::RS256, Algorithm::ES256] {
            idp.account(|a| a.alg = alg);
            let ok = finish(f, "oidc", None, false).await;
            assert!(
                !ok.query_pairs().any(|(k, _)| k == "error"),
                "签名算法 {alg:?} 返回错误 {:?}",
                ok.query_pairs()
                    .find(|(k, _)| k == "error")
                    .map(|(_, m)| m.into_owned())
            );
            let pair = exchange(f, &param(&ok, "ticket"), 200).await;
            assert_eq!(pair["user"]["email"], "member@idp.test");
        }
        for fault in [
            Fault::Nonce,
            Fault::Issuer,
            Fault::Audience,
            Fault::Expiry,
            Fault::Signature,
            Fault::Userinfo,
        ] {
            idp.account(|a| a.fault = fault);
            let denied = finish(f, "oidc", None, false).await;
            assert!(!param(&denied, "error").is_empty());
            assert!(!denied.as_str().contains("ticket="));
        }
        assert_eq!(
            users::Entity::find()
                .filter(users::Column::Email.eq("member@idp.test"))
                .all(f.state.db.orm())
                .await
                .unwrap()
                .len(),
            1
        );
    })
    .await;
}

/// 未验证邮箱只保存为外部资料；自动注册策略与已有身份的登录分别判断。
#[tokio::test]
async fn registration_policy_and_disabled_alternatives_are_enforced() {
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        idp.account(|a| a.verified = false);
        let mut config = idp.config("first", false);
        config["autoRegister"] = json!(false);
        let first = f.expect("POST", LIST, &admin, config, 200).await;
        assert!(param(&finish(f, "first", None, false).await, "error").contains("未开放自动注册"));
        let path = format!("{LIST}/{}", first["id"].as_str().unwrap());
        f.expect("PUT", &path, &admin, json!({"autoRegister":true}), 200)
            .await;
        let project = f
            .expect("GET", "/system/project", &admin, Value::Null, 200)
            .await;
        let project_path = format!("/system/project/{}", project["id"].as_str().unwrap());
        f.expect(
            "PUT",
            &project_path,
            &admin,
            json!({"registerConfig":{"allowRegister":false}}),
            200,
        )
        .await;
        assert!(param(&finish(f, "first", None, false).await, "error").contains("未开放自动注册"));
        f.expect(
            "PUT",
            &project_path,
            &admin,
            json!({"registerConfig":{"allowRegister":true}}),
            200,
        )
        .await;
        let result = finish(f, "first", None, false).await;
        let pair = exchange(f, &param(&result, "ticket"), 200).await;
        let user = pair["accessToken"].as_str().unwrap();
        assert!(
            pair["user"]["email"]
                .as_str()
                .unwrap()
                .ends_with("@users.invalid")
        );
        let second = f
            .expect("POST", LIST, &admin, idp.config("second", false), 200)
            .await;
        assert_eq!(
            param(&finish(f, "second", Some(user), false).await, "bound"),
            "1"
        );
        let toggle = format!("{LIST}/{}/toggle", second["id"].as_str().unwrap());
        f.expect("PUT", &toggle, &admin, json!({}), 200).await;
        f.expect("DELETE", &format!("{MINE}/first"), user, Value::Null, 400)
            .await;
        f.expect("PUT", &toggle, &admin, json!({}), 200).await;
        f.expect("DELETE", &format!("{MINE}/first"), user, Value::Null, 204)
            .await;
        let url = finish(f, "second", None, false).await;
        assert_eq!(
            exchange(f, &param(&url, "ticket"), 200).await["user"]["id"],
            pair["user"]["id"]
        );
    })
    .await;
}

/// 会话撤销和提供商替换必须使已经发出的绑定请求或登录票据失效。
#[tokio::test]
async fn in_flight_credentials_are_rechecked_before_committing_or_issuing() {
    isolated(async |f| {
        let idp = Mock::start().await;
        let admin = f.bootstrap().await;
        let provider = f
            .expect("POST", LIST, &admin, idp.config("school", false), 200)
            .await;
        let path = format!("{LIST}/{}", provider["id"].as_str().unwrap());
        let user = f.signup("member").await;
        let pair = f.login("member", "MemberPass128", false).await;
        let begun = start(
            f,
            "school",
            Some(pair["accessToken"].as_str().unwrap()),
            false,
        )
        .await;
        let raw: Value = serde_json::from_str(
            &f.state
                .cache
                .get(&format!("oauth:state:{}", begun.state))
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(raw["mode"], "bind");
        assert_eq!(raw["bindUserId"], user["id"]);
        assert!(raw["pkceVerifier"].is_string());
        f.expect(
            "POST",
            "/auth/logout",
            pair["accessToken"].as_str().unwrap(),
            json!({"refreshToken":pair["refreshToken"]}),
            204,
        )
        .await;
        let denied = callback(&begun, &approve(&begun).await).await;
        assert!(denied.query_pairs().any(|(k, _)| k == "error"));
        let normal = finish(f, "school", None, false).await;
        let ticket = param(&normal, "ticket");
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"clientId":"different-client"}),
            409,
        )
        .await;
        f.expect("PUT", &format!("{path}/toggle"), &admin, json!({}), 200)
            .await;
        exchange(f, &ticket, 401).await;
        f.expect("DELETE", &path, &admin, Value::Null, 204).await;
        f.expect("POST", LIST, &admin, idp.config("school", false), 200)
            .await;
        assert!(param(&finish(f, "school", None, false).await, "error").contains("旧提供商"));
    })
    .await;
}
