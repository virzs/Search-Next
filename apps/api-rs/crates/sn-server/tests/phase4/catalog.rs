use super::*;
#[tokio::test]
async fn live_provider_pool_models_and_user_keys_are_isolated() {
    let mock = Upstream::start().await;
    mock.run(async |f|{
    let s=Scenario::new(f,0).await;
    let status=f.expect("GET","/ai/status",&s.admin,Value::Null,200).await;assert_eq!(status["allowDirectKeys"],true);
    let p="/ai/providers/openai";let row=f.expect("GET",p,&s.admin,Value::Null,200).await;
    assert_eq!(row["keyCount"],1);assert!(!row.to_string().contains("platform-test-secret"));
    let key=f.expect("POST",&format!("{p}/keys"),&s.admin,json!({"name":"备用","value":"another-private-key","weight":2,"models":["chat-small"]}),200).await;
    let path=format!("{p}/keys/{}",key["id"].as_str().unwrap());
    let updated=f.expect("PUT",&path,&s.admin,json!({"name":"有限模型","weight":3}),200).await;
    assert_eq!(updated["models"],json!(["chat-small"]));
    assert_eq!(updated["weight"].as_f64(),Some(3.0));assert_eq!(updated["keyPreview"],key["keyPreview"]);
    f.expect("DELETE",&path,&s.admin,Value::Null,204).await;
    let models=f.expect("GET","/ai/models?provider=openai&enabled=false&search=reference",&s.admin,Value::Null,200).await;
    assert_eq!(models["total"],1);assert_eq!(models["data"][0]["contextWindow"],32768);
    let cat=f.expect("GET","/ai/catalog",&s.jwt,Value::Null,200).await;assert_eq!(cat.as_array().unwrap().len(),1);
    f.expect("POST",CHAT,&s.jwt,chat("reference",false),403).await;
    let path="/ai/my-keys/openai";let plain="personal-very-private-key";
    f.expect("PUT",path,&s.jwt,json!({"apiKey":plain,"baseUrl":"http://localhost"}),400).await;
    let bound=f.expect("PUT",path,&s.jwt,json!({"apiKey":plain,"label":"我的"}),200).await;
    assert!(!bound.to_string().contains(plain));
    let stored:String=sqlx::query_scalar("SELECT api_key_encrypted FROM user_ai_keys WHERE user_id=$1").bind(s.user).fetch_one(&f.state.db.pool).await.unwrap();
    assert!(stored.starts_with("v1:")&&!stored.contains(plain));
    assert!(f.expect("GET","/ai/my-keys",&s.admin,Value::Null,200).await.as_array().unwrap().is_empty());
    assert_eq!(f.expect("GET","/ai/catalog",&s.jwt,Value::Null,200).await[0]["hasUserKey"],true);
    f.expect("PUT",p,&s.admin,json!({"allowByok":false}),200).await;
    f.expect("PUT",path,&s.jwt,json!({"apiKey":plain}),403).await;
    f.expect("DELETE",p,&s.admin,Value::Null,204).await;
    assert!(f.expect("GET","/ai/my-keys",&s.jwt,Value::Null,200).await.as_array().unwrap().is_empty());
    assert!(f.expect("GET","/ai/catalog",&s.jwt,Value::Null,200).await.as_array().unwrap().is_empty());
 }).await
}
#[tokio::test]
async fn unavailable_gateway_does_not_block_the_service() {
    super::support::isolated_configured(
        None,
        |c| c.bifrost_base_url = "http://127.0.0.1:1".into(),
        async |f| {
            let a = f.bootstrap().await;
            assert_eq!(
                f.expect("GET", "/ai/status", &a, Value::Null, 200).await["connected"],
                false
            );
            f.expect("GET", "/ai/models", &a, Value::Null, 503).await;
            f.expect("GET", "/users/me", &a, Value::Null, 200).await;
            f.expect("GET", "/health/ready", "", Value::Null, 200).await;
        },
    )
    .await
}

/// 旧中转入口退出路由，用户推理要求本站会话与精确接口授权。
#[tokio::test]
async fn retired_gateway_and_consumer_routes_are_absent() {
    super::support::isolated(async |f| {
        let doc = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
        for path in [
            "/ai/v1/models",
            "/ai/v1/chat/completions",
            "/ai/consumer-keys",
        ] {
            assert!(doc["paths"].get(path).is_none());
        }
        f.expect("POST", CHAT, "", chat("chat-small", false), 401)
            .await;
    })
    .await
}

#[tokio::test]
async fn existing_gateway_preserves_its_only_provider_and_accepts_nil_lists() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        for path in ["/ai/models", "/ai/request-logs"] {
            let page = f.expect("GET", path, &admin, Value::Null, 200).await;
            assert_eq!(page["data"], json!([]));
            assert_eq!(page["total"], 0);
        }
        let created = f
            .expect(
                "POST",
                "/ai/providers",
                &admin,
                json!({"provider":"openai"}),
                200,
            )
            .await;
        let detail = f
            .expect("GET", "/ai/providers/openai", &admin, Value::Null, 200)
            .await;
        for row in [created, detail] {
            assert_eq!(row["keyCount"], 0);
            assert_eq!(row["keys"], json!([]));
        }
        let list = f
            .expect("GET", "/ai/providers", &admin, Value::Null, 200)
            .await;
        assert_eq!(list["total"], 1);
        assert_eq!(list["data"][0]["provider"], "openai");
        assert_eq!(list["data"][0]["enabled"], true);
        assert_eq!(list["data"][0]["keyCount"], 0);
        assert_eq!(seed_marker(f).await, Some(json!({"version": 1})));
        f.expect("DELETE", "/ai/providers/openai", &admin, Value::Null, 204)
            .await;
        let empty = f
            .expect("GET", "/ai/providers", &admin, Value::Null, 200)
            .await;
        assert_eq!(empty["data"], json!([]));
        assert_eq!(empty["total"], 0);
    })
    .await;
}

async fn seed_marker(f: &Fixture) -> Option<Value> {
    sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'ai_providers_default_seeded' AND deleted_at IS NULL")
        .fetch_optional(&f.state.db.pool).await.unwrap()
}

const DEFAULTS: [&str; 5] = ["openai", "anthropic", "deepseek", "gemini", "openrouter"];

fn assert_seeded(page: &Value) {
    assert_eq!(page["total"], 5);
    let rows = page["data"].as_array().unwrap();
    let names: Vec<_> = rows
        .iter()
        .map(|row| row["provider"].as_str().unwrap())
        .collect();
    assert_eq!(names, DEFAULTS);
    for row in rows {
        assert_eq!(row["enabled"], false);
        assert_eq!(row["allowByok"], false);
        assert_eq!(row["keyCount"], 0);
        assert!(row["displayName"].is_string());
    }
}

#[tokio::test]
async fn concurrent_first_lists_seed_once_and_respect_later_deletions() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        let path = "/ai/providers";
        assert!(seed_marker(f).await.is_none());
        let (first, second) = tokio::join!(
            f.expect("GET", path, &admin, Value::Null, 200),
            f.expect("GET", path, &admin, Value::Null, 200)
        );
        assert_seeded(&first);
        assert_seeded(&second);
        assert_eq!(seed_marker(f).await, Some(json!({"version": 1})));
        for (index, provider) in DEFAULTS.iter().enumerate() {
            f.expect(
                "DELETE",
                &format!("{path}/{provider}"),
                &admin,
                Value::Null,
                204,
            )
            .await;
            let page = f.expect("GET", path, &admin, Value::Null, 200).await;
            assert_eq!(page["total"], DEFAULTS.len() - index - 1);
            assert!(
                page["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|row| row["provider"] != *provider)
            );
        }
    })
    .await;
}

#[tokio::test]
async fn failed_gateway_requests_leave_initialization_retryable() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        for request in [
            json!({"method":"GET"}),
            json!({"method":"POST","provider":"anthropic"}),
        ] {
            f.client
                .put(format!("{}/__test", mock.base))
                .bearer_auth(super::mock::MANAGEMENT)
                .json(&json!({"failNextProviderRequest": request}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            f.expect("GET", "/ai/providers", &admin, Value::Null, 503)
                .await;
            assert!(seed_marker(f).await.is_none());
            f.expect("GET", "/health/ready", "", Value::Null, 200).await;
        }
        let page = f
            .expect("GET", "/ai/providers", &admin, Value::Null, 200)
            .await;
        assert_seeded(&page);
        assert_eq!(seed_marker(f).await, Some(json!({"version": 1})));
    })
    .await;
}

#[tokio::test]
async fn provider_presets_create_in_order_and_preserve_existing_policies() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        let presets = "/ai/providers/presets";
        let batch = "/ai/providers/presets/batch";
        let recommended = json!(["openai", "anthropic", "deepseek", "gemini", "openrouter"]);
        f.expect(
            "POST",
            "/ai/providers",
            &admin,
            json!({"provider":"presets"}),
            400,
        )
        .await;
        f.expect(
            "POST",
            batch,
            &admin,
            json!({"providers":["openai","unknown"]}),
            400,
        )
        .await;
        f.expect("POST", batch, &admin, json!({"allow_byok":true}), 400)
            .await;
        let initial = f.expect("GET", presets, &admin, Value::Null, 200).await;
        let rows = initial["items"].as_array().unwrap();
        assert_eq!(rows.len(), 14);
        assert!(rows.iter().all(|p| p["exists"] == false));
        let ids = rows
            .iter()
            .filter(|p| p["recommended"] == true)
            .map(|p| &p["provider"])
            .collect::<Vec<_>>();
        assert_eq!(json!(ids), recommended);
        assert_eq!(rows[0]["category"], "global");
        assert!(rows[0].get("baseUrl").is_none());
        let first = f.expect("POST", batch, &admin, json!({}), 200).await;
        assert_eq!(first, json!({"created":recommended,"skipped":[],"total":5}));
        let repeat = f
            .expect("POST", batch, &admin, json!({"providers":[]}), 200)
            .await;
        assert_eq!(
            repeat,
            json!({"created":[],"skipped":recommended,"total":5})
        );

        let input =
            json!({"providers":["qwen","openai","qwen","minimax"],"enabled":true,"allowByok":true});
        let selected = f.expect("POST", batch, &admin, input.clone(), 200).await;
        assert_eq!(
            selected,
            json!({"created":["qwen","minimax"],"skipped":["openai"],"total":3})
        );
        let repeat = f.expect("POST", batch, &admin, input, 200).await;
        assert_eq!(
            repeat,
            json!({"created":[],"skipped":["qwen","openai","minimax"],"total":3})
        );
        let qwen = f
            .expect("GET", "/ai/providers/qwen", &admin, Value::Null, 200)
            .await;
        assert_eq!(
            qwen["baseUrl"],
            "https://dashscope.aliyuncs.com/compatible-mode/v1"
        );
        assert_eq!(qwen["baseProviderType"], "openai");
        assert_eq!(qwen["displayName"], "通义千问 (阿里云百炼)");
        assert_eq!(qwen["sortOrder"], 100);
        assert_eq!(qwen["enabled"], true);
        assert_eq!(qwen["allowByok"], true);
        let openai = f
            .expect("GET", "/ai/providers/openai", &admin, Value::Null, 200)
            .await;
        assert!(openai["customProviderConfig"].is_null());
        assert_eq!(openai["enabled"], false);
        assert_eq!(openai["allowByok"], false);
        let list = f.expect("GET", presets, &admin, Value::Null, 200).await;
        for row in list["items"].as_array().unwrap() {
            let expected = row["recommended"] == true
                || row["provider"] == "qwen"
                || row["provider"] == "minimax";
            assert_eq!(row["exists"], expected);
        }
    })
    .await;
}

#[tokio::test]
async fn racing_batches_keep_the_creators_policy() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        let batch = "/ai/providers/presets/batch";
        let (closed, open) = tokio::join!(
            f.expect("POST", batch, &admin, json!({"providers":["qwen"]}), 200),
            f.expect(
                "POST",
                batch,
                &admin,
                json!({"providers":["qwen"],"enabled":true,"allowByok":true}),
                200
            ),
        );
        let created = json!({"created":["qwen"],"skipped":[],"total":1});
        let skipped = json!({"created":[],"skipped":["qwen"],"total":1});
        let enabled = open == created;
        if enabled {
            assert_eq!(closed, skipped);
        } else {
            assert_eq!(closed, created);
            assert_eq!(open, skipped);
        }
        let row = f
            .expect("GET", "/ai/providers/qwen", &admin, Value::Null, 200)
            .await;
        assert_eq!(row["enabled"], enabled);
        assert_eq!(row["allowByok"], enabled);
    })
    .await;
}

#[tokio::test]
async fn keyless_catalogue_filters_rates_and_syncs_pricing() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        f.expect(
            "POST",
            "/ai/providers",
            &admin,
            json!({"provider":"openai"}),
            200,
        )
        .await;
        policy(f, &admin, "openai", "reference", true, false, 1.0).await;
        let path = "/ai/models?provider=openai";
        let page = f.expect("GET", path, &admin, Value::Null, 200).await;
        assert_eq!(page["total"], 3);
        let rows = page["data"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r["model"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["reference", "chat-small", "empty"]
        );
        assert_eq!(rows[0]["contextWindow"], 32768);
        assert_eq!(rows[0]["inputCostPerToken"].as_f64(), Some(0.0001));
        sqlx::query(
            "INSERT INTO ai_model_policies(id, provider, model)
             VALUES ($1,'openai','container'), ($2,'openai','retired-detail')",
        )
        .bind(Uuid::now_v7())
        .bind(Uuid::now_v7())
        .execute(&f.state.db.pool)
        .await
        .unwrap();
        let page = f.expect("GET", path, &admin, Value::Null, 200).await;
        assert_eq!(page["total"], 4);
        assert!(
            page["data"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["model"] == "container")
        );
        let sync = f
            .expect("POST", "/ai/models/sync", &admin, Value::Null, 200)
            .await;
        assert_eq!(
            sync,
            json!({"synced":true,"message":"模型与计价目录已同步"})
        );
        let stats = f
            .client
            .get(format!("{}/__test", mock.base))
            .bearer_auth(super::mock::MANAGEMENT)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(stats["syncs"], 1);
    })
    .await;
}

#[tokio::test]
async fn gateway_versions_cache_refresh_and_degrade_offline() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        let path = "/ai/status?refresh=true";
        let fresh = f.expect("GET", path, &admin, Value::Null, 200).await;
        assert_eq!(fresh["currentVersion"], "v2.7.0");
        assert_eq!(fresh["latestVersion"], "v2.8.0");
        assert_eq!(fresh["hasUpdate"], true);
        assert_eq!(
            fresh["releaseUrl"],
            "https://github.com/maximhq/bifrost/releases/tag/transports%2Fv2.8.0"
        );
        chrono::DateTime::parse_from_rfc3339(fresh["versionCheckedAt"].as_str().unwrap()).unwrap();
        f.client
            .put(format!("{}/__test", mock.base))
            .bearer_auth(super::mock::MANAGEMENT)
            .json(&json!({"feedAvailable":false,"gatewayVersion":{"version":"v2.7.0"}}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let cached = f
            .expect("GET", "/ai/status", &admin, Value::Null, 200)
            .await;
        assert_eq!(cached["versionCheckedAt"], fresh["versionCheckedAt"]);
        assert_eq!(cached["hasUpdate"], true);
        let key = "ai:bifrost:latest_release";
        let ttl: i64 = f
            .state
            .cache
            .eval("return redis.call('TTL',KEYS[1])", &[key], &[])
            .await
            .unwrap();
        assert!((43190..=43200).contains(&ttl));
        let offline = f.expect("GET", path, &admin, Value::Null, 200).await;
        assert_eq!(offline["connected"], true);
        assert!(offline["latestVersion"].is_null());
        assert_eq!(offline["hasUpdate"], false);
        for (mock_version, expected) in [
            (json!({"plain":"v2.7.1"}), json!("v2.7.1")),
            (Value::Null, Value::Null),
        ] {
            f.client
                .put(format!("{}/__test", mock.base))
                .bearer_auth(super::mock::MANAGEMENT)
                .json(&json!({"gatewayVersion":mock_version}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            let status = f
                .expect("GET", "/ai/status", &admin, Value::Null, 200)
                .await;
            assert_eq!(status["currentVersion"], expected);
            assert_eq!(status["connected"], true);
        }
    })
    .await;
}
