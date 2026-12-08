//! 法务文档草稿与发布修订的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存一种法务文档的一次草稿或发布修订。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "legal_documents")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 法务文档类别，区分服务条款与隐私政策。
    #[sea_orm(column_type = "Text")]
    pub doc_type: String,
    /// 当前业务状态。
    #[sea_orm(column_type = "Text")]
    pub status: String,
    /// 标题。
    #[sea_orm(column_type = "JsonBinary")]
    pub title: Json,
    /// 正文内容。
    #[sea_orm(column_type = "JsonBinary")]
    pub content: Json,
    /// 本次修订的变更摘要。
    #[sea_orm(column_type = "Text", nullable)]
    pub change_summary: Option<String>,
    /// 用于判断用户是否已经确认当前协议的版本号。
    pub consent_version: i32,
    /// 是否要求已确认旧版本的用户重新确认。
    pub requires_reconfirmation: bool,
    /// 对外发布的时间。
    pub published_at: Option<DateTimeWithTimeZone>,
    /// 执行发布的用户标识。
    pub published_by: Option<Uuid>,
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
    /// 通过 revision_id 反查用户法务确认记录。
    #[sea_orm(has_many = "super::user_legal_confirmations::Entity")]
    UserLegalConfirmations,
    /// 通过 published_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::PublishedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    Users,
}

impl Related<super::user_legal_confirmations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserLegalConfirmations.def()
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
