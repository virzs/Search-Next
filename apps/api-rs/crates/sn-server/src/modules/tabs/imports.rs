//! 为网站和搜索引擎提供带版本的导入导出格式、逐行报告及可恢复软删除记录的幂等匹配。
use crate::modules::query as pg;
use sea_orm::sea_query::ExprTrait;
use sea_orm::sea_query::{Func, Keyword, Query, SimpleExpr};

use super::prelude::*;
/// 附有格式版本、内容类型和导出时间的记录集合。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportBundle<T> {
    pub schema_version: u32,
    #[serde(rename = "type")]
    pub kind: String,
    pub exported_at: DateTime<Utc>,
    pub items: Vec<T>,
}
impl<T> ExportBundle<T> {
    /// 为本次导出的内容生成类型与版本元数据。
    pub fn new(kind: &str, items: Vec<T>) -> Self {
        Self {
            schema_version: 1,
            kind: kind.into(),
            exported_at: Utc::now(),
            items,
        }
    }
}
/// 在逐行处理前验证类型和版本的导入包。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportBundle {
    pub schema_version: Option<u32>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(rename = "exportedAt")]
    pub _exported_at: Option<DateTime<Utc>>,
    #[validate(length(max = 10000))]
    pub items: Vec<Value>,
}
impl ImportBundle {
    /// 确认导入类型和版本与当前接口兼容，允许省略版本的初版格式。
    pub fn check(&self, kind: &str) -> Result<(), AppError> {
        if self.schema_version.unwrap_or(1) != 1 || self.kind.as_ref().is_some_and(|k| k != kind) {
            return Err(bad("导入包类型或版本无效"));
        }
        Ok(())
    }
}
/// 一条失败记录的位置、匹配键和可展示的原因。
#[derive(Serialize, ToSchema)]
pub struct RowError {
    row: usize,
    key: String,
    message: String,
}
/// 汇总创建、更新、恢复与失败的数量，并保留逐行错误。
#[derive(Serialize, ToSchema, Default)]
pub struct ImportReport {
    pub total: usize,
    pub created: usize,
    pub updated: usize,
    pub restored: usize,
    pub failed: usize,
    errors: Vec<RowError>,
}
/// 成功导入单条记录后实际执行的新增、更新或恢复动作。
pub enum Action {
    Created,
    Updated,
    Restored,
}
impl ImportReport {
    /// 将单行结果计入统计，失败时保留该行的标识与原因。
    pub fn record(&mut self, key: &str, result: Result<Action, AppError>) {
        self.total += 1;
        match result {
            Ok(Action::Created) => self.created += 1,
            Ok(Action::Updated) => self.updated += 1,
            Ok(Action::Restored) => self.restored += 1,
            Err(error) => {
                self.failed += 1;
                let message = match error {
                    AppError::BadRequest(m)
                    | AppError::ValidationError(m)
                    | AppError::Conflict(m) => m,
                    AppError::NotFound => "关联记录不存在".into(),
                    _ => "本行写入失败".into(),
                };
                self.errors.push(RowError {
                    row: self.total,
                    key: key.into(),
                    message,
                });
            }
        }
    }
}
/// 按业务键锁定候选行，优先匹配活跃记录，再考虑恢复已有软删除记录。
pub async fn target<R: Record>(
    db: &mut sqlx::PgConnection,
    column: &'static str,
    key: &str,
    caseless: bool,
) -> Result<(Option<Uuid>, Action), AppError> {
    let field = Expr::col(Alias::new(column));
    let condition = if caseless {
        Func::lower(field).eq(Func::lower(key))
    } else {
        field.eq(key)
    };
    let existing: Option<(Uuid, bool)> = pg::build(
        Query::select()
            .column(Alias::new("id"))
            .expr(Expr::col(Alias::new("deleted_at")).is_not_null())
            .from(R::Entity::default())
            .and_where(condition)
            .order_by_expr(Expr::col(Alias::new("deleted_at")).is_null(), Order::Desc)
            .order_by(Alias::new("updated_at"), Order::Desc)
            .order_by(Alias::new("id"), Order::Asc)
            .limit(1)
            .lock_exclusive(),
    )
    .optional(&mut *db)
    .await?;
    match existing {
        Some((id, true)) => {
            pg::build(
                Query::update()
                    .table(R::Entity::default())
                    .value(Alias::new("deleted_at"), SimpleExpr::Keyword(Keyword::Null))
                    .and_where(Expr::col(Alias::new("id")).eq(id)),
            )
            .execute(db)
            .await?;
            Ok((Some(id), Action::Restored))
        }
        Some((id, false)) => Ok((Some(id), Action::Updated)),
        None => Ok((None, Action::Created)),
    }
}
