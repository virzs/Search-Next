//! 以文件签名识别二进制内容。文本没有通用魔数，仅在确认为文本后使用服务端文件名映射。
use crate::{Error, Result};
use bytes::Bytes;
use sha2::{Digest, Sha256};

/// 静态服务只需要读取有限前缀，范围请求也从文件起点识别类型。
pub const PREFIX_BYTES: usize = 8192;

/// 略过 XML 声明与注释以识别根元素。无法安全识别的标记内容作为 XML 下载。
fn markup(mut text: &str) -> Option<&'static str> {
    loop {
        text = text.trim_start();
        if let Some(rest) = text.strip_prefix("<?") {
            text = rest.split_once("?>")?.1;
        } else if let Some(rest) = text.strip_prefix("<!--") {
            text = rest.split_once("-->")?.1;
        } else {
            break;
        }
    }
    let lower = text.strip_prefix('<')?.to_ascii_lowercase();
    let root = lower
        .split(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
        .next()?;
    Some(match root {
        "svg" => "image/svg+xml",
        "!doctype" if lower.starts_with("!doctype svg") => "image/svg+xml",
        "!doctype" | "html" | "head" | "body" | "script" => "text/html",
        _ => "application/xml",
    })
}

/// 处理 UTF BOM 与采样尾部不完整的 UTF-8 字符，带控制字节的内容不作为普通文本处理。
fn text_prefix(prefix: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let text = if prefix.starts_with(&[0xff, 0xfe]) || prefix.starts_with(&[0xfe, 0xff]) {
        let little = prefix[0] == 0xff;
        let units = prefix[2..].chunks_exact(2).map(|p| {
            if little {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        });
        Cow::Owned(
            char::decode_utf16(units)
                .collect::<std::result::Result<String, _>>()
                .ok()?,
        )
    } else {
        let text = match std::str::from_utf8(prefix) {
            Ok(s) => s,
            Err(e) if e.error_len().is_none() => {
                std::str::from_utf8(&prefix[..e.valid_up_to()]).ok()?
            }
            Err(_) => return None,
        };
        Cow::Borrowed(text)
    };
    (!text
        .chars()
        .any(|c| c.is_control() && !c.is_ascii_whitespace()))
    .then_some(text)
}

/// 优先使用字节签名，未知二进制文件使用通用类型，客户端提供的 MIME 不参与推断。
pub fn media_type(prefix: &[u8], name: &str) -> &'static str {
    let prefix = &prefix[..prefix.len().min(PREFIX_BYTES)];
    if let Ok(format) = image::guess_format(prefix) {
        return format.to_mime_type();
    }
    // SVG 和 HTML 都可能带 XML 声明。先检查根元素，避免把 SVG 的注释当成 HTML 签名。
    let text = text_prefix(prefix);
    let extension = mime_guess::from_path(name).first_raw();
    if let Some(text) = &text {
        let text = text.trim_start_matches('\u{feff}').trim_start();
        if let Some(kind) = markup(text) {
            return if kind == "text/html" && extension == Some("application/xhtml+xml") {
                "application/xhtml+xml"
            } else {
                kind
            };
        }
    }
    if let Some(kind) = infer::get(prefix) {
        return kind.mime_type();
    }
    if text.is_some() {
        return match extension {
            Some(m)
                if (m.starts_with("text/") && !matches!(m, "text/html" | "text/xml"))
                    || matches!(
                        m,
                        "application/javascript"
                            | "application/ecmascript"
                            | "application/x-javascript"
                            | "application/json"
                            | "application/manifest+json"
                    ) =>
            {
                m
            }
            _ => "text/plain",
        };
    }
    "application/octet-stream"
}

/// 可作为活动文档或脚本解释的类型，一律从普通静态入口以附件下发。
pub fn is_sensitive(mime: &str) -> bool {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    mime.ends_with("+xml")
        || matches!(
            mime.as_str(),
            "text/html"
                | "text/xml"
                | "application/xml"
                | "text/javascript"
                | "application/javascript"
                | "application/ecmascript"
                | "text/ecmascript"
                | "application/x-javascript"
                | "application/pdf"
        )
}

/// 在阻塞线程池检查声明与实际内容，并对完整原始字节计算十六进制摘要。
pub async fn inspect(
    bytes: Bytes,
    name: String,
    declared: String,
) -> Result<(&'static str, String)> {
    tokio::task::spawn_blocking(move || {
        let declared: mime::Mime = declared
            .parse()
            .map_err(|_| Error::Invalid("文件 MIME 类型无效"))?;
        let kind = media_type(&bytes, &name);
        if declared.type_() == mime::IMAGE
            && declared.essence_str() != "image/svg+xml"
            && (!kind.starts_with("image/") || kind == "image/svg+xml")
        {
            return Err(Error::Invalid("文件内容与声明的图片类型不符"));
        }
        Ok((kind, hex::encode(Sha256::digest(&bytes))))
    })
    .await
    .map_err(|_| Error::Worker)?
}
