use super::{WebFixture, id, support::isolated_with_origin};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
#[tokio::test]
async fn website_catalog_import_export_and_metadata_policy() {
    let mock = WebFixture::start().await;
    isolated_with_origin(Some(mock.address), async |f| {
        let admin = f.bootstrap().await;
        let class = "/tabs/website-classify";
        let tags = "/tabs/website-tag";
        let sites = "/tabs/website";
        let cols = "/tabs/website-collection";
        let root = f
            .expect("POST", class, &admin, json!({"name":"Root"}), 200)
            .await;
        let child = f
            .expect(
                "POST",
                class,
                &admin,
                json!({"name":"Child","parentId":root["id"]}),
                200,
            )
            .await;
        assert_eq!(
            f.expect("GET", &format!("{class}/tree"), &admin, Value::Null, 200)
                .await[0]["children"][0]["id"],
            child["id"]
        );
        assert_eq!(
            f.expect(
                "GET",
                &format!("{class}/public/level1"),
                "",
                Value::Null,
                200
            )
            .await
            .as_array()
            .unwrap()
            .len(),
            1
        );
        f.expect(
            "PUT",
            &format!("{class}/{}", id(&root)),
            &admin,
            json!({"parentId":child["id"]}),
            400,
        )
        .await;
        let tag = f
            .expect(
                "POST",
                &format!("{tags}/quick"),
                &admin,
                json!({"name":"Rust"}),
                200,
            )
            .await;
        assert_eq!(
            f.expect(
                "POST",
                &format!("{tags}/quick"),
                &admin,
                json!({"name":"rust"}),
                200
            )
            .await["id"],
            tag["id"]
        );
        let site = f
            .expect(
                "POST",
                sites,
                &admin,
                json!({"name":"Docs","url":"https://example.test/docs","classifyId":child["id"]}),
                200,
            )
            .await;
        let link = json!({"websiteId":site["id"],"tagId":tag["id"]});
        f.expect(
            "POST",
            &format!("{tags}/relation"),
            &admin,
            link.clone(),
            204,
        )
        .await;
        f.expect(
            "DELETE",
            &format!("{tags}/relation"),
            &admin,
            link.clone(),
            204,
        )
        .await;
        f.expect("POST", &format!("{tags}/relation"), &admin, link, 204)
            .await;
        let hidden = f
            .expect(
                "POST",
                sites,
                &admin,
                json!({"name":"private","url":"https://example.test/private","isPublic":false}),
                200,
            )
            .await;
        let batch = f.expect("GET",&format!("{sites}?ids={}",id(&hidden)),&admin,Value::Null,200).await;
        assert_eq!(batch["total"],1);
        assert_eq!(batch["data"][0]["id"],hidden["id"]);
        let public = f.expect("GET",&format!("{sites}/public?ids={}",id(&hidden)),"",Value::Null,200).await;
        assert_eq!(public["total"],0);
        f.expect("GET",&format!("{sites}?ids=invalid"),&admin,Value::Null,400).await;
        let collection = f
            .expect(
                "POST",
                cols,
                &admin,
                json!({"name":"manual","mode":"manual","itemIds":[hidden["id"],site["id"]]}),
                200,
            )
            .await;
        assert_eq!(
            f.expect(
                "GET",
                &format!("{cols}/public/{}/websites", id(&collection)),
                "",
                Value::Null,
                200
            )
            .await["total"],
            1
        );
        let rules = json!({"tagIds":[tag["id"]],"classifyIds":[child["id"]],"limit":1,"sortBy":"clickCount","sortOrder":"desc"});
        assert_eq!(
            f.expect(
                "POST",
                &format!("{cols}/preview-dynamic"),
                &admin,
                json!({"filterRules":rules}),
                200
            )
            .await["data"][0]["id"],
            site["id"]
        );
        f.expect(
            "PUT",
            &format!("{cols}/{}", id(&collection)),
            &admin,
            json!({"mode":"dynamic","filterRules":rules}),
            200,
        )
        .await;
        assert_eq!(
            f.expect(
                "GET",
                &format!("{cols}/public/{}/websites", id(&collection)),
                "",
                Value::Null,
                200
            )
            .await["total"],
            1
        );
        f.expect(
            "PUT",
            &format!("{sites}/{}", id(&site)),
            &admin,
            json!({"description":"updated"}),
            200,
        )
        .await;
        let export = f
            .expect("GET", &format!("{sites}/export"), &admin, Value::Null, 200)
            .await;
        f.expect(
            "DELETE",
            &format!("{sites}/{}", id(&site)),
            &admin,
            Value::Null,
            204,
        )
        .await;
        let mut bundle = export;
        bundle["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"url":"bad","name":"invalid"}));
        let imported = f
            .expect(
                "POST",
                &format!("{sites}/import"),
                &admin,
                bundle.clone(),
                200,
            )
            .await;
        assert_eq!(imported["restored"], 1);
        assert_eq!(imported["updated"], 1);
        assert_eq!(imported["failed"], 1);
        assert_eq!(imported["errors"][0]["row"], 3);
        assert_eq!(
            f.expect("POST", &format!("{sites}/import"), &admin, bundle, 200)
                .await["updated"],
            2
        );
        let detail = f
            .expect(
                "GET",
                &format!("{sites}/{}", id(&site)),
                &admin,
                Value::Null,
                200,
            )
            .await;
        assert_eq!(detail["classifyId"], child["id"]);
        assert_eq!(detail["tagIds"], json!([tag["id"]]));
        for path in ["public", "user", "my", "top50"] {
            f.expect("GET", &format!("{sites}/{path}"), &admin, Value::Null, 200)
                .await;
        }
        f.expect(
            "PUT",
            &format!("{sites}/public"),
            &admin,
            json!({"ids":[hidden["id"]],"isPublic":true}),
            204,
        )
        .await;
        for path in ["all", "user", "search"] {
            f.expect("GET", &format!("{tags}/{path}"), &admin, Value::Null, 200)
                .await;
        }
        f.expect(
            "PUT",
            &format!("{tags}/batch-status"),
            &admin,
            json!({"ids":[tag["id"]],"enabled":false}),
            204,
        )
        .await;
        f.expect("GET", sites, "", Value::Null, 401).await;

        let url = mock.url("/redirect");
        let parse = "/tabs/website/parse";
        let one = f
            .expect("POST", parse, &admin, json!({"url":url}), 200)
            .await;
        assert_eq!(one["title"], "Page 0");
        assert_eq!(one["description"], "summary");
        assert_eq!(one["icon"], mock.url("/icon.png"));
        assert_eq!(
            f.expect("POST", parse, &admin, json!({"url":url}), 200)
                .await,
            one
        );
        assert_eq!(
            f.expect(
                "POST",
                parse,
                &admin,
                json!({"url":url,"ignoreCache":true}),
                200
            )
            .await["title"],
            "Page 1"
        );
        assert_eq!(mock.count.load(Ordering::SeqCst), 2);
        for url in [
            "http://10.0.0.1/",
            "http://127.0.0.1:1/",
            "http://[::1]/",
            "file:///example",
            "http://192.0.2.1/",
            &mock.url("/private"),
        ] {
            f.expect("POST", parse, &admin, json!({"url":url}), 400)
                .await;
        }
        f.expect(
            "POST",
            parse,
            &admin,
            json!({"url":mock.url("/large")}),
            413,
        )
        .await;
    }).await
}
