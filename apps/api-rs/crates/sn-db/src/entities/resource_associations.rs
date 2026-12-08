//! 资源与业务记录的关联的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 用目标类型与目标主键记录资源被哪个业务对象引用。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "resource_associations")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 关联的文件资源标识。
    pub resource_id: Uuid,
    /// 引用资源的业务实体类型。
    #[sea_orm(column_type = "Text")]
    pub target_type: String,
    /// 引用资源的业务记录主键。
    pub target_id: Uuid,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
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

impl Related<super::resources::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Resources.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
