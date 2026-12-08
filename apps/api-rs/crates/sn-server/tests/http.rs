use std::{net::SocketAddr, num::NonZeroU32};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Method, Request, StatusCode},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sn_core::config::AppConfig;
use sn_server::{
    AppState, app,
    extractors::{AuthUser, OptionalAuthUser, ValidatedJson},
};
use tower::ServiceExt;
use uuid::Uuid;
use validator::Validate;

const ORIGIN: &str = "http://localhost:8133";

fn config() -> AppConfig {
    AppConfig {
        database_url: "postgres://test@127.0.0.1:1/test".into(),
        redis_url: "redis://127.0.0.1:1/0".into(),
        cors_origins: vec![ORIGIN.parse().unwrap()],
        setup_initialized: false,
        lazy_connect: true,
        auto_migrate: true,
        rate_limit_per_minute: NonZeroU32::new(120).unwrap(),
        bifrost_releases_feed_url: String::new(),
        ..AppConfig::from_env().unwrap()
    }
}

fn router() -> Router {
    app(AppState::new(config()).unwrap())
}

async fn json_get(
    app: &Router,
    path: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::get(path);
    for &(key, value) in headers {
        req = req.header(key, value);
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 2_000_000).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap(),
    )
}

#[tokio::test]
async fn health_accepts_trailing_slash_and_correlates_request_ids() {
    let app = router();
    for path in ["/health", "/health/", "/health/?detail=1"] {
        let (status, headers, json) = json_get(&app, path, &[]).await;
        assert_eq!(status, 200);
        assert_eq!(json["status"], "ok");
        assert_eq!(json["engine"], "rust");
        for key in ["sampleUuidV7", "requestId"] {
            assert_eq!(
                Uuid::parse_str(json[key].as_str().unwrap())
                    .unwrap()
                    .get_version_num(),
                7
            );
        }
        assert_eq!(json["requestId"], headers["x-request-id"].to_str().unwrap());
        assert!(json["version"].is_string() && json["timestamp"].is_string());
    }
    let (_, h, j) = json_get(&app, "/health", &[("x-request-id", "admin-probe")]).await;
    assert_eq!(h["x-request-id"], "admin-probe");
    assert_eq!(j["requestId"], "admin-probe");
}

#[tokio::test]
async fn request_id_enforces_character_and_length_bounds() {
    let app = router();
    let longest = "Az0._-".repeat(21) + "x9";
    for allowed in ["a", longest.as_str()] {
        let (_, headers, body) = json_get(&app, "/health", &[("x-request-id", allowed)]).await;
        assert_eq!(headers["x-request-id"], allowed);
        assert_eq!(body["requestId"], allowed);
    }
    for invalid in ["", "id with space", "id:value", "请求", &"a".repeat(129)] {
        let (_, headers, body) = json_get(&app, "/health", &[("x-request-id", invalid)]).await;
        let id = headers["x-request-id"].to_str().unwrap();
        assert_eq!(Uuid::parse_str(id).unwrap().get_version_num(), 7);
        assert_ne!(id, invalid);
        assert_eq!(body["requestId"], id);
    }
}

#[tokio::test]
async fn meta_setup_project_and_schema_match_admin_contract() {
    let app = router();
    for slash in ["", "/"] {
        let (status, _, j) = json_get(&app, &format!("/system/meta{slash}"), &[]).await;
        assert_eq!(status, 200);
        assert_eq!(j["idStrategy"], "uuidv7");
        assert_eq!(j["database"], "postgresql");
        assert_eq!(j["framework"], "axum");
        assert!(j["modules"].as_array().unwrap().iter().any(|m| m == "auth"));
        let (status, _, j) = json_get(&app, &format!("/openapi.json{slash}"), &[]).await;
        assert_eq!(status, 200);
        for path in [
            "/health",
            "/health/ready",
            "/setup/status",
            "/system/meta",
            "/system/project/public",
            "/doc",
            "/openapi.json",
        ] {
            assert!(j["paths"][path]["get"].is_object(), "{path}");
        }
    }
}

#[tokio::test]
async fn swagger_redirect_and_assets_survive_path_normalization() {
    let app = router();
    for (path, status) in [
        ("/doc", 303),
        ("/doc/", 200),
        ("/doc/swagger-ui.css", 200),
        ("/doc/swagger-initializer.js", 200),
        ("/", 404),
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{path}");
        if path == "/doc" {
            assert_eq!(response.headers()["location"], "/doc/");
        }
        if path == "/doc/swagger-initializer.js" {
            let script = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
            assert!(
                std::str::from_utf8(&script)
                    .unwrap()
                    .contains(r#""url": "../openapi.json""#)
            );
        }
    }
}

#[tokio::test]
async fn unavailable_dependencies_report_individual_failures_after_lazy_start() {
    let state = AppState::new(config()).unwrap();
    state.initialize().await.unwrap();
    let app = app(state);
    assert_eq!(json_get(&app, "/health/", &[]).await.0, 200);
    let (status, _, j) = json_get(&app, "/health/ready/", &[]).await;
    assert_eq!(status, 503);
    for name in ["postgres", "redis"] {
        let check = &j["checks"][name];
        assert_eq!(check["ok"], false);
        assert!(check["message"].as_str().is_some_and(|m| !m.is_empty()));
        assert!(check["latencyMs"].is_u64());
    }
}

#[tokio::test]
async fn errors_use_json_and_request_id() {
    let (status, h, j) = json_get(&router(), "/missing/", &[("x-request-id", "test-id")]).await;
    assert_eq!(status, 404);
    assert_eq!(h["content-type"], "application/json");
    assert_eq!(h["x-request-id"], "test-id");
    assert_eq!(
        j,
        json!({"statusCode":404,"code":"NOT_FOUND","message":"接口不存在","requestId":"test-id"})
    );
    let (status, _, j) = json_get(&router(), "/health", &[("content-length", "52428801")]).await;
    assert_eq!(status, 413);
    assert_eq!(j["code"], "PAYLOAD_TOO_LARGE");
}

#[tokio::test]
async fn cors_supports_preflight_and_static_cross_origin_access() {
    let app = router();
    let (_, headers, _) = json_get(&app, "/health/", &[("origin", ORIGIN)]).await;
    assert_eq!(headers["access-control-allow-origin"], ORIGIN);
    assert_eq!(headers["access-control-expose-headers"], "x-request-id");
    let (_, headers, _) = json_get(&app, "/health", &[("origin", "https://other.example")]).await;
    assert!(!headers.contains_key("access-control-allow-origin"));
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/setup/status/")
        .header("origin", ORIGIN)
        .header("access-control-request-method", "GET")
        .header(
            "access-control-request-headers",
            "authorization,x-request-id",
        )
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(request).await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["access-control-allow-origin"], ORIGIN);
    for method in ["GET", "HEAD", "PUT", "PATCH", "POST", "DELETE", "OPTIONS"] {
        assert!(
            res.headers()["access-control-allow-methods"]
                .to_str()
                .unwrap()
                .split(',')
                .any(|m| m.trim() == method)
        );
    }
    for header in ["authorization", "content-type", "accept", "x-request-id"] {
        assert!(
            res.headers()["access-control-allow-headers"]
                .to_str()
                .unwrap()
                .contains(header)
        );
    }
    let res = app
        .oneshot(
            Request::get("/static/file")
                .header("origin", ORIGIN)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
    assert_eq!(
        res.headers()["cross-origin-resource-policy"],
        "cross-origin"
    );
}

fn limited_router(trust_proxy: bool) -> Router {
    let mut cfg = config();
    cfg.read_rate_limit_per_minute = NonZeroU32::new(1).unwrap();
    cfg.trust_proxy = trust_proxy;
    app(AppState::new(cfg).unwrap())
}

async fn limited_request(app: &Router, peer: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut req =
        Request::get("/health").extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    for &(name, value) in headers {
        req = req.header(name, value);
    }
    app.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn untrusted_forwarding_headers_do_not_change_the_peer_limit() {
    let app = limited_router(false);
    assert_eq!(
        limited_request(&app, "127.0.0.1:123", &[("x-forwarded-for", "192.0.2.1")]).await,
        200
    );
    assert_eq!(
        limited_request(
            &app,
            "127.0.0.1:456",
            &[("x-forwarded-for", "192.0.2.2"), ("x-real-ip", "::1")]
        )
        .await,
        429
    );
    assert_eq!(
        limited_request(&app, "127.0.0.2:456", &[("x-forwarded-for", "192.0.2.1")]).await,
        200
    );
}

#[tokio::test]
async fn trusted_proxy_uses_first_valid_forwarded_ip_then_real_ip_then_peer() {
    let app = limited_router(true);
    let peer = "127.0.0.1:123";
    let chain = [
        ("x-forwarded-for", "unknown, 2001:db8::1, 192.0.2.2"),
        ("x-real-ip", "192.0.2.3"),
    ];
    assert_eq!(limited_request(&app, peer, &chain).await, 200);
    assert_eq!(
        limited_request(&app, peer, &[("x-forwarded-for", "2001:db8::1")]).await,
        429
    );
    assert_eq!(
        limited_request(&app, peer, &[("x-forwarded-for", "192.0.2.2")]).await,
        200
    );
    assert_eq!(
        limited_request(
            &app,
            peer,
            &[("x-forwarded-for", "unknown"), ("x-real-ip", "192.0.2.3")]
        )
        .await,
        200
    );
    assert_eq!(
        limited_request(&app, peer, &[("x-real-ip", "192.0.2.3")]).await,
        429
    );
    assert_eq!(
        limited_request(&app, peer, &[("x-real-ip", "192.0.2.4")]).await,
        200
    );
    assert_eq!(
        limited_request(
            &app,
            peer,
            &[("x-forwarded-for", "unknown"), ("x-real-ip", "unknown")]
        )
        .await,
        200
    );
    assert_eq!(limited_request(&app, peer, &[]).await, 429);
}

#[tokio::test]
async fn auth_and_validation_extractors_reject_invalid_input() {
    #[derive(Deserialize, Validate)]
    #[serde(rename_all = "camelCase")]
    struct Input {
        #[validate(length(min = 1))]
        name: String,
    }
    let state = AppState::new(config()).unwrap();
    let app =
        Router::new()
            .route(
                "/required",
                get(|AuthUser(claims): AuthUser| async move { claims.sub.to_string() }),
            )
            .route(
                "/optional",
                get(|OptionalAuthUser(user): OptionalAuthUser| async move {
                    user.is_some().to_string()
                }),
            )
            .route(
                "/input",
                post(|ValidatedJson(input): ValidatedJson<Input>| async move { input.name }),
            )
            .with_state(state);
    for (path, auth, expected) in [
        ("/required", None, 401),
        ("/optional", None, 200),
        ("/optional", Some("Bearer invalid"), 401),
    ] {
        let mut req = Request::get(path);
        if let Some(header) = auth {
            req = req.header("authorization", header);
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), expected);
    }
    for (body, expected) in [
        ("{", 400),
        (r#"{"name":""}"#, 422),
        (r#"{"name":"demo"}"#, 200),
    ] {
        let req = Request::post("/input")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), expected);
    }
}
