//! 约束本地文件与 R2 共用的对象键。路径验证发生在 URL 编码前，目录分隔符与文件名按不同规则处理。

use crate::{Error, Result};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use uuid::Uuid;

/// 校验单个路径段，拒绝控制字符、相对目录标记和跨平台保留文件名。
fn component(value: &str) -> Result<()> {
    if value.is_empty()
        || matches!(value, "." | "..")
        || value.ends_with([' ', '.'])
        || value.len() > 240
        || value.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '%' | '?' | '*' | '<' | '>' | '|' | '"'
                )
        })
    {
        return Err(Error::Invalid("文件名或目录包含无效字符"));
    }
    let stem = value.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    {
        return Err(Error::Invalid("文件名为系统保留名称"));
    }
    Ok(())
}

/// 校验每一级相对目录，空字符串表示直接存放在根目录。
pub fn sanitize_dir(dir: &str) -> Result<String> {
    if dir.is_empty() {
        return Ok(String::new());
    }
    if dir.len() > 1024 {
        return Err(Error::Invalid("目录过长"));
    }
    for part in dir.split('/') {
        component(part)?;
    }
    Ok(dir.to_owned())
}
/// 在已校验的目录内为原始文件名添加 UUIDv7 前缀，避免并发上传同名文件相互覆盖。
pub fn build_object_key(dir: &str, filename: &str) -> Result<String> {
    let dir = sanitize_dir(dir)?;
    component(filename)?;
    if filename.len() > 200 {
        return Err(Error::Invalid("文件名过长"));
    }
    let leaf = format!("{}-{filename}", Uuid::now_v7());
    let key = if dir.is_empty() {
        leaf
    } else {
        format!("{dir}/{leaf}")
    };
    validate_key(&key)?;
    Ok(key)
}
/// 校验完整对象键的长度和每一级路径段，绝对路径和空段均会被拒绝。
pub fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 1024 {
        return Err(Error::Invalid("对象键无效"));
    }
    for part in key.split('/') {
        component(part)?;
    }
    Ok(())
}
/// 对已校验的键进行 URL 路径编码，保留目录分隔符。
pub(crate) fn url_key(key: &str) -> String {
    const PATH: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~')
        .remove(b'/');
    utf8_percent_encode(key, PATH).to_string()
}
