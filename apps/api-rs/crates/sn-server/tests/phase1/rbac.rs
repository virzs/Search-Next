use super::support::isolated;
use serde_json::{Value, json};

/// 内置普通角色的授权对现有会话立即生效，超管始终通过角色标记取得完整权限。
#[tokio::test]
async fn builtin_roles_protect_identity_and_apply_default_role_grants() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let roles = f.expect("GET", "/system/roles/list", &admin, Value::Null, 200).await;
        let role_path = |code: &str| {
            let role = roles.as_array().unwrap().iter().find(|r| r["code"] == code).unwrap();
            format!("/system/roles/{}", role["id"].as_str().unwrap())
        };
        let user = role_path("user");
        let root = role_path("system_admin");
        let permissions = f.expect("GET", &format!("{root}/permissions"), &admin, Value::Null, 200).await;
        let read = permissions.as_array().unwrap().iter().find(|p| p["code"] == "GET:/users").unwrap();
        for attempt in [
            json!({}),
            json!({"name": "改名"}),
            json!({"code": "other"}),
            json!({"permissionIds": [read["id"]]}),
        ] {
            f.expect("PUT", &root, &admin, attempt, 403).await;
        }
        f.expect("DELETE", &root, &admin, Value::Null, 403).await;
        let links: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM role_permissions
             WHERE role_id = (SELECT id FROM roles WHERE code = 'system_admin' AND deleted_at IS NULL)",
        )
            .fetch_one(&f.state.db.pool).await.unwrap();
        assert_eq!(links, 0);

        let assigned = format!("{user}/permissions");
        let defaults = f.expect("GET", &assigned, &admin, Value::Null, 200).await;
        assert_eq!(defaults.as_array().unwrap().len(), 25);
        f.signup("default-member").await;
        let login = f.login("default-member", "MemberPass128", false).await;
        let token = login["accessToken"].as_str().unwrap();
        f.expect("GET", "/users", token, Value::Null, 403).await;
        let update = json!({
            "code": "user",
            "name": "注册用户",
            "description": "可查询用户列表",
            "permissionIds": [read["id"]],
        });
        let saved = f.expect("PUT", &user, &admin, update, 200).await;
        assert_eq!(saved["name"], "注册用户");
        assert_eq!(saved["description"], "可查询用户列表");
        f.expect("GET", "/users", token, Value::Null, 200).await;

        f.expect("PUT", &user, &admin, json!({"code":"other","permissionIds":[]}), 403).await;
        f.expect("DELETE", &user, &admin, Value::Null, 403).await;
        assert_eq!(f.expect("GET", &user, &admin, Value::Null, 200).await["code"], "user");
        assert_eq!(f.expect("GET", &assigned, &admin, Value::Null, 200).await, json!([read]));
        let default_ids: Vec<_> = defaults.as_array().unwrap().iter().map(|p| &p["id"]).collect();
        f.expect("PUT", &user, &admin, json!({"permissionIds":default_ids}), 200).await;
        f.expect("GET", "/users", token, Value::Null, 403).await;
    }).await;
}

#[tokio::test]
async fn roles_permissions_users_and_integral_changes_take_effect_immediately() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let me = f.expect("GET", "/users/me", &admin, Value::Null, 200).await;
        assert_eq!(me["isSuperAdmin"], true);
        let own = format!("/users/{}", me["id"].as_str().unwrap());
        f.expect("DELETE", &own, &admin, Value::Null, 400).await;
        f.expect(
            "PUT",
            &format!("{own}/enable"),
            &admin,
            json!({"enabled":false}),
            409,
        )
        .await;
        let root_role = me["roles"][0]["id"].as_str().unwrap();
        f.expect(
            "DELETE",
            &format!("/system/roles/{root_role}"),
            &admin,
            Value::Null,
            403,
        )
        .await;
        let user = f
            .expect(
                "POST",
                "/users",
                &admin,
                json!({"username":"reader","email":"reader@example.test","password":"Reader128"}),
                200,
            )
            .await;
        let path = format!("/users/{}", user["id"].as_str().unwrap());
        let session = f.login("reader", "Reader128", false).await;
        let bearer = session["accessToken"].as_str().unwrap();
        f.expect("GET", "/users", bearer, Value::Null, 403).await;
        f.expect(
            "POST",
            "/auth/admin/login",
            "",
            json!({"username":"reader","password":"Reader128"}),
            403,
        )
        .await;
        let tree = f
            .expect("GET", "/system/permissions/tree", &admin, Value::Null, 200)
            .await;
        let group = tree
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["code"] == "users")
            .unwrap();
        let accounts = group["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["code"] == "users.accounts")
            .unwrap();
        let read = accounts["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["code"] == "GET:/users")
            .unwrap();
        let builtin = format!("/system/permissions/{}", read["id"].as_str().unwrap());
        f.expect("DELETE", &builtin, &admin, Value::Null, 403).await;
        f.expect(
            "PUT",
            &builtin,
            &admin,
            json!({"code":"renamed","name":"查看账号","parentId":group["id"]}),
            403,
        )
        .await;
        let perm =
            json!({"code":"user.sample","name":"测试权限","nodeType":1,"parentId":group["id"]});
        let custom = f
            .expect("POST", "/system/permissions", &admin, perm.clone(), 200)
            .await;
        let cp = format!("/system/permissions/{}", custom["id"].as_str().unwrap());
        f.expect("GET", &cp, &admin, Value::Null, 200).await;
        let mut updated = perm;
        updated["name"] = json!("已改名");
        f.expect("PUT", &cp, &admin, updated, 200).await;
        let mut role =
            json!({"code":"reader","name":"只读角色","permissionIds":[read["id"],custom["id"]]});
        let created = f
            .expect("POST", "/system/roles", &admin, role.clone(), 200)
            .await;
        let rid = created["id"].as_str().unwrap();
        let rp = format!("/system/roles/{rid}");
        for endpoint in [
            "/system/roles",
            "/system/roles/list",
            &rp,
            &format!("{rp}/permissions"),
        ] {
            f.expect("GET", endpoint, &admin, Value::Null, 200).await;
        }
        f.expect(
            "PUT",
            &path,
            &admin,
            json!({"roleIds":[rid],"integralDelta":8,"integralReason":"测试积分"}),
            200,
        )
        .await;
        assert_eq!(
            f.expect(
                "GET",
                &format!(
                    "/users?page=1&pageSize=1&keyword=reader&status=1&enabled=true&roleId={rid}"
                ),
                bearer,
                Value::Null,
                200
            )
            .await["total"],
            1
        );
        for (verb, target) in [
            ("POST", "/users"),
            ("PUT", &path),
            ("DELETE", &path),
            ("GET", &path),
        ] {
            f.expect(verb, target, bearer, json!({}), 403).await;
        }
        role["permissionIds"] = accounts["children"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["method"] == "GET")
            .map(|n| n["id"].clone())
            .collect();
        f.expect("PUT", &rp, &admin, role.clone(), 200).await;
        f.expect("GET", &path, bearer, Value::Null, 200).await;
        assert_eq!(
            f.expect(
                "GET",
                "/users/search?keyWords=reader",
                bearer,
                Value::Null,
                200
            )
            .await
            .as_array()
            .unwrap()
            .len(),
            1
        );
        assert_eq!(
            f.expect("GET", "/users/statistics", bearer, Value::Null, 200)
                .await["total"],
            2
        );
        // 自定义只读角色未获积分权限。单独授予后才能查看本人余额。
        f.expect("GET", "/users/integral", bearer, Value::Null, 403)
            .await;
        let integral_permission = group["children"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|branch| branch["children"].as_array().unwrap())
            .find(|p| p["code"] == "GET:/users/integral")
            .unwrap();
        role["permissionIds"]
            .as_array_mut()
            .unwrap()
            .push(integral_permission["id"].clone());
        f.expect("PUT", &rp, &admin, role.clone(), 200).await;
        let integral = f
            .expect("GET", "/users/integral", bearer, Value::Null, 200)
            .await;
        assert_eq!(integral["balance"], 8);
        assert_eq!(integral["data"][0]["balanceAfter"], 8);
        let cache_key = format!("rbac:user:{}", user["id"].as_str().unwrap());
        assert!(f.state.cache.exists(&cache_key).await.unwrap());
        role["permissionIds"] = json!([]);
        f.expect("PUT", &rp, &admin, role, 200).await;
        assert!(!f.state.cache.exists(&cache_key).await.unwrap());
        f.expect("GET", "/users", bearer, Value::Null, 403).await;
        let project = f
            .expect("GET", "/system/project", &admin, Value::Null, 200)
            .await;
        f.expect(
            "PUT",
            &format!("/system/project/{}", project["id"].as_str().unwrap()),
            &admin,
            json!({"adminAccess":{"loginRoleIds":[rid]}}),
            200,
        )
        .await;
        f.login("reader", "Reader128", true).await;
        f.expect("DELETE", &cp, &admin, Value::Null, 204).await;
        f.expect("DELETE", &rp, &admin, Value::Null, 204).await;
        f.expect(
            "POST",
            "/auth/admin/login",
            "",
            json!({"identifier":"reader","password":"Reader128"}),
            403,
        )
        .await;
        f.expect(
            "PUT",
            &format!("{path}/enable"),
            &admin,
            json!({"enabled":false}),
            200,
        )
        .await;
        f.expect("GET", "/users/me", bearer, Value::Null, 401).await;
        f.expect("GET", &path, &admin, Value::Null, 200).await;
        f.expect("DELETE", &path, &admin, Value::Null, 204).await;
        f.expect("GET", &path, &admin, Value::Null, 404).await;
    })
    .await
}
