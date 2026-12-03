//! Runs the `Store` conformance suite and the schema checks against each
//! database backend.
//!
//! The SQLite tests always run, on an in-memory database. The Postgres and
//! MySQL tests are ignored unless the environment names a server:
//! `CASHIER_TEST_POSTGRES_URL` and `CASHIER_TEST_MYSQL_URL`. Run them with
//! `cargo test --all-features -- --include-ignored`. Each of those tests
//! creates its own schema or database, so the tests can run in parallel.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
#![allow(
    unused_imports,
    unused_macros,
    dead_code,
    reason = "some helpers serve only one backend, and a build can enable fewer backends"
)]

use cashier::store::{
    BillableId, NewSubscription, Store, StoreError, SubscriptionQuery, SubscriptionScope,
};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::store_conformance;
use cashier_sqlx::chrono_tz::Europe::London;
use cashier_sqlx::{KeyType, SqlxStore};
use sqlx::types::chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};

/// A row for `subscriptions` that sets every column.
const SUBSCRIPTION_ROW: &str = "insert into subscriptions \
    (user_id, type, stripe_id, stripe_status, stripe_price, quantity, \
     trial_ends_at, ends_at, created_at, updated_at) \
    values (1, 'default', 'sub_1', 'active', 'price_1', 2, null, null, null, null)";

/// A row for `subscription_items` that sets every column.
const SUBSCRIPTION_ITEM_ROW: &str = "insert into subscription_items \
    (subscription_id, stripe_id, stripe_product, stripe_price, meter_id, \
     quantity, meter_event_name, created_at, updated_at) \
    values (1, 'si_1', 'prod_1', 'price_1', 'mtr_1', 2, 'api_requests', null, null)";

const INDEX_NAMES: [&str; 5] = [
    "users_stripe_id_index",
    "subscriptions_stripe_id_unique",
    "subscriptions_user_id_stripe_status_index",
    "subscription_items_stripe_id_unique",
    "subscription_items_subscription_id_stripe_price_index",
];

/// Inserts one subscription and one subscription item, then checks that a
/// second row with the same Stripe ID is rejected for each table.
macro_rules! assert_stripe_ids_are_unique {
    ($pool:expr) => {{
        let pool = &$pool;
        sqlx::query(SUBSCRIPTION_ROW).execute(pool).await.unwrap();
        sqlx::query(SUBSCRIPTION_ITEM_ROW)
            .execute(pool)
            .await
            .unwrap();
        for (row, table) in [
            (SUBSCRIPTION_ROW, "subscriptions"),
            (SUBSCRIPTION_ITEM_ROW, "subscription_items"),
        ] {
            let duplicate = sqlx::query(row).execute(pool).await;
            assert!(
                matches!(&duplicate, Err(sqlx::Error::Database(e)) if e.is_unique_violation()),
                "{table} accepted a second row with the same Stripe ID: {duplicate:?}"
            );
        }
    }};
}

/// The Postgres columns of the customer and subscription tables, as
/// `table.column type(length) nullability`.
#[cfg(feature = "postgres")]
const POSTGRES_COLUMNS: &[&str] = &[
    "users.stripe_id character varying(255) null",
    "users.pm_type character varying(255) null",
    "users.pm_last_four character varying(4) null",
    "users.trial_ends_at timestamp without time zone/0 null",
    "subscriptions.id bigint not null",
    "subscriptions.user_id bigint not null",
    "subscriptions.type character varying(255) not null",
    "subscriptions.stripe_id character varying(255) not null",
    "subscriptions.stripe_status character varying(255) not null",
    "subscriptions.stripe_price character varying(255) null",
    "subscriptions.quantity integer null",
    "subscriptions.trial_ends_at timestamp without time zone/0 null",
    "subscriptions.ends_at timestamp without time zone/0 null",
    "subscriptions.created_at timestamp without time zone/0 null",
    "subscriptions.updated_at timestamp without time zone/0 null",
    "subscription_items.id bigint not null",
    "subscription_items.subscription_id bigint not null",
    "subscription_items.stripe_id character varying(255) not null",
    "subscription_items.stripe_product character varying(255) not null",
    "subscription_items.stripe_price character varying(255) not null",
    "subscription_items.meter_id character varying(255) null",
    "subscription_items.quantity integer null",
    "subscription_items.meter_event_name character varying(255) null",
    "subscription_items.created_at timestamp without time zone/0 null",
    "subscription_items.updated_at timestamp without time zone/0 null",
];

/// The MySQL columns of the customer and subscription tables, as
/// `table.column type nullability extra`.
#[cfg(feature = "mysql")]
const MYSQL_COLUMNS: &[&str] = &[
    "users.stripe_id varchar(255) null",
    "users.pm_type varchar(255) null",
    "users.pm_last_four varchar(4) null",
    "users.trial_ends_at timestamp null",
    "subscriptions.id bigint unsigned not null auto_increment",
    "subscriptions.user_id bigint unsigned not null",
    "subscriptions.type varchar(255) not null",
    "subscriptions.stripe_id varchar(255) not null",
    "subscriptions.stripe_status varchar(255) not null",
    "subscriptions.stripe_price varchar(255) null",
    "subscriptions.quantity int null",
    "subscriptions.trial_ends_at timestamp null",
    "subscriptions.ends_at timestamp null",
    "subscriptions.created_at timestamp null",
    "subscriptions.updated_at timestamp null",
    "subscription_items.id bigint unsigned not null auto_increment",
    "subscription_items.subscription_id bigint unsigned not null",
    "subscription_items.stripe_id varchar(255) not null",
    "subscription_items.stripe_product varchar(255) not null",
    "subscription_items.stripe_price varchar(255) not null",
    "subscription_items.meter_id varchar(255) null",
    "subscription_items.quantity int null",
    "subscription_items.meter_event_name varchar(255) null",
    "subscription_items.created_at timestamp null",
    "subscription_items.updated_at timestamp null",
];

fn trial_end() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 1, 2)
        .unwrap()
        .and_hms_opt(3, 4, 5)
        .unwrap()
}

/// Sets a Stripe customer ID on billable 1 and checks that every column of
/// the record comes back. The caller has filled the other columns of the row.
async fn assert_record_columns(store: &SqlxStore) {
    store
        .set_billable_stripe_id(&BillableId::Int(1), Some("cus_cols"))
        .await
        .unwrap();
    let record = store
        .find_billable_by_stripe_id("cus_cols")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.id, BillableId::Int(1));
    assert_eq!(record.stripe_id.as_deref(), Some("cus_cols"));
    assert_eq!(record.pm_type.as_deref(), Some("visa"));
    assert_eq!(record.pm_last_four.as_deref(), Some("4242"));
    assert_eq!(record.trial_ends_at, Some(trial_end().and_utc()));
}

fn unique_name() -> String {
    format!("cashier_test_{}", uuid::Uuid::new_v4().simple())
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use sqlx::SqlitePool;
    use sqlx::sqlite::SqlitePoolOptions;

    /// An in-memory database. One connection, because every connection to
    /// `sqlite::memory:` opens its own database.
    pub async fn memory_pool() -> SqlitePool {
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap()
    }

    /// A migrated database whose `users` table has the given key column.
    pub async fn migrated_pool(key_column: &str) -> SqlitePool {
        let pool = memory_pool().await;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "create table users ({key_column}, name text not null)"
        )))
        .execute(&pool)
        .await
        .unwrap();
        cashier_sqlx::sqlite_migrator().run(&pool).await.unwrap();
        pool
    }
}

#[cfg(feature = "postgres")]
mod postgres {
    use sqlx::PgPool;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use std::str::FromStr;

    pub fn url() -> String {
        std::env::var("CASHIER_TEST_POSTGRES_URL")
            .expect("CASHIER_TEST_POSTGRES_URL must name a Postgres server")
    }

    /// A pool on a new schema, with a `users` table that has the given key
    /// column. The migrations of this crate are applied.
    pub async fn migrated_pool(key_column: &str) -> (PgPool, String) {
        let schema = super::unique_name();
        let options = PgConnectOptions::from_str(&url()).unwrap();
        let admin = PgPool::connect_with(options.clone()).await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!("create schema {schema}")))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;

        let pool = PgPoolOptions::new()
            .connect_with(options.options([("search_path", schema.as_str())]))
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "create table users ({key_column}, name text not null)"
        )))
        .execute(&pool)
        .await
        .unwrap();
        cashier_sqlx::postgres_migrator().run(&pool).await.unwrap();
        (pool, schema)
    }

    pub async fn drop_schema(pool: PgPool, schema: &str) {
        sqlx::query(sqlx::AssertSqlSafe(format!("drop schema {schema} cascade")))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
}

#[cfg(feature = "mysql")]
mod mysql {
    use sqlx::MySqlPool;
    use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
    use std::str::FromStr;

    pub fn url() -> String {
        std::env::var("CASHIER_TEST_MYSQL_URL")
            .expect("CASHIER_TEST_MYSQL_URL must name a MySQL server")
    }

    /// A pool on a new database, with a `users` table that has the given key
    /// column. The migrations of this crate are applied.
    pub async fn migrated_pool(key_column: &str) -> (MySqlPool, String) {
        let database = super::unique_name();
        let options = MySqlConnectOptions::from_str(&url()).unwrap();
        let admin = MySqlPool::connect_with(options.clone()).await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!("create database {database}")))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;

        let pool = MySqlPoolOptions::new()
            .connect_with(options.database(&database))
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "create table users ({key_column}, name varchar(255) not null)"
        )))
        .execute(&pool)
        .await
        .unwrap();
        cashier_sqlx::mysql_migrator().run(&pool).await.unwrap();
        (pool, database)
    }

    pub async fn drop_database(pool: MySqlPool, database: &str) {
        sqlx::query(sqlx::AssertSqlSafe(format!("drop database {database}")))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_store_passes_conformance() {
    let pool = sqlite::migrated_pool("id integer primary key autoincrement").await;
    let store = SqlxStore::sqlite(pool.clone()).build().unwrap();

    store_conformance(&store, async |id: &BillableId| {
        let BillableId::Int(id) = id else {
            panic!("the conformance suite uses integer keys");
        };
        sqlx::query("insert into users (id, name) values (?, 'Test')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    })
    .await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_POSTGRES_URL"]
async fn postgres_store_passes_conformance() {
    let (pool, schema) = postgres::migrated_pool("id bigint primary key").await;
    let store = SqlxStore::postgres(pool.clone()).build().unwrap();

    store_conformance(&store, async |id: &BillableId| {
        let BillableId::Int(id) = id else {
            panic!("the conformance suite uses integer keys");
        };
        sqlx::query("insert into users (id, name) values ($1, 'Test')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    })
    .await;

    postgres::drop_schema(pool, &schema).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_store_passes_conformance() {
    let (pool, database) = mysql::migrated_pool("id bigint unsigned primary key").await;
    let store = SqlxStore::mysql(pool.clone()).build().unwrap();

    store_conformance(&store, async |id: &BillableId| {
        let BillableId::Int(id) = id else {
            panic!("the conformance suite uses integer keys");
        };
        sqlx::query("insert into users (id, name) values (?, 'Test')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    })
    .await;

    mysql::drop_database(pool, &database).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_POSTGRES_URL"]
async fn postgres_uuid_billable_key() {
    let (pool, schema) = postgres::migrated_pool("id uuid primary key").await;
    let user = uuid::Uuid::new_v4();
    sqlx::query("insert into users (id, name) values ($1, 'Test')")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::postgres(pool.clone())
        .billable_key_type(KeyType::Uuid)
        .build()
        .unwrap();

    store
        .set_billable_stripe_id(&BillableId::Uuid(user), Some("cus_u"))
        .await
        .unwrap();
    let record = store
        .find_billable_by_stripe_id("cus_u")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(record.id, BillableId::Uuid(user));
    postgres::drop_schema(pool, &schema).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_uuid_billable_key_is_stored_as_text() {
    let (pool, database) = mysql::migrated_pool("id char(36) primary key").await;
    let user = uuid::Uuid::new_v4();
    sqlx::query("insert into users (id, name) values (?, 'Test')")
        .bind(user.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::mysql(pool.clone())
        .billable_key_type(KeyType::Uuid)
        .build()
        .unwrap();

    store
        .set_billable_stripe_id(&BillableId::Uuid(user), Some("cus_u"))
        .await
        .unwrap();
    let record = store
        .find_billable_by_stripe_id("cus_u")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(record.id, BillableId::Uuid(user));
    mysql::drop_database(pool, &database).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_uuid_billable_key_is_stored_as_text() {
    let pool = sqlite::migrated_pool("id varchar primary key").await;
    let user = uuid::Uuid::new_v4();
    sqlx::query("insert into users (id, name) values (?, 'Test')")
        .bind(user.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::sqlite(pool)
        .billable_key_type(KeyType::Uuid)
        .build()
        .unwrap();

    store
        .set_billable_stripe_id(&BillableId::Uuid(user), Some("cus_u"))
        .await
        .unwrap();
    let record = store
        .find_billable_by_stripe_id("cus_u")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(record.id, BillableId::Uuid(user));
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_text_billable_key_round_trips() {
    let pool = sqlite::migrated_pool("id varchar primary key").await;
    sqlx::query("insert into users (id, name) values ('01HXULID', 'Test')")
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::sqlite(pool)
        .billable_key_type(KeyType::Text)
        .build()
        .unwrap();

    store
        .set_billable_stripe_id(&BillableId::from("01HXULID"), Some("cus_t"))
        .await
        .unwrap();
    let record = store
        .find_billable_by_stripe_id("cus_t")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(record.id, BillableId::from("01HXULID"));
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_store_reads_every_column() {
    let pool = sqlite::migrated_pool("id integer primary key").await;
    sqlx::query(
        "insert into users (id, name, pm_type, pm_last_four, trial_ends_at) \
         values (1, 'Test', 'visa', '4242', '2026-01-02 03:04:05')",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_record_columns(&SqlxStore::sqlite(pool).build().unwrap()).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_POSTGRES_URL"]
async fn postgres_store_reads_every_column() {
    let (pool, schema) = postgres::migrated_pool("id bigint primary key").await;
    sqlx::query(
        "insert into users (id, name, pm_type, pm_last_four, trial_ends_at) \
         values (1, 'Test', 'visa', '4242', '2026-01-02 03:04:05')",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_record_columns(&SqlxStore::postgres(pool.clone()).build().unwrap()).await;
    postgres::drop_schema(pool, &schema).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_store_reads_every_column() {
    let (pool, database) = mysql::migrated_pool("id bigint unsigned primary key").await;
    sqlx::query(
        "insert into users (id, name, pm_type, pm_last_four, trial_ends_at) \
         values (1, 'Test', 'visa', '4242', '2026-01-02 03:04:05')",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_record_columns(&SqlxStore::mysql(pool.clone()).build().unwrap()).await;
    mysql::drop_database(pool, &database).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_set_of_an_unchanged_value_is_not_reported_as_missing() {
    let (pool, database) = mysql::migrated_pool("id bigint unsigned primary key").await;
    sqlx::query("insert into users (id, name) values (1, 'Test')")
        .execute(&pool)
        .await
        .unwrap();
    // A pool that counts changed rows, not matched rows, so setting the same
    // value twice reports zero affected rows.
    let options = (*pool.connect_options()).clone().found_rows(false);
    let counting_changes = sqlx::mysql::MySqlPoolOptions::new()
        .connect_with(options)
        .await
        .unwrap();
    let store = SqlxStore::mysql(counting_changes.clone()).build().unwrap();

    store
        .set_billable_stripe_id(&BillableId::Int(1), Some("cus_same"))
        .await
        .unwrap();
    store
        .set_billable_stripe_id(&BillableId::Int(1), Some("cus_same"))
        .await
        .unwrap();
    let missing = store
        .set_billable_stripe_id(&BillableId::Int(2), Some("cus_same"))
        .await;

    assert!(matches!(
        missing,
        Err(StoreError::BillableNotFound(BillableId::Int(2)))
    ));
    counting_changes.close().await;
    mysql::drop_database(pool, &database).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn builder_rejects_unsafe_identifiers() {
    let pool = sqlite::memory_pool().await;
    let long = "a".repeat(65);
    let bad_names = [
        "users; drop table x",
        "id--",
        "",
        "1users",
        "user name",
        "\"users\"",
        "usérs",
        long.as_str(),
    ];

    for name in bad_names {
        let table = SqlxStore::sqlite(pool.clone()).billable_table(name).build();
        let key = SqlxStore::sqlite(pool.clone()).billable_key(name).build();
        let foreign_key = SqlxStore::sqlite(pool.clone())
            .billable_foreign_key(name)
            .build();
        for result in [table, key, foreign_key] {
            assert!(
                matches!(&result, Err(StoreError::InvalidIdentifier(rejected)) if rejected == name),
                "{name:?} was not rejected: {result:?}"
            );
        }
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn builder_accepts_identifiers_up_to_64_characters() {
    let pool = sqlite::memory_pool().await;
    let longest = format!("_{}", "a1".repeat(31) + "z");

    let store = SqlxStore::sqlite(pool)
        .billable_table(longest.as_str())
        .billable_key("Account_ID")
        .build();

    assert_eq!(longest.len(), 64);
    assert!(store.is_ok());
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn custom_table_and_key_names_work() {
    let pool = sqlite::memory_pool().await;
    sqlx::query(
        "create table accounts (account_id integer primary key, \
         stripe_id varchar null, pm_type varchar null, pm_last_four varchar null, \
         trial_ends_at datetime null)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("insert into accounts (account_id) values (7)")
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::sqlite(pool)
        .billable_table("accounts")
        .billable_key("account_id")
        .build()
        .unwrap();

    store
        .set_billable_stripe_id(&BillableId::Int(7), Some("cus_7"))
        .await
        .unwrap();
    let record = store
        .find_billable_by_stripe_id("cus_7")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(record.id, BillableId::Int(7));
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn migrator_coexists_with_app_migrations() {
    use sqlx::migrate::Migrator;

    let directory = std::env::temp_dir().join(unique_name());
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(
        directory.join("20240101000000_create_users.sql"),
        "create table users (id integer primary key, name text not null);",
    )
    .unwrap();
    let pool = sqlite::memory_pool().await;
    let app_migrator = || async {
        let mut migrator = Migrator::new(directory.as_path()).await.unwrap();
        migrator.set_ignore_missing(true);
        migrator
    };

    app_migrator().await.run(&pool).await.unwrap();
    cashier_sqlx::sqlite_migrator().run(&pool).await.unwrap();
    app_migrator().await.run(&pool).await.unwrap();

    let applied: Vec<i64> =
        sqlx::query_scalar("select version from _sqlx_migrations order by version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        applied,
        [
            20_240_101_000_000,
            20_261_203_000_001,
            20_261_203_000_002,
            20_261_203_000_003
        ]
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn migrations_create_the_customer_and_subscription_schema() {
    let pool = sqlite::migrated_pool("id integer primary key").await;

    let columns: Vec<String> = sqlx::query_scalar("select name from pragma_table_info('users')")
        .fetch_all(&pool)
        .await
        .unwrap();
    for column in ["stripe_id", "pm_type", "pm_last_four", "trial_ends_at"] {
        assert!(columns.iter().any(|c| c == column), "missing {column}");
    }
    let indexes: Vec<String> =
        sqlx::query_scalar("select name from sqlite_master where type = 'index'")
            .fetch_all(&pool)
            .await
            .unwrap();
    for index in INDEX_NAMES {
        assert!(indexes.iter().any(|i| i == index), "missing {index}");
    }

    assert_stripe_ids_are_unique!(pool);
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_POSTGRES_URL"]
async fn postgres_migrations_create_the_customer_and_subscription_schema() {
    let (pool, schema) = postgres::migrated_pool("id bigint primary key").await;

    let mut columns: Vec<String> = sqlx::query_scalar(
        "select (table_name || '.' || column_name || ' ' || data_type \
         || coalesce('(' || character_maximum_length || ')', '') \
         || case when data_type like 'timestamp%' then '/' || datetime_precision else '' end \
         || case when is_nullable = 'YES' then ' null' else ' not null' end)::text \
         from information_schema.columns \
         where table_schema = current_schema() \
           and (table_name in ('subscriptions', 'subscription_items') \
                or (table_name = 'users' and column_name <> 'id' and column_name <> 'name'))",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut expected: Vec<String> = POSTGRES_COLUMNS.iter().map(ToString::to_string).collect();
    columns.sort();
    expected.sort();
    assert_eq!(columns, expected);

    let indexes: Vec<String> = sqlx::query_scalar(
        "select indexname::text from pg_indexes where schemaname = current_schema()",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for index in INDEX_NAMES {
        assert!(indexes.iter().any(|i| i == index), "missing {index}");
    }
    let constraints: Vec<String> = sqlx::query_scalar(
        "select constraint_name::text from information_schema.table_constraints \
         where table_schema = current_schema() and constraint_type = 'UNIQUE'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for name in [
        "subscriptions_stripe_id_unique",
        "subscription_items_stripe_id_unique",
    ] {
        assert!(
            constraints.iter().any(|c| c == name),
            "missing constraint {name}"
        );
    }

    assert_stripe_ids_are_unique!(pool);
    postgres::drop_schema(pool, &schema).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_migrations_create_the_customer_and_subscription_schema() {
    let (pool, database) = mysql::migrated_pool("id bigint unsigned primary key").await;

    let mut columns: Vec<String> = sqlx::query_scalar(
        "select cast(concat(table_name, '.', column_name, ' ', column_type, \
         if(is_nullable = 'YES', ' null', ' not null'), \
         if(extra = '', '', concat(' ', extra))) as char) \
         from information_schema.columns \
         where table_schema = database() \
           and (table_name in ('subscriptions', 'subscription_items') \
                or (table_name = 'users' and column_name not in ('id', 'name')))",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut expected: Vec<String> = MYSQL_COLUMNS.iter().map(ToString::to_string).collect();
    columns.sort();
    expected.sort();
    assert_eq!(columns, expected);

    let collations: Vec<String> = sqlx::query_scalar(
        "select cast(table_collation as char) from information_schema.tables \
         where table_schema = database() \
           and table_name in ('subscriptions', 'subscription_items')",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(collations, ["utf8mb4_unicode_ci", "utf8mb4_unicode_ci"]);

    let indexes: Vec<String> = sqlx::query_scalar(
        "select distinct cast(index_name as char) from information_schema.statistics \
         where table_schema = database()",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for index in INDEX_NAMES {
        assert!(indexes.iter().any(|i| i == index), "missing {index}");
    }

    assert_stripe_ids_are_unique!(pool);
    mysql::drop_database(pool, &database).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_store_debug_output_hides_the_connection_url() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://app_user:hunter2@db.internal:5432/app")
        .unwrap();
    let builder = SqlxStore::postgres(pool);
    let builder_shown = format!("{builder:?}");
    let store_shown = format!("{:?}", builder.build().unwrap());
    let shown = format!("{builder_shown} {store_shown}");

    assert!(shown.contains("Postgres"), "{shown}");
    for secret in ["hunter2", "app_user", "db.internal"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

#[cfg(feature = "mysql")]
#[tokio::test]
async fn mysql_store_debug_output_hides_the_connection_url() {
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .connect_lazy("mysql://app_user:hunter2@db.internal:3306/app")
        .unwrap();
    let builder = SqlxStore::mysql(pool);
    let builder_shown = format!("{builder:?}");
    let store_shown = format!("{:?}", builder.build().unwrap());
    let shown = format!("{builder_shown} {store_shown}");

    assert!(shown.contains("MySql"), "{shown}");
    for secret in ["hunter2", "app_user", "db.internal"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

/// Passes `id` to a store that expects `key_type` keys and checks that the
/// store rejects it and leaves every row unchanged. The table holds two keys
/// that start with the same digit, which a loose comparison would both match.
#[cfg(feature = "sqlite")]
async fn assert_key_type_mismatch(
    key_type: KeyType,
    id: BillableId,
    expected: &'static str,
    actual: &'static str,
) {
    let pool = sqlite::migrated_pool("id varchar primary key").await;
    sqlx::query(
        "insert into users (id, name) values \
         ('5abc0000-0000-4000-8000-000000000000', 'First'), \
         ('5f0e0000-0000-4000-8000-000000000000', 'Second')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let store = SqlxStore::sqlite(pool.clone())
        .billable_key_type(key_type)
        .build()
        .unwrap();

    let result = store.set_billable_stripe_id(&id, Some("cus_x")).await;

    assert!(
        matches!(
            &result,
            Err(StoreError::KeyTypeMismatch { expected: e, actual: a })
                if *e == expected && *a == actual
        ),
        "expected a mismatch between {actual} and {expected}, got {result:?}"
    );
    let changed: i64 = sqlx::query_scalar("select count(*) from users where stripe_id is not null")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(changed, 0, "the rejected key changed rows");
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn store_for_uuid_keys_rejects_an_integer_key() {
    assert_key_type_mismatch(KeyType::Uuid, BillableId::Int(5), "UUID", "integer").await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn store_for_string_keys_rejects_an_integer_key() {
    assert_key_type_mismatch(KeyType::Text, BillableId::Int(5), "string", "integer").await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn store_for_string_keys_rejects_a_uuid_key() {
    assert_key_type_mismatch(
        KeyType::Text,
        BillableId::Uuid(uuid::Uuid::new_v4()),
        "string",
        "UUID",
    )
    .await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn store_for_uuid_keys_rejects_a_string_key() {
    assert_key_type_mismatch(KeyType::Uuid, BillableId::from("5"), "UUID", "string").await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn store_for_integer_keys_rejects_uuid_and_string_keys() {
    assert_key_type_mismatch(
        KeyType::Int,
        BillableId::Uuid(uuid::Uuid::new_v4()),
        "integer",
        "UUID",
    )
    .await;
    assert_key_type_mismatch(KeyType::Int, BillableId::from("5"), "integer", "string").await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn misspelled_key_column_is_a_backend_error() {
    let pool = sqlite::migrated_pool("id integer primary key").await;
    sqlx::query("insert into users (id, name) values (1, 'Test')")
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::sqlite(pool).billable_key("idd").build().unwrap();

    let result = store
        .set_billable_stripe_id(&BillableId::Int(1), Some("cus_1"))
        .await;

    assert!(
        matches!(result, Err(StoreError::Backend(_))),
        "a column that does not exist was not reported: {result:?}"
    );
}

/// A subscription for billable 1 with the given trial end and no items.
fn subscription_with_trial(
    billable: BillableId,
    trial_ends_at: Option<DateTime<Utc>>,
) -> NewSubscription {
    NewSubscription {
        billable_id: billable,
        type_: "default".to_owned(),
        stripe_id: "sub_1".to_owned(),
        stripe_status: SubscriptionStatus::Active,
        stripe_price: None,
        quantity: None,
        trial_ends_at,
        ends_at: None,
        items: Vec::new(),
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn timestamps_are_written_in_the_store_time_zone() {
    let pool = sqlite::migrated_pool("id integer primary key").await;
    let store = SqlxStore::sqlite(pool.clone())
        .timezone(London)
        .build()
        .unwrap();
    let noon_utc = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();

    store
        .insert_subscription(&subscription_with_trial(BillableId::Int(1), Some(noon_utc)))
        .await
        .unwrap();

    let stored: NaiveDateTime = sqlx::query_scalar("select trial_ends_at from subscriptions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        stored,
        NaiveDate::from_ymd_opt(2026, 7, 1)
            .unwrap()
            .and_hms_opt(13, 0, 0)
            .unwrap()
    );
    let found = store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.trial_ends_at, Some(noon_utc));
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn ambiguous_local_time_reads_as_the_earlier_instant() {
    let pool = sqlite::migrated_pool("id integer primary key").await;
    let store = SqlxStore::sqlite(pool.clone())
        .timezone(London)
        .build()
        .unwrap();
    // Clocks in London go back from 02:00 BST to 01:00 GMT on 25 October
    // 2026, so 01:30 happens twice: at 00:30 UTC and at 01:30 UTC.
    sqlx::query(
        "insert into subscriptions (user_id, type, stripe_id, stripe_status, trial_ends_at) \
         values (1, 'default', 'sub_1', 'active', '2026-10-25 01:30:00')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let found = store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        found.trial_ends_at,
        Some(Utc.with_ymd_and_hms(2026, 10, 25, 0, 30, 0).unwrap())
    );
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn scopes_compare_in_the_store_time_zone() {
    let pool = sqlite::migrated_pool("id integer primary key").await;
    let store = SqlxStore::sqlite(pool.clone())
        .timezone(London)
        .build()
        .unwrap();
    let trial_end = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
    store
        .insert_subscription(&subscription_with_trial(
            BillableId::Int(1),
            Some(trial_end),
        ))
        .await
        .unwrap();

    // 12:30 UTC is 13:30 in London, after the trial end of 13:00 local time.
    let after = SubscriptionQuery::new()
        .scope(SubscriptionScope::OnTrial)
        .now(trial_end + chrono::Duration::minutes(30));
    let before = SubscriptionQuery::new()
        .scope(SubscriptionScope::OnTrial)
        .now(trial_end - chrono::Duration::minutes(30));

    assert_eq!(store.subscriptions(&after).await.unwrap().len(), 0);
    assert_eq!(store.subscriptions(&before).await.unwrap().len(), 1);
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn custom_foreign_key_column() {
    let pool = sqlite::migrated_pool("id integer primary key").await;
    sqlx::query("alter table subscriptions rename column user_id to account_id")
        .execute(&pool)
        .await
        .unwrap();
    let store = SqlxStore::sqlite(pool.clone())
        .billable_foreign_key("account_id")
        .build()
        .unwrap();

    store
        .insert_subscription(&subscription_with_trial(BillableId::Int(7), None))
        .await
        .unwrap();

    let stored: i64 = sqlx::query_scalar("select account_id from subscriptions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, 7);
    let found = store
        .subscriptions(&SubscriptionQuery::new().billable(BillableId::Int(7)))
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].billable_id, BillableId::Int(7));
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_POSTGRES_URL"]
async fn postgres_uuid_billable_key_with_uuid_foreign_key() {
    let (pool, schema) = postgres::migrated_pool("id uuid primary key").await;
    sqlx::query("alter table subscriptions alter column user_id type uuid using null")
        .execute(&pool)
        .await
        .unwrap();
    let user = uuid::Uuid::new_v4();
    let other = uuid::Uuid::new_v4();
    let store = SqlxStore::postgres(pool.clone())
        .billable_key_type(KeyType::Uuid)
        .build()
        .unwrap();

    store
        .insert_subscription(&subscription_with_trial(BillableId::Uuid(user), None))
        .await
        .unwrap();

    let mine = store
        .subscriptions(&SubscriptionQuery::new().billable(BillableId::Uuid(user)))
        .await
        .unwrap();
    let theirs = store
        .subscriptions(&SubscriptionQuery::new().billable(BillableId::Uuid(other)))
        .await
        .unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].billable_id, BillableId::Uuid(user));
    assert_eq!(theirs.len(), 0);
    postgres::drop_schema(pool, &schema).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_timestamps_are_written_in_the_store_time_zone() {
    let (pool, database) = mysql::migrated_pool("id bigint unsigned primary key").await;
    let store = SqlxStore::mysql(pool.clone())
        .timezone(London)
        .build()
        .unwrap();
    let noon_utc = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();

    store
        .insert_subscription(&subscription_with_trial(BillableId::Int(1), Some(noon_utc)))
        .await
        .unwrap();

    let stored: NaiveDateTime =
        sqlx::query_scalar("select cast(trial_ends_at as datetime) from subscriptions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        stored,
        NaiveDate::from_ymd_opt(2026, 7, 1)
            .unwrap()
            .and_hms_opt(13, 0, 0)
            .unwrap()
    );
    let found = store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.trial_ends_at, Some(noon_utc));
    mysql::drop_database(pool, &database).await;
}
