//! 用户法务确认记录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 按用户及文档类别保存确认版本、次数与来源。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "user_legal_confirmations")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 关联的本地用户标识。
    pub user_id: Uuid,
    /// 已确认的协议类型。
    #[sea_orm(column_type = "Text")]
    pub doc_type: String,
    /// 用户确认的文档修订标识。
    pub revision_id: Uuid,
    /// 用于判断用户是否已经确认当前协议的版本号。
    pub consent_version: i32,
    /// 首次确认时间。
    pub first_confirmed_at: DateTimeWithTimeZone,
    /// 最近确认时间。
    pub last_confirmed_at: DateTimeWithTimeZone,
    /// 已记录的确认次数。
    pub confirmation_count: i32,
    /// 首次确认时的业务入口。
    #[sea_orm(column_type = "Text")]
    pub first_source: String,
    /// 最近确认时的业务入口。
    #[sea_orm(column_type = "Text")]
    pub last_source: String,
    /// 确认时使用的语言。
    #[sea_orm(column_type = "Text")]
    pub locale: String,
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
    /// 通过 revision_id 关联法务文档草稿与发布修订。
    #[sea_orm(
        belongs_to = "super::legal_documents::Entity",
        from = "Column::RevisionId",
        to = "super::legal_documents::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    LegalDocuments,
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

impl Related<super::legal_documents::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::LegalDocuments.def()
    }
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
