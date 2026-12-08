//! 在阻塞线程池解析应用和网页壁纸 ZIP。接收字节数、目录项数量和展开字节数分别受限，校验后的成员才可交给发布流程。

use super::prelude::*;
use axum::{body::Bytes, extract::Multipart};
use std::{
    collections::{BTreeMap, HashSet},
    io::{Cursor, Read},
};

/// OpenAPI 描述的单个二进制包上传字段。
#[derive(ToSchema)]
pub struct PackageUpload {
    #[schema(value_type=String,format=Binary,rename="file")]
    _file: Vec<u8>,
}
/// 包大小预算采用二进制兆字节，以便压缩和展开限制使用同一单位。
pub const MIB: usize = 1024 * 1024;
/// 按应用包或网页壁纸包选择压缩体积、展开体积和成员数量的预算。
#[derive(Clone, Copy)]
pub enum PackageKind {
    App,
    Wallpaper,
}
impl PackageKind {
    /// 应用包限 50 MiB、壁纸包限 30 MiB，在接收 Multipart 字节时执行。
    fn compressed(self) -> usize {
        match self {
            Self::App => 50 * MIB,
            Self::Wallpaper => 30 * MIB,
        }
    }
    /// 全部成员共享展开预算，应用包为 100 MiB，壁纸包为 80 MiB。
    fn expanded(self) -> usize {
        match self {
            Self::App => 100 * MIB,
            Self::Wallpaper => 80 * MIB,
        }
    }
    /// 应用包限 1000 项，壁纸包限 500 项，目录项也计入总数。
    fn count(self) -> usize {
        match self {
            Self::App => 1000,
            Self::Wallpaper => 500,
        }
    }
}
/// 持有原始包、已校验的文件、表单附加字段及占用的并发许可。
pub struct Package {
    _permit: tokio::sync::SemaphorePermit<'static>,
    pub fields: BTreeMap<String, String>,
    pub filename: String,
    pub original: Bytes,
    pub files: BTreeMap<String, Bytes>,
}
/// 判断清单中的包名或版本是否可作为单个安全路径段。
pub fn segment(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 100
        && v.as_bytes()[0].is_ascii_alphanumeric()
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
/// 提取小写后缀，用于包成员的类型筛选。
pub fn ext(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}
/// 以对象键规则验证包内相对路径，在访问存储前拒绝越界或歧义路径。
pub fn safe(path: &str) -> Result<(), AppError> {
    sn_storage::validate_key(path).map_err(|_| bad("包内文件路径无效"))
}
/// 对路径段作 URL 编码并保留目录结构，供包文件路由使用。
pub fn encoded(path: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(path, SET).to_string()
}
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// 有界接收一个 Multipart 包，再将同一份原始数据交给阻塞线程解压。
pub async fn read(mut form: Multipart, kind: PackageKind) -> Result<Package, AppError> {
    let permit = WORKERS.acquire().await.map_err(|_| AppError::Internal)?;
    let mut uploaded = None;
    let mut fields = BTreeMap::new();
    while let Some(mut field) = form.next_field().await.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            AppError::PayloadTooLarge
        } else {
            bad("Multipart 格式无效")
        }
    })? {
        let Some(filename) = field.file_name().map(str::to_owned) else {
            let name = field.name().unwrap_or("").to_owned();
            let mut text = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(|_| bad("表单字段无效"))? {
                if chunk.len() > 4096 - text.len() {
                    return Err(bad("包字段过大"));
                }
                text.extend_from_slice(&chunk);
            }
            let data = String::from_utf8(text).map_err(|_| bad("表单字段须为 UTF-8"))?;
            if fields.len() >= 16 || fields.contains_key(&name) {
                return Err(bad("包字段过大"));
            }
            fields.insert(name, data);
            continue;
        };
        if uploaded.is_some() {
            return Err(bad("每次仅可上传一个包"));
        }
        safe(&filename)?;
        if filename.contains('/') {
            return Err(bad("包文件名须为单一文件名"));
        }
        let extension = ext(&filename);
        let valid = match kind {
            PackageKind::App => matches!(extension.as_str(), "zip" | "snapp"),
            PackageKind::Wallpaper => extension == "snwall",
        };
        if !valid {
            return Err(bad("包文件扩展名不正确"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(|_| bad("读取包文件失败"))? {
            if chunk.len() > kind.compressed() - bytes.len() {
                return Err(AppError::PayloadTooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        uploaded = Some((filename, Bytes::from(bytes)));
    }
    let (filename, original) = uploaded.ok_or_else(|| bad("缺少包文件"))?;
    tokio::task::spawn_blocking(move || {
        let files = unpack(&original, kind)?;
        Ok(Package {
            _permit: permit,
            filename,
            original,
            files,
            fields,
        })
    })
    .await
    .map_err(|_| bad("无法解析压缩包"))?
}
/// 核对中央目录与文件数，再逐项验证路径、类型和实际展开大小，拒绝冲突名称。
fn unpack(bytes: &[u8], kind: PackageKind) -> Result<BTreeMap<String, Bytes>, AppError> {
    // 先从目录结束记录核对条目数和中央目录边界，在构造 ZIP 索引前拒绝超预算文件。
    let tail = &bytes[bytes.len().saturating_sub(65557)..];
    let (index, end) = tail
        .windows(22)
        .enumerate()
        .rev()
        .find(|(i, w)| {
            w.starts_with(b"PK\x05\x06")
                && i + 22 + usize::from(u16::from_le_bytes([w[20], w[21]])) == tail.len()
        })
        .ok_or_else(|| bad("缺少 ZIP 目录"))?;
    let count = u16::from_le_bytes([end[10], end[11]]) as usize;
    let offset = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
    let length = u32::from_le_bytes(end[12..16].try_into().unwrap()) as usize;
    if end[4..8] != [0; 4]
        || end[8..10] != end[10..12]
        || offset.checked_add(length) != Some(bytes.len() - tail.len() + index)
    {
        return Err(bad("不支持分卷或 ZIP64 包"));
    }
    if count == 0 || count > kind.count() {
        return Err(bad("包内文件数量超出限制"));
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| bad("ZIP 格式无效"))?;
    if zip.len() != count {
        return Err(bad("ZIP 目录包含重复文件或数量不一致"));
    }
    let mut files = BTreeMap::new();
    let mut names = HashSet::new();
    let mut total = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|_| bad("无法读取 ZIP 项"))?;
        let is_dir = entry.is_dir();
        let name = std::str::from_utf8(entry.name_raw()).map_err(|_| bad("文件名须为 UTF-8"))?;
        let name = name.strip_suffix('/').unwrap_or(name).to_owned();
        safe(&name)?;
        let unix = entry.unix_mode().unwrap_or(0) & 0o170000;
        if entry.encrypted()
            || entry.is_symlink()
            || (unix != 0 && unix != if is_dir { 0o040000 } else { 0o100000 })
            || !names.insert(name.to_lowercase())
        {
            return Err(bad("不支持链接、特殊文件、加密或重复路径"));
        }
        if is_dir {
            continue;
        }
        if matches!(kind, PackageKind::Wallpaper)
            && !matches!(
                ext(&name).as_str(),
                "html"
                    | "css"
                    | "js"
                    | "mjs"
                    | "json"
                    | "map"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "webp"
                    | "gif"
                    | "svg"
                    | "ico"
                    | "avif"
                    | "woff"
                    | "woff2"
                    | "ttf"
                    | "otf"
                    | "mp4"
                    | "webm"
                    | "mp3"
                    | "ogg"
                    | "wav"
                    | "wasm"
            )
        {
            return Err(bad("壁纸包含未允许的文件类型"));
        }
        // 声明长度只能用于预检。实际读取再多取一个字节作比较，防止伪造小尺寸绕过展开预算。
        let length = entry.size();
        if length > (kind.expanded() - total) as u64
            || matches!(kind, PackageKind::App) && length > sn_storage::MAX_OBJECT_BYTES as u64
        {
            return Err(AppError::PayloadTooLarge);
        }
        let mut data = Vec::new();
        entry
            .take(length + 1)
            .read_to_end(&mut data)
            .map_err(|_| bad("ZIP 内容损坏"))?;
        if data.len() as u64 != length {
            return Err(bad("ZIP 声明大小与解压结果不同"));
        }
        total += data.len();
        files.insert(name, Bytes::from(data));
    }
    let file_names: HashSet<_> = files.keys().map(|p| p.to_lowercase()).collect();
    for path in &names {
        for (end, _) in path.match_indices('/') {
            if file_names.contains(&path[..end]) {
                return Err(bad("文件与目录路径冲突"));
            }
        }
    }
    Ok(files)
}
