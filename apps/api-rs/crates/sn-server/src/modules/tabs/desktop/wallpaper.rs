//! 图片壁纸委托资源模块保存原图并派生缩略图，渐变以 CSS 表达，网页应用包由相邻的运行时模块发布。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Query};
use sn_db::entities::{resource_associations, wallpapers as wallpapers_table};

use super::models::*;
use crate::modules::{resource::service, tabs::prelude::*};
use axum::extract::{FromRequest, Multipart, Request};
use sn_storage::image_proc::ProcessOptions;
/// 用于构造网页壁纸当前修订的入口、预览和包内资产路径。
pub(super) const BASE: &str = "/tabs/desktop/wallpaper/runtime";

/// 用于 OpenAPI 的图片壁纸 Multipart 文件与元数据字段。
#[derive(ToSchema)]
struct ImageUpload {
    #[schema(rename="file",value_type=String,format=Binary)]
    _file: Vec<u8>,
    #[schema(rename = "metadata")]
    _metadata: Option<String>,
}
/// 统一承接引用现有资源的 JSON 请求和上传图片的 Multipart 请求。
struct ImageRequest {
    input: WallpaperInput,
    file: Option<service::UploadFile>,
}
impl FromRequest<AppState> for ImageRequest {
    type Rejection = AppError;
    async fn from_request(req: Request, state: &AppState) -> Result<Self, AppError> {
        if !req
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("multipart/form-data"))
        {
            let ValidatedJson(input) =
                ValidatedJson::<WallpaperInput>::from_request(req, state).await?;
            return Ok(Self { input, file: None });
        }
        let mut form = Multipart::from_request(req, state)
            .await
            .map_err(|_| bad("无效的 Multipart"))?;
        let mut fields = serde_json::Map::new();
        let mut file = None;
        while let Some(field) = form
            .next_field()
            .await
            .map_err(|_| bad("无效的 Multipart"))?
        {
            if let Some(name) = field.file_name().map(str::to_owned) {
                if file.is_some() {
                    return Err(bad("仅接受一个图片文件"));
                }
                let mime = field
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                let bytes = field.bytes().await.map_err(|_| bad("读取文件失败"))?;
                file = Some(service::UploadFile {
                    name,
                    mimetype: mime,
                    bytes,
                });
            } else {
                let key = field.name().unwrap_or("").to_owned();
                let value = field.text().await.map_err(|_| bad("读取字段失败"))?;
                if key == "metadata" {
                    let obj: serde_json::Map<String, Value> =
                        serde_json::from_str(&value).map_err(|_| bad("metadata 须为 JSON 对象"))?;
                    fields.extend(obj);
                } else {
                    let parsed = match key.as_str() {
                        "sortOrder" => json!(value.parse::<i32>().map_err(|_| bad("排序无效"))?),
                        "isActive" => {
                            json!(value.parse::<bool>().map_err(|_| bad("启用状态无效"))?)
                        }
                        _ => json!(value),
                    };
                    fields.insert(key, parsed);
                }
            }
        }
        let input =
            serde_json::from_value(Value::Object(fields)).map_err(|_| bad("图片壁纸字段无效"))?;
        Ok(Self { input, file })
    }
}
/// 检查新建资源是否已被壁纸引用，只补偿本次失败写入留下的资源。
pub(super) async fn rollback_new(state: &AppState, actor: Uuid, ids: &[Uuid]) {
    for id in ids.iter().rev() {
        // 包含提交应答丢失的情形。已被壁纸引用的资源保留。
        let linked = pg::build(
            Query::select().expr(Expr::exists(
                Query::select()
                    .expr(Expr::value(1))
                    .from(wallpapers_table::Entity)
                    .and_where(Expr::col(wallpapers_table::Column::DeletedAt).is_null())
                    .and_where(
                        Expr::col(wallpapers_table::Column::ImageResourceId)
                            .eq(id.to_owned())
                            .or(Expr::col(wallpapers_table::Column::ThumbnailResourceId)
                                .eq(id.to_owned())),
                    )
                    .to_owned(),
            )),
        )
        .scalar::<bool>(&state.db.pool)
        .await;
        if matches!(linked, Ok(false)) && service::soft_delete(state, *id, actor).await.is_ok() {
            let _ = service::hard_delete(state, *id).await;
        }
    }
}
/// 校验原图并按需生成缩略图，将壁纸记录和资源引用一起提交。
async fn image(
    state: AppState,
    actor: Uuid,
    id: Option<Uuid>,
    mut input: ImageRequest,
) -> Api<Wallpaper> {
    let mut created = Vec::new();
    let result = async {
        if input.file.is_some() && input.input.image_resource_id.is_some() {
            return Err(bad("请选择上传文件或关联已有资源"));
        }
        if let Some(file) = input.file.take() {
            let row = service::upload_bytes(&state, actor, "wallpapers", file).await?;
            created.push(row.id);
            input.input.image_resource_id = Some(Some(row.id));
        }
        let old = if let Some(id) = id {
            Some(store::detail::<Wallpaper>(&state, id).await?.0)
        } else {
            None
        };
        if old.as_ref().is_some_and(|r| r.wallpaper_type != "image") {
            return Err(bad("此接口仅修改图片壁纸"));
        }
        let source = input
            .input
            .image_resource_id
            .unwrap_or_else(|| old.as_ref().and_then(|r| r.image_resource_id))
            .ok_or_else(|| bad("缺少图片资源"))?;
        let row = service::get(&state, source).await?;
        let thumb = if let Some(prior) = old
            .as_ref()
            .filter(|p| p.image_resource_id == Some(source))
            .and_then(|p| p.thumbnail_resource_id)
        {
            prior
        } else {
            let variants = service::derive_images(
                &state,
                actor,
                source,
                ProcessOptions {
                    width: Some(row.width.max(row.height).unwrap_or(480).clamp(1, 480) as u32),
                    height: Some(row.width.max(row.height).unwrap_or(480).clamp(1, 480) as u32),
                    ..Default::default()
                },
            )
            .await?;
            let thumb = variants.first().ok_or(AppError::Internal)?.id;
            created.push(thumb);
            thumb
        };
        let mut tx = store::locked(&state, "wallpapers").await?;
        if let Some(prior) = &old
            && store::get::<Wallpaper>(&mut tx, prior.id).await?.updated_at != prior.updated_at
        {
            return Err(AppError::Conflict("壁纸已修改，请重新读取".into()));
        }
        let mut data = store::fields(input.input)?;
        data.insert("wallpaper_type".into(), json!("image"));
        data.insert("image_resource_id".into(), json!(source));
        data.insert("thumbnail_resource_id".into(), json!(thumb));
        data.insert("url".into(), json!(row.url));
        let result = store::save::<Wallpaper>(&mut tx, id, data, Some(actor)).await?;
        super::super::asset_ref(
            &mut tx,
            old.as_ref().and_then(|p| p.image_resource_id),
            Some(source),
            "wallpaper",
            result.id,
        )
        .await?;
        super::super::asset_ref(
            &mut tx,
            old.and_then(|p| p.thumbnail_resource_id),
            Some(thumb),
            "wallpaper_thumbnail",
            result.id,
        )
        .await?;
        tx.commit().await?;
        Ok(Json(result))
    }
    .await;
    if result.is_err() {
        rollback_new(&state, actor, &created).await
    }
    result
}
/// 管理端显示分类名称，同时保留 categoryId 供编辑表单使用。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct WallpaperView {
    #[serde(flatten)]
    wallpaper: Wallpaper,
    category_name: Option<String>,
}

async fn with_category_names(
    state: &AppState,
    rows: Vec<Wallpaper>,
) -> Result<Vec<WallpaperView>, AppError> {
    use sn_db::entities::wallpaper_categories::{Column as C, Entity};
    let ids: Vec<_> = rows.iter().filter_map(|row| row.category_id).collect();
    let categories: Vec<(Uuid, String)> = if ids.is_empty() {
        Vec::new()
    } else {
        pg::build(
            Query::select()
                .columns([C::Id, C::Name])
                .from(Entity)
                .and_where(Expr::col(C::Id).is_in(ids)),
        )
        .all(&state.db.pool)
        .await?
    };
    let names: std::collections::HashMap<_, _> = categories.into_iter().collect();
    Ok(rows
        .into_iter()
        .map(|wallpaper| WallpaperView {
            category_name: wallpaper.category_id.and_then(|id| names.get(&id).cloned()),
            wallpaper,
        })
        .collect())
}

/// 分页查询管理端壁纸，包含各种壁纸类型及其启用状态。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper", tag = "wallpapers", operation_id = "wallpapers_list",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WallpaperView>)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"查询壁纸列表","legacy":"wallpaper.manage"})))
)]
async fn list(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WallpaperView>> {
    let Json(page) = store::page::<Wallpaper>(&state, paging, filters, Condition::all()).await?;
    Ok(Json(PageResponse {
        data: with_category_names(&state, page.data).await?,
        total: page.total,
        page: page.page,
        page_size: page.page_size,
    }))
}
/// 按主键读取壁纸详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/{id}", tag = "wallpapers", operation_id = "wallpapers_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = WallpaperView)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"查询壁纸详情","legacy":"wallpaper.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<WallpaperView> {
    let Json(row) = store::detail::<Wallpaper>(&state, id).await?;
    let view = with_category_names(&state, vec![row]).await?.remove(0);
    Ok(Json(view))
}
/// 基于上传图片或已有资源创建图片壁纸，并登记缩略图。
#[utoipa::path(
    post, path = "/tabs/desktop/wallpaper", tag = "wallpapers", operation_id = "wallpapers_create",
    request_body(content((WallpaperInput = "application/json"), (ImageUpload = "multipart/form-data"))),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"新增壁纸","legacy":"wallpaper.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    req: Request,
) -> Api<Wallpaper> {
    let v = ImageRequest::from_request(req, &state).await?;
    state
        .background
        .clone()
        .spawn(image(state, grants.subject, None, v))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 修改指定图片壁纸，原图变化时重新建立派生资源关系。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/{id}", tag = "wallpapers", operation_id = "wallpapers_update",
    params(("id" = Uuid, Path)),
    request_body(content((WallpaperInput = "application/json"), (ImageUpload = "multipart/form-data"))),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"修改壁纸","legacy":"wallpaper.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    req: Request,
) -> Api<Wallpaper> {
    let v = ImageRequest::from_request(req, &state).await?;
    state
        .background
        .clone()
        .spawn(image(state, grants.subject, Some(id), v))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 软删除壁纸并处理关联资源，供后台删除接口使用。
#[utoipa::path(
    delete, path = "/tabs/desktop/wallpaper/{id}", tag = "wallpapers", operation_id = "wallpapers_erase",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"删除壁纸","legacy":"wallpaper.manage"})))
)]
async fn erase(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let mut tx = store::locked(&state, "wallpapers").await?;
    store::remove::<Wallpaper>(&mut tx, id).await?;
    pg::build(
        Query::delete()
            .from_table(resource_associations::Entity)
            .and_where(Expr::col(resource_associations::Column::TargetId).eq(id))
            .and_where(
                Expr::col(resource_associations::Column::TargetType)
                    .is_in(["wallpaper", "wallpaper_thumbnail"]),
            ),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 调整壁纸的启用状态，返回变更后的记录。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/{id}/toggle", tag = "wallpapers", operation_id = "wallpapers_toggle",
    params(("id" = Uuid, Path)),
    request_body = Option<Switch>,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"切换壁纸启用状态","legacy":"wallpaper.manage"})))
)]
async fn toggle(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    input: Option<Json<Switch>>,
) -> Api<Wallpaper> {
    store::switch(
        &state,
        grants.subject,
        id,
        "is_active",
        input.and_then(|v| v.enabled),
    )
    .await
}

/// 分页读取启用的壁纸，供前台选择。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/active", tag = "wallpapers", operation_id = "wallpapers_active",
    params(Paging,Search),
    responses((status = 200, body = PageResponse<Wallpaper>))
)]
async fn active(
    State(state): State<AppState>,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<Wallpaper>> {
    store::page(
        &state,
        paging,
        filters,
        Expr::col(Alias::new("is_active")).eq(true),
    )
    .await
}
/// 按主键读取处于启用状态的壁纸。
#[utoipa::path(
    get, path = "/tabs/desktop/wallpaper/active/{id}", tag = "wallpapers", operation_id = "wallpapers_active_detail",
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Wallpaper))
)]
async fn active_detail(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Wallpaper> {
    let row = store::detail::<Wallpaper>(&state, id).await?;
    if !row.is_active {
        return Err(AppError::NotFound);
    }
    Ok(row)
}
/// 分类摘要、符合条件的数量及该组壁纸样本。
#[derive(Serialize, ToSchema)]
struct WallpaperGroup {
    category: WallpaperCategory,
    total: i64,
    wallpapers: Vec<Wallpaper>,
}
/// 控制分组查询的分类、类型及每组返回条数。
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query,rename_all="camelCase")]
struct GroupFilters {
    category_id: Option<Uuid>,
    #[serde(alias = "type")]
    wallpaper_type: Option<String>,
    group_size: Option<u32>,
}
/// 数据库查询使用的分类资料及对应的壁纸计数。
#[derive(sqlx::FromRow)]
struct CategoryCount {
    #[sqlx(flatten)]
    category: WallpaperCategory,
    wallpaper_count: i64,
}
/// 先分页选择分类，再限制每组壁纸数量，避免一次加载整个壁纸库。
#[utoipa::path(get,path="/tabs/desktop/wallpaper/groups",tag="wallpapers",operation_id="wallpapers_groups",params(Paging,GroupFilters),responses((status=200,body=PageResponse<WallpaperGroup>)))]
async fn groups(
    State(state): State<AppState>,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<GroupFilters>,
) -> Api<PageResponse<WallpaperGroup>> {
    use category::Column as C;
    use sea_orm::sea_query::{Asterisk, Func, JoinType, WindowStatement};
    use sn_db::entities::{wallpaper_categories as category, wallpapers as wall};
    use wall::Column as W;
    let mut visible = Query::select();
    visible
        .from(wall::Entity)
        .and_where(Expr::col(W::DeletedAt).is_null())
        .and_where(Expr::col(W::IsActive).eq(true));
    if let Some(kind) = filters.wallpaper_type {
        visible.and_where(Expr::col(W::WallpaperType).eq(kind));
    }
    let counts = Alias::new("counts");
    let count_col = Alias::new("wallpaper_count");
    let mut members = visible.clone();
    members
        .expr_as(Expr::col(Asterisk).count(), count_col.clone())
        .and_where(Expr::col(W::CategoryId).equals((category::Entity, C::Id)));
    // 先对分类分页，同组的壁纸计数只关联当前分类，分类页不会因成员数而膨胀。
    let mut groups = Query::select();
    groups
        .from(category::Entity)
        .join_lateral(
            JoinType::InnerJoin,
            members,
            counts.clone(),
            Expr::col((counts.clone(), count_col.clone())).gt(0),
        )
        .and_where(Expr::col(C::DeletedAt).is_null())
        .and_where(Expr::col(C::IsActive).eq(true));
    if let Some(id) = filters.category_id {
        groups.and_where(Expr::col(C::Id).eq(id));
    }
    let total = pg::build(groups.clone().expr(Expr::col(Asterisk).count()))
        .scalar(&state.db.pool)
        .await?;
    let categories: Vec<CategoryCount> = pg::build(
        groups
            .column((category::Entity, Asterisk))
            .column((counts, count_col))
            .order_by(C::SortOrder, Order::Asc)
            .order_by(C::Id, Order::Asc)
            .limit(paging.limit() as u64)
            .offset(paging.offset() as u64),
    )
    .all(&state.db.pool)
    .await?;
    let ids: Vec<_> = categories.iter().map(|r| r.category.id).collect();
    let mut window = WindowStatement::partition_by(W::CategoryId);
    window
        .order_by(W::SortOrder, Order::Asc)
        .order_by(W::Id, Order::Asc);
    let position = Alias::new("position");
    visible
        .column((wall::Entity, Asterisk))
        .expr_window_as(
            Func::cust(Alias::new("row_number")),
            window,
            position.clone(),
        )
        .and_where(
            Expr::col(W::CategoryId).eq(sea_orm::sea_query::extension::postgres::PgFunc::any(ids)),
        );
    let rows: Vec<Wallpaper> = pg::build(
        Query::select()
            .column(Asterisk)
            .from_subquery(visible, Alias::new("ranked"))
            .and_where(
                Expr::col(position.clone())
                    .lte(i64::from(filters.group_size.unwrap_or(8).clamp(1, 100))),
            )
            .order_by(W::CategoryId, Order::Asc)
            .order_by(position, Order::Asc),
    )
    .all(&state.db.pool)
    .await?;
    let mut by_category = std::collections::HashMap::<_, Vec<_>>::new();
    for row in rows {
        if let Some(id) = row.category_id {
            by_category.entry(id).or_default().push(row);
        }
    }
    let groups = categories
        .into_iter()
        .map(|c| WallpaperGroup {
            wallpapers: by_category.remove(&c.category.id).unwrap_or_default(),
            total: c.wallpaper_count,
            category: c.category,
        })
        .collect();
    Ok(paging.result(groups, total))
}
/// 校验渐变 CSS，在事务内保存对应类型的壁纸。
async fn gradient(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: WallpaperInput,
) -> Api<Wallpaper> {
    let mut tx = store::locked(state, "wallpapers").await?;
    if let Some(id) = id
        && store::get::<Wallpaper>(&mut tx, id).await?.wallpaper_type != "gradient"
    {
        return Err(bad("壁纸类型不匹配"));
    }
    if id.is_none() || input.css.is_some() {
        let css = input
            .css
            .as_ref()
            .and_then(Option::as_deref)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if ![
            "linear-gradient(",
            "radial-gradient(",
            "conic-gradient(",
            "repeating-linear-gradient(",
            "repeating-radial-gradient(",
        ]
        .iter()
        .any(|prefix| css.starts_with(prefix))
            || css.contains("url(")
        {
            return Err(bad("渐变 CSS 无效"));
        }
    }
    let mut fields = store::fields(input)?;
    if fields.contains_key("image_resource_id") {
        return Err(bad("渐变不能绑定图片"));
    }
    fields.insert("wallpaper_type".into(), json!("gradient"));
    let row = store::save(&mut tx, id, fields, Some(actor)).await?;
    tx.commit().await?;
    Ok(Json(row))
}
/// 创建由渐变 CSS 定义的壁纸。
#[utoipa::path(
    post, path = "/tabs/desktop/wallpaper/gradient", tag = "wallpapers", operation_id = "wallpapers_create_gradient",
    request_body = WallpaperInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"新增渐变壁纸","legacy":"wallpaper.manage"})))
)]
async fn create_gradient(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WallpaperInput>,
) -> Api<Wallpaper> {
    gradient(&state, grants.subject, None, input).await
}
/// 修改指定渐变壁纸，阻止通过此入口跨类型转换。
#[utoipa::path(
    put, path = "/tabs/desktop/wallpaper/{id}/gradient", tag = "wallpapers", operation_id = "wallpapers_update_gradient",
    params(("id" = Uuid, Path)),
    request_body = WallpaperInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Wallpaper)),
    extensions(("x-rbac" = json!({"group":"tabs.wallpapers","name":"修改渐变壁纸","legacy":"wallpaper.manage"})))
)]
async fn update_gradient(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WallpaperInput>,
) -> Api<Wallpaper> {
    gradient(&state, grants.subject, Some(id), input).await
}

/// 挂载 `/tabs/desktop/wallpaper` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(erase))
        .routes(routes!(toggle))
        .routes(routes!(active))
        .routes(routes!(active_detail))
        .routes(routes!(groups))
        .routes(routes!(create_gradient))
        .routes(routes!(update_gradient))
}
