//! 用户 AI 搜索记录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存一次搜索使用的来源、生成的回答和执行状态。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "ai_search_records")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 关联的本地用户标识。
    pub user_id: Option<Uuid>,
    /// 用户提交的搜索问题。
    #[sea_orm(column_type = "Text")]
    pub query: String,
    /// 检索来源的服务商名称。
    #[sea_orm(column_type = "Text", nullable)]
    pub provider_name: Option<String>,
    /// 此次请求选用的模型名称。
    #[sea_orm(column_type = "Text", nullable)]
    pub model_name: Option<String>,
    /// 生成回答时使用的搜索来源。
    #[sea_orm(column_type = "JsonBinary")]
    pub sources: Json,
    /// 保存的搜索回答。
    #[sea_orm(column_type = "Text", nullable)]
    pub answer: Option<String>,
    /// 当前业务状态。
    #[sea_orm(column_type = "Text")]
    pub status: String,
    /// 处理耗时，单位为毫秒。
    pub latency_ms: Option<i32>,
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
        on_delete = "SetNull"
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
