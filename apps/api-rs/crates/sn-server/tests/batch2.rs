//! 在隔离的 PostgreSQL schema 和 Redis 前缀中验证桌面多端写入及跨实例消息投递。
mod support;
use serde_json::{Value, json};
use support::{Fixture, isolated};
use uuid::Uuid;

/// 从正常 HTTP 入口并发提交两个已读取相同基线的请求。
async fn race(f: &Fixture, path: &str, token: &str, a: Value, b: Value) {
    let (a, b) = tokio::join!(f.call("PUT", path, token, a), f.call("PUT", path, token, b));
    let mut status = [a.0, b.0];
    status.sort();
    assert_eq!(status, [200, 409], "{a:?} / {b:?}");
}

#[tokio::test]
async fn sync_deduplicates_canonical_payloads_and_rejects_stale_writes() {
    isolated(sync_scenario).await;
}

/// 覆盖旧备份、改名、数组顺序、有界保留和两个设备同时写入不同内容。
async fn sync_scenario(f: &Fixture) {
    let token = f.bootstrap().await;
    let path = "/tabs/user-data/sync";
    f.expect(
        "POST",
        "/tabs/desktop/user-limit",
        &token,
        json!({"maxSyncBackups":2}),
        200,
    )
    .await;
    let old = f
        .expect("PUT", path, &token, json!({"payload":{"first":true}}), 200)
        .await;
    let payload = json!({"items":{"z":2,"a":[1,2]}});
    let named = f
        .expect(
            "PUT",
            path,
            &token,
            json!({"name":"备份","payload":payload,"expectedLatestId":old["id"]}),
            200,
        )
        .await;
    let id = Uuid::parse_str(named["id"].as_str().unwrap()).unwrap();
    let read_hash = async || {
        sqlx::query_scalar::<_, String>("SELECT content_hash FROM user_data_syncs WHERE id=$1")
            .bind(id)
            .fetch_one(&f.state.db.pool)
            .await
            .unwrap()
    };
    let hash = read_hash().await;
    assert_eq!(hash.len(), 64);
    sqlx::query("UPDATE user_data_syncs SET content_hash=NULL WHERE id=$1")
        .bind(id)
        .execute(&f.state.db.pool)
        .await
        .unwrap();
    let repeat = f
        .expect(
            "PUT",
            path,
            &token,
            json!({"payload":{"items":{"a":[1,2],"z":2}},"expectedLatestId":id}),
            200,
        )
        .await;
    assert_eq!(repeat["id"], named["id"]);
    assert_eq!(repeat["name"], "备份");
    assert_eq!(hash, read_hash().await);
    let equivalent: Value = serde_json::from_str(r#"{"items":{"a":[1e0,2.0],"z":2.00}}"#).unwrap();
    let numeric = f
        .expect(
            "PUT",
            path,
            &token,
            json!({"payload":equivalent,"name":"备份","expectedLatestId":id}),
            200,
        )
        .await;
    assert_eq!(numeric["id"], id.to_string());
    assert!(repeat["lastSyncedAt"].as_str() > named["lastSyncedAt"].as_str());
    let items = f.expect("GET", path, &token, Value::Null, 200).await;
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[1]["id"], old["id"]);
    f.expect(
        "PUT",
        path,
        &token,
        json!({"payload":payload,"expectedLatestId":old["id"]}),
        409,
    )
    .await;
    let renamed = f
        .expect(
            "PUT",
            path,
            &token,
            json!({"payload":payload,"name":"另一份","expectedLatestId":id}),
            200,
        )
        .await;
    assert_ne!(renamed["id"], named["id"]);
    race(
        f,
        path,
        &token,
        json!({"payload":{"items":{"a":[2,1],"z":2}},"expectedLatestId":renamed["id"]}),
        json!({"payload":{"items":{"a":[3,1],"z":2}},"expectedLatestId":renamed["id"]}),
    )
    .await;
    assert_eq!(
        f.expect("GET", path, &token, Value::Null, 200)
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn desktop_versions_guard_both_scopes_and_implicit_demotion() {
    isolated(desktop_scenario).await;
}

/// 激活或切换默认项时，之前的布局也会递增版本；旧客户端可以继续省略前置条件。
async fn desktop_scenario(f: &Fixture) {
    let spec = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
    for (model, field) in [
        ("AdminDesktopInput", "expectedVersion"),
        ("UserDesktopInput", "expectedVersion"),
        ("Snapshot", "expectedLatestId"),
        ("Resource", "sha256"),
    ] {
        let schema = &spec["components"]["schemas"][model];
        assert!(schema["properties"].get(field).is_some());
        assert!(
            schema["required"]
                .as_array()
                .is_none_or(|required| !required.iter().any(|v| v == field))
        );
    }
    let token = f.bootstrap().await;
    f.signup("other-desktop").await;
    let other = f.login("other-desktop", "MemberPass128", false).await;
    let other = other["accessToken"].as_str().unwrap();
    for (scope, flag) in [("admin", "isActive"), ("user", "isDefault")] {
        let base = format!("/tabs/desktop/config/{scope}");
        let first = f
            .expect(
                "POST",
                &base,
                &token,
                json!({"name":"一","config":{},flag:true}),
                200,
            )
            .await;
        let path = format!("{base}/{}", first["id"].as_str().unwrap());
        // 来自其他用户的版本猜测不能泄露目标布局的存在或版本。
        f.expect(
            "PUT",
            &path,
            other,
            json!({"expectedVersion":0,"name":"无权更新"}),
            if scope == "user" { 404 } else { 403 },
        )
        .await;
        assert_eq!(first["version"], 1);
        race(
            f,
            &path,
            &token,
            json!({"name":"设备一","expectedVersion":1}),
            json!({"name":"设备二","expectedVersion":1}),
        )
        .await;
        let saved = f
            .expect(
                "PUT",
                &path,
                &token,
                json!({"config":{"legacy":true},flag:true}),
                200,
            )
            .await;
        assert_eq!(saved["version"], 3);
        let second = f
            .expect(
                "POST",
                &base,
                &token,
                json!({"name":"二","config":{},flag:true}),
                200,
            )
            .await;
        assert_eq!(second["version"], 1);
        let demoted = f.expect("GET", &path, &token, Value::Null, 200).await;
        assert_eq!(demoted["version"], 4);
        assert_eq!(demoted[flag], false);
        f.expect(
            "PUT",
            &path,
            &token,
            json!({"expectedVersion":3,flag:true}),
            409,
        )
        .await;
        assert_eq!(
            f.expect(
                "GET",
                &format!("{base}/{}", second["id"].as_str().unwrap()),
                &token,
                Value::Null,
                200
            )
            .await[flag],
            true
        );
    }
}

/// 在第二个独立 AppState 上打开真实 SSE 连接，落库、广播、定向和本地回环均经过网络。
#[tokio::test]
async fn redis_fans_out_once_to_two_instances_and_shutdown_closes_streams() {
    isolated(message_scenario).await;
}
async fn message_scenario(f: &Fixture) {
    use std::{net::SocketAddr, time::Duration};
    let token = f.bootstrap().await;
    let uid = f.state.jwt.verify_access(&token).unwrap().sub;
    let b = sn_server::AppState::new((*f.state.config).clone()).unwrap();
    b.initialize().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = sn_server::app(b.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let stop = b.shutdown.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap()
    });
    let open = async |base: &str| {
        f.client
            .get(format!("{base}/message/subscribe/{uid}"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
    };
    let mut local = open(&f.url).await;
    let mut remote = open(&origin).await;
    let first = f
        .expect(
            "POST",
            &format!("/message/send/{uid}"),
            &token,
            json!({"title":"定向","content":"同一收件箱"}),
            200,
        )
        .await;
    let next = f
        .expect(
            "POST",
            "/message/broadcast",
            &token,
            json!({"title":"广播","content":"所有实例"}),
            200,
        )
        .await;
    for stream in [&mut local, &mut remote] {
        let frames = tokio::time::timeout(Duration::from_secs(3), async {
            let mut data = Vec::new();
            while data.windows(2).filter(|v| *v == b"\n\n").count() < 2 {
                data.extend(stream.chunk().await.unwrap().expect("收到两条消息"));
            }
            String::from_utf8(data).unwrap()
        })
        .await
        .unwrap();
        for msg in [&first, &next] {
            assert_eq!(
                frames
                    .matches(&format!("id: {}", msg["id"].as_str().unwrap()))
                    .count(),
                1,
                "{frames}"
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(150), stream.chunk())
                .await
                .is_err()
        );
    }
    b.shutdown.cancel();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), remote.chunk())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    server.await.unwrap();
    b.drain().await;
    b.db.pool.close().await;
}

/// Redis 无法建立连接时，同实例仍可收发已提交消息，退避中的订阅任务可立即取消。
#[tokio::test]
async fn local_delivery_survives_redis_outage() {
    use axum::{body::Body, http::Request};
    use std::time::Duration;
    use tower::ServiceExt;
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let mut cfg = (*f.state.config).clone();
        cfg.redis_url = "redis://127.0.0.1:1/0".into();
        cfg.lazy_connect = true;
        let offline = sn_server::AppState::new(cfg).unwrap();
        offline.initialize().await.unwrap();
        let mut messages = offline.events.subscribe();
        let response = sn_server::app(offline.clone())
            .oneshot(
                Request::post("/message/broadcast")
                    .header("authorization", format!("Bearer {admin}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"title":"本地","content":"离线投递"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let message = messages.recv().await.unwrap();
        let stored: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM messages WHERE id=$1)")
            .bind(message.id)
            .fetch_one(&offline.db.pool)
            .await
            .unwrap();
        assert!(stored);
        assert!(messages.try_recv().is_err());
        tokio::time::timeout(Duration::from_secs(3), offline.drain())
            .await
            .unwrap();
        offline.db.pool.close().await;
    })
    .await;
}

/// 懒初始化被其他事务的咨询锁阻塞时，关机应取消等待并回收初始化使用的连接。
#[tokio::test]
async fn shutdown_cancels_a_blocked_lazy_initializer() {
    use std::time::Duration;
    isolated(async |f|{
        let mut blocker=f.state.db.pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(5152001)").execute(&mut *blocker).await.unwrap();
        let mut cfg=(*f.state.config).clone();
        let application=format!("batch2-init-{}",sn_core::new_id());
        let mut url=reqwest::Url::parse(&cfg.database_url).unwrap();
        url.query_pairs_mut().append_pair("application_name",&application);
        cfg.database_url=url.into();
        cfg.lazy_connect=true;cfg.auto_migrate=false;
        let other=sn_server::AppState::new(cfg).unwrap();
        other.initialize().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5),async{
            loop{
                let blocked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name=$1 AND wait_event='advisory')").bind(&application).fetch_one(&f.state.db.pool).await.unwrap();
                if blocked{break;}
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }).await.expect("应观察到该初始化连接正等待锁");
        tokio::time::timeout(Duration::from_secs(2),other.drain()).await.expect("停服不依赖其他实例释放锁");
        other.db.pool.close().await;
        blocker.rollback().await.unwrap();
    }).await;
}

/// 仅断开测试实例 B 的 Redis 转发连接，不干扰共享 Redis 上的其他测试或客户端。
#[tokio::test]
async fn subscriber_resumes_after_redis_connection_is_lost() {
    isolated(reconnect_scenario).await;
}

async fn reconnect_scenario(f: &Fixture) {
    use std::time::Duration;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::watch;
    let admin = f.bootstrap().await;
    let mut cfg = (*f.state.config).clone();
    let mut url = reqwest::Url::parse(&cfg.redis_url).unwrap();
    let target = (
        url.host_str().unwrap().to_owned(),
        url.port().unwrap_or(6379),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    url.set_host(Some("127.0.0.1")).unwrap();
    url.set_port(Some(listener.local_addr().unwrap().port()))
        .unwrap();
    cfg.redis_url = url.into();
    let (pause, paused) = watch::channel(false);
    let proxy = tokio::spawn(async move {
        let mut pipes = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_)=pipes.join_next(),if !pipes.is_empty()=>{},
                client=listener.accept()=>{
                    let (mut client,_)=client.unwrap();
                    let mut changed=paused.clone();
                    if *changed.borrow_and_update(){continue;}
                    let upstream=target.clone();
                    pipes.spawn(async move{
                        if let Ok(mut redis)=TcpStream::connect(upstream).await {
                            tokio::select!{
                                _=tokio::io::copy_bidirectional(&mut client,&mut redis)=>{},
                                _=changed.changed()=>{},
                            }
                        }
                    });
                }
            }
        }
    });
    let b = sn_server::AppState::new(cfg).unwrap();
    b.initialize().await.unwrap();
    let mut messages = b.events.subscribe();
    let client = deadpool_redis::redis::Client::open(f.state.config.redis_url.as_str()).unwrap();
    let mut control = client.get_multiplexed_async_connection().await.unwrap();
    let channel = format!("{}events:messages", f.state.config.redis_prefix);
    for (paused, count) in [(true, 1_usize), (false, 2_usize)] {
        pause.send(paused).unwrap();
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let (_, subscribers): (String, usize) = deadpool_redis::redis::cmd("PUBSUB")
                    .arg("NUMSUB")
                    .arg(&channel)
                    .query_async(&mut control)
                    .await
                    .unwrap();
                if subscribers == count {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("Redis 应观测到订阅断开并重新建立");
    }
    let restored = f
        .expect(
            "POST",
            "/message/broadcast",
            &admin,
            json!({"title":"已重连","content":"恢复跨实例投递"}),
            200,
        )
        .await;
    let event = tokio::time::timeout(Duration::from_secs(3), messages.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored["id"], event.id.to_string());
    b.drain().await;
    b.db.pool.close().await;
    proxy.abort();
    let _ = proxy.await;
}
