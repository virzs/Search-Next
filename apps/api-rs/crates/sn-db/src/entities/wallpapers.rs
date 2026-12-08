//! 壁纸目录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 按壁纸类型保存原图与缩略图引用、渐变样式或网页运行元数据。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "wallpapers")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 壁纸类型，区分图片、渐变和网页应用。
    #[sea_orm(column_type = "Text")]
    pub wallpaper_type: String,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 内容作者。
    #[sea_orm(column_type = "Text", nullable)]
    pub author: Option<String>,
    /// 业务记录保存的访问地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub url: Option<String>,
    /// 渐变壁纸的 CSS 值。
    #[sea_orm(column_type = "Text", nullable)]
    pub css: Option<String>,
    /// 来源标识，用于区分或匹配外部内容。
    #[sea_orm(column_type = "Text", nullable)]
    pub source_key: Option<String>,
    /// 原始图片资源标识。
    pub image_resource_id: Option<Uuid>,
    /// 派生缩略图的资源标识。
    pub thumbnail_resource_id: Option<Uuid>,
    /// 网页壁纸当前修订的运行元数据。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub application: Option<Json>,
    /// 内容所属的分类。
    pub category_id: Option<Uuid>,
    /// 当前是否启用。
    pub is_active: bool,
    /// 展示排序值。
    pub sort_order: i32,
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
    /// 通过 image_resource_id 关联文件资源与图片变体。
    #[sea_orm(
        belongs_to = "super::resources::Entity",
        from = "Column::ImageResourceId",
        to = "super::resources::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    ImageResource,
    /// 通过 thumbnail_resource_id 关联文件资源与图片变体。
    #[sea_orm(
        belongs_to = "super::resources::Entity",
        from = "Column::ThumbnailResourceId",
        to = "super::resources::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    ThumbnailResource,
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
    /// 通过 category_id 关联壁纸分类。
    #[sea_orm(
        belongs_to = "super::wallpaper_categories::Entity",
        from = "Column::CategoryId",
        to = "super::wallpaper_categories::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    WallpaperCategories,
    /// 通过 wallpaper_id 反查手工壁纸合集的成员。
    #[sea_orm(has_many = "super::wallpaper_collection_items::Entity")]
    WallpaperCollectionItems,
}

impl Related<super::wallpaper_categories::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WallpaperCategories.def()
    }
}

impl Related<super::wallpaper_collection_items::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WallpaperCollectionItems.def()
    }
}

impl Related<super::wallpaper_collections::Entity> for Entity {
    fn to() -> RelationDef {
        super::wallpaper_collection_items::Relation::WallpaperCollections.def()
    }
    fn via() -> Option<RelationDef> {
        Some(
            super::wallpaper_collection_items::Relation::Wallpapers
                .def()
                .rev(),
        )
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
