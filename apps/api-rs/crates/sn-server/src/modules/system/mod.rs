//! 聚合站点配置、法务文档、公告、版本与发布记录，以及 SMTP 邮件接口。

pub mod email;
pub mod legal;
mod notices;
pub mod project;
mod releases;
mod versions;

use crate::AppState;
use utoipa_axum::router::OpenApiRouter;

/// 挂载项目、法务、公告、客户端版本、发布记录及邮件路由。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(project::router())
        .merge(legal::router())
        .merge(notices::router())
        .merge(versions::router())
        .merge(releases::router())
        .merge(email::router())
}
