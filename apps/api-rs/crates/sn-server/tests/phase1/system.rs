use super::support::isolated;
use serde_json::{Value, json};
#[tokio::test]
async fn public_project_and_schema() {
    isolated(async |f|{
    let a=f.bootstrap().await;
    f.expect("POST","/system/project",&a,json!({"turnstileConfig":{"enabled":true,"siteKey":"public","secretKey":"private-test-value"}}),200).await;
    let p=f.expect("GET","/system/project/public/","",Value::Null,200).await;
    assert_eq!(p["turnstile"]["siteKey"],"public");assert!(!p.to_string().contains("private-test-value"));assert!(p["turnstile"].get("secretKey").is_none());
}).await
}

#[tokio::test]
async fn legal_publication_history_and_confirmations() {
    isolated(async |f|{
        let admin=f.bootstrap().await;
        let draft="/system/legal-documents/terms/draft";
        assert!(f.expect("GET",draft,&admin,Value::Null,200).await.is_null());
        let doc=json!({"title":{"zh-CN":"服务条款"},"content":{"zh-CN":"第一版内容"},"changeSummary":"初版"});
        let first=f.expect("PUT",draft,&admin,doc.clone(),200).await;
        let pubpath="/system/legal-documents/terms/publish";
        let published=f.expect("POST",pubpath,&admin,json!({"requiresReconfirmation":true}),200).await;
        assert_eq!(published["id"],first["id"]);assert_eq!(published["consentVersion"],1);
        let consent=json!({"docType":"terms","revisionId":first["id"]});
        f.expect("POST","/auth/register","",json!({"username":"signed","email":"signed@example.test","password":"Signed128","legalConfirmations":[consent],"locale":"zh-CN"}),200).await;
        let logged=f.login("signed","Signed128",false).await;let token=logged["accessToken"].as_str().unwrap();
        let status="/system/legal-documents/confirmation-status";let confirm="/system/legal-documents/confirmations";
        assert_eq!(f.expect("GET",status,token,Value::Null,200).await[0]["confirmed"],true);
        for (n,reconfirm) in [(2,false),(3,true)]{
            let mut next=doc.clone();next["content"]["zh-CN"]=json!(format!("内容 {n}"));
            f.expect("PUT",draft,&admin,next,200).await;
            let rev=f.expect("POST",pubpath,&admin,json!({"requiresReconfirmation":reconfirm}),200).await;
            assert_eq!(rev["consentVersion"],n);
            assert_eq!(f.expect("GET",status,token,Value::Null,200).await[0]["confirmed"],!reconfirm);
        }
        f.expect("POST",confirm,token,json!({"legalConfirmations":[consent]}),409).await;
        let public=f.expect("GET","/system/legal-documents/public/terms","",Value::Null,200).await;
        let body=json!({"legalConfirmations":[{"docType":"terms","revisionId":public["id"]}]});
        for _ in 0..2{let saved=f.expect("POST",confirm,token,body.clone(),200).await;assert_eq!(saved[0]["confirmationCount"],2);assert_eq!(saved[0]["firstSource"],"register");assert_eq!(saved[0]["lastSource"],"in_app");}
        assert_eq!(f.expect("GET",status,token,Value::Null,200).await[0]["confirmed"],true);
        assert_eq!(f.expect("GET","/system/legal-documents/public/versions","",Value::Null,200).await[0]["consentVersion"],3);
        assert_eq!(f.expect("GET","/system/legal-documents/terms/history",&admin,Value::Null,200).await["total"],3);
        let old=f.expect("GET",&format!("/system/legal-documents/terms/history/{}",first["id"].as_str().unwrap()),&admin,Value::Null,200).await;
        assert_eq!(old["content"]["zh-CN"],"第一版内容");
    }).await
}

#[tokio::test]
async fn notices_message_delivery_sse_and_broadcast_receipts() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let user = f.signup("inbox").await;
        f.expect(
            "PUT",
            &format!("/users/{}", user["id"].as_str().unwrap()),
            &admin,
            json!({"roleIds":[]}),
            200,
        )
        .await;
        let session = f.login("inbox", "MemberPass128", false).await;
        let token = session["accessToken"].as_str().unwrap();
        let notices = "/system/notices";
        let notice = json!({"title":"公告","content":"内容"});
        let active = f.expect("POST", notices, &admin, notice.clone(), 200).await;
        for filter in [
            json!({"enabled":false}),
            json!({"effectiveStart":"2099-01-01T00:00:00Z"}),
            json!({"effectiveEnd":"2000-01-01T00:00:00Z"}),
        ] {
            let mut v = notice.clone();
            v.as_object_mut()
                .unwrap()
                .extend(filter.as_object().unwrap().clone());
            f.expect("POST", notices, &admin, v, 200).await;
        }
        assert_eq!(
            f.expect("GET", notices, &admin, Value::Null, 200).await["total"],
            4
        );
        let filtered = f
            .expect(
                "GET",
                "/system/notices/inbox?noticeKey=other-audience",
                token,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(filtered["total"], 0);
        for (path, bearer) in [
            ("/system/notices/inbox", token),
            ("/system/notices/public", ""),
        ] {
            assert_eq!(
                f.expect("GET", path, bearer, Value::Null, 200).await["total"],
                1
            );
        }
        let path = format!("{notices}/{}", active["id"].as_str().unwrap());
        f.expect("GET", &path, &admin, Value::Null, 200).await;
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"title":"修改","content":"新内容"}),
            200,
        )
        .await;
        f.expect("DELETE", &path, &admin, Value::Null, 204).await;
        f.expect("GET", &path, &admin, Value::Null, 404).await;
        let root = f.expect("GET", "/users/me", &admin, Value::Null, 200).await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let user_id = user["id"].as_str().unwrap();
        f.expect(
            "GET",
            &format!("/message/subscribe/{root}"),
            token,
            Value::Null,
            403,
        )
        .await;
        let mut stream = f
            .client
            .get(format!("{}/message/subscribe/{user_id}", f.url))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(stream.status(), 200);
        assert_eq!(stream.headers()["content-type"], "text/event-stream");
        let mut admin_stream = f
            .client
            .get(format!("{}/message/subscribe/{user_id}", f.url))
            .bearer_auth(&admin)
            .send()
            .await
            .unwrap();
        assert_eq!(admin_stream.status(), 200);
        let body = json!({"title":"站内信","content":"新消息","payload":{"source":"test"}});
        let private = f
            .expect(
                "POST",
                &format!("/message/send/{user_id}"),
                &admin,
                body.clone(),
                200,
            )
            .await;
        let bytes = tokio::time::timeout(std::time::Duration::from_secs(3), stream.chunk())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let event = std::str::from_utf8(&bytes).unwrap();
        assert!(event.contains("event: message"));
        assert!(event.contains(private["id"].as_str().unwrap()));
        let admin_event =
            tokio::time::timeout(std::time::Duration::from_secs(3), admin_stream.chunk())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        assert!(
            std::str::from_utf8(&admin_event)
                .unwrap()
                .contains(private["id"].as_str().unwrap())
        );
        drop(admin_stream);
        let broadcast = f
            .expect("POST", "/message/broadcast", &admin, body, 200)
            .await;
        assert_eq!(
            f.expect("GET", "/message/latest", token, Value::Null, 200)
                .await["id"],
            broadcast["id"]
        );
        assert_eq!(
            f.expect("GET", "/message/unread", token, Value::Null, 200)
                .await["unread"],
            2
        );
        for row in [&private, &broadcast] {
            f.expect(
                "POST",
                &format!("/message/read/{}", row["id"].as_str().unwrap()),
                token,
                Value::Null,
                200,
            )
            .await;
        }
        assert_eq!(
            f.expect("GET", "/message/unread", token, Value::Null, 200)
                .await["unread"],
            0
        );
        assert_eq!(
            f.expect("GET", "/message/unread", &admin, Value::Null, 200)
                .await["unread"],
            1
        );
        let list = f
            .expect("GET", "/message/list", token, Value::Null, 200)
            .await;
        assert!(
            list["data"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["isRead"] == true)
        );
        f.expect(
            "POST",
            notices,
            &admin,
            json!({"title":"未发布的标题","content":"仅管理员可见","enabled":false}),
            200,
        )
        .await;
        // 前面的广播也可能在途。读取到 resync，并确保未发布内容没有经实时通道泄露。
        let frames = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let mut frames = String::new();
            while !frames.contains("event: resync") {
                let bytes = stream.chunk().await.unwrap().unwrap();
                frames.push_str(&String::from_utf8_lossy(&bytes));
            }
            frames
        })
        .await
        .unwrap();
        assert!(!frames.contains("未发布的标题") && !frames.contains("仅管理员可见"));
        drop(stream);
    })
    .await
}

#[tokio::test]
async fn versions_release_publications_and_optional_services() {
    isolated(async |f|{
        let a=f.bootstrap().await;
        let base="/system/versions";let mut v=json!({"version":"1.0.0","title":"初版","platform":"web"});
        let record=f.expect("POST",base,&a,v.clone(),200).await;let path=format!("{base}/{}",record["id"].as_str().unwrap());
        assert_eq!(f.expect("GET","/system/versions/latest?platform=web","",Value::Null,200).await["id"],record["id"]);
        f.expect("GET",&path,&a,Value::Null,200).await;
        v["forceUpdate"]=json!(true);assert_eq!(f.expect("PUT",&path,&a,v,200).await["forceUpdate"],true);
        assert_eq!(f.expect("GET",base,&a,Value::Null,200).await["total"],1);f.expect("DELETE",&path,&a,Value::Null,204).await;
        let candidates="/system/versions/release-candidates";
        f.expect("GET",candidates,&a,Value::Null,400).await;
        f.expect("POST","/system/project",&a,json!({"releaseConfig":{"repositoryUrl":"https://github.com/example/search-next"}}),200).await;
        let release=json!({"githubReleaseId":42,"tagName":"v1","title":"发布","content":"说明","releaseUrl":"https://github.com/example/search-next/releases/tag/v1","releasePublishedAt":"2026-01-01T00:00:00Z"});
        f.state.cache.set_ex("release:candidates:example/search-next",&json!([release]).to_string(),120).await.unwrap();
        assert_eq!(f.expect("GET",candidates,&a,Value::Null,200).await,json!([release]));
        let base="/system/versions/release-publications";let mut v=release;v["component"]=json!("web");v["version"]=json!("1.0.0");
        let publication=f.expect("POST",base,&a,v.clone(),200).await;let path=format!("{base}/{}",publication["id"].as_str().unwrap());
        f.expect("POST",base,&a,v.clone(),409).await;f.expect("GET",&path,&a,Value::Null,200).await;
        v["title"]=json!("更新说明");f.expect("PUT",&path,&a,v,200).await;
        assert_eq!(f.expect("GET",&format!("{base}/latest?component=web"),"",Value::Null,200).await["title"],"更新说明");
        assert_eq!(f.expect("GET",&format!("{base}/public"),"",Value::Null,200).await["total"],1);
        assert_eq!(f.expect("GET",base,&a,Value::Null,200).await["total"],1);
        f.expect("DELETE",&path,&a,Value::Null,204).await;f.expect("GET",&path,&a,Value::Null,404).await;
        f.expect("POST","/system/email/send",&a,json!({"to":"recipient@example.test","subject":"测试","content":"测试"}),503).await;
    }).await
}

#[tokio::test]
async fn openapi_documents_all_handlers_and_their_parameters() {
    isolated(async |f| {
        let spec = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
        fn refs(node: &Value, doc: &Value) {
            match node {
                Value::Object(map) => {
                    if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                        assert!(
                            doc.pointer(reference.strip_prefix('#').unwrap()).is_some(),
                            "missing {reference}"
                        );
                    }
                    for value in map.values() {
                        refs(value, doc);
                    }
                }
                Value::Array(arr) => {
                    for value in arr {
                        refs(value, doc);
                    }
                }
                _ => {}
            }
        }
        refs(&spec, &spec);
        assert_eq!(spec["servers"][0]["url"], ".");
        let paths = spec["paths"].as_object().unwrap();
        let mut operation_ids = std::collections::HashSet::new();
        for (path, methods) in paths {
            for operation in methods.as_object().unwrap().values() {
                assert!(
                    operation_ids.insert(operation["operationId"].as_str().unwrap()),
                    "{path}"
                );
                for segment in path
                    .split('/')
                    .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
                {
                    let params = operation["parameters"].as_array().unwrap();
                    assert!(
                        params.iter().any(|p| p["in"] == "path"
                            && p["name"] == segment
                            && p["required"] == true),
                        "{path} {segment}"
                    );
                }
            }
        }
        assert!(operation_ids.len() >= 85);
        assert_eq!(
            spec["components"]["securitySchemes"]["bearerAuth"]["scheme"],
            "bearer"
        );
    })
    .await
}

#[tokio::test]
async fn invalid_query_and_path_return_correlated_json_errors() {
    isolated(async |f| {
        let token = f.bootstrap().await;
        for path in ["/users/not-a-uuid", "/users?page=invalid"] {
            let response = f
                .client
                .get(format!("{}{path}", f.url))
                .bearer_auth(&token)
                .header("x-request-id", "bad-input")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 400);
            let json: Value = response.json().await.unwrap();
            assert_eq!(json["code"], "BAD_REQUEST");
            assert_eq!(json["requestId"], "bad-input");
        }
    })
    .await
}

/// 跨用户订阅在空闲时也要复查超管身份。降为普通账号后，仍可使用原会话订阅本人。
#[tokio::test]
async fn cross_user_subscription_ends_after_super_admin_role_is_removed() {
    use std::time::Duration;
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let root = f.expect("GET", "/users/me", &admin, Value::Null, 200).await;
        let second = f.expect("POST", "/users", &admin, json!({
            "username":"delegate", "email":"delegate@example.test", "password":"Delegate128",
            "roleIds":[root["roles"][0]["id"]]
        }), 200).await;
        let session = f.login("delegate", "Delegate128", false).await;
        let token = session["accessToken"].as_str().unwrap();
        let subscribe = |user: &Value| {
            f.client
                .get(format!(
                    "{}/message/subscribe/{}",
                    f.url,
                    user["id"].as_str().unwrap()
                ))
                .bearer_auth(token)
                .timeout(Duration::from_secs(30))
                .send()
        };
        let cross_user = subscribe(&root).await.unwrap();
        assert_eq!(cross_user.status(), 200);
        let user_path = format!("/users/{}", second["id"].as_str().unwrap());
        f.expect("PUT", &user_path, &admin, json!({"roleIds":[]}), 200)
            .await;
        assert_eq!(subscribe(&root).await.unwrap().status(), 403);
        assert_eq!(subscribe(&second).await.unwrap().status(), 200);
        let body = tokio::time::timeout(Duration::from_secs(23), cross_user.text())
            .await
            .expect("失去超管身份后应在定时复核时结束跨用户订阅")
            .unwrap();
        assert!(!body.contains("event: message"));
    })
    .await;
}
