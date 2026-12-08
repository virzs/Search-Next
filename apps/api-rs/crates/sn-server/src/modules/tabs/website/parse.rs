//! 通过受限公网客户端抓取 HTML 元数据并短期缓存。页面抓取和重定向沿用 SSRF 地址检查与响应预算。

use crate::modules::tabs::prelude::*;
use scraper::{Html, Selector};
use sha2::{Digest, Sha256};
/// 待解析 URL 与是否忽略已有缓存的标志。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct ParseSite {
    #[validate(length(max = 4096))]
    url: String,
    #[serde(default)]
    ignore_cache: bool,
}
/// 从页面取得的地址、标题、描述和图标等可用信息。
#[derive(Deserialize, Serialize, ToSchema)]
struct SiteMetadata {
    url: String,
    title: String,
    description: Option<String>,
    icon: Option<String>,
}
/// 从 HTML 中提取标题和描述，优先使用普通描述字段，再按页面基址解析首个图标链接。
fn parse(url: reqwest::Url, html: Vec<u8>) -> SiteMetadata {
    let doc = Html::parse_document(&String::from_utf8_lossy(&html));
    let title = doc
        .select(&Selector::parse("title").unwrap())
        .next()
        .map(|e| e.text().collect::<String>().trim().to_owned())
        .unwrap_or_default();
    let mut description = None;
    let mut og = None;
    for meta in doc.select(&Selector::parse("meta[content]").unwrap()) {
        let content = meta.value().attr("content").unwrap_or("").trim();
        if content.is_empty() {
            continue;
        }
        if meta
            .value()
            .attr("name")
            .is_some_and(|s| s.eq_ignore_ascii_case("description"))
        {
            description.get_or_insert_with(|| content.to_owned());
        }
        if meta.value().attr("property") == Some("og:description") {
            og.get_or_insert_with(|| content.to_owned());
        }
    }
    let base = doc
        .select(&Selector::parse("base[href]").unwrap())
        .next()
        .and_then(|e| url.join(e.value().attr("href")?).ok())
        .unwrap_or_else(|| url.clone());
    let icon = doc
        .select(&Selector::parse("link[rel][href]").unwrap())
        .find_map(|e| {
            if !e
                .value()
                .attr("rel")?
                .split_ascii_whitespace()
                .any(|r| r.eq_ignore_ascii_case("icon"))
            {
                return None;
            }
            let link = base.join(e.value().attr("href")?).ok()?;
            super::super::outbound::url(link.as_str())
                .ok()
                .map(String::from)
        });
    SiteMetadata {
        url: url.into(),
        title,
        description: description.or(og),
        icon,
    }
}
/// 优先读取缓存。需要抓取时使用受限客户端，再将解析结果写入 Redis。
#[utoipa::path(
    post, path = "/tabs/website/parse", tag = "website_metadata", operation_id = "website_metadata_metadata",
    request_body = ParseSite,
    security(("bearerAuth" = [])),
    responses((status = 200, body = SiteMetadata)),
    extensions(("x-rbac" = json!({"group":"tabs.websites","name":"解析网站元数据","legacy":"website.manage"})))
)]
async fn metadata(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ParseSite>,
) -> Api<SiteMetadata> {
    let target = super::super::outbound::url(&input.url)?;
    let key = format!(
        "tabs:metadata:{}",
        hex::encode(Sha256::digest(target.as_str().as_bytes()))
    );
    if !input.ignore_cache
        && let Some(raw) = state.cache.get(&key).await?
        && let Ok(meta) = serde_json::from_str(&raw)
    {
        return Ok(Json(meta));
    }
    let (url, html) = state
        .public_network
        .fetch(target, reqwest::Method::GET, Default::default(), None, 3)
        .await?;
    let result = tokio::task::spawn_blocking(move || parse(url, html))
        .await
        .map_err(|_| AppError::Internal)?;
    state
        .cache
        .set_ex(
            &key,
            &serde_json::to_string(&result).map_err(|_| AppError::Internal)?,
            300,
        )
        .await?;
    Ok(Json(result))
}

/// 挂载 `/tabs/website/parse` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(metadata))
}
