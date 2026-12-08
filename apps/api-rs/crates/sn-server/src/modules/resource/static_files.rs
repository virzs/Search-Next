//! 在本地存储边界内打开普通文件，以流式响应处理静态资源的 GET、HEAD、条件请求和单范围读取。

use super::{config, storage_error};
use crate::{AppState, extractors::ApiPath};
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use sn_core::error::AppError;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

/// 为对象键选择可公开的本地存储根目录，通过受限句柄打开文件。
pub(crate) async fn serve(
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let storage = config::static_storage(&state, &key).await?;
    let file = storage.open_object(&key).await.map_err(storage_error)?;
    let mut file = tokio::fs::File::from_std(file);
    let mut prefix = Vec::new();
    (&mut file)
        .take(sn_storage::integrity::PREFIX_BYTES as u64)
        .read_to_end(&mut prefix)
        .await
        .map_err(|_| AppError::Internal)?;
    file.rewind().await.map_err(|_| AppError::Internal)?;
    let mime = sn_storage::integrity::media_type(&prefix, &key);
    let mut response = file_response(file, mime, method, headers).await?;
    let sensitive = sn_storage::integrity::is_sensitive(mime)
        || mime_guess::from_path(&key)
            .first_raw()
            .is_some_and(sn_storage::integrity::is_sensitive);
    let h = response.headers_mut();
    if sensitive {
        h.insert(
            header::CONTENT_DISPOSITION,
            axum::http::HeaderValue::from_static("attachment"),
        );
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            axum::http::HeaderValue::from_static("sandbox; default-src 'none'"),
        );
    } else if mime.starts_with("image/") {
        h.insert(
            header::CONTENT_DISPOSITION,
            axum::http::HeaderValue::from_static("inline"),
        );
    }
    Ok(response)
}
/// 基于同一已打开文件构造条件或范围响应，HEAD 返回与 GET 一致的元数据。
pub(crate) async fn serve_file(
    file: std::fs::File,
    key: &str,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    file_response(
        tokio::fs::File::from_std(file),
        mime_guess::from_path(key)
            .first_raw()
            .unwrap_or("application/octet-stream"),
        method,
        headers,
    )
    .await
}
/// 共享文件传输逻辑，运行时资产和普通上传各自决定媒体类型及下载策略。
async fn file_response(
    mut file: tokio::fs::File,
    mime: &str,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let metadata = file.metadata().await.map_err(|_| AppError::Internal)?;
    let size = metadata.len();
    let modified = metadata.modified().ok().map(httpdate::fmt_http_date);
    let unchanged_since = |header: &axum::http::HeaderValue| {
        let date = httpdate::parse_http_date(header.to_str().ok()?).ok()?;
        let modified = httpdate::parse_http_date(modified.as_deref()?).ok()?;
        Some(modified <= date)
    };
    if headers
        .get(header::IF_UNMODIFIED_SINCE)
        .and_then(unchanged_since)
        == Some(false)
    {
        return Ok(StatusCode::PRECONDITION_FAILED.into_response());
    }
    if headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(unchanged_since)
        == Some(true)
    {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [(header::LAST_MODIFIED, modified.unwrap_or_default())],
        )
            .into_response());
    }
    let mut status = StatusCode::OK;
    let mut start = 0;
    let mut length = size;
    if let Some(value) = headers.get(header::RANGE)
        && headers
            .get(header::IF_RANGE)
            .is_none_or(|v| unchanged_since(v) == Some(true))
    {
        let ranges = value
            .to_str()
            .ok()
            .and_then(|s| http_range_header::parse_range_header(s).ok())
            .and_then(|range| range.validate(size).ok());
        match ranges.as_deref() {
            Some([one]) if size > 0 => {
                start = *one.start();
                length = one.end() - start + 1;
                status = StatusCode::PARTIAL_CONTENT;
                file.seek(std::io::SeekFrom::Start(start))
                    .await
                    .map_err(|_| AppError::Internal)?;
            }
            _ => {
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, format!("bytes */{size}"))],
                )
                    .into_response());
            }
        }
    }
    let mut response = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length)
        .header(header::CONTENT_TYPE, mime)
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "sandbox; default-src 'none'");
    if let Some(date) = modified {
        response = response.header(header::LAST_MODIFIED, date);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", start + length - 1),
        );
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::new(file.take(length)))
    };
    response.body(body).map_err(|_| AppError::Internal)
}
