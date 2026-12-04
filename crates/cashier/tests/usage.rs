//! Tests for usage billing: `ManagesUsageBilling` and the usage methods of
//! `Subscription` and `SubscriptionItem`. Each test runs against a mock
//! Stripe server and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::{MemoryStore, NewSubscriptionItem, Store as _};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::fake_cashier;
use cashier::{Error, opts};
use chrono::{TimeZone, Utc};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use serde_json::json;
use support::{StripeItem, User, list_json, new_subscription, price_json};

fn setup(server: &MockServer) -> (MemoryStore, Arc<Cashier>) {
    let store = MemoryStore::default();
    store.insert_billable(1);
    (store.clone(), fake_cashier(&server.base_url(), store))
}

fn meter_json(id: &str, event_name: &str) -> serde_json::Value {
    json!({
        "object": "billing.meter",
        "id": id,
        "created": 1_700_000_000,
        "customer_mapping": { "event_payload_key": "stripe_customer_id", "type": "by_id" },
        "default_aggregation": { "formula": "sum" },
        "display_name": "API requests",
        "event_name": event_name,
        "livemode": false,
        "status": "active",
        "status_transitions": {},
        "updated": 1_700_000_000,
        "value_settings": { "event_payload_key": "value" },
    })
}

fn meter_event_json(event_name: &str, value: &str) -> String {
    json!({
        "object": "billing.meter_event",
        "created": 1_700_000_000,
        "event_name": event_name,
        "identifier": "evt_identifier",
        "livemode": false,
        "payload": { "stripe_customer_id": "cus_123", "value": value },
        "timestamp": 1_700_000_000,
    })
    .to_string()
}

fn summaries_json() -> String {
    list_json(
        "/v1/billing/meters/mtr_1/event_summaries",
        &[json!({
            "object": "billing.meter_event_summary",
            "id": "mtrusg_1",
            "aggregated_value": 15.0,
            "end_time": 1_700_003_600,
            "livemode": false,
            "meter": "mtr_1",
            "start_time": 1_700_000_000,
        })],
    )
}

/// Stores the Stripe customer of billable 1 and a subscription whose only
/// item has `price`, with the meter fields given.
async fn metered_subscription(
    store: &MemoryStore,
    price: &str,
    meter_id: Option<&str>,
    meter_event_name: Option<&str>,
) -> Subscription {
    store
        .set_billable_stripe_id(&BillableId::Int(1), Some("cus_123"))
        .await
        .unwrap();
    let mut new = new_subscription("default", "sub_1", SubscriptionStatus::Active);
    new.stripe_price = Some(price.to_owned());
    new.quantity = None;
    new.items = vec![NewSubscriptionItem {
        stripe_id: "si_1".to_owned(),
        stripe_product: "prod_1".to_owned(),
        stripe_price: price.to_owned(),
        meter_id: meter_id.map(str::to_owned),
        quantity: None,
        meter_event_name: meter_event_name.map(str::to_owned),
    }];
    Subscription::from_record(store.insert_subscription(&new).await.unwrap())
}

#[tokio::test]
async fn meters_are_listed() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/billing/meters")
            .query_param("status", "active");
        then.status(200).body(list_json(
            "/v1/billing/meters",
            &[meter_json("mtr_1", "api_requests")],
        ));
    });

    let meters = Cashier::scope(cashier, User::ada().meters(opts!({ "status": "active" })))
        .await
        .unwrap();

    list.assert();
    assert_eq!(meters[0].event_name, "api_requests");
}

#[tokio::test]
async fn meter_event_sends_the_customer_and_the_value_as_text() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let report = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing/meter_events")
            .form_urlencoded_tuple("event_name", "api_requests")
            .form_urlencoded_tuple("payload[stripe_customer_id]", "cus_123")
            .form_urlencoded_tuple("payload[value]", "25")
            .form_urlencoded_tuple("identifier", "req_1");
        then.status(200)
            .body(meter_event_json("api_requests", "25"));
    });

    let event = Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123").report_meter_event(
            "api_requests",
            25,
            opts!({ "identifier": "req_1" }),
        ),
    )
    .await
    .unwrap();

    report.assert();
    assert_eq!(event.payload.get("value").map(String::as_str), Some("25"));
}

#[tokio::test]
async fn meter_event_needs_a_stripe_customer() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);

    let result = Cashier::scope(
        cashier,
        User::ada().report_meter_event("api_requests", 1, Options::new()),
    )
    .await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
}

#[tokio::test]
async fn meter_event_summaries_round_the_times_to_whole_minutes() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let start = Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 30).unwrap();
    let end = Utc.with_ymd_and_hms(2026, 12, 1, 10, 5, 10).unwrap();
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/billing/meters/mtr_1/event_summaries")
            .query_param("customer", "cus_123")
            .query_param("start_time", (start.timestamp() - 30).to_string())
            .query_param("end_time", (end.timestamp() + 50).to_string());
        then.status(200).body(summaries_json());
    });

    let summaries = Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123").meter_event_summaries(
            "mtr_1",
            start,
            Some(end),
            Options::new(),
        ),
    )
    .await
    .unwrap();

    list.assert();
    assert!((summaries[0].aggregated_value - 15.0).abs() < f64::EPSILON);
}

#[tokio::test]
async fn subscription_usage_uses_the_stored_event_name() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription =
        metered_subscription(&store, "price_metered", Some("mtr_1"), Some("api_requests")).await;
    let at = Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap();
    let report = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing/meter_events")
            .form_urlencoded_tuple("event_name", "api_requests")
            .form_urlencoded_tuple("payload[stripe_customer_id]", "cus_123")
            .form_urlencoded_tuple("payload[value]", "5")
            .form_urlencoded_tuple("timestamp", at.timestamp().to_string());
        then.status(200).body(meter_event_json("api_requests", "5"));
    });
    let price = server.mock(|when, then| {
        when.method(GET).path("/v1/prices/price_metered");
        then.status(500);
    });

    Cashier::scope(cashier, subscription.report_usage(5, Some(at)))
        .await
        .unwrap();

    report.assert();
    price.assert_calls(0);
}

#[tokio::test]
async fn subscription_usage_finds_and_stores_the_meter_of_the_price() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription = metered_subscription(&store, "price_metered", None, None).await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/prices/price_metered");
        then.status(200)
            .body(price_json("price_metered", "prod_1", Some("mtr_1")).to_string());
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/billing/meters/mtr_1");
        then.status(200)
            .body(meter_json("mtr_1", "api_requests").to_string());
    });
    let report = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing/meter_events")
            .form_urlencoded_tuple("event_name", "api_requests")
            .form_urlencoded_tuple("payload[value]", "10");
        then.status(200)
            .body(meter_event_json("api_requests", "10"));
    });

    Cashier::scope(
        cashier,
        subscription.report_usage_for("price_metered", 10, None),
    )
    .await
    .unwrap();

    report.assert();
    assert_eq!(subscription.items[0].meter_id.as_deref(), Some("mtr_1"));
    assert_eq!(
        subscription.items[0].meter_event_name.as_deref(),
        Some("api_requests")
    );
    let stored = store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.items[0].meter_event_name.as_deref(),
        Some("api_requests")
    );
}

#[tokio::test]
async fn usage_of_a_price_without_a_meter_is_not_metered() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription = metered_subscription(&store, "price_licensed", None, None).await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/prices/price_licensed");
        then.status(200)
            .body(price_json("price_licensed", "prod_1", None).to_string());
    });

    let report = Cashier::scope(cashier.clone(), subscription.report_usage(1, None)).await;
    let records = Cashier::scope(cashier, subscription.usage_records(Options::new())).await;

    assert!(matches!(report, Err(Error::NotMetered(ref price)) if price == "price_licensed"));
    assert!(matches!(records, Err(Error::NotMetered(_))));
}

#[tokio::test]
async fn usage_of_a_subscription_with_several_prices_needs_a_price() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription =
        metered_subscription(&store, "price_metered", Some("mtr_1"), Some("api")).await;
    subscription.stripe_price = None;

    let report = Cashier::scope(cashier.clone(), subscription.report_usage(1, None)).await;
    let records = Cashier::scope(cashier.clone(), subscription.usage_records(Options::new())).await;
    let unknown = Cashier::scope(
        cashier,
        subscription.report_usage_for("price_other", 1, None),
    )
    .await;

    assert!(matches!(report, Err(Error::PriceRequired)));
    assert!(matches!(records, Err(Error::PriceRequired)));
    assert!(matches!(unknown, Err(Error::SubscriptionItemNotFound(_))));
}

#[tokio::test]
async fn usage_records_start_at_the_current_period_of_the_item() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription =
        metered_subscription(&store, "price_metered", Some("mtr_1"), Some("api")).await;
    let mut item = StripeItem::new("si_1", "price_metered", None);
    item.period_start = 1_700_000_040;
    let item = item.json("sub_1").to_string();
    server.mock(|when, then| {
        when.method(GET).path("/v1/subscription_items/si_1");
        then.status(200).body(item);
    });
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/billing/meters/mtr_1/event_summaries")
            .query_param("customer", "cus_123")
            .query_param("start_time", "1700000040")
            .query_param("value_grouping_window", "day")
            .query_param_exists("end_time");
        then.status(200).body(summaries_json());
    });

    let records = Cashier::scope(
        cashier,
        subscription.usage_records(opts!({ "value_grouping_window": "day" })),
    )
    .await
    .unwrap();

    list.assert();
    assert_eq!(records.len(), 1);
}
