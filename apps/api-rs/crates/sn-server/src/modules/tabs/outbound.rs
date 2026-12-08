//! 为用户提供的外部 URL 提供受限出站访问。先检查 DNS 返回的全部地址，再将结果固定给本次连接。重定向逐跳重新校验。

use crate::modules::bad;
use reqwest::{
    Client, Method, Url,
    header::{HeaderMap, LOCATION},
};
use sn_core::error::AppError;
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

const DEADLINE: Duration = Duration::from_secs(5);
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// 只接受具有主机的 HTTP(S) 地址，拒绝 URL 中嵌入的凭据。
pub(super) fn url(value: &str) -> Result<Url, AppError> {
    let mut url = Url::parse(value).map_err(|_| bad("URL 格式无效"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
    {
        return Err(bad("仅支持不含凭据的 HTTP(S) URL"));
    }
    url.set_fragment(None);
    Ok(url)
}

/// 按 IPv4 和 IPv6 地址类别排除本地、私网及其他保留范围。
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(matches!(a, 0 | 10 | 127)
                || a >= 224
                || a == 100 && (64..128).contains(&b)
                || a == 169 && b == 254
                || a == 172 && (16..32).contains(&b)
                || a == 192 && (b == 168 || b == 0 && matches!(c, 0 | 2) || b == 88 && c == 99)
                || a == 198 && (b == 18 || b == 19 || b == 51 && c == 100)
                || a == 203 && b == 0 && c == 113
                || a == 192 && matches!((b, c), (31, 196) | (52, 193) | (175, 48)))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..0x4000).contains(&first)
                && first != 0x2002
                && first != 0x3fff
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                && !(first == 0x2620 && second == 0x004f)
        }
    }
}

/// 负责受限网络请求，生产默认策略只允许通过检查的公网地址。
#[derive(Clone, Default)]
pub struct PublicNetwork {
    fixture: Option<SocketAddr>,
}
impl PublicNetwork {
    /// 仅测试夹具通过 Rust API 指定单个本地 HTTP 服务。
    pub fn loopback_fixture(address: SocketAddr) -> Self {
        assert!(address.ip().is_loopback());
        Self {
            fixture: Some(address),
        }
    }
    /// 校验解析出的每个地址，并将该集合固定给禁用系统代理和自动重定向的客户端。
    pub(crate) async fn client(&self, url: &Url) -> Result<Client, AppError> {
        let host = url
            .host_str()
            .ok_or_else(|| bad("缺少主机名"))?
            .trim_matches(['[', ']']);
        let port = url.port_or_known_default().ok_or_else(|| bad("缺少端口"))?;
        let addresses: Vec<_> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, port)],
            Err(_) => tokio::net::lookup_host((host, port))
                .await
                .map_err(|_| bad("域名解析失败"))?
                .collect(),
        };
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|a| !public(a.ip()) && self.fixture != Some(*a))
        {
            return Err(bad("目标地址不属于允许访问的公网范围"));
        }
        Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(DEADLINE)
            // 将实际连接固定到刚刚检查过的地址集合，避免连接阶段再次查询 DNS 而改变目的地。
            .resolve_to_addrs(host, &addresses)
            .user_agent("Search-Next/Tabs")
            .build()
            .map_err(|_| AppError::Internal)
    }
    /// 在同一截止时间内逐跳请求并限制正文大小，携带自定义头时不跟随重定向。
    pub async fn fetch(
        &self,
        mut target: Url,
        method: Method,
        headers: HeaderMap,
        body: Option<serde_json::Value>,
        redirects: usize,
    ) -> Result<(Url, Vec<u8>), AppError> {
        tokio::time::timeout(DEADLINE, async {
            for hop in 0..=redirects {
                let mut req = self
                    .client(&target)
                    .await?
                    .request(method.clone(), target.clone())
                    .headers(headers.clone());
                if let Some(value) = &body {
                    req = req.json(value);
                }
                let mut response = req.send().await.map_err(|_| bad("目标服务连接失败"))?;
                if response.status().is_redirection() {
                    if hop == redirects || !headers.is_empty() {
                        return Err(bad("重定向不受支持或次数过多"));
                    }
                    let next = response
                        .headers()
                        .get(LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| target.join(v).ok())
                        .ok_or_else(|| bad("无效的重定向"))?;
                    target = url(next.as_str())?;
                    continue;
                }
                if !response.status().is_success() {
                    return Err(AppError::BadRequest(format!(
                        "目标服务返回 HTTP {}",
                        response.status().as_u16()
                    )));
                }
                if response
                    .content_length()
                    .is_some_and(|n| n > MAX_BYTES as u64)
                {
                    return Err(AppError::PayloadTooLarge);
                }
                let mut data = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| bad("读取响应失败"))?
                {
                    if chunk.len() > MAX_BYTES - data.len() {
                        return Err(AppError::PayloadTooLarge);
                    }
                    data.extend_from_slice(&chunk);
                }
                return Ok((target, data));
            }
            Err(bad("无法获取目标页面"))
        })
        .await
        .map_err(|_| bad("请求超过 5 秒"))?
    }
}
