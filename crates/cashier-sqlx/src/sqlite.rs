//! The SQLite backend of the store.
//!
//! SQLite has no UUID type, so a UUID billable key is stored and compared as
//! its hyphenated text.
//!
//! Identifiers are quoted with backticks. SQLite reads a double-quoted name
//! that matches no column as a string literal, so a misspelled column name
//! would compare against text and match no row instead of failing.

use sqlx::sqlite::SqliteRow;
use sqlx::{AssertSqlSafe, FromRow, Sqlite, SqlitePool};

use crate::sql::{Dialect, Value};
use crate::{InsertError, arguments};

pub(crate) const DIALECT: Dialect = Dialect {
    quote: '`',
    numbered_placeholders: false,
    text_type: "text",
    int_type: None,
    time_type: None,
    uuid_as_text: true,
};

pub(crate) async fn execute(
    pool: &SqlitePool,
    sql: &str,
    values: &[Value],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query_with(AssertSqlSafe(sql), arguments::<Sqlite>(values)?)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

pub(crate) async fn fetch<T>(
    pool: &SqlitePool,
    sql: &str,
    values: &[Value],
) -> Result<Vec<T>, sqlx::Error>
where
    T: for<'r> FromRow<'r, SqliteRow> + Send + Unpin,
{
    sqlx::query_as_with(AssertSqlSafe(sql), arguments::<Sqlite>(values)?)
        .fetch_all(pool)
        .await
}

/// Inserts one row and returns its `id`.
pub(crate) async fn insert(
    pool: &SqlitePool,
    sql: &str,
    values: &[Value],
) -> Result<i64, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    insert_on(&mut connection, sql, values).await
}

/// Inserts a subscription and its items in one transaction. Each item gets the
/// new subscription ID as its first value.
pub(crate) async fn insert_subscription(
    pool: &SqlitePool,
    subscription: (&str, &[Value]),
    item_sql: &str,
    items: &[Vec<Value>],
) -> Result<(i64, Vec<i64>), InsertError> {
    let mut transaction = pool.begin().await.map_err(InsertError::other)?;
    let id = insert_on(&mut transaction, subscription.0, subscription.1)
        .await
        .map_err(InsertError::subscription)?;
    let mut item_ids = Vec::with_capacity(items.len());
    for (index, values) in items.iter().enumerate() {
        let values: Vec<Value> = std::iter::once(Value::Int(id))
            .chain(values.iter().cloned())
            .collect();
        let item_id = insert_on(&mut transaction, item_sql, &values)
            .await
            .map_err(|error| InsertError::item(index, error))?;
        item_ids.push(item_id);
    }
    transaction.commit().await.map_err(InsertError::other)?;
    Ok((id, item_ids))
}

async fn insert_on(
    connection: &mut sqlx::SqliteConnection,
    sql: &str,
    values: &[Value],
) -> Result<i64, sqlx::Error> {
    let result = sqlx::query_with(AssertSqlSafe(sql), arguments::<Sqlite>(values)?)
        .execute(connection)
        .await?;
    Ok(result.last_insert_rowid())
}
