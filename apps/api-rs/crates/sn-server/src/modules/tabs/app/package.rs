//! 解析应用清单并通过资源服务保存版本文件，在数据库事务内发布配置快照和活跃版本关系。
use crate::modules::query as pg;
use sea_orm::ColumnTrait as _;
use sea_orm::sea_query::{Asterisk, Expr, Order, Query};
use sn_db::entities::app_version_files::Column as VersionFileColumn;
use sn_db::entities::app_versions::Column as VersionColumn;
use sn_db::entities::apps::Column as AppColumn;
use sn_db::entities::{
    app_version_files, app_versions, apps as apps_table, resources as resources_table,
};

use super::models::*;
use crate::modules::{
    resource::{config, service, storage_error},
    tabs::{
        archive::{self, Package, PackageKind, PackageUpload},
        prelude::*,
    },
};
use axum::{body::Body, extract::Multipart, response::Response, routing::get};
use std::collections::BTreeSet;
use utoipa::OpenApi;

/// 上传时可显式指定要更新的应用，避免与其他应用包混淆。
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
struct Destination {
    app_id: Option<Uuid>,
}
/// 安装结果同时返回应用当前状态及新登记的版本。
#[derive(Serialize, ToSchema)]
struct Installed {
    app: App,
    version: AppVersion,
}
/// 包内清单中的应用标识、入口、尺寸和展示配置。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(alias = "packageName")]
    name: String,
    display_name: Option<String>,
    version: String,
    entry: String,
    icon: Option<String>,
    app_icon: Option<Value>,
    description: Option<String>,
    author: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    size_configs: Option<Vec<Value>>,
    default_size_id: Option<String>,
    #[serde(default)]
    support_app_mode: bool,
    #[serde(default)]
    support_icon_mode: bool,
    page_paths: Option<Value>,
    settings_schema: Option<Vec<Value>>,
    screenshots: Option<Vec<Value>>,
}
/// 核实清单引用的相对路径安全且确实存在于包中。
fn reference(pkg: &Package, path: &str) -> Result<(), AppError> {
    archive::safe(path)?;
    if !pkg.files.contains_key(path) {
        return Err(bad("清单引用的文件不存在"));
    }
    Ok(())
}
/// 用应用和版本主键构造包内指定文件的访问路径。
fn asset_url(app: Uuid, version: Uuid, path: &str) -> String {
    format!(
        "/tabs/app/assets/{app}/{version}/{}",
        archive::encoded(path)
    )
}
/// 解析并核实清单中的截图引用，将路径转换为当前版本的资源 URL。
fn screenshots(
    pkg: &Package,
    m: &Manifest,
    app: Uuid,
    version: Uuid,
) -> Result<(Value, BTreeSet<String>), AppError> {
    let entries = if let Some(bytes) = pkg.files.get("screenshots/manifest.json") {
        let raw: Value = serde_json::from_slice(bytes).map_err(|_| bad("截图清单无效"))?;
        raw["captures"]
            .as_array()
            .cloned()
            .ok_or_else(|| bad("截图清单缺少 captures"))?
    } else if let Some(v) = &m.screenshots {
        v.clone()
    } else {
        pkg.files
            .keys()
            .filter(|p| {
                p.starts_with("screenshots/")
                    && matches!(
                        archive::ext(p).as_str(),
                        "jpg" | "jpeg" | "png" | "webp" | "gif"
                    )
            })
            .map(|p| json!({"file":p}))
            .collect()
    };
    let mut paths = BTreeSet::new();
    let mut output = Vec::new();
    for item in entries {
        let file = item
            .as_str()
            .or_else(|| item["file"].as_str())
            .ok_or_else(|| bad("截图路径无效"))?
            .to_owned();
        reference(pkg, &file)?;
        if !matches!(
            archive::ext(&file).as_str(),
            "png" | "jpeg" | "jpg" | "gif" | "webp" | "avif"
        ) {
            return Err(bad("截图类型无效"));
        }
        let mut record = item.as_object().cloned().unwrap_or_default();
        record.insert("file".into(), json!(&file));
        record.insert("url".into(), json!(asset_url(app, version, &file)));
        paths.insert(file);
        output.push(record);
    }
    Ok((json!(output), paths))
}
// 只发布清单中的展示与运行配置。权限、启用状态和分类由后台单独管理。
/// 从版本快照提取可发布的运行和展示属性，后台维护的状态与权限仍由各自入口控制。
fn publication_fields(snapshot: &Value) -> Result<store::Fields, AppError> {
    const PUBLISHED: &[&str] = &[
        "name",
        "description",
        "version",
        "entryFileName",
        "entryUrl",
        "dir",
        "iconUrl",
        "screenshots",
        "sourceType",
        "packageName",
        "packageSourceName",
        "author",
        "sizeConfigs",
        "defaultSizeId",
        "supportIconMode",
        "supportAppMode",
        "appIcon",
        "appIconUrl",
        "pagePaths",
        "tags",
        "settingsSchema",
    ];
    let canonical: serde_json::Map<_, _> = PUBLISHED
        .iter()
        .filter_map(|key| snapshot.get(*key).map(|v| (key.to_string(), v.clone())))
        .collect();
    let mut fields = store::fields(canonical)?;
    fields.insert("config_snapshot".into(), snapshot.clone());
    Ok(fields)
}
/// 在同一事务内切换活跃版本、复制发布字段并替换当前文件关联。
async fn activate(tx: &mut Tx<'_>, id: Uuid, version: Uuid, actor: Uuid) -> Result<App, AppError> {
    let v: AppVersion = store::get(tx, version).await?;
    if v.app_id != id {
        return Err(AppError::NotFound);
    }
    let previous = store::get::<App>(tx, id).await?;
    pg::build(
        Query::update()
            .table(app_versions::Entity)
            .value(VersionColumn::Active, Expr::value(false))
            .and_where(Expr::col(VersionColumn::AppId).eq(id))
            .and_where(Expr::col(VersionColumn::Active).eq(true)),
    )
    .execute(&mut **tx)
    .await?;
    pg::build(
        Query::update()
            .table(app_versions::Entity)
            .value(VersionColumn::Active, Expr::value(true))
            .and_where(Expr::col(VersionColumn::Id).eq(version)),
    )
    .execute(&mut **tx)
    .await?;
    let mut fields = publication_fields(&v.config_snapshot)?;
    fields.insert("active_version_id".into(), json!(version));
    let icon = if let Some(path) = v.config_snapshot["icon"].as_str() {
        Some(
            pg::build(
                Query::select()
                    .column(VersionFileColumn::ResourceId)
                    .from(app_version_files::Entity)
                    .and_where(Expr::col(VersionFileColumn::VersionId).eq(version))
                    .and_where(Expr::col(VersionFileColumn::RelativePath).eq(path)),
            )
            .scalar::<Uuid>(&mut **tx)
            .await?,
        )
    } else {
        None
    };
    fields.insert("icon_resource_id".into(), json!(icon));
    let app = store::save::<App>(tx, Some(id), fields, Some(actor)).await?;
    super::super::asset_ref(tx, previous.icon_resource_id, icon, "app_icon", id).await?;
    for kind in ["file", "preview"] {
        let ids = pg::build(
            Query::select()
                .column(VersionFileColumn::ResourceId)
                .from(app_version_files::Entity)
                .and_where(Expr::col(VersionFileColumn::VersionId).eq(version))
                .and_where(Expr::col(VersionFileColumn::Kind).eq(kind))
                .order_by(VersionFileColumn::SortOrder, Order::Asc)
                .order_by(VersionFileColumn::RelativePath, Order::Asc),
        )
        .scalars(&mut **tx)
        .await?;
        super::resources(tx, app.id, kind, &ids).await?;
    }
    store::get(tx, id).await
}
/// 验证版本属于目标应用，再将该版本发布为当前版本。
#[utoipa::path(
    put, path = "/tabs/app/{id}/versions/{versionId}/publish", tag = "app_package", operation_id = "app_package_publish",
    params(("id" = Uuid, Path), ("versionId" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = App)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"发布应用包版本","legacy":"app.manage"})))
)]
async fn publish(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath((id, version)): ApiPath<(Uuid, Uuid)>,
) -> Api<App> {
    let mut tx = store::locked(&state, "apps").await?;
    let row = activate(&mut tx, id, version, grants.subject).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 核实清单及引用，登记文件与版本，然后发布。失败时清理未被提交记录引用的文件。
async fn install(
    state: AppState,
    actor: Uuid,
    request_id: Option<Uuid>,
    mut pkg: Package,
) -> Api<Installed> {
    let bytes = pkg
        .files
        .get("app.config.json")
        .or_else(|| pkg.files.get("manifest.json"))
        .ok_or_else(|| bad("缺少根目录应用清单"))?;
    if bytes.len() > 1024 * 1024 {
        return Err(bad("应用清单过大"));
    }
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| bad("应用清单格式无效"))?;
    if !archive::segment(&manifest.name) || !archive::segment(&manifest.version) {
        return Err(bad("包名或版本无效"));
    }
    let original: serde_json::Map<String, Value> =
        serde_json::from_slice(bytes).map_err(|_| bad("应用清单须为对象"))?;
    reference(&pkg, &manifest.entry)?;
    if let Some(settings) = original.get("settingsEntry").and_then(Value::as_str) {
        reference(&pkg, settings)?;
    }
    if let Some(routes) = &manifest.page_paths
        && !routes.as_object().is_some_and(|map| {
            map.values().all(|v| {
                v.as_str().is_some_and(|p| {
                    p.starts_with('/') && !p.starts_with("//") && !p.contains('\\')
                })
            })
        })
    {
        return Err(bad("pagePaths 须包含应用内路径"));
    }

    if let Some(path) = &manifest.icon {
        reference(&pkg, path)?
    }
    let app_icon_src = manifest.app_icon.as_ref().and_then(|v| v["src"].as_str());
    if let Some(path) = app_icon_src {
        reference(&pkg, path)?
    }
    let sizes = manifest
        .size_configs
        .clone()
        .unwrap_or_else(|| vec![json!({"row":1,"col":2,"name":"2x1","id":"2x1"})]);
    let default_size = manifest
        .default_size_id
        .as_deref()
        .or_else(|| sizes.first()?.get("id")?.as_str())
        .ok_or_else(|| bad("缺少默认尺寸"))?;
    super::check_sizes(&sizes, default_size)?;
    let driver = config::driver(&state, None).await?;
    let mut tx = store::locked(&state, "apps").await?;
    let by_name: Option<Uuid> = pg::build(
        Query::select()
            .column(AppColumn::Id)
            .from(apps_table::Entity)
            .and_where(Expr::col(AppColumn::PackageName).eq(manifest.name.to_owned()))
            .and_where(Expr::col(AppColumn::DeletedAt).is_null()),
    )
    .optional_scalar(&mut *tx)
    .await?;
    if let Some(id) = request_id {
        let previous = store::get::<App>(&mut tx, id).await?;
        if by_name.is_some_and(|other| other != id)
            || previous
                .package_name
                .as_ref()
                .is_some_and(|n| n != &manifest.name)
        {
            return Err(AppError::Conflict("包名与所属应用不一致".into()));
        }
    }
    let existing = request_id.or(by_name);
    let app = existing.unwrap_or_else(new_id);
    let version = new_id();
    let entry_url = asset_url(app, version, &manifest.entry);
    let prefix = format!("apps/{}/{}", manifest.name, manifest.version);
    let archive_name = format!("{}-{}.zip", manifest.name, manifest.version);
    if pkg.files.contains_key(&archive_name) {
        return Err(bad("包内路径与归档文件重名"));
    }
    let (screens, previews) = screenshots(&pkg, &manifest, app, version)?;
    let normalized = json!({"name":manifest.display_name.as_ref().unwrap_or(&manifest.name),"description":manifest.description,
      "version":manifest.version,"entryFileName":manifest.entry,"entryUrl":entry_url,"dir":prefix,"iconUrl":manifest.icon.as_ref().map(|p|asset_url(app,version,p)),
      "screenshots":screens,"sourceType":"snapp","packageName":manifest.name,"packageSourceName":pkg.filename,"author":manifest.author,"sizeConfigs":sizes,"defaultSizeId":default_size,
      "supportIconMode":manifest.support_icon_mode,"supportAppMode":manifest.support_app_mode,"appIcon":manifest.app_icon,"appIconUrl":app_icon_src.map(|p|asset_url(app,version,p)),
      "pagePaths":manifest.page_paths,"tags":manifest.tags,"settingsSchema":manifest.settings_schema.unwrap_or_default()});
    let mut snapshot = original;
    snapshot.extend(normalized.as_object().ok_or(AppError::Internal)?.clone());
    let snapshot = Value::Object(snapshot);
    let fields = publication_fields(&snapshot)?;
    store::save_id::<App>(&mut tx, app, existing.is_none(), fields, Some(actor)).await?;
    let version_fields = json!({"appId":app,"name":snapshot["name"],"version":manifest.version,"packageName":archive_name,"packageKey":format!("{prefix}/{archive_name}"),
      "packageUrl":asset_url(app,version,&archive_name),"entryFileName":manifest.entry,"entryUrl":entry_url,"iconUrl":snapshot["iconUrl"],"appIcon":snapshot["appIcon"],"appIconUrl":snapshot["appIconUrl"],
      "pagePaths":snapshot["pagePaths"],"screenshots":screens,"configSnapshot":snapshot});
    store::save_id::<AppVersion>(
        &mut tx,
        version,
        true,
        store::fields(version_fields)?,
        Some(actor),
    )
    .await?;
    pkg.files.insert(archive_name, pkg.original);
    let mut written = Vec::new();
    let result: Result<Installed, AppError> = async {
        for (order, (path, bytes)) in pkg.files.into_iter().enumerate() {
            let key = format!("{prefix}/{path}");
            let (dir, name) = key.rsplit_once('/').unwrap();
            let mime = mime_guess::from_path(&path)
                .first_or_octet_stream()
                .to_string();
            let object = service::NewObject::inspect(
                new_id(),
                name.into(),
                key.clone(),
                dir.into(),
                mime,
                bytes.clone(),
            )
            .await?;
            let row = service::insert(&mut tx, &object, &driver, actor, None).await?;
            let put = driver.put_object(&key, bytes, &object.mimetype).await;
            if matches!(put, Err(sn_storage::Error::Exists)) {
                return Err(AppError::Conflict("版本文件已存在".into()));
            }
            written.push((key, row.id));
            put.map_err(storage_error)?;
            service::bind(&mut tx, row.id, "app_version", version).await?;
            pg::build(&pg::insert(
                app_version_files::Entity,
                [
                    (VersionFileColumn::VersionId, Expr::value(version)),
                    (
                        VersionFileColumn::RelativePath,
                        Expr::value(path.to_owned()),
                    ),
                    (VersionFileColumn::ResourceId, Expr::value(row.id)),
                    (
                        VersionFileColumn::Kind,
                        Expr::value(if previews.contains(&path) {
                            "preview"
                        } else {
                            "file"
                        }),
                    ),
                    (VersionFileColumn::SortOrder, Expr::value(order as i32)),
                ],
            ))
            .execute(&mut *tx)
            .await?;
        }
        let app = activate(&mut tx, app, version, actor).await?;
        let version = store::get(&mut tx, version).await?;
        tx.commit().await?;
        Ok(Installed { app, version })
    }
    .await;
    if result.is_err() && !written.is_empty() {
        // 等待同包的并发重试结束，再核对引用，避免撤销另一个已提交版本的文件。
        let mut cleanup = store::locked(&state, "apps").await?;
        for (key, id) in written {
            service::discard_unreferenced(&mut *cleanup, &driver, &key, id).await;
        }
        cleanup.commit().await?;
    }
    Ok(Json(result?))
}
/// 接收并验证应用包，将解压结果和可选目标应用交给安装流程。
#[utoipa::path(
    post, path = "/tabs/app/package", tag = "app_package", operation_id = "app_package_upload",
    params(Destination),
    request_body(content = PackageUpload, content_type = "multipart/form-data"),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Installed)),
    extensions(("x-rbac" = json!({"group":"tabs.apps","name":"上传应用包","legacy":"app.manage"})))
)]
async fn upload(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(filters): ApiQuery<Destination>,
    form: Multipart,
) -> Api<Installed> {
    let pkg = archive::read(form, PackageKind::App).await?;
    state
        .background
        .clone()
        .spawn(install(state, grants.subject, filters.app_id, pkg))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 按应用、版本和相对路径查询已登记的包文件并提供内容。
#[utoipa::path(get,path="/tabs/app/assets/{id}/{versionId}/{path}",tag="app_package",operation_id="app_package_file",
params(("id"=Uuid,Path),("versionId"=Uuid,Path),("path"=String,Path)),responses((status=200,content_type="application/octet-stream",description="应用版本文件")))]
async fn asset(
    State(state): State<AppState>,
    ApiPath((app, version, path)): ApiPath<(Uuid, Uuid, String)>,
) -> Result<Response, AppError> {
    archive::safe(&path)?;
    let row: service::Resource = pg::build(
        Query::select()
            .column((resources_table::Entity, Asterisk))
            .from(app_version_files::Entity)
            .inner_join(
                app_versions::Entity,
                Expr::col(VersionColumn::Id.as_column_ref())
                    .equals(VersionFileColumn::VersionId.as_column_ref()),
            )
            .inner_join(
                apps_table::Entity,
                Expr::col(AppColumn::Id.as_column_ref())
                    .equals(VersionColumn::AppId.as_column_ref()),
            )
            .inner_join(
                resources_table::Entity,
                Expr::col((resources_table::Entity, resources_table::Column::Id))
                    .equals(VersionFileColumn::ResourceId.as_column_ref()),
            )
            .and_where(Expr::col(AppColumn::Id.as_column_ref()).eq(app))
            .and_where(Expr::col(VersionColumn::Id.as_column_ref()).eq(version))
            .and_where(Expr::col(VersionFileColumn::RelativePath.as_column_ref()).eq(path))
            .and_where(Expr::col(AppColumn::Enabled.as_column_ref()).eq(true))
            .and_where(Expr::col(AppColumn::DeletedAt.as_column_ref()).is_null())
            .and_where(Expr::col(VersionColumn::DeletedAt.as_column_ref()).is_null())
            .and_where(
                Expr::col((resources_table::Entity, resources_table::Column::DeletedAt)).is_null(),
            ),
    )
    .one(&state.db.pool)
    .await?;
    let driver = config::driver(&state, Some(row.kind()?)).await?;
    let bytes = driver
        .get_object(&row.object_key)
        .await
        .map_err(storage_error)?;
    Response::builder()
        .header("content-type", row.mimetype)
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "sandbox; default-src 'none'")
        .header("cross-origin-resource-policy", "cross-origin")
        .header("access-control-allow-origin", "*")
        .body(Body::from(bytes))
        .map_err(|_| AppError::Internal)
}
/// 为实际通配文件路由描述 OpenAPI 参数及响应。
#[derive(OpenApi)]
#[openapi(paths(asset))]
struct AssetDoc;
/// 挂载按版本读取应用文件的通配路径，并附上对应的 OpenAPI 描述。
pub(super) fn assets_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(AssetDoc::openapi())
        .route("/tabs/app/assets/{id}/{versionId}/{*path}", get(asset))
}

/// 挂载包上传与版本发布操作，包内文件另由通配资产路由提供。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(publish))
        .routes(routes!(upload))
        .layer(axum::extract::DefaultBodyLimit::max(51 * 1024 * 1024))
}
