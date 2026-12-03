//! The MySQL backend of the store.
//!
//! MySQL has no UUID type, so a UUID billable key is stored and compared as its
//! hyphenated text, which suits a `char(36)` column. Timestamp columns are
//! read through `cast(.. as datetime)`, which gives their value in the
//! session time zone without conversion.

use sqlx::mysql::MySqlRow;
use sqlx::{AssertSqlSafe, FromRow, MySql, MySqlPool};

use crate::sql::{Dialect, Value};
use crate::{InsertError, arguments};

pub(crate) const DIALECT: Dialect = Dialect {
    quote: '`',
    numbered_placeholders: false,
    text_type: "char",
    int_type: Some("signed"),
    time_type: Some("datetime"),
    uuid_as_text: true,
};

pub(crate) async fn execute(
    pool: &MySqlPool,
    sql: &str,
    values: &[Value],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query_with(AssertSqlSafe(sql), arguments::<MySql>(values)?)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

pub(crate) async fn fetch<T>(
    pool: &MySqlPool,
    sql: &str,
    values: &[Value],
) -> Result<Vec<T>, sqlx::Error>
where
    T: for<'r> FromRow<'r, MySqlRow> + Send + Unpin,
{
    sqlx::query_as_with(AssertSqlSafe(sql), arguments::<MySql>(values)?)
        .fetch_all(pool)
        .await
}

/// Inserts one row and returns its `id`.
pub(crate) async fn insert(
    pool: &MySqlPool,
    sql: &str,
    values: &[Value],
) -> Result<i64, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    insert_on(&mut connection, sql, values).await
}

/// Inserts a subscription and its items in one transaction. Each item gets the
/// new subscription ID as its first value.
pub(crate) async fn insert_subscription(
    pool: &MySqlPool,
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

/// MySQL has no `returning` clause, so the ID comes from `last_insert_id`.
async fn insert_on(
    connection: &mut sqlx::MySqlConnection,
    sql: &str,
    values: &[Value],
) -> Result<i64, sqlx::Error> {
    let result = sqlx::query_with(AssertSqlSafe(sql), arguments::<MySql>(values)?)
        .execute(connection)
        .await?;
    i64::try_from(result.last_insert_id()).map_err(|error| sqlx::Error::Decode(Box::new(error)))
}
