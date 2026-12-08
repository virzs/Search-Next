use super::{Scenario, Upstream, id, mock::RELAY_KEY};
use serde_json::{Value, json};
#[tokio::test]
async fn comfyui_relay_dispatch_ownership_callbacks_and_terminal_transitions() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let admin = f.bootstrap().await;
        let artist_user=f.signup("artist").await;
        f.signup("viewer").await;
        let artist = f.login("artist", "MemberPass128", false).await["accessToken"]
            .as_str()
            .unwrap()
            .to_owned();
        let viewer = f.login("viewer", "MemberPass128", false).await["accessToken"]
            .as_str()
            .unwrap()
            .to_owned();
        let url = "/ai/comfyui";
        let health = format!("{url}/relay/health");
        let cb = format!("{url}/relay/job/update");
        f.expect("POST", &health, "wrong", json!({"connected":true}), 401)
            .await;
        let heartbeat = f
            .client
            .post(format!("{}{health}", f.url))
            .header("X-Relay-Secret", RELAY_KEY)
            .json(&json!({"connected":true}))
            .send()
            .await
            .unwrap();
        assert_eq!(heartbeat.status(), 200);
        assert_eq!(
            f.expect("GET", &format!("{url}/health"), &artist, Value::Null, 200)
                .await["connected"],
            true
        );
        // 移除所有角色后，仍可创建两类绘图任务并查看本人结果。
        f.expect("PUT", &format!("/users/{}", id(&artist_user)), &admin, json!({"roleIds":[]}), 200).await;
        let first = f
            .expect(
                "POST",
                &format!("{url}/text2image"),
                &artist,
                json!({"prompt":"lake","width":512,"negativePrompt":"fog"}),
                200,
            )
            .await;
        let image = f
            .expect(
                "POST",
                &format!("{url}/image2image"),
                &artist,
                json!({"image":"data:image/png;base64,test","strength":0.4}),
                200,
            )
            .await;
        assert_eq!(first["status"], "queued");
        assert_eq!(image["jobType"], "image2image");
        let sent = mock.seen.jobs.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["params"]["negative_prompt"], "fog");
        assert_eq!(sent[0]["callbackBaseUrl"], f.url);
        assert_eq!(sent[1]["jobId"], image["id"]);
        let path = format!("{url}/job/{}", id(&first));
        f.expect("GET", &path, &viewer, Value::Null, 404).await;
        assert_eq!(
            f.expect("GET", &format!("{url}/queue"), &viewer, Value::Null, 200)
                .await["total"],
            0
        );
        assert_eq!(
            f.expect("GET", &format!("{url}/queue"), &admin, Value::Null, 200)
                .await["total"],
            2
        );
        let running = json!({"jobId":id(&first),"status":"running","progress":30});
        f.expect("POST", &cb, &artist, running.clone(), 401).await;
        f.expect("POST", &cb, RELAY_KEY, running, 200).await;
        f.expect(
            "POST",
            &cb,
            RELAY_KEY,
            json!({"jobId":id(&first),"status":"queued"}),
            409,
        )
        .await;
        let done = json!({"jobId":id(&first),"status":"completed","outputUrls":["https://example.test/result.png"],"progress":100});
        f.expect("POST", &cb, RELAY_KEY, done.clone(), 200).await;
        f.expect("POST", &cb, RELAY_KEY, done, 200).await;
        let row = f.expect("GET", &path, &artist, Value::Null, 200).await;
        assert_eq!(
            row["resultPayload"]["outputUrls"][0],
            "https://example.test/result.png"
        );
        f.expect(
            "POST",
            &cb,
            RELAY_KEY,
            json!({"jobId":id(&first),"status":"failed"}),
            409,
        )
        .await;
        f.expect(
            "POST",
            &cb,
            RELAY_KEY,
            json!({"jobId":id(&image),"status":"failed","errorMessage":"render failed"}),
            200,
        )
        .await;
        f.expect("GET", &format!("{url}/queue"), &artist, Value::Null, 403).await;
        f.expect(
            "POST",
            &format!("{url}/text2image"),
            &artist,
            json!({"prompt":"fail"}),
            503,
        )
        .await;
        let failed: i64 =
            sqlx::query_scalar("SELECT count(*) FROM ai_comfy_jobs WHERE status='failed'")
                .fetch_one(&f.state.db.pool)
                .await
                .unwrap();
        assert_eq!(failed, 2);
    }).await
}

#[tokio::test]
async fn search_history_uses_the_gateway_and_remains_private() {
    let mock = Upstream::start().await;
    mock.run(async |f|{
    let s=Scenario::new(f,12).await;
    f.expect("POST","/search-provider",&s.admin,json!({"name":"fixture","displayName":"Fixture","providerType":"generic","baseUrl":mock.url("/search"),"enabled":true,"isDefault":true}),200).await;
    let record=f.expect("POST","/ai-search/search",&s.jwt,json!({"query":"资料","providerName":"fixture","provider":"openai","model":"chat-small"}),200).await;
    assert_eq!(record["status"],"completed");assert_eq!(record["answer"],"Bifrost 验收回答");assert!(record["sources"].is_array());
    let res=f.client.post(format!("{}/ai-search/search",f.url)).bearer_auth(&s.jwt).json(&json!({"query":"流式","stream":true,"context":"来源"})).send().await.unwrap();
    let id=res.headers()["x-search-record-id"].to_str().unwrap().to_owned();assert!(res.text().await.unwrap().contains("[DONE]"));
    let path=format!("/ai-search/record/{id}");assert_eq!(f.expect("GET",&path,&s.jwt,Value::Null,200).await["status"],"completed");
    f.expect("GET",&path,&s.admin,Value::Null,404).await;assert_eq!(f.expect("GET","/ai-search/history",&s.jwt,Value::Null,200).await["total"],2);assert_eq!(s.balance(f).await,6);
 }).await
}
