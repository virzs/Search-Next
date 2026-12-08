//! 应用版本的包内文件的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 通过版本和包内相对路径定位资源，两个字段共同组成主键。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "app_version_files")]
pub struct Model {
    /// 文件所属的应用版本。
    #[sea_orm(primary_key, auto_increment = false)]
    pub version_id: Uuid,
    /// 文件在该版本包内的相对路径。
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub relative_path: String,
    /// 关联的文件资源标识。
    pub resource_id: Uuid,
    /// 关联文件的用途。
    #[sea_orm(column_type = "Text")]
    pub kind: String,
    /// 展示排序值。
    pub sort_order: i32,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 version_id 关联应用发布版本。
    #[sea_orm(
        belongs_to = "super::app_versions::Entity",
        from = "Column::VersionId",
        to = "super::app_versions::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    AppVersions,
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

impl ActiveModelBehavior for ActiveModel {}
