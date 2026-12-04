//! Tests for `SubscriptionBuilder`. Each test runs against a mock Stripe
//! server and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::{MemoryStore, NewSubscription, Store as _, SubscriptionQuery};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::fake_cashier;
use cashier::{Error, IncompletePaymentKind, SubscriptionBuilder, opts};
use chrono::{Duration, Utc};
use httpmock::{
    Method::{GET, POST},
    Mock, MockServer,
};
use support::{
    RacingStore, StripeItem, card_json, customer_json, customer_with_default_json,
    latest_payment_json, payment_intent_json, subscription_json,
};

#[derive(Billable)]
struct User {
    id: i64,
    email: String,
    stripe_id: Option<String>,
    pm_type: Option<String>,
    pm_last_four: Option<String>,
}

fn user() -> User {
    User {
        id: 1,
        email: "ada@example.com".to_owned(),
        stripe_id: Some("cus_123".to_owned()),
        pm_type: None,
        pm_last_four: None,
    }
}

/// A billable with tax rates for every subscription and for one price.
struct Taxed {
    stripe_id: Option<String>,
}

impl Billable for Taxed {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(1)
    }

    fn stripe_id(&self) -> Option<&str> {
        self.stripe_id.as_deref()
    }

    fn set_stripe_id(&mut self, stripe_id: Option<String>) {
        self.stripe_id = stripe_id;
    }

    fn tax_rates(&self) -> Vec<String> {
        vec!["txr_default".to_owned()]
    }

    fn price_tax_rates(&self) -> HashMap<String, Vec<String>> {
        HashMap::from([("price_2".to_owned(), vec!["txr_price".to_owned()])])
    }
}

struct Setup {
    server: MockServer,
    store: MemoryStore,
    cashier: Arc<Cashier>,
}

/// A mock server that knows the Stripe customer `cus_123`, and a store with
/// billable 1.
async fn setup() -> Setup {
    let server = MockServer::start_async().await;
    let store = MemoryStore::default();
    store.insert_billable(1);
    let cashier = fake_cashier(&server.base_url(), store.clone());
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(customer_json("cus_123"));
    });
    Setup {
        server,
        store,
        cashier,
    }
}

fn one_item() -> Vec<StripeItem> {
    vec![StripeItem::new("si_1", "price_1", Some(1))]
}

/// Answers `POST /v1/subscriptions` with an active subscription with one
/// item.
fn created<'a>(server: &'a MockServer, status: &str) -> Mock<'a> {
    let body = subscription_json("sub_1", status, &one_item());
    server.mock(|when, then| {
        when.method(POST).path("/v1/subscriptions");
        then.status(200).body(body);
    })
}

#[tokio::test]
async fn create_sends_the_default_payload_and_stores_the_subscription() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("items[0][price]", "price_1")
            .form_urlencoded_tuple("items[0][quantity]", "1")
            .form_urlencoded_tuple("payment_behavior", "default_incomplete")
            .form_urlencoded_tuple("proration_behavior", "create_prorations")
            .form_urlencoded_tuple("off_session", "true")
            .form_urlencoded_tuple("expand[0]", "latest_invoice.confirmation_secret")
            .form_urlencoded_tuple("billing_mode[type]", "classic")
            .form_urlencoded_tuple_missing("trial_end")
            .form_urlencoded_tuple_missing("automatic_tax[enabled]")
            .form_urlencoded_tuple_missing("discounts[0][coupon]")
            .form_urlencoded_tuple_missing("default_tax_rates[0]");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create(None),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(subscription.type_, "default");
    assert_eq!(subscription.stripe_id, "sub_1");
    assert_eq!(subscription.stripe_status, SubscriptionStatus::Active);
    assert_eq!(subscription.stripe_price.as_deref(), Some("price_1"));
    assert_eq!(subscription.quantity, Some(1));
    assert_eq!(subscription.trial_ends_at, None);
    assert_eq!(subscription.items.len(), 1);
    assert_eq!(subscription.items[0].stripe_id, "si_1");
    assert_eq!(subscription.items[0].stripe_product, "prod_1");
    let stored = s
        .store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.billable_id, BillableId::Int(1));
    assert_eq!(stored.items.len(), 1);
}

#[tokio::test]
async fn create_returns_the_row_a_webhook_stored_first() {
    let s = setup().await;
    created(&s.server, "active");
    let rival = NewSubscription {
        billable_id: BillableId::Int(1),
        type_: "default".to_owned(),
        stripe_id: "sub_1".to_owned(),
        stripe_status: SubscriptionStatus::Active,
        stripe_price: Some("price_1".to_owned()),
        quantity: Some(1),
        trial_ends_at: None,
        ends_at: None,
        items: Vec::new(),
    };
    let racing = RacingStore::new(s.store.clone(), rival);
    let cashier = fake_cashier(&s.server.base_url(), racing);
    let mut user = user();

    let subscription = Cashier::scope(
        cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create(None),
    )
    .await
    .unwrap();

    assert_eq!(subscription.stripe_id, "sub_1");
    let stored = s
        .store
        .subscriptions(&SubscriptionQuery::new())
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
}

#[tokio::test]
async fn several_prices_are_stored_without_a_single_price() {
    let s = setup().await;
    let items = vec![
        StripeItem::new("si_1", "price_1", Some(1)),
        StripeItem::new("si_2", "price_2", Some(5)),
    ];
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("items[0][price]", "price_1")
            .form_urlencoded_tuple("items[0][quantity]", "1")
            .form_urlencoded_tuple("items[1][price]", "price_2")
            .form_urlencoded_tuple("items[1][quantity]", "5");
        then.status(200)
            .body(subscription_json("sub_1", "active", &items));
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", ["price_1"])
            .price_with_quantity("price_2", Some(5))
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
    assert!(subscription.has_multiple_prices());
    assert_eq!(subscription.quantity, None);
    assert_eq!(subscription.items.len(), 2);
}

#[tokio::test]
async fn trial_days_sends_and_stores_the_trial_end() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple_exists("trial_end");
        then.status(200)
            .body(subscription_json("sub_1", "trialing", &one_item()));
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .trial_days(14)
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
    let trial_end = subscription.trial_ends_at.unwrap();
    let expected = Utc::now() + Duration::days(14);
    assert!(
        (trial_end - expected).num_seconds().abs() < 5,
        "{trial_end}"
    );
    assert!(subscription.on_trial());
}

#[tokio::test]
async fn trial_until_sends_the_unix_time() {
    let s = setup().await;
    let trial_end = Utc::now() + Duration::days(3);
    let trial_end =
        trial_end - Duration::nanoseconds(i64::from(trial_end.timestamp_subsec_nanos()));
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("trial_end", trial_end.timestamp().to_string());
        then.status(200)
            .body(subscription_json("sub_1", "trialing", &one_item()));
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .trial_until(trial_end)
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(subscription.trial_ends_at, Some(trial_end));
}

#[tokio::test]
async fn skip_trial_sends_now_and_stores_no_trial() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("trial_end", "now");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .trial_days(7)
            .skip_trial()
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(subscription.trial_ends_at, None);
}

#[tokio::test]
async fn coupon_promotion_code_metadata_and_anchor_are_sent() {
    let s = setup().await;
    let anchor = Utc::now() + Duration::days(10);
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("discounts[0][coupon]", "co_1")
            .form_urlencoded_tuple("discounts[1][promotion_code]", "promo_1")
            .form_urlencoded_tuple("metadata[order_id]", "8")
            .form_urlencoded_tuple("billing_cycle_anchor", anchor.timestamp().to_string());
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .with_coupon("co_1")
            .with_promotion_code("promo_1")
            .with_metadata(BTreeMap::from([("order_id".to_owned(), "8".to_owned())]))
            .anchor_billing_cycle_on(anchor)
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn tax_rates_of_the_billable_are_sent() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("default_tax_rates[0]", "txr_default")
            .form_urlencoded_tuple("items[0][price]", "price_1")
            .form_urlencoded_tuple_missing("items[0][tax_rates][0]")
            .form_urlencoded_tuple("items[1][price]", "price_2")
            .form_urlencoded_tuple("items[1][quantity]", "2")
            .form_urlencoded_tuple("items[1][tax_rates][0]", "txr_price");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut taxed = Taxed {
        stripe_id: Some("cus_123".to_owned()),
    };

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut taxed, "default", "price_1")
            .quantity_for("price_2", Some(2))
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn automatic_tax_and_tax_address_are_sent_when_taxes_are_calculated() {
    let server = MockServer::start_async().await;
    let store = MemoryStore::default();
    store.insert_billable(1);
    let config = CashierConfig::builder("sk_test_123")
        .api_base(server.base_url())
        .calculate_taxes()
        .build();
    let cashier = Arc::new(Cashier::new(config, store).unwrap());
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(customer_json("cus_123"));
    });
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("automatic_tax[enabled]", "true")
            .form_urlencoded_tuple("automatic_tax[customer_ip_address]", "10.0.0.1")
            .form_urlencoded_tuple("automatic_tax[estimation_billing_address][country]", "BE")
            .form_urlencoded_tuple(
                "automatic_tax[estimation_billing_address][postal_code]",
                "1000",
            )
            .form_urlencoded_tuple_missing("automatic_tax[estimation_billing_address][state]");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    Cashier::scope(
        cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .with_tax_ip_address("10.0.0.1")
            .with_tax_address("BE", Some("1000"), None)
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn caller_subscription_options_win() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("payment_behavior", "allow_incomplete")
            .form_urlencoded_tuple("backdate_start_date", "1700000000")
            .form_urlencoded_tuple("proration_behavior", "none");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .no_prorate()
            .create_with(
                None,
                Options::new(),
                opts!({ "payment_behavior": "allow_incomplete", "backdate_start_date": 1_700_000_000 }),
            ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn create_and_send_invoice_sets_the_collection_method() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("collection_method", "send_invoice")
            .form_urlencoded_tuple("days_until_due", "7");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create_and_send_invoice(
            Options::new(),
            opts!({ "collection_method": "charge_automatically", "days_until_due": 7 }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn missing_stripe_customer_is_created_first() {
    let s = setup().await;
    let customer = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("email", "ada@example.com");
        then.status(200).body(customer_json("cus_new"));
    });
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("customer", "cus_new");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = User {
        stripe_id: None,
        ..user()
    };

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create(None),
    )
    .await
    .unwrap();

    customer.assert();
    create.assert();
    assert_eq!(user.stripe_id.as_deref(), Some("cus_new"));
}

#[tokio::test]
async fn stored_subscription_with_the_same_stripe_id_is_returned() {
    let s = setup().await;
    s.store
        .insert_subscription(&NewSubscription {
            billable_id: BillableId::Int(1),
            type_: "existing".to_owned(),
            stripe_id: "sub_1".to_owned(),
            stripe_status: SubscriptionStatus::Active,
            stripe_price: Some("price_1".to_owned()),
            quantity: Some(1),
            trial_ends_at: None,
            ends_at: None,
            items: Vec::new(),
        })
        .await
        .unwrap();
    created(&s.server, "active");
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create(None),
    )
    .await
    .unwrap();

    assert_eq!(subscription.type_, "existing");
    let all = s
        .store
        .subscriptions(&cashier::store::SubscriptionQuery::new())
        .await
        .unwrap();
    assert_eq!(all.len(), 1);
}

#[tokio::test]
async fn payment_method_becomes_the_default_before_the_subscription() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_card_visa");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", None));
    });
    let attach = s.server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_1/attach");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });
    let default = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .form_urlencoded_tuple("invoice_settings[default_payment_method]", "pm_1");
        then.status(200)
            .body(customer_with_default_json("cus_123", Some("pm_1")));
    });
    let create = created(&s.server, "active");
    let mut user = user();

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create(Some("pm_card_visa")),
    )
    .await
    .unwrap();

    attach.assert();
    default.assert();
    create.assert();
    assert_eq!(user.pm_type.as_deref(), Some("visa"));
    assert_eq!(user.pm_last_four.as_deref(), Some("4242"));
}

async fn assert_rejected_before_any_request(
    build: impl FnOnce(&mut User) -> SubscriptionBuilder<'_, User>,
    expected: fn(&Error) -> bool,
) {
    let server = MockServer::start_async().await;
    let cashier = fake_cashier(&server.base_url(), MemoryStore::default());
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });
    let mut user = user();

    let result = Cashier::scope(cashier, build(&mut user).create(None)).await;

    let error = result.unwrap_err();
    assert!(expected(&error), "{error:?}");
    any.assert_calls(0);
}

#[tokio::test]
async fn no_prices_is_an_error_before_any_request() {
    assert_rejected_before_any_request(
        |user| SubscriptionBuilder::new(user, "default", Vec::<String>::new()),
        |error| matches!(error, Error::NoPrices),
    )
    .await;
    assert_rejected_before_any_request(
        |user| SubscriptionBuilder::new(user, "default", Vec::<String>::new()).quantity(Some(2)),
        |error| matches!(error, Error::NoPrices),
    )
    .await;
}

#[tokio::test]
async fn quantity_without_a_price_needs_a_single_price() {
    assert_rejected_before_any_request(
        |user| SubscriptionBuilder::new(user, "default", ["price_1", "price_2"]).quantity(Some(2)),
        |error| matches!(error, Error::PriceRequired),
    )
    .await;
}

#[tokio::test]
async fn quantity_sets_the_only_price() {
    let s = setup().await;
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("items[0][quantity]", "5")
            .form_urlencoded_tuple_missing("items[1][price]");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .quantity(Some(5))
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn metered_price_sends_no_quantity_and_stores_the_meter() {
    let s = setup().await;
    let item = StripeItem {
        meter: Some("mtr_1"),
        ..StripeItem::new("si_1", "price_metered", None)
    };
    let create = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .form_urlencoded_tuple("items[0][price]", "price_metered")
            .form_urlencoded_tuple_missing("items[0][quantity]");
        then.status(200)
            .body(subscription_json("sub_1", "active", &[item]));
    });
    let meter = s.server.mock(|when, then| {
        when.method(GET).path("/v1/billing/meters/mtr_1");
        then.status(200).body(
            serde_json::json!({ "object": "billing.meter", "id": "mtr_1", "event_name": "api_requests" })
                .to_string(),
        );
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", Vec::<String>::new())
            .metered_price("price_metered")
            .create(None),
    )
    .await
    .unwrap();

    create.assert();
    meter.assert();
    let item = &subscription.items[0];
    assert_eq!(item.quantity, None);
    assert_eq!(item.meter_id.as_deref(), Some("mtr_1"));
    assert_eq!(item.meter_event_name.as_deref(), Some("api_requests"));
}

/// Answers the latest payment lookup of `sub_1` with a payment intent in
/// `status`.
fn latest_payment<'a>(server: &'a MockServer, status: &str) -> (Mock<'a>, Mock<'a>) {
    let lookup = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/subscriptions/sub_1")
            .query_param("expand[0]", "latest_invoice.payments");
        then.status(200).body(latest_payment_json("sub_1", "pi_1"));
    });
    let intent = payment_intent_json("pi_1", status);
    let intent = server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_1");
        then.status(200).body(intent);
    });
    (lookup, intent)
}

#[tokio::test]
async fn incomplete_payment_is_reported_after_the_subscription_is_stored() {
    let s = setup().await;
    created(&s.server, "incomplete");
    latest_payment(&s.server, "requires_action");
    let mut user = user();

    let result = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1").create(None),
    )
    .await;

    match result {
        Err(Error::IncompletePayment { kind, payment }) => {
            assert_eq!(kind, IncompletePaymentKind::PaymentActionRequired);
            assert!(payment.requires_action());
        }
        other => panic!("expected an incomplete payment, got {other:?}"),
    }
    let stored = s
        .store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.stripe_status, SubscriptionStatus::Incomplete);
}

#[tokio::test]
async fn ignore_incomplete_payments_returns_the_subscription() {
    let s = setup().await;
    created(&s.server, "incomplete");
    let (lookup, _) = latest_payment(&s.server, "requires_action");
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .ignore_incomplete_payments()
            .create(None),
    )
    .await
    .unwrap();

    assert!(subscription.incomplete());
    lookup.assert_calls(0);
}

#[tokio::test]
async fn payment_that_needs_confirmation_is_confirmed_with_the_payment_method() {
    let s = setup().await;
    s.server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });
    s.server.mock(|when, then| {
        when.method(POST).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", Some("pm_1")));
    });
    created(&s.server, "incomplete");
    latest_payment(&s.server, "requires_confirmation");
    let confirm = s.server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents/pi_1/confirm")
            .form_urlencoded_tuple("payment_method", "pm_1")
            .form_urlencoded_tuple("return_url", "https://example.com/done");
        then.status(200)
            .body(payment_intent_json("pi_1", "succeeded"));
    });
    s.server.mock(|when, then| {
        when.method(GET)
            .path("/v1/subscriptions/sub_1")
            .query_param_missing("expand[0]");
        then.status(200)
            .body(subscription_json("sub_1", "active", &one_item()));
    });
    let mut user = user();

    let subscription = Cashier::scope(
        s.cashier,
        SubscriptionBuilder::new(&mut user, "default", "price_1")
            .with_payment_confirmation_options(opts!({ "return_url": "https://example.com/done" }))
            .create(Some("pm_1")),
    )
    .await
    .unwrap();

    confirm.assert();
    assert_eq!(subscription.stripe_status, SubscriptionStatus::Active);
    let stored = s
        .store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.stripe_status, SubscriptionStatus::Active);
}
