//! Tests for the state of `Subscription` and the checks of `Payment`. They
//! need no network.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::store::{BillableId, MemoryStore, SubscriptionItemRecord, SubscriptionRecord};
use cashier::stripe_shared::{PaymentIntent, SubscriptionStatus};
use cashier::{
    Cashier, CashierConfig, Error, IncompletePaymentKind, Payment, Subscription,
    SubscriptionUpdateFailureReason,
};
use chrono::{Duration, Utc};
use support::payment_intent_json;

fn item(id: i64, price: &str, product: &str) -> SubscriptionItemRecord {
    SubscriptionItemRecord {
        id,
        subscription_id: 1,
        stripe_id: format!("si_{id}"),
        stripe_product: product.to_owned(),
        stripe_price: price.to_owned(),
        meter_id: None,
        quantity: Some(1),
        meter_event_name: None,
        created_at: None,
        updated_at: None,
    }
}

fn subscription(status: SubscriptionStatus) -> Subscription {
    Subscription::from_record(SubscriptionRecord {
        id: 1,
        billable_id: BillableId::Int(1),
        type_: "default".to_owned(),
        stripe_id: "sub_1".to_owned(),
        stripe_status: status,
        stripe_price: Some("price_1".to_owned()),
        quantity: Some(1),
        trial_ends_at: None,
        ends_at: None,
        created_at: None,
        updated_at: None,
        items: vec![item(1, "price_1", "prod_1")],
    })
}

fn active() -> Subscription {
    subscription(SubscriptionStatus::Active)
}

fn cashier_with(config: CashierConfig) -> Arc<Cashier> {
    Arc::new(Cashier::new(config, MemoryStore::default()).unwrap())
}

#[test]
fn active_excludes_incomplete_expired_and_unpaid() {
    assert!(active().active());
    assert!(subscription(SubscriptionStatus::Trialing).active());
    for status in [
        SubscriptionStatus::IncompleteExpired,
        SubscriptionStatus::Unpaid,
        SubscriptionStatus::Incomplete,
        SubscriptionStatus::PastDue,
    ] {
        assert!(!subscription(status.clone()).active(), "{status}");
    }
}

#[test]
fn incomplete_and_past_due_are_neither_active_nor_valid() {
    let incomplete = subscription(SubscriptionStatus::Incomplete);
    let past_due = subscription(SubscriptionStatus::PastDue);

    assert!(incomplete.incomplete() && !incomplete.past_due());
    assert!(past_due.past_due() && !past_due.incomplete());
    assert!(!incomplete.valid());
    assert!(!past_due.valid());
    assert!(active().valid());
}

#[tokio::test]
async fn past_due_is_active_when_kept_active() {
    let cashier = cashier_with(
        CashierConfig::builder("sk_test_123")
            .keep_past_due_subscriptions_active()
            .build(),
    );
    let past_due = subscription(SubscriptionStatus::PastDue);

    let (inside, incomplete) = Cashier::scope(cashier, async {
        (
            past_due.active(),
            subscription(SubscriptionStatus::Incomplete).active(),
        )
    })
    .await;

    assert!(inside);
    assert!(!incomplete);
    assert!(!past_due.active());
}

#[tokio::test]
async fn incomplete_is_active_when_kept_active() {
    let cashier = cashier_with(
        CashierConfig::builder("sk_test_123")
            .keep_incomplete_subscriptions_active()
            .build(),
    );
    let incomplete = subscription(SubscriptionStatus::Incomplete);

    let inside = Cashier::scope(cashier, async { incomplete.active() }).await;

    assert!(inside);
    assert!(!incomplete.active());
}

#[test]
fn ended_needs_ends_at_in_the_past() {
    let mut subscription = active();
    assert!(!subscription.canceled() && !subscription.ended());

    subscription.ends_at = Some(Utc::now() - Duration::days(5));
    assert!(subscription.canceled());
    assert!(subscription.ended());
    assert!(!subscription.active());
    assert!(!subscription.on_grace_period());
    assert!(!subscription.recurring());
}

#[test]
fn on_grace_period_when_ends_at_in_future() {
    let mut subscription = active();
    subscription.ends_at = Some(Utc::now() + Duration::days(5));

    assert!(subscription.canceled());
    assert!(subscription.on_grace_period());
    assert!(subscription.active());
    assert!(!subscription.ended());
    assert!(!subscription.recurring());
}

#[test]
fn recurring_when_not_on_trial_and_not_canceled() {
    let mut subscription = active();
    assert!(subscription.recurring());

    subscription.trial_ends_at = Some(Utc::now() + Duration::days(1));
    assert!(subscription.on_trial());
    assert!(!subscription.recurring());

    subscription.trial_ends_at = Some(Utc::now() - Duration::days(1));
    assert!(!subscription.on_trial());
    assert!(subscription.has_expired_trial());
    assert!(subscription.recurring());
}

#[test]
fn trial_in_the_future_is_not_expired() {
    let mut subscription = active();
    subscription.trial_ends_at = Some(Utc::now() + Duration::days(1));

    assert!(!subscription.has_expired_trial());
}

#[test]
fn valid_when_active_or_on_trial_or_on_grace_period() {
    let mut on_trial = subscription(SubscriptionStatus::Unpaid);
    on_trial.trial_ends_at = Some(Utc::now() + Duration::days(1));
    let mut on_grace = subscription(SubscriptionStatus::Unpaid);
    on_grace.ends_at = Some(Utc::now() + Duration::days(1));
    let mut ended = subscription(SubscriptionStatus::Canceled);
    ended.ends_at = Some(Utc::now() - Duration::days(1));

    assert!(active().valid());
    assert!(on_trial.valid());
    assert!(on_grace.valid());
    assert!(!ended.valid());
    assert!(!subscription(SubscriptionStatus::Unpaid).valid());
}

#[test]
fn has_single_and_multiple_prices() {
    let single = active();
    let mut multiple = active();
    multiple.stripe_price = None;

    assert!(single.has_single_price() && !single.has_multiple_prices());
    assert!(multiple.has_multiple_prices() && !multiple.has_single_price());
}

#[test]
fn has_price_and_has_product_check_items() {
    let single = active();
    let mut multiple = active();
    multiple.stripe_price = None;
    multiple.items.push(item(2, "price_2", "prod_2").into());

    assert!(single.has_price("price_1"));
    assert!(!single.has_price("price_2"));
    assert!(multiple.has_price("price_2"));
    assert!(!multiple.has_price("price_3"));
    assert!(multiple.has_product("prod_2"));
    assert!(!single.has_product("prod_2"));
}

#[test]
fn find_item_or_fail_errors_with_subscription_item_not_found() {
    let subscription = active();

    assert_eq!(
        subscription.find_item_or_fail("price_1").unwrap().stripe_id,
        "si_1"
    );
    let missing = subscription.find_item_or_fail("price_9");
    assert!(matches!(missing, Err(Error::SubscriptionItemNotFound(p)) if p == "price_9"));
}

#[test]
fn guard_against_incomplete() {
    assert!(active().guard_against_incomplete().is_ok());
    assert!(
        subscription(SubscriptionStatus::PastDue)
            .guard_against_incomplete()
            .is_ok()
    );

    let result = subscription(SubscriptionStatus::Incomplete).guard_against_incomplete();

    assert!(matches!(
        result,
        Err(Error::SubscriptionUpdateFailure {
            subscription,
            reason: SubscriptionUpdateFailureReason::Incomplete,
        }) if subscription == "sub_1"
    ));
}

#[test]
fn guard_against_multiple_prices() {
    let mut multiple = active();
    multiple.stripe_price = None;

    assert!(active().guard_against_multiple_prices().is_ok());
    assert!(matches!(
        multiple.guard_against_multiple_prices(),
        Err(Error::PriceRequired)
    ));
}

#[test]
fn payment_is_incomplete_when_past_due_or_incomplete() {
    assert!(subscription(SubscriptionStatus::Incomplete).has_incomplete_payment());
    assert!(subscription(SubscriptionStatus::PastDue).has_incomplete_payment());
    assert!(!active().has_incomplete_payment());
}

fn payment(status: &str) -> Payment {
    let intent: PaymentIntent =
        cashier::miniserde::json::from_str(&payment_intent_json("pi_1", status)).unwrap();
    Payment::new(intent)
}

#[test]
fn payment_status_helpers() {
    assert!(payment("requires_payment_method").requires_payment_method());
    assert!(payment("requires_action").requires_action());
    assert!(payment("requires_confirmation").requires_confirmation());
    assert!(payment("requires_capture").requires_capture());
    assert!(payment("canceled").is_canceled());
    assert!(payment("succeeded").is_succeeded());
    assert!(payment("processing").is_processing());
    assert!(!payment("succeeded").requires_action());
    assert_eq!(payment("succeeded").id(), "pi_1");
    assert_eq!(payment("succeeded").client_secret(), Some("pi_1_secret_x"));
}

#[test]
fn payment_validation_names_the_missing_step() {
    for (status, expected) in [
        (
            "requires_payment_method",
            IncompletePaymentKind::PaymentFailure,
        ),
        (
            "requires_action",
            IncompletePaymentKind::PaymentActionRequired,
        ),
        (
            "requires_confirmation",
            IncompletePaymentKind::RequiresConfirmation,
        ),
    ] {
        match payment(status).validate() {
            Err(Error::IncompletePayment { kind, payment }) => {
                assert_eq!(kind, expected);
                assert_eq!(payment.id(), "pi_1");
            }
            other => panic!("{status}: expected an incomplete payment, got {other:?}"),
        }
    }
    for status in ["succeeded", "processing", "requires_capture", "canceled"] {
        assert!(payment(status).validate().is_ok(), "{status}");
    }
}

#[test]
fn incomplete_payment_message_names_the_payment() {
    let error = payment("requires_action").validate().unwrap_err();

    assert_eq!(
        error.to_string(),
        "payment pi_1 is incomplete: the customer must take an extra step"
    );
}
