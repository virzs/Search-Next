//! 在真实数据库中验证 OpenAPI 目录覆盖、旧授权迁移、下线与重新上线时的授权边界。
mod support;
use serde_json::{Value, json};
use sn_core::new_id;
use sn_server::modules::rbac::{access::UserPermissions, catalog::directory};
use std::collections::BTreeSet;
use uuid::Uuid;

// 独立列出账号应获得的接口，避免误把新的管理操作作为默认权限。
const USER_ROUTES: &[&str] = &[
    "GET:/ai/catalog",
    "GET:/ai/my-keys",
    "PUT:/ai/my-keys/{provider}",
    "DELETE:/ai/my-keys/{provider}",
    "POST:/ai/chat/completions",
    "POST:/ai-search/search",
    "GET:/ai-search/history",
    "GET:/ai-search/record/{id}",
    "GET:/ai/comfyui/queue",
    "GET:/ai/comfyui/health",
    "GET:/tabs/desktop/config/user",
    "POST:/tabs/desktop/config/user",
    "GET:/tabs/desktop/config/user/{id}",
    "PUT:/tabs/desktop/config/user/{id}",
    "PUT:/tabs/desktop/config/user/{id}/default",
    "DELETE:/tabs/desktop/config/user/{id}",
    "GET:/tabs/website/user",
    "GET:/tabs/website/my",
    "GET:/tabs/website-tag/user",
    "GET:/users/invitation-codes",
    "GET:/users/invitation-codes/invited-users",
    "POST:/users/invitation-codes",
    "PUT:/users/invitation-codes/{id}/disable",
    "DELETE:/users/invitation-codes/{id}",
    "GET:/users/integral",
];
const PUBLIC_RECLASSIFIED: &[&str] = &[
    "GET:/tabs/website-classify/tree",
    "GET:/tabs/desktop/wallpaper/category/user",
    "GET:/tabs/desktop/theme-config-category/user",
];
const LOGIN_RECLASSIFIED: &[&str] = &[
    "GET:/message/list",
    "GET:/message/latest",
    "GET:/message/unread",
    "POST:/message/read/{id}",
    "GET:/message/subscribe/{userId}",
    "GET:/tabs/user-data/sync",
    "PUT:/tabs/user-data/sync",
    "PUT:/tabs/user-data/sync/{id}/name",
    "GET:/system/roles/list",
    "POST:/ai/comfyui/text2image",
    "POST:/ai/comfyui/image2image",
    "GET:/ai/comfyui/job/{id}",
];
const EXEMPT_ROUTES: &[&str] = &[
    "POST:/ai/comfyui/relay/job/update",
    "POST:/ai/comfyui/relay/health",
    "POST:/auth/logout",
    "GET:/users/me",
    "PUT:/users/me/profile",
    "PUT:/users/me/password",
    "DELETE:/users/me",
    "GET:/users/me/oauth-identities",
    "DELETE:/users/me/oauth-identities/{providerCode}",
    "POST:/auth/oauth/{code}/bind/start",
    "GET:/system/legal-documents/confirmation-status",
    "POST:/system/legal-documents/confirmations",
    "GET:/system/notices/inbox",
];

#[tokio::test]
async fn registered_routes_and_tree_have_identical_leaves() {
    support::isolated(async |f| {
        let admin = f.bootstrap().await;
        let tree = f
            .expect("GET", "/system/permissions/tree", &admin, Value::Null, 200)
            .await;
        let spec = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
        let mut compiled = BTreeSet::new();
        let mut defaults = BTreeSet::new();
        let mut exempt = BTreeSet::new();
        for (path, item) in spec["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                let authenticated = op["security"].as_array().is_some_and(|options| {
                    !options.is_empty()
                        && options
                            .iter()
                            .all(|r| r.as_object().is_some_and(|r| !r.is_empty()))
                });
                if op.get("x-rbac").is_some() {
                    assert!(authenticated, "公开接口被标为受控 {method} {path}");
                    let verb = method.to_uppercase();
                    let code = format!("{verb}:{path}");
                    assert_eq!(
                        directory().matched(&verb.parse().unwrap(), path),
                        Some(code.as_str())
                    );
                    assert!(op.get("x-access").is_none());
                    if op["x-rbac"]["userDefault"] == true {
                        defaults.insert(code.clone());
                    }
                    compiled.insert(code);
                } else if authenticated {
                    assert!(op.get("x-access").is_some(), "{method} {path}");
                    exempt.insert(format!("{}:{path}", method.to_uppercase()));
                }
            }
        }
        assert_eq!(compiled.len(), 244);
        let expected_defaults: BTreeSet<String> =
            USER_ROUTES.iter().map(|s| s.to_string()).collect();
        assert_eq!(defaults, expected_defaults);
        assert_eq!(
            exempt,
            EXEMPT_ROUTES
                .iter()
                .chain(LOGIN_RECLASSIFIED)
                .map(|s| s.to_string())
                .collect()
        );
        let mut actual = BTreeSet::new();
        let roots = tree.as_array().unwrap();
        // 权限页以菜单顺序呈现，分组移动后的授权仍使用原业务码。
        let menu: &[(&str, &str, &[&str])] = &[
            (
                "system",
                "系统",
                &[
                    "OAuth 提供商",
                    "角色",
                    "权限",
                    "版本",
                    "通知",
                    "协议与隐私",
                    "设置",
                    "消息与邮件",
                ],
            ),
            ("users", "用户", &["全部用户", "邀请码", "用户积分"]),
            ("resource", "资源", &["本地与 R2 资源", "回收站"]),
            (
                "tabs",
                "新标签页",
                &[
                    "搜索引擎",
                    "搜索提供商",
                    "网站分类",
                    "网站标签",
                    "网站合集",
                    "网站",
                    "应用分类",
                    "应用合集",
                    "应用管理",
                    "壁纸",
                    "壁纸合集",
                    "用户限制",
                    "云同步",
                    "主题配置",
                    "桌面配置",
                    "用户桌面配置",
                    "用户端目录浏览",
                ],
            ),
            (
                "ai",
                "AI",
                &[
                    "服务商管理",
                    "模型管理",
                    "调用日志",
                    "余额管理",
                    "模型预设",
                    "模型测试",
                    "用户端 AI",
                    "AI 搜索",
                    "AI 绘图",
                ],
            ),
        ];
        assert_eq!(roots.len(), menu.len());
        for (root, &(code, name, sections)) in roots.iter().zip(menu) {
            assert_eq!(root["code"], code);
            assert_eq!(root["name"], name);
            let labels: Vec<_> = root["children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|branch| branch["name"].as_str().unwrap())
                .collect();
            assert_eq!(labels, sections);
            assert_eq!(root["nodeType"], 0);
            for branch in root["children"].as_array().unwrap() {
                assert_eq!(branch["nodeType"], 0);
                assert_eq!(branch["parentId"], root["id"]);
                assert!(
                    !branch["children"].as_array().unwrap().is_empty(),
                    "空分组 {}",
                    branch["code"]
                );
                for leaf in branch["children"].as_array().unwrap() {
                    let code = leaf["code"].as_str().unwrap();
                    assert_eq!(leaf["parentId"], branch["id"]);
                    assert_eq!(leaf["source"], "auto");
                    assert_eq!(leaf["isStale"], false);
                    assert_eq!(leaf["nodeType"], 1);
                    assert!(
                        leaf["name"]
                            .as_str()
                            .unwrap()
                            .chars()
                            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                    );
                    assert_eq!(
                        code,
                        format!(
                            "{}:{}",
                            leaf["method"].as_str().unwrap(),
                            leaf["path"].as_str().unwrap()
                        )
                    );
                    let path = leaf["path"].as_str().unwrap();
                    let method = leaf["method"].as_str().unwrap().to_lowercase();
                    assert_eq!(leaf["name"], spec["paths"][path][&method]["x-rbac"]["name"]);
                    assert_eq!(
                        spec["paths"][path][&method]["x-rbac"]["group"],
                        branch["code"]
                    );
                    assert!(actual.insert(code.to_owned()));
                }
            }
        }
        assert_eq!(actual, compiled);
        let member = f.signup("unprivileged").await;
        let login = f.login("unprivileged", "MemberPass128", false).await;
        let token = login["accessToken"].as_str().unwrap();
        let me = f.expect("GET", "/users/me", token, Value::Null, 200).await;
        let owned: BTreeSet<String> = serde_json::from_value(me["permissions"].clone()).unwrap();
        assert_eq!(owned, expected_defaults);
        // 清除全部角色后逐条请求，连带验证接口提取器先于业务参数和所有权检查执行。
        f.expect(
            "PUT",
            &format!("/users/{}", member["id"].as_str().unwrap()),
            &admin,
            json!({"roleIds":[]}),
            200,
        )
        .await;
        assert_eq!(
            f.expect("GET", "/users/me", token, Value::Null, 200).await["permissions"],
            json!([])
        );
        for code in PUBLIC_RECLASSIFIED {
            let path = code.strip_prefix("GET:").unwrap();
            assert!(spec["paths"][path]["get"].get("security").is_none());
            assert!(spec["paths"][path]["get"].get("x-access").is_none());
            f.expect("GET", path, "", Value::Null, 200).await;
        }
        for code in LOGIN_RECLASSIFIED {
            let (method, path) = code.split_once(':').unwrap();
            let target = path
                .replace("{id}", member["id"].as_str().unwrap())
                .replace("{userId}", member["id"].as_str().unwrap());
            f.expect(method, &target, "", json!({}), 401).await;
        }
        f.expect("GET", "/system/roles/list", token, Value::Null, 200)
            .await;
        let sync = "/tabs/user-data/sync";
        let backup = f
            .expect(
                "PUT",
                sync,
                token,
                json!({"name":"快照","payload":{"items":{}}}),
                200,
            )
            .await;
        let list = f.expect("GET", sync, token, Value::Null, 200).await;
        assert_eq!(list[0]["id"], backup["id"]);
        let rename = format!("{sync}/{}/name", backup["id"].as_str().unwrap());
        f.expect("PUT", &rename, token, json!({"name":"重命名"}), 200)
            .await;
        f.expect("PUT", &rename, &admin, json!({"name":"他人的备份"}), 404)
            .await;
        for code in &actual {
            let (method, path) = code.split_once(':').unwrap();
            let target = path
                .split('/')
                .map(|part| {
                    if part.starts_with('{') {
                        "01978000-0000-7000-8000-000000000001"
                    } else {
                        part
                    }
                })
                .collect::<Vec<_>>()
                .join("/");
            f.expect(method, &target, token, json!({}), 403).await;
        }

        assert!(!actual.contains("GET:/system/roles/list"));
        assert!(
            !actual.contains("GET:/users/me") && actual.contains("POST:/users/invitation-codes")
        );
    })
    .await;
}

#[tokio::test]
async fn startup_expands_legacy_grants_and_retires_removed_operations() {
    support::isolated(async |f| {
        let admin=f.bootstrap().await;
        let pool=&f.state.db.pool;
        let role=f.expect("POST","/system/roles",&admin,json!({"code":"legacy","name":"历史角色"}),200).await;
        let role:Uuid=role["id"].as_str().unwrap().parse().unwrap();
        let user=f.expect("POST","/users",&admin,json!({"username":"legacy","email":"legacy@example.test","password":"Strong1234","roleIds":[role]}),200).await;
        let user:Uuid=user["id"].as_str().unwrap().parse().unwrap();
        let legacy=new_id();
        let retired=new_id();
        for (id,code,source) in [(legacy,"user.read","system"),(retired,"GET:/retired","auto")] {
            sqlx::query("INSERT INTO permissions(id,code,name,is_system,source) VALUES ($1,$2,'历史权限',true,$3)").bind(id).bind(code).bind(source).execute(pool).await.unwrap();
            sqlx::query("INSERT INTO role_permissions(role_id,permission_id) VALUES ($1,$2)").bind(role).bind(id).execute(pool).await.unwrap();
        }
        let warm=UserPermissions::for_user(&f.state,user).await.unwrap();
        assert!(warm.require("GET:/retired").is_ok());
        f.state.initialize().await.unwrap();
        let grants=UserPermissions::for_user(&f.state,user).await.unwrap();
        assert_eq!(grants.permissions,["GET:/users","GET:/users/search","GET:/users/statistics","GET:/users/{id}"]);
        assert!(grants.require("GET:/retired").is_err());
        let old_deleted:bool=sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM permissions WHERE id=$1").bind(legacy).fetch_one(pool).await.unwrap();
        assert!(old_deleted);
        let revision=||sqlx::query_scalar::<_,i64>("SELECT rbac_version FROM users WHERE id=$1").bind(user).fetch_one(pool);
        let after=revision().await.unwrap();
        f.state.initialize().await.unwrap();
        assert_eq!(after,revision().await.unwrap());
        let path=format!("/system/permissions/{retired}");
        assert_eq!(f.expect("GET",&path,&admin,Value::Null,200).await["isStale"],true);
        f.expect("DELETE",&path,&admin,Value::Null,204).await;
    }).await;
}

/// 通过管理接口撤权后，旧会话立即失去写入能力，重启同步后仍需管理员显式恢复权限。
#[tokio::test]
async fn desktop_write_revocation_survives_restart() {
    support::isolated(async |f| {
        let admin = f.bootstrap().await;
        f.signup("sync-member").await;
        let login = f.login("sync-member", "MemberPass128", false).await;
        let token = login["accessToken"].as_str().unwrap();
        let roles = f
            .expect("GET", "/system/roles/list", &admin, Value::Null, 200)
            .await;
        let role = roles
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["code"] == "user")
            .unwrap();
        let path = format!("/system/roles/{}", role["id"].as_str().unwrap());
        let grants = f
            .expect(
                "GET",
                &format!("{path}/permissions"),
                &admin,
                Value::Null,
                200,
            )
            .await;
        let desktop = "/tabs/desktop/config/user";
        let payload = json!({"name":"我的桌面","config":{"pages":[]}});
        f.expect("POST", desktop, token, payload.clone(), 200).await;
        let retained: Vec<_> = grants
            .as_array()
            .unwrap()
            .iter()
            .filter(|g| g["code"] != "POST:/tabs/desktop/config/user")
            .map(|g| &g["id"])
            .collect();
        f.expect("PUT", &path, &admin, json!({"permissionIds":retained}), 200)
            .await;
        f.expect("POST", desktop, token, payload.clone(), 403).await;
        // 独立实例复用同一数据库和 Redis 前缀，执行完整的启动同步。
        let restarted = sn_server::AppState::new((*f.state.config).clone()).unwrap();
        restarted.initialize().await.unwrap();
        restarted.drain().await;
        restarted.db.pool.close().await;
        assert_eq!(
            f.expect(
                "GET",
                &format!("{path}/permissions"),
                &admin,
                Value::Null,
                200
            )
            .await
            .as_array()
            .unwrap()
            .len(),
            24
        );
        f.expect("POST", desktop, token, payload, 403).await;
        f.expect("GET", desktop, token, Value::Null, 200).await;
    })
    .await;
}

/// 模拟升级前尚无一个端点、另一个端点已软删除，只有首次引入者能取得默认授权。
#[tokio::test]
async fn first_install_grants_only_new_codes_and_invalidates_existing_members() {
    support::isolated(async |f| {
        let admin = f.bootstrap().await;
        let pool = &f.state.db.pool;
        sqlx::query("DELETE FROM permissions WHERE code='GET:/users/integral'")
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("UPDATE permissions SET deleted_at=now() WHERE code='GET:/ai-search/history'")
            .execute(pool)
            .await
            .unwrap();
        let member = f.signup("upgrade-member").await;
        let uid: Uuid = member["id"].as_str().unwrap().parse().unwrap();
        let login = f.login("upgrade-member", "MemberPass128", false).await;
        let token = login["accessToken"].as_str().unwrap();
        f.expect("GET", "/users/integral", token, Value::Null, 403)
            .await;
        let revision = || {
            sqlx::query_scalar::<_, i64>("SELECT rbac_version FROM users WHERE id=$1")
                .bind(uid)
                .fetch_one(pool)
        };
        let initial = revision().await.unwrap();
        f.state.initialize().await.unwrap();
        assert_eq!(revision().await.unwrap(), initial + 1);
        f.expect("GET", "/users/integral", token, Value::Null, 200)
            .await;
        f.expect("GET", "/ai-search/history", token, Value::Null, 403)
            .await;
        f.expect("GET", "/ai-search/history", &admin, Value::Null, 200)
            .await;
        f.state.initialize().await.unwrap();
        assert_eq!(revision().await.unwrap(), initial + 1);
    })
    .await;
}

/// 重建旧库中仍带角色授权的 15 个接口，验证清理发生在缓存失效前的同一事务内。
#[tokio::test]
async fn reclassified_routes_drop_grants_and_obsolete_groups_once() {
    support::isolated(async |f| {
        let admin = f.bootstrap().await;
        let pool = &f.state.db.pool;
        let role = f.expect("POST", "/system/roles", &admin,
            json!({"code":"old-directory","name":"历史接口授权"}),200).await;
        let role_id: Uuid = role["id"].as_str().unwrap().parse().unwrap();
        let member = f.expect("POST","/users",&admin,json!({
            "username":"old-member","email":"old-member@example.test","password":"Strong1234","roleIds":[role_id]
        }),200).await;
        let uid: Uuid=member["id"].as_str().unwrap().parse().unwrap();
        let group_id=new_id();
        sqlx::query("INSERT INTO permissions(id,code,name,source,node_type,parent_id)
                     SELECT $1,'tabs.user_sync','用户云同步','auto',0,id FROM permissions WHERE code='tabs' AND deleted_at IS NULL")
            .bind(group_id).execute(pool).await.unwrap();
        let mut ids=vec![group_id];
        for &code in PUBLIC_RECLASSIFIED.iter().chain(LOGIN_RECLASSIFIED) {
            let id=new_id();
            sqlx::query("INSERT INTO permissions(id,code,name,source,is_stale,parent_id) VALUES($1,$2,'历史接口','auto',$3,$4)")
                .bind(id).bind(code).bind(code=="GET:/message/latest").bind(group_id).execute(pool).await.unwrap();
            sqlx::query("INSERT INTO role_permissions(role_id,permission_id) VALUES ($1,$2)").bind(role_id).bind(id).execute(pool).await.unwrap();
            ids.push(id);
        }
        let revision=||sqlx::query_scalar::<_,i64>("SELECT rbac_version FROM users WHERE id=$1").bind(uid).fetch_one(pool);
        let before=revision().await.unwrap();
        assert!(UserPermissions::for_user(&f.state,uid).await.unwrap().require("GET:/message/list").is_ok());
        f.state.initialize().await.unwrap();
        assert_eq!(revision().await.unwrap(),before+1);
        assert!(UserPermissions::for_user(&f.state,uid).await.unwrap().permissions.is_empty());
        let retired:i64=sqlx::query_scalar("SELECT count(*) FROM permissions WHERE id=ANY($1) AND deleted_at IS NOT NULL AND NOT is_stale")
            .bind(&ids).fetch_one(pool).await.unwrap();
        assert_eq!(retired as usize, ids.len());
        let links:i64=sqlx::query_scalar("SELECT count(*) FROM role_permissions WHERE permission_id=ANY($1)")
            .bind(&ids).fetch_one(pool).await.unwrap();
        assert_eq!(links,0);
        f.state.initialize().await.unwrap();
        assert_eq!(revision().await.unwrap(),before+1);
    }).await;
}

/// 将旧版角色与权限分组移回系统时，角色已勾选的叶子仍可通过原主键读取。
#[tokio::test]
async fn moving_rbac_groups_preserves_assigned_leaf_ids() {
    support::isolated(async |f| {
        let admin = f.bootstrap().await;
        let db = &f.state.db.pool;
        let code = "GET:/system/permissions/tree";
        let leaf_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM permissions WHERE code = $1 AND deleted_at IS NULL",
        )
        .bind(code)
        .fetch_one(db)
        .await
        .unwrap();
        let role = f.expect("POST", "/system/roles", &admin, json!({
            "code": "tree-reader", "name": "权限查看", "permissionIds": [leaf_id]
        }), 200).await;

        let old_root = new_id();
        sqlx::query("INSERT INTO permissions (id, code, name, node_type, source) VALUES ($1, 'rbac', '角色与权限', 0, 'auto')")
            .bind(old_root).execute(db).await.unwrap();
        sqlx::query("UPDATE permissions SET parent_id = $1 WHERE code IN ('rbac.roles', 'rbac.permissions') AND deleted_at IS NULL")
            .bind(old_root).execute(db).await.unwrap();

        f.state.initialize().await.unwrap();
        let moved: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM permissions child JOIN permissions parent ON parent.id = child.parent_id
             WHERE child.code IN ('rbac.roles', 'rbac.permissions') AND parent.code = 'system'
               AND child.deleted_at IS NULL AND parent.deleted_at IS NULL",
        ).fetch_one(db).await.unwrap();
        assert_eq!(moved, 2);
        let archived: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM permissions WHERE id = $1")
            .bind(old_root).fetch_one(db).await.unwrap();
        assert!(archived);
        let path = format!("/system/roles/{}/permissions", role["id"].as_str().unwrap());
        let assigned = f.expect("GET", &path, &admin, Value::Null, 200).await;
        assert_eq!(assigned.as_array().unwrap().len(), 1);
        assert_eq!(assigned[0]["id"], json!(leaf_id));
        assert_eq!(assigned[0]["code"], code);
    }).await;
}
