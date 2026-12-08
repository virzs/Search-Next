//! 在独立 schema 与 Redis 前缀中验证缓存命中、授权撤销、跨实例限流和搜索计划。
mod support;
use axum::{body::Body, extract::ConnectInfo, http::Request};
use serde_json::{Value, json};
use sn_core::error::AppError;
use sn_server::{
    app,
    modules::{auth::session, rbac::access::UserPermissions},
};
use support::{isolated, isolated_configured};
use tower::ServiceExt;
use uuid::Uuid;

/// 将鉴权器指向已关闭的独立数据库池，确保成功结果只能来自真实的 Redis。
#[tokio::test]
async fn warm_auth_needs_no_pg_and_mutations_take_effect_on_next_request() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let user = f.signup("batch-member").await;
        let token = f.login("batch-member", "MemberPass128", false).await;
        let jwt = token["accessToken"].as_str().unwrap();
        let id = Uuid::parse_str(user["id"].as_str().unwrap()).unwrap();
        let claims = f.state.jwt.verify_access(jwt).unwrap();
        let permission: Uuid = sqlx::query_scalar(
            "SELECT id FROM permissions WHERE code='GET:/users' AND deleted_at IS NULL",
        )
        .fetch_one(&f.state.db.pool)
        .await
        .unwrap();
        let role = f
            .expect(
                "POST",
                "/system/roles",
                &admin,
                json!({"code":"batch-reader","name":"查看","permissionIds":[permission]}),
                200,
            )
            .await;
        let path = format!("/users/{id}");
        f.expect("PUT", &path, &admin, json!({"roleIds":[role["id"]]}), 200)
            .await;
        f.expect("GET", "/users", jwt, Value::Null, 200).await;
        let ttl: i32 = f
            .state
            .cache
            .eval(
                "return redis.call('TTL',KEYS[1])",
                &[&format!("auth:state:{id}")],
                &[],
            )
            .await
            .unwrap();
        assert!((1..=120).contains(&ttl));
        let mut warm = f.state.clone();
        warm.db = sn_db::Database::new(&f.state.config.database_url, false).unwrap();
        warm.db.pool.close().await;
        session::authenticate(&warm, &claims).await.unwrap();
        UserPermissions::for_user(&warm, id)
            .await
            .unwrap()
            .require("GET:/users")
            .unwrap();
        // 模拟写事务提交后进程退出：热路径须拒绝旧快照，下一次冷读补发版本。
        f.state
            .cache
            .eval::<i64>("return redis.call('INCR',KEYS[1])", &["rbac:pending"], &[])
            .await
            .unwrap();
        assert!(UserPermissions::for_user(&warm, id).await.is_err());
        UserPermissions::for_user(&f.state, id).await.unwrap();
        assert!(!f.state.cache.exists("rbac:pending").await.unwrap());
        let account_key = format!("auth:state:{id}");
        let grant_key = format!("rbac:user:{id}");
        let prior_account = f.state.cache.get(&account_key).await.unwrap().unwrap();
        let prior_grant = f.state.cache.get(&grant_key).await.unwrap().unwrap();
        let epoch = f.state.cache.get("rbac:epoch").await.unwrap();
        f.expect(
            "PUT",
            &format!("/system/roles/{}", role["id"].as_str().unwrap()),
            &admin,
            json!({"permissionIds":[]}),
            200,
        )
        .await;
        assert_ne!(epoch, f.state.cache.get("rbac:epoch").await.unwrap());
        // 即使从旧请求还原两份旧值，全局版本仍应使旧角色授权失效。
        f.state
            .cache
            .set_ex(&account_key, &prior_account, 120)
            .await
            .unwrap();
        f.state
            .cache
            .set_ex(&grant_key, &prior_grant, 120)
            .await
            .unwrap();
        f.expect("GET", "/users", jwt, Value::Null, 403).await;
        f.expect(
            "PUT",
            "/users/me/password",
            jwt,
            json!({"oldPassword":"MemberPass128","newPassword":"NewPassword128"}),
            204,
        )
        .await;
        f.expect("GET", "/users/me", jwt, Value::Null, 401).await;
        let token = f.login("batch-member", "NewPassword128", false).await;
        let jwt = token["accessToken"].as_str().unwrap();
        let claims = f.state.jwt.verify_access(jwt).unwrap();
        let mut no_cache = f.state.clone();
        no_cache.cache = sn_cache::Cache::new("redis://127.0.0.1:1/0", "offline:").unwrap();
        session::authenticate(&no_cache, &claims).await.unwrap();
        f.expect(
            "PUT",
            &format!("{path}/enable"),
            &admin,
            json!({"enabled":false}),
            200,
        )
        .await;
        f.expect("GET", "/users/me", jwt, Value::Null, 401).await;
        assert!(matches!(
            session::authenticate(&no_cache, &claims).await,
            Err(AppError::Unauthorized)
        ));
        f.expect("GET", &path, &admin, Value::Null, 200).await;
    })
    .await
}

/// 登出后即使切换到不可达的 Redis，也必须依据持久撤销记录拒绝旧令牌。
#[tokio::test]
async fn revoked_access_token_stays_revoked_offline_or_after_eviction() {
    isolated(async |f| {
        f.bootstrap().await;
        let tokens = f.login("root-admin", "AdminPass128", true).await;
        let jwt = tokens["accessToken"].as_str().unwrap();
        let claims = f.state.jwt.verify_access(jwt).unwrap();
        f.expect(
            "POST",
            "/auth/logout",
            jwt,
            json!({"refreshToken":tokens["refreshToken"]}),
            204,
        )
        .await;
        let mut state = f.state.clone();
        state.cache = sn_cache::Cache::new("redis://127.0.0.1:1/0", "offline:").unwrap();
        assert!(matches!(
            session::authenticate(&state, &claims).await,
            Err(AppError::Unauthorized)
        ));
        f.state
            .cache
            .del(&format!("auth:blacklist:{}", claims.jti))
            .await
            .unwrap();
        f.expect("GET", "/users/me", jwt, Value::Null, 401).await;
    })
    .await
}

/// 验证账号归一化、跨登录入口计数、IP 维度锁定以及成功登录清除账号计数。
#[tokio::test]
async fn login_failures_lock_account_and_source_independently() {
    isolated_configured(
        None,
        |c| {
            c.trust_proxy = true;
            c.auth_login_max_failures = 3.try_into().unwrap();
            c.auth_login_lock_seconds = 3.try_into().unwrap();
        },
        async |f| {
            f.bootstrap().await;
            let attempt = async |path: &str, ip: &str, name: &str, password: &str| {
                f.client
                    .post(format!("{}{path}", f.url))
                    .header("x-real-ip", ip)
                    .json(&json!({"identifier":name,"password":password}))
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            };
            let (site, admin) = ("/auth/login", "/auth/admin/login");
            assert_eq!(
                attempt(site, "192.0.2.1", " ROOT-admin ", "wrong").await,
                401
            );
            assert_eq!(
                attempt(admin, "192.0.2.2", "root-admin", "wrong").await,
                401
            );
            assert_eq!(
                attempt(site, "192.0.2.3", "root-admin", "AdminPass128").await,
                200
            );
            for (ip, status) in [("192.0.2.4", 401), ("192.0.2.5", 401), ("192.0.2.6", 429)] {
                assert_eq!(attempt(admin, ip, "ROOT-admin", "wrong").await, status);
            }
            assert_eq!(
                attempt(site, "192.0.2.7", "root-admin", "AdminPass128").await,
                429
            );
            for (name, status) in [
                ("absent-one", 401),
                ("absent-two", 401),
                ("absent-three", 429),
            ] {
                assert_eq!(attempt(site, "192.0.2.9", name, "wrong").await, status);
            }
            assert_eq!(
                attempt(admin, "192.0.2.9", "Admin@example.test", "AdminPass128").await,
                429
            );
            tokio::time::sleep(std::time::Duration::from_millis(3050)).await;
            assert_eq!(
                attempt(admin, "192.0.2.9", "root-admin", "AdminPass128").await,
                200
            );
        },
    )
    .await
}

/// 两个独立路由实例共享 Redis 限额。Redis 故障时同一进程继续返回准确的配额响应头。
#[tokio::test]
async fn distributed_and_offline_limits_preserve_separate_auth_budget() {
    isolated(async |f| {
        let mut state = f.state.clone();
        let config = std::sync::Arc::make_mut(&mut state.config);
        config.rate_limit_per_minute = 10.try_into().unwrap();
        config.auth_rate_limit_per_minute = 2.try_into().unwrap();
        let call = async |router: axum::Router, path: &str| {
            let req = Request::post(path)
                .extension(ConnectInfo(
                    "192.0.2.18:2333".parse::<std::net::SocketAddr>().unwrap(),
                ))
                .body(Body::empty())
                .unwrap();
            router.oneshot(req).await.unwrap()
        };
        let a = app(state.clone());
        let b = app(state.clone());
        for (router, path, remaining) in [
            (a.clone(), "/auth/login/", "1"),
            (b.clone(), "/auth/admin/login", "0"),
        ] {
            let response = call(router, path).await;
            assert_ne!(response.status(), 429);
            assert_eq!(response.headers()["x-ratelimit-limit"], "2");
            assert_eq!(response.headers()["x-ratelimit-remaining"], remaining);
        }
        for path in ["/auth/register", "/auth/register/captcha"] {
            assert_eq!(call(a.clone(), path).await.status(), 429);
        }
        let general = call(b.clone(), "/health").await;
        assert_ne!(general.status(), 429);
        assert_eq!(general.headers()["x-ratelimit-limit"], "10");
        state.cache = sn_cache::Cache::new("redis://127.0.0.1:1/0", "offline:").unwrap();
        let local = app(state);
        for remaining in ["1", "0"] {
            let res = call(local.clone(), "/auth/login").await;
            assert_ne!(res.status(), 429);
            assert_eq!(res.headers()["x-ratelimit-remaining"], remaining);
        }
        assert_eq!(call(local, "/auth/register").await.status(), 429);
    })
    .await
}

/// 高频读取不消耗写入或登录配额，Redis 与进程内降级保持相同边界。
#[tokio::test]
async fn read_limits_are_shared_across_instances_and_separate_from_writes() {
    isolated(async |f| {
        for use_redis in [true, false] {
            let mut state = f.state.clone();
            let config = std::sync::Arc::make_mut(&mut state.config);
            config.rate_limit_use_redis = use_redis;
            config.read_rate_limit_per_minute = 4.try_into().unwrap();
            config.rate_limit_per_minute = 1.try_into().unwrap();
            config.auth_rate_limit_per_minute = 1.try_into().unwrap();
            let a = app(state.clone());
            let b = if use_redis { app(state) } else { a.clone() };
            let call = async |router: axum::Router, method: &str, path: &str| {
                router
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(path)
                            .extension(ConnectInfo(
                                "192.0.2.19:2333".parse::<std::net::SocketAddr>().unwrap(),
                            ))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap()
            };
            for (router, path, remaining) in [
                (a.clone(), "/users/me", "3"),
                (b.clone(), "/system/project/public", "2"),
                (a.clone(), "/users/me", "1"),
                (b.clone(), "/system/project/public", "0"),
            ] {
                let response = call(router, "GET", path).await;
                assert_ne!(response.status(), 429);
                assert_eq!(response.headers()["x-ratelimit-limit"], "4");
                assert_eq!(response.headers()["x-ratelimit-remaining"], remaining);
            }
            assert_eq!(call(a.clone(), "GET", "/users/me").await.status(), 429);
            assert_ne!(
                call(b.clone(), "POST", "/auth/admin/login").await.status(),
                429
            );
            assert_eq!(call(b, "POST", "/auth/admin/login").await.status(), 429);
        }
    })
    .await
}

/// 四种公开投影在 PostgreSQL 断开时都能命中缓存，配置变更后立即返回新值。
#[tokio::test]
async fn public_views_hit_redis_and_publish_configuration_changes() {
    isolated(public_config_scenario).await
}

/// 依次填充四项公开投影，再通过后台修改并重新读取。
async fn public_config_scenario(f: &support::Fixture) {
    let admin = f.bootstrap().await;
    let views = [
        "/system/project/public",
        "/tabs/search-engine/enabled",
        "/auth/oauth/providers",
        "/tabs/desktop/config/admin/active",
    ];
    let mut frozen = f.state.clone();
    frozen.db = sn_db::Database::new(&f.state.config.database_url, false).unwrap();
    frozen.db.pool.close().await;
    let frozen = app(frozen);
    for path in views {
        let expected = f.expect("GET", path, "", Value::Null, 200).await;
        let response = frozen
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
    }
    let project = f
        .expect(
            "POST",
            "/system/project",
            &admin,
            json!({"name":"批次一","turnstileConfig":{"enabled":false,"secretKey":"test-private"}}),
            200,
        )
        .await;
    assert_eq!(project["name"], "批次一");
    let read = async |path: &str| f.expect("GET", path, "", Value::Null, 200).await;
    let public = read(views[0]).await;
    assert_eq!(public["name"], "批次一");
    assert!(
        !f.state
            .cache
            .get("public:project")
            .await
            .unwrap()
            .unwrap()
            .contains("test-private")
    );
    let engine = f
        .expect(
            "POST",
            "/tabs/search-engine",
            &admin,
            json!({"name":"引擎","searchUrl":"https://example.test/?q={query}"}),
            200,
        )
        .await;
    assert_eq!(read(views[1]).await[0]["id"], engine["id"]);
    let ep = format!("/tabs/search-engine/{}", engine["id"].as_str().unwrap());
    f.expect(
        "PUT",
        &format!("{ep}/enable"),
        &admin,
        json!({"enabled":false}),
        200,
    )
    .await;
    assert_eq!(read(views[1]).await, json!([]));
    let provider=f.expect("POST","/system/oauth-providers",&admin,json!({"code":"sample","displayName":"测试提供商","protocol":"oidc","clientId":"example","issuerUrl":"https://example.test","pkceEnabled":true,"enabled":true}),200).await;
    assert_eq!(read(views[2]).await[0]["code"], "sample");
    f.expect(
        "DELETE",
        &format!(
            "/system/oauth-providers/{}",
            provider["id"].as_str().unwrap()
        ),
        &admin,
        Value::Null,
        204,
    )
    .await;
    assert_eq!(read(views[2]).await, json!([]));
    let desktop = f
        .expect(
            "POST",
            "/tabs/desktop/config/admin",
            &admin,
            json!({"name":"默认桌面","config":{},"isActive":true}),
            200,
        )
        .await;
    assert_eq!(read(views[3]).await["id"], desktop["id"]);
    f.expect(
        "PUT",
        &format!(
            "/tabs/desktop/config/admin/{}",
            desktop["id"].as_str().unwrap()
        ),
        &admin,
        json!({"name":"新桌面名称"}),
        200,
    )
    .await;
    assert_eq!(read(views[3]).await["name"], "新桌面名称");
}

/// 在真实统计信息和默认规划器设置下验证四个稀有子串命中 GIN 索引。
#[tokio::test]
async fn selective_search_uses_all_four_trigram_indexes_on_50000_rows() {
    isolated(search_plan_scenario).await
}

/// 对每张表实际发出管理端分页请求，并读取连接上的 PostgreSQL 查询计划。
async fn search_plan_scenario(f: &support::Fixture) {
    let admin = f.bootstrap().await;
    for (table, columns, fields, path) in [
        (
            "websites",
            "name,url",
            "name, 'https://example.test/' || i",
            "/tabs/website",
        ),
        ("apps", "name", "name", "/tabs/app"),
        (
            "wallpapers",
            "name,wallpaper_type",
            "name,'gradient'",
            "/tabs/desktop/wallpaper",
        ),
        (
            "users",
            "username,email",
            "name,'member' || i || '@example.test'",
            "/users",
        ),
    ] {
        // 批量数据仅写入本测试的 schema。VACUUM 合并 GIN 待处理列表并更新统计信息。
        let insert = format!(
                "INSERT INTO {table}(id,{columns})
                 SELECT ('01900000-0000-7000-8000-' || lpad(to_hex(i),12,'0'))::uuid, {fields}
                 FROM (SELECT i, CASE WHEN i=49321 THEN 'needle-%_literal' ELSE md5(i::text) END AS name
                       FROM generate_series(1,50000) i) seed"
            );
        sqlx::query(&insert)
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        sqlx::query(&format!("VACUUM ANALYZE {table}"))
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        let pattern = r"%needle-\%\_literal%";
        let filter = if table == "users" {
            ("keyword", r"needle-\%\_literal")
        } else {
            ("search", "needle-%_literal")
        };
        let page: Value = f
            .client
            .get(format!("{}{path}", f.url))
            .bearer_auth(&admin)
            .query(&[filter])
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(page["total"], 1, "{path}: {page}");
        // 从服务连接取出已准备的语句，核验真实计数和列表，而非硬编码一份近似查询。
        let mut held = Vec::new();
        let mut statements = std::collections::BTreeSet::new();
        let size = f.state.db.pool.size();
        for _ in 0..size {
            let mut conn = f.state.db.pool.acquire().await.unwrap();
            let cached = sqlx::query_scalar::<_,String>(
                    "SELECT statement FROM pg_prepared_statements WHERE position($1 in statement)>0 AND position('ILIKE' in statement)>0 AND statement LIKE 'SELECT %'"
                ).bind(format!(r#"FROM "{table}""#)).fetch_all(&mut *conn).await.unwrap();
            statements.extend(cached);
            if statements.len() == 2 {
                break;
            }
            held.push(conn);
        }
        drop(held);
        assert_eq!(statements.len(), 2, "{table} 的计数与列表");
        for sql in statements {
            let explain = format!("EXPLAIN (ANALYZE, FORMAT JSON) {sql}");
            let mut query = sqlx::query_scalar::<_, Value>(&explain).bind(pattern);
            if sql.contains(" LIMIT ") {
                query = query.bind(20_i64).bind(0_i64);
            }
            let plan = query.fetch_one(&f.state.db.pool).await.unwrap();
            assert!(
                plan.to_string()
                    .contains(&format!("{table}_live_search_trgm")),
                "{sql}: {plan}"
            );
        }
    }
}
