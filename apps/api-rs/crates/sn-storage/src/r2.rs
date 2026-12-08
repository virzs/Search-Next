//! 使用路径式 S3 接口访问 Cloudflare R2。rusty-s3 负责 SigV4 签名，reqwest 负责传输及响应大小检查。

use crate::{
    Error, MAX_OBJECT_BYTES, ObjectMeta, Result,
    key::{url_key, validate_key},
};
use bytes::Bytes;
use reqwest::{Client, StatusCode, Url, header};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use serde::Serialize;
use std::{collections::BTreeMap, time::Duration};
use utoipa::ToSchema;

/// 建立驱动所需的端点、桶和服务端凭据，自定义域名只用于公开读取。
pub struct R2Config {
    pub endpoint: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub custom_domain: Option<String>,
}
/// 客户端直传使用的限时 URL 与已签名请求头，两者需配套使用。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PresignedRequest {
    pub upload_url: String,
    /// 上传方须发送的签名请求头，不能在签发后改变对应值。
    pub headers: BTreeMap<String, String>,
    pub expires_in: u64,
}

/// 持有桶、签名凭据、共享 HTTP 客户端及可选公开域名。
#[derive(Clone)]
pub struct R2Storage {
    bucket: Bucket,
    credentials: Credentials,
    client: Client,
    domain: Option<String>,
}

/// 校验端点的协议和地址组成，仅允许回环主机使用明文 HTTP。
fn base_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).map_err(|_| Error::Config)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Config);
    }
    let loopback = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if url.scheme() == "http" && !loopback {
        return Err(Error::Config);
    }
    Ok(url)
}
/// 将签名有效期限制为 1 秒到 7 天，超出范围时拒绝生成 URL。
fn ttl(seconds: u64) -> Result<Duration> {
    if !(1..=604800).contains(&seconds) {
        return Err(Error::Invalid("签名有效期须在 1 至 604800 秒之间"));
    }
    Ok(Duration::from_secs(seconds))
}
impl R2Storage {
    /// 校验凭据、桶名与端点后，创建使用 auto 区域的路径式桶。
    pub fn new(config: R2Config, client: Client) -> Result<Self> {
        if config.access_key_id.trim().is_empty()
            || config.secret_access_key.trim().is_empty()
            || config.bucket.is_empty()
            || !config
                .bucket
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
            || matches!(config.bucket.as_str(), "." | "..")
        {
            return Err(Error::Config);
        }
        let mut endpoint = base_url(&config.endpoint)?;
        if !endpoint.path().ends_with('/') {
            endpoint
                .path_segments_mut()
                .map_err(|_| Error::Config)?
                .push("");
        }
        let bucket = Bucket::new(endpoint, UrlStyle::Path, config.bucket, "auto")
            .map_err(|_| Error::Config)?;
        let domain = config
            .custom_domain
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(|domain| {
                if domain.contains("://") {
                    base_url(domain)
                } else {
                    base_url(&format!("https://{domain}"))
                }
            })
            .transpose()?
            .map(|u| u.as_str().trim_end_matches('/').to_owned());
        Ok(Self {
            bucket,
            credentials: Credentials::new(config.access_key_id, config.secret_access_key),
            client,
            domain,
        })
    }

    /// 返回不含签名的桶地址，用于判断直传期间是否切换了存储目的地。
    pub fn location(&self) -> Result<String> {
        self.bucket
            .object_url("")
            .map(String::from)
            .map_err(|_| Error::Config)
    }

    /// 为指定键与 MIME 类型签发限时、只允许新建对象的 PUT 请求。
    pub fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        expires_secs: u64,
    ) -> Result<PresignedRequest> {
        self.sign_put(key, content_type, expires_secs, None, None)
    }
    /// 将预期字节数也纳入签名，直传客户端须发送相同的 Content-Length。
    pub fn presign_put_sized(
        &self,
        key: &str,
        content_type: &str,
        expires_secs: u64,
        size: u64,
    ) -> Result<PresignedRequest> {
        if size > MAX_OBJECT_BYTES as u64 {
            return Err(Error::Limit);
        }
        self.sign_put(key, content_type, expires_secs, Some(size), None)
    }
    /// 将内容类型和条件写入头纳入 SigV4，避免复用签名覆盖已有对象。
    fn sign_put(
        &self,
        key: &str,
        content_type: &str,
        expires_secs: u64,
        size: Option<u64>,
        existing_etag: Option<&str>,
    ) -> Result<PresignedRequest> {
        validate_key(key)?;
        content_type
            .parse::<mime::Mime>()
            .map_err(|_| Error::Invalid("MIME 类型无效"))?;
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        action.headers_mut().insert("content-type", content_type);
        // 客户端签名只能新建；仅服务端可凭刚刚读取的强 ETag 校正同一个对象的媒体类型。
        let (condition, value) =
            existing_etag.map_or(("if-none-match", "*"), |tag| ("if-match", tag));
        action.headers_mut().insert(condition, value);
        let mut headers = BTreeMap::from([
            ("Content-Type".into(), content_type.into()),
            (
                if existing_etag.is_some() {
                    "If-Match"
                } else {
                    "If-None-Match"
                }
                .into(),
                value.into(),
            ),
        ]);
        if crate::integrity::is_sensitive(content_type) {
            action
                .headers_mut()
                .insert("content-disposition", "attachment");
            headers.insert("Content-Disposition".into(), "attachment".into());
        }
        if let Some(size) = size {
            // 直传申请已声明字节数，此处让存储端也能验证长度约束。
            let length = size.to_string();
            action
                .headers_mut()
                .insert("content-length", length.clone());
            headers.insert("Content-Length".into(), length);
        }
        Ok(PresignedRequest {
            upload_url: action.sign(ttl(expires_secs)?).into(),
            headers,
            expires_in: expires_secs,
        })
    }
    /// 为配置了公开域名的桶拼接编码后的对象路径，否则返回 None。
    pub fn public_url(&self, key: &str) -> Result<Option<String>> {
        validate_key(key)?;
        Ok(self
            .domain
            .as_ref()
            .map(|domain| format!("{domain}/{}", url_key(key))))
    }
    /// 有公开域名时直接生成地址，私有桶则按有效期签发 GET。
    pub fn public_or_signed_get_url(&self, key: &str, expires_secs: u64) -> Result<String> {
        if let Some(url) = self.public_url(key)? {
            return Ok(url);
        }
        Ok(self
            .bucket
            .get_object(Some(&self.credentials), key)
            .sign(ttl(expires_secs)?)
            .into())
    }
    /// 将字节发送到限时签名地址，并保留签名时约定的条件写入头。
    pub async fn put_object(&self, key: &str, bytes: Bytes, content_type: &str) -> Result<()> {
        if bytes.len() > MAX_OBJECT_BYTES {
            return Err(Error::Limit);
        }
        let request = self.presign_put(key, content_type, 300)?;
        self.send_put(request, bytes).await
    }
    /// 更正已验证直传对象的 HTTP 元数据。条件 PUT 保持对象键稳定，也不覆盖校验后的并发变更。
    pub async fn set_verified_type(
        &self,
        key: &str,
        bytes: Bytes,
        content_type: &str,
        etag: Option<&str>,
    ) -> Result<()> {
        if bytes.len() > MAX_OBJECT_BYTES {
            return Err(Error::Limit);
        }
        let tag = etag
            .filter(|v| {
                v.len() > 2
                    && v.starts_with('"')
                    && v.ends_with('"')
                    && !v[1..v.len() - 1].contains('"')
            })
            .ok_or(Error::Protocol)?;
        let request = self.sign_put(key, content_type, 300, None, Some(tag))?;
        self.send_put(request, bytes).await
    }
    /// 原样发送参与 SigV4 的请求头，保持类型和写入前提一致。
    async fn send_put(&self, request: PresignedRequest, bytes: Bytes) -> Result<()> {
        let mut put = self.client.put(request.upload_url);
        for (name, value) in request.headers {
            put = put.header(name, value);
        }
        check(put.body(bytes).send().await?.status())
    }
    /// 使用签名 HEAD 校验远端对象及其元数据，404 表示对象不存在。
    pub async fn head_object(&self, key: &str) -> Result<Option<ObjectMeta>> {
        validate_key(key)?;
        let url = self
            .bucket
            .head_object(Some(&self.credentials), key)
            .sign(Duration::from_secs(300));
        let response = self.client.head(url).send().await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        check(response.status())?;
        let headers = response.headers();
        let size = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .ok_or(Error::Protocol)?;
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        Ok(Some(ObjectMeta { size, content_type }))
    }
    /// 对响应声明长度和逐块累计长度分别设限，防止无长度响应占用过多内存。
    pub async fn get_object(&self, key: &str) -> Result<Vec<u8>> {
        Ok(self.get_with_etag(key).await?.0)
    }
    /// 返回同一次有限大小 GET 的字节和 ETag，用于直传完成时的条件校正。
    pub async fn get_with_etag(&self, key: &str) -> Result<(Vec<u8>, Option<String>)> {
        validate_key(key)?;
        let url = self
            .bucket
            .get_object(Some(&self.credentials), key)
            .sign(Duration::from_secs(300));
        let mut response = self.client.get(url).send().await?;
        check(response.status())?;
        if response
            .content_length()
            .is_some_and(|n| n > MAX_OBJECT_BYTES as u64)
        {
            return Err(Error::Limit);
        }
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() > MAX_OBJECT_BYTES - data.len() {
                return Err(Error::Limit);
            }
            data.extend_from_slice(&chunk);
        }
        Ok((data, etag))
    }
    /// 使用签名 DELETE 清理对象，远端返回 404 时也算成功。
    pub async fn delete_object(&self, key: &str) -> Result<()> {
        validate_key(key)?;
        let url = self
            .bucket
            .delete_object(Some(&self.credentials), key)
            .sign(Duration::from_secs(300));
        let code = self.client.delete(url).send().await?.status();
        if code == StatusCode::NOT_FOUND {
            return Ok(());
        }
        check(code)
    }
}
/// 将 R2 的 HTTP 状态归类为成功、缺失、对象冲突或其他远端错误。
fn check(code: StatusCode) -> Result<()> {
    match code {
        c if c.is_success() => Ok(()),
        StatusCode::NOT_FOUND => Err(Error::Missing),
        StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => Err(Error::Exists),
        c => Err(Error::Remote(c.as_u16())),
    }
}
