//! Runs the Stripe webhook handlers against each database backend.
//!
//! The events here need no Stripe request, so the Stripe client points at an
//! address where nothing listens. The SQLite test always runs. The Postgres
//! and MySQL tests are ignored unless the environment names a server, as in
//! `conformance.rs`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
#![allow(
    unused_imports,
    dead_code,
    reason = "a build can enable fewer backends"
)]

mod support;

use std::sync::Arc;

use cashier::store::{BillableId, SubscriptionQuery, SubscriptionRecord};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::sign_webhook;
use cashier::{Cashier, CashierConfig};
use cashier_sqlx::SqlxStore;
use serde_json::{Value, json};
use sqlx::types::chrono::{DateTime, TimeZone, Utc};

const SECRET: &str = "whsec_test";

fn at(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(seconds, 0).unwrap()
}

/// Signs `object` as an event of `type_`, sends it and checks that it was
/// handled.
async fn send(cashier: &Arc<Cashier>, type_: &str, object: Value) {
    let body = json!({ "id": "evt_1", "type": type_, "data": { "object": object } }).to_string();
    let header = sign_webhook(body.as_bytes(), SECRET, Utc::now().timestamp() - 10);
    let response = Cashier::scope(
        Arc::clone(cashier),
        cashier::webhook::handle(body.as_bytes(), Some(&header)),
    )
    .await;
    assert_eq!(
        response.status(),
        200,
        "{type_} failed: {:?}",
        response.error()
    );
}

fn subscription_object(id: &str, items: &[(&str, &str, u64)]) -> Value {
    json!({
        "id": id,
        "customer": "cus_foo",
        "status": "active",
        "cancel_at_period_end": false,
        "items": { "data": items.iter().map(|(item, price, quantity)| json!({
            "id": item,
            "price": { "id": price, "product": "prod_1" },
            "quantity": quantity,
        })).collect::<Vec<_>>() },
    })
}

async fn find(cashier: &Cashier, stripe_id: &str) -> Option<SubscriptionRecord> {
    cashier
        .store()
        .find_subscription_by_stripe_id(stripe_id)
        .await
        .unwrap()
}

/// Sends each event type that changes the store and checks the rows.
/// Billable 1 must exist, with no Stripe customer ID.
async fn webhook_scenarios(store: SqlxStore) {
    let config = CashierConfig::builder("sk_test_123")
        .api_base("http://127.0.0.1:9")
        .webhook_secret(SECRET)
        .build();
    let cashier = Arc::new(Cashier::new(config, store).unwrap());
    let store = cashier.store();
    let user = BillableId::Int(1);
    store
        .set_billable_stripe_id(&user, Some("cus_foo"))
        .await
        .unwrap();
    store
        .set_billable_payment_method(&user, Some("visa"), Some("4242"))
        .await
        .unwrap();
    store
        .set_billable_trial_ends_at(&user, Some(at(1_900_000_000)))
        .await
        .unwrap();

    subscription_lifecycle(&cashier, &user).await;
    expiry_and_customer_deletion(&cashier, &user).await;
}

/// Created, updated and deleted events for one subscription.
async fn subscription_lifecycle(cashier: &Arc<Cashier>, user: &BillableId) {
    let store = cashier.store();

    // Created: the subscription and its item are stored, and the generic
    // trial ends.
    send(
        cashier,
        "customer.subscription.created",
        subscription_object("sub_foo", &[("si_a", "price_a", 10)]),
    )
    .await;
    let created = find(cashier, "sub_foo").await.unwrap();
    assert_eq!(&created.billable_id, user);
    assert_eq!(created.type_, "default");
    assert_eq!(created.stripe_status, SubscriptionStatus::Active);
    assert_eq!(
        (created.stripe_price.as_deref(), created.quantity),
        (Some("price_a"), Some(10))
    );
    assert_eq!(created.items.len(), 1);
    assert_eq!(
        store
            .find_billable(user)
            .await
            .unwrap()
            .unwrap()
            .trial_ends_at,
        None
    );

    // Updated: the prices, the items and the cancellation follow Stripe.
    let mut updated =
        subscription_object("sub_foo", &[("si_b", "price_b", 2), ("si_c", "price_c", 3)]);
    updated["cancel_at"] = json!(1_900_000_000);
    updated["trial_end"] = json!(1_890_000_000);
    send(cashier, "customer.subscription.updated", updated).await;
    let record = find(cashier, "sub_foo").await.unwrap();
    assert_eq!(record.id, created.id);
    assert_eq!((record.stripe_price, record.quantity), (None, None));
    assert_eq!(record.ends_at, Some(at(1_900_000_000)));
    assert_eq!(record.trial_ends_at, Some(at(1_890_000_000)));
    let items: Vec<_> = record
        .items
        .iter()
        .map(|item| {
            (
                item.stripe_id.as_str(),
                item.stripe_price.as_str(),
                item.quantity,
            )
        })
        .collect();
    assert_eq!(
        items,
        [("si_b", "price_b", Some(2)), ("si_c", "price_c", Some(3))]
    );

    // Deleted: the subscription is cancelled now and has no trial.
    send(
        cashier,
        "customer.subscription.deleted",
        json!({ "id": "sub_foo", "customer": "cus_foo" }),
    )
    .await;
    let record = find(cashier, "sub_foo").await.unwrap();
    assert_eq!(record.stripe_status, SubscriptionStatus::Canceled);
    assert_eq!(record.trial_ends_at, None);
    assert!(record.ends_at.unwrap() <= Utc::now());
}

/// An expired first payment, then a deleted customer.
async fn expiry_and_customer_deletion(cashier: &Arc<Cashier>, user: &BillableId) {
    let store = cashier.store();

    // An expired first payment removes the subscription and its items.
    send(
        cashier,
        "customer.subscription.updated",
        subscription_object("sub_expired", &[("si_x", "price_x", 1)]),
    )
    .await;
    assert!(find(cashier, "sub_expired").await.is_some());
    send(
        cashier,
        "customer.subscription.updated",
        json!({ "id": "sub_expired", "customer": "cus_foo", "status": "incomplete_expired" }),
    )
    .await;
    assert!(find(cashier, "sub_expired").await.is_none());

    // A deleted customer loses its Stripe columns and every subscription is
    // cancelled.
    send(
        cashier,
        "customer.subscription.created",
        subscription_object("sub_second", &[("si_y", "price_y", 1)]),
    )
    .await;
    send(cashier, "customer.deleted", json!({ "id": "cus_foo" })).await;
    let billable = store.find_billable(user).await.unwrap().unwrap();
    assert_eq!(
        (
            billable.stripe_id,
            billable.pm_type,
            billable.pm_last_four,
            billable.trial_ends_at
        ),
        (None, None, None, None)
    );
    let subscriptions = store
        .subscriptions(&SubscriptionQuery::new().billable(user.clone()))
        .await
        .unwrap();
    assert_eq!(subscriptions.len(), 2);
    assert!(
        subscriptions
            .iter()
            .all(|record| record.stripe_status == SubscriptionStatus::Canceled)
    );
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_store_follows_webhooks() {
    let pool = support::sqlite::migrated_pool("id integer primary key").await;
    sqlx::query("insert into users (id, name) values (1, 'Test')")
        .execute(&pool)
        .await
        .unwrap();
    webhook_scenarios(SqlxStore::sqlite(pool).build().unwrap()).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_POSTGRES_URL"]
async fn postgres_store_follows_webhooks() {
    let (pool, schema) = support::postgres::migrated_pool("id bigint primary key").await;
    sqlx::query("insert into users (id, name) values (1, 'Test')")
        .execute(&pool)
        .await
        .unwrap();
    webhook_scenarios(SqlxStore::postgres(pool.clone()).build().unwrap()).await;
    support::postgres::drop_schema(pool, &schema).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
#[ignore = "needs CASHIER_TEST_MYSQL_URL"]
async fn mysql_store_follows_webhooks() {
    let (pool, database) = support::mysql::migrated_pool("id bigint unsigned primary key").await;
    sqlx::query("insert into users (id, name) values (1, 'Test')")
        .execute(&pool)
        .await
        .unwrap();
    webhook_scenarios(SqlxStore::mysql(pool.clone()).build().unwrap()).await;
    support::mysql::drop_database(pool, &database).await;
}
