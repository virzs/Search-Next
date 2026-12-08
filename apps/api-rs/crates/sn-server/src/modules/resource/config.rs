//! 按资源所属类型和当前系统设置选择存储驱动。环境配置提供默认值，含 R2 密钥的配置仅在服务端消费。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Query};
use sn_db::entities::{resources as resources_table, system_settings};

use super::storage_error;
use crate::AppState;
use serde::{Deserialize, Serialize};
use sn_core::error::AppError;
use sn_storage::{LocalStorage, R2Config, R2Storage, Storage, StorageKind};
use std::{env, path::PathBuf};
use utoipa::ToSchema;

/// 可覆盖环境默认值的 R2 桶、访问域名与私密凭据。
#[derive(Default, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct R2Settings {
    account_id: Option<String>,
    bucket: Option<String>,
    endpoint: Option<String>,
    custom_domain: Option<String>,
    #[schema(write_only)]
    access_key_id: Option<String>,
    #[schema(write_only)]
    secret_access_key: Option<String>,
}
/// Setup 和数据库设置共用的带类型配置，只允许本地或 R2 字段。
#[derive(Deserialize, Serialize, ToSchema)]
#[serde(
    tag = "service",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum StorageConfig {
    Local {
        #[schema(value_type=Option<String>)]
        local_path: Option<PathBuf>,
    },
    R2(R2Settings),
}
impl StorageConfig {
    /// 返回该配置选择的驱动类型。
    fn kind(&self) -> StorageKind {
        match self {
            Self::Local { .. } => StorageKind::Local,
            Self::R2(_) => StorageKind::R2,
        }
    }
    /// 保存前校验目录或桶参数，并尝试构造对应驱动。
    pub(crate) fn validate_setup(&self, state: &AppState) -> Result<(), AppError> {
        if let Self::Local {
            local_path: Some(path),
        } = self
            && (path.as_os_str().is_empty()
                || path
                    .components()
                    .any(|p| matches!(p, std::path::Component::ParentDir))
                || std::path::absolute(path)
                    .map_err(|_| AppError::BadRequest("本地目录无效".into()))?
                    .parent()
                    .is_none())
        {
            return Err(AppError::BadRequest("本地存储目录无效".into()));
        }
        state
            .storage
            .driver(state, self.kind(), Some(self))
            .map(|_| ())
            .map_err(|_| AppError::BadRequest("存储配置不完整或地址无效".into()))
    }
}

/// 从进程环境得到的驱动默认值和可复用的 HTTP 客户端。
#[derive(Clone)]
pub(crate) struct StorageDefaults {
    client: reqwest::Client,
    kind: StorageKind,
    r2: R2Settings,
}
/// 只将非空的环境变量作为存储配置覆盖值。
fn variable(key: &str) -> Option<String> {
    env::var(key).ok().filter(|s| !s.trim().is_empty())
}
impl StorageDefaults {
    /// 收集环境中的存储参数，构建禁用自动重定向的 R2 客户端。
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            kind: variable("STORAGE_SERVICE")
                .as_deref()
                .unwrap_or("local")
                .parse()?,
            r2: R2Settings {
                account_id: variable("R2_ACCOUNT_ID"),
                bucket: variable("R2_BUCKET"),
                endpoint: variable("R2_ENDPOINT"),
                custom_domain: variable("R2_CUSTOM_DOMAIN"),
                access_key_id: variable("R2_ACCESS_KEY_ID"),
                secret_access_key: variable("R2_SECRET_ACCESS_KEY"),
            },
        })
    }
    /// 根据指定类型合并数据库设置与环境默认值，凭据只交给驱动。
    fn driver(
        &self,
        state: &AppState,
        kind: StorageKind,
        row: Option<&StorageConfig>,
    ) -> Result<Storage, AppError> {
        match kind {
            StorageKind::Local => Ok(Storage::Local(local_driver(state, row)?)),
            StorageKind::R2 => {
                let fields = match row {
                    Some(StorageConfig::R2(r2)) => r2,
                    _ => &self.r2,
                };
                let account = fields.account_id.as_ref().or(self.r2.account_id.as_ref());
                let endpoint = fields
                    .endpoint
                    .clone()
                    .or_else(|| self.r2.endpoint.clone())
                    .or_else(|| {
                        account
                            .filter(|s| {
                                !s.is_empty()
                                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            })
                            .map(|id| format!("https://{id}.r2.cloudflarestorage.com"))
                    });
                let missing = || AppError::Unavailable("R2 存储配置不完整".into());
                let config = R2Config {
                    endpoint: endpoint.ok_or_else(missing)?,
                    bucket: fields
                        .bucket
                        .clone()
                        .or_else(|| self.r2.bucket.clone())
                        .ok_or_else(missing)?,
                    access_key_id: fields
                        .access_key_id
                        .clone()
                        .or_else(|| self.r2.access_key_id.clone())
                        .ok_or_else(missing)?,
                    secret_access_key: fields
                        .secret_access_key
                        .clone()
                        .or_else(|| self.r2.secret_access_key.clone())
                        .ok_or_else(missing)?,
                    custom_domain: fields
                        .custom_domain
                        .clone()
                        .or_else(|| self.r2.custom_domain.clone()),
                };
                Ok(Storage::R2(Box::new(
                    R2Storage::new(config, self.client.clone()).map_err(storage_error)?,
                )))
            }
        }
    }
}
/// 将本地配置转换为目录受限的文件系统驱动。
fn local_driver(state: &AppState, row: Option<&StorageConfig>) -> Result<LocalStorage, AppError> {
    let base = &state.config.local_storage_path;
    let Some(StorageConfig::Local {
        local_path: Some(path),
    }) = row
    else {
        return Ok(LocalStorage::new(base));
    };
    let base = std::path::absolute(base).map_err(|_| AppError::Internal)?;
    let selected = std::path::absolute(path).map_err(|_| AppError::Internal)?;
    if let Ok(relative) = selected.strip_prefix(&base) {
        return LocalStorage::beneath(
            &base,
            relative
                .to_str()
                .ok_or_else(|| AppError::BadRequest("本地目录无效".into()))?,
        )
        .map_err(storage_error);
    }
    // 已在数据库中配置的独立存储目录也可以读取。
    Ok(LocalStorage::new(selected))
}
/// 从活跃系统设置读取存储配置，保留解码错误供上层区分。
async fn stored(state: &AppState) -> Result<Option<StorageConfig>, sqlx::Error> {
    let row = pg::build(
        Query::select()
            .column(system_settings::Column::Value)
            .from(system_settings::Entity)
            .and_where(Expr::col(system_settings::Column::Key).eq(pg::literal("storage_config")))
            .and_where(Expr::col(system_settings::Column::DeletedAt).is_null()),
    )
    .optional_scalar::<sqlx::types::Json<StorageConfig>>(&state.db.pool)
    .await?;
    Ok(row.map(|json| json.0))
}
/// 将无效的持久化设置映射为可诊断的服务不可用错误。
fn read_error(error: sqlx::Error) -> AppError {
    match error {
        sqlx::Error::ColumnDecode { .. } => AppError::Unavailable("已保存的存储配置无效".into()),
        other => other.into(),
    }
}
/// 按请求指定的类型或当前默认类型构建驱动，使旧资源仍能使用原驱动读取。
pub(crate) async fn driver(
    state: &AppState,
    requested: Option<StorageKind>,
) -> Result<Storage, AppError> {
    let settings = stored(state).await.map_err(read_error)?;
    let kind = requested.unwrap_or_else(|| {
        settings
            .as_ref()
            .map_or(state.storage.kind, StorageConfig::kind)
    });
    state.storage.driver(state, kind, settings.as_ref())
}
/// 选择静态读取的本地根目录。对于配置的独立目录，先核对资源登记再开放文件。
pub(crate) async fn static_storage(state: &AppState, key: &str) -> Result<LocalStorage, AppError> {
    match stored(state).await {
        Ok(settings) => {
            if let Some(StorageConfig::Local {
                local_path: Some(path),
            }) = &settings
            {
                let selected = std::path::absolute(path).map_err(|_| AppError::Internal)?;
                let base = std::path::absolute(&state.config.local_storage_path)
                    .map_err(|_| AppError::Internal)?;
                // Setup 可以选择独立目录。只公开该目录中已登记的资源，避免暴露已有的私有文件。
                if !selected.starts_with(base) {
                    let registered: bool = pg::build(
                        Query::select().expr(Expr::exists(
                            Query::select()
                                .expr(Expr::value(1))
                                .from(resources_table::Entity)
                                .and_where(
                                    Expr::col(resources_table::Column::StorageService)
                                        .eq(pg::literal("local")),
                                )
                                .and_where(Expr::col(resources_table::Column::ObjectKey).eq(key))
                                .to_owned(),
                        )),
                    )
                    .scalar(&state.db.pool)
                    .await?;
                    if !registered {
                        return Err(AppError::NotFound);
                    }
                }
            }
            local_driver(state, settings.as_ref())
        }
        Err(sqlx::Error::PoolTimedOut | sqlx::Error::Io(_) | sqlx::Error::PoolClosed) => {
            local_driver(state, None)
        }
        Err(e) => Err(read_error(e)),
    }
}
