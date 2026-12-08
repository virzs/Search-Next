//! 文件资源与图片变体的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 登记物理对象的位置与媒体元数据，派生文件可追溯到父资源。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "resources")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 对象所属的存储驱动，取 local 或 r2。
    #[sea_orm(column_type = "Text")]
    pub storage_service: String,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 驱动内部定位对象的键。
    #[sea_orm(column_type = "Text")]
    pub object_key: String,
    /// 相对存储目录。
    #[sea_orm(column_type = "Text")]
    pub dir: String,
    /// 文件媒体类型。
    #[sea_orm(column_type = "Text")]
    pub mimetype: String,
    /// 资源内容的字节数。
    pub size_bytes: i64,
    /// 业务记录保存的访问地址。
    #[sea_orm(column_type = "Text")]
    pub url: String,
    /// 图片像素宽度。
    pub width: Option<i32>,
    /// 图片像素高度。
    pub height: Option<i32>,
    /// 从原图读取的可选拍摄元数据。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub exif: Option<Json>,
    /// 派生文件所对应的原资源标识。
    pub parent_resource_id: Option<Uuid>,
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
    /// 对象原始字节的 SHA-256，旧资源可为空。
    #[sea_orm(column_type = "Text", nullable)]
    pub sha256: Option<String>,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 icon_resource_id 反查应用分类。
    #[sea_orm(has_many = "super::app_classifies::Entity")]
    AppClassifies,
    /// 通过 resource_id 反查应用当前关联的资源。
    #[sea_orm(has_many = "super::app_resources::Entity")]
    AppResources,
    /// 通过 resource_id 反查应用版本的包内文件。
    #[sea_orm(has_many = "super::app_version_files::Entity")]
    AppVersionFiles,
    /// 通过 icon_resource_id 反查应用目录。
    #[sea_orm(has_many = "super::apps::Entity")]
    Apps,
    /// 通过 resource_id 反查资源与业务记录的关联。
    #[sea_orm(has_many = "super::resource_associations::Entity")]
    ResourceAssociations,
    /// 通过 parent_resource_id 关联文件资源与图片变体。
    #[sea_orm(
        belongs_to = "Entity",
        from = "Column::ParentResourceId",
        to = "Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    SelfRef,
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

impl Related<super::app_resources::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppResources.def()
    }
}

impl Related<super::app_version_files::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppVersionFiles.def()
    }
}

impl Related<super::apps::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Apps.def()
    }
}

impl Related<super::resource_associations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::ResourceAssociations.def()
    }
}

impl Related<super::app_versions::Entity> for Entity {
    fn to() -> RelationDef {
        super::app_version_files::Relation::AppVersions.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::app_version_files::Relation::Resources.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
