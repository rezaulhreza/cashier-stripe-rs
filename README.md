# cashier-stripe-rs

Stripe billing for Rust apps, with a small, readable API that works in any
framework: Axum, Actix Web, Laravel Rust or a plain Tokio service.

- Crate: https://crates.io/crates/cashier-stripe-rs
- Database store: https://crates.io/crates/cashier-stripe-rs-sqlx
- API docs: https://docs.rs/cashier-stripe-rs

```rust
user.create_as_stripe_customer(Options::new()).await?;
let url = user.billing_portal_url(None, Options::new()).await?;
```

## Status

Early release. Version 0.1 covers Stripe customers:

- create, update, sync and fetch the Stripe customer of any model
- billing portal links
- tax IDs and tax exemption
- a store for Postgres, MySQL and SQLite, plus an in-memory store for tests

Subscriptions, webhooks, payment methods, invoices and checkout come next.

## Install

```toml
[dependencies]
cashier-stripe-rs = "0.1"
cashier-stripe-rs-sqlx = { version = "0.1", features = ["postgres"] }
```

The library is imported as `cashier`. Rust 1.94 or newer is required.

## Quick start

Derive `Billable` for your model:

```rust
use cashier::prelude::*;

#[derive(Billable)]
struct User {
    id: i64,
    email: String,
    stripe_id: Option<String>,
}
```

The derive reads the key from `id`, the Stripe customer ID from `stripe_id`,
and sends `name`, `email` and `phone` to Stripe when the struct has them.
`pm_type`, `pm_last_four` and `trial_ends_at` fields are picked up too. Mark
other fields with `#[billable(id)]`, `#[billable(name)]`, `#[billable(email)]`
or `#[billable(phone)]`.

For any other model, implement the trait by hand:

```rust
impl Billable for User {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(self.id)
    }

    fn stripe_id(&self) -> Option<&str> {
        self.stripe_id.as_deref()
    }

    fn set_stripe_id(&mut self, stripe_id: Option<String>) {
        self.stripe_id = stripe_id;
    }

    fn stripe_email(&self) -> Option<String> {
        Some(self.email.clone())
    }
}
```

Set up the instance once at start-up, then call the customer methods on
your model:

```rust
use cashier_sqlx::SqlxStore;

let pool = sqlx::PgPool::connect(&database_url).await?;
let store = SqlxStore::postgres(pool).build()?;
Cashier::init(CashierConfig::from_env()?, store)?;

let customer = user.create_as_stripe_customer(Options::new()).await?;
```

`CashierConfig::from_env` reads `STRIPE_SECRET`. Calls send options to
Stripe as written, so any Stripe parameter can be added:

```rust
user.update_stripe_customer(opts!({ "description": "Founding member" })).await?;
```

## Database

The `sqlx` store keeps the Stripe customer ID in `stripe_id`, `pm_type`,
`pm_last_four` and `trial_ends_at` columns on your users table, and uses
`subscriptions` and `subscription_items` tables for later releases. The table
and key names are configurable.

The crate ships migrations for new databases. A database that already has
these tables and columns works as it is: skip the migrations.

## TLS

The Stripe client uses the platform TLS library by default. For Rustls, turn
off the default features of both crates and enable `rustls`.

## Testing

```sh
cargo test --workspace --all-features
```

Database tests run against Postgres and MySQL when `CASHIER_TEST_POSTGRES_URL`
and `CASHIER_TEST_MYSQL_URL` are set (`-- --include-ignored`). Stripe
test-mode tests read a `sk_test_` key from `STRIPE_SECRET` or `.env.test` and
refuse live keys.

## Licence

MIT
