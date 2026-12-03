//! Tests for the changes to a stored `Subscription`. Each test runs against a
//! mock Stripe server and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::{MemoryStore, NewSubscription, NewSubscriptionItem, Store as _};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::fake_cashier;
use cashier::{Error, PaymentBehaviour, ProrationBehaviour, SubscriptionUpdateFailureReason, opts};
use httpmock::{
    Method::{GET, POST},
    Mock, MockServer,
};
use support::{StripeItem, subscription_json};

struct Setup {
    server: MockServer,
    store: MemoryStore,
    cashier: Arc<Cashier>,
}

async fn setup() -> Setup {
    let server = MockServer::start_async().await;
    let store = MemoryStore::default();
    store.insert_billable(1);
    let cashier = fake_cashier(&server.base_url(), store.clone());
    Setup {
        server,
        store,
        cashier,
    }
}

fn new_item(stripe_id: &str, price: &str, quantity: Option<u64>) -> NewSubscriptionItem {
    NewSubscriptionItem {
        stripe_id: stripe_id.to_owned(),
        stripe_product: "prod_1".to_owned(),
        stripe_price: price.to_owned(),
        meter_id: None,
        quantity,
        meter_event_name: None,
    }
}

/// Stores `sub_1` with one item `si_1` of `price_1` and the given quantity.
async fn single(store: &MemoryStore, quantity: u64) -> Subscription {
    stored(
        store,
        NewSubscription {
            billable_id: BillableId::Int(1),
            type_: "default".to_owned(),
            stripe_id: "sub_1".to_owned(),
            stripe_status: SubscriptionStatus::Active,
            stripe_price: Some("price_1".to_owned()),
            quantity: Some(quantity),
            trial_ends_at: None,
            ends_at: None,
            items: vec![new_item("si_1", "price_1", Some(quantity))],
        },
    )
    .await
}

/// Stores `sub_1` with items `si_1` of `price_1` and `si_2` of `price_2`,
/// each with quantity 1.
async fn multiple(store: &MemoryStore) -> Subscription {
    stored(
        store,
        NewSubscription {
            billable_id: BillableId::Int(1),
            type_: "default".to_owned(),
            stripe_id: "sub_1".to_owned(),
            stripe_status: SubscriptionStatus::Active,
            stripe_price: None,
            quantity: None,
            trial_ends_at: None,
            ends_at: None,
            items: vec![
                new_item("si_1", "price_1", Some(1)),
                new_item("si_2", "price_2", Some(1)),
            ],
        },
    )
    .await
}

async fn stored(store: &MemoryStore, new: NewSubscription) -> Subscription {
    Subscription::from_record(store.insert_subscription(&new).await.unwrap())
}

async fn reload(store: &MemoryStore) -> Subscription {
    Subscription::from_record(
        store
            .find_subscription_by_stripe_id("sub_1")
            .await
            .unwrap()
            .unwrap(),
    )
}

/// A mock that fails the test if any request reaches the server.
fn no_requests(server: &MockServer) -> Mock<'_> {
    server.mock(|when, then| {
        when.any_request();
        then.status(500);
    })
}

/// Answers `GET /v1/subscriptions/sub_1` with a subscription in `status`.
fn retrieve<'a>(server: &'a MockServer, status: &str, items: &[StripeItem]) -> Mock<'a> {
    let body = subscription_json("sub_1", status, items);
    server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_1");
        then.status(200).body(body);
    })
}

#[tokio::test]
async fn update_quantity_sends_the_item_quantity_and_stores_it() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("items[0][id]", "si_1")
            .form_urlencoded_tuple("items[0][quantity]", "5")
            .form_urlencoded_tuple("payment_behavior", "default_incomplete")
            .form_urlencoded_tuple("proration_behavior", "create_prorations")
            .form_urlencoded_tuple("expand[0]", "latest_invoice.confirmation_secret");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_1", "price_1", Some(5))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;
    let before = subscription.updated_at;

    Cashier::scope(s.cashier, subscription.update_quantity(5))
        .await
        .unwrap();

    update.assert();
    assert_eq!(subscription.quantity, Some(5));
    assert_eq!(subscription.items[0].quantity, Some(5));
    assert!(subscription.updated_at >= before);
    let stored = reload(&s.store).await;
    assert_eq!(stored.quantity, Some(5));
    assert_eq!(stored.items[0].quantity, Some(5));
}

#[tokio::test]
async fn increment_quantity_adds_to_the_quantity() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("items[0][quantity]", "3");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_1", "price_1", Some(3))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, subscription.increment_quantity(2))
        .await
        .unwrap();

    update.assert();
    assert_eq!(subscription.quantity, Some(3));
}

#[tokio::test]
async fn decrement_quantity_never_goes_below_one() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("items[0][quantity]", "1");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_1", "price_1", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 2).await;

    Cashier::scope(s.cashier, subscription.decrement_quantity(5))
        .await
        .unwrap();

    update.assert();
    assert_eq!(subscription.quantity, Some(1));
}

#[tokio::test]
async fn increment_and_invoice_always_invoices() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("proration_behavior", "always_invoice")
            .form_urlencoded_tuple("items[0][quantity]", "4");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_1", "price_1", Some(4))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, subscription.increment_and_invoice(3))
        .await
        .unwrap();

    update.assert();
    assert_eq!(
        subscription.proration_behaviour(),
        ProrationBehaviour::AlwaysInvoice
    );
}

#[tokio::test]
async fn behaviour_setters_are_sent_with_the_change() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("proration_behavior", "none")
            .form_urlencoded_tuple("payment_behavior", "error_if_incomplete");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_1", "price_1", Some(2))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, async {
        subscription
            .no_prorate()
            .error_if_payment_fails()
            .update_quantity(2)
            .await
    })
    .await
    .unwrap();

    update.assert();
    assert_eq!(
        subscription.payment_behaviour(),
        PaymentBehaviour::ErrorIfIncomplete
    );
}

#[tokio::test]
async fn quantity_without_a_price_needs_a_single_price() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = multiple(&s.store).await;

    let result = Cashier::scope(s.cashier, subscription.update_quantity(5)).await;

    assert!(matches!(result, Err(Error::PriceRequired)), "{result:?}");
    any.assert_calls(0);
}

#[tokio::test]
async fn incomplete_subscription_cannot_change_its_quantity() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;
    subscription.stripe_status = SubscriptionStatus::Incomplete;

    let result = Cashier::scope(s.cashier, async {
        (
            subscription.update_quantity(5).await,
            subscription.increment_quantity_for("price_1", 1).await,
        )
    })
    .await;

    for result in [result.0, result.1] {
        assert!(
            matches!(
                result,
                Err(Error::SubscriptionUpdateFailure {
                    reason: SubscriptionUpdateFailureReason::Incomplete,
                    ..
                })
            ),
            "{result:?}"
        );
    }
    any.assert_calls(0);
}

#[tokio::test]
async fn update_quantity_for_changes_one_item() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_2")
            .form_urlencoded_tuple("quantity", "5")
            .form_urlencoded_tuple("payment_behavior", "default_incomplete")
            .form_urlencoded_tuple("proration_behavior", "create_prorations");
        then.status(200).body(
            StripeItem::new("si_2", "price_2", Some(5))
                .json("sub_1")
                .to_string(),
        );
    });
    retrieve(&s.server, "active", &[]);
    let mut subscription = multiple(&s.store).await;

    Cashier::scope(s.cashier, subscription.update_quantity_for("price_2", 5))
        .await
        .unwrap();

    update.assert();
    assert_eq!(
        subscription.find_item_or_fail("price_2").unwrap().quantity,
        Some(5)
    );
    assert_eq!(
        subscription.find_item_or_fail("price_1").unwrap().quantity,
        Some(1)
    );
    assert_eq!(subscription.quantity, None);
    let stored = reload(&s.store).await;
    assert_eq!(
        stored.find_item_or_fail("price_2").unwrap().quantity,
        Some(5)
    );
}

#[tokio::test]
async fn item_changes_update_both_the_item_and_its_subscription() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_1")
            .form_urlencoded_tuple("quantity", "4");
        then.status(200).body(
            StripeItem::new("si_1", "price_1", Some(4))
                .json("sub_1")
                .to_string(),
        );
    });
    retrieve(&s.server, "past_due", &[]);
    let mut subscription = single(&s.store, 1).await;
    subscription.ignore_incomplete_payments();
    let mut item = subscription.items[0].clone();

    Cashier::scope(s.cashier, item.increment_quantity(&mut subscription, 3))
        .await
        .unwrap();

    assert_eq!(item.quantity, Some(4));
    assert_eq!(subscription.items[0].quantity, Some(4));
    assert_eq!(subscription.quantity, Some(4));
    assert_eq!(subscription.stripe_status, SubscriptionStatus::PastDue);
    let stored = reload(&s.store).await;
    assert_eq!(stored.quantity, Some(4));
    assert_eq!(stored.stripe_status, SubscriptionStatus::PastDue);
}

#[tokio::test]
async fn item_decrement_never_goes_below_one() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_2")
            .form_urlencoded_tuple("quantity", "1");
        then.status(200).body(
            StripeItem::new("si_2", "price_2", Some(1))
                .json("sub_1")
                .to_string(),
        );
    });
    retrieve(&s.server, "active", &[]);
    let mut subscription = multiple(&s.store).await;

    Cashier::scope(s.cashier, subscription.decrement_quantity_for("price_2", 3))
        .await
        .unwrap();

    update.assert();
}

#[tokio::test]
async fn unknown_price_is_reported_before_any_request() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = multiple(&s.store).await;

    let result = Cashier::scope(s.cashier, subscription.update_quantity_for("price_9", 2)).await;

    assert!(
        matches!(&result, Err(Error::SubscriptionItemNotFound(price)) if price == "price_9"),
        "{result:?}"
    );
    any.assert_calls(0);
}

/// Answers `GET /v1/subscriptions/sub_1` with the given items, as the swap
/// reads them before the change.
fn current_items<'a>(server: &'a MockServer, items: &[StripeItem]) -> Mock<'a> {
    retrieve(server, "active", items)
}

#[tokio::test]
async fn swap_replaces_the_single_price_and_keeps_the_quantity() {
    let s = setup().await;
    current_items(&s.server, &[StripeItem::new("si_1", "price_1", Some(5))]);
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("items[0][price]", "price_2")
            .form_urlencoded_tuple("items[0][quantity]", "5")
            .form_urlencoded_tuple_missing("items[0][id]")
            .form_urlencoded_tuple("items[1][id]", "si_1")
            .form_urlencoded_tuple("items[1][deleted]", "true")
            .form_urlencoded_tuple_missing("items[1][clear_usage]")
            .form_urlencoded_tuple("cancel_at_period_end", "false")
            .form_urlencoded_tuple("trial_end", "now")
            .form_urlencoded_tuple("payment_behavior", "default_incomplete")
            .form_urlencoded_tuple("proration_behavior", "create_prorations")
            .form_urlencoded_tuple("expand[0]", "latest_invoice.confirmation_secret");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_2", "price_2", Some(5))],
        ));
    });
    let mut subscription = single(&s.store, 5).await;
    subscription.ends_at = Some(chrono::Utc::now() + chrono::Duration::days(3));

    Cashier::scope(s.cashier, subscription.swap("price_2"))
        .await
        .unwrap();

    update.assert();
    assert_eq!(subscription.stripe_price.as_deref(), Some("price_2"));
    assert_eq!(subscription.quantity, Some(5));
    assert_eq!(subscription.ends_at, None);
    let prices: Vec<&str> = subscription
        .items
        .iter()
        .map(|item| item.stripe_price.as_str())
        .collect();
    assert_eq!(prices, ["price_2"]);
    let stored = reload(&s.store).await;
    assert_eq!(stored.items.len(), 1);
    assert_eq!(stored.items[0].stripe_id, "si_2");
    assert_eq!(stored.stripe_price.as_deref(), Some("price_2"));
}

#[tokio::test]
async fn swap_keeps_the_item_of_a_price_that_stays() {
    let s = setup().await;
    current_items(
        &s.server,
        &[
            StripeItem::new("si_1", "price_1", Some(1)),
            StripeItem::new("si_2", "price_2", Some(1)),
        ],
    );
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("items[0][price]", "price_1")
            .form_urlencoded_tuple("items[0][id]", "si_1")
            .form_urlencoded_tuple_missing("items[0][quantity]")
            .form_urlencoded_tuple("items[1][price]", "price_3")
            .form_urlencoded_tuple("items[1][quantity]", "3")
            .form_urlencoded_tuple_missing("items[1][id]")
            .form_urlencoded_tuple("items[2][id]", "si_2")
            .form_urlencoded_tuple("items[2][deleted]", "true");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[
                StripeItem::new("si_1", "price_1", Some(1)),
                StripeItem::new("si_3", "price_3", Some(3)),
            ],
        ));
    });
    let mut subscription = multiple(&s.store).await;

    Cashier::scope(
        s.cashier,
        subscription.swap_with(
            [
                ("price_1", Options::new()),
                ("price_3", opts!({ "quantity": 3 })),
            ],
            Options::new(),
        ),
    )
    .await
    .unwrap();

    update.assert();
    assert!(subscription.has_multiple_prices());
    let ids: Vec<&str> = subscription
        .items
        .iter()
        .map(|item| item.stripe_id.as_str())
        .collect();
    assert_eq!(ids, ["si_1", "si_3"]);
    assert_eq!(
        subscription.find_item_or_fail("price_3").unwrap().quantity,
        Some(3)
    );
}

#[tokio::test]
async fn swap_on_trial_keeps_the_trial_end_and_caller_options_win() {
    let s = setup().await;
    current_items(&s.server, &[StripeItem::new("si_1", "price_1", Some(1))]);
    let trial_end = chrono::Utc::now() + chrono::Duration::days(5);
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("trial_end", trial_end.timestamp().to_string())
            .form_urlencoded_tuple("proration_behavior", "none")
            .form_urlencoded_tuple("discounts[0][coupon]", "co_1");
        then.status(200).body(subscription_json(
            "sub_1",
            "trialing",
            &[StripeItem::new("si_2", "price_2", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;
    subscription.trial_ends_at = Some(trial_end);

    Cashier::scope(
        s.cashier,
        subscription.swap_with(
            [("price_2", Options::new())],
            opts!({ "proration_behavior": "none", "discounts": [{ "coupon": "co_1" }] }),
        ),
    )
    .await
    .unwrap();

    update.assert();
    assert!(subscription.on_trial());
}

#[tokio::test]
async fn skip_trial_before_a_swap_ends_the_trial() {
    let s = setup().await;
    current_items(&s.server, &[StripeItem::new("si_1", "price_1", Some(1))]);
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("trial_end", "now");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_2", "price_2", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;
    subscription.trial_ends_at = Some(chrono::Utc::now() + chrono::Duration::days(5));

    Cashier::scope(s.cashier, async {
        subscription.skip_trial().swap_and_invoice("price_2").await
    })
    .await
    .unwrap();

    update.assert();
    assert!(!subscription.on_trial());
    assert_eq!(reload(&s.store).await.trial_ends_at, None);
}

#[tokio::test]
async fn swap_clears_the_usage_of_a_deleted_metered_item() {
    let s = setup().await;
    current_items(
        &s.server,
        &[StripeItem {
            meter: Some("mtr_1"),
            ..StripeItem::new("si_1", "price_1", None)
        }],
    );
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("items[1][id]", "si_1")
            .form_urlencoded_tuple("items[1][clear_usage]", "true")
            .form_urlencoded_tuple_missing("cancel_at_period_end");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_2", "price_2", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, async {
        subscription
            .pending_if_payment_fails()
            .swap("price_2")
            .await
    })
    .await
    .unwrap();

    update.assert();
}

#[tokio::test]
async fn swap_needs_a_price_and_a_complete_payment() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;

    let empty = Cashier::scope(s.cashier.clone(), subscription.swap(Vec::<String>::new())).await;
    subscription.stripe_status = SubscriptionStatus::Incomplete;
    let incomplete = Cashier::scope(s.cashier, subscription.swap("premium_price")).await;

    assert!(matches!(empty, Err(Error::NoPrices)), "{empty:?}");
    assert!(
        matches!(
            incomplete,
            Err(Error::SubscriptionUpdateFailure {
                reason: SubscriptionUpdateFailureReason::Incomplete,
                ..
            })
        ),
        "{incomplete:?}"
    );
    any.assert_calls(0);
}

/// Answers `GET /v1/prices/{price}` with a price, metered when `meter` is
/// set.
fn price<'a>(server: &'a MockServer, price: &str, meter: Option<&str>) -> Mock<'a> {
    let body = support::price_json(price, "prod_1", meter).to_string();
    let path = format!("/v1/prices/{price}");
    server.mock(|when, then| {
        when.method(GET).path(path);
        then.status(200).body(body);
    })
}

#[tokio::test]
async fn add_price_creates_an_item_and_drops_the_single_price() {
    let s = setup().await;
    price(&s.server, "price_2", None);
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items")
            .form_urlencoded_tuple("subscription", "sub_1")
            .form_urlencoded_tuple("price", "price_2")
            .form_urlencoded_tuple("quantity", "5")
            .form_urlencoded_tuple("payment_behavior", "default_incomplete")
            .form_urlencoded_tuple("proration_behavior", "always_invoice");
        then.status(200).body(
            StripeItem::new("si_2", "price_2", Some(5))
                .json("sub_1")
                .to_string(),
        );
    });
    retrieve(&s.server, "active", &[]);
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(
        s.cashier,
        subscription.add_price_and_invoice("price_2", Some(5), Options::new()),
    )
    .await
    .unwrap();

    create.assert();
    assert!(subscription.has_multiple_prices());
    assert_eq!(subscription.quantity, None);
    assert_eq!(subscription.items.len(), 2);
    assert_eq!(
        subscription.find_item_or_fail("price_2").unwrap().quantity,
        Some(5)
    );
    let stored = reload(&s.store).await;
    assert_eq!(stored.stripe_price, None);
    assert_eq!(stored.items.len(), 2);
}

#[tokio::test]
async fn add_metered_price_stores_the_meter_and_sends_no_quantity() {
    let s = setup().await;
    price(&s.server, "price_metered", Some("mtr_1"));
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/billing/meters/mtr_1");
        then.status(200)
            .body(r#"{"object":"billing.meter","id":"mtr_1","event_name":"api_requests"}"#);
    });
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items")
            .form_urlencoded_tuple("price", "price_metered")
            .form_urlencoded_tuple_missing("quantity");
        then.status(200).body(
            StripeItem {
                meter: Some("mtr_1"),
                ..StripeItem::new("si_2", "price_metered", None)
            }
            .json("sub_1")
            .to_string(),
        );
    });
    retrieve(&s.server, "active", &[]);
    let mut subscription = multiple(&s.store).await;

    Cashier::scope(
        s.cashier,
        subscription.add_metered_price("price_metered", Options::new()),
    )
    .await
    .unwrap();

    create.assert();
    let item = subscription.find_item_or_fail("price_metered").unwrap();
    assert_eq!(item.quantity, None);
    assert_eq!(item.meter_id.as_deref(), Some("mtr_1"));
    assert_eq!(item.meter_event_name.as_deref(), Some("api_requests"));
}

#[tokio::test]
async fn adding_a_price_twice_or_while_incomplete_is_refused() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = multiple(&s.store).await;

    let duplicate = Cashier::scope(
        s.cashier.clone(),
        subscription.add_price("price_2", Some(1), Options::new()),
    )
    .await;
    subscription.stripe_status = SubscriptionStatus::Incomplete;
    let incomplete = Cashier::scope(
        s.cashier,
        subscription.add_metered_price_and_invoice("metered_price", Options::new()),
    )
    .await;

    assert!(
        matches!(
            &duplicate,
            Err(Error::SubscriptionUpdateFailure {
                reason: SubscriptionUpdateFailureReason::DuplicatePrice(price),
                ..
            }) if price == "price_2"
        ),
        "{duplicate:?}"
    );
    assert!(
        matches!(
            incomplete,
            Err(Error::SubscriptionUpdateFailure {
                reason: SubscriptionUpdateFailureReason::Incomplete,
                ..
            })
        ),
        "{incomplete:?}"
    );
    any.assert_calls(0);
}

#[tokio::test]
async fn remove_price_deletes_the_item_and_restores_the_single_price() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/subscription_items/si_1");
        then.status(200).body(
            StripeItem::new("si_1", "price_1", Some(1))
                .json("sub_1")
                .to_string(),
        );
    });
    let delete = s.server.mock(|when, then| {
        when.method(httpmock::Method::DELETE)
            .path("/v1/subscription_items/si_1")
            .form_urlencoded_tuple("proration_behavior", "none")
            .form_urlencoded_tuple_missing("clear_usage");
        then.status(200)
            .body(r#"{"object":"subscription_item","id":"si_1","deleted":true}"#);
    });
    let mut subscription = multiple(&s.store).await;

    Cashier::scope(s.cashier, async {
        subscription.no_prorate().remove_price("price_1").await
    })
    .await
    .unwrap();

    delete.assert();
    assert_eq!(subscription.stripe_price.as_deref(), Some("price_2"));
    assert_eq!(subscription.quantity, Some(1));
    assert_eq!(subscription.items.len(), 1);
    let stored = reload(&s.store).await;
    assert_eq!(stored.stripe_price.as_deref(), Some("price_2"));
    assert_eq!(stored.items.len(), 1);
}

#[tokio::test]
async fn removing_a_metered_price_clears_its_usage() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/subscription_items/si_1");
        then.status(200).body(
            StripeItem {
                meter: Some("mtr_1"),
                ..StripeItem::new("si_1", "price_1", None)
            }
            .json("sub_1")
            .to_string(),
        );
    });
    retrieve(&s.server, "active", &[]);
    let delete = s.server.mock(|when, then| {
        when.method(httpmock::Method::DELETE)
            .path("/v1/subscription_items/si_1")
            .form_urlencoded_tuple("clear_usage", "true");
        then.status(200)
            .body(r#"{"object":"subscription_item","id":"si_1","deleted":true}"#);
    });
    let mut subscription = multiple(&s.store).await;

    Cashier::scope(s.cashier, subscription.remove_price("price_1"))
        .await
        .unwrap();

    delete.assert();
}

#[tokio::test]
async fn removing_the_last_price_is_refused() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;

    let result = Cashier::scope(s.cashier, subscription.remove_price("price_1")).await;

    assert!(
        matches!(
            result,
            Err(Error::SubscriptionUpdateFailure {
                reason: SubscriptionUpdateFailureReason::CannotDeleteLastItem,
                ..
            })
        ),
        "{result:?}"
    );
    any.assert_calls(0);
}

#[tokio::test]
async fn item_swap_changes_the_price_of_a_single_price_subscription() {
    let s = setup().await;
    price(&s.server, "price_2", None);
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_1")
            .form_urlencoded_tuple("price", "price_2")
            .form_urlencoded_tuple("quantity", "3");
        then.status(200).body(
            StripeItem::new("si_1", "price_2", Some(3))
                .json("sub_1")
                .to_string(),
        );
    });
    retrieve(&s.server, "active", &[]);
    let mut subscription = single(&s.store, 1).await;
    let mut item = subscription.items[0].clone();

    Cashier::scope(
        s.cashier,
        item.swap(&mut subscription, "price_2", opts!({ "quantity": 3 })),
    )
    .await
    .unwrap();

    update.assert();
    assert_eq!(item.stripe_price, "price_2");
    assert_eq!(subscription.stripe_price.as_deref(), Some("price_2"));
    assert_eq!(subscription.quantity, Some(3));
    assert_eq!(subscription.items[0].stripe_price, "price_2");
    assert_eq!(
        reload(&s.store).await.stripe_price.as_deref(),
        Some("price_2")
    );
}

#[tokio::test]
async fn cancel_ends_at_the_period_end_and_stays_active() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("cancel_at_period_end", "true")
            .form_urlencoded_tuple("cancellation_details[feedback]", "too_expensive");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem {
                period_end: 4_102_444_800,
                ..StripeItem::new("si_1", "price_1", Some(1))
            }],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(
        s.cashier,
        subscription.cancel(opts!({
            "cancel_at_period_end": false,
            "cancellation_details": { "feedback": "too_expensive" },
        })),
    )
    .await
    .unwrap();

    update.assert();
    let period_end = chrono::DateTime::from_timestamp(4_102_444_800, 0);
    assert_eq!(subscription.ends_at, period_end);
    assert!(subscription.active());
    assert!(subscription.canceled());
    assert!(subscription.on_grace_period());
    assert!(!subscription.recurring());
    assert!(!subscription.ended());
    assert_eq!(subscription.stripe_status, SubscriptionStatus::Active);
    assert_eq!(reload(&s.store).await.ends_at, period_end);
}

#[tokio::test]
async fn cancel_on_trial_ends_when_the_trial_ends() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(POST).path("/v1/subscriptions/sub_1");
        then.status(200).body(subscription_json(
            "sub_1",
            "trialing",
            &[StripeItem::new("si_1", "price_1", Some(1))],
        ));
    });
    let trial_end = chrono::Utc::now() + chrono::Duration::days(7);
    let trial_end = chrono::DateTime::from_timestamp(trial_end.timestamp(), 0).unwrap();
    let mut subscription = single(&s.store, 1).await;
    subscription.trial_ends_at = Some(trial_end);

    Cashier::scope(s.cashier, subscription.cancel(Options::new()))
        .await
        .unwrap();

    assert_eq!(subscription.ends_at, Some(trial_end));
    assert!(subscription.on_grace_period());
}

#[tokio::test]
async fn cancel_at_stores_the_time_stripe_reports() {
    let s = setup().await;
    let at = chrono::Utc::now() + chrono::Duration::days(90);
    let mut body = support::subscription_value(
        "sub_1",
        "active",
        &[StripeItem::new("si_1", "price_1", Some(1))],
    );
    body["cancel_at"] = serde_json::json!(at.timestamp());
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("cancel_at", at.timestamp().to_string())
            .form_urlencoded_tuple("proration_behavior", "create_prorations");
        then.status(200).body(body.to_string());
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, subscription.cancel_at(at, Options::new()))
        .await
        .unwrap();

    update.assert();
    assert_eq!(
        subscription.ends_at.map(|at| at.timestamp()),
        Some(at.timestamp())
    );
    assert!(subscription.active());
}

#[tokio::test]
async fn cancel_now_prorates_and_ends_the_subscription() {
    let s = setup().await;
    let delete = s.server.mock(|when, then| {
        when.method(httpmock::Method::DELETE)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("prorate", "true")
            .form_urlencoded_tuple_missing("invoice_now")
            .form_urlencoded_tuple("cancellation_details[comment]", "No longer needed.");
        then.status(200).body(subscription_json(
            "sub_1",
            "canceled",
            &[StripeItem::new("si_1", "price_1", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(
        s.cashier,
        subscription.cancel_now(opts!({
            "prorate": false,
            "cancellation_details": { "comment": "No longer needed." },
        })),
    )
    .await
    .unwrap();

    delete.assert();
    assert_eq!(subscription.stripe_status, SubscriptionStatus::Canceled);
    assert!(subscription.ended());
    assert!(!subscription.active());
    let stored = reload(&s.store).await;
    assert_eq!(stored.stripe_status, SubscriptionStatus::Canceled);
    assert!(stored.ends_at.is_some());
}

#[tokio::test]
async fn cancel_now_and_invoice_without_proration() {
    let s = setup().await;
    let delete = s.server.mock(|when, then| {
        when.method(httpmock::Method::DELETE)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("prorate", "false")
            .form_urlencoded_tuple("invoice_now", "true");
        then.status(200).body(subscription_json(
            "sub_1",
            "canceled",
            &[StripeItem::new("si_1", "price_1", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, async {
        subscription
            .no_prorate()
            .cancel_now_and_invoice(Options::new())
            .await
    })
    .await
    .unwrap();

    delete.assert();
}

#[tokio::test]
async fn resume_clears_the_end_and_keeps_a_running_trial() {
    let s = setup().await;
    let trial_end = chrono::Utc::now() + chrono::Duration::days(7);
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("cancel_at_period_end", "false")
            .form_urlencoded_tuple("trial_end", trial_end.timestamp().to_string());
        then.status(200).body(subscription_json(
            "sub_1",
            "trialing",
            &[StripeItem::new("si_1", "price_1", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;
    subscription.trial_ends_at = Some(trial_end);
    subscription.ends_at = Some(trial_end);

    Cashier::scope(s.cashier, subscription.resume())
        .await
        .unwrap();

    update.assert();
    assert_eq!(subscription.ends_at, None);
    assert!(subscription.on_trial());
    assert!(!subscription.on_grace_period());
    assert_eq!(reload(&s.store).await.ends_at, None);
}

#[tokio::test]
async fn resume_without_a_trial_ends_the_trial_now() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("trial_end", "now");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_1", "price_1", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;
    subscription.ends_at = Some(chrono::Utc::now() + chrono::Duration::days(3));

    Cashier::scope(s.cashier, subscription.resume())
        .await
        .unwrap();

    update.assert();
    assert!(subscription.recurring());
}

#[tokio::test]
async fn resume_after_the_grace_period_is_refused() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut ended = single(&s.store, 1).await;
    ended.ends_at = Some(chrono::Utc::now() - chrono::Duration::days(1));
    let mut running = ended.clone();
    running.ends_at = None;

    let after = Cashier::scope(s.cashier.clone(), ended.resume()).await;
    let never = Cashier::scope(s.cashier, running.resume()).await;

    for result in [after, never] {
        assert!(
            matches!(&result, Err(Error::NotOnGracePeriod(id)) if id == "sub_1"),
            "{result:?}"
        );
    }
    any.assert_calls(0);
}

#[tokio::test]
async fn mark_as_canceled_changes_only_the_store() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, subscription.mark_as_canceled())
        .await
        .unwrap();

    any.assert_calls(0);
    assert_eq!(subscription.stripe_status, SubscriptionStatus::Canceled);
    assert!(subscription.ended());
    assert_eq!(
        reload(&s.store).await.stripe_status,
        SubscriptionStatus::Canceled
    );
}

fn one(quantity: u64) -> [StripeItem; 1] {
    [StripeItem::new("si_1", "price_1", Some(quantity))]
}

#[tokio::test]
async fn end_trial_sends_now_and_clears_the_trial() {
    let s = setup().await;
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("trial_end", "now")
            .form_urlencoded_tuple("proration_behavior", "create_prorations");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one(1)));
    });
    let mut subscription = single(&s.store, 1).await;
    subscription.trial_ends_at = Some(chrono::Utc::now() + chrono::Duration::days(10));

    Cashier::scope(s.cashier, subscription.end_trial())
        .await
        .unwrap();

    update.assert();
    assert_eq!(subscription.trial_ends_at, None);
    assert_eq!(reload(&s.store).await.trial_ends_at, None);
}

#[tokio::test]
async fn end_trial_without_a_trial_sends_nothing() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, subscription.end_trial())
        .await
        .unwrap();

    any.assert_calls(0);
}

#[tokio::test]
async fn extend_trial_sends_and_stores_the_new_end() {
    let s = setup().await;
    let trial_end = chrono::Utc::now() + chrono::Duration::days(1);
    let trial_end = chrono::DateTime::from_timestamp(trial_end.timestamp(), 0).unwrap();
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("trial_end", trial_end.timestamp().to_string())
            .form_urlencoded_tuple("proration_behavior", "none");
        then.status(200)
            .body(subscription_json("sub_1", "trialing", &one(1)));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, async {
        subscription.no_prorate().extend_trial(trial_end).await
    })
    .await
    .unwrap();

    update.assert();
    assert_eq!(subscription.trial_ends_at, Some(trial_end));
    assert_eq!(reload(&s.store).await.trial_ends_at, Some(trial_end));
}

#[tokio::test]
async fn extending_a_trial_needs_a_date_in_the_future() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;
    let yesterday = chrono::Utc::now() - chrono::Duration::days(1);

    let result = Cashier::scope(s.cashier, subscription.extend_trial(yesterday)).await;

    assert!(
        matches!(result, Err(Error::TrialEndInPast(at)) if at == yesterday),
        "{result:?}"
    );
    any.assert_calls(0);
}

#[tokio::test]
async fn anchor_billing_cycle_now_is_sent_with_the_swap() {
    let s = setup().await;
    current_items(&s.server, &one(1));
    let update = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("billing_cycle_anchor", "now");
        then.status(200).body(subscription_json(
            "sub_1",
            "active",
            &[StripeItem::new("si_2", "price_2", Some(1))],
        ));
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, async {
        subscription
            .anchor_billing_cycle_now()
            .swap("price_2")
            .await
    })
    .await
    .unwrap();

    update.assert();
}

#[tokio::test]
async fn sync_stripe_status_stores_the_status() {
    let s = setup().await;
    retrieve(&s.server, "past_due", &one(1));
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, subscription.sync_stripe_status())
        .await
        .unwrap();

    assert!(subscription.past_due());
    assert!(reload(&s.store).await.past_due());
}

#[tokio::test]
async fn pending_reads_the_pending_update() {
    let s = setup().await;
    let mut body = support::subscription_value("sub_1", "active", &one(1));
    body["pending_update"] = serde_json::json!({ "expires_at": 1_800_000_000 });
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_1");
        then.status(200).body(body.to_string());
    });
    let subscription = single(&s.store, 1).await;

    let pending = Cashier::scope(s.cashier, subscription.pending())
        .await
        .unwrap();

    assert!(pending);
}

#[tokio::test]
async fn current_period_spans_the_items() {
    let s = setup().await;
    retrieve(
        &s.server,
        "active",
        &[
            StripeItem {
                period_start: 1_700_000_100,
                period_end: 1_702_000_000,
                ..StripeItem::new("si_1", "price_1", Some(1))
            },
            StripeItem {
                period_start: 1_700_000_000,
                period_end: 1_703_000_000,
                ..StripeItem::new("si_2", "price_2", Some(1))
            },
        ],
    );
    let subscription = multiple(&s.store).await;

    let (start, end) = Cashier::scope(s.cashier, async {
        (
            subscription.current_period_start().await.unwrap(),
            subscription.current_period_end().await.unwrap(),
        )
    })
    .await;

    assert_eq!(start, chrono::DateTime::from_timestamp(1_700_000_000, 0));
    assert_eq!(end, chrono::DateTime::from_timestamp(1_703_000_000, 0));
}

/// A billable with tax rates for `price_1` only.
struct Taxed;

impl Billable for Taxed {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(1)
    }

    fn stripe_id(&self) -> Option<&str> {
        Some("cus_123")
    }

    fn set_stripe_id(&mut self, _stripe_id: Option<String>) {}

    fn tax_rates(&self) -> Vec<String> {
        vec!["txr_1".to_owned()]
    }

    fn price_tax_rates(&self) -> std::collections::HashMap<String, Vec<String>> {
        std::collections::HashMap::from([("price_1".to_owned(), vec!["txr_2".to_owned()])])
    }
}

#[tokio::test]
async fn sync_tax_rates_sends_rates_and_clears_missing_ones() {
    let s = setup().await;
    let subscription_rates = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("default_tax_rates[0]", "txr_1")
            .form_urlencoded_tuple("proration_behavior", "create_prorations");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one(1)));
    });
    let first = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_1")
            .form_urlencoded_tuple("tax_rates[0]", "txr_2");
        then.status(200).body(
            StripeItem::new("si_1", "price_1", Some(1))
                .json("sub_1")
                .to_string(),
        );
    });
    let second = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_2")
            .form_urlencoded_tuple("tax_rates", "");
        then.status(200).body(
            StripeItem::new("si_2", "price_2", Some(1))
                .json("sub_1")
                .to_string(),
        );
    });
    let subscription = multiple(&s.store).await;

    Cashier::scope(s.cashier, subscription.sync_tax_rates(&Taxed))
        .await
        .unwrap();

    subscription_rates.assert();
    first.assert();
    second.assert();
}

#[tokio::test]
async fn item_reads_use_the_stripe_item_and_the_subscription() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/subscription_items/si_1");
        then.status(200).body(
            StripeItem {
                period_end: 1_705_000_000,
                ..StripeItem::new("si_1", "price_1", Some(1))
            }
            .json("sub_1")
            .to_string(),
        );
    });
    let mut subscription = single(&s.store, 1).await;
    subscription.trial_ends_at = Some(chrono::Utc::now() + chrono::Duration::days(1));
    let item = subscription.items[0].clone();

    let end = Cashier::scope(s.cashier, item.current_period_end())
        .await
        .unwrap();

    assert_eq!(end, chrono::DateTime::from_timestamp(1_705_000_000, 0));
    assert!(item.on_trial(&subscription));
    assert!(!item.on_grace_period(&subscription));
}

#[tokio::test]
async fn blank_stripe_ids_are_rejected_before_any_request() {
    let s = setup().await;
    let any = no_requests(&s.server);
    let mut subscription = single(&s.store, 1).await;
    subscription.stripe_id = "..".to_owned();

    let result = Cashier::scope(s.cashier, subscription.as_stripe_subscription(&[])).await;

    assert!(
        matches!(&result, Err(Error::InvalidId { kind: "subscription", id }) if id == ".."),
        "{result:?}"
    );
    any.assert_calls(0);
}

#[tokio::test]
async fn only_a_missing_object_is_reported_as_not_found() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_1");
        then.status(429)
            .body(r#"{"error":{"type":"invalid_request_error","message":"Too many requests"}}"#);
    });
    let subscription = single(&s.store, 1).await;

    let result = Cashier::scope(s.cashier, subscription.pending()).await;

    assert!(
        matches!(
            result,
            Err(Error::Stripe(cashier::stripe::StripeError::Stripe(_, 429)))
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn pending_update_that_deletes_an_item_decodes() {
    let s = setup().await;
    current_items(&s.server, &one(1));
    let mut body = support::subscription_value("sub_1", "active", &one(1));
    body["pending_update"] = serde_json::json!({
        "expires_at": 1_800_000_000,
        "subscription_items": [
            StripeItem::new("si_2", "price_2", Some(1)).json("sub_1"),
            { "object": "subscription_item", "id": "si_1", "deleted": true },
        ],
    });
    s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("payment_behavior", "pending_if_incomplete");
        then.status(200).body(body.to_string());
    });
    let mut subscription = single(&s.store, 1).await;

    Cashier::scope(s.cashier, async {
        subscription
            .pending_if_payment_fails()
            .swap("price_2")
            .await
    })
    .await
    .unwrap();

    assert_eq!(subscription.stripe_price.as_deref(), Some("price_1"));
}
