//! ComfyUI 图像生成任务的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 记录一次生成任务的输入、生命周期和中继返回的结果。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "ai_comfy_jobs")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 关联的本地用户标识。
    pub user_id: Option<Uuid>,
    /// 图像生成任务类型。
    #[sea_orm(column_type = "Text")]
    pub job_type: String,
    /// 任务状态，从排队或运行进入完成或失败。
    #[sea_orm(column_type = "Text")]
    pub status: String,
    /// 提交给生成任务的输入。
    #[sea_orm(column_type = "JsonBinary")]
    pub prompt_payload: Json,
    /// 中继回报的生成结果。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub result_payload: Option<Json>,
    /// 失败时记录的诊断信息。
    #[sea_orm(column_type = "Text", nullable)]
    pub error_message: Option<String>,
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
