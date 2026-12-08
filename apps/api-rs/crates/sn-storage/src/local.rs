//! 以配置的根目录为信任边界，通过 cap-std 目录句柄访问对象。路径遍历和文件内容读写在阻塞线程池中执行。

use crate::{
    Error, MAX_OBJECT_BYTES, ObjectMeta, Result,
    key::{url_key, validate_key},
};
use bytes::Bytes;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// 本地存储根目录和可选子目录前缀，后续操作相对于打开的目录句柄执行。
#[derive(Clone)]
pub struct LocalStorage {
    root: PathBuf,
    prefix: String,
}
impl LocalStorage {
    /// 以配置路径作为对象根目录，具体目录在第一次写入时创建。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            prefix: String::new(),
        }
    }
    /// 在指定根目录下限定一个经过校验的相对前缀，供包文件等隔离存储。
    pub fn beneath(root: &Path, relative: &str) -> Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            prefix: crate::sanitize_dir(relative)?,
        })
    }

    // 每级目录均通过父目录的句柄打开，后续操作不再用字符串拼接绝对路径。
    /// 验证对象键，逐级打开不跟随符号链接的目录句柄，再将父目录和最后一个路径段交给操作。
    async fn with_parent<T: Send + 'static>(
        &self,
        key: &str,
        create: bool,
        action: impl FnOnce(Dir, &str) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        validate_key(key)?;
        let root = self.root.clone();
        let key = if self.prefix.is_empty() {
            key.to_owned()
        } else {
            format!("{}/{key}", self.prefix)
        };
        tokio::task::spawn_blocking(move || {
            let absolute = std::path::absolute(root)?;
            let parent = absolute.parent().ok_or(Error::Invalid("存储根目录无效"))?;
            let leaf = absolute
                .file_name()
                .ok_or(Error::Invalid("存储根目录无效"))?;
            if create {
                fs::create_dir_all(parent)?;
            }
            let ancestor = Dir::open_ambient_dir(parent, ambient_authority())?;
            if create
                && let Err(e) = ancestor.create_dir(leaf)
                && e.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
            // 根目录的父路径来自受信任的部署配置。从根目录自身开始逐段禁止跟随符号链接。
            let mut dir = ancestor.open_dir_nofollow(leaf)?;
            let mut parts = key.split('/').peekable();
            while let Some(part) = parts.next() {
                if parts.peek().is_none() {
                    return action(dir, part);
                }
                if create
                    && let Err(e) = dir.create_dir(part)
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(e.into());
                }
                dir = dir.open_dir_nofollow(part)?;
            }
            Err(Error::Invalid("对象键为空"))
        })
        .await
        .map_err(|_| Error::Worker)?
    }
    /// 在目标目录中写临时文件并同步，再通过硬链接发布。同名目标已存在时保留原文件。
    pub async fn put_object(&self, key: &str, bytes: Bytes, _content_type: &str) -> Result<()> {
        if bytes.len() > MAX_OBJECT_BYTES {
            return Err(Error::Limit);
        }
        self.with_parent(key, true, move |dir, leaf| {
            let temp = format!(".upload-{}", Uuid::now_v7());
            let mut file = dir.open_with(&temp, OpenOptions::new().write(true).create_new(true))?;
            let result = (|| {
                file.write_all(&bytes)?;
                // 同步错误须在最终名称可见之前报告，这样读者不会打开写入失败的对象。
                file.sync_all()?;
                // 原子发布完整文件，同时保留已经存在的对象。
                dir.hard_link(&temp, &dir, leaf)
            })();
            drop(file);
            dir.remove_file(&temp)?;
            result.map_err(Error::from)
        })
        .await
    }
    /// 仅打开普通文件，禁止跟随末级符号链接，并检查最终取得的文件句柄。
    pub async fn open_object(&self, key: &str) -> Result<std::fs::File> {
        self.with_parent(key, false, |dir, leaf| {
            if !dir.symlink_metadata(leaf)?.is_file() {
                return Err(Error::Invalid("对象须为普通文件"));
            }
            let file = dir.open_with(
                leaf,
                OpenOptions::new().read(true).follow(FollowSymlinks::No),
            )?;
            // 再检查实际打开的句柄，避免依赖打开前观察到的文件类型。
            if !file.metadata()?.is_file() {
                return Err(Error::Invalid("对象须为普通文件"));
            }
            Ok(file.into_std())
        })
        .await
    }
    /// 从已验证的文件句柄读取数据，超过单对象上限时返回容量错误。
    pub async fn get_object(&self, key: &str) -> Result<Vec<u8>> {
        let file = self.open_object(key).await?;
        tokio::task::spawn_blocking(move || {
            let mut bytes = Vec::new();
            file.take(MAX_OBJECT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > MAX_OBJECT_BYTES {
                return Err(Error::Limit);
            }
            Ok(bytes)
        })
        .await
        .map_err(|_| Error::Worker)?
    }
    /// 通过句柄取得长度，根据对象键推断 MIME 类型。缺失对象返回 None。
    pub async fn head_object(&self, key: &str) -> Result<Option<ObjectMeta>> {
        match self.open_object(key).await {
            Ok(file) => Ok(Some(ObjectMeta {
                size: file.metadata()?.len(),
                content_type: mime_guess::from_path(key)
                    .first_or_octet_stream()
                    .to_string(),
            })),
            Err(Error::Missing) => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// 通过父目录句柄删除普通文件，缺失对象可安全地重复删除。
    pub async fn delete_object(&self, key: &str) -> Result<()> {
        let result = self
            .with_parent(key, false, |dir, leaf| {
                if !dir.symlink_metadata(leaf)?.is_file() {
                    return Err(Error::Invalid("对象须为普通文件"));
                }
                dir.remove_file(leaf)?;
                Ok(())
            })
            .await;
        match result {
            Err(Error::Missing) => Ok(()),
            other => other,
        }
    }
    /// 校验并编码对象键，生成由本地静态服务提供的相对 URL。
    pub fn public_url(&self, key: &str) -> Result<String> {
        validate_key(key)?;
        Ok(format!("/static/{}", url_key(key)))
    }

    /// 在同一父目录内准备并重命名新版本。访问方只会看到完整目录。
    pub async fn publish_directory(&self, key: &str, files: Vec<(String, Bytes)>) -> Result<()> {
        for (path, _) in &files {
            validate_key(path)?;
        }
        self.with_parent(key, true, move |parent, leaf| {
            if parent.symlink_metadata(leaf).is_ok() {
                return Err(Error::Exists);
            }
            let stage = format!(".stage-{}", Uuid::now_v7());
            parent.create_dir(&stage)?;
            let result = (|| {
                let dir = parent.open_dir_nofollow(&stage)?;
                for (name, bytes) in files {
                    if let Some((folder, _)) = name.rsplit_once('/') {
                        dir.create_dir_all(folder)?;
                    }
                    let mut file =
                        dir.open_with(&name, OpenOptions::new().write(true).create_new(true))?;
                    file.write_all(&bytes)?;
                }
                parent.rename(&stage, &parent, leaf)
            })();
            if result.is_err() {
                let _ = parent.remove_dir_all(&stage);
            }
            result.map_err(Error::from)
        })
        .await
    }
    /// 在已确认的父目录下清除版本目录，允许清理不存在的旧版本。
    pub async fn remove_directory(&self, key: &str) -> Result<()> {
        let outcome = self
            .with_parent(key, false, |parent, leaf| {
                parent.open_dir_nofollow(leaf)?;
                parent.remove_dir_all(leaf)?;
                Ok(())
            })
            .await;
        match outcome {
            Err(Error::Missing) => Ok(()),
            other => other,
        }
    }
}
