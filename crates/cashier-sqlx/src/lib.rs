//! A sqlx-backed [`Store`] for `cashier-stripe-rs`, for Postgres,
//! MySQL and SQLite.
//!
//! [`SqlxStore`] reads and writes the Stripe customer columns of the billable
//! table (`stripe_id`, `pm_type`, `pm_last_four` and `trial_ends_at`) and the
//! `subscriptions` and `subscription_items` tables. The crate also ships
//! migrations that add those columns to the `users` table and create the two
//! subscription tables.
//!
//! Enable the feature of each database you use: `postgres`, `mysql` or
//! `sqlite`. No backend is on by default.
//!
//! # Migrations
//!
//! `postgres_migrator`, `mysql_migrator` and `sqlite_migrator` return a
//! [`sqlx::migrate::Migrator`] with the migrations of that database. Each one
//! needs the feature of its database. The store never runs migrations by
//! itself.
//!
//! The migrators are for new databases only. They add columns and create
//! tables without checking whether these exist. A database that already has
//! the columns and tables, for example one that another tool created, must
//! skip the migrators.
//!
//! For a new database, run the migrator at start-up, after the migration that
//! creates the `users` table:
//!
//! ```no_run
//! # #[cfg(feature = "postgres")]
//! # async fn run(pool: sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
//! // New databases only.
//! cashier_sqlx::postgres_migrator().run(&pool).await?;
//! # Ok(())
//! # }
//! ```
//!
//! The migrators record their versions in the `_sqlx_migrations` table, beside
//! the migrations of the application. They ignore applied migrations that they
//! do not contain. The migrator of the application must do the same with
//! [`Migrator::set_ignore_missing`](sqlx::migrate::Migrator::set_ignore_missing),
//! or it fails on the versions of this crate.
//!
//! The migrations alter a table named `users`, and `subscriptions.user_id` is
//! an integer column. An application with a differently named billable table,
//! or with UUID or string billable keys, writes its own migration for those
//! columns and tables, or changes the column type after the migrations run.
//!
//! # Example
//!
//! ```no_run
//! # #[cfg(feature = "postgres")]
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use cashier::{Cashier, CashierConfig};
//! use cashier_sqlx::SqlxStore;
//!
//! let pool = sqlx::PgPool::connect("postgres://localhost/app").await?;
//! let store = SqlxStore::postgres(pool).build()?;
//! let config = CashierConfig::builder("sk_test_123").build();
//! Cashier::init(config, store)?;
//! # Ok(())
//! # }
//! ```
//!
//! # Billable key types
//!
//! The billable key is an integer by default. Call
//! [`SqlxStoreBuilder::billable_key_type`] for UUID or string billable keys.
//! Postgres binds a UUID billable key natively, so the column has the `uuid`
//! type. MySQL and SQLite compare a UUID billable key as its hyphenated text,
//! for example in a `char(36)` column.
//!
//! The foreign key column `subscriptions.user_id` holds the same key. For UUID
//! billable keys, change its type to `uuid` on Postgres or `char(36)` on MySQL
//! and SQLite, and call [`SqlxStoreBuilder::billable_foreign_key`] when the
//! column has another name.
//!
//! The store rejects a [`BillableId`] of another type than the configured one
//! with [`StoreError::KeyTypeMismatch`], before it runs a query. A loose
//! comparison, such as an integer against a text column, could otherwise
//! change several rows.
//!
//! # Time zone
//!
//! The timestamp columns have no time zone. The store writes and reads them
//! as local times in UTC by default. When another application writes the same
//! tables in its own zone, set that zone with
//! [`SqlxStoreBuilder::timezone`].
//!
//! # TLS
//!
//! The crate enables no sqlx TLS feature. Enable one in the application when
//! the database needs an encrypted connection. The default sign-in of MySQL 8
//! needs one.
//!
//! The `native-tls` (default) and `rustls` features of this crate choose the
//! TLS backend of the Stripe client in `cashier-stripe-rs`. They do
//! not change database connections. To use Rustls for Stripe, turn off the
//! default features of both crates and enable `rustls`.
// Without a backend feature the crate has no database to talk to, so the code
// that would call one is unused.
#![cfg_attr(
    not(any(feature = "postgres", feature = "mysql", feature = "sqlite")),
    allow(
        dead_code,
        unused_imports,
        unused_variables,
        unreachable_code,
        clippy::unused_async,
        clippy::unused_async_trait_impl
    )
)]

use std::collections::HashMap;
use std::fmt;

use async_trait::async_trait;
use cashier::store::{
    BillableId, BillableRecord, NewSubscription, NewSubscriptionItem, Store, StoreError,
    SubscriptionItemRecord, SubscriptionQuery, SubscriptionRecord,
};
use chrono::{DateTime, SubsecRound, Utc};
use chrono_tz::Tz;
use sqlx::types::Uuid;
use sqlx::types::chrono::NaiveDateTime;
use sqlx::{Arguments, Database, Encode, Type};

#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "postgres")]
mod postgres;
mod sql;
#[cfg(feature = "sqlite")]
mod sqlite;
mod time;

use sql::{Dialect, Queries, Value, validate_identifier};
use time::{from_naive, to_naive, to_naive_exact};

/// The `chrono-tz` crate, for the zone that [`SqlxStoreBuilder::timezone`]
/// takes.
pub use chrono_tz;

/// The type of the billable key, the primary key of the billable table.
///
/// The enum is `#[non_exhaustive]`: later releases can add key types.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub enum KeyType {
    /// An integer billable key, for example a `bigint` column. This is the
    /// default.
    #[default]
    Int,
    /// A UUID billable key. Postgres uses a `uuid` column. MySQL and SQLite
    /// use a text column that holds the hyphenated form.
    Uuid,
    /// A string billable key, for example a ULID.
    Text,
}

impl KeyType {
    fn name(self) -> &'static str {
        match self {
            Self::Int => "integer",
            Self::Uuid => "UUID",
            Self::Text => "string",
        }
    }
}

/// The table and column names and the time zone of a store.
#[derive(Debug, Clone)]
struct Settings {
    table: String,
    key: String,
    key_type: KeyType,
    foreign_key: String,
    timezone: Tz,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            table: "users".to_owned(),
            key: "id".to_owned(),
            key_type: KeyType::Int,
            foreign_key: "user_id".to_owned(),
            timezone: Tz::UTC,
        }
    }
}

/// The connection pool of one database.
///
/// The `Debug` output names the database and leaves out the pool, because a
/// pool can hold the connection URL and the password.
#[derive(Clone)]
enum Pool {
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool),
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::SqlitePool),
}

impl fmt::Debug for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => "Postgres",
            #[cfg(feature = "mysql")]
            Self::MySql(_) => "MySql",
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => "Sqlite",
        })
    }
}

impl Pool {
    fn dialect(&self) -> Dialect {
        match *self {
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => postgres::DIALECT,
            #[cfg(feature = "mysql")]
            Self::MySql(_) => mysql::DIALECT,
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => sqlite::DIALECT,
        }
    }
}

/// Runs `$body` with `$backend` naming the module of the database of
/// `$store` and `$pool` its pool.
macro_rules! with_backend {
    ($store:expr, |$backend:ident, $pool:ident| $body:expr) => {
        match $store.pool {
            #[cfg(feature = "postgres")]
            Pool::Postgres(ref $pool) => {
                use crate::postgres as $backend;
                $body
            }
            #[cfg(feature = "mysql")]
            Pool::MySql(ref $pool) => {
                use crate::mysql as $backend;
                $body
            }
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(ref $pool) => {
                use crate::sqlite as $backend;
                $body
            }
        }
    };
}

/// A billable key in the form a query binds.
#[derive(Debug, Clone, Copy)]
enum Key<'a> {
    Int(i64),
    Uuid(Uuid),
    Text(&'a str),
}

impl<'a> Key<'a> {
    /// Accepts `id` only when its type is the configured billable key type.
    fn new(id: &'a BillableId, key_type: KeyType) -> Result<Self, StoreError> {
        match (key_type, id) {
            (KeyType::Int, BillableId::Int(id)) => Ok(Self::Int(*id)),
            (KeyType::Uuid, BillableId::Uuid(id)) => Ok(Self::Uuid(*id)),
            (KeyType::Text, BillableId::Text(id)) => Ok(Self::Text(id)),
            _ => Err(StoreError::KeyTypeMismatch {
                expected: key_type.name(),
                actual: match id {
                    BillableId::Int(_) => "integer",
                    BillableId::Uuid(_) => "UUID",
                    BillableId::Text(_) => "string",
                    _ => "unsupported",
                },
            }),
        }
    }

    fn value(self, dialect: &Dialect) -> Value {
        dialect.value(match self {
            Self::Int(id) => Value::Int(id),
            Self::Uuid(id) => Value::Uuid(id),
            Self::Text(id) => Value::Text(id.to_owned()),
        })
    }
}

/// Parses a billable key that a query read as text.
fn parse_key(key: String, key_type: KeyType) -> Result<BillableId, StoreError> {
    match key_type {
        KeyType::Int => key
            .parse()
            .map(BillableId::Int)
            .map_err(|error| invalid_key(&key, "an integer", &error)),
        KeyType::Uuid => Uuid::parse_str(&key)
            .map(BillableId::Uuid)
            .map_err(|error| invalid_key(&key, "a UUID", &error)),
        KeyType::Text => Ok(BillableId::Text(key)),
    }
}

fn invalid_key(key: &str, expected: &str, error: &dyn fmt::Display) -> StoreError {
    StoreError::Backend(format!("the billable key {key:?} is not {expected}: {error}").into())
}

fn backend_error(error: sqlx::Error) -> StoreError {
    StoreError::Backend(Box::new(error))
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(e) if e.is_unique_violation())
}

/// Maps a unique violation on a Stripe ID column to
/// [`StoreError::DuplicateStripeId`].
fn write_error(error: sqlx::Error, stripe_id: &str) -> StoreError {
    if is_unique_violation(&error) {
        StoreError::DuplicateStripeId(stripe_id.to_owned())
    } else {
        backend_error(error)
    }
}

/// Which insert of [`Store::insert_subscription`] failed.
#[derive(Debug)]
pub(crate) struct InsertError {
    /// `None` for the subscription row or the transaction, `Some(index)` for
    /// the item at `index`.
    item: Option<usize>,
    /// Whether the subscription row failed, as opposed to the transaction.
    subscription: bool,
    error: sqlx::Error,
}

impl InsertError {
    pub(crate) fn subscription(error: sqlx::Error) -> Self {
        Self {
            item: None,
            subscription: true,
            error,
        }
    }

    pub(crate) fn item(index: usize, error: sqlx::Error) -> Self {
        Self {
            item: Some(index),
            subscription: false,
            error,
        }
    }

    pub(crate) fn other(error: sqlx::Error) -> Self {
        Self {
            item: None,
            subscription: false,
            error,
        }
    }
}

/// Binds `values` in order.
pub(crate) fn arguments<DB>(values: &[Value]) -> Result<DB::Arguments, sqlx::Error>
where
    DB: Database,
    i64: for<'t> Encode<'t, DB> + Type<DB>,
    Option<i64>: for<'t> Encode<'t, DB> + Type<DB>,
    String: for<'t> Encode<'t, DB> + Type<DB>,
    Option<String>: for<'t> Encode<'t, DB> + Type<DB>,
    Option<NaiveDateTime>: for<'t> Encode<'t, DB> + Type<DB>,
    Uuid: for<'t> Encode<'t, DB> + Type<DB>,
{
    let mut arguments = DB::Arguments::default();
    for value in values {
        match value {
            Value::Int(value) => arguments.add(*value),
            Value::OptInt(value) => arguments.add(*value),
            Value::Text(value) => arguments.add(value.clone()),
            Value::OptText(value) => arguments.add(value.clone()),
            Value::OptTime(value) => arguments.add(*value),
            Value::Uuid(value) => arguments.add(*value),
        }
        .map_err(sqlx::Error::Encode)?;
    }
    Ok(arguments)
}

/// A row of the billable table: key as text, `stripe_id`, `pm_type`,
/// `pm_last_four`, `trial_ends_at`.
type BillableRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<NaiveDateTime>,
);

/// A row of `subscriptions`: `id`, billable key as text, `type`,
/// `stripe_id`, `stripe_status`, `stripe_price`, `quantity`,
/// `trial_ends_at`, `ends_at`, `created_at`, `updated_at`.
type SubscriptionRow = (
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<NaiveDateTime>,
    Option<NaiveDateTime>,
    Option<NaiveDateTime>,
    Option<NaiveDateTime>,
);

/// A row of `subscription_items`: `id`, `subscription_id`, `stripe_id`,
/// `stripe_product`, `stripe_price`, `meter_id`, `quantity`,
/// `meter_event_name`, `created_at`, `updated_at`.
type ItemRow = (
    i64,
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<NaiveDateTime>,
    Option<NaiveDateTime>,
);

fn quantity_value(quantity: Option<u64>) -> Result<Value, StoreError> {
    quantity
        .map(i64::try_from)
        .transpose()
        .map(Value::OptInt)
        .map_err(|_| StoreError::Backend(format!("quantity {quantity:?} is too large").into()))
}

fn quantity_from(quantity: Option<i64>) -> Result<Option<u64>, StoreError> {
    quantity.map(u64::try_from).transpose().map_err(|_| {
        StoreError::Backend(format!("stored quantity {quantity:?} is negative").into())
    })
}

/// A [`Store`] that keeps the Stripe customer columns and the subscriptions in
/// a SQL database.
///
/// Create one with `SqlxStore::postgres`, `SqlxStore::mysql` or
/// `SqlxStore::sqlite`, set the names of the billable table and its columns
/// on the returned [`SqlxStoreBuilder`], and call
/// [`build`](SqlxStoreBuilder::build). Each constructor needs the feature of
/// its database. The store uses the pool you give it and never runs
/// migrations. See the [crate documentation](crate) for the migrators.
///
/// Cloning the store clones the pool handle, so clones share connections.
///
/// The `Debug` output shows the database kind, the table and column names
/// and the time zone. It does not show the connection URL.
///
/// # Existing databases
///
/// The billable table needs these columns, with these types:
///
/// - `stripe_id`, `pm_type` and `pm_last_four`: nullable text, for example
///   `varchar(255)` or `text`.
/// - `trial_ends_at`: a nullable timestamp without time zone, such as
///   `timestamp` on Postgres and MySQL or `datetime` on SQLite. A Postgres
///   `timestamptz` column fails to decode.
///
/// The `subscriptions` and `subscription_items` tables need the columns that
/// the migrations of this crate create. Every timestamp column holds a
/// timestamp without time zone. The foreign key column of `subscriptions`,
/// `user_id` by default, has the type of the billable key.
///
/// A subscription and its items are inserted in one transaction. The other
/// writes are single statements.
///
/// # Transactions
///
/// The store reads and writes through its own pool, never through a
/// transaction of the application. Call the customer methods after the
/// transaction that inserts the billable row has committed. Before the
/// commit, Postgres does not show the row to the store, so the store returns
/// [`StoreError::BillableNotFound`]. MySQL holds a lock on the row and SQLite
/// holds the write lock of the database, so the store waits until the lock
/// wait timeout or the busy timeout and then returns [`StoreError::Backend`].
///
/// # Example
///
/// ```no_run
/// # #[cfg(feature = "postgres")]
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// use cashier::store::{BillableId, Store};
/// use cashier_sqlx::{KeyType, SqlxStore};
///
/// let pool = sqlx::PgPool::connect("postgres://localhost/app").await?;
/// let store = SqlxStore::postgres(pool)
///     .billable_table("accounts")
///     .billable_key("account_id")
///     .billable_key_type(KeyType::Uuid)
///     .build()?;
///
/// let account = BillableId::Uuid(sqlx::types::Uuid::nil());
/// store.set_billable_stripe_id(&account, Some("cus_123")).await?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct SqlxStore {
    pool: Pool,
    queries: Queries,
    settings: Settings,
}

impl fmt::Debug for SqlxStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqlxStore")
            .field("backend", &self.pool)
            .field("billable_table", &self.settings.table)
            .field("billable_key", &self.settings.key)
            .field("billable_key_type", &self.settings.key_type)
            .field("billable_foreign_key", &self.settings.foreign_key)
            .field("timezone", &self.settings.timezone)
            .finish_non_exhaustive()
    }
}

impl SqlxStore {
    /// Starts a store on a Postgres pool.
    #[cfg(feature = "postgres")]
    #[must_use]
    pub fn postgres(pool: sqlx::PgPool) -> SqlxStoreBuilder {
        SqlxStoreBuilder::new(Pool::Postgres(pool))
    }

    /// Starts a store on a MySQL pool.
    #[cfg(feature = "mysql")]
    #[must_use]
    pub fn mysql(pool: sqlx::MySqlPool) -> SqlxStoreBuilder {
        SqlxStoreBuilder::new(Pool::MySql(pool))
    }

    /// Starts a store on a SQLite pool.
    #[cfg(feature = "sqlite")]
    #[must_use]
    pub fn sqlite(pool: sqlx::SqlitePool) -> SqlxStoreBuilder {
        SqlxStoreBuilder::new(Pool::Sqlite(pool))
    }

    fn dialect(&self) -> Dialect {
        self.pool.dialect()
    }

    fn zone(&self) -> Tz {
        self.settings.timezone
    }

    /// The bound form of an instant: its local time in the store time zone.
    fn time(&self, at: Option<DateTime<Utc>>) -> Value {
        Value::OptTime(at.map(|at| to_naive(at, self.zone())))
    }

    /// The instant that reading `at` back from the database gives.
    fn stored(&self, at: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
        at.map(|at| from_naive(to_naive(at, self.zone()), self.zone()))
    }

    fn read_time(&self, naive: Option<NaiveDateTime>) -> Option<DateTime<Utc>> {
        naive.map(|naive| from_naive(naive, self.zone()))
    }

    async fn execute(&self, sql: &str, values: &[Value]) -> Result<u64, sqlx::Error> {
        with_backend!(self, |backend, pool| backend::execute(pool, sql, values)
            .await)
    }

    async fn insert(&self, sql: &str, values: &[Value]) -> Result<i64, sqlx::Error> {
        with_backend!(self, |backend, pool| backend::insert(pool, sql, values)
            .await)
    }

    async fn count(&self, sql: &str, values: &[Value]) -> Result<i64, StoreError> {
        let rows: Result<Vec<(i64,)>, sqlx::Error> =
            with_backend!(self, |backend, pool| backend::fetch(pool, sql, values)
                .await);
        let rows = rows.map_err(backend_error)?;
        Ok(rows.first().map_or(0, |row| row.0))
    }

    async fn billable_rows(
        &self,
        sql: &str,
        values: &[Value],
    ) -> Result<Vec<BillableRow>, StoreError> {
        let rows: Result<Vec<BillableRow>, sqlx::Error> =
            with_backend!(self, |backend, pool| backend::fetch(pool, sql, values)
                .await);
        rows.map_err(backend_error)
    }

    async fn subscription_rows(
        &self,
        sql: &str,
        values: &[Value],
    ) -> Result<Vec<SubscriptionRow>, StoreError> {
        let rows: Result<Vec<SubscriptionRow>, sqlx::Error> =
            with_backend!(self, |backend, pool| backend::fetch(pool, sql, values)
                .await);
        rows.map_err(backend_error)
    }

    async fn item_rows(&self, sql: &str, values: &[Value]) -> Result<Vec<ItemRow>, StoreError> {
        let rows: Result<Vec<ItemRow>, sqlx::Error> =
            with_backend!(self, |backend, pool| backend::fetch(pool, sql, values)
                .await);
        rows.map_err(backend_error)
    }

    fn billable_record(&self, row: BillableRow) -> Result<BillableRecord, StoreError> {
        let (key, stripe_id, pm_type, pm_last_four, trial_ends_at) = row;
        Ok(BillableRecord {
            id: parse_key(key, self.settings.key_type)?,
            stripe_id,
            pm_type,
            pm_last_four,
            trial_ends_at: self.read_time(trial_ends_at),
        })
    }

    fn subscription_record(&self, row: SubscriptionRow) -> Result<SubscriptionRecord, StoreError> {
        let (
            id,
            key,
            type_,
            stripe_id,
            status,
            stripe_price,
            quantity,
            trial,
            ends,
            created,
            updated,
        ) = row;
        let Ok(stripe_status) = status.parse();
        Ok(SubscriptionRecord {
            id,
            billable_id: parse_key(key, self.settings.key_type)?,
            type_,
            stripe_id,
            stripe_status,
            stripe_price,
            quantity: quantity_from(quantity)?,
            trial_ends_at: self.read_time(trial),
            ends_at: self.read_time(ends),
            created_at: self.read_time(created),
            updated_at: self.read_time(updated),
            items: Vec::new(),
        })
    }

    fn item_record(&self, row: ItemRow) -> Result<SubscriptionItemRecord, StoreError> {
        let (
            id,
            subscription_id,
            stripe_id,
            stripe_product,
            stripe_price,
            meter_id,
            quantity,
            meter_event_name,
            created,
            updated,
        ) = row;
        Ok(SubscriptionItemRecord {
            id,
            subscription_id,
            stripe_id,
            stripe_product,
            stripe_price,
            meter_id,
            quantity: quantity_from(quantity)?,
            meter_event_name,
            created_at: self.read_time(created),
            updated_at: self.read_time(updated),
        })
    }

    /// Runs an update of one billable row and reports a missing row.
    async fn update_billable(
        &self,
        sql: &str,
        mut values: Vec<Value>,
        id: &BillableId,
    ) -> Result<(), StoreError> {
        let key = Key::new(id, self.settings.key_type)?.value(&self.dialect());
        values.push(key.clone());
        if self.execute(sql, &values).await.map_err(backend_error)? > 0 {
            return Ok(());
        }
        // A connection can count changed rows instead of matched rows, so an
        // update that writes the values already stored reports zero. Only a
        // missing row is an error.
        if self.count(&self.queries.billable_exists, &[key]).await? > 0 {
            Ok(())
        } else {
            Err(StoreError::BillableNotFound(id.clone()))
        }
    }

    fn item_values(item: &NewSubscriptionItem) -> Result<Vec<Value>, StoreError> {
        Ok(vec![
            Value::Text(item.stripe_id.clone()),
            Value::Text(item.stripe_product.clone()),
            Value::Text(item.stripe_price.clone()),
            Value::OptText(item.meter_id.clone()),
            quantity_value(item.quantity)?,
            Value::OptText(item.meter_event_name.clone()),
        ])
    }
}

/// The current time with whole seconds, as a `timestamp(0)` column holds it.
fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(0)
}

#[async_trait]
impl Store for SqlxStore {
    async fn find_billable_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<BillableRecord>, StoreError> {
        let rows = self
            .billable_rows(
                &self.queries.find_by_stripe_id,
                &[Value::Text(stripe_id.to_owned())],
            )
            .await?;
        rows.into_iter()
            .next()
            .map(|row| self.billable_record(row))
            .transpose()
    }

    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let values = vec![Value::OptText(stripe_id.map(str::to_owned))];
        self.update_billable(&self.queries.set_stripe_id, values, id)
            .await
    }

    async fn find_billable(&self, id: &BillableId) -> Result<Option<BillableRecord>, StoreError> {
        let key = Key::new(id, self.settings.key_type)?.value(&self.dialect());
        let rows = self
            .billable_rows(&self.queries.find_billable, &[key])
            .await?;
        rows.into_iter()
            .next()
            .map(|row| self.billable_record(row))
            .transpose()
    }

    async fn set_billable_payment_method(
        &self,
        id: &BillableId,
        pm_type: Option<&str>,
        pm_last_four: Option<&str>,
    ) -> Result<(), StoreError> {
        let values = vec![
            Value::OptText(pm_type.map(str::to_owned)),
            Value::OptText(pm_last_four.map(str::to_owned)),
        ];
        self.update_billable(&self.queries.set_payment_method, values, id)
            .await
    }

    async fn set_billable_trial_ends_at(
        &self,
        id: &BillableId,
        trial_ends_at: Option<DateTime<Utc>>,
    ) -> Result<(), StoreError> {
        let values = vec![self.time(trial_ends_at)];
        self.update_billable(&self.queries.set_trial_ends_at, values, id)
            .await
    }

    async fn insert_subscription(
        &self,
        subscription: &NewSubscription,
    ) -> Result<SubscriptionRecord, StoreError> {
        let dialect = self.dialect();
        let key = Key::new(&subscription.billable_id, self.settings.key_type)?.value(&dialect);
        let now = now();
        let values = vec![
            key,
            Value::Text(subscription.type_.clone()),
            Value::Text(subscription.stripe_id.clone()),
            Value::Text(subscription.stripe_status.as_str().to_owned()),
            Value::OptText(subscription.stripe_price.clone()),
            quantity_value(subscription.quantity)?,
            self.time(subscription.trial_ends_at),
            self.time(subscription.ends_at),
            self.time(Some(now)),
            self.time(Some(now)),
        ];
        let items = subscription
            .items
            .iter()
            .map(|item| {
                let mut values = Self::item_values(item)?;
                values.extend([self.time(Some(now)), self.time(Some(now))]);
                Ok(values)
            })
            .collect::<Result<Vec<_>, StoreError>>()?;

        let inserted: Result<(i64, Vec<i64>), InsertError> =
            with_backend!(self, |backend, pool| {
                backend::insert_subscription(
                    pool,
                    (&self.queries.insert_subscription, &values),
                    &self.queries.insert_item,
                    &items,
                )
                .await
            });
        let (id, item_ids) = inserted.map_err(|failure| {
            let stripe_id = match failure.item {
                Some(index) => subscription
                    .items
                    .get(index)
                    .map(|item| item.stripe_id.as_str()),
                None if failure.subscription => Some(subscription.stripe_id.as_str()),
                None => None,
            };
            match stripe_id {
                Some(stripe_id) => write_error(failure.error, stripe_id),
                None => backend_error(failure.error),
            }
        })?;

        let created = self.stored(Some(now));
        Ok(SubscriptionRecord {
            id,
            billable_id: subscription.billable_id.clone(),
            type_: subscription.type_.clone(),
            stripe_id: subscription.stripe_id.clone(),
            stripe_status: subscription.stripe_status.clone(),
            stripe_price: subscription.stripe_price.clone(),
            quantity: subscription.quantity,
            trial_ends_at: self.stored(subscription.trial_ends_at),
            ends_at: self.stored(subscription.ends_at),
            created_at: created,
            updated_at: created,
            items: subscription
                .items
                .iter()
                .zip(item_ids)
                .map(|(item, item_id)| SubscriptionItemRecord {
                    id: item_id,
                    subscription_id: id,
                    stripe_id: item.stripe_id.clone(),
                    stripe_product: item.stripe_product.clone(),
                    stripe_price: item.stripe_price.clone(),
                    meter_id: item.meter_id.clone(),
                    quantity: item.quantity,
                    meter_event_name: item.meter_event_name.clone(),
                    created_at: created,
                    updated_at: created,
                })
                .collect(),
        })
    }

    async fn update_subscription(
        &self,
        subscription: &SubscriptionRecord,
    ) -> Result<(), StoreError> {
        let dialect = self.dialect();
        let key = Key::new(&subscription.billable_id, self.settings.key_type)?.value(&dialect);
        let values = vec![
            key,
            Value::Text(subscription.type_.clone()),
            Value::Text(subscription.stripe_id.clone()),
            Value::Text(subscription.stripe_status.as_str().to_owned()),
            Value::OptText(subscription.stripe_price.clone()),
            quantity_value(subscription.quantity)?,
            self.time(subscription.trial_ends_at),
            self.time(subscription.ends_at),
            self.time(subscription.created_at),
            self.time(subscription.updated_at),
            Value::Int(subscription.id),
        ];
        let changed = self
            .execute(&self.queries.update_subscription, &values)
            .await
            .map_err(|error| write_error(error, &subscription.stripe_id))?;
        if changed > 0
            || self
                .count(
                    &self.queries.subscription_exists,
                    &[Value::Int(subscription.id)],
                )
                .await?
                > 0
        {
            Ok(())
        } else {
            Err(StoreError::SubscriptionNotFound(subscription.id))
        }
    }

    async fn find_subscription_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<SubscriptionRecord>, StoreError> {
        let query = SubscriptionQuery::new().stripe_id(stripe_id);
        Ok(self.subscriptions(&query).await?.into_iter().next())
    }

    async fn subscriptions(
        &self,
        query: &SubscriptionQuery,
    ) -> Result<Vec<SubscriptionRecord>, StoreError> {
        let dialect = self.dialect();
        let key = query
            .billable_id
            .as_ref()
            .map(|id| Key::new(id, self.settings.key_type).map(|key| key.value(&dialect)))
            .transpose()?;
        let now = to_naive_exact(query.now, self.zone());
        let (sql, values) = self.queries.subscriptions(&dialect, query, key, now);
        let mut records = self
            .subscription_rows(&sql, &values)
            .await?
            .into_iter()
            .map(|row| self.subscription_record(row))
            .collect::<Result<Vec<_>, _>>()?;
        if records.is_empty() {
            return Ok(records);
        }

        let ids: Vec<i64> = records.iter().map(|record| record.id).collect();
        let (sql, values) = self.queries.items_of(&dialect, &ids);
        let mut items: HashMap<i64, Vec<SubscriptionItemRecord>> = HashMap::new();
        for row in self.item_rows(&sql, &values).await? {
            let item = self.item_record(row)?;
            items.entry(item.subscription_id).or_default().push(item);
        }
        for record in &mut records {
            record.items = items.remove(&record.id).unwrap_or_default();
        }
        Ok(records)
    }

    async fn upsert_subscription_item(
        &self,
        subscription_id: i64,
        item: &NewSubscriptionItem,
    ) -> Result<SubscriptionItemRecord, StoreError> {
        if self
            .count(
                &self.queries.subscription_exists,
                &[Value::Int(subscription_id)],
            )
            .await?
            == 0
        {
            return Err(StoreError::SubscriptionNotFound(subscription_id));
        }
        let now = now();
        let existing = self
            .item_rows(
                &self.queries.find_item,
                &[
                    Value::Int(subscription_id),
                    Value::Text(item.stripe_id.clone()),
                ],
            )
            .await?
            .into_iter()
            .next()
            .map(|row| self.item_record(row))
            .transpose()?;

        if let Some(existing) = existing {
            let updated = SubscriptionItemRecord {
                stripe_product: item.stripe_product.clone(),
                stripe_price: item.stripe_price.clone(),
                meter_id: item.meter_id.clone(),
                quantity: item.quantity,
                meter_event_name: item.meter_event_name.clone(),
                updated_at: self.stored(Some(now)),
                ..existing
            };
            self.update_subscription_item(&updated).await?;
            return Ok(updated);
        }

        let mut values = vec![Value::Int(subscription_id)];
        values.extend(Self::item_values(item)?);
        values.extend([self.time(Some(now)), self.time(Some(now))]);
        let id = self
            .insert(&self.queries.insert_item, &values)
            .await
            .map_err(|error| write_error(error, &item.stripe_id))?;
        let created = self.stored(Some(now));
        Ok(SubscriptionItemRecord {
            id,
            subscription_id,
            stripe_id: item.stripe_id.clone(),
            stripe_product: item.stripe_product.clone(),
            stripe_price: item.stripe_price.clone(),
            meter_id: item.meter_id.clone(),
            quantity: item.quantity,
            meter_event_name: item.meter_event_name.clone(),
            created_at: created,
            updated_at: created,
        })
    }

    async fn update_subscription_item(
        &self,
        item: &SubscriptionItemRecord,
    ) -> Result<(), StoreError> {
        let values = vec![
            Value::Int(item.subscription_id),
            Value::Text(item.stripe_id.clone()),
            Value::Text(item.stripe_product.clone()),
            Value::Text(item.stripe_price.clone()),
            Value::OptText(item.meter_id.clone()),
            quantity_value(item.quantity)?,
            Value::OptText(item.meter_event_name.clone()),
            self.time(item.created_at),
            self.time(item.updated_at),
            Value::Int(item.id),
        ];
        let changed = self
            .execute(&self.queries.update_item, &values)
            .await
            .map_err(|error| write_error(error, &item.stripe_id))?;
        if changed > 0
            || self
                .count(&self.queries.item_exists, &[Value::Int(item.id)])
                .await?
                > 0
        {
            Ok(())
        } else {
            Err(StoreError::SubscriptionItemNotFound(item.id))
        }
    }

    async fn delete_subscription(&self, id: i64) -> Result<(), StoreError> {
        // The items go first, so a failure in between leaves a subscription
        // without items, which a second delete removes, and never items
        // without a subscription.
        let (sql, values) = self.queries.delete_items(&self.dialect(), id, &[]);
        self.execute(&sql, &values).await.map_err(backend_error)?;
        self.execute(&self.queries.delete_subscription, &[Value::Int(id)])
            .await
            .map_err(backend_error)?;
        Ok(())
    }

    async fn delete_subscription_items(
        &self,
        subscription_id: i64,
        keep_stripe_ids: &[&str],
    ) -> Result<(), StoreError> {
        let (sql, values) =
            self.queries
                .delete_items(&self.dialect(), subscription_id, keep_stripe_ids);
        self.execute(&sql, &values).await.map_err(backend_error)?;
        Ok(())
    }
}

/// Sets the table and column names of a [`SqlxStore`] and builds it.
///
/// Get a builder from `SqlxStore::postgres`, `SqlxStore::mysql` or
/// `SqlxStore::sqlite`. The defaults match the migrations of this crate:
/// the table `users`, the billable key column `id` with integer billable
/// keys, the foreign key column `subscriptions.user_id`, and timestamps in
/// UTC.
///
/// The `Debug` output does not show the connection URL.
#[derive(Debug)]
pub struct SqlxStoreBuilder {
    pool: Pool,
    settings: Settings,
}

impl SqlxStoreBuilder {
    fn new(pool: Pool) -> Self {
        Self {
            pool,
            settings: Settings::default(),
        }
    }

    /// Sets the name of the billable table. The default is `users`.
    #[must_use]
    pub fn billable_table(mut self, name: impl Into<String>) -> Self {
        self.settings.table = name.into();
        self
    }

    /// Sets the name of the billable key column of the billable table. The
    /// default is `id`.
    #[must_use]
    pub fn billable_key(mut self, name: impl Into<String>) -> Self {
        self.settings.key = name.into();
        self
    }

    /// Sets the type of the billable key. The default is [`KeyType::Int`].
    #[must_use]
    pub fn billable_key_type(mut self, key_type: KeyType) -> Self {
        self.settings.key_type = key_type;
        self
    }

    /// Sets the name of the column of `subscriptions` that holds the billable
    /// key. The default is `user_id`.
    ///
    /// The column must have the type of the billable key: for example `uuid`
    /// on Postgres, or `char(36)` on MySQL, for UUID billable keys.
    #[must_use]
    pub fn billable_foreign_key(mut self, name: impl Into<String>) -> Self {
        self.settings.foreign_key = name.into();
        self
    }

    /// Sets the time zone of the timestamp columns. The default is UTC.
    ///
    /// The columns hold timestamps without time zone. The store writes each
    /// instant as its local time in this zone and reads each value back as a
    /// local time in this zone. Use the zone of any other application that
    /// writes the same tables.
    ///
    /// A local time that occurs twice, when clocks go back, reads as the
    /// earlier instant. A local time that does not occur, when clocks go
    /// forward, reads as the instant at which the gap ends.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # async fn run(pool: sqlx::SqlitePool) -> Result<(), cashier::store::StoreError> {
    /// use cashier_sqlx::{SqlxStore, chrono_tz::Europe::London};
    ///
    /// let store = SqlxStore::sqlite(pool).timezone(London).build()?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn timezone(mut self, timezone: Tz) -> Self {
        self.settings.timezone = timezone;
        self
    }

    /// Checks the names and builds the store.
    ///
    /// A name is valid when it starts with a letter or an underscore, has only
    /// ASCII letters, digits and underscores after that, and has at most 64
    /// characters. The names become part of the SQL text of the store, so
    /// nothing else is allowed.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidIdentifier`] with the rejected name when a
    /// table or column name is not valid.
    pub fn build(self) -> Result<SqlxStore, StoreError> {
        validate_identifier(&self.settings.table)?;
        validate_identifier(&self.settings.key)?;
        validate_identifier(&self.settings.foreign_key)?;
        let queries = self.pool.dialect().queries(&self.settings);
        Ok(SqlxStore {
            pool: self.pool,
            queries,
            settings: self.settings,
        })
    }
}

/// Returns the migrations for Postgres.
///
/// The migrations are for new databases only. A database that already has the
/// columns and tables must skip them.
///
/// The migrator ignores applied migrations that it does not contain, so it
/// can share the `_sqlx_migrations` table with the application. See the
/// [crate documentation](crate#migrations).
#[cfg(feature = "postgres")]
#[must_use]
pub fn postgres_migrator() -> sqlx::migrate::Migrator {
    let mut migrator = sqlx::migrate!("migrations/postgres");
    migrator.set_ignore_missing(true);
    migrator
}

/// Returns the migrations for MySQL.
///
/// The migrations are for new databases only. A database that already has the
/// columns and tables must skip them.
///
/// The migrator ignores applied migrations that it does not contain, so it
/// can share the `_sqlx_migrations` table with the application. See the
/// [crate documentation](crate#migrations).
#[cfg(feature = "mysql")]
#[must_use]
pub fn mysql_migrator() -> sqlx::migrate::Migrator {
    let mut migrator = sqlx::migrate!("migrations/mysql");
    migrator.set_ignore_missing(true);
    migrator
}

/// Returns the migrations for SQLite.
///
/// The migrations are for new databases only. A database that already has the
/// columns and tables must skip them.
///
/// The migrator ignores applied migrations that it does not contain, so it
/// can share the `_sqlx_migrations` table with the application. See the
/// [crate documentation](crate#migrations).
#[cfg(feature = "sqlite")]
#[must_use]
pub fn sqlite_migrator() -> sqlx::migrate::Migrator {
    let mut migrator = sqlx::migrate!("migrations/sqlite");
    migrator.set_ignore_missing(true);
    migrator
}
