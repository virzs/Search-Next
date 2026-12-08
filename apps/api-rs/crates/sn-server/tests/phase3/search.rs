use super::{WebFixture, id, support::isolated_with_origin};
use serde_json::{Value, json};
#[tokio::test]
async fn search_import_provider_defaults_probes_and_sync_retention() {
    let mock = WebFixture::start().await;
    isolated_with_origin(Some(mock.address), async |f| {
        let admin = f.bootstrap().await;
        let base = "/tabs/search-engine";
        let providers = "/search-provider";
        let sync = "/tabs/user-data/sync";
        let engine = f
            .expect(
                "POST",
                base,
                &admin,
                json!({"name":"Docs","searchUrl":"https://example.test/?q={query}","jsonpCode":""}),
                200,
            )
            .await;
        let bundle = f
            .expect("GET", &format!("{base}/export"), &admin, Value::Null, 200)
            .await;
        f.expect(
            "DELETE",
            &format!("{base}/{}", id(&engine)),
            &admin,
            Value::Null,
            204,
        )
        .await;
        assert_eq!(
            f.expect(
                "POST",
                &format!("{base}/import"),
                &admin,
                bundle.clone(),
                200
            )
            .await["restored"],
            1
        );
        assert_eq!(
            f.expect("POST", &format!("{base}/import"), &admin, bundle, 200)
                .await["updated"],
            1
        );
        f.expect(
            "PUT",
            &format!("{base}/{}/enable", id(&engine)),
            &admin,
            json!({"enabled":false}),
            200,
        )
        .await;
        assert_eq!(
            f.expect("GET", &format!("{base}/enabled"), "", Value::Null, 200)
                .await,
            json!([])
        );
        for _ in 0..2 {
            assert_eq!(
                f.expect(
                    "POST",
                    &format!("{providers}/seed/init"),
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
        }
        let custom=f.expect("POST",providers,&admin,json!({"name":"fixture","displayName":"Fixture","providerType":"generic","baseUrl":mock.url("/page"),"config":{"apiKey":"test-only"}}),200).await;
        let path = format!("{providers}/{}", id(&custom));
        f.expect(
            "PUT",
            &format!("{path}/set-default"),
            &admin,
            Value::Null,
            200,
        )
        .await;
        let def = f
            .expect("GET", &format!("{providers}/default"), "", Value::Null, 200)
            .await;
        assert_eq!(def["name"], "fixture");
        assert!(def.get("config").is_none());
        assert_eq!(
            f.expect(
                "GET",
                &format!("{providers}/name/FIXTURE"),
                &admin,
                Value::Null,
                200
            )
            .await["id"],
            custom["id"]
        );
        assert_eq!(
            f.expect("POST", &format!("{path}/test"), &admin, Value::Null, 200)
                .await["success"],
            true
        );
        assert_eq!(
            f.expect(
                "GET",
                &format!("{providers}/stats"),
                &admin,
                Value::Null,
                200
            )
            .await["usageCount"],
            1
        );
        let reset = f
            .expect(
                "POST",
                &format!("{providers}/seed/reset"),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(reset.as_array().unwrap().len(), 3);
        f.expect("GET", &path, &admin, Value::Null, 404).await;

        let u = f.signup("sync-user").await;
        let login = f.login("sync-user", "MemberPass128", false).await;
        let token = login["accessToken"].as_str().unwrap();
        f.expect(
            "POST",
            "/tabs/desktop/user-limit",
            &admin,
            json!({"maxSyncBackups":2,"maxSyncBytes":128}),
            200,
        )
        .await;
        f.expect(
            "PUT",
            sync,
            token,
            json!({"name":"big","payload":{"x":"x".repeat(160)}}),
            413,
        )
        .await;
        for n in 1..=3 {
            f.expect(
                "PUT",
                sync,
                token,
                json!({"name":format!("v{n}"),"payload":{"items":{"pkg":n}}}),
                200,
            )
            .await;
        }
        let list = f.expect("GET", sync, token, Value::Null, 200).await;
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["name"], "v3");
        assert_eq!(list[0]["itemCount"], 1);
        let backup = id(&list[0]);
        f.expect(
            "PUT",
            &format!("{sync}/{backup}/name"),
            token,
            json!({"name":"current"}),
            200,
        )
        .await;
        f.expect(
            "PUT",
            &format!("{sync}/{backup}/name"),
            &admin,
            json!({"name":"other user"}),
            404,
        )
        .await;
        f.expect("GET", &format!("{sync}/admin"), token, Value::Null, 403)
            .await;
        let stats = f
            .expect(
                "GET",
                &format!("{sync}/admin?search=sync-user"),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(stats["data"][0]["versions"], 2);
        let versions = f
            .expect(
                "GET",
                &format!("{sync}/admin/{}/versions", id(&u)),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert!(versions[0].get("payload").is_none());
        f.expect(
            "DELETE",
            &format!("{sync}/admin/versions/{backup}"),
            &admin,
            Value::Null,
            204,
        )
        .await;
        assert_eq!(
            f.expect("GET", sync, token, Value::Null, 200)
                .await
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let widget = f
            .expect(
                "POST",
                "/tabs/app",
                &admin,
                json!({"name":"Notes","version":"1.2"}),
                200,
            )
            .await;
        let role = f
            .expect(
                "POST",
                "/system/roles",
                &admin,
                json!({"name":"Quota","code":"sync-quota"}),
                200,
            )
            .await;
        // 叠加配额角色时保留注册账号的基础角色，桌面与同步操作分别校验接口权限。
        let me = f.expect("GET", "/users/me", token, Value::Null, 200).await;
        assert_eq!(me["roles"][0]["code"], "user");
        f.expect(
            "PUT",
            &format!("/users/{}", id(&u)),
            &admin,
            json!({"roleIds":[me["roles"][0]["id"], role["id"]]}),
            200,
        )
        .await;
        f.expect(
            "PUT",
            "/tabs/desktop/user-limit",
            &admin,
            json!({"roleId":role["id"],"maxSyncBytes":4096}),
            200,
        )
        .await;
        let layout =
            json!([{"type":format!("app:{}",id(&widget)),"children":[{"appId":widget["id"]}]}]);
        let payload = json!({"items":{"SEARCH_NEXT_DESKTOP_LIST":layout.to_string()}});
        let saved = f
            .expect("PUT", sync, token, json!({"payload":payload}), 200)
            .await;
        assert_eq!(saved["pluginSummary"][0]["count"], 2);
        assert_eq!(saved["pluginSummary"][0]["name"], "Notes");
        assert_eq!(saved["byteSize"], payload.to_string().len());
    }).await
}
