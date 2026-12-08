#[path = "phase3/desktop.rs"]
mod desktop;
#[path = "phase3/packages.rs"]
mod packages;
#[path = "phase3/search.rs"]
mod search;
mod support;
#[path = "phase3/websites.rs"]
mod websites;

use axum::{Router, response::Redirect, routing::get};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
pub struct WebFixture {
    address: std::net::SocketAddr,
    count: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
impl WebFixture {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let router=Router::new().route("/page",get(move||{let n=seen.fetch_add(1,Ordering::SeqCst);async move{
            format!(r#"<html><title>Page {n}</title><meta property="og:description" content="summary"><link rel="shortcut icon" href="/icon.png"></html>"#)
        }})).route("/redirect",get(||async{Redirect::temporary("/page")}))
        .route("/private",get(||async{Redirect::temporary("http://127.0.0.1:1/private")}))
        .route("/large",get(||async{vec![b'x';2*1024*1024+1]}));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            address,
            count,
            task,
        }
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}
impl Drop for WebFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
fn id(row: &serde_json::Value) -> String {
    let s = row["id"].as_str().unwrap();
    assert_eq!(uuid::Uuid::parse_str(s).unwrap().get_version_num(), 7);
    s.into()
}

#[path = "phase2/mock_s3.rs"]
pub mod mock_s3;

#[tokio::test]
async fn catalog_crud_and_scoped_tabs_permissions() {
    use serde_json::{Value, json};
    support::isolated(async |f| {
        let token = f.bootstrap().await;
        for (base, create, extras) in [
            (
                "/tabs/app-classify",
                json!({"name":"Widgets"}),
                vec!["all", "public/level1"],
            ),
            (
                "/tabs/website-tag",
                json!({"name":"New tag"}),
                vec!["all", "user", "search"],
            ),
            (
                "/tabs/desktop/wallpaper/category",
                json!({"name":"Landscapes"}),
                vec!["user", "admin/enabled"],
            ),
            (
                "/tabs/desktop/theme-config-category",
                json!({"name":"Themes"}),
                vec!["active", "user"],
            ),
            (
                "/tabs/app-collection",
                json!({"name":"Apps","mode":"manual","itemIds":[]}),
                vec!["public/list"],
            ),
            (
                "/tabs/desktop/wallpaper/collection",
                json!({"name":"Wall","mode":"manual","itemIds":[]}),
                vec!["public/list"],
            ),
        ] {
            let row = f.expect("POST", base, &token, create, 200).await;
            let detail = format!("{base}/{}", id(&row));
            f.expect("GET", &detail, &token, Value::Null, 200).await;
            f.expect("PUT", &detail, &token, json!({"name":"Changed"}), 200)
                .await;
            assert_eq!(
                f.expect(
                    "GET",
                    &format!("{base}?search=Changed"),
                    &token,
                    Value::Null,
                    200
                )
                .await["total"],
                1
            );
            for extra in extras {
                f.expect("GET", &format!("{base}/{extra}"), &token, Value::Null, 200)
                    .await;
            }
            f.expect("DELETE", &detail, &token, Value::Null, 204).await;
            f.expect("GET", &detail, &token, Value::Null, 404).await;
        }
        let user = f.signup("engine-editor").await;
        let tree = f
            .expect("GET", "/system/permissions/tree", &token, Value::Null, 200)
            .await;
        let perm = tree
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["code"] == "tabs")
            .unwrap()["children"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g|g["children"].as_array().unwrap())
            .find(|v| v["code"] == "POST:/tabs/search-engine/import")
            .unwrap();
        let role = f
            .expect(
                "POST",
                "/system/roles",
                &token,
                json!({"name":"Engine editor","code":"engine-editor","permissionIds":[perm["id"]]}),
                200,
            )
            .await;
        f.expect(
            "PUT",
            &format!("/users/{}", id(&user)),
            &token,
            json!({"roleIds":[role["id"]]}),
            200,
        )
        .await;
        let login = f.login("engine-editor", "MemberPass128", false).await;
        let own = login["accessToken"].as_str().unwrap();
        let report=f.expect("POST","/tabs/search-engine/import",own,json!({"items":[{"name":"New","searchUrl":"https://example.test/?q=%s"},{"name":"invalid"}]}),200).await;
        assert_eq!(report["created"], 1);
        assert_eq!(report["failed"], 1);
        f.expect("GET", "/search-provider", own, Value::Null, 403)
            .await;
        f.expect("GET", "/tabs/website", own, Value::Null, 403)
            .await;
        let report=f.expect("POST","/tabs/website/import",&token,json!({"items":[{"name":"New","url":"https://new.example.test","classifyPath":["Imported"],"tagNames":["imported"]}]}),200).await;
        assert_eq!(report["created"], 1);
        let exported = f
            .expect("GET", "/tabs/website/export", &token, Value::Null, 200)
            .await;
        assert_eq!(exported["items"][0]["classifyPath"], json!(["Imported"]));
        let spec = f.expect("GET", "/openapi.json", "", Value::Null, 200).await;
        let input = &spec["paths"]["/tabs/desktop/wallpaper"]["post"]["requestBody"]["content"];
        assert!(input["application/json"].is_object() && input["multipart/form-data"].is_object());
    }).await
}
