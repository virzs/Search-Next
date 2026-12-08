//! 站内消息的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 收件人为空时向全员广播，否则记录定向消息。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "messages")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 定向消息的接收者，为空时面向全体用户广播。
    pub user_id: Option<Uuid>,
    /// 标题。
    #[sea_orm(column_type = "Text")]
    pub title: String,
    /// 正文内容。
    #[sea_orm(column_type = "Text")]
    pub content: String,
    /// 消息类型。
    #[sea_orm(column_type = "Text")]
    pub msg_type: String,
    /// 业务数据的 JSON 内容。
    #[sea_orm(column_type = "JsonBinary")]
    pub payload: Json,
    /// 定向消息的已读状态，广播消息按用户记录回执。
    pub is_read: bool,
    /// 消息被标记为已读的时间。
    pub read_at: Option<DateTimeWithTimeZone>,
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
    /// 通过 message_id 反查广播消息的个人已读回执。
    #[sea_orm(has_many = "super::message_reads::Entity")]
    MessageReads,
    /// 通过 user_id 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UserId",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    Users,
}

impl Related<super::message_reads::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::MessageReads.def()
    }
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        super::message_reads::Relation::Users.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::message_reads::Relation::Messages.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
