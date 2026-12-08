//! 用户可选模型及计费策略的 SeaORM 映射。
use sea_orm::entity::prelude::*;

/// 用户可选模型及计费策略。
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "ai_model_policies")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    #[sea_orm(column_type = "Text")]
    pub provider: String,
    #[sea_orm(column_type = "Text")]
    pub model: String,
    #[sea_orm(column_type = "Text", nullable)]
    pub display_name: Option<String>,
    pub enabled: bool,
    pub allow_byok: bool,
    #[sea_orm(column_type = "Decimal(Some((10, 4)))")]
    pub cost_multiplier: Decimal,
    pub sort_order: i32,
    #[sea_orm(column_type = "Text")]
    pub description: String,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}
