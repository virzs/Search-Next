//! 仅向部署配置的网关发送请求。管理凭据、平台推理和个人直传凭据分别构造请求头。
use super::prelude::*;
use reqwest::{Client, Method, Url};
use sn_core::config::AppConfig;
use std::{collections::HashMap, time::Duration};

/// Bifrost 将 Go 的空切片编码为 null。缺少字段或字段类型错误仍视为网关响应异常。
pub(super) fn json_array(value: Option<&Value>) -> Result<&[Value], AppError> {
    match value {
        Some(Value::Array(rows)) => Ok(rows),
        Some(Value::Null) => Ok(&[]),
        _ => Err(AppError::BadGateway),
    }
}

pub(crate) fn unavailable() -> AppError {
    AppError::Unavailable("Bifrost 网关不可用，请检查连接与网关配置".into())
}

/// 共享网关连接池，不在服务启动时向外建立连接。
#[derive(Clone)]
pub struct BifrostClient {
    http: Client,
    base: Url,
    management_key: Option<String>,
}

/// 实时目录中的单个模型，参考价格统一以美元/token 计量。
#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub provider: String,
    pub model: String,
    pub context_window: Option<u64>,
    /// Bifrost 目录以美元/token 报价。
    pub input_cost_per_token: Option<Decimal>,
    pub output_cost_per_token: Option<Decimal>,
}
pub(super) fn number(value: &Value) -> Option<Decimal> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.is_number().then(|| value.to_string()))?
        .parse()
        .ok()
}
pub(super) fn identifier(value: &str) -> Result<(), AppError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(bad("服务商或密钥标识无效"));
    }
    Ok(())
}

impl BifrostClient {
    pub fn new(c: &AppConfig) -> anyhow::Result<Self> {
        let base = super::endpoint(&c.bifrost_base_url)
            .map_err(|_| anyhow::anyhow!("BIFROST_BASE_URL 无效"))?;
        let http = Client::builder()
            .timeout(Duration::from_secs(c.bifrost_timeout_seconds.get()))
            .connect_timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            base,
            management_key: c.bifrost_management_key.clone(),
        })
    }
    pub fn base_url(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }
    fn url(&self, parts: &[&str]) -> Result<Url, AppError> {
        let mut url = self.base.clone();
        if parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
        {
            return Err(bad("无效的网关路径"));
        }
        url.path_segments_mut()
            .map_err(|_| AppError::Internal)?
            .pop_if_empty()
            .extend(parts);
        Ok(url)
    }
    /// 错误响应可能含上游密钥或原始请求，客户端只收到本地分类的错误。
    async fn checked(req: reqwest::RequestBuilder) -> Result<reqwest::Response, AppError> {
        let res = req.send().await.map_err(|_| unavailable())?;
        match res.status().as_u16() {
            200..=299 => Ok(res),
            404 => Err(AppError::NotFound),
            409 => Err(AppError::Conflict("网关配置冲突".into())),
            400 | 422 => Err(bad("Bifrost 未接受请求参数")),
            429 => Err(AppError::TooManyRequests),
            _ => Err(unavailable()),
        }
    }
    pub async fn management(
        &self,
        method: Method,
        path: &[&str],
        query: &[(String, String)],
        body: Option<Value>,
    ) -> Result<Value, AppError> {
        let mut req = self.http.request(method, self.url(path)?).query(query);
        if let Some(key) = &self.management_key {
            req = req.bearer_auth(key);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = Self::checked(req).await?;
        if res.status().as_u16() == 204 || res.content_length() == Some(0) {
            return Ok(Value::Null);
        }
        super::read_json(res, 16 * 1024 * 1024).await
    }
    pub async fn get(&self, path: &[&str]) -> Result<Value, AppError> {
        self.management(Method::GET, path, &[], None).await
    }
    pub async fn version(&self) -> Result<Option<String>, AppError> {
        let mut req = self
            .http
            .get(self.url(&["api", "version"])?)
            .timeout(Duration::from_secs(3));
        if let Some(key) = &self.management_key {
            req = req.bearer_auth(key);
        }
        let res = req.send().await.map_err(|_| unavailable())?;
        if !res.status().is_success() {
            return Ok(None);
        }
        let bytes = super::read_bytes(res, 4096).await?;
        let version = match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::String(s)) => Some(s),
            Ok(v) => v["version"].as_str().map(str::to_owned),
            Err(_) => std::str::from_utf8(&bytes).ok().map(str::to_owned),
        };
        Ok(version
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()))
    }
    pub async fn direct_enabled(&self) -> Result<bool, AppError> {
        let cfg = self.get(&["api", "config"]).await?;
        Ok(cfg
            .pointer("/client_config/allow_direct_keys")
            .or_else(|| cfg.pointer("/client/allow_direct_keys"))
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }
    /// 管理目录按 offset 分页；部分版本将上下文和价格单列在 details。
    async fn model_rows(
        &self,
        path: &[&str],
        selector: Option<(&str, &str)>,
    ) -> Result<Vec<Value>, AppError> {
        let mut rows = Vec::new();
        loop {
            let mut query = vec![
                ("unfiltered".into(), "true".into()),
                ("limit".into(), "500".into()),
                ("offset".into(), rows.len().to_string()),
            ];
            if let Some((provider, model)) = selector {
                query.extend([
                    ("provider".into(), provider.into()),
                    ("query".into(), model.into()),
                ]);
            }
            let page = self.management(Method::GET, path, &query, None).await?;
            let models = page.get("models");
            let batch = json_array(match models {
                None | Some(Value::Null) => page.get("data").or(models),
                _ => models,
            })?;
            rows.extend(batch.iter().cloned());
            if batch.is_empty()
                || page["total"]
                    .as_u64()
                    .is_none_or(|total| rows.len() as u64 >= total)
            {
                return Ok(rows);
            }
            if rows.len() > 100_000 {
                return Err(AppError::BadGateway);
            }
        }
    }
    pub async fn models(
        &self,
        selector: Option<(&str, &str)>,
    ) -> Result<Vec<CatalogModel>, AppError> {
        let rows = self.model_rows(&["api", "models"], selector).await?;
        let details = if !rows.is_empty() {
            match self
                .model_rows(&["api", "models", "details"], selector)
                .await
            {
                Ok(rows) => rows,
                Err(AppError::NotFound) => vec![],
                Err(e) => return Err(e),
            }
        } else {
            vec![]
        };
        fn identity(v: &Value) -> Option<(String, String)> {
            let raw = v["name"]
                .as_str()
                .or_else(|| v["id"].as_str())
                .or_else(|| v["model"].as_str())?;
            let (p, m) = if let Some(p) = v["provider"].as_str() {
                (p, raw.strip_prefix(&format!("{p}/")).unwrap_or(raw))
            } else {
                raw.split_once('/')
                    .or_else(|| v["owned_by"].as_str().map(|provider| (provider, raw)))?
            };
            Some((p.to_owned(), m.to_owned()))
        }
        let details: HashMap<_, _> = details
            .iter()
            .filter_map(|v| Some((identity(v)?, v)))
            .collect();
        let mut out = Vec::new();
        for row in &rows {
            let Some(key) = identity(row) else { continue };
            let detail = details.get(&key).copied().unwrap_or(row);
            if detail["is_deprecated"] == true || row["is_deprecated"] == true {
                continue;
            }
            let price = |name: &str, alt: &str| {
                detail
                    .pointer(&format!("/overridden_pricing/{name}"))
                    .and_then(number)
                    .or_else(|| number(&detail[name]))
                    .or_else(|| number(&row[name]))
                    .or_else(|| number(&detail["pricing"][alt]))
                    .or_else(|| number(&row["pricing"][alt]))
            };
            out.push(CatalogModel {
                provider: key.0,
                model: key.1,
                context_window: detail["max_input_tokens"]
                    .as_u64()
                    .or_else(|| detail["context_length"].as_u64())
                    .or_else(|| detail["context_window"].as_u64()),
                input_cost_per_token: price("input_cost_per_token", "prompt"),
                output_cost_per_token: price("output_cost_per_token", "completion"),
            });
        }
        Ok(out)
    }
    pub async fn inference(
        &self,
        payload: &Value,
        provider: &str,
        key: Option<&str>,
    ) -> Result<reqwest::Response, AppError> {
        let mut req = self
            .http
            .post(self.url(&["v1", "chat", "completions"])?)
            .json(payload);
        if let Some(key) = key {
            if !self.direct_enabled().await? {
                return Err(bad("Bifrost 未开启个人密钥直传"));
            }
            let key = validated_key(key)?;
            // 直传密钥优先于池内 Key ID。若管理员同时关闭直传，随机且未注册的 ID 会使选路失败。
            req = req
                .header("x-bf-direct-key", "true")
                .header("x-bf-api-key-id", new_id().to_string())
                .bearer_auth(key);
            match provider {
                "anthropic" => req = req.header("x-api-key", key),
                "gemini" | "vertex" => req = req.header("x-goog-api-key", key),
                _ => {}
            }
        }
        req.send().await.map_err(|_| unavailable())
    }
}
/// 禁止空值、虚拟凭据和不可用作认证头的内容，否则网关可能改选平台密钥。
pub(super) fn validated_key(key: &str) -> Result<&str, AppError> {
    let key = key.trim();
    if key.is_empty()
        || key.len() > 8192
        || key.to_ascii_lowercase().starts_with("sk-bf-")
        || key.to_ascii_lowercase().starts_with("bf-vk-")
        || !key.bytes().all(|b| (33..=126).contains(&b))
    {
        return Err(bad("服务商密钥格式无效"));
    }
    Ok(key)
}

const RELEASE_KEY: &str = "ai:bifrost:latest_release";
const RELEASE_TTL: u64 = 43200;

fn version_numbers(s: &str) -> Option<(u64, u64, u64)> {
    let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
    let mut part = || {
        let n = parts.next()?;
        if !n.bytes().all(|b| b.is_ascii_digit()) || (n.len() > 1 && n.starts_with('0')) {
            return None;
        }
        n.parse().ok()
    };
    let tuple = (part()?, part()?, part()?);
    parts.next().is_none().then_some(tuple)
}

pub(super) fn is_newer_version(current: &str, latest: &str) -> bool {
    version_numbers(current)
        .zip(version_numbers(latest))
        .is_some_and(|(a, b)| b > a)
}

fn parse_latest_transport_release(xml: &str) -> Option<(String, String)> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let version = doc
        .root_element()
        .children()
        .filter(|e| e.has_tag_name("entry"))
        .filter_map(|entry| {
            let id = entry
                .children()
                .find(|n| n.has_tag_name("id"))?
                .text()?
                .trim();
            let tag = id
                .strip_prefix("tag:github.com,2008:Repository/")?
                .split_once('/')?
                .1;
            let version = tag.strip_prefix("transports/v")?;
            if !version.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            Some((version_numbers(version)?, version))
        })
        .max_by_key(|(n, _)| *n)?
        .1;
    Some((
        format!("v{version}"),
        format!("https://github.com/maximhq/bifrost/releases/tag/transports%2Fv{version}"),
    ))
}

#[derive(Serialize, Deserialize)]
pub(super) struct Release {
    pub version: String,
    pub url: String,
    pub checked_at: String,
}

async fn fetch_release(s: &AppState) -> Option<Release> {
    let response = s
        .http
        .get(&s.config.bifrost_releases_feed_url)
        .timeout(Duration::from_millis(2500))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = super::read_bytes(response, 512 * 1024).await.ok()?;
    let (version, url) = parse_latest_transport_release(std::str::from_utf8(&bytes).ok()?)?;
    Some(Release {
        version,
        url,
        checked_at: Utc::now().to_rfc3339(),
    })
}

pub(super) async fn latest_release(s: &AppState, refresh: bool) -> Option<Release> {
    if s.config.bifrost_releases_feed_url.trim().is_empty() {
        return None;
    }
    if !refresh
        && let Ok(Some(cached)) = sn_cache::bounded(s.cache.get(RELEASE_KEY)).await
        && let Ok(release) = serde_json::from_str(&cached)
    {
        return release;
    }
    let release = fetch_release(s).await;
    let ttl = if release.is_some() { RELEASE_TTL } else { 60 };
    if let Ok(value) = serde_json::to_string(&release) {
        let _ = sn_cache::bounded(s.cache.set_ex(RELEASE_KEY, &value, ttl)).await;
    }
    release
}

pub(crate) fn start_release_checks(s: &AppState) {
    if s.config.bifrost_releases_feed_url.trim().is_empty() {
        return;
    }
    let state = s.clone();
    s.background.spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(RELEASE_TTL));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! { biased;
                _=state.shutdown.cancelled()=>break,
                _=async {timer.tick().await; latest_release(&state,true).await;}=>{}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_transports_only() {
        let entries = [
            "plugins/v10.0.0",
            "ent-v3.0.0",
            "transports/v2.8.1",
            "transports/v2.9.0-rc1",
            "transports/v2.10.0-alpha",
            "transports/v3.0.0-beta",
            "transports/v2.7.0",
        ]
        .map(|tag| {
            format!("<entry><id>tag:github.com,2008:Repository/951115072/{tag}</id></entry>")
        })
        .join("");
        assert_eq!(
            parse_latest_transport_release(&format!("<feed>{entries}</feed>")),
            Some((
                "v2.8.1".into(),
                "https://github.com/maximhq/bifrost/releases/tag/transports%2Fv2.8.1".into()
            ))
        );
        assert!(parse_latest_transport_release("<feed/>").is_none());
    }
    #[test]
    fn versions_compare_numerically() {
        for (latest, newer) in [
            ("v2.7.0", false),
            ("v2.8.0", true),
            ("v2.10.0", true),
            ("v2.6.9", false),
            ("bad", false),
        ] {
            assert_eq!(is_newer_version("v2.7.0", latest), newer);
        }
    }
}
