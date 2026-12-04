//! Database pools for the integration tests.
//!
//! SQLite runs in memory. Postgres and MySQL need the servers that
//! `CASHIER_TEST_POSTGRES_URL` and `CASHIER_TEST_MYSQL_URL` name; each pool
//! gets its own schema or database.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests fail by panicking"
)]
#![allow(dead_code, reason = "every test target uses a different part")]

/// A schema or database name that no other test uses.
pub fn unique_name() -> String {
    format!("cashier_test_{}", uuid::Uuid::new_v4().simple())
}

#[cfg(feature = "sqlite")]
pub mod sqlite {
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
pub mod postgres {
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
pub mod mysql {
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
