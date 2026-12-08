//! 壁纸合集的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存壁纸合集及其动态筛选条件。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "wallpaper_collections")]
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
    /// 合集的选取方式，manual 使用手工成员，dynamic 使用规则。
    #[sea_orm(column_type = "Text")]
    pub mode: String,
    /// 动态合集使用的筛选条件。
    #[sea_orm(column_type = "JsonBinary")]
    pub filter_rules: Json,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 是否允许公开展示。
    pub is_public: bool,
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
    /// 通过 collection_id 反查手工壁纸合集的成员。
    #[sea_orm(has_many = "super::wallpaper_collection_items::Entity")]
    WallpaperCollectionItems,
}

impl Related<super::wallpaper_collection_items::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WallpaperCollectionItems.def()
    }
}

impl Related<super::wallpapers::Entity> for Entity {
    fn to() -> RelationDef {
        super::wallpaper_collection_items::Relation::Wallpapers.def()
    }
    fn via() -> Option<RelationDef> {
        Some(
            super::wallpaper_collection_items::Relation::WallpaperCollections
                .def()
                .rev(),
        )
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
