//! A sqlx-backed [`Store`] for `cashier-stripe-rs`, for Postgres,
//! MySQL and SQLite.
//!
//! [`SqlxStore`] reads and writes the Stripe customer columns of the billable
//! table: `stripe_id`, `pm_type`, `pm_last_four` and `trial_ends_at`. The crate
//! also ships migrations that add those columns to the `users` table and
//! create the `subscriptions` and `subscription_items` tables.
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
//! columns and tables.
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
//! The store rejects a [`BillableId`] of another type than the configured one
//! with [`StoreError::KeyTypeMismatch`], before it runs a query. A loose
//! comparison, such as an integer against a text column, could otherwise
//! change several rows.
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

use std::fmt;

use async_trait::async_trait;
use cashier::store::{BillableId, BillableRecord, Store, StoreError};
use sqlx::types::Uuid;
use sqlx::types::chrono::NaiveDateTime;

#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "postgres")]
mod postgres;
mod sql;
#[cfg(feature = "sqlite")]
mod sqlite;

use sql::{Dialect, Queries, validate_identifier};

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

/// The table and column names of a store.
#[derive(Debug, Clone)]
struct Settings {
    table: String,
    key: String,
    key_type: KeyType,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            table: "users".to_owned(),
            key: "id".to_owned(),
            key_type: KeyType::Int,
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
}

/// A row of the billable table as a backend reads it. The key is text.
struct RawRecord {
    key: String,
    stripe_id: Option<String>,
    pm_type: Option<String>,
    pm_last_four: Option<String>,
    trial_ends_at: Option<NaiveDateTime>,
}

impl RawRecord {
    fn into_record(self, key_type: KeyType) -> Result<BillableRecord, StoreError> {
        let id = match key_type {
            KeyType::Int => self
                .key
                .parse()
                .map(BillableId::Int)
                .map_err(|error| invalid_key(&self.key, "an integer", &error))?,
            KeyType::Uuid => Uuid::parse_str(&self.key)
                .map(BillableId::Uuid)
                .map_err(|error| invalid_key(&self.key, "a UUID", &error))?,
            KeyType::Text => BillableId::Text(self.key),
        };
        Ok(BillableRecord {
            id,
            stripe_id: self.stripe_id,
            pm_type: self.pm_type,
            pm_last_four: self.pm_last_four,
            trial_ends_at: self.trial_ends_at,
        })
    }
}

fn invalid_key(key: &str, expected: &str, error: &dyn fmt::Display) -> StoreError {
    StoreError::Backend(format!("the billable key {key:?} is not {expected}: {error}").into())
}

fn backend_error(error: sqlx::Error) -> StoreError {
    StoreError::Backend(Box::new(error))
}

/// A [`Store`] that keeps the Stripe customer columns in a SQL database.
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
/// The `Debug` output shows the database kind and the table and column names.
/// It does not show the connection URL.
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

    async fn find(&self, stripe_id: &str) -> Result<Option<RawRecord>, StoreError> {
        match self.pool {
            #[cfg(feature = "postgres")]
            Pool::Postgres(ref pool) => postgres::find(pool, &self.queries, stripe_id).await,
            #[cfg(feature = "mysql")]
            Pool::MySql(ref pool) => mysql::find(pool, &self.queries, stripe_id).await,
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(ref pool) => sqlite::find(pool, &self.queries, stripe_id).await,
        }
    }

    async fn update(&self, key: &Key<'_>, stripe_id: Option<&str>) -> Result<u64, StoreError> {
        match self.pool {
            #[cfg(feature = "postgres")]
            Pool::Postgres(ref pool) => postgres::set(pool, &self.queries, key, stripe_id).await,
            #[cfg(feature = "mysql")]
            Pool::MySql(ref pool) => mysql::set(pool, &self.queries, key, stripe_id).await,
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(ref pool) => sqlite::set(pool, &self.queries, key, stripe_id).await,
        }
    }

    async fn exists(&self, key: &Key<'_>) -> Result<bool, StoreError> {
        match self.pool {
            #[cfg(feature = "postgres")]
            Pool::Postgres(ref pool) => postgres::exists(pool, &self.queries, key).await,
            #[cfg(feature = "mysql")]
            Pool::MySql(ref pool) => mysql::exists(pool, &self.queries, key).await,
            #[cfg(feature = "sqlite")]
            Pool::Sqlite(ref pool) => sqlite::exists(pool, &self.queries, key).await,
        }
    }
}

#[async_trait]
impl Store for SqlxStore {
    async fn find_billable_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<BillableRecord>, StoreError> {
        self.find(stripe_id)
            .await?
            .map(|raw| raw.into_record(self.settings.key_type))
            .transpose()
    }

    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let key = Key::new(id, self.settings.key_type)?;
        if self.update(&key, stripe_id).await? > 0 {
            return Ok(());
        }
        // A connection can count changed rows instead of matched rows, so an
        // update that writes the value already stored reports zero. Only a
        // missing row is an error.
        if self.exists(&key).await? {
            Ok(())
        } else {
            Err(StoreError::BillableNotFound(id.clone()))
        }
    }
}

/// Sets the table and column names of a [`SqlxStore`] and builds it.
///
/// Get a builder from `SqlxStore::postgres`, `SqlxStore::mysql` or
/// `SqlxStore::sqlite`. The defaults match the migrations of this crate:
/// the table `users` and the billable key column `id` with integer billable
/// keys.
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
