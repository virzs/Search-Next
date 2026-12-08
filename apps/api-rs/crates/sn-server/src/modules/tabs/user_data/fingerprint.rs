//! 对键已排序的 JSON 计算指纹。仅规范化数字的编码，不改变保存的快照及其字节配额。
use bigdecimal::BigDecimal;
use serde::{Serialize, Serializer, ser::Error};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sn_core::error::AppError;

/// PostgreSQL JSONB 可能改写指数和小数末尾的零。按十进制精确值编码，避免下载后重新同步产生重复版本。
struct Canonical<'a>(&'a Value);

impl Serialize for Canonical<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Array(values) => serializer.collect_seq(values.iter().map(Canonical)),
            Value::Object(values) => {
                serializer.collect_map(values.iter().map(|(key, value)| (key, Canonical(value))))
            }
            Value::Number(n) => {
                if let Some(v) = n.as_i64() {
                    return serializer.serialize_i64(v);
                }
                if let Some(v) = n.as_u64() {
                    return serializer.serialize_u64(v);
                }
                let decimal = n
                    .to_string()
                    .parse::<BigDecimal>()
                    .map_err(S::Error::custom)?;
                // PostgreSQL NUMERIC 的精度也受限，拒绝异常指数而不按指数展开字符串。
                if decimal.fractional_digit_count().unsigned_abs() > i32::MAX as u64 {
                    return Err(S::Error::custom("快照数字超出可存储范围"));
                }
                let decimal = decimal.normalized();
                // 规则固定，不依赖 BigDecimal 的默认展示配置。科学记数法避免展开超长零串。
                let representation = if (-20..=20).contains(&decimal.fractional_digit_count()) {
                    decimal.to_plain_string()
                } else {
                    decimal.to_scientific_notation()
                };
                let n = representation
                    .parse::<serde_json::Number>()
                    .map_err(S::Error::custom)?;
                n.serialize(serializer)
            }
            scalar => scalar.serialize(serializer),
        }
    }
}

/// 同步入口在阻塞线程内调用，直接向摘要算法写入规范化 JSON，避免分配第二份正文。
pub(super) fn digest(sorted: &Value) -> Result<String, AppError> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &Canonical(sorted))
        .map_err(|_| AppError::BadRequest("快照数字超出可存储范围".into()))?;
    Ok(hex::encode(hash.finalize()))
}
