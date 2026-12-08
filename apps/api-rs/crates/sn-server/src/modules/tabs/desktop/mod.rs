//! 组合桌面布局、用户配额、主题、壁纸及沙箱运行时的管理与公开接口。

mod application;
mod config;
pub(crate) mod limits;
pub(crate) mod models;
mod theme;
mod theme_category;
mod wallpaper;
mod wallpaper_category;
mod wallpaper_collection;
use crate::modules::tabs::prelude::*;

/// 将桌面管理路由与壁纸只读运行时路由分别挂载到应用。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(limits::router())
        .merge(config::router())
        .merge(theme::router())
        .merge(theme_category::router())
        .merge(wallpaper::router())
        .merge(wallpaper_category::router())
        .merge(wallpaper_collection::router())
        .merge(application::router())
        .merge(application::runtime_router())
}
