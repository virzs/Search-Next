//! 定义应用、分类、版本及合集的读写模型，并声明通用持久化层允许修改的列与外键。

use crate::modules::tabs::prelude::*;

/// 应用分类与可选父分类、图标资源的关系。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppClassify {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub icon_resource_id: Option<Uuid>,
    pub parent_id: Option<Uuid>,
    pub enabled: bool,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for AppClassify {
    type Entity = sn_db::entities::app_classifies::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "app_classifies";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "icon_resource_id",
        "parent_id",
        "enabled",
        "sort_order",
    ];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[
        ("icon_resource_id", "resources"),
        ("parent_id", "app_classifies"),
    ];
    const SORT_BY_POSITION: bool = true;
}
/// 分类写入字段，父分类和图标引用支持显式清空。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppClassifyInput {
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
    pub icon_resource_id: Option<Option<Uuid>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub parent_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 应用的当前发布配置与运营属性。版本和资源关系通过主键关联。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct App {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub entry_file_name: String,
    pub dir: Option<String>,
    pub icon_resource_id: Option<Uuid>,
    pub classify_id: Option<Uuid>,
    pub enabled: bool,
    pub version: Option<String>,
    pub source_type: String,
    pub package_name: Option<String>,
    pub package_source_name: Option<String>,
    pub active_version_id: Option<Uuid>,
    pub entry_url: Option<String>,
    pub icon_url: Option<String>,
    pub screenshots: Value,
    pub config_snapshot: Option<Value>,
    pub author: Option<String>,
    pub size_configs: Value,
    pub default_size_id: String,
    pub support_icon_mode: bool,
    pub support_app_mode: bool,
    pub app_icon: Option<Value>,
    pub app_icon_url: Option<String>,
    pub page_paths: Option<Value>,
    pub tags: Vec<String>,
    pub sort_order: i32,
    pub settings_schema: Value,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub file_ids: Vec<Uuid>,
    pub preview_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for App {
    type Entity = sn_db::entities::apps::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "apps";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "entry_file_name",
        "dir",
        "icon_resource_id",
        "classify_id",
        "enabled",
        "version",
        "source_type",
        "package_name",
        "package_source_name",
        "active_version_id",
        "entry_url",
        "icon_url",
        "screenshots",
        "config_snapshot",
        "author",
        "size_configs",
        "default_size_id",
        "support_icon_mode",
        "support_app_mode",
        "app_icon",
        "app_icon_url",
        "page_paths",
        "tags",
        "sort_order",
        "settings_schema",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[
        ("icon_resource_id", "resources"),
        ("classify_id", "app_classifies"),
        ("created_by", "users"),
        ("updated_by", "users"),
    ];
    fn project(
        q: &mut sea_orm::sea_query::SelectStatement,
    ) -> &mut sea_orm::sea_query::SelectStatement {
        use sea_orm::sea_query::*;
        use sn_db::entities::{app_resources, apps as apps_table, resources as resources_table};
        q.column((apps_table::Entity, Asterisk))
            .expr_as(
                crate::modules::query::array_subquery(
                    Query::select()
                        .column((app_resources::Entity, app_resources::Column::ResourceId))
                        .from(app_resources::Entity)
                        .join(
                            JoinType::InnerJoin,
                            resources_table::Entity,
                            Expr::col((resources_table::Entity, resources_table::Column::Id)).eq(
                                Expr::col((
                                    app_resources::Entity,
                                    app_resources::Column::ResourceId,
                                )),
                            ),
                        )
                        .and_where(
                            Expr::col((app_resources::Entity, app_resources::Column::AppId))
                                .eq(Expr::col((apps_table::Entity, apps_table::Column::Id))),
                        )
                        .and_where(
                            Expr::col((app_resources::Entity, app_resources::Column::Kind))
                                .eq(crate::modules::query::literal("file")),
                        )
                        .and_where(
                            Expr::col((
                                resources_table::Entity,
                                resources_table::Column::DeletedAt,
                            ))
                            .is_null(),
                        )
                        .order_by(
                            (app_resources::Entity, app_resources::Column::SortOrder),
                            Order::Asc,
                        )
                        .order_by(
                            (app_resources::Entity, app_resources::Column::ResourceId),
                            Order::Asc,
                        )
                        .to_owned(),
                ),
                Alias::new("file_ids"),
            )
            .expr_as(
                crate::modules::query::array_subquery(
                    Query::select()
                        .column((app_resources::Entity, app_resources::Column::ResourceId))
                        .from(app_resources::Entity)
                        .join(
                            JoinType::InnerJoin,
                            resources_table::Entity,
                            Expr::col((resources_table::Entity, resources_table::Column::Id)).eq(
                                Expr::col((
                                    app_resources::Entity,
                                    app_resources::Column::ResourceId,
                                )),
                            ),
                        )
                        .and_where(
                            Expr::col((app_resources::Entity, app_resources::Column::AppId))
                                .eq(Expr::col((apps_table::Entity, apps_table::Column::Id))),
                        )
                        .and_where(
                            Expr::col((app_resources::Entity, app_resources::Column::Kind))
                                .eq(crate::modules::query::literal("preview")),
                        )
                        .and_where(
                            Expr::col((
                                resources_table::Entity,
                                resources_table::Column::DeletedAt,
                            ))
                            .is_null(),
                        )
                        .order_by(
                            (app_resources::Entity, app_resources::Column::SortOrder),
                            Order::Asc,
                        )
                        .order_by(
                            (app_resources::Entity, app_resources::Column::ResourceId),
                            Order::Asc,
                        )
                        .to_owned(),
                ),
                Alias::new("preview_ids"),
            )
    }
    const SORT_BY_POSITION: bool = true;
}
/// 管理端可修改的应用字段，文件及预览 ID 用于同步中间表。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub dir: Option<Option<String>>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_file_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub icon_resource_id: Option<Option<Uuid>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub classify_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub version: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub entry_url: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub icon_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshots: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub author: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_configs: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_size_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_icon_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_app_mode: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub app_icon: Option<Option<Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub app_icon_url: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub page_paths: Option<Option<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_ids: Option<Vec<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_ids: Option<Vec<Uuid>>,
}

/// 已安装版本的清单快照与资源入口，可在发布时恢复为当前配置。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppVersion {
    pub id: Uuid,
    pub app_id: Uuid,
    pub name: String,
    pub version: String,
    pub package_name: String,
    pub package_key: String,
    pub package_url: String,
    pub entry_file_name: String,
    pub entry_url: String,
    pub icon_url: Option<String>,
    pub app_icon: Option<Value>,
    pub app_icon_url: Option<String>,
    pub page_paths: Option<Value>,
    pub screenshots: Value,
    pub active: bool,
    pub config_snapshot: Value,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for AppVersion {
    type Entity = sn_db::entities::app_versions::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "app_versions";
    const COLUMNS: &'static [&'static str] = &[
        "app_id",
        "name",
        "version",
        "package_name",
        "package_key",
        "package_url",
        "entry_file_name",
        "entry_url",
        "icon_url",
        "app_icon",
        "app_icon_url",
        "page_paths",
        "screenshots",
        "active",
        "config_snapshot",
        "created_by",
    ];
    const REQUIRED: &'static [&'static str] = &[
        "app_id",
        "name",
        "version",
        "package_name",
        "package_key",
        "package_url",
        "entry_file_name",
        "entry_url",
    ];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] =
        &[("app_id", "apps"), ("created_by", "users")];
}

/// 应用合集的展示状态、筛选规则及手工成员 ID。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppCollection {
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
impl Record for AppCollection {
    type Entity = sn_db::entities::app_collections::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "app_collections";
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
        use sn_db::entities::{app_collection_items, app_collections, apps as apps_table};
        q.column((app_collections::Entity, Asterisk)).expr_as(
            crate::modules::query::array_subquery(
                Query::select()
                    .column((
                        app_collection_items::Entity,
                        app_collection_items::Column::AppId,
                    ))
                    .from(app_collection_items::Entity)
                    .join(
                        JoinType::InnerJoin,
                        apps_table::Entity,
                        Expr::col((apps_table::Entity, apps_table::Column::Id)).eq(Expr::col((
                            app_collection_items::Entity,
                            app_collection_items::Column::AppId,
                        ))),
                    )
                    .and_where(
                        Expr::col((
                            app_collection_items::Entity,
                            app_collection_items::Column::CollectionId,
                        ))
                        .eq(Expr::col((
                            app_collections::Entity,
                            app_collections::Column::Id,
                        ))),
                    )
                    .and_where(
                        Expr::col((apps_table::Entity, apps_table::Column::DeletedAt)).is_null(),
                    )
                    .order_by(
                        (
                            app_collection_items::Entity,
                            app_collection_items::Column::SortOrder,
                        ),
                        Order::Asc,
                    )
                    .order_by(
                        (
                            app_collection_items::Entity,
                            app_collection_items::Column::AppId,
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
/// 保存应用合集的输入。指定成员列表时按传入顺序维护关系。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppCollectionInput {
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
