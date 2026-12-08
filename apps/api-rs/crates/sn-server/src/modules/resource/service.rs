//! 协调物理对象、数据库资源记录与业务关联。派生和批量上传共用发布及失败清理路径，软删除与物理清除分开处理。
use crate::modules::query as pg;
use sea_orm::sea_query::{
    Alias, Asterisk, Expr, ExprTrait, Keyword, OnConflict, Query, SimpleExpr,
};
use sn_db::entities::resource_associations::Column as AssociationColumn;
use sn_db::entities::resources::Column as ResourceColumn;
use sn_db::entities::{resource_associations, resources as resources_table};

use super::{config, storage_error};
use crate::{
    AppState,
    modules::{Tx, bad},
};
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sn_core::{error::AppError, new_id};
use sn_storage::{
    MAX_OBJECT_BYTES, Storage, StorageKind, build_object_key,
    image_proc::{self, ProcessOptions},
    sanitize_dir,
};
use utoipa::ToSchema;
use uuid::Uuid;

/// 数据库中登记的对象及其来源、尺寸、EXIF 和父资源关系。
#[derive(sea_orm::FromQueryResult, Clone, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub id: Uuid,
    pub storage_service: String,
    pub name: String,
    pub object_key: String,
    pub dir: String,
    pub mimetype: String,
    pub size_bytes: i64,
    /// 原始字节的 SHA-256；迁移前登记的对象可为空。
    pub sha256: Option<String>,
    pub url: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub exif: Option<Value>,
    pub parent_resource_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}
impl Resource {
    /// 将持久化的驱动名称转换为受支持的存储类型。
    pub(crate) fn kind(&self) -> Result<StorageKind, AppError> {
        self.storage_service.parse().map_err(storage_error)
    }
}
/// 等待上传的原始文件名、媒体类型和字节内容。
pub struct UploadFile {
    pub name: String,
    pub mimetype: String,
    pub bytes: Bytes,
}
/// 发布前准备好的对象键、媒体类型、字节数及图片元数据，用于登记数据库记录。
pub(crate) struct NewObject {
    pub id: Uuid,
    pub name: String,
    pub key: String,
    pub dir: String,
    pub mimetype: String,
    pub size: i64,
    pub sha256: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub exif: Option<Value>,
}
impl NewObject {
    /// 从实际内容构造登记资料，所有新资源在写入数据库前都已有摘要。
    pub(crate) async fn inspect(
        id: Uuid,
        name: String,
        key: String,
        dir: String,
        declared: String,
        bytes: Bytes,
    ) -> Result<Self, AppError> {
        let (mime, sha256) = sn_storage::integrity::inspect(bytes.clone(), name.clone(), declared)
            .await
            .map_err(storage_error)?;
        let size = bytes.len() as i64;
        let info = if mime.starts_with("image/") {
            image_proc::inspect_image(bytes)
                .await
                .map_err(storage_error)?
        } else {
            None
        };
        Ok(Self {
            id,
            name,
            key,
            dir,
            mimetype: mime.into(),
            size,
            sha256,
            width: info.as_ref().map(|i| i.width as i32),
            height: info.as_ref().map(|i| i.height as i32),
            exif: info
                .and_then(|i| i.exif)
                .map(|exif| serde_json::json!(exif)),
        })
    }
}
/// 在调用方事务内登记对象、存储类型和访问地址，私有资源保留按 ID 查询的入口。
pub(crate) async fn insert(
    tx: &mut Tx<'_>,
    object: &NewObject,
    driver: &Storage,
    actor: Uuid,
    parent: Option<Uuid>,
) -> Result<Resource, AppError> {
    let url = driver
        .public_url(&object.key)
        .map_err(storage_error)?
        .unwrap_or_else(|| format!("/resource/url/{}", object.id));
    Ok(pg::build(
        pg::insert(
            resources_table::Entity,
            [
                (ResourceColumn::Id, Expr::value(object.id)),
                (
                    ResourceColumn::StorageService,
                    Expr::value(driver.kind().as_str()),
                ),
                (ResourceColumn::Name, Expr::value(object.name.to_owned())),
                (
                    ResourceColumn::ObjectKey,
                    Expr::value(object.key.to_owned()),
                ),
                (ResourceColumn::Dir, Expr::value(object.dir.to_owned())),
                (
                    ResourceColumn::Mimetype,
                    Expr::value(object.mimetype.to_owned()),
                ),
                (ResourceColumn::SizeBytes, Expr::value(object.size)),
                (ResourceColumn::Sha256, Expr::value(object.sha256.as_str())),
                (ResourceColumn::Url, Expr::value(url)),
                (ResourceColumn::Width, Expr::value(object.width)),
                (ResourceColumn::Height, Expr::value(object.height)),
                (ResourceColumn::Exif, Expr::value(object.exif.to_owned())),
                (ResourceColumn::ParentResourceId, Expr::value(parent)),
                (ResourceColumn::CreatedBy, Expr::value(actor.to_owned())),
                (ResourceColumn::UpdatedBy, Expr::value(actor.to_owned())),
            ],
        )
        .returning_all(),
    )
    .one(&mut **tx)
    .await?)
}
/// 按主键读取活跃资源。回收站中的记录不能作为新的派生来源。
pub async fn get(state: &AppState, id: Uuid) -> Result<Resource, AppError> {
    Ok(pg::build(
        Query::select()
            .column(Asterisk)
            .from(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::Id).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_null()),
    )
    .one(&state.db.pool)
    .await?)
}
/// 以单文件形式复用批量发布流程，返回已登记的资源。
pub async fn upload_bytes(
    state: &AppState,
    actor: Uuid,
    dir: &str,
    file: UploadFile,
) -> Result<Resource, AppError> {
    upload_batch(state, actor, dir, vec![file])
        .await?
        .pop()
        .ok_or(AppError::Internal)
}
/// 从异步读取器上传单个文件，与 HTTP 上传共用大小限制和元数据处理。
pub async fn upload_stream<R: tokio::io::AsyncRead + Unpin>(
    state: &AppState,
    actor: Uuid,
    dir: &str,
    name: String,
    mimetype: String,
    reader: R,
) -> Result<Resource, AppError> {
    use tokio::io::AsyncReadExt;
    sanitize_dir(dir).map_err(storage_error)?;
    let mut buffer = Vec::new();
    reader
        .take(MAX_OBJECT_BYTES as u64 + 1)
        .read_to_end(&mut buffer)
        .await
        .map_err(|_| bad("文件流读取失败"))?;
    if buffer.len() > MAX_OBJECT_BYTES {
        return Err(AppError::PayloadTooLarge);
    }
    upload_bytes(
        state,
        actor,
        dir,
        UploadFile {
            name,
            mimetype,
            bytes: buffer.into(),
        },
    )
    .await
}

/// 校验文件数和大小后生成唯一键并检查元数据，作为一批资源发布。
pub async fn upload_batch(
    state: &AppState,
    actor: Uuid,
    dir: &str,
    files: Vec<UploadFile>,
) -> Result<Vec<Resource>, AppError> {
    sanitize_dir(dir).map_err(storage_error)?;
    if files.is_empty() || files.len() > 16 {
        return Err(bad("每批须包含 1 至 16 个文件"));
    }
    if files
        .iter()
        .try_fold(0usize, |sum, file| sum.checked_add(file.bytes.len()))
        .is_none_or(|sum| sum > 2 * MAX_OBJECT_BYTES)
    {
        return Err(AppError::PayloadTooLarge);
    }
    let driver = config::driver(state, None).await?;
    let mut objects = Vec::with_capacity(files.len());
    for file in files {
        if file.bytes.len() > MAX_OBJECT_BYTES {
            return Err(AppError::PayloadTooLarge);
        }
        let key = build_object_key(dir, &file.name).map_err(storage_error)?;
        super::mime_type(&file.mimetype)?;
        let object = NewObject::inspect(
            new_id(),
            file.name,
            key,
            dir.to_owned(),
            file.mimetype,
            file.bytes.clone(),
        )
        .await?;
        objects.push((object, file.bytes));
    }
    publish(state, actor, None, driver, objects).await
}
/// 从父资源所属驱动读取原图，按规格编码并登记带父 ID 的派生文件。
pub async fn derive_images(
    state: &AppState,
    actor: Uuid,
    id: Uuid,
    options: ProcessOptions,
) -> Result<Vec<Resource>, AppError> {
    options.validate().map_err(storage_error)?;
    let parent = get(state, id).await?;
    let driver = config::driver(state, Some(parent.kind()?)).await?;
    let source = driver
        .get_object(&parent.object_key)
        .await
        .map_err(storage_error)?;
    let variants = image_proc::process_image(source.into(), options)
        .await
        .map_err(storage_error)?;
    let mut objects = Vec::with_capacity(variants.len());
    for image in variants {
        let name = format!(
            "{}-{}x{}.{}",
            parent.id,
            image.width,
            image.height,
            image.format.extension()
        );
        let key = build_object_key(&parent.dir, &name).map_err(storage_error)?;
        let object = NewObject::inspect(
            new_id(),
            name,
            key,
            parent.dir.clone(),
            image.format.mime().into(),
            image.bytes.clone(),
        )
        .await?;
        objects.push((object, image.bytes));
    }
    publish(state, actor, Some(id), driver, objects).await
}
/// 先写物理对象，再提交资源记录。失败时检查数据库引用后补偿清理。
async fn publish(
    state: &AppState,
    actor: Uuid,
    parent: Option<Uuid>,
    driver: Storage,
    objects: Vec<(NewObject, Bytes)>,
) -> Result<Vec<Resource>, AppError> {
    let pool = state.db.pool.clone();
    // 请求连接断开后继续完成事务或撤销本批已写入的文件。
    state
        .background
        .clone()
        .spawn(async move {
            let mut tx = pool.begin().await?;
            if let Some(id) = parent {
                pg::build(
                    Query::select()
                        .column(ResourceColumn::Id)
                        .from(resources_table::Entity)
                        .and_where(Expr::col(ResourceColumn::Id).eq(id))
                        .and_where(Expr::col(ResourceColumn::DeletedAt).is_null())
                        .lock_shared(),
                )
                .scalar::<Uuid>(&mut *tx)
                .await?;
            }
            let mut written = Vec::new();
            let outcome: Result<(), AppError> = async {
                for (object, bytes) in objects {
                    let row = insert(&mut tx, &object, &driver, actor, parent).await?;
                    let put = driver
                        .put_object(&object.key, bytes, &object.mimetype)
                        .await;
                    if matches!(put, Err(sn_storage::Error::Exists)) {
                        return Err(AppError::Conflict("对象键已存在".into()));
                    }
                    // 即使远端写入成功而应答丢失，也要尝试撤销本次写入。
                    written.push(row);
                    put.map_err(storage_error)?;
                }
                tx.commit().await?;
                Ok(())
            }
            .await;
            if let Err(error) = outcome {
                for row in &written {
                    discard_unreferenced(&pool, &driver, &row.object_key, row.id).await;
                }
                return Err(error);
            }
            Ok(written)
        })
        .await
        .map_err(|_| AppError::Internal)?
}

/// 即使数据库提交的应答丢失，也不能删除已经登记的对象。
pub(crate) async fn discard_unreferenced<'a>(
    connection: impl sqlx::Executor<'a, Database = sqlx::Postgres>,
    driver: &Storage,
    key: &str,
    id: Uuid,
) {
    let referenced = pg::build(
        Query::select().expr(Expr::exists(
            Query::select()
                .expr(Expr::value(1))
                .from(resources_table::Entity)
                .and_where(
                    Expr::col(ResourceColumn::StorageService)
                        .eq(Expr::value(driver.kind().as_str())),
                )
                .and_where(Expr::col(ResourceColumn::ObjectKey).eq(key))
                .to_owned(),
        )),
    )
    .scalar::<bool>(connection)
    .await;
    match referenced {
        Ok(false) => {
            if let Err(error) = driver.delete_object(key).await {
                tracing::error!(resource_id=%id,error=%error,"resource rollback failed");
            }
        }
        Err(_) => {
            tracing::error!(resource_id=%id,"unable to verify object ownership after write failure")
        }
        Ok(true) => {}
    }
}

/// 资源与业务实体之间的单向引用，目标由类型和 UUID 共同标识。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Association {
    pub id: Uuid,
    pub resource_id: Uuid,
    pub target_type: String,
    pub target_id: Uuid,
    pub created_at: DateTime<Utc>,
}
/// 在业务写事务中为活跃资源建立引用，重复绑定同一目标保持幂等。
pub async fn bind(
    tx: &mut Tx<'_>,
    resource: Uuid,
    target_type: &str,
    target: Uuid,
) -> Result<(), AppError> {
    if target_type.is_empty() || target_type.len() > 100 {
        return Err(bad("关联类型无效"));
    }
    pg::build(
        Query::select()
            .column(ResourceColumn::Id)
            .from(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::Id).eq(resource))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_null())
            .lock_shared(),
    )
    .scalar::<Uuid>(&mut **tx)
    .await?;
    pg::build(
        pg::insert(
            resource_associations::Entity,
            [
                (AssociationColumn::Id, Expr::value(new_id())),
                (AssociationColumn::ResourceId, Expr::value(resource)),
                (AssociationColumn::TargetType, Expr::value(target_type)),
                (AssociationColumn::TargetId, Expr::value(target)),
            ],
        )
        .on_conflict(
            OnConflict::columns([
                AssociationColumn::ResourceId,
                AssociationColumn::TargetType,
                AssociationColumn::TargetId,
            ])
            .do_nothing()
            .to_owned(),
        ),
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// 在调用方事务中移除指定目标的一条资源关联。
pub async fn unbind(
    tx: &mut Tx<'_>,
    resource: Uuid,
    target_type: &str,
    target: Uuid,
) -> Result<(), AppError> {
    pg::build(
        Query::delete()
            .from_table(resource_associations::Entity)
            .and_where(Expr::col(AssociationColumn::ResourceId).eq(resource))
            .and_where(Expr::col(AssociationColumn::TargetType).eq(target_type))
            .and_where(Expr::col(AssociationColumn::TargetId).eq(target)),
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// 记录删除时间与操作者，将资源移入回收站。
pub async fn soft_delete(state: &AppState, id: Uuid, actor: Uuid) -> Result<(), AppError> {
    pg::build(
        Query::update()
            .table(resources_table::Entity)
            .value(ResourceColumn::DeletedAt, Expr::current_timestamp())
            .value(ResourceColumn::UpdatedBy, Expr::value(actor))
            .and_where(Expr::col(ResourceColumn::Id).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_null())
            .returning_col(ResourceColumn::Id),
    )
    .scalar::<Uuid>(&state.db.pool)
    .await?;
    Ok(())
}
/// 在恢复记录前核对对象键与物理文件，冲突时保留回收站状态。
pub async fn restore(state: &AppState, id: Uuid, actor: Uuid) -> Result<Resource, AppError> {
    let kind: String = pg::build(
        Query::select()
            .column(ResourceColumn::StorageService)
            .from(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::Id).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_not_null()),
    )
    .scalar(&state.db.pool)
    .await?;
    let driver = config::driver(state, Some(kind.parse().map_err(storage_error)?)).await?;
    let mut tx = state.db.pool.begin().await?;
    let row: Resource = pg::build(
        Query::update()
            .table(resources_table::Entity)
            .value(
                ResourceColumn::DeletedAt,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .value(ResourceColumn::UpdatedBy, Expr::value(actor))
            .and_where(Expr::col(ResourceColumn::Id).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_not_null())
            .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    if driver
        .head_object(&row.object_key)
        .await
        .map_err(storage_error)?
        .is_none()
    {
        return Err(AppError::Conflict("物理文件不存在，无法恢复资源".into()));
    }
    tx.commit().await?;
    Ok(row)
}
/// 永久删除指定回收站对象，清理任务在独立 Tokio 任务内完成。
pub async fn hard_delete(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let state = state.clone();
    let deleted = state
        .background
        .clone()
        .spawn(async move { purge(&state, id, None).await })
        .await
        .map_err(|_| AppError::Internal)??;
    if !deleted {
        return Err(AppError::NotFound);
    }
    Ok(())
}
/// 锁定并复查软删除行及截止时间。存在其他同键记录时保留物理对象。
pub(crate) async fn purge(
    state: &AppState,
    id: Uuid,
    cutoff: Option<DateTime<Utc>>,
) -> Result<bool, AppError> {
    let kind: Option<String> = pg::build(
        Query::select()
            .column(ResourceColumn::StorageService)
            .from(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::Id).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_not_null()),
    )
    .optional_scalar(&state.db.pool)
    .await?;
    let Some(kind) = kind else { return Ok(false) };
    let driver = config::driver(state, Some(kind.parse().map_err(storage_error)?)).await?;
    let mut tx = state.db.pool.begin().await?;
    let key: Option<String> = pg::build(
        Query::select()
            .column(ResourceColumn::ObjectKey)
            .from(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::Id).eq(id))
            .and_where(Expr::col(ResourceColumn::DeletedAt).is_not_null())
            .and_where(
                Expr::value(cutoff.to_owned())
                    .cast_as(Alias::new("timestamptz"))
                    .is_null()
                    .or(Expr::col(ResourceColumn::DeletedAt).lt(cutoff.to_owned())),
            )
            .lock_exclusive(),
    )
    .optional_scalar(&mut *tx)
    .await?;
    let Some(key) = key else { return Ok(false) };
    // 按存储驱动和对象键加事务锁，串行核查共享同一物理对象的记录，再决定是否删除文件。
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,5152003))")
        .bind(format!("{kind}/{key}"))
        .execute(&mut *tx)
        .await?;
    let shared: bool = pg::build(
        Query::select().expr(Expr::exists(
            Query::select()
                .expr(Expr::value(1))
                .from(resources_table::Entity)
                .and_where(Expr::col(ResourceColumn::StorageService).eq(kind))
                .and_where(Expr::col(ResourceColumn::ObjectKey).eq(key.to_owned()))
                .and_where(Expr::col(ResourceColumn::Id).ne(id))
                .to_owned(),
        )),
    )
    .scalar(&mut *tx)
    .await?;
    if !shared {
        driver.delete_object(&key).await.map_err(storage_error)?;
    }
    pg::build(
        Query::delete()
            .from_table(resources_table::Entity)
            .and_where(Expr::col(ResourceColumn::Id).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}
