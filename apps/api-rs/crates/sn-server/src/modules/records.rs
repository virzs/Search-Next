//! 写入字段和表名由静态 Record 定义，数据使用 SQL 绑定参数。
//! 为类型化记录提供查询、部分更新与软删除，供 Tabs 和 AI 模块复用。
use super::query as pg;
use crate::{
    AppState,
    modules::{Api, Tx, bad},
};
use axum::Json;
use sea_orm::{
    ColumnTrait, EntityTrait,
    sea_query::{
        Alias, Asterisk, ColumnType, Expr, Keyword, Order, Query, SelectStatement, SimpleExpr,
    },
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use sn_core::{error::AppError, new_id};
use sn_db::orm::SoftDeleteEntity;
use sqlx::{FromRow, PgConnection, postgres::PgRow};
use uuid::Uuid;

/// 声明记录的表名、可写列、必填列、排序和外键。通用 SQL 通过这些静态定义选择标识符。
pub(super) trait Record: for<'r> FromRow<'r, PgRow> + Send + Unpin {
    /// 决定真实表名、列类型和软删除条件的 SeaORM 实体。
    type Entity: SoftDeleteEntity;
    /// 给记录及其中间表关联提供同一个数据库主键。
    fn id(&self) -> Uuid;
    /// SQL 中的表名，由具体记录类型声明。
    const TABLE: &'static str;
    /// 新建及部分更新时允许出现在写入语句中的列。
    const COLUMNS: &'static [&'static str];
    /// 新建时必须提供、更新时不能清空的列。
    const REQUIRED: &'static [&'static str];
    /// 需要检查活跃目标的外键列与目标表。
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)];
    /// 在同一个查询中完成 DTO 投影，派生字段可通过相关子查询取得。
    fn project(q: &mut SelectStatement) -> &mut SelectStatement {
        q.column((Self::Entity::default(), Asterisk))
    }
    /// 有显式展示顺序的类型使用 sort_order，其余类型按创建时间倒序。
    const SORT_BY_POSITION: bool = false;
    fn order(q: &mut SelectStatement) {
        let (column, order) = if Self::SORT_BY_POSITION {
            ("sort_order", Order::Asc)
        } else {
            ("created_at", Order::Desc)
        };
        q.order_by((Self::Entity::default(), Alias::new(column)), order)
            .order_by(
                (Self::Entity::default(), Alias::new("id")),
                if Self::SORT_BY_POSITION {
                    Order::Asc
                } else {
                    Order::Desc
                },
            );
    }
}
/// 区分 JSON 字段缺失与显式 null，允许部分更新清空可空列。
pub(super) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
/// 经字段名转换后的写入数据，进入 SQL 前仍须通过 Record 的列白名单。
pub(super) type Fields = Map<String, Value>;
/// 将输入映射为数据库列名，保留调用方实际提供的字段。
pub(super) fn fields(input: impl Serialize) -> Result<Fields, AppError> {
    let Value::Object(data) = serde_json::to_value(input).map_err(|_| AppError::Internal)? else {
        return Err(AppError::Internal);
    };
    Ok(data
        .into_iter()
        .map(|(k, v)| {
            let mut column = String::new();
            for c in k.chars() {
                if c.is_ascii_uppercase() {
                    column.push('_');
                }
                column.push(c.to_ascii_lowercase());
            }
            (column, v)
        })
        .collect())
}
/// 开启事务并获取指定名称的咨询锁，同类写入共享该锁。
pub(super) async fn locked<'a>(state: &'a AppState, key: &str) -> Result<Tx<'a>, AppError> {
    let mut tx = state.db.pool.begin().await?;
    lock(&mut tx, key).await?;
    Ok(tx)
}
/// 在已有事务上取得名称对应的事务级锁，提交或回滚时自动释放。
pub(super) async fn lock(db: &mut PgConnection, key: &str) -> Result<(), AppError> {
    // 按业务名称派生相同的 PostgreSQL 事务锁键，覆盖尚不存在、无法直接加行锁的记录。
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,5152004))")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}
/// 检查引用的记录仍处于活跃状态，避免新关系指向软删除行。
pub(super) async fn active(
    db: &mut PgConnection,
    table: &'static str,
    id: Uuid,
) -> Result<(), AppError> {
    pg::build(
        Query::select()
            .column(Alias::new("id"))
            .from(Alias::new(table))
            .and_where(Expr::col(Alias::new("id")).eq(id))
            .and_where(Expr::col(Alias::new("deleted_at")).is_null())
            .lock_shared(),
    )
    .scalar::<Uuid>(db)
    .await?;
    Ok(())
}

/// 构建尚未指定投影的活跃记录查询，分页计数与数据页可共用相同条件。
pub(super) fn select<R: Record>() -> SelectStatement {
    Query::select()
        .from(R::Entity::default())
        .and_where(R::Entity::active_condition())
        .to_owned()
}

/// 在调用方的连接或事务中按主键加载业务投影。
pub(super) async fn get<R: Record>(db: &mut PgConnection, id: Uuid) -> Result<R, AppError> {
    let mut q = select::<R>();
    q.and_where(Expr::col(Alias::new("id")).eq(id));
    Ok(pg::build(R::project(&mut q)).one(db).await?)
}
/// 从共享池读取指定记录，将查询结果包装为 JSON。
pub(super) async fn detail<R: Record>(state: &AppState, id: Uuid) -> Api<R> {
    Ok(Json(get(&mut *state.db.pool.acquire().await?, id).await?))
}
/// 根据是否提供 ID 选择新建或更新，创建时使用 UUIDv7。
pub(super) async fn save<R: Record>(
    db: &mut PgConnection,
    id: Option<Uuid>,
    data: Fields,
    actor: Option<Uuid>,
) -> Result<R, AppError> {
    save_id::<R>(db, id.unwrap_or_else(new_id), id.is_none(), data, actor).await
}
/// 按白名单写入指定主键。校验必填值及活跃外键后，将 JSON 数据作为绑定参数传入 SQL。
pub(super) async fn save_id<R: Record>(
    db: &mut PgConnection,
    row_id: Uuid,
    create: bool,
    mut data: Fields,
    actor: Option<Uuid>,
) -> Result<R, AppError> {
    if let Some(actor) = actor {
        if create && R::COLUMNS.contains(&"created_by") {
            data.insert("created_by".into(), json!(actor));
        }
        if R::COLUMNS.contains(&"updated_by") {
            data.insert("updated_by".into(), json!(actor));
        }
    }
    for &name in R::REQUIRED {
        let v = data.get(name);
        if (create && v.is_none())
            || v.is_some_and(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()))
        {
            return Err(AppError::BadRequest(format!("字段 {name} 不能为空")));
        }
    }
    let mut values = Vec::with_capacity(data.len());
    for (name, value) in &data {
        if !R::COLUMNS.contains(&name.as_str()) {
            return Err(AppError::Internal);
        }
        let column = name
            .parse::<<R::Entity as EntityTrait>::Column>()
            .map_err(|_| AppError::Internal)?;
        let expression = field_value(column.def().get_column_type(), value)?;
        values.push((column, expression));
    }
    for &(name, table) in R::FOREIGN_KEYS {
        if let Some(v) = data.get(name).and_then(Value::as_str) {
            active(db, table, v.parse().map_err(|_| bad("关联 ID 无效"))?).await?;
        }
    }
    if create {
        if values.is_empty() {
            return Err(bad("缺少创建数据"));
        }
        let id_col = "id"
            .parse::<<R::Entity as EntityTrait>::Column>()
            .map_err(|_| AppError::Internal)?;
        values.push((id_col, Expr::value(row_id)));
        let (cols, expressions): (Vec<_>, Vec<_>) = values.into_iter().unzip();
        pg::build(
            Query::insert()
                .into_table(R::Entity::default())
                .columns(cols)
                .values_panic(expressions),
        )
        .execute(&mut *db)
        .await?;
    } else if !values.is_empty() {
        pg::build(
            Query::update()
                .table(R::Entity::default())
                .values(values)
                .and_where(Expr::col(Alias::new("id")).eq(row_id))
                .and_where(R::Entity::active_condition()),
        )
        .execute(&mut *db)
        .await?;
    }
    get(db, row_id).await
}
/// 在事务内软删除指定记录，将其从后续活跃查询中排除。
pub(super) async fn remove<R: Record>(db: &mut PgConnection, id: Uuid) -> Result<(), AppError> {
    pg::build(
        Query::update()
            .table(R::Entity::default())
            .value(Alias::new("deleted_at"), Expr::current_timestamp())
            .and_where(Expr::col(Alias::new("id")).eq(id))
            .and_where(R::Entity::active_condition())
            .returning_col(Alias::new("id")),
    )
    .scalar::<Uuid>(db)
    .await?;
    Ok(())
}

/// DTO 已区分省略与显式清空；按实体列类型生成参数，JSONB 对象和文本数组保留原类型。
fn field_value(ty: &ColumnType, value: &Value) -> Result<SimpleExpr, AppError> {
    if value.is_null() {
        return Ok(SimpleExpr::Keyword(Keyword::Null));
    }
    fn decode<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, AppError> {
        serde_json::from_value(v.clone()).map_err(|_| bad("字段值与数据库类型不符"))
    }
    Ok(match ty {
        ColumnType::Text | ColumnType::String(_) => Expr::value(decode::<String>(value)?),
        ColumnType::Uuid => Expr::value(decode::<Uuid>(value)?),
        ColumnType::Integer => Expr::value(decode::<i32>(value)?),
        ColumnType::SmallInteger => Expr::value(decode::<i16>(value)?),
        ColumnType::BigInteger => Expr::value(decode::<i64>(value)?),
        ColumnType::Boolean => Expr::value(decode::<bool>(value)?),
        ColumnType::Double => Expr::value(decode::<f64>(value)?),
        ColumnType::Decimal(_) => Expr::value(decode::<rust_decimal::Decimal>(value)?),
        ColumnType::TimestampWithTimeZone => {
            Expr::value(decode::<chrono::DateTime<chrono::Utc>>(value)?)
        }
        ColumnType::JsonBinary => Expr::value(value.clone()),
        ColumnType::Array(t) if **t == ColumnType::Text => {
            Expr::value(decode::<Vec<String>>(value)?)
        }
        _ => return Err(AppError::Internal),
    })
}
