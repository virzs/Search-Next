#[path = "phase2/mock_s3.rs"]
mod mock_s3;
mod support;

use axum::http::Method;
use image::{DynamicImage, ImageFormat};
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use sn_core::new_id;
use sn_server::modules::resource::{cleanup::cleanup_expired_resources, service};
use std::io::Cursor;
use support::{Fixture, isolated};
use uuid::Uuid;

fn sample(format: ImageFormat) -> Vec<u8> {
    let pixels = image::RgbaImage::from_fn(32, 16, |x, y| {
        image::Rgba([(x * 4) as u8, (y * 8) as u8, 100, 255])
    });
    let mut out = Cursor::new(Vec::new());
    let image = DynamicImage::ImageRgba8(pixels);
    if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(image.into_rgb8())
            .write_to(&mut out, format)
            .unwrap();
    } else {
        image.write_to(&mut out, format).unwrap();
    }
    out.into_inner()
}
async fn upload(
    f: &Fixture,
    token: &str,
    path: &str,
    items: Vec<(&str, &str, Vec<u8>)>,
    status: u16,
) -> Value {
    let mut form = Form::new();
    for (name, mime, bytes) in items {
        form = form.part(
            "file",
            Part::bytes(bytes)
                .file_name(name.to_owned())
                .mime_str(mime)
                .unwrap(),
        );
    }
    let response = f
        .client
        .post(format!("{}{path}", f.url))
        .bearer_auth(token)
        .multipart(form)
        .send()
        .await
        .unwrap();
    let actual = response.status().as_u16();
    let body: Value = response.json().await.unwrap();
    assert_eq!(actual, status, "{path}: {body}");
    body
}
fn id(value: &Value) -> Uuid {
    Uuid::parse_str(value["id"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn multipart_static_filters_associations_and_image_variants() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let direct = f
            .expect(
                "POST",
                "/resource/direct",
                &admin,
                json!({"filename":"a.png","size":4,"mimetype":"image/png"}),
                200,
            )
            .await;
        assert_eq!(direct, json!({"service":"local","method":"SERVER"}));
        let png = sample(ImageFormat::Png);
        let original = upload(
            f,
            &admin,
            "/resource/upload/album/trip",
            vec![("photo #1.png", "image/png", png.clone())],
            200,
        )
        .await;
        assert_eq!(original["dir"], "album/trip");
        assert_eq!(original["width"], 32);
        assert_eq!(original["height"], 16);
        assert_eq!(original["sizeBytes"], png.len());
        let source = id(&original);
        let batch = upload(
            f,
            &admin,
            "/resource/batch/album/more",
            vec![
                ("two.jpg", "image/jpeg", sample(ImageFormat::Jpeg)),
                ("note.txt", "text/plain", b"hello".to_vec()),
            ],
            200,
        )
        .await;
        assert_eq!(batch[0]["width"], 32);
        assert_eq!(batch[0]["height"], 16);
        assert!(batch[1]["width"].is_null());
        let root = upload(
            f,
            &admin,
            "/resource/upload",
            vec![("root.txt", "text/plain", b"root".to_vec())],
            200,
        )
        .await;
        assert_eq!(root["dir"], "");
        let filtered = f
            .expect(
                "GET",
                "/resource/local?dir=album%2Ftrip&mimetypePrefix=image%2F&search=PHOTO&pageSize=1",
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(filtered["total"], 1);
        assert_eq!(filtered["data"][0]["id"], original["id"]);
        assert_eq!(
            f.expect("GET", "/resource?service=r2", &admin, Value::Null, 200)
                .await["total"],
            0
        );

        let path = f
            .expect(
                "GET",
                &format!("/resource/url/{source}"),
                &admin,
                Value::Null,
                200,
            )
            .await["url"]
            .as_str()
            .unwrap()
            .to_owned();
        let url = format!("{}{path}", f.url);
        let response = f.client.get(&url).send().await.unwrap();
        assert_eq!(response.headers()["access-control-allow-origin"], "*");
        assert_eq!(
            response.headers()["cross-origin-resource-policy"],
            "cross-origin"
        );
        assert_eq!(response.bytes().await.unwrap().as_ref(), png);
        let range = f
            .client
            .get(&url)
            .header("range", "bytes=0-3")
            .send()
            .await
            .unwrap();
        assert_eq!(range.status(), 206);
        assert_eq!(range.bytes().await.unwrap().as_ref(), &png[..4]);
        let urls = f
            .expect(
                "POST",
                "/resource/urls",
                &admin,
                json!({"ids":[id(&root),source]}),
                200,
            )
            .await;
        assert_eq!(urls[1]["url"], path);
        assert_eq!(urls[0]["id"], root["id"]);

        let derived = f
            .expect(
                "POST",
                &format!("/resource/{source}/process-image"),
                &admin,
                json!({"format":"webp","widths":[8,16],"quality":76}),
                200,
            )
            .await;
        for (row, w) in derived.as_array().unwrap().iter().zip([8, 16]) {
            assert_eq!(row["parentResourceId"], original["id"]);
            use sha2::{Digest, Sha256};
            assert_eq!(row["mimetype"], "image/webp");
            let bytes = f
                .client
                .get(format!("{}{}", f.url, row["url"].as_str().unwrap()))
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            assert_eq!(row["sha256"], hex::encode(Sha256::digest(&bytes)));
            assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::WebP);
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (w, w / 2));
        }
        let target = new_id();
        let mut tx = f.state.db.pool.begin().await.unwrap();
        for _ in 0..2 {
            service::bind(&mut tx, source, "wallpaper", target)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let detail = f
            .expect(
                "GET",
                &format!("/resource/objects/{source}"),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(detail["associationCount"], 1);
        assert_eq!(detail["variants"].as_array().unwrap().len(), 2);
        let list = f
            .expect(
                "GET",
                &format!("/resource/association/{source}"),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(list[0]["targetId"], json!(target));
        let mut tx = f.state.db.pool.begin().await.unwrap();
        service::unbind(&mut tx, source, "wallpaper", target)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    })
    .await
}

#[tokio::test]
async fn recycle_restore_conflict_cleanup_and_physical_delete() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let file = upload(
            f,
            &admin,
            "/resource/upload",
            vec![("file.txt", "text/plain", vec![1])],
            200,
        )
        .await;
        let recent = upload(
            f,
            &admin,
            "/resource/upload",
            vec![("recent.txt", "text/plain", vec![2])],
            200,
        )
        .await;
        let expired = upload(
            f,
            &admin,
            "/resource/upload",
            vec![("expired.txt", "text/plain", vec![3])],
            200,
        )
        .await;
        let root = &f.state.config.local_storage_path;
        let disk = |v: &Value| root.join(v["objectKey"].as_str().unwrap());
        let key = file["objectKey"].as_str().unwrap();
        let rid = id(&file);
        f.expect(
            "DELETE",
            &format!("/resource/{rid}"),
            &admin,
            Value::Null,
            204,
        )
        .await;
        assert!(disk(&file).is_file());
        assert_eq!(
            f.expect("GET", "/resource", &admin, Value::Null, 200).await["total"],
            2
        );
        assert_eq!(
            f.expect("GET", "/resource/recycle", &admin, Value::Null, 200)
                .await["data"][0]["id"],
            file["id"]
        );
        let collision = new_id();
        sqlx::query(
            "
            INSERT INTO resources(id,
                            storage_service, name, object_key, mimetype, size_bytes, url)
            VALUES($1,'local','collision',$2,'text/plain',1,'/static/test')
        ",
        )
        .bind(collision)
        .bind(key)
        .execute(&f.state.db.pool)
        .await
        .unwrap();
        f.expect(
            "PUT",
            &format!("/resource/recycle/restore/{rid}"),
            &admin,
            Value::Null,
            409,
        )
        .await;
        f.expect(
            "DELETE",
            &format!("/resource/{collision}"),
            &admin,
            Value::Null,
            204,
        )
        .await;
        f.expect(
            "DELETE",
            &format!("/resource/recycle/{collision}"),
            &admin,
            Value::Null,
            204,
        )
        .await;
        assert!(disk(&file).exists());
        f.expect(
            "PUT",
            &format!("/resource/recycle/restore/{rid}"),
            &admin,
            Value::Null,
            200,
        )
        .await;
        f.expect(
            "GET",
            &format!("/resource/objects/{rid}"),
            &admin,
            Value::Null,
            200,
        )
        .await;
        f.expect(
            "PUT",
            "/users/me/profile",
            &admin,
            json!({"avatarResourceId":rid}),
            200,
        )
        .await;
        let associations = f
            .expect(
                "GET",
                &format!("/resource/association/{rid}"),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(associations[0]["targetType"], "user_avatar");
        for row in [&file, &recent, &expired] {
            f.expect(
                "DELETE",
                &format!("/resource/{}", id(row)),
                &admin,
                Value::Null,
                204,
            )
            .await;
        }
        for (row, days) in [(&recent, 59), (&expired, 61)] {
            sqlx::query(
                "UPDATE resources SET deleted_at=now()-make_interval(days=>$2) WHERE id=$1",
            )
            .bind(id(row))
            .bind(days)
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        }
        assert_eq!(cleanup_expired_resources(&f.state, 60).await.unwrap(), 1);
        assert!(!disk(&expired).exists());
        assert!(disk(&recent).exists());
        assert!(disk(&file).exists());
        assert_eq!(cleanup_expired_resources(&f.state, 60).await.unwrap(), 0);
        f.expect(
            "DELETE",
            &format!("/resource/recycle/{rid}"),
            &admin,
            Value::Null,
            204,
        )
        .await;
        assert!(!disk(&file).exists());
        assert!(
            f.expect("GET", "/users/me", &admin, Value::Null, 200).await["avatarResourceId"]
                .is_null()
        );
        f.expect(
            "DELETE",
            &format!("/resource/recycle/{rid}"),
            &admin,
            Value::Null,
            404,
        )
        .await;
    })
    .await
}

#[tokio::test]
async fn permissions_invalid_paths_limits_and_storage_constraint() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        f.signup("visitor").await;
        let login = f.login("visitor", "MemberPass128", false).await;
        let token = login["accessToken"].as_str().unwrap();
        f.expect("GET", "/resource", "", Value::Null, 401).await;
        f.expect("GET", "/resource", token, Value::Null, 403).await;
        upload(
            f,
            token,
            "/resource/upload",
            vec![("x", "text/plain", vec![])],
            403,
        )
        .await;
        let request =
            json!({"dir":"../../etc/passwd","filename":"note","size":1,"mimetype":"text/plain"});
        f.expect("POST", "/resource/direct", &admin, request, 400)
            .await;
        upload(
            f,
            &admin,
            "/resource/upload/..%2F..%2Fetc%2Fpasswd",
            vec![("x", "text/plain", vec![])],
            400,
        )
        .await;
        f.expect(
            "POST",
            "/resource/direct",
            &admin,
            json!({"filename":"large.bin","size":52428801,"mimetype":"application/octet-stream"}),
            413,
        )
        .await;
        f.expect("GET", "/resource?service=qiniu", &admin, Value::Null, 400)
            .await;
        let error = sqlx::query(
            "
            INSERT INTO resources(id,
                            storage_service, name, object_key, mimetype, size_bytes, url)
            VALUES($1,$2,'x','x','text/plain',0,'x')
        ",
        )
        .bind(new_id())
        .bind("qiniu")
        .execute(&f.state.db.pool)
        .await
        .unwrap_err();
        assert!(error.as_database_error().unwrap().is_check_violation());
        let tree = f
            .expect("GET", "/system/permissions/tree", &admin, Value::Null, 200)
            .await;
        let group = tree
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["code"] == "resource")
            .unwrap();
        assert_eq!(group["children"].as_array().unwrap().len(), 2);
        let ids = group["children"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["children"].as_array().unwrap())
            .filter(|p| p["method"] == "GET")
            .map(|p| p["id"].clone())
            .collect::<Vec<_>>();
        let role = f
            .expect(
                "POST",
                "/system/roles",
                &admin,
                json!({"code":"asset-reader","name":"查看资源","permissionIds":ids}),
                200,
            )
            .await;
        f.expect(
            "PUT",
            &format!("/users/{}", login["user"]["id"].as_str().unwrap()),
            &admin,
            json!({"roleIds":[role["id"]]}),
            200,
        )
        .await;
        f.expect("GET", "/resource", token, Value::Null, 200).await;
        f.expect(
            "DELETE",
            &format!("/resource/{}", new_id()),
            token,
            Value::Null,
            403,
        )
        .await;
    })
    .await
}

#[tokio::test]
async fn signed_r2_direct_upload_single_consumer_and_deletion() {
    isolated(async |f| {
        let mock = mock_s3::MockS3::start().await;
        let mut settings = json!({"service":"r2","bucket":"test-assets","endpoint":mock.endpoint,"accessKeyId":mock_s3::ACCESS,"secretAccessKey":mock_s3::SECRET});
        f.expect(
            "POST",
            "/setup/complete",
            "",
            json!({"storage":settings,"admin":Fixture::admin_input()}),
            200,
        )
        .await;
        let session = f.login("root-admin", "AdminPass128", true).await;
        let token = session["accessToken"].as_str().unwrap();
        let png = sample(ImageFormat::Png);
        let task=f.expect("POST","/resource/direct",token,json!({"filename":"雪 #1.png","dir":"r2/images","size":png.len(),"mimetype":"image/png"}),200).await;
        assert_eq!(task["method"], "PUT");
        assert_eq!(task["service"], "r2");
        assert_eq!(task["expiresIn"], 900);
        let task_body = json!({"uploadToken":task["uploadToken"]});
        let me = f.expect("GET", "/users/me", token, Value::Null, 200).await;
        f.expect("POST","/users",token,json!({"username":"second","email":"second@example.test","password":"SecondPass128","roleIds":[me["roles"][0]["id"]]}),200).await;
        let second_user = f.login("second", "SecondPass128", false).await;
        f.expect(
            "POST",
            "/resource/direct/complete",
            second_user["accessToken"].as_str().unwrap(),
            task_body.clone(),
            403,
        )
        .await;
        let missing = f
            .expect(
                "POST",
                "/resource/direct",
                token,
                json!({"filename":"missing.txt","mimetype":"text/plain","size":4}),
                200,
            )
            .await;
        let missing_token = json!({"uploadToken":missing["uploadToken"]});
        f.expect(
            "POST",
            "/resource/direct/complete",
            token,
            missing_token.clone(),
            400,
        )
        .await;
        f.expect(
            "POST",
            "/resource/direct/complete",
            token,
            missing_token,
            409,
        )
        .await;
        let mismatch = f
            .expect(
                "POST",
                "/resource/direct",
                token,
                json!({"filename":"wrong.txt","size":3,"mimetype":"text/plain"}),
                200,
            )
            .await;
        let mut wrong = f.client.put(mismatch["uploadUrl"].as_str().unwrap());
        for (header, value) in mismatch["headers"].as_object().unwrap() {
            wrong = wrong.header(header, value.as_str().unwrap());
        }
        assert_eq!(wrong.body("abc").send().await.unwrap().status(), 200);
        mock.set_head_size(Some(4));
        f.expect(
            "POST",
            "/resource/direct/complete",
            token,
            json!({"uploadToken":mismatch["uploadToken"]}),
            400,
        )
        .await;
        mock.set_head_size(None);
        assert_eq!(mock.object_count(), 0);
        let url = task["uploadUrl"].as_str().unwrap();
        let put = || {
            let mut request = f.client.put(url);
            for (k, v) in task["headers"].as_object().unwrap() {
                request = request.header(k, v.as_str().unwrap());
            }
            request.body(png.clone())
        };
        assert_eq!(
            f.client
                .put(url)
                .header("content-type", "text/plain")
                .header("if-none-match", "*")
                .body(png.clone())
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        assert_eq!(put().send().await.unwrap().status(), 200);
        assert_eq!(put().send().await.unwrap().status(), 412);
        let (a, b) = tokio::join!(
            f.call(
                "POST",
                "/resource/direct/complete",
                token,
                task_body.clone()
            ),
            f.call(
                "POST",
                "/resource/direct/complete",
                token,
                task_body.clone()
            )
        );
        let (success, replay) = if a.0 == 200 { (a, b) } else { (b, a) };
        assert_eq!(success.0, 200, "{}", success.1);
        assert_eq!(replay.0, 409);
        let row = success.1;
        let rid = id(&row);
        assert_eq!(row["objectKey"], task["key"]);
        assert_eq!(row["width"], 32);
        assert_eq!(row["height"], 16);
        f.expect("POST", "/resource/direct/complete", token, task_body, 409)
            .await;
        let list = f
            .expect("GET", "/resource/r2", token, Value::Null, 200)
            .await;
        assert_eq!(list["total"], 1);
        assert!(!list.to_string().contains(mock_s3::ACCESS));
        assert!(!list.to_string().contains(mock_s3::SECRET));
        let signed = f
            .expect(
                "GET",
                &format!("/resource/url/{rid}"),
                token,
                Value::Null,
                200,
            )
            .await;
        let download = f
            .client
            .get(signed["url"].as_str().unwrap())
            .send()
            .await
            .unwrap();
        assert_eq!(download.status(), 200);
        assert_eq!(download.bytes().await.unwrap().as_ref(), png);
        let second = upload(
            f,
            token,
            "/resource/upload",
            vec![("stored.txt", "text/plain", b"R2".to_vec())],
            200,
        )
        .await;
        assert_eq!(second["storageService"], "r2");
        mock.fail_put_after(1);
        upload(
            f,
            token,
            "/resource/batch/rollback",
            vec![
                ("one", "text/plain", vec![1]),
                ("two", "text/plain", vec![2]),
            ],
            503,
        )
        .await;
        assert_eq!(mock.object_count(), 2);
        assert_eq!(
            f.expect("GET", "/resource/r2", token, Value::Null, 200)
                .await["total"],
            2
        );
        settings["customDomain"] = json!("https://assets.example.test");
        sqlx::query("UPDATE system_settings SET value=$1 WHERE key='storage_config'")
            .bind(settings)
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        let domain = f
            .expect(
                "GET",
                &format!("/resource/url/{rid}"),
                token,
                Value::Null,
                200,
            )
            .await;
        let url = domain["url"].as_str().unwrap();
        assert!(url.starts_with("https://assets.example.test/r2/images/"));
        assert!(!url.contains('?'));
        f.expect(
            "DELETE",
            &format!("/resource/{rid}"),
            token,
            Value::Null,
            204,
        )
        .await;
        let deletes = mock.calls(Method::DELETE);
        mock.fail_next_delete();
        f.expect(
            "DELETE",
            &format!("/resource/recycle/{rid}"),
            token,
            Value::Null,
            503,
        )
        .await;
        assert_eq!(
            f.expect("GET", "/resource/recycle", token, Value::Null, 200)
                .await["total"],
            1
        );
        f.expect(
            "DELETE",
            &format!("/resource/recycle/{rid}"),
            token,
            Value::Null,
            204,
        )
        .await;
        assert_eq!(
            f.client
                .get(signed["url"].as_str().unwrap())
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert!(mock.calls(Method::HEAD) >= 2);
        assert!(mock.calls(Method::GET) >= 2);
        assert_eq!(mock.calls(Method::DELETE), deletes + 2);
    }).await
}

#[tokio::test]
async fn independent_local_root_serves_only_catalogued_files_and_streams() {
    isolated(async |f| {
        let custom = tempfile::tempdir().unwrap();
        std::fs::write(custom.path().join("private.txt"), b"private test marker").unwrap();
        f.expect("POST","/setup/complete","",json!({"admin":Fixture::admin_input(),"storage":{"service":"local","localPath":custom.path()}}),200).await;
        let admin = f.login("root-admin", "AdminPass128", true).await;
        let actor = id(&admin["user"]);
        let row = service::upload_stream(
            &f.state,
            actor,
            "phase3",
            "from-stream.bin".into(),
            "application/octet-stream".into(),
            &b"stream-data"[..],
        )
        .await
        .unwrap();
        assert!(custom.path().join(&row.object_key).is_file());
        assert_eq!(
            f.client
                .get(format!("{}{}", f.url, row.url))
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .as_ref(),
            b"stream-data"
        );
        assert_eq!(
            f.client
                .get(format!("{}/static/private.txt", f.url))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        let spec = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
        for (method, path) in [
            ("post", "/resource/upload"),
            ("post", "/resource/upload/{dir}"),
            ("post", "/resource/batch/{dir}"),
            ("get", "/resource/association/{id}"),
            ("delete", "/resource/recycle/{id}"),
        ] {
            assert!(
                spec["paths"][path][method]["security"].is_array(),
                "{method} {path}"
            );
        }
        assert!(
            spec["paths"]["/resource/upload"]["post"]["requestBody"]["content"]["multipart/form-data"]
                .is_object()
        );
    }).await
}

#[tokio::test]
async fn environment_fallback_database_precedence_and_scheduled_cleanup() {
    isolated(async |f| {
        struct TestProcess(std::process::Child);
        impl Drop for TestProcess {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let token = f.bootstrap().await;
        let local = upload(
            f,
            &token,
            "/resource/upload",
            vec![("stale.txt", "text/plain", b"old".to_vec())],
            200,
        )
        .await;
        sqlx::query("UPDATE resources SET deleted_at=now()-interval '61 days' WHERE id=$1")
            .bind(id(&local))
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM system_settings WHERE key='storage_config'")
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        let mock = mock_s3::MockS3::start().await;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = &f.state.config;
        let mut child = TestProcess(
            std::process::Command::new(env!("CARGO_BIN_EXE_sn-server"))
                .current_dir(&config.local_storage_path)
                .env("HOST", "127.0.0.1")
                .env("PORT", port.to_string())
                .env("DATABASE_URL", &config.database_url)
                .env("REDIS_URL", &config.redis_url)
                .env("REDIS_PREFIX", &config.redis_prefix)
                .env("JWT_SECRET", &config.jwt_secret)
                .env("LOCAL_STORAGE_PATH", &config.local_storage_path)
                .env("LAZY_CONNECT", "false")
                .env("STORAGE_SERVICE", "r2")
                .env("BIFROST_RELEASES_FEED_URL", "")
                .env("R2_BUCKET", "test-assets")
                .env("R2_ENDPOINT", &mock.endpoint)
                .env("R2_ACCESS_KEY_ID", mock_s3::ACCESS)
                .env("R2_SECRET_ACCESS_KEY", mock_s3::SECRET)
                .env("CLEANUP_ENABLED", "true")
                .env("CLEANUP_RETENTION_DAYS", "60")
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let base = format!("http://127.0.0.1:{port}");
        let file = config
            .local_storage_path
            .join(local["objectKey"].as_str().unwrap());
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                assert!(child.0.try_wait().unwrap().is_none());
                if !file.exists()
                    && f.client
                        .get(format!("{base}/health/ready"))
                        .send()
                        .await
                        .is_ok_and(|r| r.status() == 200)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let task = || {
            f.client
                .post(format!("{base}/resource/direct"))
                .bearer_auth(&token)
                .json(&json!({"filename":"env.txt","mimetype":"text/plain","size":3}))
        };
        let env: Value = task().send().await.unwrap().json().await.unwrap();
        assert_eq!(env["service"], "r2");
        assert!(
            env["uploadUrl"]
                .as_str()
                .unwrap()
                .starts_with(&mock.endpoint)
        );
        sqlx::query("INSERT INTO system_settings(id,key,value) VALUES($1,'storage_config',$2)")
            .bind(new_id())
            .bind(json!({"service":"local"}))
            .execute(&f.state.db.pool)
            .await
            .unwrap();
        let stored: Value = task().send().await.unwrap().json().await.unwrap();
        assert_eq!(stored, json!({"service":"local","method":"SERVER"}));
    })
    .await
}

#[tokio::test]
async fn multipart_accepts_fifty_mib_and_rejects_one_extra_byte() {
    isolated(async |f| {
        let admin = f.bootstrap().await;
        let limit = sn_storage::MAX_OBJECT_BYTES;
        let stored = upload(
            f,
            &admin,
            "/resource/upload",
            vec![("limit.bin", "application/octet-stream", vec![0; limit])],
            200,
        )
        .await;
        assert_eq!(stored["sizeBytes"], limit);
        upload(
            f,
            &admin,
            "/resource/upload",
            vec![(
                "oversize.bin",
                "application/octet-stream",
                vec![0; limit + 1],
            )],
            413,
        )
        .await;
        assert_eq!(
            f.expect("GET", "/resource", &admin, Value::Null, 200).await["total"],
            1
        );
    })
    .await
}

/// 假图片在落盘前拒绝；静态响应按实际内容区分可预览的光栅图像与需要下载的活动文档。
#[tokio::test]
async fn upload_integrity_and_static_delivery_policy() {
    use sha2::{Digest, Sha256};
    isolated(async |f| {
        let token = f.bootstrap().await;
        let html = b"<!doctype html><html><title>sample</title></html>";
        for data in [html.as_slice(), b"const sample = 1;", b"MZ\0\0"] {
            upload(
                f,
                &token,
                "/resource/upload",
                vec![("sample.png", "image/png", data.to_vec())],
                400,
            )
            .await;
        }
        let page = f
            .expect("GET", "/resource/local", &token, Value::Null, 200)
            .await;
        assert_eq!(page["total"], 0);
        for (format, mime) in [
            (ImageFormat::Png, "image/png"),
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::WebP, "image/webp"),
            (ImageFormat::Gif, "image/gif"),
        ] {
            let bytes = sample(format);
            let row = upload(
                f,
                &token,
                "/resource/upload",
                vec![("image.dat", "application/octet-stream", bytes.clone())],
                200,
            )
            .await;
            assert_eq!(row["sha256"], hex::encode(Sha256::digest(&bytes)));
            assert_eq!(row["mimetype"], mime);
            let url = format!("{}{}", f.url, row["url"].as_str().unwrap());
            for reply in [
                f.client.get(&url).send().await.unwrap(),
                f.client.head(&url).send().await.unwrap(),
                f.client
                    .get(&url)
                    .header("range", "bytes=1-3")
                    .send()
                    .await
                    .unwrap(),
            ] {
                assert!(reply.status().is_success());
                assert_eq!(reply.headers()["content-type"], mime);
                assert_eq!(reply.headers()["content-disposition"], "inline");
                assert_eq!(reply.headers()["x-content-type-options"], "nosniff");
            }
        }
        for (name, mime, content) in [
            ("document.dat", "text/plain", html.as_slice()),
            (
                "figure.svg",
                "image/svg+xml",
                b"<svg xmlns='http://www.w3.org/2000/svg'/>",
            ),
            ("sample.js", "text/javascript", b"const sample = 1;"),
        ] {
            let row = upload(
                f,
                &token,
                "/resource/upload",
                vec![(name, mime, content.to_vec())],
                200,
            )
            .await;
            let url = format!("{}{}", f.url, row["url"].as_str().unwrap());
            let response = f.client.get(&url).send().await.unwrap();
            assert_eq!(response.headers()["content-disposition"], "attachment");
            assert!(
                response.headers()["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .contains("sandbox")
            );
            let unchanged = f
                .client
                .get(&url)
                .header(
                    "if-modified-since",
                    response.headers()["last-modified"].clone(),
                )
                .send()
                .await
                .unwrap();
            assert_eq!(unchanged.status(), 304);
            assert_eq!(unchanged.headers()["content-disposition"], "attachment");
        }
        for path in ["/health", "/not-a-route", "/static/missing.dat"] {
            let r = f
                .client
                .get(format!("{}{path}", f.url))
                .send()
                .await
                .unwrap();
            assert_eq!(r.headers()["x-content-type-options"], "nosniff");
            assert_eq!(r.headers()["referrer-policy"], "same-origin");
        }
    })
    .await;
}

/// 完成 R2 直传时校验真实字节并更正对象元数据；拒绝的内容也从测试桶清理。
#[tokio::test]
async fn direct_upload_validates_content_and_corrects_remote_metadata() {
    use sha2::{Digest, Sha256};
    isolated(async |f|{
        let mock=mock_s3::MockS3::start().await;
        let settings=json!({"service":"r2","bucket":"test-assets","endpoint":mock.endpoint,"accessKeyId":mock_s3::ACCESS,"secretAccessKey":mock_s3::SECRET});
        f.expect("POST","/setup/complete","",json!({"storage":settings,"admin":Fixture::admin_input()}),200).await;
        let session=f.login("root-admin","AdminPass128",true).await;
        let token=session["accessToken"].as_str().unwrap();
        for (name,declared,bytes,status) in [
            ("wrong.jpg","image/jpeg",b"<html><title>sample</title></html>".to_vec(),400),
            ("unknown.dat","application/octet-stream",sample(ImageFormat::Png),200),
            ("note.txt","text/plain",b"abc".to_vec(),200),
        ]{
            let task=f.expect("POST","/resource/direct",token,json!({"filename":name,"mimetype":declared,"size":bytes.len()}),200).await;
            let mut put=f.client.put(task["uploadUrl"].as_str().unwrap());
            for (k,v) in task["headers"].as_object().unwrap(){put=put.header(k,v.as_str().unwrap());}
            assert_eq!(put.body(bytes.clone()).send().await.unwrap().status(),200);
            let row=f.expect("POST","/resource/direct/complete",token,json!({"uploadToken":task["uploadToken"]}),status).await;
            if status==400 {assert_eq!(mock.object_count(),0);continue;}
            assert_eq!(row["sha256"],hex::encode(Sha256::digest(&bytes)));
            assert_eq!(row["objectKey"],task["key"]);
            let signed=f.expect("GET",&format!("/resource/url/{}",id(&row)),token,Value::Null,200).await;
            let downloaded=f.client.get(signed["url"].as_str().unwrap()).send().await.unwrap();
            let expected=if name=="unknown.dat"{"image/png"}else{"text/plain"};
            assert_eq!(row["mimetype"],expected);
            assert_eq!(downloaded.headers()["content-type"],expected);
            assert_eq!(downloaded.bytes().await.unwrap().as_ref(),bytes.as_slice());
        }
    }).await;
}
