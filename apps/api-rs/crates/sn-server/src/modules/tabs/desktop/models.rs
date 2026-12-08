//! 定义桌面布局、配额、主题及壁纸的记录与部分更新模型。静态列定义供通用查询、关联校验和软删除使用。

use crate::modules::tabs::prelude::*;

/// 可作为全局默认模板的管理员桌面布局。
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminDesktop {
    /// 此配置最近一次写入后的版本。
    pub version: i32,
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub config: Value,
    pub is_active: bool,
    pub sort_order: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for AdminDesktop {
    type Entity = sn_db::entities::admin_desktop_configs::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "admin_desktop_configs";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "config",
        "is_active",
        "sort_order",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name", "config"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] =
        &[("created_by", "users"), ("updated_by", "users")];
    const SORT_BY_POSITION: bool = true;
}
/// 管理员布局的可写字段，激活操作与其他模板在事务内协调。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdminDesktopInput {
    /// 更新前读到的版本，仅用于并发校验。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 绑定用户 ID 的个人桌面布局，默认项的唯一性按用户计算。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserDesktop {
    /// 此配置最近一次写入后的版本。
    pub version: i32,
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub config: Value,
    pub is_default: bool,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for UserDesktop {
    type Entity = sn_db::entities::user_desktop_configs::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "user_desktop_configs";
    const COLUMNS: &'static [&'static str] = &[
        "user_id",
        "name",
        "description",
        "config",
        "is_default",
        "sort_order",
    ];
    const REQUIRED: &'static [&'static str] = &["user_id", "name", "config"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[("user_id", "users")];
    const SORT_BY_POSITION: bool = true;
}
/// 本人可修改的布局字段。用户归属由会话提供。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserDesktopInput {
    /// 更新前读到的版本，仅用于并发校验。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 按角色配置的桌面与备份上限，角色为空时表示全局默认值。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConfigLimit {
    pub id: Uuid,
    pub role_id: Option<Uuid>,
    pub max_desktop_configs: i32,
    pub max_sync_backups: i32,
    pub max_sync_bytes: i64,
    pub extra: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for ConfigLimit {
    type Entity = sn_db::entities::user_config_limits::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "user_config_limits";
    const COLUMNS: &'static [&'static str] = &[
        "role_id",
        "max_desktop_configs",
        "max_sync_backups",
        "max_sync_bytes",
        "extra",
    ];
    const REQUIRED: &'static [&'static str] = &[];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[("role_id", "roles")];
}
/// 在同一角色范围内更新数量上限、字节数上限及额外配置。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigLimitInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub role_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_desktop_configs: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sync_backups: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sync_bytes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

/// 用于主题展示的分类、启用状态和排序记录。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThemeCategory {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub is_active: bool,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for ThemeCategory {
    type Entity = sn_db::entities::theme_categories::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "theme_categories";
    const COLUMNS: &'static [&'static str] = &["name", "description", "is_active", "sort_order"];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[];
    const SORT_BY_POSITION: bool = true;
}
/// 新建或局部更新主题分类的可写字段。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeCategoryInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 用于归集壁纸的分类及其展示状态。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperCategory {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub is_active: bool,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for WallpaperCategory {
    type Entity = sn_db::entities::wallpaper_categories::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "wallpaper_categories";
    const COLUMNS: &'static [&'static str] = &["name", "description", "is_active", "sort_order"];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[];
    const SORT_BY_POSITION: bool = true;
}
/// 壁纸分类管理可修改的名称、描述、启用状态和顺序。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallpaperCategoryInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 亮色与暗色配置、预览图及所属分类组成的主题记录。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub light_config: Value,
    pub dark_config: Option<Value>,
    pub preview_images: Value,
    pub category_id: Option<Uuid>,
    pub is_active: bool,
    pub sort_order: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for Theme {
    type Entity = sn_db::entities::theme_configs::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "theme_configs";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "light_config",
        "dark_config",
        "preview_images",
        "category_id",
        "is_active",
        "sort_order",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name", "light_config"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[
        ("category_id", "theme_categories"),
        ("created_by", "users"),
        ("updated_by", "users"),
    ];
    const SORT_BY_POSITION: bool = true;
}
/// 主题的写入字段，可选择更新配置、分类和展示状态。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_config: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub dark_config: Option<Option<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_images: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub category_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 统一表示图片、渐变和网页壁纸，资源引用及运行元数据依类型填充。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Wallpaper {
    pub id: Uuid,
    pub wallpaper_type: String,
    pub name: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub url: Option<String>,
    pub css: Option<String>,
    pub source_key: Option<String>,
    pub image_resource_id: Option<Uuid>,
    pub thumbnail_resource_id: Option<Uuid>,
    pub application: Option<Value>,
    pub category_id: Option<Uuid>,
    pub is_active: bool,
    pub sort_order: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for Wallpaper {
    type Entity = sn_db::entities::wallpapers::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "wallpapers";
    const COLUMNS: &'static [&'static str] = &[
        "wallpaper_type",
        "name",
        "description",
        "author",
        "url",
        "css",
        "source_key",
        "image_resource_id",
        "thumbnail_resource_id",
        "application",
        "category_id",
        "is_active",
        "sort_order",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["wallpaper_type", "name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[
        ("image_resource_id", "resources"),
        ("thumbnail_resource_id", "resources"),
        ("category_id", "wallpaper_categories"),
        ("created_by", "users"),
        ("updated_by", "users"),
    ];
    const SORT_BY_POSITION: bool = true;
}
/// 图片或渐变壁纸的输入，实际允许的组合由对应写入入口检查。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallpaperInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub author: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub url: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub css: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub image_resource_id: Option<Option<Uuid>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub category_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 壁纸合集与其公开状态、动态规则和手工成员顺序。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperCollection {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub mode: String,
    pub filter_rules: Value,
    pub enabled: bool,
    pub is_public: bool,
    pub sort_order: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub item_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for WallpaperCollection {
    type Entity = sn_db::entities::wallpaper_collections::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "wallpaper_collections";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "mode",
        "filter_rules",
        "enabled",
        "is_public",
        "sort_order",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] =
        &[("created_by", "users"), ("updated_by", "users")];
    fn project(
        q: &mut sea_orm::sea_query::SelectStatement,
    ) -> &mut sea_orm::sea_query::SelectStatement {
        use sea_orm::sea_query::*;
        use sn_db::entities::{
            wallpaper_collection_items, wallpaper_collections, wallpapers as wallpapers_table,
        };
        q.column((wallpaper_collections::Entity, Asterisk)).expr_as(
            crate::modules::query::array_subquery(
                Query::select()
                    .column((
                        wallpaper_collection_items::Entity,
                        wallpaper_collection_items::Column::WallpaperId,
                    ))
                    .from(wallpaper_collection_items::Entity)
                    .join(
                        JoinType::InnerJoin,
                        wallpapers_table::Entity,
                        Expr::col((wallpapers_table::Entity, wallpapers_table::Column::Id)).eq(
                            Expr::col((
                                wallpaper_collection_items::Entity,
                                wallpaper_collection_items::Column::WallpaperId,
                            )),
                        ),
                    )
                    .and_where(
                        Expr::col((
                            wallpaper_collection_items::Entity,
                            wallpaper_collection_items::Column::CollectionId,
                        ))
                        .eq(Expr::col((
                            wallpaper_collections::Entity,
                            wallpaper_collections::Column::Id,
                        ))),
                    )
                    .and_where(
                        Expr::col((
                            wallpapers_table::Entity,
                            wallpapers_table::Column::DeletedAt,
                        ))
                        .is_null(),
                    )
                    .order_by(
                        (
                            wallpaper_collection_items::Entity,
                            wallpaper_collection_items::Column::SortOrder,
                        ),
                        Order::Asc,
                    )
                    .order_by(
                        (
                            wallpaper_collection_items::Entity,
                            wallpaper_collection_items::Column::WallpaperId,
                        ),
                        Order::Asc,
                    )
                    .to_owned(),
            ),
            Alias::new("item_ids"),
        )
    }
    const SORT_BY_POSITION: bool = true;
}
/// 保存壁纸合集时用于更新展示属性、动态规则及成员关系的字段。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallpaperCollectionInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_rules: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_ids: Option<Vec<Uuid>>,
}
