//! 聚合网站、应用、桌面、搜索和备份接口。内容记录与资源引用的变更复用 resource 服务，在同一事务内维护关联。

mod app;
mod archive;
mod collections;
mod desktop;
mod imports;
pub mod outbound;
mod prelude;
mod search_engine;
mod search_provider;
pub(crate) use search_provider::search_documents;
mod store;
mod user_data;
mod website;

use crate::AppState;
use utoipa_axum::router::OpenApiRouter;

/// 挂载网站、应用、桌面、搜索服务与同步备份的各组接口。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(website::router())
        .merge(app::router())
        .merge(desktop::router())
        .merge(search_engine::router())
        .merge(search_provider::router())
        .merge(user_data::router())
}

/// 在业务事务中解除被替换的资源引用并绑定新引用，未指定新资源时仅解除旧关联。
async fn asset_ref(
    tx: &mut crate::modules::Tx<'_>,
    old: Option<uuid::Uuid>,
    new: Option<uuid::Uuid>,
    kind: &str,
    id: uuid::Uuid,
) -> Result<(), sn_core::error::AppError> {
    use crate::modules::resource::service;
    if old != new
        && let Some(old) = old
    {
        service::unbind(tx, old, kind, id).await?;
    }
    if let Some(new) = new {
        service::bind(tx, new, kind, id).await?;
    }
    Ok(())
}
