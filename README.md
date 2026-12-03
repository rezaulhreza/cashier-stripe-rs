# cashier-stripe-rs

Stripe billing for Rust apps, with a small, readable API that works in any
framework: Axum, Actix Web, Laravel Rust or a plain Tokio service.

- Crate: https://crates.io/crates/cashier-stripe-rs
- Database store: https://crates.io/crates/cashier-stripe-rs-sqlx
- API docs: https://docs.rs/cashier-stripe-rs

```rust
user.new_subscription("default", "price_monthly")
    .trial_days(14)
    .create(Some(payment_method_id))
    .await?;

if user.subscribed("default").await? {
    // ...
}
```

## Status

Early release. It covers:

- create, update, sync and fetch the Stripe customer of any model
- subscriptions with trials, quantities, several prices, swaps,
  cancellation and resumption, stored in your database
- the default payment method of a customer
- billing portal links
- tax IDs and tax exemption
- a store for Postgres, MySQL and SQLite, plus an in-memory store for tests

Webhooks, the rest of payment methods, invoices, coupons and checkout come
next.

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

## Subscriptions

Start a subscription with a builder. `create` takes a payment method ID from
your front end and makes it the customer's default:

```rust
let subscription = user
    .new_subscription("default", "price_monthly")
    .trial_days(14)
    .create(Some("pm_123"))
    .await?;
```

A first payment that needs the customer, such as a 3D Secure step, returns
`Error::IncompletePayment` with the payment. The subscription is stored
either way.

Check access from the database, with no call to Stripe:

```rust
user.subscribed("default").await?;
user.on_trial("default").await?;
user.subscribed_to_price(&["price_monthly"], "default").await?;
```

Change a subscription. Each change goes to Stripe first, then to the
database:

```rust
let mut subscription = user.subscription("default").await?.expect("subscribed");

subscription.swap("price_yearly").await?;
subscription.no_prorate().swap("price_monthly").await?;
subscription.increment_quantity(2).await?;
subscription.update_quantity_for("price_seats", 10).await?;
subscription.add_price("price_support", Some(1), Options::new()).await?;
subscription.extend_trial(Utc::now() + Duration::days(7)).await?;

subscription.cancel(Options::new()).await?; // runs until the period ends
subscription.resume().await?;               // only during that grace period
subscription.cancel_now(Options::new()).await?;
```

A generic trial needs no subscription: set `trial_ends_at` on your model and
check `user.on_generic_trial()`.

## Database

The `sqlx` store keeps the Stripe customer ID in `stripe_id`, `pm_type`,
`pm_last_four` and `trial_ends_at` columns on your users table, and the
subscriptions in `subscriptions` and `subscription_items` tables. The table
and key names are configurable.

The crate ships migrations for new databases. A database that already has
these tables and columns works as it is: skip the migrations.

### UUID user keys

The migrations create `subscriptions.user_id` as an integer. For UUID keys,
change that column to `uuid` (Postgres) or `char(36)` (MySQL), and set the
key type:

```rust
let store = SqlxStore::postgres(pool)
    .billable_key_type(KeyType::Uuid)
    .build()?;
```

Name another foreign key column with `.billable_foreign_key("account_id")`.

### Time zone

Timestamps are stored without a time zone, as UTC by default. When another
application writes the same tables in local time, set its zone:

```rust
use cashier_sqlx::chrono_tz::Europe::London;

let store = SqlxStore::postgres(pool).timezone(London).build()?;
```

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
