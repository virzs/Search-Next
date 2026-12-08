//! 用户积分流水的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 记录一次积分变动量、变动后余额和原因。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "integral_logs")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 关联的本地用户标识。
    pub user_id: Uuid,
    /// 有符号的积分变动量。
    pub delta: i32,
    /// 完成本次业务后的积分余额。
    pub balance_after: i32,
    /// 积分变动原因。
    #[sea_orm(column_type = "Text")]
    pub reason: String,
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

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
