//! 维护网站分类树。写入前检查父链，公开入口只返回启用的顶级分类。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Keyword, Query, SimpleExpr};
use sn_db::entities::{website_classifies, websites as websites_table};

use super::models::*;
use crate::modules::tabs::prelude::*;

/// 分页列出活跃的网站分类记录。
#[utoipa::path(
    get, path = "/tabs/website-classify", tag = "website_classify", operation_id = "website_classify_index",
    params(Paging,Search),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<WebsiteClassify>)),
    extensions(("x-rbac" = json!({"group":"tabs.website_classify","name":"查询网站分类列表","legacy":"website.manage"})))
)]
async fn index(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Search>,
) -> Api<PageResponse<WebsiteClassify>> {
    store::page(&state, paging, filters, Condition::all()).await
}
/// 按主键读取网站分类详情，记录缺失时返回 404。
#[utoipa::path(
    get, path = "/tabs/website-classify/{id}", tag = "website_classify", operation_id = "website_classify_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.website_classify","name":"查询网站分类详情","legacy":"website.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<WebsiteClassify> {
    store::detail(&state, id).await
}
/// 校验输入后创建网站分类记录。
#[utoipa::path(
    post, path = "/tabs/website-classify", tag = "website_classify", operation_id = "website_classify_create",
    request_body = WebsiteClassifyInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.website_classify","name":"新增网站分类","legacy":"website.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<WebsiteClassifyInput>,
) -> Api<WebsiteClassify> {
    save(&state, grants.subject, None, input).await
}
/// 更新指定的网站分类记录，并返回保存后的状态。
#[utoipa::path(
    put, path = "/tabs/website-classify/{id}", tag = "website_classify", operation_id = "website_classify_update",
    params(("id" = Uuid, Path)),
    request_body = WebsiteClassifyInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = WebsiteClassify)),
    extensions(("x-rbac" = json!({"group":"tabs.website_classify","name":"修改网站分类","legacy":"website.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<WebsiteClassifyInput>,
) -> Api<WebsiteClassify> {
    save(&state, grants.subject, Some(id), input).await
}
/// 删除指定的网站分类记录，使其退出活跃集合。
#[utoipa::path(
    delete, path = "/tabs/website-classify/{id}", tag = "website_classify", operation_id = "website_classify_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"tabs.website_classify","name":"删除网站分类","legacy":"website.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    erase(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 在事务内校验并保存网站分类，由调用方指定新建或更新。
async fn save(
    state: &AppState,
    actor: Uuid,
    id: Option<Uuid>,
    input: WebsiteClassifyInput,
) -> Api<WebsiteClassify> {
    let mut tx = store::locked(state, WebsiteClassify::TABLE).await?;
    store::check_parent(
        &mut tx,
        WebsiteClassify::TABLE,
        id,
        input.parent_id.flatten(),
    )
    .await?;

    let row =
        store::save::<WebsiteClassify>(&mut tx, id, store::fields(input)?, Some(actor)).await?;

    tx.commit().await?;
    Ok(Json(row))
}
/// 执行网站分类的删除事务，统一处理管理入口的删除请求。
async fn erase(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = store::locked(state, WebsiteClassify::TABLE).await?;

    store::remove::<WebsiteClassify>(&mut tx, id).await?;
    pg::build(
        Query::update()
            .table(websites_table::Entity)
            .value(
                websites_table::Column::ClassifyId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .and_where(Expr::col(websites_table::Column::ClassifyId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    pg::build(
        Query::update()
            .table(website_classifies::Entity)
            .value(
                website_classifies::Column::ParentId,
                SimpleExpr::Keyword(Keyword::Null),
            )
            .and_where(Expr::col(website_classifies::Column::ParentId).eq(id)),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
/// 返回启用且没有父分类的栏目，供公开页面导航。
#[utoipa::path(
    get, path = "/tabs/website-classify/public/level1", tag = "website_classify", operation_id = "website_classify_level1",
    responses((status = 200, body = Vec<WebsiteClassify>))
)]
async fn level1(State(state): State<AppState>) -> Api<Vec<WebsiteClassify>> {
    store::all(
        &state,
        Expr::col(Alias::new("enabled"))
            .eq(true)
            .and(Expr::col(Alias::new("parent_id")).is_null()),
    )
    .await
}

/// 分类记录与直接子分类组成的树节点。
#[derive(Serialize, ToSchema)]
struct WebsiteClassifyNode {
    #[serde(flatten)]
    category: WebsiteClassify,
    #[schema(no_recursion)]
    children: Vec<WebsiteClassifyNode>,
}
/// 公开读取网站分类树，供站点导航和分类选择器使用。
#[utoipa::path(
    get, path = "/tabs/website-classify/tree", tag = "website_classify", operation_id = "website_classify_tree",
    responses((status = 200, body = Vec<WebsiteClassifyNode>))
)]
async fn tree(State(state): State<AppState>) -> Api<Vec<WebsiteClassifyNode>> {
    let mut groups = std::collections::HashMap::<_, Vec<_>>::new();
    for row in store::all::<WebsiteClassify>(&state, Condition::all())
        .await?
        .0
    {
        groups.entry(row.parent_id).or_default().push(row);
    }
    /// 从当前父节点递归取出子类，构造同一批查询结果的树形视图。
    fn nodes(
        groups: &mut std::collections::HashMap<Option<Uuid>, Vec<WebsiteClassify>>,
        parent: Option<Uuid>,
    ) -> Vec<WebsiteClassifyNode> {
        groups
            .remove(&parent)
            .unwrap_or_default()
            .into_iter()
            .map(|category| WebsiteClassifyNode {
                children: nodes(groups, Some(category.id)),
                category,
            })
            .collect()
    }
    Ok(Json(nodes(&mut groups, None)))
}

/// 挂载 `/tabs/website-classify` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(index))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(level1))
        .routes(routes!(tree))
}
