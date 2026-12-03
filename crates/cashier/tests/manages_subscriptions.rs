//! Tests for the subscription checks of `ManagesSubscriptions`. They read a
//! `MemoryStore` and send no request.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::{
    MemoryStore, NewSubscription, NewSubscriptionItem, Store as _, SubscriptionRecord,
};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::fake_cashier;
use chrono::{DateTime, Duration, Utc};

#[derive(Billable)]
struct User {
    id: i64,
    stripe_id: Option<String>,
    trial_ends_at: Option<DateTime<Utc>>,
}

fn user() -> User {
    User {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
        trial_ends_at: None,
    }
}

fn setup() -> (MemoryStore, Arc<Cashier>) {
    let store = MemoryStore::default();
    store.insert_billable(1);
    store.insert_billable(2);
    // Nothing here sends a request, so the address is never used.
    let cashier = fake_cashier("http://127.0.0.1:9", store.clone());
    (store, cashier)
}

/// A subscription of billable 1 with one item of `price` in `prod_1`.
fn new(type_: &str, stripe_id: &str, price: &str) -> NewSubscription {
    NewSubscription {
        billable_id: BillableId::Int(1),
        type_: type_.to_owned(),
        stripe_id: stripe_id.to_owned(),
        stripe_status: SubscriptionStatus::Active,
        stripe_price: Some(price.to_owned()),
        quantity: Some(1),
        trial_ends_at: None,
        ends_at: None,
        items: vec![NewSubscriptionItem {
            stripe_id: format!("si_{stripe_id}"),
            stripe_product: "prod_1".to_owned(),
            stripe_price: price.to_owned(),
            meter_id: None,
            quantity: Some(1),
            meter_event_name: None,
        }],
    }
}

/// Inserts `subscription` created `days_ago` days ago.
async fn insert(
    store: &MemoryStore,
    subscription: NewSubscription,
    days_ago: i64,
) -> SubscriptionRecord {
    let record = store.insert_subscription(&subscription).await.unwrap();
    let dated = SubscriptionRecord {
        created_at: Some(Utc::now() - Duration::days(days_ago)),
        ..record
    };
    store.update_subscription(&dated).await.unwrap();
    dated
}

#[tokio::test]
async fn newest_subscription_of_a_type_wins() {
    let (store, cashier) = setup();
    let ended = NewSubscription {
        stripe_status: SubscriptionStatus::Canceled,
        ends_at: Some(Utc::now() - Duration::days(1)),
        ..new("default", "sub_old", "price_1")
    };
    insert(&store, ended, 10).await;
    let user = user();

    let before = Cashier::scope(cashier.clone(), user.subscribed("default"))
        .await
        .unwrap();
    insert(&store, new("default", "sub_new", "price_1"), 1).await;
    let (subscription, after, all) = Cashier::scope(cashier, async {
        (
            user.subscription("default").await.unwrap(),
            user.subscribed("default").await.unwrap(),
            user.subscriptions().await.unwrap(),
        )
    })
    .await;

    assert!(!before);
    assert_eq!(subscription.unwrap().stripe_id, "sub_new");
    assert!(after);
    let ids: Vec<&str> = all.iter().map(|s| s.stripe_id.as_str()).collect();
    assert_eq!(ids, ["sub_new", "sub_old"]);
}

#[tokio::test]
async fn subscriptions_of_other_billables_and_types_do_not_count() {
    let (store, cashier) = setup();
    insert(
        &store,
        NewSubscription {
            billable_id: BillableId::Int(2),
            ..new("default", "sub_other", "price_1")
        },
        1,
    )
    .await;
    insert(&store, new("premium", "sub_premium", "price_1"), 1).await;
    let user = user();

    let (default, premium) = Cashier::scope(cashier, async {
        (
            user.subscribed("default").await.unwrap(),
            user.subscribed("premium").await.unwrap(),
        )
    })
    .await;

    assert!(!default);
    assert!(premium);
}

#[tokio::test]
async fn subscribed_to_product_and_price_need_a_valid_subscription() {
    let (store, cashier) = setup();
    insert(&store, new("main", "sub_1", "price_1"), 1).await;
    let user = user();

    let checks = Cashier::scope(cashier, async {
        [
            user.subscribed_to_product(&["prod_1"], "main")
                .await
                .unwrap(),
            user.subscribed_to_product(&["prod_2", "prod_1"], "main")
                .await
                .unwrap(),
            !user
                .subscribed_to_product(&["prod_2"], "main")
                .await
                .unwrap(),
            user.subscribed_to_price(&["price_1"], "main")
                .await
                .unwrap(),
            !user
                .subscribed_to_price(&["price_1"], "something")
                .await
                .unwrap(),
            !user
                .subscribed_to_price(&["price_2"], "main")
                .await
                .unwrap(),
            user.on_product("prod_1").await.unwrap(),
            user.on_price("price_1").await.unwrap(),
            !user.on_price("price_2").await.unwrap(),
        ]
    })
    .await;

    assert_eq!(checks, [true; 9]);
}

#[tokio::test]
async fn on_price_ignores_subscriptions_that_are_not_valid() {
    let (store, cashier) = setup();
    insert(
        &store,
        NewSubscription {
            stripe_status: SubscriptionStatus::IncompleteExpired,
            ..new("main", "sub_1", "price_1")
        },
        1,
    )
    .await;
    let user = user();

    let (price, product) = Cashier::scope(cashier, async {
        (
            user.on_price("price_1").await.unwrap(),
            user.on_product("prod_1").await.unwrap(),
        )
    })
    .await;

    assert!(!price);
    assert!(!product);
}

#[tokio::test]
async fn generic_trial_counts_as_a_trial() {
    let (_store, cashier) = setup();
    let tomorrow = Utc::now() + Duration::days(1);
    let user = User {
        trial_ends_at: Some(tomorrow),
        ..user()
    };

    let (on_trial, for_price, ends_at, subscribed) = Cashier::scope(cashier, async {
        (
            user.on_trial("default").await.unwrap(),
            user.on_trial_for_price("default", "price_1").await.unwrap(),
            user.trial_ends_at_for("default").await.unwrap(),
            user.subscribed("default").await.unwrap(),
        )
    })
    .await;

    assert!(user.on_generic_trial());
    assert!(!user.has_expired_generic_trial());
    assert!(on_trial);
    assert!(!for_price);
    assert_eq!(ends_at, Some(tomorrow));
    assert!(!subscribed);
}

#[tokio::test]
async fn generic_trial_end_wins_over_a_subscription_without_trial() {
    let (store, cashier) = setup();
    insert(&store, new("default", "sub_1", "price_1"), 1).await;
    let tomorrow = Utc::now() + Duration::days(1);
    let user = User {
        trial_ends_at: Some(tomorrow),
        ..user()
    };

    let (subscription, ends_at) = Cashier::scope(cashier, async {
        (
            user.subscription("default").await.unwrap().unwrap(),
            user.trial_ends_at_for("default").await.unwrap(),
        )
    })
    .await;

    assert!(!subscription.on_trial());
    assert_eq!(ends_at, Some(tomorrow));
}

#[tokio::test]
async fn expired_generic_trial_is_reported() {
    let (_store, cashier) = setup();
    let user = User {
        trial_ends_at: Some(Utc::now() - Duration::days(5)),
        ..user()
    };

    let (on_trial, expired) = Cashier::scope(cashier, async {
        (
            user.on_trial("default").await.unwrap(),
            user.has_expired_trial("default").await.unwrap(),
        )
    })
    .await;

    assert!(!user.on_generic_trial());
    assert!(user.has_expired_generic_trial());
    assert!(!on_trial);
    assert!(expired);
}

#[tokio::test]
async fn subscription_trial_checks_use_the_newest_subscription() {
    let (store, cashier) = setup();
    let trial_end = Utc::now() + Duration::days(7);
    insert(
        &store,
        NewSubscription {
            stripe_status: SubscriptionStatus::Trialing,
            trial_ends_at: Some(trial_end),
            ..new("default", "sub_1", "price_1")
        },
        1,
    )
    .await;
    insert(
        &store,
        NewSubscription {
            trial_ends_at: Some(Utc::now() - Duration::days(1)),
            ..new("expired", "sub_2", "price_2")
        },
        1,
    )
    .await;
    let user = user();

    let checks = Cashier::scope(cashier, async {
        [
            user.on_trial("default").await.unwrap(),
            user.on_trial_for_price("default", "price_1").await.unwrap(),
            !user.on_trial_for_price("default", "price_2").await.unwrap(),
            !user.has_expired_trial("default").await.unwrap(),
            user.has_expired_trial("expired").await.unwrap(),
            user.has_expired_trial_for_price("expired", "price_2")
                .await
                .unwrap(),
            !user
                .has_expired_trial_for_price("expired", "price_1")
                .await
                .unwrap(),
            user.trial_ends_at_for("default").await.unwrap() == Some(trial_end),
        ]
    })
    .await;

    assert_eq!(checks, [true; 8]);
}

#[tokio::test]
async fn incomplete_payment_is_read_from_the_subscription() {
    let (store, cashier) = setup();
    insert(
        &store,
        NewSubscription {
            stripe_status: SubscriptionStatus::PastDue,
            ..new("default", "sub_1", "price_1")
        },
        1,
    )
    .await;
    let user = user();

    let (default, missing) = Cashier::scope(cashier, async {
        (
            user.has_incomplete_payment("default").await.unwrap(),
            user.has_incomplete_payment("other").await.unwrap(),
        )
    })
    .await;

    assert!(default);
    assert!(!missing);
}
