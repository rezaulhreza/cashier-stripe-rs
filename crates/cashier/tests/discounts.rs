//! Tests for coupons, discounts and promotion codes on billables and
//! subscriptions. Each test runs against a mock Stripe server and a
//! `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::{MemoryStore, Store as _};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::fake_cashier;
use cashier::{Coupon, Discount, Error, PromotionCode, opts};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use support::{
    StripeItem, User, coupon_value, discount_value, new_subscription, promotion_code_value,
    subscription_value,
};

fn setup(server: &MockServer) -> (MemoryStore, Arc<Cashier>) {
    let store = MemoryStore::default();
    store.insert_billable(1);
    let cashier = fake_cashier(&server.base_url(), store.clone());
    (store, cashier)
}

/// A Stripe subscription whose discounts are `discounts`.
fn subscription_with_discounts(id: &str, discounts: &[serde_json::Value]) -> String {
    let mut subscription =
        subscription_value(id, "active", &[StripeItem::new("si_1", "price_1", Some(1))]);
    subscription["discounts"] = discounts.into();
    subscription.to_string()
}

fn coupon(value: &serde_json::Value) -> Coupon {
    Coupon::new(cashier::miniserde::json::from_str(&value.to_string()).unwrap())
}

#[test]
fn coupon_name_falls_back_to_the_id() {
    let mut value = coupon_value("co_1", Some(25.0), None);
    assert_eq!(coupon(&value).name(), "co_1");
    value["name"] = "Launch".into();
    assert_eq!(coupon(&value).name(), "Launch");
}

#[test]
fn percentage_coupon_has_no_amount_off() {
    let coupon = coupon(&coupon_value("co_1", Some(25.5), None));
    assert!(coupon.is_percentage());
    assert_eq!(coupon.percent_off(), Some(25.5));
    assert_eq!(coupon.amount_off(), None);
    assert!(!coupon.is_forever_amount_off());
}

#[test]
fn amount_coupon_formats_its_amount_in_its_currency() {
    let coupon = coupon(&coupon_value("co_1", None, Some(500)));
    assert!(!coupon.is_percentage());
    assert_eq!(coupon.raw_amount_off(), Some(500));
    assert_eq!(coupon.amount_off().as_deref(), Some("$5.00"));
    assert!(coupon.is_forever_amount_off());
    assert_eq!(coupon.duration(), "forever");
}

#[tokio::test]
async fn discount_reads_an_expanded_coupon_and_promotion_code() {
    let discount = Discount::new(
        cashier::miniserde::json::from_str(
            &discount_value(
                "di_1",
                coupon_value("co_1", Some(10.0), None),
                Some(promotion_code_value("promo_1", "WELCOME", "co_1".into())),
            )
            .to_string(),
        )
        .unwrap(),
    );

    let coupon = discount.coupon().await.unwrap();
    let code = discount.promotion_code().await.unwrap().unwrap();

    assert_eq!(coupon.id(), "co_1");
    assert_eq!(code.code(), "WELCOME");
    assert_eq!(
        discount.start().map(|start| start.timestamp()),
        Some(1_700_000_000)
    );
    assert_eq!(discount.end(), None);
}

#[tokio::test]
async fn discount_fetches_a_coupon_that_is_only_an_id() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let fetch = server.mock(|when, then| {
        when.method(GET).path("/v1/coupons/co_1");
        then.status(200)
            .body(coupon_value("co_1", Some(10.0), None).to_string());
    });
    let discount = Discount::new(
        cashier::miniserde::json::from_str(
            &discount_value("di_1", "co_1".into(), None).to_string(),
        )
        .unwrap(),
    );

    let coupon = Cashier::scope(cashier.clone(), discount.coupon())
        .await
        .unwrap();
    let code = Cashier::scope(cashier, discount.promotion_code())
        .await
        .unwrap();

    fetch.assert();
    assert_eq!(coupon.id(), "co_1");
    assert!(code.is_none());
}

#[tokio::test]
async fn promotion_code_fetches_a_coupon_that_is_only_an_id() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    server.mock(|when, then| {
        when.method(GET).path("/v1/coupons/co_2");
        then.status(200)
            .body(coupon_value("co_2", None, Some(100)).to_string());
    });
    let code = PromotionCode::new(
        cashier::miniserde::json::from_str(
            &promotion_code_value("promo_1", "SAVE", "co_2".into()).to_string(),
        )
        .unwrap(),
    );

    let coupon = Cashier::scope(cashier, code.coupon()).await.unwrap();

    assert_eq!(coupon.raw_amount_off(), Some(100));
}

#[tokio::test]
async fn subscription_discounts_are_read_with_promotion_codes_expanded() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let fetch = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/subscriptions/sub_1")
            .query_param("expand[0]", "discounts.promotion_code");
        then.status(200).body(subscription_with_discounts(
            "sub_1",
            &[
                discount_value("di_1", coupon_value("co_1", Some(10.0), None), None),
                discount_value("di_2", coupon_value("co_2", Some(5.0), None), None),
            ],
        ));
    });
    let record = store
        .insert_subscription(&new_subscription(
            "default",
            "sub_1",
            SubscriptionStatus::Active,
        ))
        .await
        .unwrap();
    let subscription = Subscription::from_record(record);

    let discounts = Cashier::scope(cashier.clone(), subscription.discounts())
        .await
        .unwrap();
    let first = Cashier::scope(cashier, subscription.discount())
        .await
        .unwrap();

    fetch.assert_calls(2);
    let ids: Vec<&str> = discounts.iter().map(Discount::id).collect();
    assert_eq!(ids, ["di_1", "di_2"]);
    assert_eq!(
        first.map(|discount| discount.id().to_owned()).as_deref(),
        Some("di_1")
    );
}

#[tokio::test]
async fn subscription_coupon_and_promotion_code_replace_the_discounts() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let coupon = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("discounts[0][coupon]", "co_1");
        then.status(200)
            .body(subscription_with_discounts("sub_1", &[]));
    });
    let code = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions/sub_1")
            .form_urlencoded_tuple("discounts[0][promotion_code]", "promo_1");
        then.status(200)
            .body(subscription_with_discounts("sub_1", &[]));
    });
    let record = store
        .insert_subscription(&new_subscription(
            "default",
            "sub_1",
            SubscriptionStatus::Active,
        ))
        .await
        .unwrap();
    let subscription = Subscription::from_record(record);

    Cashier::scope(cashier.clone(), subscription.apply_coupon("co_1"))
        .await
        .unwrap();
    Cashier::scope(cashier, subscription.apply_promotion_code("promo_1"))
        .await
        .unwrap();

    coupon.assert();
    code.assert();
}

/// Mocks the coupon update of each subscription in `ids` and returns the
/// mocks.
fn mock_coupon_updates<'a>(server: &'a MockServer, ids: &[&str]) -> Vec<httpmock::Mock<'a>> {
    ids.iter()
        .map(|id| {
            let id = (*id).to_owned();
            server.mock(move |when, then| {
                when.method(POST)
                    .path(format!("/v1/subscriptions/{id}"))
                    .form_urlencoded_tuple("discounts[0][coupon]", "co_1");
                then.status(200).body(subscription_with_discounts(&id, &[]));
            })
        })
        .collect()
}

async fn seed_three(store: &MemoryStore) {
    for (type_, id, status) in [
        ("main", "sub_main", SubscriptionStatus::Active),
        ("premium", "sub_premium", SubscriptionStatus::Active),
        ("old", "sub_old", SubscriptionStatus::Canceled),
    ] {
        store
            .insert_subscription(&new_subscription(type_, id, status))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn billable_coupon_goes_to_the_first_active_subscription_without_a_default() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    seed_three(&store).await;
    let mocks = mock_coupon_updates(&server, &["sub_main", "sub_premium", "sub_old"]);

    Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123").apply_coupon("co_1"),
    )
    .await
    .unwrap();

    let calls: usize = mocks.iter().map(httpmock::Mock::calls).sum();
    assert_eq!(calls, 1);
    mocks[2].assert_calls(0);
}

#[tokio::test]
async fn billable_coupon_goes_to_the_default_subscription_first() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    seed_three(&store).await;
    store
        .insert_subscription(&new_subscription(
            "default",
            "sub_default",
            SubscriptionStatus::PastDue,
        ))
        .await
        .unwrap();
    let mocks = mock_coupon_updates(&server, &["sub_default", "sub_main", "sub_premium"]);

    Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123").apply_coupon("co_1"),
    )
    .await
    .unwrap();

    mocks[0].assert();
    mocks[1].assert_calls(0);
    mocks[2].assert_calls(0);
}

#[tokio::test]
async fn billable_coupon_for_types_skips_other_and_inactive_subscriptions() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    seed_three(&store).await;
    let mocks = mock_coupon_updates(&server, &["sub_main", "sub_premium", "sub_old"]);

    Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123").apply_coupon_for("co_1", &["premium", "old"]),
    )
    .await
    .unwrap();

    mocks[0].assert_calls(0);
    mocks[1].assert();
    mocks[2].assert_calls(0);
}

#[tokio::test]
async fn billable_coupon_for_all_goes_to_every_active_subscription() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    seed_three(&store).await;
    let mocks = mock_coupon_updates(&server, &["sub_main", "sub_premium", "sub_old"]);

    Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123").apply_coupon_to_all_subscriptions("co_1"),
    )
    .await
    .unwrap();

    mocks[0].assert();
    mocks[1].assert();
    mocks[2].assert_calls(0);
}

#[tokio::test]
async fn billable_promotion_codes_follow_the_same_targets() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    seed_three(&store).await;
    let all = server.mock(|when, then| {
        when.method(POST)
            .form_urlencoded_tuple("discounts[0][promotion_code]", "promo_1");
        then.status(200)
            .body(subscription_with_discounts("sub_main", &[]));
    });
    let user = User::with_stripe_id("cus_123");

    Cashier::scope(cashier.clone(), user.apply_promotion_code("promo_1"))
        .await
        .unwrap();
    Cashier::scope(
        cashier.clone(),
        user.apply_promotion_code_for("promo_1", &["premium"]),
    )
    .await
    .unwrap();
    Cashier::scope(
        cashier,
        user.apply_promotion_code_to_all_subscriptions("promo_1"),
    )
    .await
    .unwrap();

    all.assert_calls(4);
}

#[tokio::test]
async fn applying_a_coupon_needs_a_stripe_customer() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    seed_three(&store).await;

    let result = Cashier::scope(cashier, User::ada().apply_coupon("co_1")).await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
}

#[tokio::test]
async fn billable_discount_is_the_discount_of_the_primary_subscription() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    store
        .insert_subscription(&new_subscription(
            "main",
            "sub_main",
            SubscriptionStatus::Active,
        ))
        .await
        .unwrap();
    server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_main");
        then.status(200).body(subscription_with_discounts(
            "sub_main",
            &[discount_value(
                "di_1",
                coupon_value("co_1", Some(10.0), None),
                None,
            )],
        ));
    });
    let user = User::with_stripe_id("cus_123");

    let discount = Cashier::scope(cashier.clone(), user.discount())
        .await
        .unwrap();
    let discounts = Cashier::scope(cashier, user.discounts()).await.unwrap();

    assert_eq!(discount.map(|d| d.id().to_owned()).as_deref(), Some("di_1"));
    assert_eq!(discounts.len(), 1);
}

#[tokio::test]
async fn billable_discount_is_none_without_subscriptions() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);

    let discount = Cashier::scope(cashier, User::with_stripe_id("cus_123").discount())
        .await
        .unwrap();

    assert!(discount.is_none());
}

fn promotion_list(codes: &[serde_json::Value]) -> String {
    serde_json::json!({
        "object": "list",
        "data": codes,
        "has_more": false,
        "url": "/v1/promotion_codes",
    })
    .to_string()
}

#[tokio::test]
async fn promotion_code_is_found_by_its_code() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let find = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/promotion_codes")
            .query_param("code", "WELCOME")
            .query_param("limit", "1")
            .query_param_missing("active");
        then.status(200).body(promotion_list(&[promotion_code_value(
            "promo_1",
            "WELCOME",
            "co_1".into(),
        )]));
    });

    let code = Cashier::scope(
        cashier,
        User::ada().find_promotion_code("WELCOME", Options::new()),
    )
    .await
    .unwrap();

    find.assert();
    assert_eq!(
        code.map(|code| code.id().to_owned()).as_deref(),
        Some("promo_1")
    );
}

#[tokio::test]
async fn active_promotion_code_search_always_asks_for_active_codes() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let find = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/promotion_codes")
            .query_param("code", "OLD")
            .query_param("active", "true");
        then.status(200).body(promotion_list(&[]));
    });

    let code = Cashier::scope(
        cashier,
        User::ada().find_active_promotion_code("OLD", opts!({ "active": false })),
    )
    .await
    .unwrap();

    find.assert();
    assert!(code.is_none());
}
