//! 应用目录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存应用当前的展示和运行配置，通过 active_version_id 关联生效版本。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "apps")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 包内入口文件名。
    #[sea_orm(column_type = "Text")]
    pub entry_file_name: String,
    /// 相对存储目录。
    #[sea_orm(column_type = "Text", nullable)]
    pub dir: Option<String>,
    /// 图标对应的资源标识。
    pub icon_resource_id: Option<Uuid>,
    /// 所属分类标识。
    pub classify_id: Option<Uuid>,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 该记录关联的版本号。
    #[sea_orm(column_type = "Text", nullable)]
    pub version: Option<String>,
    /// 应用来源，区分普通应用与应用包。
    #[sea_orm(column_type = "Text")]
    pub source_type: String,
    /// 清单声明的应用包标识。
    #[sea_orm(column_type = "Text", nullable)]
    pub package_name: Option<String>,
    /// 上传包的原始文件名。
    #[sea_orm(column_type = "Text", nullable)]
    pub package_source_name: Option<String>,
    /// 当前生效的应用版本标识。
    pub active_version_id: Option<Uuid>,
    /// 当前版本入口文件的访问地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub entry_url: Option<String>,
    /// 图标资源的访问地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub icon_url: Option<String>,
    /// 应用包声明的截图资料。
    #[sea_orm(column_type = "JsonBinary")]
    pub screenshots: Json,
    /// 安装或发布时保留的清单快照。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub config_snapshot: Option<Json>,
    /// 内容作者。
    #[sea_orm(column_type = "Text", nullable)]
    pub author: Option<String>,
    /// 支持的桌面尺寸规格。
    #[sea_orm(column_type = "JsonBinary")]
    pub size_configs: Json,
    /// 默认桌面尺寸的标识。
    #[sea_orm(column_type = "Text")]
    pub default_size_id: String,
    /// 是否提供图标展示模式。
    pub support_icon_mode: bool,
    /// 是否提供应用展示模式。
    pub support_app_mode: bool,
    /// 应用模式使用的图标配置。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub app_icon: Option<Json>,
    /// 应用模式的图标地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub app_icon_url: Option<String>,
    /// 应用内部页面路径。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub page_paths: Option<Json>,
    /// 用于展示或筛选的标签集合。
    #[sea_orm(column_type = "Array(RcOrArc::new(ColumnType::Text))")]
    pub tags: Vec<String>,
    /// 展示排序值。
    pub sort_order: i32,
    /// 应用向用户提供的设置结构。
    #[sea_orm(column_type = "JsonBinary")]
    pub settings_schema: Json,
    /// 创建记录的用户标识。
    pub created_by: Option<Uuid>,
    /// 最近更新记录的用户标识。
    pub updated_by: Option<Uuid>,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
    /// 最近一次更新记录的时间。
    pub updated_at: DateTimeWithTimeZone,
    /// 软删除时间，NULL 表示记录仍然有效。
    pub deleted_at: Option<DateTimeWithTimeZone>,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 classify_id 关联应用分类。
    #[sea_orm(
        belongs_to = "super::app_classifies::Entity",
        from = "Column::ClassifyId",
        to = "super::app_classifies::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    AppClassifies,
    /// 通过 app_id 反查手工应用合集的成员。
    #[sea_orm(has_many = "super::app_collection_items::Entity")]
    AppCollectionItems,
    /// 通过 app_id 反查应用当前关联的资源。
    #[sea_orm(has_many = "super::app_resources::Entity")]
    AppResources,
    /// 通过 active_version_id 关联应用发布版本。
    #[sea_orm(
        belongs_to = "super::app_versions::Entity",
        from = "Column::ActiveVersionId",
        to = "super::app_versions::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    AppVersions,
    /// 通过 icon_resource_id 关联文件资源与图片变体。
    #[sea_orm(
        belongs_to = "super::resources::Entity",
        from = "Column::IconResourceId",
        to = "super::resources::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    Resources,
    /// 通过 created_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::CreatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    CreatedBy,
    /// 通过 updated_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UpdatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    UpdatedBy,
}

impl Related<super::app_classifies::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppClassifies.def()
    }
}

impl Related<super::app_collection_items::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppCollectionItems.def()
    }
}

impl Related<super::app_resources::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppResources.def()
    }
}

impl Related<super::app_versions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppVersions.def()
    }
}

impl Related<super::resources::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Resources.def()
    }
}

impl Related<super::app_collections::Entity> for Entity {
    fn to() -> RelationDef {
        super::app_collection_items::Relation::AppCollections.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::app_collection_items::Relation::Apps.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
