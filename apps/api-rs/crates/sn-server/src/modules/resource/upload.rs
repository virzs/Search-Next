//! 提取 Multipart 中的文件，限制传入的数量与字节数，再委托资源服务统一写入和登记。

use super::{
    service::{self, Resource, UploadFile},
    storage_error,
};
use crate::{
    AppState,
    extractors::{ApiPath, UserPermissions},
    modules::{Api, bad},
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Multipart, State, multipart::MultipartError},
    routing::post,
};
use sn_core::error::AppError;
use sn_storage::{MAX_OBJECT_BYTES, sanitize_dir};
use utoipa::{OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;

/// 批量上传允许两个对象上限的总内容，再为 Multipart 边界和表单字段预留空间。
pub(crate) const MAX_UPLOAD_BODY: usize = 2 * MAX_OBJECT_BYTES + 1024 * 1024;
/// OpenAPI 中用于描述二进制文件字段的类型。
#[derive(ToSchema)]
#[schema(value_type=String,format=Binary)]
struct BinaryFile(#[allow(dead_code)] String);
/// 单文件上传接口的 Multipart 文档模型。
#[derive(ToSchema)]
struct SingleFile {
    #[schema(rename = "file")]
    _file: BinaryFile,
}
/// 批量上传接口的 Multipart 文档模型。
#[derive(ToSchema)]
struct MultipleFiles {
    #[schema(rename = "files")]
    _files: Vec<BinaryFile>,
}

/// 将 Multipart 解析失败或超限转换为统一 HTTP 错误。
fn multipart_error(error: MultipartError) -> AppError {
    if error.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
        AppError::PayloadTooLarge
    } else {
        bad("Multipart 数据无效")
    }
}
/// 逐块接收上传字段并累计大小，超过单次上传限制时尽早结束读取。
async fn files(mut form: Multipart, max_files: usize) -> Result<Vec<UploadFile>, AppError> {
    let mut files = Vec::new();
    let mut total = 0;
    while let Some(mut field) = form.next_field().await.map_err(multipart_error)? {
        let Some(name) = field.file_name().map(str::to_owned) else {
            continue;
        };
        if files.len() >= max_files {
            return Err(bad("上传文件数超过限制"));
        }
        let mimetype = field.content_type().map(str::to_owned).unwrap_or_else(|| {
            mime_guess::from_path(&name)
                .first_or_octet_stream()
                .to_string()
        });
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
            if chunk.len() > MAX_OBJECT_BYTES - bytes.len()
                || chunk.len() > 2 * MAX_OBJECT_BYTES - total
            {
                return Err(AppError::PayloadTooLarge);
            }
            total += chunk.len();
            bytes.extend_from_slice(&chunk);
        }
        files.push(UploadFile {
            name,
            mimetype,
            bytes: Bytes::from(bytes),
        });
    }
    if files.is_empty() {
        return Err(bad("请上传文件"));
    }
    Ok(files)
}
/// 将已解析的单个文件和目标目录交给资源服务。
async fn single(
    state: &AppState,
    grants: UserPermissions,
    dir: &str,
    form: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Api<Resource> {
    sanitize_dir(dir).map_err(storage_error)?;
    let form = form.map_err(|_| bad("请提交 multipart/form-data 文件"))?;
    let file = files(form, 1)
        .await?
        .pop()
        .ok_or_else(|| bad("请上传文件"))?;
    Ok(axum::Json(
        service::upload_bytes(state, grants.subject, dir, file).await?,
    ))
}
/// 上传到默认目录，无目录后缀的请求使用此入口。
#[utoipa::path(
    post,
    path = "/resource/upload",
    tag = "resource",
    operation_id = "resource_upload",
    request_body(content = SingleFile, content_type = "multipart/form-data"),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Resource)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"上传资源","legacy":"resource.write"})))
)]
async fn upload(
    State(state): State<AppState>,
    grants: UserPermissions,
    form: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Api<Resource> {
    single(&state, grants, "", form).await
}
/// 上传单个文件到指定相对目录。
#[utoipa::path(
    post,
    path = "/resource/upload/{dir}",
    tag = "resource",
    operation_id = "resource_upload_directory",
    params(("dir" = String, Path, description = "可含多级子目录")),
    request_body(content = SingleFile, content_type = "multipart/form-data"),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Resource)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"上传资源到指定目录","legacy":"resource.write"})))
)]
async fn upload_dir(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(dir): ApiPath<String>,
    form: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Api<Resource> {
    single(&state, grants, &dir, form).await
}
/// 上传同一目录中的多个文件，并返回对应资源记录。
#[utoipa::path(
    post,
    path = "/resource/batch/{dir}",
    tag = "resource",
    operation_id = "resource_batch",
    params(("dir" = String, Path, description = "可含多级子目录")),
    request_body(content = MultipleFiles, content_type = "multipart/form-data"),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<Resource>)),
    extensions(("x-rbac" = json!({"group":"resource.objects","name":"批量上传资源","legacy":"resource.write"})))
)]
async fn batch(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(dir): ApiPath<String>,
    form: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Api<Vec<Resource>> {
    let form = form.map_err(|_| bad("请提交 multipart/form-data 文件"))?;
    sanitize_dir(&dir).map_err(storage_error)?;
    Ok(axum::Json(
        service::upload_batch(&state, grants.subject, &dir, files(form, 16).await?).await?,
    ))
}
/// 为 Axum 通配目录路由提供 OpenAPI 操作描述。
#[derive(OpenApi)]
#[openapi(paths(upload, upload_dir, batch))]
struct UploadDoc;

/// 分别挂载默认目录和通配子目录的单文件或批量 Multipart 上传路径。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(UploadDoc::openapi())
        .route("/resource/upload", post(upload))
        .route("/resource/upload/{*dir}", post(upload_dir))
        .route("/resource/batch/{*dir}", post(batch))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY))
}
