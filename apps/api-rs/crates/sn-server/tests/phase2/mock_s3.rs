use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};
use tokio::task::JoinHandle;

pub const ACCESS: &str = "local-test-access";
pub const SECRET: &str = "local-test-signing-secret";
#[derive(Default)]
struct Objects {
    data: HashMap<String, (Bytes, String)>,
    calls: Vec<(Method, String)>,
    writes_before_failure: Option<usize>,
    fail_delete: bool,
    head_size: Option<usize>,
}
pub struct MockS3 {
    pub endpoint: String,
    store: Arc<Mutex<Objects>>,
    server: JoinHandle<()>,
}
impl MockS3 {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let store = Arc::new(Mutex::new(Objects::default()));
        let router = Router::new().fallback(handle).with_state(store.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            endpoint,
            store,
            server,
        }
    }
    pub fn fail_put_after(&self, n: usize) {
        self.store.lock().unwrap().writes_before_failure = Some(n);
    }
    pub fn fail_next_delete(&self) {
        self.store.lock().unwrap().fail_delete = true;
    }
    pub fn object_count(&self) -> usize {
        self.store.lock().unwrap().data.len()
    }
    pub fn set_head_size(&self, size: Option<usize>) {
        self.store.lock().unwrap().head_size = size;
    }
    pub fn calls(&self, method: Method) -> usize {
        self.store
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(m, _)| *m == method)
            .count()
    }
}
impl Drop for MockS3 {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn hmac(key: &[u8], msg: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(msg.as_bytes());
    mac.finalize().into_bytes().to_vec()
}
fn escape(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char)
        } else {
            use std::fmt::Write;
            write!(out, "%{b:02X}").unwrap();
        }
    }
    out
}
// 使用收到的 HTTP 方法、原始路径和实际请求头独立重算签名。
fn verify(method: &Method, url: &reqwest::Url, headers: &HeaderMap) -> Option<()> {
    let mut params: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
    let signature = params.remove("X-Amz-Signature")?;
    let date = params.get("X-Amz-Date")?;
    let scope = format!("{}/auto/s3/aws4_request", date.get(..8)?);
    if params.get("X-Amz-Algorithm")? != "AWS4-HMAC-SHA256"
        || params.get("X-Amz-Credential")? != &format!("{ACCESS}/{scope}")
    {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let timestamp = chrono::NaiveDateTime::parse_from_str(date, "%Y%m%dT%H%M%SZ")
        .ok()?
        .and_utc()
        .timestamp();
    let expires: i64 = params.get("X-Amz-Expires")?.parse().ok()?;
    if !(1..=604800).contains(&expires) || now < timestamp - 30 || now > timestamp + expires {
        return None;
    }
    let signed = params.get("X-Amz-SignedHeaders")?;
    if !signed.split(';').any(|v| v == "host") {
        return None;
    }
    let mut canonical_headers = String::new();
    for name in signed.split(';') {
        let value = headers
            .get(name)?
            .to_str()
            .ok()?
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        canonical_headers.push_str(&format!("{name}:{value}\n"));
    }
    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", escape(k), escape(v)))
        .collect::<Vec<_>>()
        .join("&");
    let canonical = format!(
        "{method}\n{}\n{query}\n{canonical_headers}\n{signed}\nUNSIGNED-PAYLOAD",
        url.path()
    );
    let message = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    let day = hmac(format!("AWS4{SECRET}").as_bytes(), date.get(..8)?);
    let key = hmac(&hmac(&hmac(&day, "auto"), "s3"), "aws4_request");
    (hex::encode(hmac(&key, &message)) == signature).then_some(())
}
async fn handle(State(store): State<Arc<Mutex<Objects>>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let url = reqwest::Url::parse(&format!("http://localhost{}", parts.uri)).unwrap();
    if verify(&parts.method, &url, &parts.headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let key = url.path().to_owned();
    let data = to_bytes(body, 51 * 1024 * 1024).await.unwrap();
    let mut objects = store.lock().unwrap();
    objects.calls.push((parts.method.clone(), key.clone()));
    match parts.method {
        Method::PUT => {
            if let Some(n) = objects.writes_before_failure.take() {
                if n == 0 {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                objects.writes_before_failure = Some(n - 1);
            }
            if parts.headers.get("if-none-match").is_some_and(|v| v == "*")
                && objects.data.contains_key(&key)
            {
                return StatusCode::PRECONDITION_FAILED.into_response();
            }
            if let Some(tag) = parts.headers.get("if-match")
                && objects
                    .data
                    .get(&key)
                    .is_none_or(|(bytes, _)| tag.to_str().ok() != Some(&etag(bytes)))
            {
                return StatusCode::PRECONDITION_FAILED.into_response();
            }
            let content_type = parts.headers["content-type"].to_str().unwrap().to_owned();
            objects.data.insert(key, (data, content_type));
            StatusCode::OK.into_response()
        }
        Method::GET | Method::HEAD => {
            let Some((bytes, mime)) = objects.data.get(&key) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            Response::builder()
                .header("content-type", mime)
                .header("etag", etag(bytes))
                .header(
                    "content-length",
                    if parts.method == Method::HEAD {
                        objects.head_size.unwrap_or(bytes.len())
                    } else {
                        bytes.len()
                    },
                )
                .body(if parts.method == Method::GET {
                    Body::from(bytes.clone())
                } else {
                    Body::empty()
                })
                .unwrap()
        }
        Method::DELETE => {
            if std::mem::take(&mut objects.fail_delete) {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            objects.data.remove(&key);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

/// 模拟对象存储返回的强 ETag，以便验证媒体类型更正只作用于已读取的对象。
fn etag(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("\"{}\"", hex::encode(Sha256::digest(bytes)))
}
