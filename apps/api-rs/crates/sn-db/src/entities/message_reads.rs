//! 广播消息的个人已读回执的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 以消息和用户的联合主键保存广播消息的个人回执。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "message_reads")]
pub struct Model {
    /// 回执对应的消息标识。
    #[sea_orm(primary_key, auto_increment = false)]
    pub message_id: Uuid,
    /// 关联的本地用户标识。
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: Uuid,
    /// 消息被标记为已读的时间。
    pub read_at: DateTimeWithTimeZone,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 message_id 关联站内消息。
    #[sea_orm(
        belongs_to = "super::messages::Entity",
        from = "Column::MessageId",
        to = "super::messages::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Messages,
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

impl Related<super::messages::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Messages.def()
    }
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
