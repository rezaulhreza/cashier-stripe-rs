# cashier-stripe-rs

Stripe subscriptions and billing for Rust.

It works in any framework. Your Axum, Actix Web, Laravel Rust or plain Tokio
code calls it the same way, and the webhook and payment page routes are a
few lines of glue in each.

It keeps your existing billing tables. The database store reads and writes
the Stripe columns on your `users` table and the `subscriptions` and
`subscription_items` tables, with the table, key and column names you
already use. A new project can create them with the bundled migrations.

```rust
user.new_subscription("default", "price_monthly")
    .trial_days(14)
    .create(Some(payment_method_id))
    .await?;

if user.subscribed("default").await? {
    // ...
}
```

## Crates

| Crate | What it does |
| --- | --- |
| [`cashier-stripe-rs`](https://crates.io/crates/cashier-stripe-rs) | Customers, subscriptions, payments, invoices, webhooks and the payment page. Imported as `cashier`. |
| [`cashier-stripe-rs-sqlx`](https://crates.io/crates/cashier-stripe-rs-sqlx) | The database store for Postgres, MySQL and SQLite. |
| [`cashier-stripe-rs-pdf`](https://crates.io/crates/cashier-stripe-rs-pdf) | PDF invoices, written in pure Rust. |

API documentation: https://docs.rs/cashier-stripe-rs

## Features

- create, update, sync and fetch the Stripe customer of any model
- subscriptions with trials, quantities, several prices, swaps,
  cancellation and resumption, stored in your database
- Stripe webhooks that keep the database in step with Stripe, with hooks
  for your own emails and handlers, and a command that creates the endpoint
- a payment confirmation page for 3D Secure and failed payments
- payment methods, setup intents and the default payment method
- single charges, refunds and Stripe Checkout
- invoices with their lines, payments, discounts and taxes, and PDF
  downloads
- coupons and promotion codes
- the customer balance
- usage billing with Stripe billing meters
- billing portal links
- tax IDs and tax exemption
- a store for Postgres, MySQL and SQLite, plus an in-memory store for tests

## Install

```toml
[dependencies]
cashier-stripe-rs = "1"
cashier-stripe-rs-sqlx = { version = "1", features = ["postgres"] }
# Only for PDF invoices:
cashier-stripe-rs-pdf = "1"
```

Rust 1.94 or newer is required.

The Stripe client is `async-stripe` 1.0.0-rc.10, pinned to that exact
version because `async-stripe` 1.0 is not yet stable. It sends Stripe API
version `2026-09-30.endive`. Use the re-exported `cashier::stripe` and
`cashier::stripe_shared` types instead of adding `async-stripe` to your own
`Cargo.toml`, so the versions cannot differ.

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

`CashierConfig::from_env` reads `STRIPE_SECRET`, `STRIPE_KEY`,
`STRIPE_WEBHOOK_SECRET` and the other settings from the environment.
`into_builder` adds what the environment cannot hold, such as event
listeners. Calls send options to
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

## Payment methods

Collect a card with a setup intent and Stripe.js, then make it the default:

```rust
let intent = user.create_setup_intent(Options::new()).await?;
// The front end confirms `intent.client_secret` and returns a payment method ID.
user.update_default_payment_method("pm_123").await?;

user.has_default_payment_method();                   // reads pm_type, no request
let cards = user.payment_methods(Some("card"), Options::new()).await?;
user.delete_payment_method("pm_123").await?;
```

`update_default_payment_method_from_stripe` copies the default from Stripe
into the `pm_type` and `pm_last_four` columns.

## Single charges

```rust
let payment = user.charge(1000, "pm_123", Options::new()).await?; // $10.00
println!("{}", payment.amount());

let payment = user.pay(1000, Options::new()).await?; // the front end confirms it
user.refund(payment.id(), Options::new()).await?;
```

A charge that needs 3D Secure returns `Error::IncompletePayment` with the
payment, so the front end can finish it.

## Invoices

```rust
user.invoice_for("One-off setup", 4900, Options::new(), Options::new()).await?;

for invoice in user.invoices(Options::new()).await? {
    println!("{} {}", invoice.date(), invoice.total());
}

let invoice = user.find_invoice_or_fail("in_123").await?;
let upcoming = user.upcoming_invoice(Options::new()).await?;
```

`find_invoice_or_fail` returns `Error::NotOwned` for an invoice of another
customer and `Error::NotFound` for a missing one: answer them with 403 and
404. An `Invoice` gives the totals, balances, discounts, taxes and lines
that an invoice page shows.

For PDF invoices, add `cashier-stripe-rs-pdf` and register its renderer:

```rust
use cashier::InvoiceData;
use cashier_pdf::PdfInvoiceRenderer;

let config = CashierConfig::from_env()?
    .into_builder()
    .invoice_renderer(PdfInvoiceRenderer::new())
    .build();

let data = InvoiceData::default()
    .vendor("Example Ltd")
    .product("Example Pro")
    .street("1 High Street")
    .location("London, SW1A 1AA")
    .vendor_vat("GB123456789");
let file = user.download_invoice("in_123", &data, None).await?;
// Respond with `file.bytes`, `file.content_type()` and
// `file.content_disposition()`.
```

The PDF shows your details, the customer, every line with its period and
tax rate, the discounts, taxes and totals, and continues on more pages when
needed. It uses the built-in Helvetica font, so it covers English and
Western European text; other characters print as `?`. A4 is the default:
`PdfInvoiceRenderer::new().paper(Paper::Letter)` changes it. To render
another way, implement `InvoiceRenderer` for your own type: it receives an
`InvoiceDocument` with every value already formatted.

## Coupons and promotion codes

```rust
user.new_subscription("default", "price_monthly")
    .with_coupon("launch")
    .create(Some("pm_123"))
    .await?;

user.apply_promotion_code("promo_123").await?; // the primary subscription
if let Some(code) = user.find_active_promotion_code("WELCOME", Options::new()).await? {
    subscription.apply_promotion_code(code.id()).await?;
}
let discount = subscription.discount().await?;
```

## Taxes

Turn on Stripe Tax with `CashierConfig::builder(..).calculate_taxes()`. New
subscriptions, invoices and Checkout sessions then ask Stripe to calculate
tax. Tax rates of your own go in `Billable::tax_rates` and
`Billable::price_tax_rates`, or in the `tax_rates` option of an invoice
item.

## Customer balance

```rust
user.credit_balance(500, Some("Sorry for the outage"), Options::new()).await?;
println!("{}", user.balance().await?); // "-$5.00", a credit
let transactions = user.balance_transactions(10, Options::new()).await?;
```

## Usage billing

Create a billing meter in Stripe and a metered price on it, then report
usage:

```rust
let mut subscription = user
    .new_subscription("default", Vec::<String>::new())
    .metered_price("price_per_request")
    .create(Some("pm_123"))
    .await?;

subscription.report_usage(25, None).await?;
let usage = subscription.usage_records(Options::new()).await?;
```

`user.report_meter_event(event_name, quantity, options)` reports usage
without a subscription.

## Checkout

Send the customer to a Stripe-hosted page:

```rust
let checkout = user
    .checkout([("price_tshirt", 2)], opts!({
        "success_url": "https://example.com/thanks?session={CHECKOUT_SESSION_ID}",
        "cancel_url": "https://example.com/cart",
    }), Options::new())
    .await?;
// Redirect with 303 See Other to `checkout.url()`.

let checkout = user
    .new_subscription("default", "price_monthly")
    .trial_days(14)
    .allow_promotion_codes()
    .checkout(Options::new(), Options::new())
    .await?;
```

The webhook stores a subscription that a Checkout session creates. Set
`checkout_return_url` on the configuration to give sessions without URLs a
place to return to. `CheckoutBuilder` adds a coupon or tax ID collection,
and `Checkout::guest()` starts a session for a visitor without an account.

## Webhooks

Stripe tells your app about changes made outside it: a renewal that failed,
a subscription cancelled in the dashboard, a card the bank replaced. Point a
Stripe webhook endpoint at a route of your app, and pass the raw body and the
`Stripe-Signature` header to `cashier::webhook::handle`. It checks the
signature, updates the database and returns the status to send back.

Set the signing secret from the Stripe dashboard, or from `stripe listen`
when you work locally. Requests are refused without it.

```rust
let config = CashierConfig::builder(secret_key)
    .webhook_secret("whsec_...")
    .build();
```

`CashierConfig::from_env` reads `STRIPE_WEBHOOK_SECRET`, and
`STRIPE_WEBHOOK_TOLERANCE` for the age a signature may have, in seconds
(300 by default).

Enable these events on the endpoint:

```text
customer.subscription.created
customer.subscription.updated
customer.subscription.deleted
customer.updated
customer.deleted
payment_method.automatically_updated
invoice.payment_action_required
invoice.payment_succeeded
```

To create the endpoint with these events, run the command from the `cli`
feature. It prints the signing secret:

```text
cargo install cashier-stripe-rs --features cli
STRIPE_SECRET=sk_test_... cashier-stripe-webhook --url https://example.com/stripe/webhook
```

`--events`, `--api-version` and `--disabled` change the defaults.
`cashier::webhook::create_endpoint` does the same from code.

The route needs the body exactly as Stripe sent it, so read it as bytes,
not as parsed JSON.

### Axum

```rust
use axum::{Router, body::Bytes, http::{HeaderMap, StatusCode}, routing::post};

async fn stripe_webhook(headers: HeaderMap, body: Bytes) -> (StatusCode, &'static str) {
    let signature = headers.get("stripe-signature").and_then(|value| value.to_str().ok());
    let response = cashier::webhook::handle(&body, signature).await;
    if let Some(error) = response.error() {
        tracing::warn!(%error, "Stripe webhook failed");
    }
    let status = StatusCode::from_u16(response.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, response.body())
}

let app = Router::new().route("/stripe/webhook", post(stripe_webhook));
```

### Actix Web

```rust
use actix_web::{HttpRequest, HttpResponse, http::StatusCode, post, web};

#[post("/stripe/webhook")]
async fn stripe_webhook(request: HttpRequest, body: web::Bytes) -> HttpResponse {
    let signature = request
        .headers()
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok());
    let response = cashier::webhook::handle(&body, signature).await;
    let status = StatusCode::from_u16(response.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    HttpResponse::build(status).body(response.body())
}
```

### Laravel Rust

Register the route in `src/routes/api.rs`, which has no session and no CSRF
check:

```rust
pub fn routes(route: &mut Router) {
    route.post("/stripe/webhook", webhooks::stripe);
}
```

Laravel Rust puts `/api` in front of every route in that file, so the
endpoint URL that you give Stripe is `https://example.com/api/stripe/webhook`.

The handler, for example in `src/http/handlers/webhooks.rs`:

```rust
use laravel::prelude::*;

pub async fn stripe(request: Request) -> laravel::Result<(StatusCode, &'static str)> {
    let payload = request.content().or_abort(400)?;
    let response =
        cashier::webhook::handle(payload.as_ref(), request.header("stripe-signature")).await;
    let status = StatusCode::from_u16(response.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    Ok((status, response.body()))
}
```

This is tested with Laravel Rust 0.2. Laravel Rust is still before 1.0, so
check it against the version you use.

### Events and your own handlers

Implement `CashierEvents` to react to webhooks, for example to email a
customer whose payment needs a 3D Secure step:

```rust
use cashier::{CashierEvents, Payment, async_trait, store::BillableRecord};

struct Mailer;

#[async_trait]
impl CashierEvents for Mailer {
    async fn payment_action_required(&self, billable: &BillableRecord, payment: &Payment) {
        // Queue an email with a link to confirm `payment.id()`.
    }
}

let config = CashierConfig::builder(secret_key)
    .webhook_secret(webhook_secret)
    .events(Mailer)
    .build();
```

`webhook_received` and `webhook_handled` run for every event. Handle other
event types, or replace a built-in handler, by event type:

```rust
let config = CashierConfig::builder(secret_key)
    .webhook_secret(webhook_secret)
    .webhook_handler("charge.refunded", |event: serde_json::Value| async move {
        refunds::record(&event["data"]["object"]).await?;
        Ok(())
    })
    .build();
```

A handler that returns an error makes the webhook answer 500, and Stripe
sends the event again later. An unknown event type gets 200.

In tests, sign a body with `cashier::testing::sign_webhook` (feature
`test-support`) and send it to your route.

## Payment confirmation page

Some payments need the customer: the bank asks for 3D Secure, or the card
fails and another one is needed. Calls that charge return
`Error::IncompletePayment` with the payment. Send the customer to a page
that shows the payment and confirms it with Stripe.js.

`cashier::payment_page::show` builds that page. Serve it on a GET route,
pass the payment intent ID, the request host and the raw query string, and
send the customer to `/stripe/payment/{id}?redirect=/billing`. The
`redirect` value is where the "Go back" link leads; a value that points to
another host is refused with 403. The page needs the publishable key
(`STRIPE_KEY` or `CashierConfigBuilder::key`).

```rust
use axum::{extract::{Path, RawQuery}, http::{HeaderMap, StatusCode, header}, response::IntoResponse};
use cashier::payment_page::{self, PaymentPageRequest};

async fn stripe_payment(
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> impl IntoResponse {
    let host = headers.get(header::HOST).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let request = PaymentPageRequest::new(host).query(query.as_deref().unwrap_or_default());
    let response = payment_page::show(&id, &request).await;
    let status = StatusCode::from_u16(response.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, [(header::CONTENT_TYPE, response.content_type())], response.body().to_owned())
}

let app = Router::new().route("/stripe/payment/{id}", get(stripe_payment));
```

To use your own template, load the data with `PaymentPage::load` and render
it yourself.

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
off the default features of each crate you use and enable `rustls`:

```toml
cashier-stripe-rs = { version = "1", default-features = false, features = ["rustls"] }
cashier-stripe-rs-sqlx = { version = "1", default-features = false, features = ["rustls", "postgres"] }
```

## Testing

```sh
cargo test --workspace --all-features
```

The PDF tests need neither a database nor a Stripe key.
Database tests run against Postgres and MySQL when `CASHIER_TEST_POSTGRES_URL`
and `CASHIER_TEST_MYSQL_URL` are set (`-- --include-ignored`). Stripe
test-mode tests read a `sk_test_` key from `STRIPE_SECRET` or `.env.test` and
refuse live keys.

## Licence

MIT
