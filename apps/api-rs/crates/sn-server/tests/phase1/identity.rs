use super::support::{Fixture, isolated};
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn setup_checks_seed_and_split_bootstrap() {
    isolated(async |f| {
        let p = f
            .expect("GET", "/setup/status/", "", Value::Null, 200)
            .await;
        assert_eq!(
            p,
            json!({"initialized":false,"canSetup":true,"environmentConfigured":false,"stage":"environment","mode":"setup"})
        );
        assert_eq!(
            f.expect("POST", "/setup/check", "", json!({}), 200).await["ok"],
            true
        );
        for (path, key, url) in [
            (
                "postgres",
                "databaseUrl",
                "postgres://postgres@127.0.0.1:1/no",
            ),
            ("redis", "redisUrl", "redis://127.0.0.1:1"),
        ] {
            let check = f
                .expect(
                    "POST",
                    &format!("/setup/check/{path}"),
                    "",
                    json!({key:url}),
                    200,
                )
                .await;
            assert_eq!(check["ok"], false);
            assert!(check["message"].is_string());
        }
        let structured = f.expect("POST","/setup/check/redis","",json!({"redis":{"host":"127.0.0.1","port":1,"db":0}}),200).await;
        assert_eq!(structured["ok"],false);
        let admin = Fixture::admin_input();
        f.expect(
            "POST",
            "/setup/admin/complete",
            "",
            json!({"admin":admin}),
            428,
        )
        .await;
        f.expect(
            "POST",
            "/setup/complete",
            "",
            json!({"storage":{"service":"qiniu"},"admin":admin}),
            422,
        )
        .await;
        f.expect("POST","/setup/environment/complete","",json!({"storage":{"service":"r2","accountId":"test","bucket":"bucket","accessKeyId":"id","secretAccessKey":"test-only"}}),200).await;
        assert_eq!(
            f.expect("GET", "/setup/status", "", Value::Null, 200).await["stage"],
            "admin"
        );
        let body = json!({"admin":admin});
        let (a, b) = tokio::join!(
            f.call("POST", "/setup/admin/complete", "", body.clone()),
            f.call("POST", "/setup/admin/complete", "", body)
        );
        let mut statuses = [a.0, b.0];
        statuses.sort();
        assert_eq!(statuses, [200, 409]);
        f.expect(
            "POST",
            "/setup/complete",
            "",
            json!({"storage":{"service":"local"},"admin":admin}),
            409,
        )
        .await;
        let status = f.expect("GET", "/setup/status", "", Value::Null, 200).await;
        assert_eq!(status["canSetup"], false);
        assert_eq!(status["stage"], "done");
        f.state.db.initialize().await.unwrap();
        let counts:(i64,i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM users),(SELECT count(*) FROM projects),(SELECT count(*) FROM roles),(SELECT count(*) FROM permissions WHERE node_type=0 AND parent_id IS NULL)").fetch_one(&f.state.db.pool).await.unwrap();
        assert_eq!(counts, (1, 1, 2, 5));
        let metadata = f.expect("GET", "/system/meta/", "", Value::Null, 200).await;
        assert_eq!(metadata["setupInitialized"], true);
        assert!(
            metadata["modules"]
                .as_array()
                .unwrap()
                .contains(&json!("auth"))
        );
    }).await
}

#[tokio::test]
async fn registration_captcha_invitation_and_atomic_redemption() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let users=f.expect("GET","/users",&admin,Value::Null,200).await;
        assert_eq!(users["data"][0]["roles"][0]["code"],"system_admin");
        let role = f
            .expect(
                "POST",
                "/system/roles",
                &admin,
                json!({"code":"invited","name":"受邀用户"}),
                200,
            )
            .await;
        let inv = f
            .expect(
                "POST",
                "/users/invitation-codes",
                &admin,
                json!({"roleId":role["id"],"maxUses":1}),
                200,
            )
            .await;
        let project=f.expect("POST","/system/project",&admin,json!({"registerConfig":{"title":"Register","allowRegister":true,"forceInvitationCode":true,"forceEmailCaptcha":true}}),200).await;
        assert_eq!(project["registerConfig"]["title"], "Register");
        let signup = |name: &str| json!({"username":name,"email":format!("{name}@example.test"),"password":"Register128","invitationCode":inv["code"]});
        let mut a = signup("alpha");
        let mut b = signup("bravo");
        f.expect("POST", "/auth/register", "", a.clone(), 400).await;
        for account in [&mut a, &mut b] {
            let addr = account["email"].as_str().unwrap().to_owned();
            f.expect(
                "POST",
                "/auth/register/captcha",
                "",
                json!({"email":addr}),
                204,
            )
            .await;
            f.expect(
                "POST",
                "/auth/register/captcha",
                "",
                json!({"email":addr}),
                429,
            )
            .await;
            let code = f
                .state
                .cache
                .get(&format!("auth:captcha:{addr}"))
                .await
                .unwrap()
                .unwrap();
            assert!(code.len() == 6 && code.bytes().all(|c| c.is_ascii_digit()));
            account["captcha"] = json!(code);
        }
        let (one, two) = tokio::join!(
            f.call("POST", "/auth/register", "", a),
            f.call("POST", "/auth/register", "", b)
        );
        let (ok, no) = if one.0 == 200 { (one, two) } else { (two, one) };
        assert_eq!(ok.0, 200, "{}", ok.1);
        assert_eq!(no.0, 400);
        let winner = ok.1["username"].as_str().unwrap();
        let login = f.login(winner, "Register128", false).await;
        let me = f
            .expect(
                "GET",
                "/users/me",
                login["accessToken"].as_str().unwrap(),
                Value::Null,
                200,
            )
            .await;
        assert!(
            me["roles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == role["id"])
        );
        assert_eq!(
            f.expect("GET", "/users/invitation-codes", &admin, Value::Null, 200)
                .await["data"][0]["useCount"],
            1
        );
        assert_eq!(
            f.expect(
                "GET",
                "/users/invitation-codes/invited-users",
                &admin,
                Value::Null,
                200
            )
            .await["total"],
            1
        );
        let path = format!("/users/invitation-codes/{}", inv["id"].as_str().unwrap());
        f.expect("PUT", &format!("{path}/disable"), &admin, Value::Null, 200)
            .await;
        f.expect("DELETE", &path, &admin, Value::Null, 204).await;
        f.expect(
            "PUT",
            &format!("/system/project/{}", project["id"].as_str().unwrap()),
            &admin,
            json!({"registerConfig":{"allowRegister":false}}),
            200,
        )
        .await;
        f.expect("POST", "/auth/register", "", signup("closed"), 403)
            .await;
    }).await
}

#[tokio::test]
async fn legacy_password_device_limits_rotation_and_revocation() {
    isolated(async |f| {
        let _admin = f.bootstrap().await;
        let user = f.signup("member").await;
        let id = Uuid::parse_str(user["id"].as_str().unwrap()).unwrap();
        let old = tokio::task::spawn_blocking(|| bcrypt::hash("MemberPass128", 4).unwrap())
            .await
            .unwrap();
        sqlx::query("UPDATE users SET password_hash=$2 WHERE id=$1")
            .bind(id)
            .bind(old)
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        let mut sessions = Vec::new();
        for _ in 0..4 {
            sessions.push(f.login("MEMBER@example.test", "MemberPass128", false).await)
        }
        let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
            .bind(id)
            .fetch_one(&f.state.db.pool)
            .await
            .unwrap();
        assert!(hash.starts_with("$argon2id$"));
        let key = format!("auth:refresh:{id}:0");
        let hashes: Vec<String> = f
            .state
            .cache
            .eval("return redis.call('ZRANGE',KEYS[1],0,-1)", &[&key], &[])
            .await
            .unwrap();
        assert_eq!(hashes.len(), 3);
        assert!(
            hashes
                .iter()
                .all(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        );
        let refresh = |v: &Value| json!({"refreshToken":v["refreshToken"]});
        f.expect(
            "POST",
            "/auth/refresh-token",
            "",
            refresh(&sessions[0]),
            401,
        )
        .await;
        let (a, b) = tokio::join!(
            f.call("POST", "/auth/refresh-token", "", refresh(&sessions[1])),
            f.call("POST", "/auth/refresh-token", "", refresh(&sessions[1]))
        );
        let (rotated, denied) = if a.0 == 200 { (a, b) } else { (b, a) };
        assert_eq!((rotated.0, denied.0), (200, 401));
        assert_ne!(rotated.1["refreshToken"], sessions[1]["refreshToken"]);
        let bearer = rotated.1["accessToken"].as_str().unwrap();
        f.expect("POST", "/auth/logout", bearer, refresh(&rotated.1), 204)
            .await;
        f.expect("GET", "/users/me", bearer, Value::Null, 401).await;
        f.expect("POST", "/auth/refresh-token", "", refresh(&rotated.1), 401)
            .await;
        let bearer = sessions[2]["accessToken"].as_str().unwrap();
        f.expect(
            "PUT",
            "/users/me/password",
            bearer,
            json!({"oldPassword":"wrong","newPassword":"NewMember128"}),
            401,
        )
        .await;
        f.expect(
            "PUT",
            "/users/me/password",
            bearer,
            json!({"oldPassword":"MemberPass128","newPassword":"NewMember128"}),
            204,
        )
        .await;
        f.expect(
            "GET",
            "/users/me",
            sessions[3]["accessToken"].as_str().unwrap(),
            Value::Null,
            401,
        )
        .await;
        f.expect(
            "POST",
            "/auth/refresh-token",
            "",
            refresh(&sessions[3]),
            401,
        )
        .await;
        let sv: i32 = sqlx::query_scalar("SELECT session_version FROM users WHERE id=$1")
            .bind(id)
            .fetch_one(&f.state.db.pool)
            .await
            .unwrap();
        assert_eq!(sv, 1);
        let new = f.login("member", "NewMember128", false).await;
        let bearer = new["accessToken"].as_str().unwrap();
        f.expect(
            "PUT",
            "/users/me/profile",
            bearer,
            json!({"nickname":"昵称"}),
            200,
        )
        .await;
        f.expect("DELETE", "/users/me", bearer, Value::Null, 204)
            .await;
        f.expect("GET", "/users/me", bearer, Value::Null, 401).await;
        assert_ne!(f.signup("member").await["id"], user["id"]);
    })
    .await
}

/// 密码入口对不存在的用户和无本地密码的用户返回相同的公开错误。
#[tokio::test]
async fn oauth_only_accounts_require_a_separate_password_enrollment() {
    isolated(async |f| {
        let user = sn_core::new_id();
        sqlx::query(
            "INSERT INTO users(id, username, email) VALUES ($1,'federated','oauth@example.test')",
        )
        .bind(user)
        .execute(&f.state.db.pool)
        .await
        .unwrap();

        for route in ["/auth/login", "/auth/admin/login"] {
            let login = |identifier| json!({"identifier":identifier,"password":"OldPassword123"});
            let absent = f.expect("POST", route, "", login("absent"), 401).await;
            let passwordless = f.expect("POST", route, "", login("federated"), 401).await;
            for key in ["statusCode", "code", "message"] {
                assert_eq!(absent[key], passwordless[key]);
            }
        }
        let access = f.state.jwt.issue_access(user, 0).unwrap();
        f.expect(
            "PUT",
            "/users/me/password",
            &access,
            json!({"oldPassword":"OldPassword123","newPassword":"NewPassword456"}),
            401,
        )
        .await;
        let stored: (Option<String>, i32) =
            sqlx::query_as("SELECT password_hash, session_version FROM users WHERE id=$1")
                .bind(user)
                .fetch_one(&f.state.db.pool)
                .await
                .unwrap();
        assert_eq!(stored, (None, 0));
    })
    .await;
}
