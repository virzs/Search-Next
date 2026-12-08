//! 手工壁纸合集的成员的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 在手工合集中关联一张壁纸并记录顺序。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "wallpaper_collection_items")]
pub struct Model {
    /// 所属合集主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub collection_id: Uuid,
    /// 关联的壁纸主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub wallpaper_id: Uuid,
    /// 展示排序值。
    pub sort_order: i32,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 collection_id 关联壁纸合集。
    #[sea_orm(
        belongs_to = "super::wallpaper_collections::Entity",
        from = "Column::CollectionId",
        to = "super::wallpaper_collections::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    WallpaperCollections,
    /// 通过 wallpaper_id 关联壁纸目录。
    #[sea_orm(
        belongs_to = "super::wallpapers::Entity",
        from = "Column::WallpaperId",
        to = "super::wallpapers::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Wallpapers,
}

impl Related<super::wallpaper_collections::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WallpaperCollections.def()
    }
}

impl Related<super::wallpapers::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Wallpapers.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
