//! 系统公告的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存公告内容、投放标识与可展示的时间范围。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "system_notices")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 公告投放范围的标识。
    #[sea_orm(column_type = "Text")]
    pub notice_key: String,
    /// 标题。
    #[sea_orm(column_type = "Text")]
    pub title: String,
    /// 正文内容。
    #[sea_orm(column_type = "Text")]
    pub content: String,
    /// 封面资料。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub cover: Option<Json>,
    /// 开始展示公告的时间。
    pub effective_start: Option<DateTimeWithTimeZone>,
    /// 结束展示公告的时间。
    pub effective_end: Option<DateTimeWithTimeZone>,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 来源标识，用于区分或匹配外部内容。
    #[sea_orm(column_type = "Text", nullable)]
    pub source_key: Option<String>,
    /// 原始来源地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub source_url: Option<String>,
    /// 创建记录的用户标识。
    pub created_by: Uuid,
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
    /// 通过 created_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::CreatedBy",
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
