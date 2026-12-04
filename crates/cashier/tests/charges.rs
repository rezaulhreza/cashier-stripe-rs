//! Tests for `PerformsCharges` and `Payment`. Each test runs against a mock
//! Stripe server and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use cashier::prelude::*;
use cashier::store::{MemoryStore, Store as _};
use cashier::testing::fake_cashier;
use cashier::{CashierConfig, Error, IncompletePaymentKind, opts};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use support::{User, payment_intent_json};

fn store() -> MemoryStore {
    let store = MemoryStore::default();
    store.insert_billable(1);
    store
}

/// A payment intent with the given status, amount, currency and customer.
fn intent_json(
    id: &str,
    status: &str,
    amount: i64,
    currency: &str,
    customer: Option<&str>,
) -> String {
    let mut intent: serde_json::Value =
        serde_json::from_str(&payment_intent_json(id, status)).unwrap();
    intent["amount"] = amount.into();
    intent["currency"] = currency.into();
    intent["customer"] = customer.into();
    intent.to_string()
}

fn payment(status: &str, amount: i64, currency: &str) -> Payment {
    Payment::new(
        cashier::miniserde::json::from_str(&intent_json("pi_1", status, amount, currency, None))
            .unwrap(),
    )
}

#[tokio::test]
async fn charge_confirms_a_payment_for_the_stripe_customer() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .form_urlencoded_tuple("amount", "1000")
            .form_urlencoded_tuple("currency", "usd")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("payment_method", "pm_1")
            .form_urlencoded_tuple("confirmation_method", "automatic")
            .form_urlencoded_tuple("confirm", "true")
            .form_urlencoded_tuple("return_url", "https://example.com/return");
        then.status(200).body(intent_json(
            "pi_1",
            "succeeded",
            1000,
            "usd",
            Some("cus_123"),
        ));
    });
    let user = User::with_stripe_id("cus_123");

    let payment = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        user.charge(
            1000,
            "pm_1",
            opts!({ "return_url": "https://example.com/return" }),
        ),
    )
    .await
    .unwrap();

    create.assert();
    assert!(payment.is_succeeded());
    assert_eq!(payment.raw_amount(), 1000);
}

#[tokio::test]
async fn charge_without_stripe_customer_sends_no_customer() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .body_excludes("customer");
        then.status(200)
            .body(intent_json("pi_1", "succeeded", 1000, "usd", None));
    });

    Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::ada().charge(1000, "pm_1", Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn charge_that_needs_an_extra_step_is_an_incomplete_payment() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(POST).path("/v1/payment_intents");
        then.status(200).body(intent_json(
            "pi_1",
            "requires_action",
            1000,
            "usd",
            Some("cus_123"),
        ));
    });

    let result = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::with_stripe_id("cus_123").charge(1000, "pm_1", Options::new()),
    )
    .await;

    match result {
        Err(Error::IncompletePayment { kind, payment }) => {
            assert_eq!(kind, IncompletePaymentKind::PaymentActionRequired);
            assert!(payment.requires_action());
            assert_eq!(payment.raw_amount(), 1000);
        }
        other => panic!("expected an incomplete payment, got {other:?}"),
    }
}

#[tokio::test]
async fn charge_options_replace_the_defaults_but_not_the_payment_method() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .form_urlencoded_tuple("confirm", "false")
            .form_urlencoded_tuple("currency", "eur")
            .form_urlencoded_tuple("payment_method", "pm_1")
            .form_urlencoded_tuple("amount", "500")
            .form_urlencoded_tuple("off_session", "true");
        then.status(200)
            .body(intent_json("pi_1", "requires_capture", 500, "eur", None));
    });

    let payment = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::ada().charge(
            500,
            "pm_1",
            opts!({ "confirm": false, "currency": "eur", "payment_method": "pm_other", "amount": 1, "off_session": true }),
        ),
    )
    .await
    .unwrap();

    create.assert();
    assert!(payment.requires_capture());
}

#[tokio::test]
async fn currency_comes_from_the_configuration() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .form_urlencoded_tuple("currency", "gbp");
        then.status(200).body(intent_json(
            "pi_1",
            "requires_payment_method",
            1000,
            "gbp",
            None,
        ));
    });
    let config = CashierConfig::builder("sk_test_123")
        .api_base(server.base_url())
        .currency("gbp")
        .build();
    let cashier = std::sync::Arc::new(Cashier::new(config, store()).unwrap());

    Cashier::scope(cashier, User::ada().create_payment(1000, Options::new()))
        .await
        .unwrap();

    create.assert();
}

#[tokio::test]
async fn pay_turns_on_automatic_payment_methods() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .form_urlencoded_tuple("automatic_payment_methods[enabled]", "true")
            .body_excludes("payment_method_types")
            .body_excludes("confirm");
        then.status(200).body(intent_json(
            "pi_1",
            "requires_payment_method",
            1000,
            "usd",
            Some("cus_123"),
        ));
    });

    let payment = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::with_stripe_id("cus_123").pay(
            1000,
            opts!({ "payment_method_types": ["card"], "allowed_payment_method_types": ["card"] }),
        ),
    )
    .await
    .unwrap();

    create.assert();
    assert!(payment.requires_payment_method());
}

#[tokio::test]
async fn pay_sends_exactly_the_payment_fields() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_intents").body(
            "amount=1000&automatic_payment_methods[enabled]=true&currency=usd&customer=cus_123",
        );
        then.status(200).body(intent_json(
            "pi_1",
            "requires_payment_method",
            1000,
            "usd",
            Some("cus_123"),
        ));
    });

    let payment = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::with_stripe_id("cus_123").pay(1000, opts!({ "payment_method_types": ["card"] })),
    )
    .await
    .unwrap();

    create.assert();
    assert!(payment.requires_payment_method());
}

#[tokio::test]
async fn pay_with_sends_the_payment_method_types() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .form_urlencoded_tuple("allowed_payment_method_types[0]", "card")
            .form_urlencoded_tuple("allowed_payment_method_types[1]", "sepa_debit")
            .body_excludes("automatic_payment_methods")
            .body_excludes("&payment_method_types");
        then.status(200).body(intent_json(
            "pi_1",
            "requires_payment_method",
            1000,
            "usd",
            None,
        ));
    });

    Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::ada().pay_with(
            1000,
            &["card", "sepa_debit"],
            opts!({ "automatic_payment_methods": { "enabled": true }, "payment_method_types": ["card"] }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn pay_with_sends_exactly_the_payment_fields() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents")
            .body("allowed_payment_method_types[0]=card&amount=1000&currency=usd");
        then.status(200).body(intent_json(
            "pi_1",
            "requires_payment_method",
            1000,
            "usd",
            None,
        ));
    });

    Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::ada().pay_with(1000, &["card"], Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn find_payment_returns_the_payment_or_none_when_missing() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_1");
        then.status(200)
            .body(intent_json("pi_1", "succeeded", 1000, "usd", None));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_missing");
        then.status(404).body(
            r#"{"error":{"type":"invalid_request_error","message":"No such payment_intent"}}"#,
        );
    });
    let cashier = fake_cashier(&server.base_url(), store());
    let user = User::ada();

    let found = Cashier::scope(cashier.clone(), user.find_payment("pi_1"))
        .await
        .unwrap();
    let missing = Cashier::scope(cashier, user.find_payment("pi_missing"))
        .await
        .unwrap();

    assert_eq!(found.unwrap().id(), "pi_1");
    assert!(missing.is_none());
}

#[tokio::test]
async fn find_payment_returns_other_stripe_errors() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_1");
        then.status(401)
            .body(r#"{"error":{"type":"invalid_request_error","message":"Invalid API key"}}"#);
    });

    let result = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::ada().find_payment("pi_1"),
    )
    .await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn refund_names_the_payment_intent() {
    let server = MockServer::start_async().await;
    let refund = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/refunds")
            .form_urlencoded_tuple("payment_intent", "pi_1")
            .form_urlencoded_tuple("amount", "500");
        then.status(200).body(
            serde_json::json!({
                "object": "refund",
                "id": "re_1",
                "amount": 500,
                "created": 1_700_000_000,
                "currency": "usd",
                "payment_intent": "pi_1",
                "status": "succeeded",
            })
            .to_string(),
        );
    });

    let result = Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        User::ada().refund(
            "pi_1",
            opts!({ "amount": 500, "payment_intent": "pi_other" }),
        ),
    )
    .await
    .unwrap();

    refund.assert();
    assert_eq!(result.amount, 500);
}

#[tokio::test]
async fn capture_and_cancel_keep_the_new_payment_intent() {
    let server = MockServer::start_async().await;
    let capture = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_intents/pi_1/capture")
            .form_urlencoded_tuple("amount_to_capture", "800");
        then.status(200)
            .body(intent_json("pi_1", "succeeded", 1000, "usd", None));
    });
    let cancel = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_intents/pi_1/cancel");
        then.status(200)
            .body(intent_json("pi_1", "canceled", 1000, "usd", None));
    });
    let cashier = fake_cashier(&server.base_url(), store());
    let mut payment = payment("requires_capture", 1000, "usd");

    Cashier::scope(
        cashier.clone(),
        payment.capture(opts!({ "amount_to_capture": 800 })),
    )
    .await
    .unwrap();
    assert!(payment.is_succeeded());
    Cashier::scope(cashier, payment.cancel(Options::new()))
        .await
        .unwrap();

    capture.assert();
    cancel.assert();
    assert!(payment.is_canceled());
}

#[tokio::test]
async fn refresh_fetches_the_payment_intent_with_expansions() {
    let server = MockServer::start_async().await;
    let fetch = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/payment_intents/pi_1")
            .query_param("expand[0]", "latest_charge");
        then.status(200)
            .body(intent_json("pi_1", "processing", 1000, "usd", None));
    });
    let mut payment = payment("requires_confirmation", 1000, "usd");

    Cashier::scope(
        fake_cashier(&server.base_url(), store()),
        payment.refresh(&["latest_charge"]),
    )
    .await
    .unwrap();

    fetch.assert();
    assert!(payment.is_processing());
}

#[tokio::test]
async fn customer_is_the_stored_billable_of_the_stripe_customer() {
    let server = MockServer::start_async().await;
    let store = store();
    store.insert_billable(2);
    store
        .set_billable_stripe_id(&BillableId::Int(2), Some("cus_2"))
        .await
        .unwrap();
    let cashier = fake_cashier(&server.base_url(), store);
    let owned = Payment::new(
        cashier::miniserde::json::from_str(&intent_json(
            "pi_1",
            "succeeded",
            1000,
            "usd",
            Some("cus_2"),
        ))
        .unwrap(),
    );
    let guest = payment("succeeded", 1000, "usd");

    let billable = Cashier::scope(cashier.clone(), owned.customer())
        .await
        .unwrap();
    let nobody = Cashier::scope(cashier, guest.customer()).await.unwrap();

    assert_eq!(billable.map(|record| record.id), Some(BillableId::Int(2)));
    assert!(nobody.is_none());
}

#[test]
fn amount_is_formatted_in_the_currency_of_the_payment() {
    assert_eq!(payment("succeeded", 1050, "usd").amount(), "$10.50");
    assert_eq!(payment("succeeded", 1050, "eur").amount(), "€10.50");
    assert_eq!(payment("succeeded", 1050, "jpy").amount(), "¥1,050");
}

#[test]
fn status_predicates_follow_the_payment_intent_status() {
    assert!(payment("requires_payment_method", 1, "usd").requires_payment_method());
    assert!(payment("requires_action", 1, "usd").requires_action());
    assert!(payment("canceled", 1, "usd").is_canceled());
    assert!(payment("succeeded", 1, "usd").is_succeeded());
    assert!(!payment("succeeded", 1, "usd").requires_action());
}

#[test]
fn validate_reports_the_kind_of_incomplete_payment() {
    let kind = |status| match payment(status, 1, "usd").validate() {
        Err(Error::IncompletePayment { kind, .. }) => Some(kind),
        Ok(()) => None,
        Err(other) => panic!("unexpected error {other}"),
    };
    assert_eq!(
        kind("requires_payment_method"),
        Some(IncompletePaymentKind::PaymentFailure)
    );
    assert_eq!(
        kind("requires_action"),
        Some(IncompletePaymentKind::PaymentActionRequired)
    );
    assert_eq!(
        kind("requires_confirmation"),
        Some(IncompletePaymentKind::RequiresConfirmation)
    );
    assert_eq!(kind("succeeded"), None);
    assert_eq!(kind("processing"), None);
}
