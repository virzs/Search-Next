//! 校验并发布网页壁纸的独立版本目录，凭启用状态和当前修订提供入口、预览和资产。运行时响应统一附带沙箱策略。
use crate::modules::query as pg;
use sea_orm::sea_query::extension::postgres::PgExpr;
use sea_orm::sea_query::{Expr, Query};
use sn_db::entities::wallpapers as wallpapers_table;
use sn_db::entities::wallpapers::Column as WallpaperColumn;

use super::{models::Wallpaper, wallpaper::BASE};
use crate::modules::{
    resource::storage_error,
    tabs::{
        archive::{self, Package, PackageKind},
        prelude::*,
    },
};
use axum::{
    body::Body,
    extract::Multipart,
    http::{HeaderMap, Method},
    response::Response,
    routing::get,
};
use sn_storage::LocalStorage;
use utoipa::OpenApi;

/// 描述网页壁纸二进制包及可选运营字段的 Multipart 请求。
#[derive(ToSchema)]
struct WallpaperPackageUpload {
    #[schema(rename="file",value_type=String,format=Binary)]
    _file: Vec<u8>,
    #[schema(rename = "name")]
    _name: Option<String>,
    #[schema(rename = "categoryId")]
    _category_id: Option<Uuid>,
    #[schema(rename = "description")]
    _description: Option<String>,
    #[schema(rename = "author")]
    _author: Option<String>,
    #[schema(rename = "sortOrder")]
    _sort_order: Option<i32>,
    #[schema(rename = "isActive")]
    _is_active: Option<bool>,
}
/// 包内清单，声明唯一 HTML 入口和预览图的相对路径。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: Option<u32>,
    name: String,
    version: String,
    entry: String,
    preview: String,
    description: Option<String>,
    author: Option<String>,
    project_url: Option<String>,
}
/// 安装时生成的运行元数据，将应用修订绑定到已校验的入口及预览文件。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Application {
    revision: Uuid,
    name: String,
    version: String,
    entry: String,
    preview: String,
    entry_url: String,
    preview_url: String,
    project_url: Option<String>,
}
const BRIDGE: &str = include_str!("wallpaper_bridge.js");
// 沙箱允许壁纸脚本运行，但不授予同源身份。connect-src 禁止脚本直接建立网络连接。
const CSP: &str = "sandbox allow-scripts; default-src 'none'; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:; style-src 'self' 'unsafe-inline'; connect-src 'none'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' data: blob:; object-src 'none'; frame-src 'none'; worker-src 'none'; form-action 'none'; base-uri 'self'";
/// 验证清单、入口和预览，发布新修订目录后提交元数据，失败时按引用状况清理。
async fn install(state: AppState, actor: Uuid, id: Option<Uuid>, pkg: Package) -> Api<Wallpaper> {
    let bytes = pkg
        .files
        .get("wallpaper.config.json")
        .ok_or_else(|| bad("缺少根目录 wallpaper.config.json"))?;
    if bytes.len() > 1024 * 1024 {
        return Err(bad("壁纸清单过大"));
    }
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| bad("壁纸清单无效"))?;
    if m.schema_version.unwrap_or(1) != 1
        || !archive::segment(&m.name)
        || !archive::segment(&m.version)
    {
        return Err(bad("壁纸名称、版本或清单版本无效"));
    }
    archive::safe(&m.entry)?;
    archive::safe(&m.preview)?;
    if archive::ext(&m.entry) != "html"
        || pkg
            .files
            .keys()
            .filter(|p| archive::ext(p) == "html")
            .count()
            != 1
    {
        return Err(bad("壁纸必须有且仅有一个 HTML 入口"));
    }
    let html = pkg
        .files
        .get(&m.entry)
        .and_then(|v| std::str::from_utf8(v).ok())
        .ok_or_else(|| bad("HTML 入口缺失或编码无效"))?;
    if html.trim().is_empty() {
        return Err(bad("HTML 入口为空"));
    }
    let preview = pkg
        .files
        .get(&m.preview)
        .ok_or_else(|| bad("预览图不存在"))?;
    if !matches!(
        archive::ext(&m.preview).as_str(),
        "jpg" | "jpeg" | "webp" | "png"
    ) || preview.len() > 5 * archive::MIB
    {
        return Err(bad("预览图格式或大小无效"));
    }
    let meta = sn_storage::image_proc::inspect_image(preview.clone())
        .await
        .map_err(storage_error)?
        .ok_or_else(|| bad("预览文件不是图片"))?;
    let declared = archive::ext(&m.preview);
    if meta.format != if declared == "jpg" { "jpeg" } else { &declared } {
        return Err(bad("预览图格式无效"));
    }
    if let Some(url) = &m.project_url {
        super::super::outbound::url(url)?;
    }
    let create = id.is_none();
    let id = id.unwrap_or_else(new_id);
    let revision = new_id();
    let prefix = format!("{id}/{revision}");
    let entry_url = format!("{BASE}/{prefix}/entry");
    let preview_url = format!("{BASE}/{prefix}/preview");
    let application = Application {
        revision,
        name: m.name.clone(),
        version: m.version,
        entry: m.entry,
        preview: m.preview,
        entry_url,
        preview_url: preview_url.clone(),
        project_url: m.project_url,
    };
    let storage = LocalStorage::new(&state.config.wallpaper_application_storage_path);
    let mut fields = store::fields(
        json!({"name":m.name,"description":m.description,"author":m.author,"url":preview_url,"application":application,"wallpaperType":"application"}),
    )?;
    for (key, value) in pkg.fields {
        match key.as_str() {
            "name" | "description" | "author" => {
                fields.insert(key, json!(value));
            }
            "categoryId" => {
                fields.insert(
                    "category_id".into(),
                    json!(value.parse::<Uuid>().map_err(|_| bad("分类 ID 无效"))?),
                );
            }
            "sortOrder" => {
                fields.insert(
                    "sort_order".into(),
                    json!(value.parse::<i32>().map_err(|_| bad("排序无效"))?),
                );
            }
            "isActive" => {
                fields.insert(
                    "is_active".into(),
                    json!(value.parse::<bool>().map_err(|_| bad("启用状态无效"))?),
                );
            }
            _ => return Err(bad("未知的壁纸字段")),
        }
    }
    let thumbnail = crate::modules::resource::service::upload_bytes(
        &state,
        actor,
        "wallpapers/previews",
        crate::modules::resource::service::UploadFile {
            name: format!("{revision}.{}", meta.format),
            mimetype: format!("image/{}", meta.format),
            bytes: preview.clone(),
        },
    )
    .await?;
    let result = async {
        let mut tx = store::locked(&state, "wallpapers").await?;
        let prior = if create {
            None
        } else {
            Some(store::get::<Wallpaper>(&mut tx, id).await?)
        };
        if prior
            .as_ref()
            .is_some_and(|p| p.wallpaper_type != "application")
        {
            return Err(bad("壁纸类型不匹配"));
        }
        fields.insert("thumbnail_resource_id".into(), json!(thumbnail.id));
        let row = store::save_id::<Wallpaper>(&mut tx, id, create, fields, Some(actor)).await?;
        super::super::asset_ref(
            &mut tx,
            prior.as_ref().and_then(|p| p.thumbnail_resource_id),
            Some(thumbnail.id),
            "wallpaper_thumbnail",
            id,
        )
        .await?;
        let old = prior
            .and_then(|p| p.application)
            .and_then(|v| serde_json::from_value::<Application>(v).ok());
        storage
            .publish_directory(&prefix, pkg.files.into_iter().collect())
            .await
            .map_err(storage_error)?;
        if let Err(error) = tx.commit().await {
            let current = pg::build(
                Query::select().expr(Expr::exists(
                    Query::select()
                        .expr(Expr::value(1))
                        .from(wallpapers_table::Entity)
                        .and_where(Expr::col(WallpaperColumn::Id).eq(id))
                        .and_where(
                            Expr::col(WallpaperColumn::Application)
                                .cast_json_field(pg::literal("revision"))
                                .eq(revision.to_string()),
                        )
                        .to_owned(),
                )),
            )
            .scalar::<bool>(&state.db.pool)
            .await;
            if matches!(current, Ok(false)) {
                let _ = storage.remove_directory(&prefix).await;
            }
            return Err(error.into());
        }
        if let Some(old) = old
            && let Err(error) = storage
                .remove_directory(&format!("{id}/{}", old.revision))
                .await
        {
            tracing::warn!(%id,%error,"old wallpaper revision cleanup failed")
        }
        Ok(Json(row))
    }
    .await;
    if result.is_err() {
        super::wallpaper::rollback_new(&state, actor, &[thumbnail.id]).await
    }
    result
}
/// 校验所上传的网页壁纸包并安装首个修订。
#[utoipa::path(
    post, path = "/tabs/desktop/wallpaper/application", tag = "application_wallpaper", operation_id = "application_wallpaper_create",
    request_body(content = WallpaperPackageUpload, content_type = "multipart/form-data"),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"新增网页壁纸","legacy":"wallpaper.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    form: Multipart,
) -> Api<Wallpaper> {
    let pkg = archive::read(form, PackageKind::Wallpaper).await?;
    state
        .background
        .clone()
        .spawn(install(state, grants.subject, None, pkg))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 为既有网页壁纸安装新修订，保留资源与版本的对应关系。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/{id}/application", tag = "application_wallpaper", operation_id = "application_wallpaper_update",
    params(("id" = Uuid, Path)),
    request_body(content = WallpaperPackageUpload, content_type = "multipart/form-data"),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"修改网页壁纸","legacy":"wallpaper.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    form: Multipart,
) -> Api<Wallpaper> {
    let pkg = archive::read(form, PackageKind::Wallpaper).await?;
    state
        .background
        .clone()
        .spawn(install(state, grants.subject, Some(id), pkg))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 独立于包内容的名称、分类、启用状态和排序设置。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplicationSettings {
    #[validate(length(min = 1, max = 200))]
    name: String,
    description: Option<String>,
    author: Option<String>,
    category_id: Option<Uuid>,
    is_active: bool,
    sort_order: i32,
}

/// 只修改网页壁纸的展示字段，保留当前修订、入口与包内文件。
#[utoipa::path(
    patch, path = "/tabs/desktop/wallpaper/{id}/application", tag = "wallpapers",
    operation_id = "wallpaper_application_settings",
    params(("id" = Uuid, Path)), request_body = ApplicationSettings,
    security(("bearerAuth" = [])), responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"编辑网页壁纸设置","legacy":"wallpaper.manage"})))
)]
async fn settings(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<ApplicationSettings>,
) -> Api<Wallpaper> {
    let mut tx = store::locked(&state, "wallpapers").await?;
    if store::get::<Wallpaper>(&mut tx, id).await?.wallpaper_type != "application" {
        return Err(bad("壁纸类型不匹配"));
    }
    let fields = store::fields(json!({
        "name":input.name, "description":input.description, "author":input.author,
        "categoryId":input.category_id, "isActive":input.is_active, "sortOrder":input.sort_order
    }))?;
    let row = store::save_id::<Wallpaper>(&mut tx, id, false, fields, Some(grants.subject)).await?;
    tx.commit().await?;
    Ok(Json(row))
}

/// 同时校验启用状态、壁纸类型和修订号，再取得该修订的受限目录。
async fn runtime(
    state: &AppState,
    id: Uuid,
    revision: Uuid,
) -> Result<(LocalStorage, Application), AppError> {
    let app: sqlx::types::Json<Application> = pg::build(
        Query::select()
            .column(WallpaperColumn::Application)
            .from(wallpapers_table::Entity)
            .and_where(Expr::col(WallpaperColumn::Id).eq(id))
            .and_where(Expr::col(WallpaperColumn::WallpaperType).eq(pg::literal("application")))
            .and_where(Expr::col(WallpaperColumn::IsActive).eq(true))
            .and_where(Expr::col(WallpaperColumn::DeletedAt).is_null())
            .and_where(
                Expr::col(WallpaperColumn::Application)
                    .cast_json_field(pg::literal("revision"))
                    .eq(revision.to_string()),
            ),
    )
    .scalar(&state.db.pool)
    .await?;
    let storage = LocalStorage::beneath(
        &state.config.wallpaper_application_storage_path,
        &format!("{id}/{revision}"),
    )
    .map_err(storage_error)?;
    Ok((storage, app.0))
}
/// 为运行时响应附加 CSP 沙箱、禁止类型嗅探及来源策略。
fn secure(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert("content-security-policy", CSP.parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    h.insert("access-control-allow-origin", "*".parse().unwrap());
    h.insert(
        "cross-origin-resource-policy",
        "cross-origin".parse().unwrap(),
    );
    response
}
/// 读取已校验的入口 HTML，注入相对资源基址和宿主消息桥，再返回带 CSP 的响应。
#[utoipa::path(get,path="/tabs/desktop/wallpaper/runtime/{id}/{revision}/entry",tag="wallpaper_runtime",operation_id="wallpaper_entry",params(("id"=Uuid,Path),("revision"=Uuid,Path)),responses((status=200,content_type="text/html",description="沙箱壁纸入口")))]
async fn entry(
    State(state): State<AppState>,
    ApiPath((id, revision)): ApiPath<(Uuid, Uuid)>,
) -> Result<Response, AppError> {
    use tokio::io::AsyncReadExt;
    let (storage, app) = runtime(&state, id, revision).await?;
    let file = storage
        .open_object(&app.entry)
        .await
        .map_err(storage_error)?;
    let mut html = String::new();
    tokio::fs::File::from_std(file)
        .take(80 * archive::MIB as u64 + 1)
        .read_to_string(&mut html)
        .await
        .map_err(|_| bad("入口编码无效"))?;
    if html.len() > 80 * archive::MIB {
        return Err(AppError::PayloadTooLarge);
    }
    let folder = app
        .entry
        .rsplit_once('/')
        .map(|(p, _)| format!("{}/", archive::encoded(p)))
        .unwrap_or_default();
    // 在包内脚本之前设置受限资产路由的相对基址和固定桥接协议，代理前缀也随当前入口保留。
    let inject = format!("<base href=\"./assets/{folder}\"><script>{BRIDGE}</script>");
    // 保留文档模式，并在包内的脚本和 base 标签之前安装桥接。
    let start = html.trim_start();
    let offset = if start
        .get(..9)
        .is_some_and(|v| v.eq_ignore_ascii_case("<!doctype"))
    {
        start
            .find('>')
            .map_or(0, |i| html.len() - start.len() + i + 1)
    } else {
        0
    };
    html.insert_str(offset, &inject);
    Ok(secure(
        Response::builder()
            .header("content-type", "text/html; charset=utf-8")
            .body(Body::from(html))
            .map_err(|_| AppError::Internal)?,
    ))
}
/// 从已启用的当前修订读取清单指定的预览图。
#[utoipa::path(get,path="/tabs/desktop/wallpaper/runtime/{id}/{revision}/preview",tag="wallpaper_runtime",operation_id="wallpaper_preview",params(("id"=Uuid,Path),("revision"=Uuid,Path)),responses((status=200,content_type="image/*",description="预览图")))]
async fn preview(
    State(state): State<AppState>,
    ApiPath((id, revision)): ApiPath<(Uuid, Uuid)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let (storage, app) = runtime(&state, id, revision).await?;
    serve(&storage, &app.preview, method, headers).await
}
/// 在当前修订目录中提供已校验的静态资源，HTML 入口必须通过入口处理器访问。
#[utoipa::path(get,path="/tabs/desktop/wallpaper/runtime/{id}/{revision}/assets/{path}",tag="wallpaper_runtime",operation_id="wallpaper_asset",params(("id"=Uuid,Path),("revision"=Uuid,Path),("path"=String,Path)),responses((status=200,content_type="application/octet-stream",description="包内资源")))]
async fn asset(
    State(state): State<AppState>,
    ApiPath((id, revision, path)): ApiPath<(Uuid, Uuid, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    archive::safe(&path)?;
    let (storage, app) = runtime(&state, id, revision).await?;
    if path == app.entry {
        return Err(AppError::NotFound);
    }
    serve(&storage, &path, method, headers).await
}
/// 通过受限文件句柄处理静态传输，统一应用运行时响应头。
async fn serve(
    storage: &LocalStorage,
    path: &str,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let file = storage.open_object(path).await.map_err(storage_error)?;
    Ok(secure(
        crate::modules::resource::static_files::serve_file(file, path, method, headers).await?,
    ))
}
/// 记录运行时入口、预览及通配资源路径的 OpenAPI 操作。
#[derive(OpenApi)]
#[openapi(paths(entry, preview, asset))]
struct RuntimeDoc;
/// 将运行时 GET 路由与文档绑定，保留资源路径通配语义。
pub(super) fn runtime_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(RuntimeDoc::openapi())
        .route(
            "/tabs/desktop/wallpaper/runtime/{id}/{revision}/entry",
            get(entry),
        )
        .route(
            "/tabs/desktop/wallpaper/runtime/{id}/{revision}/preview",
            get(preview),
        )
        .route(
            "/tabs/desktop/wallpaper/runtime/{id}/{revision}/assets/{*path}",
            get(asset),
        )
}

/// 挂载网页壁纸包的创建、替换和设置修改，公开运行时由独立路由处理。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(create))
        .routes(routes!(update, settings))
}
