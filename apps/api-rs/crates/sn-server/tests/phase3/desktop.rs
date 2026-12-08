use super::{id, support::isolated};
use serde_json::{Value, json};
#[tokio::test]
async fn desktop_activation_quota_default_ownership_and_themes() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let user = f.signup("member").await;
        let session = f.login("member", "MemberPass128", false).await;
        let mine = session["accessToken"].as_str().unwrap();
        let a = "/tabs/desktop/config/admin";
        let u = "/tabs/desktop/config/user";
        let lim = "/tabs/desktop/user-limit";
        f.expect("POST", a, mine, json!({"name":"no","config":{}}), 403)
            .await;
        let one = f
            .expect(
                "POST",
                a,
                &admin,
                json!({"name":"One","config":{"pages":[]},"isActive":true}),
                200,
            )
            .await;
        let two = f
            .expect("POST", a, &admin, json!({"name":"Two","config":{}}), 200)
            .await;
        let (p1, p2) = (
            format!("{a}/{}/active", id(&one)),
            format!("{a}/{}/active", id(&two)),
        );
        let (r1, r2) = tokio::join!(
            f.call("PUT", &p1, &admin, Value::Null),
            f.call("PUT", &p2, &admin, Value::Null)
        );
        assert_eq!((r1.0, r2.0), (200, 200));
        let records = f.expect("GET", a, &admin, Value::Null, 200).await;
        assert_eq!(
            records["data"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["isActive"] == true)
                .count(),
            1
        );
        f.expect("GET", &format!("{a}/active"), "", Value::Null, 200)
            .await;
        f.expect("POST", lim, &admin, json!({"maxDesktopConfigs":2}), 200)
            .await;
        assert_eq!(
            f.expect("GET", &format!("{lim}/public"), mine, Value::Null, 200)
                .await["maxDesktopConfigs"],
            2
        );
        let first = f
            .expect(
                "POST",
                u,
                mine,
                json!({"name":"My desktop","config":{}}),
                200,
            )
            .await;
        let (v1, v2) = tokio::join!(
            f.call("POST", u, mine, json!({"name":"A","config":{}})),
            f.call("POST", u, mine, json!({"name":"B","config":{}}))
        );
        let (good, denied) = if v1.0 == 200 { (v1, v2) } else { (v2, v1) };
        assert_eq!((good.0, denied.0), (200, 409));
        f.expect(
            "PUT",
            &format!("{u}/{}/default", id(&good.1)),
            mine,
            Value::Null,
            200,
        )
        .await;
        assert_eq!(
            f.expect("GET", &format!("{u}/default"), mine, Value::Null, 200)
                .await["id"],
            good.1["id"]
        );
        f.expect(
            "GET",
            &format!("{u}/{}", id(&first)),
            &admin,
            Value::Null,
            404,
        )
        .await;
        let role = f
            .expect(
                "POST",
                "/system/roles",
                &admin,
                json!({"name":"Premium","code":"premium"}),
                200,
            )
            .await;
        // 叠加配额角色时保留注册账号的基础角色，桌面与同步操作分别校验接口权限。
        let me = f.expect("GET", "/users/me", mine, Value::Null, 200).await;
        assert_eq!(me["roles"][0]["code"], "user");
        f.expect(
            "PUT",
            &format!("/users/{}", id(&user)),
            &admin,
            json!({"roleIds":[me["roles"][0]["id"], role["id"]]}),
            200,
        )
        .await;
        f.expect(
            "PUT",
            lim,
            &admin,
            json!({"roleId":role["id"],"maxDesktopConfigs":3}),
            200,
        )
        .await;
        f.expect("POST", u, mine, json!({"name":"Third","config":{}}), 200)
            .await;
        f.expect(
            "DELETE",
            &format!("{u}/{}", id(&first)),
            mine,
            Value::Null,
            204,
        )
        .await;
        let categories = "/tabs/desktop/theme-config-category";
        let themes = "/tabs/desktop/theme-config";
        let category = f
            .expect("POST", categories, &admin, json!({"name":"Calm"}), 200)
            .await;
        let t=f.expect("POST",themes,&admin,json!({"name":"Ocean","lightConfig":{"color":"blue"},"darkConfig":{"color":"navy"},"categoryId":category["id"]}),200).await;
        let path = format!("{themes}/{}", id(&t));
        assert_eq!(
            f.expect("GET", &path, &admin, Value::Null, 200).await["darkConfig"]["color"],
            "navy"
        );
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"name":"Sky","darkConfig":null}),
            200,
        )
        .await;
        assert!(f.expect("GET", &path, &admin, Value::Null, 200).await["darkConfig"].is_null());
        f.expect("PUT", &format!("{path}/toggle"), &admin, Value::Null, 200)
            .await;
        assert!(
            f.expect("GET", &format!("{themes}/active"), "", Value::Null, 200)
                .await
                .as_array()
                .unwrap()
                .is_empty()
        );
        f.expect("DELETE", &path, &admin, Value::Null, 204).await;
        f.expect("GET", &path, &admin, Value::Null, 404).await;
    }).await
}
