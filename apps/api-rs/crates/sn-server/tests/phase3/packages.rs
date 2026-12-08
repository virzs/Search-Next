use super::{
    id,
    support::{Fixture, isolated},
};
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use std::io::{Cursor, Write};
fn zip(entries: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn png() -> Vec<u8> {
    let mut c = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(20, 10)
        .write_to(&mut c, image::ImageFormat::Png)
        .unwrap();
    c.into_inner()
}
async fn upload(
    f: &Fixture,
    verb: &str,
    path: &str,
    token: &str,
    filename: &str,
    bytes: Vec<u8>,
    status: u16,
) -> Value {
    let form = Form::new().part("file", Part::bytes(bytes).file_name(filename.to_owned()));
    let response = f
        .client
        .request(
            reqwest::Method::from_bytes(verb.as_bytes()).unwrap(),
            format!("{}{path}", f.url),
        )
        .bearer_auth(token)
        .multipart(form)
        .send()
        .await
        .unwrap();
    let actual = response.status().as_u16();
    let result: Value = response.json().await.unwrap();
    assert_eq!(actual, status, "{path}: {result}");
    result
}
fn widget(version: &str) -> Vec<u8> {
    let spec = json!({"name":"test-clock","displayName":format!("Clock {version}"),"displayNameI18n":{"en-US":"Clock"},"version":version,"entry":"js/index.js","icon":"icon.png","tags":["clock"],"supportIconMode":true,"supportAppMode":true});
    zip(vec![
        ("app.config.json", serde_json::to_vec(&spec).unwrap()),
        (
            "js/index.js",
            format!("export default '{version}'").into_bytes(),
        ),
        ("icon.png", png()),
        ("screenshots/preview.png", png()),
    ])
}
#[tokio::test]
async fn widget_packages_preserve_files_publish_snapshots_and_relations() {
    isolated(async |f| {
        let token = f.bootstrap().await;
        let base = "/tabs/app";
        let first = upload(
            f,
            "POST",
            "/tabs/app/package",
            &token,
            "clock.zip",
            widget("1.0"),
            200,
        )
        .await;
        let app = id(&first["app"]);
        let v1 = id(&first["version"]);
        let source = first["app"]["entryUrl"].as_str().unwrap();
        assert_eq!(
            f.client
                .get(format!("{}{source}", f.url))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "export default '1.0'"
        );
        assert!(
            f.state
                .config
                .local_storage_path
                .join("apps/test-clock/1.0/js/index.js")
                .is_file()
        );
        let second = upload(
            f,
            "POST",
            &format!("{base}/package?appId={app}"),
            &token,
            "clock.zip",
            widget("2.0"),
            200,
        )
        .await;
        assert_eq!(second["app"]["activeVersionId"], second["version"]["id"]);
        assert_eq!(second["app"]["screenshots"].as_array().unwrap().len(), 1);
        upload(
            f,
            "POST",
            &format!("{base}/package?appId={app}"),
            &token,
            "clock.zip",
            widget("2.0"),
            409,
        )
        .await;
        let published = f
            .expect(
                "PUT",
                &format!("{base}/{app}/versions/{v1}/publish"),
                &token,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(published["version"], "1.0");
        assert_eq!(published["configSnapshot"]["version"], "1.0");
        assert_eq!(published["entryUrl"], source);
        let versions = f
            .expect(
                "GET",
                &format!("{base}/{app}/versions"),
                &token,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(
            versions
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["active"] == true)
                .count(),
            1
        );
        let doc = json!({"name":"other","version":"1","entry":"main.js"});
        let invalid = zip(vec![
            ("manifest.json", serde_json::to_vec(&doc).unwrap()),
            ("main.js", vec![]),
            ("../outside.txt", vec![1]),
        ]);
        upload(
            f,
            "POST",
            "/tabs/app/package",
            &token,
            "bad.zip",
            invalid,
            400,
        )
        .await;
        assert!(
            !f.state
                .config
                .local_storage_path
                .join("outside.txt")
                .exists()
        );
        let category = f
            .expect(
                "POST",
                "/tabs/app-classify",
                &token,
                json!({"name":"Utilities"}),
                200,
            )
            .await;
        f.expect(
            "PUT",
            &format!("{base}/{app}"),
            &token,
            json!({"classifyId":category["id"]}),
            200,
        )
        .await;
        let c=f.expect("POST","/tabs/app-collection",&token,json!({"name":"Widgets","mode":"dynamic","filterRules":{"classifyIds":[category["id"]],"tags":["clock"]}}),200).await;
        let members = format!("/tabs/app-collection/public/{}/apps", id(&c));
        assert_eq!(
            f.expect("GET", &members, "", Value::Null, 200).await["total"],
            1
        );
        f.expect(
            "PUT",
            &format!("{base}/{app}/enable"),
            &token,
            json!({"enabled":false}),
            200,
        )
        .await;
        assert_eq!(
            f.expect("GET", &members, "", Value::Null, 200).await["total"],
            0
        );
        f.expect("GET", &format!("{base}/public/{app}"), "", Value::Null, 404)
            .await;
        assert_eq!(
            f.client
                .get(format!("{}{source}", f.url))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }).await
}
fn snwall(version: &str, extra: Option<&str>) -> Vec<u8> {
    let manifest = json!({"schemaVersion":1,"name":"sky","version":version,"entry":"ui/index.html","preview":"preview.png"});
    let mut files=vec![("wallpaper.config.json",serde_json::to_vec(&manifest).unwrap()),("ui/index.html",b"<!doctype html><html><head></head><body><script src='scene.js'></script></body></html>".to_vec()),("preview.png",png()),("ui/scene.js",b"document.body.dataset.ready = 'true'".to_vec())];
    if let Some(path) = extra {
        files.push((path, vec![1]));
    }
    zip(files)
}
#[tokio::test]
async fn wallpaper_gradients_images_snwall_sandbox_and_dynamic_filters() {
    isolated(async |f| {
        let token = f.bootstrap().await;
        let base = "/tabs/desktop/wallpaper";
        f.state.db.initialize().await.unwrap();
        let defaults = f
            .expect("GET", &format!("{base}/active"), "", Value::Null, 200)
            .await;
        assert_eq!(defaults["total"], 5);
        assert!(
            defaults["data"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["wallpaperType"] == "gradient")
        );
        let cat = f
            .expect(
                "POST",
                &format!("{base}/category"),
                &token,
                json!({"name":"Nature"}),
                200,
            )
            .await;
        let gradient = f
            .expect(
                "POST",
                &format!("{base}/gradient"),
                &token,
                json!({"name":"Sun","css":"linear-gradient(red,blue)","categoryId":cat["id"]}),
                200,
            )
            .await;
        f.expect(
            "PUT",
            &format!("{base}/{}/gradient", id(&gradient)),
            &token,
            json!({"name":"Sunset"}),
            200,
        )
        .await;
        let resource = upload(
            f,
            "POST",
            "/resource/upload",
            &token,
            "landscape.png",
            png(),
            200,
        )
        .await;
        let picture = f
            .expect(
                "POST",
                base,
                &token,
                json!({"name":"Lake","categoryId":cat["id"],"imageResourceId":resource["id"]}),
                200,
            )
            .await;
        let groups = f
            .expect(
                "GET",
                &format!("{base}/groups?categoryId={}&groupSize=1", id(&cat)),
                "",
                Value::Null,
                200,
            )
            .await;
        assert_eq!(groups["total"], 1);
        assert_eq!(groups["data"][0]["total"], 2);
        assert_eq!(groups["data"][0]["wallpapers"].as_array().unwrap().len(), 1);
        let thumb = picture["thumbnailResourceId"].as_str().unwrap();
        let info = f
            .expect(
                "GET",
                &format!("/resource/objects/{thumb}"),
                &token,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(info["mimetype"], "image/webp");
        assert_eq!(info["parentResourceId"], resource["id"]);
        assert_eq!(info["associationCount"], 1);
        let rule = json!({"filterRules":{"categoryIds":[cat["id"]],"wallpaperTypes":["image"]}});
        let preview = f
            .expect(
                "POST",
                &format!("{base}/collection/preview-dynamic"),
                &token,
                rule.clone(),
                200,
            )
            .await;
        assert_eq!(preview["total"], 1);
        let c = f
            .expect(
                "POST",
                &format!("{base}/collection"),
                &token,
                json!({"name":"Pictures","mode":"dynamic","filterRules":rule["filterRules"]}),
                200,
            )
            .await;
        assert_eq!(
            f.expect(
                "GET",
                &format!("{base}/collection/public/{}/wallpapers", id(&c)),
                "",
                Value::Null,
                200
            )
            .await["data"][0]["id"],
            picture["id"]
        );
        let wall = upload(
            f,
            "POST",
            &format!("{base}/application"),
            &token,
            "sky.snwall",
            snwall("1", None),
            200,
        )
        .await;
        let path = format!(
            "/tabs/desktop/wallpaper/{}/application",
            wall["id"].as_str().unwrap()
        );
        let edited = f
            .expect(
                "PATCH",
                &path,
                &token,
                json!({"name":"Edited sky","isActive":true,"sortOrder":3}),
                200,
            )
            .await;
        assert_eq!(edited["application"], wall["application"]);
        assert_eq!(edited["name"], "Edited sky");
        let app = &wall["application"];
        let entry = app["entryUrl"].as_str().unwrap();
        let runtime = entry.strip_suffix("/entry").unwrap();
        let resp = f
            .client
            .get(format!("{}{entry}", f.url))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert!(
            resp.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("connect-src 'none'")
        );
        assert!(
            resp.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("sandbox allow-scripts")
        );
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
        assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
        assert!(!resp.headers().contains_key("content-disposition"));
        let html = resp.text().await.unwrap();
        assert!(html.contains("search-next-wallpaper-v1") && html.contains("./assets/ui/"));
        let preview = f
            .client
            .get(format!("{}{runtime}/preview", f.url))
            .send()
            .await
            .unwrap();
        assert_eq!(preview.headers()["content-type"], "image/png");
        assert_eq!(preview.bytes().await.unwrap().as_ref(), png());
        let js = f
            .client
            .get(format!("{}{runtime}/assets/ui/scene.js", f.url))
            .send()
            .await
            .unwrap();
        assert!(!js.headers().contains_key("content-disposition"));
        assert_eq!(js.headers()["referrer-policy"], "no-referrer");
        assert_eq!(js.status(), 200);
        assert!(js.text().await.unwrap().contains("dataset.ready"));
        f.expect(
            "GET",
            &format!("{runtime}/assets/..%2Foutside.txt"),
            "",
            Value::Null,
            400,
        )
        .await;
        for extra in ["second.html", "not-allowed.exe", "../outside.txt"] {
            upload(
                f,
                "POST",
                &format!("{base}/application"),
                &token,
                "sky.snwall",
                snwall("1", Some(extra)),
                400,
            )
            .await;
        }
        let path = format!("{base}/{}/application", id(&wall));
        let replacement = upload(
            f,
            "PUT",
            &path,
            &token,
            "sky.snwall",
            snwall("2", None),
            200,
        )
        .await;
        assert_ne!(replacement["application"]["revision"], app["revision"]);
        f.expect("GET", entry, "", Value::Null, 404).await;
        f.expect(
            "PUT",
            &format!("{base}/{}/toggle", id(&wall)),
            &token,
            json!({"enabled":false}),
            200,
        )
        .await;
        f.expect(
            "GET",
            replacement["application"]["entryUrl"].as_str().unwrap(),
            "",
            Value::Null,
            404,
        )
        .await;
    })
    .await
}

#[tokio::test]
async fn private_r2_widget_assets_and_failed_upload_are_consistent() {
    use super::mock_s3::{ACCESS, MockS3, SECRET};
    isolated(async |f| {
        let mock = MockS3::start().await;
        let token = f.bootstrap().await;
        sqlx::query("UPDATE system_settings SET value=$1 WHERE key='storage_config'")
                .bind(json!({"service":"r2","endpoint":mock.endpoint,"bucket":"packages","accessKeyId":ACCESS,"secretAccessKey":SECRET}))
                .execute(&f.state.db.pool).await.unwrap();
        mock.fail_put_after(2);
        upload(
            f,
            "POST",
            "/tabs/app/package",
            &token,
            "clock.zip",
            widget("2.0"),
            503,
        )
        .await;
        assert_eq!(mock.object_count(), 0);
        assert_eq!(
            f.expect("GET", "/tabs/app", &token, Value::Null, 200).await["total"],
            0
        );
        let first = upload(
            f,
            "POST",
            "/tabs/app/package",
            &token,
            "clock.zip",
            widget("2.0"),
            200,
        )
        .await;
        let path = first["app"]["entryUrl"].as_str().unwrap();
        assert!(!path.contains(ACCESS));
        assert_eq!(
            f.client
                .get(format!("{}{path}", f.url))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "export default '2.0'"
        );
        let package = first["version"]["packageUrl"].as_str().unwrap();
        assert!(
            f.client
                .get(format!("{}{package}", f.url))
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .starts_with(b"PK")
        );
        let snapshot = &first["app"]["configSnapshot"];
        assert_eq!(snapshot["displayNameI18n"]["en-US"], "Clock");
        assert_eq!(snapshot["entry"], "js/index.js");
    }).await
}

#[tokio::test]
async fn multipart_wallpaper_and_archive_limits() {
    isolated(async |f| {
        let token = f.bootstrap().await;
        let form = Form::new().text("name", "Uploaded").part(
            "file",
            Part::bytes(png())
                .file_name("sample.png")
                .mime_str("image/png")
                .unwrap(),
        );
        let response = f
            .client
            .post(format!("{}/tabs/desktop/wallpaper", f.url))
            .bearer_auth(&token)
            .multipart(form)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let wall: Value = response.json().await.unwrap();
        assert!(wall["imageResourceId"].is_string() && wall["thumbnailResourceId"].is_string());
        let names: Vec<_> = (0..501).map(|i| format!("{i}.json")).collect();
        let large_count = zip(names.iter().map(|p| (p.as_str(), vec![b'0'])).collect());
        upload(
            f,
            "POST",
            "/tabs/desktop/wallpaper/application",
            &token,
            "too-many.snwall",
            large_count,
            400,
        )
        .await;
        let broken=zip(vec![("wallpaper.config.json",serde_json::to_vec(&json!({"name":"broken","version":"1","entry":"index.html","preview":"preview.png"})).unwrap()),("index.html",b"<html></html>".to_vec()),("preview.png",b"invalid image".to_vec())]);
        upload(
            f,
            "POST",
            "/tabs/desktop/wallpaper/application",
            &token,
            "broken.snwall",
            broken,
            400,
        )
        .await;
        assert_eq!(
            f.expect("GET", "/tabs/desktop/wallpaper", &token, Value::Null, 200)
                .await["total"],
            6
        );
    }).await
}
