//! 用户桌面备份的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存属于一个用户的一版桌面备份、大小及插件摘要。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "user_data_syncs")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 关联的本地用户标识。
    pub user_id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 业务数据的 JSON 内容。
    #[sea_orm(column_type = "JsonBinary")]
    pub payload: Json,
    /// 备份负载的字节数。
    pub byte_size: i64,
    /// 备份中的条目数。
    pub item_count: i32,
    /// 备份中引用的应用及出现次数。
    #[sea_orm(column_type = "JsonBinary")]
    pub plugin_summary: Json,
    /// 创建该版同步快照的时间。
    pub last_synced_at: DateTimeWithTimeZone,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
    /// 最近一次更新记录的时间。
    pub updated_at: DateTimeWithTimeZone,
    /// 软删除时间，NULL 表示记录仍然有效。
    pub deleted_at: Option<DateTimeWithTimeZone>,
    /// 规范化快照的 SHA-256，旧记录在重复同步时补齐。
    #[sea_orm(column_type = "Text", nullable)]
    pub content_hash: Option<String>,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 user_id 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UserId",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Users,
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
