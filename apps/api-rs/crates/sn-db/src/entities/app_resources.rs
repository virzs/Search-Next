//! 应用当前关联的资源的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 以应用、资源及用途组成复合主键，区分应用文件和预览资源。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "app_resources")]
pub struct Model {
    /// 对应的应用主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub app_id: Uuid,
    /// 关联的文件资源标识。
    #[sea_orm(primary_key, auto_increment = false)]
    pub resource_id: Uuid,
    /// 关联文件的用途。
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub kind: String,
    /// 展示排序值。
    pub sort_order: i32,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 app_id 关联应用目录。
    #[sea_orm(
        belongs_to = "super::apps::Entity",
        from = "Column::AppId",
        to = "super::apps::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Apps,
    /// 通过 resource_id 关联文件资源与图片变体。
    #[sea_orm(
        belongs_to = "super::resources::Entity",
        from = "Column::ResourceId",
        to = "super::resources::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Resources,
}

impl Related<super::apps::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Apps.def()
    }
}

impl Related<super::resources::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Resources.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
