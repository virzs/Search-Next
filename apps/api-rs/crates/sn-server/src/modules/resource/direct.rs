//! 为 R2 直传签发受约束的上传地址并将上下文暂存 Redis。完成时核对所有者、桶与对象元数据后登记资源。

use super::{
    config,
    service::{self, NewObject, Resource},
    storage_error,
};
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::{Api, auth::session::random_secret, bad},
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sn_storage::{MAX_OBJECT_BYTES, Storage, StorageKind, build_object_key};
use std::collections::BTreeMap;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

const LIFETIME: u64 = 900;
/// 申请直传时声明文件名、类型和大小，用于签名及上传后的复核。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UploadRequest {
    #[serde(default)]
    dir: String,
    filename: String,
    mimetype: String,
    size: u64,
}
/// 根据当前驱动返回服务端上传方式，或返回限时 R2 地址、所需请求头与完成令牌。
#[derive(Serialize, ToSchema)]
#[serde(
    tag = "service",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum UploadTask {
    Local {
        method: &'static str,
    },
    R2 {
        method: &'static str,
        upload_url: String,
        key: String,
        name: String,
        upload_token: String,
        headers: BTreeMap<String, String>,
        expires_in: u64,
    },
}
/// Redis 中的短期上传上下文，绑定申请人、对象位置和声明的文件属性。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadContext {
    id: Uuid,
    owner: Uuid,
    key: String,
    name: String,
    dir: String,
    mimetype: String,
    size: u64,
    location: String,
}
/// 客户端完成直传后提交的一次性令牌。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Complete {
    #[validate(length(min = 64, max = 64))]
    upload_token: String,
}

/// 为当前用户分配上传任务，本地驱动走服务端上传，R2 则签发条件 PUT。
#[utoipa::path(
    post,
    path = "/resource/direct",
    tag = "resource",
    operation_id = "resource_direct",
    request_body = UploadRequest,
    security(("bearerAuth" = [])),
    responses((status = 200, body = UploadTask)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"申请直传任务","legacy":"resource.write"})))
)]
async fn direct(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<UploadRequest>,
) -> Api<UploadTask> {
    if input.size > MAX_OBJECT_BYTES as u64 {
        return Err(AppError::PayloadTooLarge);
    }
    super::mime_type(&input.mimetype)?;
    let key = build_object_key(&input.dir, &input.filename).map_err(storage_error)?;
    let driver = config::driver(&state, None).await?;
    let Storage::R2(r2) = driver else {
        return Ok(Json(UploadTask::Local { method: "SERVER" }));
    };
    let token = random_secret();
    let signed = r2
        .presign_put_sized(&key, &input.mimetype, LIFETIME, input.size)
        .map_err(storage_error)?;
    let ctx = UploadContext {
        id: new_id(),
        owner: grants.subject,
        key: key.clone(),
        name: input.filename.clone(),
        dir: input.dir,
        mimetype: input.mimetype,
        size: input.size,
        location: r2.location().map_err(storage_error)?,
    };
    state
        .cache
        .set_ex(
            &format!("resource:upload:{token}"),
            &serde_json::to_string(&ctx).map_err(|_| AppError::Internal)?,
            LIFETIME,
        )
        .await?;
    Ok(Json(UploadTask::R2 {
        method: "PUT",
        upload_url: signed.upload_url,
        key,
        name: input.filename,
        upload_token: token,
        headers: signed.headers,
        expires_in: signed.expires_in,
    }))
}
/// 完成令牌过期或已消费时返回相同的错误。
fn used() -> AppError {
    AppError::Conflict("上传任务已过期或已使用".into())
}

/// 确认仍是原桶并读取远端 HEAD，校验失败时按引用状态决定是否清理。
async fn finalize(state: &AppState, ctx: &UploadContext) -> Result<Resource, AppError> {
    let driver = config::driver(state, Some(StorageKind::R2)).await?;
    let Storage::R2(r2) = &driver else {
        return Err(AppError::Internal);
    };
    if r2.location().map_err(storage_error)? != ctx.location {
        return Err(AppError::Conflict("上传目标已变更".into()));
    }
    let head = driver
        .head_object(&ctx.key)
        .await
        .map_err(storage_error)?
        .ok_or_else(|| bad("上传对象尚不存在"))?;
    let result = register_uploaded(state, ctx, &driver, r2, head).await;
    if result
        .as_ref()
        .is_err_and(|error| !matches!(error, AppError::Conflict(_)))
    {
        // 条件写入冲突说明对象已经变化，不能清理并发写入者的新版本。
        service::discard_unreferenced(&state.db.pool, &driver, &ctx.key, ctx.id).await;
    }
    result
}
/// 比较实际大小和类型，按需读取图片元数据后将既有对象登记入库。
async fn register_uploaded(
    state: &AppState,
    ctx: &UploadContext,
    driver: &Storage,
    r2: &sn_storage::R2Storage,
    head: sn_storage::ObjectMeta,
) -> Result<Resource, AppError> {
    if head.size != ctx.size || !head.content_type.eq_ignore_ascii_case(&ctx.mimetype) {
        return Err(bad("对象大小或 MIME 类型与上传任务不一致"));
    }
    // HEAD 只能核验客户端提交的元数据；完整、有大小上限的 GET 才能验证实际类型和摘要。
    let (data, etag) = r2.get_with_etag(&ctx.key).await.map_err(storage_error)?;
    let data = axum::body::Bytes::from(data);
    if data.len() as u64 != head.size {
        return Err(bad("对象内容长度与上传任务不一致"));
    }
    let object = NewObject::inspect(
        ctx.id,
        ctx.name.clone(),
        ctx.key.clone(),
        ctx.dir.clone(),
        ctx.mimetype.clone(),
        data.clone(),
    )
    .await?;
    if head
        .content_type
        .parse::<mime::Mime>()
        .map(|m| m.essence_str() != object.mimetype)
        .unwrap_or(true)
    {
        r2.set_verified_type(&ctx.key, data, &object.mimetype, etag.as_deref())
            .await
            .map_err(storage_error)?;
    }
    let mut tx = state.db.pool.begin().await?;
    let resource = service::insert(&mut tx, &object, driver, ctx.owner, None).await?;
    tx.commit().await?;
    Ok(resource)
}
/// 先核对令牌所有者，再原子消费 Redis 上下文以阻止重复登记。
#[utoipa::path(
    post,
    path = "/resource/direct/complete",
    tag = "resource",
    operation_id = "resource_complete",
    request_body = Complete,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Resource)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"完成直传任务","legacy":"resource.write"})))
)]
async fn complete(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<Complete>,
) -> Api<Resource> {
    let token_key = format!("resource:upload:{}", input.upload_token);
    let raw = state.cache.get(&token_key).await?.ok_or_else(used)?;
    let ctx: UploadContext = serde_json::from_str(&raw).map_err(|_| AppError::Internal)?;
    if ctx.owner != grants.subject {
        return Err(AppError::Forbidden);
    }
    state.background.clone().spawn(async move {
        // 先鉴权，再比较并删除先前读取的上下文；只有赢得这次原子操作的请求可以登记对象。
        let claimed: i32 = state
            .cache
            .eval("if redis.call('GET',KEYS[1]) == ARGV[1] then return redis.call('DEL',KEYS[1]) end; return 0", &[&token_key], &[&raw])
            .await?;
        if claimed == 0 {
            return Err(used());
        }
        finalize(&state, &ctx).await.map(Json)
    })
    .await
    .map_err(|_| AppError::Internal)?
}
/// 挂载 `/resource/direct` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(direct))
        .routes(routes!(complete))
}
