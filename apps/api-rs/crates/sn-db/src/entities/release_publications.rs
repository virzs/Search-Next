//! Web 与管理端发布记录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 将 GitHub 发布记录关联到 Web 或管理端组件。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "release_publications")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 发布目标组件，区分 web 与 admin。
    #[sea_orm(column_type = "Text")]
    pub component: String,
    /// 上游 GitHub Release 标识，与组件共同确定发布记录。
    pub github_release_id: i64,
    /// 上游发布标签。
    #[sea_orm(column_type = "Text")]
    pub tag_name: String,
    /// 该记录关联的版本号。
    #[sea_orm(column_type = "Text")]
    pub version: String,
    /// 标题。
    #[sea_orm(column_type = "Text")]
    pub title: String,
    /// 正文内容。
    #[sea_orm(column_type = "Text")]
    pub content: String,
    /// 上游发布页面地址。
    #[sea_orm(column_type = "Text")]
    pub release_url: String,
    /// 上游发布的原始时间。
    pub release_published_at: Option<DateTimeWithTimeZone>,
    /// 对外发布的时间。
    pub published_at: DateTimeWithTimeZone,
    /// 创建记录的用户标识。
    pub created_by: Option<Uuid>,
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
