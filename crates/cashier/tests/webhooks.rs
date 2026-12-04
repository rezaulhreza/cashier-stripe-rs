//! Tests for `cashier::webhook::handle`. Each test signs its event, sends it
//! through `handle` and checks the response, the listener and the store.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cashier::store::{
    BillableId, BillableRecord, MemoryStore, NewSubscription, NewSubscriptionItem, Store,
    SubscriptionRecord,
};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::sign_webhook;
use cashier::webhook::{WebhookResponse, WebhookSignatureError, handle};
use cashier::{Cashier, CashierConfig, CashierConfigBuilder, CashierEvents, Error, Payment};
use chrono::{DateTime, TimeZone, Utc};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use serde_json::{Value, json};
use support::{RacingStore, StripeItem, card_json, payment_intent_json, subscription_json};

const SECRET: &str = "whsec_test";

/// The hooks the listener saw, in order.
#[derive(Debug, Clone, Default)]
struct Recorder {
    log: Arc<Mutex<Vec<String>>>,
}

impl Recorder {
    fn push(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
    }

    fn entries(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

#[cashier::async_trait]
impl CashierEvents for Recorder {
    async fn webhook_received(&self, payload: &Value) {
        self.push(format!("received {}", payload["type"].as_str().unwrap()));
    }

    async fn webhook_handled(&self, payload: &Value) {
        self.push(format!("handled {}", payload["type"].as_str().unwrap()));
    }

    async fn payment_action_required(&self, billable: &BillableRecord, payment: &Payment) {
        self.push(format!("payment {} {}", billable.id, payment.id()));
    }
}

/// A Cashier with the test secret, the given listener and Stripe at
/// `api_base`.
fn cashier(
    api_base: &str,
    store: impl Store,
    configure: impl FnOnce(CashierConfigBuilder) -> CashierConfigBuilder,
) -> Arc<Cashier> {
    let builder = CashierConfig::builder("sk_test_123")
        .api_base(api_base)
        .webhook_secret(SECRET);
    Arc::new(Cashier::new(configure(builder).build(), store).unwrap())
}

fn event(type_: &str, object: impl Into<Value>) -> Value {
    let object = object.into();
    json!({ "id": "evt_1", "object": "event", "type": type_, "data": { "object": object } })
}

/// Sends a body signed ten seconds ago, well inside the default tolerance.
async fn send_raw(cashier: Arc<Cashier>, body: &[u8], secret: &str, age: i64) -> WebhookResponse {
    let header = sign_webhook(body, secret, Utc::now().timestamp() - age);
    Cashier::scope(cashier, handle(body, Some(&header))).await
}

async fn send(cashier: Arc<Cashier>, event: &Value) -> WebhookResponse {
    send_raw(cashier, event.to_string().as_bytes(), SECRET, 10).await
}

/// Sends an event and checks that it was handled.
async fn send_ok(cashier: Arc<Cashier>, event: &Value) {
    let response = send(cashier, event).await;
    assert_eq!(response.status(), 200, "{:?}", response.error());
}

/// A store with billable 1, whose Stripe customer ID is `stripe_id`.
async fn store_with_customer(stripe_id: &str) -> MemoryStore {
    let store = MemoryStore::default();
    store.insert_billable(1);
    store
        .set_billable_stripe_id(&BillableId::Int(1), Some(stripe_id))
        .await
        .unwrap();
    store
}

#[tokio::test]
async fn handled_event_fires_received_then_handled() {
    let recorder = Recorder::default();
    let calls = recorder.clone();
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| {
        b.events(recorder.clone())
            .webhook_handler("charge.succeeded", move |event: Value| {
                let calls = calls.clone();
                async move {
                    calls.push(format!("handler {}", event["data"]["object"]["id"]));
                    Ok(())
                }
            })
    });

    let response = send(cashier, &event("charge.succeeded", json!({ "id": "ch_1" }))).await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), "Webhook Handled");
    assert!(response.error().is_none());
    assert_eq!(
        recorder.entries(),
        [
            "received charge.succeeded",
            "handler \"ch_1\"",
            "handled charge.succeeded"
        ]
    );
}

#[tokio::test]
async fn unknown_event_returns_200_with_an_empty_body() {
    let recorder = Recorder::default();
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| {
        b.events(recorder.clone())
    });

    let response = send(cashier, &event("foo.bar", json!({}))).await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), "");
    assert_eq!(recorder.entries(), ["received foo.bar"]);
}

#[tokio::test]
async fn signature_from_another_secret_returns_403() {
    let recorder = Recorder::default();
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| {
        b.events(recorder.clone())
    });
    let body = event("foo.bar", json!({})).to_string();

    let response = send_raw(cashier, body.as_bytes(), "whsec_other", 10).await;

    assert_eq!(response.status(), 403);
    assert!(matches!(
        response.error(),
        Some(Error::WebhookSignature(
            WebhookSignatureError::NoMatchingSignature
        ))
    ));
    assert_eq!(recorder.entries(), Vec::<String>::new());
}

#[tokio::test]
async fn changed_body_returns_403() {
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| b);
    let body = event("foo.bar", json!({})).to_string();
    let header = sign_webhook(body.as_bytes(), SECRET, Utc::now().timestamp());
    let changed = body.replace("foo.bar", "foo.baz");

    let response = Cashier::scope(cashier, handle(changed.as_bytes(), Some(&header))).await;

    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn missing_header_returns_403() {
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| b);

    let response = Cashier::scope(cashier, handle(b"{}", None)).await;

    assert_eq!(response.status(), 403);
    assert!(matches!(
        response.error(),
        Some(Error::WebhookSignature(
            WebhookSignatureError::MissingHeader
        ))
    ));
}

#[tokio::test]
async fn missing_secret_returns_403() {
    let config = CashierConfig::builder("sk_test_123").build();
    let cashier = Arc::new(Cashier::new(config, MemoryStore::default()).unwrap());
    let body = event("foo.bar", json!({})).to_string();

    let response = send_raw(cashier, body.as_bytes(), SECRET, 10).await;

    assert_eq!(response.status(), 403);
    assert!(matches!(
        response.error(),
        Some(Error::WebhookSignature(
            WebhookSignatureError::MissingSecret
        ))
    ));
}

#[tokio::test]
async fn timestamp_an_hour_old_returns_403() {
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| b);
    let body = event("foo.bar", json!({})).to_string();

    let response = send_raw(cashier, body.as_bytes(), SECRET, 3600).await;

    assert_eq!(response.status(), 403);
    assert!(matches!(
        response.error(),
        Some(Error::WebhookSignature(
            WebhookSignatureError::TimestampOutsideTolerance
        ))
    ));
}

#[tokio::test]
async fn wider_tolerance_accepts_an_hour_old_timestamp() {
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| {
        b.webhook_tolerance(Duration::from_secs(7200))
    });
    let body = event("foo.bar", json!({})).to_string();

    let response = send_raw(cashier, body.as_bytes(), SECRET, 3600).await;

    assert_eq!(response.status(), 200);
}

#[tokio::test]
async fn body_that_is_not_json_returns_400() {
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| b);

    let response = send_raw(cashier, b"not json", SECRET, 10).await;

    assert_eq!(response.status(), 400);
    assert!(matches!(
        response.error(),
        Some(Error::InvalidWebhookPayload(_))
    ));
}

#[tokio::test]
async fn event_without_a_type_returns_400() {
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| b);

    let response = send_raw(cashier, br#"{"id":"evt_1"}"#, SECRET, 10).await;

    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn custom_handler_replaces_the_built_in_handler() {
    let store = store_with_customer("cus_1").await;
    let cashier = cashier("http://127.0.0.1:9", store.clone(), |b| {
        b.webhook_handler("customer.deleted", |_event: Value| async { Ok(()) })
    });

    let response = send(
        cashier,
        &event("customer.deleted", json!({ "id": "cus_1" })),
    )
    .await;

    assert_eq!(response.status(), 200);
    let billable = store
        .find_billable(&BillableId::Int(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(billable.stripe_id.as_deref(), Some("cus_1"));
}

#[tokio::test]
async fn failing_handler_returns_500_and_skips_handled() {
    let recorder = Recorder::default();
    let cashier = cashier("http://127.0.0.1:9", MemoryStore::default(), |b| {
        b.events(recorder.clone())
            .webhook_handler("charge.succeeded", |_event: Value| async {
                Err("mail server down".into())
            })
    });

    let response = send(cashier, &event("charge.succeeded", json!({}))).await;

    assert_eq!(response.status(), 500);
    assert_eq!(response.body(), "");
    let error = response.error().unwrap();
    assert!(matches!(error, Error::WebhookHandler(_)));
    assert_eq!(
        std::error::Error::source(error).unwrap().to_string(),
        "mail server down"
    );
    assert_eq!(recorder.entries(), ["received charge.succeeded"]);
}

#[tokio::test]
async fn handle_without_cashier_returns_500() {
    let response = handle(b"{}", Some("t=1,v1=00")).await;

    assert_eq!(response.status(), 500);
    assert!(matches!(response.error(), Some(Error::NotInitialised)));
}

// Built-in handlers.

/// No Stripe server listens here, so a test that sends a request fails.
const NO_STRIPE: &str = "http://127.0.0.1:9";

fn at(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(seconds, 0).unwrap()
}

async fn subscription(store: &MemoryStore, stripe_id: &str) -> Option<SubscriptionRecord> {
    store
        .find_subscription_by_stripe_id(stripe_id)
        .await
        .unwrap()
}

async fn billable_1(store: &MemoryStore) -> BillableRecord {
    store
        .find_billable(&BillableId::Int(1))
        .await
        .unwrap()
        .unwrap()
}

/// Stores subscription `sub_foo` of type `main` for billable 1, with one item.
async fn stored_subscription(store: &MemoryStore, trial_ends_at: Option<DateTime<Utc>>) {
    store
        .insert_subscription(&NewSubscription {
            billable_id: BillableId::Int(1),
            type_: "main".to_owned(),
            stripe_id: "sub_foo".to_owned(),
            stripe_status: SubscriptionStatus::Active,
            stripe_price: Some("price_foo".to_owned()),
            quantity: Some(1),
            trial_ends_at,
            ends_at: None,
            items: vec![NewSubscriptionItem {
                stripe_id: "si_old".to_owned(),
                stripe_product: "prod_bar".to_owned(),
                stripe_price: "price_bar".to_owned(),
                meter_id: None,
                quantity: Some(1),
                meter_event_name: None,
            }],
        })
        .await
        .unwrap();
}

/// A subscription event object for `cus_foo` with one item `bar` of
/// `price_foo` and the given quantity.
fn subscription_object(quantity: u64) -> Value {
    json!({
        "id": "sub_foo",
        "customer": "cus_foo",
        "cancel_at_period_end": false,
        "items": { "data": [{
            "id": "bar",
            "price": { "id": "price_foo", "product": "prod_bar" },
            "quantity": quantity,
        }] },
        "status": "active",
    })
}

#[tokio::test]
async fn subscription_created_stores_the_subscription_and_items() {
    let store = store_with_customer("cus_foo").await;
    store
        .set_billable_trial_ends_at(&BillableId::Int(1), Some(at(1_900_000_000)))
        .await
        .unwrap();
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);

    let response = send(
        cashier,
        &event("customer.subscription.created", subscription_object(10)),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.billable_id, BillableId::Int(1));
    assert_eq!(record.type_, "default");
    assert_eq!(record.stripe_status, SubscriptionStatus::Active);
    assert_eq!(record.stripe_price.as_deref(), Some("price_foo"));
    assert_eq!(record.quantity, Some(10));
    assert_eq!(record.trial_ends_at, None);
    assert_eq!(record.ends_at, None);
    assert_eq!(record.items.len(), 1);
    let item = &record.items[0];
    assert_eq!(
        (
            item.stripe_id.as_str(),
            item.stripe_product.as_str(),
            item.stripe_price.as_str(),
            item.quantity
        ),
        ("bar", "prod_bar", "price_foo", Some(10))
    );
    assert_eq!(billable_1(&store).await.trial_ends_at, None);
}

#[tokio::test]
async fn subscription_created_reads_the_type_and_trial_from_stripe() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["metadata"] = json!({ "type": "main", "name": "main" });
    object["trial_end"] = json!(1_900_000_000);
    object["status"] = json!("trialing");

    let response = send(cashier, &event("customer.subscription.created", object)).await;

    assert_eq!(response.status(), 200);
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.type_, "main");
    assert_eq!(record.stripe_status, SubscriptionStatus::Trialing);
    assert_eq!(record.trial_ends_at, Some(at(1_900_000_000)));
}

#[tokio::test]
async fn subscription_created_twice_keeps_one_row() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let created = event("customer.subscription.created", subscription_object(10));

    send_ok(Arc::clone(&cashier), &created).await;
    let response = send(cashier, &created).await;

    assert_eq!(response.status(), 200);
    let all = store
        .subscriptions(&cashier::store::SubscriptionQuery::new())
        .await
        .unwrap();
    assert_eq!(all.len(), 1);
}

#[tokio::test]
async fn subscription_created_with_a_metered_price_stores_the_meter() {
    let server = MockServer::start_async().await;
    let meter = server.mock(|when, then| {
        when.method(GET).path("/v1/billing/meters/mtr_1");
        then.status(200).body(
            json!({ "object": "billing.meter", "id": "mtr_1", "event_name": "api_requests" })
                .to_string(),
        );
    });
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(&server.base_url(), store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["items"]["data"][0]["price"]["recurring"] = json!({ "meter": "mtr_1" });
    object["items"]["data"][0]["quantity"] = Value::Null;

    let response = send(cashier, &event("customer.subscription.created", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    meter.assert();
    let item = subscription(&store, "sub_foo")
        .await
        .unwrap()
        .items
        .remove(0);
    assert_eq!(item.meter_id.as_deref(), Some("mtr_1"));
    assert_eq!(item.meter_event_name.as_deref(), Some("api_requests"));
    assert_eq!(item.quantity, None);
}

#[tokio::test]
async fn subscriptions_are_updated() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(5);
    object.as_object_mut().unwrap().remove("status");

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.type_, "main");
    assert_eq!(record.stripe_status, SubscriptionStatus::Active);
    assert_eq!(record.stripe_price.as_deref(), Some("price_foo"));
    assert_eq!(record.quantity, Some(5));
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
    assert_eq!(items, [("bar", "price_foo", Some(5))]);
}

#[tokio::test]
async fn subscription_with_several_items_has_no_single_price() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(5);
    object["items"]["data"] = json!([
        { "id": "si_a", "price": { "id": "price_a", "product": "prod_a" }, "quantity": 1 },
        { "id": "si_b", "price": { "id": "price_b", "product": "prod_b" }, "quantity": 2 },
    ]);

    send_ok(cashier, &event("customer.subscription.updated", object)).await;

    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!((record.stripe_price, record.quantity), (None, None));
    assert_eq!(record.items.len(), 2);
}

#[tokio::test]
async fn cancel_at_sets_the_end_of_the_subscription() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(5);
    object["cancel_at"] = json!(1_900_000_000);

    send_ok(cashier, &event("customer.subscription.updated", object)).await;

    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.ends_at, Some(at(1_900_000_000)));
}

#[tokio::test]
async fn null_trial_end_clears_the_trial() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, Some(Utc::now() + chrono::Duration::days(7))).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["trial_end"] = Value::Null;

    send_ok(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(
        subscription(&store, "sub_foo").await.unwrap().trial_ends_at,
        None
    );
}

#[tokio::test]
async fn missing_trial_end_keeps_the_trial() {
    let store = store_with_customer("cus_foo").await;
    let trial_end = at(Utc::now().timestamp() + 7 * 86_400);
    stored_subscription(&store, Some(trial_end)).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);

    send_ok(
        cashier,
        &event("customer.subscription.updated", subscription_object(1)),
    )
    .await;

    assert_eq!(
        subscription(&store, "sub_foo").await.unwrap().trial_ends_at,
        Some(trial_end)
    );
}

#[tokio::test]
async fn cancel_at_period_end_ends_at_the_item_period_end() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["cancel_at_period_end"] = json!(true);
    object["items"]["data"][0]["current_period_end"] = json!(1_900_000_000);

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.ends_at, Some(at(1_900_000_000)));
}

#[tokio::test]
async fn cancel_at_period_end_on_trial_ends_at_the_trial_end() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let trial_end = Utc::now().timestamp() + 7 * 86_400;
    let mut object = subscription_object(1);
    object["cancel_at_period_end"] = json!(true);
    object["trial_end"] = json!(trial_end);
    object["items"]["data"][0]["current_period_end"] = json!(trial_end + 86_400);

    send_ok(cashier, &event("customer.subscription.updated", object)).await;

    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.ends_at, Some(at(trial_end)));
}

#[tokio::test]
async fn cancel_at_period_end_without_item_periods_reads_the_subscription() {
    let server = MockServer::start_async().await;
    let retrieve = server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_foo");
        then.status(200).body(subscription_json(
            "sub_foo",
            "active",
            &[StripeItem::new("bar", "price_foo", Some(1))],
        ));
    });
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(&server.base_url(), store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["cancel_at_period_end"] = json!(true);

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    retrieve.assert();
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.ends_at, Some(at(1_702_592_000)));
}

#[tokio::test]
async fn cancelled_subscription_is_reactivated() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let mut record = subscription(&store, "sub_foo").await.unwrap();
    record.ends_at = Some(at(1_900_000_000));
    store.update_subscription(&record).await.unwrap();
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);

    send_ok(
        cashier,
        &event("customer.subscription.updated", subscription_object(1)),
    )
    .await;

    assert_eq!(subscription(&store, "sub_foo").await.unwrap().ends_at, None);
}

#[tokio::test]
async fn incomplete_expired_subscription_is_deleted() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let object = json!({ "id": "sub_foo", "customer": "cus_foo", "status": "incomplete_expired" });

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 200);
    assert!(subscription(&store, "sub_foo").await.is_none());
}

#[tokio::test]
async fn incomplete_expired_update_before_creation_stores_nothing() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let object = json!({ "id": "sub_foo", "customer": "cus_foo", "status": "incomplete_expired" });

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 200);
    assert!(subscription(&store, "sub_foo").await.is_none());
}

#[tokio::test]
async fn updated_before_created_inserts_the_subscription() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);

    let response = send(
        cashier,
        &event("customer.subscription.updated", subscription_object(3)),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.type_, "default");
    assert_eq!(record.stripe_status, SubscriptionStatus::Active);
    assert_eq!(record.quantity, Some(3));
    assert_eq!(record.items.len(), 1);
}

#[tokio::test]
async fn update_that_races_another_insert_updates_the_stored_subscription() {
    let store = store_with_customer("cus_foo").await;
    let rival = NewSubscription {
        billable_id: BillableId::Int(1),
        type_: "main".to_owned(),
        stripe_id: "sub_foo".to_owned(),
        stripe_status: SubscriptionStatus::Incomplete,
        stripe_price: None,
        quantity: None,
        trial_ends_at: None,
        ends_at: None,
        items: Vec::new(),
    };
    let racing = RacingStore::new(store.clone(), rival);
    let cashier = cashier(NO_STRIPE, racing, |b| b);

    let response = send(
        cashier,
        &event("customer.subscription.updated", subscription_object(3)),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.type_, "main");
    assert_eq!(record.stripe_status, SubscriptionStatus::Active);
    assert_eq!(record.quantity, Some(3));
}

#[tokio::test]
async fn new_subscription_without_a_status_is_an_invalid_payload() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(1);
    object.as_object_mut().unwrap().remove("status");

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 400);
    assert!(subscription(&store, "sub_foo").await.is_none());
}

#[tokio::test]
async fn update_keeps_the_stored_meter_event_name() {
    let store = store_with_customer("cus_foo").await;
    store
        .insert_subscription(&NewSubscription {
            billable_id: BillableId::Int(1),
            type_: "main".to_owned(),
            stripe_id: "sub_foo".to_owned(),
            stripe_status: SubscriptionStatus::Active,
            stripe_price: Some("price_foo".to_owned()),
            quantity: None,
            trial_ends_at: None,
            ends_at: None,
            items: vec![NewSubscriptionItem {
                stripe_id: "bar".to_owned(),
                stripe_product: "prod_bar".to_owned(),
                stripe_price: "price_foo".to_owned(),
                meter_id: Some("mtr_1".to_owned()),
                quantity: None,
                meter_event_name: Some("api_requests".to_owned()),
            }],
        })
        .await
        .unwrap();
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["items"]["data"][0]["price"]["recurring"] = json!({ "meter": "mtr_1" });
    object["items"]["data"][0]["quantity"] = Value::Null;

    let response = send(cashier, &event("customer.subscription.updated", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let item = subscription(&store, "sub_foo")
        .await
        .unwrap()
        .items
        .remove(0);
    assert_eq!(item.meter_event_name.as_deref(), Some("api_requests"));
}

#[tokio::test]
async fn deleted_subscription_is_marked_as_cancelled() {
    let store = store_with_customer("cus_foo").await;
    stored_subscription(&store, Some(at(Utc::now().timestamp() + 86_400))).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let before = Utc::now().timestamp();

    let response = send(
        cashier,
        &event(
            "customer.subscription.deleted",
            json!({ "id": "sub_foo", "customer": "cus_foo" }),
        ),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.stripe_status, SubscriptionStatus::Canceled);
    assert_eq!(record.trial_ends_at, None);
    let ends_at = record.ends_at.unwrap().timestamp();
    assert!(ends_at >= before && ends_at <= Utc::now().timestamp());
}

#[tokio::test]
async fn deleted_customer_clears_the_columns_and_cancels_every_subscription() {
    let store = store_with_customer("cus_foo").await;
    store
        .set_billable_payment_method(&BillableId::Int(1), Some("visa"), Some("4242"))
        .await
        .unwrap();
    store
        .set_billable_trial_ends_at(&BillableId::Int(1), Some(at(1_900_000_000)))
        .await
        .unwrap();
    stored_subscription(&store, None).await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);

    let response = send(
        cashier,
        &event("customer.deleted", json!({ "id": "cus_foo" })),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let billable = billable_1(&store).await;
    assert_eq!(
        billable,
        BillableRecord {
            id: BillableId::Int(1),
            stripe_id: None,
            pm_type: None,
            pm_last_four: None,
            trial_ends_at: None,
        }
    );
    let record = subscription(&store, "sub_foo").await.unwrap();
    assert_eq!(record.stripe_status, SubscriptionStatus::Canceled);
    assert!(record.ends_at.is_some());
}

/// Mocks `GET /v1/customers/cus_foo` with both defaults expanded.
fn mock_customer<'a>(
    server: &'a MockServer,
    invoice_default: &Value,
    default_source: &Value,
) -> httpmock::Mock<'a> {
    let body = json!({
        "object": "customer",
        "id": "cus_foo",
        "created": 1_700_000_000,
        "livemode": false,
        "default_source": default_source,
        "invoice_settings": { "default_payment_method": invoice_default },
    })
    .to_string();
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_foo")
            .query_param("expand[0]", "default_source")
            .query_param("expand[1]", "invoice_settings.default_payment_method");
        then.status(200).body(body);
    })
}

#[tokio::test]
async fn customer_updated_stores_the_default_card() {
    let server = MockServer::start_async().await;
    let card: Value =
        serde_json::from_str(&card_json("pm_1", "visa", "4242", Some("cus_foo"))).unwrap();
    let customer = mock_customer(&server, &card, &Value::Null);
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(&server.base_url(), store.clone(), |b| b);

    let response = send(
        cashier,
        &event("customer.updated", json!({ "id": "cus_foo" })),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    customer.assert();
    let billable = billable_1(&store).await;
    assert_eq!(billable.pm_type.as_deref(), Some("visa"));
    assert_eq!(billable.pm_last_four.as_deref(), Some("4242"));
}

#[tokio::test]
async fn customer_updated_without_a_default_clears_the_payment_method() {
    let server = MockServer::start_async().await;
    mock_customer(&server, &Value::Null, &Value::Null);
    let store = store_with_customer("cus_foo").await;
    store
        .set_billable_payment_method(&BillableId::Int(1), Some("visa"), Some("4242"))
        .await
        .unwrap();
    let cashier = cashier(&server.base_url(), store.clone(), |b| b);

    send_ok(
        cashier,
        &event("customer.updated", json!({ "id": "cus_foo" })),
    )
    .await;

    let billable = billable_1(&store).await;
    assert_eq!((billable.pm_type, billable.pm_last_four), (None, None));
}

#[tokio::test]
async fn customer_updated_reads_a_legacy_default_card() {
    let server = MockServer::start_async().await;
    mock_customer(
        &server,
        &Value::Null,
        &json!({ "object": "card", "id": "card_1", "brand": "Visa", "last4": "1111" }),
    );
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(&server.base_url(), store.clone(), |b| b);

    send_ok(
        cashier,
        &event("customer.updated", json!({ "id": "cus_foo" })),
    )
    .await;

    let billable = billable_1(&store).await;
    assert_eq!(billable.pm_type.as_deref(), Some("Visa"));
    assert_eq!(billable.pm_last_four.as_deref(), Some("1111"));
}

#[tokio::test]
async fn automatically_updated_payment_method_is_stored() {
    let server = MockServer::start_async().await;
    let card: Value =
        serde_json::from_str(&card_json("pm_1", "mastercard", "4444", Some("cus_foo"))).unwrap();
    mock_customer(&server, &card, &Value::Null);
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(&server.base_url(), store.clone(), |b| b);

    let response = send(
        cashier,
        &event(
            "payment_method.automatically_updated",
            json!({ "id": "pm_1", "object": "payment_method", "customer": "cus_foo" }),
        ),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    let billable = billable_1(&store).await;
    assert_eq!(billable.pm_type.as_deref(), Some("mastercard"));
    assert_eq!(billable.pm_last_four.as_deref(), Some("4444"));
}

#[tokio::test]
async fn payment_action_required_tells_the_listener() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices/in_1")
            .query_param("expand[0]", "payments");
        then.status(200).body(
            json!({
                "object": "invoice",
                "id": "in_1",
                "payments": { "object": "list", "data": [
                    { "payment": { "type": "payment_intent", "payment_intent": "pi_old" } },
                    { "payment": { "type": "payment_intent", "payment_intent": "pi_1" } },
                ] },
            })
            .to_string(),
        );
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_1");
        then.status(200)
            .body(payment_intent_json("pi_1", "requires_action"));
    });
    let store = store_with_customer("cus_foo").await;
    let recorder = Recorder::default();
    let cashier = cashier(&server.base_url(), store, |b| b.events(recorder.clone()));

    let response = send(
        cashier,
        &event(
            "invoice.payment_action_required",
            json!({ "id": "in_1", "customer": "cus_foo" }),
        ),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    assert_eq!(
        recorder.entries(),
        [
            "received invoice.payment_action_required",
            "payment 1 pi_1",
            "handled invoice.payment_action_required"
        ]
    );
}

#[tokio::test]
async fn payment_action_required_is_silent_during_an_on_session_checkout() {
    let store = store_with_customer("cus_foo").await;
    let recorder = Recorder::default();
    let cashier = cashier(NO_STRIPE, store, |b| b.events(recorder.clone()));
    let object = json!({
        "id": "in_foo",
        "customer": "cus_foo",
        "parent": {
            "type": "subscription_details",
            "subscription_details": {
                "subscription": "sub_foo",
                "metadata": { "is_on_session_checkout": "true" },
            },
        },
    });

    let response = send(cashier, &event("invoice.payment_action_required", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    assert!(
        !recorder
            .entries()
            .iter()
            .any(|entry| entry.starts_with("payment"))
    );
}

#[tokio::test]
async fn payment_action_required_without_a_listener_sends_no_request() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store, |b| b);

    let response = send(
        cashier,
        &event(
            "invoice.payment_action_required",
            json!({ "id": "in_1", "customer": "cus_foo" }),
        ),
    )
    .await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
}

#[tokio::test]
async fn payment_succeeded_clears_the_on_session_checkout_flag() {
    let server = MockServer::start_async().await;
    let update = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("metadata[is_on_session_checkout]", "");
        then.status(200)
            .body(json!({ "object": "subscription", "id": "sub_1" }).to_string());
    });
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(&server.base_url(), store, |b| b);
    let object = json!({
        "id": "in_1",
        "customer": "cus_foo",
        "parent": {
            "type": "subscription_details",
            "subscription_details": {
                "subscription": "sub_1",
                "metadata": { "name": "main", "type": "main", "is_on_session_checkout": "true" },
            },
        },
    });

    let response = send(cashier, &event("invoice.payment_succeeded", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
    update.assert();
}

#[tokio::test]
async fn payment_succeeded_off_session_sends_no_request() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store, |b| b);
    let object = json!({
        "id": "in_1",
        "customer": "cus_foo",
        "parent": { "subscription_details": { "subscription": "sub_1", "metadata": {} } },
    });

    let response = send(cashier, &event("invoice.payment_succeeded", object)).await;

    assert_eq!(response.status(), 200, "{:?}", response.error());
}

#[tokio::test]
async fn unknown_customer_is_ignored() {
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(NO_STRIPE, store.clone(), |b| b);
    let mut object = subscription_object(1);
    object["customer"] = json!("cus_unknown");

    let response = send(cashier, &event("customer.subscription.created", object)).await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), "Webhook Handled");
    assert!(subscription(&store, "sub_foo").await.is_none());
}

#[tokio::test]
async fn event_object_without_its_fields_returns_400() {
    let cashier = cashier(NO_STRIPE, MemoryStore::default(), |b| b);

    let response = send(
        cashier,
        &event(
            "customer.subscription.created",
            json!({ "customer": "cus_foo" }),
        ),
    )
    .await;

    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn stripe_failure_returns_500() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_foo");
        then.status(500)
            .body(json!({ "error": { "type": "api_error", "message": "boom" } }).to_string());
    });
    let store = store_with_customer("cus_foo").await;
    let cashier = cashier(&server.base_url(), store, |b| b);

    let response = send(
        cashier,
        &event("customer.updated", json!({ "id": "cus_foo" })),
    )
    .await;

    assert_eq!(response.status(), 500);
    assert!(matches!(response.error(), Some(Error::Stripe(_))));
}
