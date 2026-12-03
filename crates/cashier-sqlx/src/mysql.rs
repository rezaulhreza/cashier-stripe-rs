//! The MySQL queries of the store.
//!
//! MySQL has no UUID type, so a UUID billable key is stored and compared as its
//! hyphenated text, which suits a `char(36)` column. A `timestamp` column
//! decodes as a UTC instant.

use sqlx::MySqlPool;
use sqlx::types::chrono::{DateTime, Utc};

use crate::sql::{Dialect, Queries};
use crate::{Key, RawRecord, backend_error};
use cashier::store::StoreError;

pub(crate) const DIALECT: Dialect = Dialect {
    quote: '`',
    numbered_placeholders: false,
    text_type: "char",
};

type Row = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<DateTime<Utc>>,
);

pub(crate) async fn find(
    pool: &MySqlPool,
    queries: &Queries,
    stripe_id: &str,
) -> Result<Option<RawRecord>, StoreError> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(queries.find_by_stripe_id.clone()))
        .bind(stripe_id)
        .fetch_optional(pool)
        .await
        .map_err(backend_error)?;
    Ok(row.map(
        |(key, stripe_id, pm_type, pm_last_four, trial_ends_at)| RawRecord {
            key,
            stripe_id,
            pm_type,
            pm_last_four,
            trial_ends_at: trial_ends_at.map(|at| at.naive_utc()),
        },
    ))
}

pub(crate) async fn set(
    pool: &MySqlPool,
    queries: &Queries,
    key: &Key<'_>,
    stripe_id: Option<&str>,
) -> Result<u64, StoreError> {
    let query = sqlx::query(sqlx::AssertSqlSafe(queries.set_stripe_id.clone())).bind(stripe_id);
    let result = match key {
        Key::Int(id) => query.bind(*id),
        Key::Uuid(id) => query.bind(id.to_string()),
        Key::Text(id) => query.bind(*id),
    }
    .execute(pool)
    .await
    .map_err(backend_error)?;
    Ok(result.rows_affected())
}

pub(crate) async fn exists(
    pool: &MySqlPool,
    queries: &Queries,
    key: &Key<'_>,
) -> Result<bool, StoreError> {
    let query = sqlx::query(sqlx::AssertSqlSafe(queries.billable_exists.clone()));
    let row = match key {
        Key::Int(id) => query.bind(*id),
        Key::Uuid(id) => query.bind(id.to_string()),
        Key::Text(id) => query.bind(*id),
    }
    .fetch_optional(pool)
    .await
    .map_err(backend_error)?;
    Ok(row.is_some())
}
