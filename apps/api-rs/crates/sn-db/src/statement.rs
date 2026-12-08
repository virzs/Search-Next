//! 用 SeaQuery 生成绑定语句，在调用方已有的 SQLx 事务或共享池上执行。
//! DTO 继续使用同一份 FromRow 投影，避免为持锁操作另取连接。
use sea_orm::sea_query::PostgresQueryBuilder;
use sea_query_binder::{SqlxBinder, SqlxValues};
use sqlx::{
    FromRow, PgExecutor, Postgres,
    postgres::{PgQueryResult, PgRow},
};

/// SQL 和对应的有类型参数只能由查询构造器一起生成。
pub struct Built {
    sql: String,
    values: SqlxValues,
}

/// 使用 PostgreSQL 方言编译 SeaQuery 语句，参数与 SQL 一起交给调用方的执行器。
pub fn build(statement: &impl SqlxBinder) -> Built {
    let (sql, values) = statement.build_sqlx(PostgresQueryBuilder);
    Built { sql, values }
}

impl Built {
    /// 执行构造好的查询并解码全部记录。
    pub async fn all<'c, T>(self, db: impl PgExecutor<'c>) -> Result<Vec<T>, sqlx::Error>
    where
        T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        sqlx::query_as_with(&self.sql, self.values)
            .fetch_all(db)
            .await
    }

    /// 最多读取一行，区分查询失败与没有匹配记录。
    pub async fn optional<'c, T>(self, db: impl PgExecutor<'c>) -> Result<Option<T>, sqlx::Error>
    where
        T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        sqlx::query_as_with(&self.sql, self.values)
            .fetch_optional(db)
            .await
    }

    /// 读取必需的一行，缺失时沿用 SQLx 的 RowNotFound。
    pub async fn one<'c, T>(self, db: impl PgExecutor<'c>) -> Result<T, sqlx::Error>
    where
        T: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        self.optional(db).await?.ok_or(sqlx::Error::RowNotFound)
    }

    /// 读取单列单行结果。
    pub async fn scalar<'c, T>(self, db: impl PgExecutor<'c>) -> Result<T, sqlx::Error>
    where
        T: for<'r> sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres> + Send + Unpin,
    {
        self.one::<(T,)>(db).await.map(|(value,)| value)
    }

    /// 读取可能缺失的单列结果，保留 SQL NULL 与缺行的区别。
    pub async fn optional_scalar<'c, T>(
        self,
        db: impl PgExecutor<'c>,
    ) -> Result<Option<T>, sqlx::Error>
    where
        T: for<'r> sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres> + Send + Unpin,
    {
        self.optional::<(T,)>(db)
            .await
            .map(|row| row.map(|(value,)| value))
    }

    /// 读取单列结果集。
    pub async fn scalars<'c, T>(self, db: impl PgExecutor<'c>) -> Result<Vec<T>, sqlx::Error>
    where
        T: for<'r> sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres> + Send + Unpin,
    {
        // 直接收集标量，避免先分配元组集合再进行第二次收集。
        sqlx::query_scalar_with(&self.sql, self.values)
            .fetch_all(db)
            .await
    }

    /// 执行写入并保留驱动报告的受影响行数。
    pub async fn execute<'c>(self, db: impl PgExecutor<'c>) -> Result<PgQueryResult, sqlx::Error> {
        sqlx::query_with(&self.sql, self.values).execute(db).await
    }
}

/// 将实体列与值成对传入，防止可选字段插入时发生列序错位。
pub fn insert<E: sea_orm::EntityTrait, const N: usize>(
    entity: E,
    fields: [(E::Column, sea_orm::sea_query::SimpleExpr); N],
) -> sea_orm::sea_query::InsertStatement {
    let (columns, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
    let mut stmt = sea_orm::sea_query::Query::insert();
    stmt.into_table(entity)
        .columns(columns)
        .values_panic(values);
    stmt
}
