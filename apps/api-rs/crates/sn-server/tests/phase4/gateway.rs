use super::*;
#[tokio::test]
async fn platform_costs_round_up_and_streams_settle_after_disconnect() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let s = Scenario::new(f, 20).await;
        f.expect("POST", CHAT, &s.jwt, chat("chat-small", false), 200)
            .await;
        assert_eq!(s.balance(f).await, 17);
        let mut stream = f
            .client
            .post(format!("{}{CHAT}", f.url))
            .bearer_auth(&s.jwt)
            .json(&chat("chat-small", true))
            .send()
            .await
            .unwrap();
        assert_eq!(stream.status(), 200);
        assert!(
            std::str::from_utf8(&stream.chunk().await.unwrap().unwrap())
                .unwrap()
                .contains("Bifrost")
        );
        assert_eq!(s.balance(f).await, 17);
        drop(stream);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while s.balance(f).await != 14 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await
            }
        })
        .await
        .unwrap();
        policy(f, &s.admin, "openai", "reference", true, false, 2.0).await;
        let text = f
            .expect("POST", CHAT, &s.jwt, chat("reference", true), 200)
            .await;
        assert!(text.as_str().unwrap().contains("[DONE]"));
        assert_eq!(s.balance(f).await, 11);
        policy(f, &s.admin, "openai", "empty", true, false, 1.0).await;
        f.expect("POST", CHAT, &s.jwt, chat("empty", false), 200)
            .await;
        assert_eq!(s.balance(f).await, 11);
        f.expect(
            "PUT",
            &format!("/ai/balances/{}", s.user),
            &s.admin,
            json!({"delta":-11,"reason":"清零"}),
            200,
        )
        .await;
        f.expect("POST", CHAT, &s.jwt, chat("chat-small", false), 402)
            .await;
        policy(f, &s.admin, "openai", "chat-small", true, false, 0.0).await;
        f.expect("POST", CHAT, &s.jwt, chat("chat-small", false), 200)
            .await;
        assert_eq!(s.balance(f).await, 0);
        let logs = f
            .expect(
                "GET",
                "/ai/request-logs?page=2&pageSize=1&provider=openai&status=success",
                &s.admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(logs["total"], 5);
        assert_eq!(logs["data"].as_array().unwrap().len(), 1);
        let trace = format!(
            "/ai/request-logs/{}/trace",
            logs["data"][0]["id"].as_str().unwrap()
        );
        assert_eq!(
            f.expect("GET", &trace, &s.admin, Value::Null, 200).await["nodes"][0]["status"],
            "success"
        );
        f.expect(
            "GET",
            "/ai/request-logs/dashboard",
            &s.admin,
            Value::Null,
            200,
        )
        .await;
        assert!(
            mock.calls()
                .await
                .iter()
                .all(|c| c["direct"] == false && c.get("authorization").is_none())
        );
    })
    .await
}
#[tokio::test]
async fn personal_credentials_never_charge_platform_points() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let s = Scenario::new(f, 0).await;
        for p in ["openai", "anthropic", "gemini", "vertex"] {
            if p != "openai" {
                f.expect(
                    "POST",
                    "/ai/providers",
                    &s.admin,
                    json!({"provider":p,"allowByok":true}),
                    200,
                )
                .await;
                policy(f, &s.admin, p, "chat-small", true, true, 2.0).await;
            }
            let mut req = chat("chat-small", false);
            req["provider"] = json!(p);
            req["credentialMode"] = json!("byok");
            f.expect("POST", CHAT, &s.jwt, req.clone(), 400).await;
            let path = format!("/ai/my-keys/{p}");
            f.expect(
                "PUT",
                &path,
                &s.jwt,
                json!({"apiKey":"fixture-personal-secret"}),
                200,
            )
            .await;
            f.expect("POST", CHAT, &s.jwt, req.clone(), 200).await;
            let calls = mock.calls().await;
            let last = calls.last().unwrap();
            assert_eq!(last["authorization"], "Bearer fixture-personal-secret");
            assert_eq!(last["direct"], true);
            if p == "anthropic" {
                assert_eq!(last["anthropic"], "fixture-personal-secret")
            } else if p == "gemini" || p == "vertex" {
                assert_eq!(last["google"], "fixture-personal-secret")
            }
            f.expect("PUT", &path, &s.jwt, json!({"enabled":false}), 200)
                .await;
            f.expect("POST", CHAT, &s.jwt, req, 400).await;
            f.expect("DELETE", &path, &s.jwt, Value::Null, 204).await;
        }
        assert_eq!(s.balance(f).await, 0);
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM integral_logs WHERE user_id=$1")
            .bind(s.user)
            .fetch_one(&f.state.db.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    })
    .await
}

/// 管理员可测试尚未开放的模型；临时凭据仅随该次请求发送。
#[tokio::test]
async fn playground_presets_and_byok_search_use_the_selected_credential() {
    let mock = Upstream::start().await;
    mock.run(async |f|{
        let s=Scenario::new(f,0).await;
        let preset=f.expect("POST","/ai/preset",&s.admin,json!({"name":"说明","systemPrompt":"请标注来源","maxContext":1,"maxTokens":25}),200).await;
        let mut req=chat("reference",false);
        req["directApiKey"]=json!("temporary-private-key");
        req["presetId"]=preset["id"].clone();
        f.expect("POST","/ai/playground",&s.jwt,req.clone(),403).await;
        f.expect("POST","/ai/playground",&s.admin,req,200).await;
        let calls=mock.calls().await;
        assert_eq!(calls[0]["direct"],true);
        assert_eq!(calls[0]["body"]["messages"][0]["content"],"请标注来源");
        assert_eq!(calls[0]["body"]["max_tokens"],25);
        assert!(f.expect("GET","/ai/my-keys",&s.admin,Value::Null,200).await.as_array().unwrap().is_empty());
        f.expect("PUT","/ai/my-keys/openai",&s.jwt,json!({"apiKey":"private-search-key"}),200).await;
        let input=json!({"provider":"openai","model":"chat-small","credentialMode":"byok","query":"检索","context":["资料"]});
        let record=f.expect("POST","/ai-search/search",&s.jwt,input.clone(),200).await;
        assert_eq!(record["answer"],"Bifrost 验收回答");
        assert_eq!(mock.calls().await.last().unwrap()["authorization"],"Bearer private-search-key");
        assert_eq!(s.balance(f).await,0);
        assert!(f.expect("GET","/ai/my-keys",&s.jwt,Value::Null,200).await[0]["lastUsedAt"].is_string());
        policy(f,&s.admin,"openai","chat-small",true,false,1.0).await;
        f.expect("POST","/ai-search/search",&s.jwt,input,403).await;
        policy(f,&s.admin,"openai","chat-small",true,true,1.0).await;
        f.client.put(format!("{}/__test",mock.base)).bearer_auth(super::mock::MANAGEMENT).json(&json!({"allowDirectKeys":false})).send().await.unwrap().error_for_status().unwrap();
        let mut personal=chat("chat-small",true);personal["credentialMode"]=json!("byok");
        f.expect("POST",CHAT,&s.jwt,personal,400).await;
        assert_eq!(mock.calls().await.len(),2);
    }).await;
}

/// 并发请求复用行锁账本，余额只够一次消费时不会双扣或透支。
#[tokio::test]
async fn concurrent_platform_charges_do_not_overdraw() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let s = Scenario::new(f, 3).await;
        let (a, b) = tokio::join!(
            f.call("POST", CHAT, &s.jwt, chat("chat-small", false)),
            f.call("POST", CHAT, &s.jwt, chat("chat-small", false))
        );
        let mut statuses = [a.0, b.0];
        statuses.sort();
        assert_eq!(statuses, [200, 402]);
        assert_eq!(s.balance(f).await, 0);
        let ledger = f
            .expect(
                "GET",
                &format!("/ai/balances/{}/logs", s.user),
                &s.admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(ledger["total"], 2);
        assert_eq!(ledger["data"][0]["balanceBefore"], 3);
        assert_eq!(ledger["data"][0]["balanceAfter"], 0);
    })
    .await;
}

/// 对已由厂商计费的失败请求只扣明确报告的费用，并沿用积分向上取整规则。
#[tokio::test]
async fn explicitly_billed_failure_creates_one_ledger_entry() {
    let upstream = Upstream::start().await;
    upstream
        .run(async |f| {
            let s = Scenario::new(f, 5).await;
            let mut request = chat("chat-small", false);
            request["messages"][0]["content"] = json!("已计费的测试错误");
            f.expect("POST", CHAT, &s.jwt, request, 400).await;
            assert_eq!(s.balance(f).await, 4);
        })
        .await;
}
