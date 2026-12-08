//! 为资源服务提供本地目录和 Cloudflare R2 两种存储实现，共用对象键校验、大小上限和错误语义。

pub mod image_proc;
pub mod integrity;
mod key;
mod local;
mod r2;

use bytes::Bytes;
pub use key::{build_object_key, sanitize_dir, validate_key};
pub use local::LocalStorage;
pub use r2::{PresignedRequest, R2Config, R2Storage};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;

/// 单个普通资源对象允许的最大字节数，上传与读取路径共用此边界。
pub const MAX_OBJECT_BYTES: usize = 50 * 1024 * 1024;
/// 存储驱动及图片处理的结果，交由 HTTP 层转换为对外错误。
pub type Result<T> = std::result::Result<T, Error>;
/// 区分输入无效、对象不存在、键冲突、容量限制和驱动故障。
#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("文件或图片尺寸超过限制")]
    Limit,
    #[error("对象不存在")]
    Missing,
    #[error("对象键已存在")]
    Exists,
    #[error("存储配置不完整或无效")]
    Config,
    #[error("R2 返回 HTTP {0}")]
    Remote(u16),
    #[error("R2 响应无效")]
    Protocol,
    #[error("存储请求失败")]
    Transport,
    #[error("本地文件操作失败")]
    Io(#[source] std::io::Error),
    #[error("文件处理任务失败")]
    Worker,
}
impl From<reqwest::Error> for Error {
    fn from(_: reqwest::Error) -> Self {
        Self::Transport
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::Missing,
            std::io::ErrorKind::AlreadyExists => Self::Exists,
            _ => Self::Io(e),
        }
    }
}
/// 配置与资源记录使用的驱动标识，仅接受 local 或 r2。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    Local,
    R2,
}
impl StorageKind {
    /// 返回用于数据库筛选和配置持久化的驱动名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::R2 => "r2",
        }
    }
}
impl std::str::FromStr for StorageKind {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "local" => Ok(Self::Local),
            "r2" => Ok(Self::R2),
            _ => Err(Error::Invalid("不支持的存储服务")),
        }
    }
}
/// 仅访问对象元数据时得到的字节数与媒体类型，无需下载正文。
pub struct ObjectMeta {
    pub size: u64,
    pub content_type: String,
}

/// 两种驱动的统一调用入口，业务层可按资源所属驱动读写对象。
#[derive(Clone)]
pub enum Storage {
    Local(LocalStorage),
    R2(Box<R2Storage>),
}
impl Storage {
    /// 返回当前实例负责的存储类型，用于登记资源来源。
    pub fn kind(&self) -> StorageKind {
        match self {
            Self::Local(_) => StorageKind::Local,
            Self::R2(_) => StorageKind::R2,
        }
    }
    /// 按对象键写入内容并限制大小，目标已存在时报告冲突。
    pub async fn put_object(&self, key: &str, bytes: Bytes, content_type: &str) -> Result<()> {
        match self {
            Self::Local(s) => s.put_object(key, bytes, content_type).await,
            Self::R2(s) => s.put_object(key, bytes, content_type).await,
        }
    }
    /// 读取完整对象。驱动会限制读入内存的字节数。
    pub async fn get_object(&self, key: &str) -> Result<Vec<u8>> {
        match self {
            Self::Local(s) => s.get_object(key).await,
            Self::R2(s) => s.get_object(key).await,
        }
    }
    /// 查询大小和媒体类型，对象缺失时返回 None。
    pub async fn head_object(&self, key: &str) -> Result<Option<ObjectMeta>> {
        match self {
            Self::Local(s) => s.head_object(key).await,
            Self::R2(s) => s.head_object(key).await,
        }
    }
    /// 删除物理对象。目标已经不存在也视为完成，便于清理任务重试。
    pub async fn delete_object(&self, key: &str) -> Result<()> {
        match self {
            Self::Local(s) => s.delete_object(key).await,
            Self::R2(s) => s.delete_object(key).await,
        }
    }
    /// 返回可长期保存的公开地址。未配置公开域名的 R2 对象返回 None。
    pub fn public_url(&self, key: &str) -> Result<Option<String>> {
        match self {
            Self::Local(s) => s.public_url(key).map(Some),
            Self::R2(s) => s.public_url(key),
        }
    }
    /// 优先返回公开地址，私有 R2 对象使用限时 GET 签名。
    pub fn public_or_signed_get_url(&self, key: &str, expires_secs: u64) -> Result<String> {
        match self {
            Self::Local(s) => s.public_url(key),
            Self::R2(s) => s.public_or_signed_get_url(key, expires_secs),
        }
    }
}
