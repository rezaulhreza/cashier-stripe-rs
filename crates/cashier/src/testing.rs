//! Helpers for testing code that uses Cashier.
//!
//! [`store_conformance`] checks a [`Store`] implementation. [`fake_cashier`]
//! creates a [`Cashier`] that talks to a mock Stripe server.
//! [`sign_webhook`] signs a webhook body for a test request.
//!
//! Available with the `test-support` feature.
// The suite reports a broken rule by panicking, as an assertion does.
#![allow(clippy::panic)]

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::{DateTime, Duration, TimeZone, Utc};
use hmac::Mac;
use stripe_shared::SubscriptionStatus;

use crate::store::{
    BillableId, BillableRecord, NewSubscription, NewSubscriptionItem, Store, StoreError,
    SubscriptionItemRecord, SubscriptionQuery, SubscriptionRecord, SubscriptionScope,
};
use crate::{Cashier, CashierConfig};

/// Creates a [`Cashier`] that sends Stripe requests to `api_base`, for example
/// a mock server.
///
/// The secret key is `sk_test_123`. The instance is not the global one: pass
/// it to [`Cashier::scope`] or hand it to the code under test.
///
/// # Panics
///
/// Panics when `api_base` is not a valid URL.
///
/// ```no_run
/// use cashier::{store::MemoryStore, testing::fake_cashier};
///
/// let cashier = fake_cashier("http://127.0.0.1:12111", MemoryStore::default());
/// assert_eq!(cashier.config().secret(), "sk_test_123");
/// ```
#[must_use]
#[allow(
    clippy::expect_used,
    reason = "a test helper fails loudly on a bad URL"
)]
pub fn fake_cashier(api_base: &str, store: impl Store) -> Arc<Cashier> {
    let config = CashierConfig::builder("sk_test_123")
        .api_base(api_base)
        .build();
    Arc::new(Cashier::new(config, store).expect("api_base must be a valid URL"))
}

/// Returns a `Stripe-Signature` header value that signs `payload` with
/// `secret` at `timestamp`, in Unix seconds.
///
/// Use it to send a test request to a webhook route. Pass the current time,
/// or a time inside the configured tolerance.
///
/// ```
/// use cashier::testing::sign_webhook;
///
/// let body = br#"{"type":"customer.updated"}"#;
/// let header = sign_webhook(body, "whsec_test", chrono::Utc::now().timestamp());
/// assert!(header.starts_with("t="));
/// ```
#[must_use]
pub fn sign_webhook(payload: &[u8], secret: &str, timestamp: i64) -> String {
    let signature = crate::webhook::signer(secret, timestamp, payload)
        .map(|mac| hex::encode(mac.finalize().into_bytes()))
        .unwrap_or_default();
    format!("t={timestamp},v1={signature}")
}

/// Checks that a [`Store`] follows the rules Cashier relies on.
///
/// The suite calls `insert_billable` for the integer keys `Int(1)` and
/// `Int(2)`. The callback must add a billable with that key and no Stripe
/// customer ID. The store must be empty before the call. A store that accepts
/// only UUID or string billable keys cannot run the suite.
///
/// The suite checks these rules, in this order:
///
/// 1. Finding an unknown Stripe customer ID returns `Ok(None)`.
/// 2. After setting a Stripe customer ID on a billable, finding that ID
///    returns the billable, with every other column still `None`.
/// 3. Setting the Stripe customer ID of a second billable leaves the first
///    billable's ID in place, and finding the second ID returns the second
///    billable.
/// 4. Clearing a Stripe customer ID with `None` makes the ID unknown again
///    and leaves other billables unchanged.
/// 5. Setting a Stripe customer ID on an unknown billable returns
///    `StoreError::BillableNotFound` with that billable's key.
/// 6. Finding a billable by key returns every column, and an unknown key
///    returns `Ok(None)`.
/// 7. The payment method columns and the generic trial end round-trip, a
///    second write replaces the first, and `None` clears them. Writing them
///    on an unknown billable returns `StoreError::BillableNotFound`.
/// 8. Inserting a subscription returns it with new primary keys, its items in
///    the order given, and equal `created_at` and `updated_at` times. Finding
///    it by Stripe ID returns the same record, and an unknown Stripe ID
///    returns `Ok(None)`.
/// 9. Inserting a subscription whose Stripe ID, or the Stripe ID of one of
///    its items, exists returns `StoreError::DuplicateStripeId` and stores no
///    row of it.
/// 10. Updating a subscription writes every column as given, `updated_at`
///     included, and leaves its items alone. Updating an unknown subscription
///     returns `StoreError::SubscriptionNotFound`.
/// 11. Upserting an item with a Stripe ID that the subscription has updates
///     that item and keeps its primary key. A new Stripe ID adds an item.
///     Items come back in the order they were created. Upserting on an
///     unknown subscription returns `StoreError::SubscriptionNotFound`.
/// 12. Updating an item writes every column as given. Updating an unknown
///     item returns `StoreError::SubscriptionItemNotFound`.
/// 13. Deleting items keeps the listed Stripe IDs, an empty list deletes every
///     item of the subscription, and items of other subscriptions stay.
/// 14. Listing subscriptions filters by billable and type, and orders them by
///     `created_at` descending, rows without `created_at` last, then by `id`
///     descending.
/// 15. For a fixed time, every scope returns exactly the subscriptions for
///     which [`SubscriptionScope::matches`] is true, over every status, a
///     trial and an end date each absent, past, now or future, and both
///     settings of the two deactivate flags. Two scopes together return the
///     subscriptions in both.
/// 16. Deleting a subscription removes it and its items, so its Stripe IDs
///     can be inserted again, and leaves other subscriptions alone. Deleting
///     an unknown subscription succeeds and changes nothing.
///
/// The suite uses times with whole seconds, which a `timestamp(0)` column
/// holds without loss.
///
/// # Panics
///
/// Panics on the first broken rule. The message names the rule.
///
/// # Example
///
/// ```no_run
/// use cashier::{store::MemoryStore, testing::store_conformance};
///
/// # async fn run() {
/// let store = MemoryStore::default();
/// let handle = store.clone();
/// store_conformance(&store, async |id| handle.insert_billable(id.clone())).await;
/// # }
/// ```
pub async fn store_conformance<S: Store>(store: &S, insert_billable: impl AsyncFn(&BillableId)) {
    let first = BillableId::Int(1);
    let second = BillableId::Int(2);
    insert_billable(&first).await;
    insert_billable(&second).await;

    let missing = find(store, "cus_missing").await;
    assert!(
        missing.is_none(),
        "store returned a billable for an unknown Stripe customer ID: {missing:?}"
    );

    set(store, &first, Some("cus_1")).await;
    let Some(record) = find(store, "cus_1").await else {
        panic!("store did not find a billable by the Stripe customer ID that was set before");
    };
    assert!(
        record.id == first,
        "store returned the billable with ID {} for a Stripe customer ID that was set on the billable with ID {first}",
        record.id
    );
    let expected = BillableRecord {
        id: first.clone(),
        stripe_id: Some("cus_1".to_owned()),
        pm_type: None,
        pm_last_four: None,
        trial_ends_at: None,
    };
    assert!(
        record == expected,
        "store changed more than the Stripe customer ID of the billable: expected {expected:?}, got {record:?}"
    );

    set(store, &second, Some("cus_2")).await;
    assert_finds(
        store,
        "cus_1",
        &first,
        "after setting the Stripe customer ID of another billable",
    )
    .await;
    assert_finds(
        store,
        "cus_2",
        &second,
        "after setting the Stripe customer ID of another billable",
    )
    .await;

    set(store, &first, None).await;
    let cleared = find(store, "cus_1").await;
    assert!(
        cleared.is_none(),
        "store still found a billable by a Stripe customer ID that was cleared: {cleared:?}"
    );
    assert_finds(
        store,
        "cus_2",
        &second,
        "after clearing the Stripe customer ID of another billable",
    )
    .await;

    let unknown = BillableId::Int(99);
    match store.set_billable_stripe_id(&unknown, Some("cus_x")).await {
        Err(StoreError::BillableNotFound(id)) if id == unknown => {}
        other => panic!(
            "store did not return BillableNotFound with the missing ID when setting a Stripe customer ID on an unknown billable: got {other:?}"
        ),
    }

    billable_columns(store, &first, &second, &unknown).await;
    let subscription = inserted_subscriptions(store, &first).await;
    updated_subscriptions(store, subscription).await;
    upserted_items(store).await;
    listing_order(store, &first).await;
    scopes(store, &second).await;
    deleted_subscription(store, &first).await;
}

/// A fixed instant with whole seconds, `days` after 15 June 2026 12:00 UTC.
fn at(days: i64) -> DateTime<Utc> {
    let base = Utc
        .with_ymd_and_hms(2026, 6, 15, 12, 0, 0)
        .earliest()
        .unwrap_or_default();
    base + Duration::days(days)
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

fn new_subscription(
    billable: &BillableId,
    type_: &str,
    stripe_id: &str,
    items: Vec<NewSubscriptionItem>,
) -> NewSubscription {
    NewSubscription {
        billable_id: billable.clone(),
        type_: type_.to_owned(),
        stripe_id: stripe_id.to_owned(),
        stripe_status: SubscriptionStatus::Active,
        stripe_price: None,
        quantity: None,
        trial_ends_at: None,
        ends_at: None,
        items,
    }
}

/// Unwraps a store result, or panics with the rule and the error.
fn ok<T>(result: Result<T, StoreError>, doing: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("store failed to {doing}: {error}"),
    }
}

/// Rules 6 and 7.
async fn billable_columns<S: Store>(
    store: &S,
    first: &BillableId,
    second: &BillableId,
    unknown: &BillableId,
) {
    let found = ok(store.find_billable(second).await, "find a billable by key");
    let expected = BillableRecord {
        id: second.clone(),
        stripe_id: Some("cus_2".to_owned()),
        pm_type: None,
        pm_last_four: None,
        trial_ends_at: None,
    };
    assert!(
        found.as_ref() == Some(&expected),
        "store did not return every column of the billable found by key: expected {expected:?}, got {found:?}"
    );
    let missing = ok(store.find_billable(unknown).await, "find a billable by key");
    assert!(
        missing.is_none(),
        "store returned a billable for an unknown key: {missing:?}"
    );

    ok(
        store
            .set_billable_payment_method(first, Some("mastercard"), Some("4444"))
            .await,
        "set the payment method columns",
    );
    ok(
        store
            .set_billable_payment_method(first, Some("visa"), Some("4242"))
            .await,
        "set the payment method columns",
    );
    ok(
        store.set_billable_trial_ends_at(first, Some(at(3))).await,
        "set the generic trial end",
    );
    let found = ok(store.find_billable(first).await, "find a billable by key");
    let expected = BillableRecord {
        id: first.clone(),
        stripe_id: None,
        pm_type: Some("visa".to_owned()),
        pm_last_four: Some("4242".to_owned()),
        trial_ends_at: Some(at(3)),
    };
    assert!(
        found.as_ref() == Some(&expected),
        "store did not round-trip the payment method columns and the generic trial end: expected {expected:?}, got {found:?}"
    );

    ok(
        store.set_billable_payment_method(first, None, None).await,
        "clear the payment method columns",
    );
    ok(
        store.set_billable_trial_ends_at(first, None).await,
        "clear the generic trial end",
    );
    let found = ok(store.find_billable(first).await, "find a billable by key");
    assert!(
        found.as_ref().is_some_and(|record| record.pm_type.is_none()
            && record.pm_last_four.is_none()
            && record.trial_ends_at.is_none()),
        "store did not clear the payment method columns and the generic trial end: {found:?}"
    );

    let payment_method = store
        .set_billable_payment_method(unknown, Some("visa"), Some("4242"))
        .await;
    let trial = store.set_billable_trial_ends_at(unknown, Some(at(3))).await;
    for (what, result) in [("payment method", payment_method), ("trial end", trial)] {
        assert!(
            matches!(&result, Err(StoreError::BillableNotFound(id)) if id == unknown),
            "store did not return BillableNotFound when setting the {what} of an unknown billable: got {result:?}"
        );
    }
}

/// Rules 8 and 9. Returns the inserted subscription.
async fn inserted_subscriptions<S: Store>(store: &S, first: &BillableId) -> SubscriptionRecord {
    let mut new = new_subscription(
        first,
        "default",
        "sub_1",
        vec![
            new_item("si_1", "price_1", Some(2)),
            NewSubscriptionItem {
                meter_id: Some("mtr_1".to_owned()),
                meter_event_name: Some("api_requests".to_owned()),
                ..new_item("si_2", "price_2", None)
            },
        ],
    );
    new.stripe_status = SubscriptionStatus::Trialing;
    new.trial_ends_at = Some(at(14));
    let inserted = ok(
        store.insert_subscription(&new).await,
        "insert a subscription",
    );

    let items_match = inserted.items.len() == 2
        && inserted.items.iter().zip(&new.items).all(|(item, given)| {
            item.subscription_id == inserted.id
                && item.stripe_id == given.stripe_id
                && item.stripe_price == given.stripe_price
                && item.meter_id == given.meter_id
                && item.quantity == given.quantity
                && item.meter_event_name == given.meter_event_name
                && item.created_at.is_some()
        })
        && inserted.items[0].id != inserted.items[1].id;
    assert!(
        items_match,
        "store did not return the inserted items with new keys in the order given: {inserted:?}"
    );
    assert!(
        inserted.stripe_id == "sub_1"
            && inserted.billable_id == *first
            && inserted.type_ == "default"
            && inserted.stripe_status == SubscriptionStatus::Trialing
            && inserted.trial_ends_at == Some(at(14))
            && inserted.ends_at.is_none()
            && inserted.created_at.is_some()
            && inserted.created_at == inserted.updated_at,
        "store did not return the inserted subscription as given, with equal creation and update times: {inserted:?}"
    );

    let found = ok(
        store.find_subscription_by_stripe_id("sub_1").await,
        "find a subscription by Stripe ID",
    );
    assert!(
        found.as_ref() == Some(&inserted),
        "store did not find the inserted subscription by its Stripe ID: expected {inserted:?}, got {found:?}"
    );
    let missing = ok(
        store.find_subscription_by_stripe_id("sub_missing").await,
        "find a subscription by Stripe ID",
    );
    assert!(
        missing.is_none(),
        "store returned a subscription for an unknown Stripe ID: {missing:?}"
    );

    let duplicate = store
        .insert_subscription(&new_subscription(first, "other", "sub_1", Vec::new()))
        .await;
    assert!(
        matches!(&duplicate, Err(StoreError::DuplicateStripeId(id)) if id == "sub_1"),
        "store did not return DuplicateStripeId for a subscription with an existing Stripe ID: got {duplicate:?}"
    );
    let duplicate_item = store
        .insert_subscription(&new_subscription(
            first,
            "other",
            "sub_dup",
            vec![
                new_item("si_new", "price_1", Some(1)),
                new_item("si_1", "price_1", Some(1)),
            ],
        ))
        .await;
    assert!(
        matches!(&duplicate_item, Err(StoreError::DuplicateStripeId(id)) if id == "si_1"),
        "store did not return DuplicateStripeId for an item with an existing Stripe ID: got {duplicate_item:?}"
    );
    let partial = ok(
        store.find_subscription_by_stripe_id("sub_dup").await,
        "find a subscription by Stripe ID",
    );
    assert!(
        partial.is_none(),
        "store kept a subscription whose item insert failed: {partial:?}"
    );
    inserted
}

/// Rule 10.
async fn updated_subscriptions<S: Store>(store: &S, inserted: SubscriptionRecord) {
    let updated = SubscriptionRecord {
        type_: "renamed".to_owned(),
        stripe_status: SubscriptionStatus::PastDue,
        stripe_price: Some("price_1".to_owned()),
        quantity: Some(7),
        trial_ends_at: None,
        ends_at: Some(at(30)),
        created_at: Some(at(-10)),
        updated_at: Some(at(1)),
        ..inserted.clone()
    };
    ok(
        store.update_subscription(&updated).await,
        "update a subscription",
    );
    let found = ok(
        store.find_subscription_by_stripe_id("sub_1").await,
        "find a subscription by Stripe ID",
    );
    assert!(
        found.as_ref() == Some(&updated),
        "store did not write every column of an updated subscription, or changed its items: expected {updated:?}, got {found:?}"
    );

    // Put the subscription back for the item rules.
    ok(
        store.update_subscription(&inserted).await,
        "update a subscription",
    );

    let unknown = SubscriptionRecord {
        id: inserted.id + 1000,
        stripe_id: "sub_unknown".to_owned(),
        ..inserted
    };
    let result = store.update_subscription(&unknown).await;
    assert!(
        matches!(&result, Err(StoreError::SubscriptionNotFound(id)) if *id == unknown.id),
        "store did not return SubscriptionNotFound when updating an unknown subscription: got {result:?}"
    );
}

async fn items_of<S: Store>(store: &S, stripe_id: &str) -> Vec<SubscriptionItemRecord> {
    match ok(
        store.find_subscription_by_stripe_id(stripe_id).await,
        "find a subscription by Stripe ID",
    ) {
        Some(subscription) => subscription.items,
        None => panic!("store lost the subscription with Stripe ID {stripe_id}"),
    }
}

/// Rules 11 and 12.
async fn upserted_items<S: Store>(store: &S) {
    let Some(subscription) = ok(
        store.find_subscription_by_stripe_id("sub_1").await,
        "find a subscription by Stripe ID",
    ) else {
        panic!("store lost the subscription with Stripe ID sub_1");
    };
    let before = subscription.items.clone();

    let changed = NewSubscriptionItem {
        stripe_product: "prod_2".to_owned(),
        ..new_item("si_1", "price_3", Some(5))
    };
    let upserted = ok(
        store
            .upsert_subscription_item(subscription.id, &changed)
            .await,
        "upsert a subscription item",
    );
    assert!(
        upserted.id == before[0].id
            && upserted.stripe_price == "price_3"
            && upserted.stripe_product == "prod_2"
            && upserted.quantity == Some(5),
        "store did not update the existing item with the same Stripe ID: before {:?}, got {upserted:?}",
        before[0]
    );
    let added = ok(
        store
            .upsert_subscription_item(subscription.id, &new_item("si_3", "price_4", Some(1)))
            .await,
        "upsert a subscription item",
    );
    let items = items_of(store, "sub_1").await;
    let stripe_ids: Vec<&str> = items.iter().map(|item| item.stripe_id.as_str()).collect();
    assert!(
        stripe_ids == ["si_1", "si_2", "si_3"] && items[2] == added && items[0] == upserted,
        "store did not add the new item after the others, or lost the update: {items:?}"
    );
    let result = store
        .upsert_subscription_item(subscription.id + 1000, &new_item("si_x", "price_1", None))
        .await;
    assert!(
        matches!(&result, Err(StoreError::SubscriptionNotFound(id)) if *id == subscription.id + 1000),
        "store did not return SubscriptionNotFound when upserting an item on an unknown subscription: got {result:?}"
    );

    let rewritten = SubscriptionItemRecord {
        stripe_product: "prod_9".to_owned(),
        stripe_price: "price_9".to_owned(),
        meter_id: Some("mtr_9".to_owned()),
        quantity: None,
        meter_event_name: Some("tokens".to_owned()),
        created_at: Some(at(-2)),
        updated_at: Some(at(2)),
        ..added
    };
    ok(
        store.update_subscription_item(&rewritten).await,
        "update a subscription item",
    );
    let items = items_of(store, "sub_1").await;
    assert!(
        items.get(2) == Some(&rewritten),
        "store did not write every column of an updated item: expected {rewritten:?}, got {items:?}"
    );
    let unknown = SubscriptionItemRecord {
        id: rewritten.id + 1000,
        stripe_id: "si_unknown".to_owned(),
        ..rewritten
    };
    let result = store.update_subscription_item(&unknown).await;
    assert!(
        matches!(&result, Err(StoreError::SubscriptionItemNotFound(id)) if *id == unknown.id),
        "store did not return SubscriptionItemNotFound when updating an unknown item: got {result:?}"
    );

    deleted_items(store, &subscription).await;
}

/// Rule 13.
async fn deleted_items<S: Store>(store: &S, subscription: &SubscriptionRecord) {
    let other = ok(
        store
            .insert_subscription(&new_subscription(
                &subscription.billable_id,
                "other",
                "sub_other",
                vec![new_item("si_other", "price_1", Some(1))],
            ))
            .await,
        "insert a subscription",
    );
    ok(
        store
            .delete_subscription_items(subscription.id, &["si_1", "si_3"])
            .await,
        "delete subscription items",
    );
    let kept: Vec<String> = items_of(store, "sub_1")
        .await
        .into_iter()
        .map(|item| item.stripe_id)
        .collect();
    assert!(
        kept == ["si_1", "si_3"],
        "store did not keep exactly the listed items: {kept:?}"
    );
    ok(
        store.delete_subscription_items(subscription.id, &[]).await,
        "delete subscription items",
    );
    let left = items_of(store, "sub_1").await;
    let untouched = items_of(store, "sub_other").await;
    assert!(
        left.is_empty() && untouched == other.items,
        "store did not delete every item for an empty list, or touched another subscription: left {left:?}, other {untouched:?}"
    );
}

/// Rule 16.
async fn deleted_subscription<S: Store>(store: &S, billable: &BillableId) {
    let new = new_subscription(
        billable,
        "deleted",
        "sub_deleted",
        vec![new_item("si_deleted", "price_1", Some(1))],
    );
    let doomed = ok(
        store.insert_subscription(&new).await,
        "insert a subscription",
    );
    let before = ok(
        store
            .subscriptions(&SubscriptionQuery::new().billable(billable.clone()))
            .await,
        "list subscriptions",
    )
    .len();
    ok(
        store.delete_subscription(doomed.id).await,
        "delete a subscription",
    );
    let found = ok(
        store.find_subscription_by_stripe_id("sub_deleted").await,
        "find a subscription by Stripe ID",
    );
    assert!(
        found.is_none(),
        "store still found a deleted subscription: {found:?}"
    );
    let after = ok(
        store
            .subscriptions(&SubscriptionQuery::new().billable(billable.clone()))
            .await,
        "list subscriptions",
    )
    .len();
    assert!(
        after + 1 == before,
        "store deleted more than one subscription: {before} before, {after} after"
    );
    ok(
        store.delete_subscription(doomed.id).await,
        "delete an unknown subscription",
    );
    let again = store.insert_subscription(&new).await;
    assert!(
        again.is_ok(),
        "store kept the items of a deleted subscription, so their Stripe IDs cannot be inserted again: {again:?}"
    );
}

/// Rule 14.
async fn listing_order<S: Store>(store: &S, first: &BillableId) {
    let mut expected = Vec::new();
    for (stripe_id, created_at) in [
        ("sub_list_old", Some(at(-5))),
        ("sub_list_none", None),
        ("sub_list_new", Some(at(-1))),
        ("sub_list_tie", Some(at(-1))),
    ] {
        let inserted = ok(
            store
                .insert_subscription(&new_subscription(first, "listed", stripe_id, Vec::new()))
                .await,
            "insert a subscription",
        );
        let dated = SubscriptionRecord {
            created_at,
            ..inserted
        };
        ok(
            store.update_subscription(&dated).await,
            "update a subscription",
        );
        expected.push(dated);
    }
    // Newest first, ties by the larger key, rows without a time last.
    let order = [3, 2, 0, 1];
    let expected: Vec<&str> = order
        .iter()
        .map(|&i| expected[i].stripe_id.as_str())
        .collect();

    let listed = ok(
        store
            .subscriptions(
                &SubscriptionQuery::new()
                    .billable(first.clone())
                    .type_("listed"),
            )
            .await,
        "list subscriptions",
    );
    let listed: Vec<&str> = listed.iter().map(|s| s.stripe_id.as_str()).collect();
    assert!(
        listed == expected,
        "store did not list the subscriptions of one type newest first: expected {expected:?}, got {listed:?}"
    );

    let all = ok(
        store
            .subscriptions(&SubscriptionQuery::new().billable(first.clone()))
            .await,
        "list subscriptions",
    );
    assert!(
        all.iter().all(|s| s.billable_id == *first)
            && all.iter().any(|s| s.type_ == "default")
            && all.len() == 6,
        "store did not return every subscription of the billable and only those: {all:?}"
    );
}

/// Rule 15.
async fn scopes<S: Store>(store: &S, owner: &BillableId) {
    let now = at(0);
    let times = [
        None,
        Some(now - Duration::days(1)),
        Some(now),
        Some(now + Duration::days(1)),
    ];
    let statuses = [
        SubscriptionStatus::Active,
        SubscriptionStatus::Canceled,
        SubscriptionStatus::Incomplete,
        SubscriptionStatus::IncompleteExpired,
        SubscriptionStatus::PastDue,
        SubscriptionStatus::Paused,
        SubscriptionStatus::Trialing,
        SubscriptionStatus::Unpaid,
    ];
    let mut records = Vec::new();
    for status in &statuses {
        for (t, trial) in times.iter().enumerate() {
            for (e, ends) in times.iter().enumerate() {
                let stripe_id = format!("sub_scope_{status}_{t}_{e}");
                let new = NewSubscription {
                    stripe_status: status.clone(),
                    trial_ends_at: *trial,
                    ends_at: *ends,
                    ..new_subscription(owner, "scopes", &stripe_id, Vec::new())
                };
                records.push(ok(
                    store.insert_subscription(&new).await,
                    "insert a subscription",
                ));
            }
        }
    }

    for (past_due, incomplete) in [(true, true), (false, true), (true, false), (false, false)] {
        let base = SubscriptionQuery::new()
            .billable(owner.clone())
            .type_("scopes")
            .now(now)
            .deactivate_past_due(past_due)
            .deactivate_incomplete(incomplete);
        let mut combinations: Vec<Vec<SubscriptionScope>> = SubscriptionScope::ALL
            .iter()
            .map(|scope| vec![*scope])
            .collect();
        combinations.push(vec![SubscriptionScope::Active, SubscriptionScope::OnTrial]);
        for scopes in combinations {
            let mut query = base.clone();
            query.scopes.clone_from(&scopes);
            let expected: BTreeSet<&str> = records
                .iter()
                .filter(|record| query.matches(record))
                .map(|record| record.stripe_id.as_str())
                .collect();
            let found = ok(store.subscriptions(&query).await, "list subscriptions");
            let found: BTreeSet<&str> = found.iter().map(|s| s.stripe_id.as_str()).collect();
            assert!(
                found == expected,
                "store selected the wrong subscriptions for scopes {scopes:?} with deactivate_past_due {past_due} and deactivate_incomplete {incomplete}: missing {:?}, extra {:?}",
                expected.difference(&found).collect::<Vec<_>>(),
                found.difference(&expected).collect::<Vec<_>>()
            );
        }
    }
}

async fn find<S: Store>(store: &S, stripe_id: &str) -> Option<BillableRecord> {
    match store.find_billable_by_stripe_id(stripe_id).await {
        Ok(record) => record,
        Err(error) => {
            panic!("store failed to find a billable by Stripe customer ID {stripe_id}: {error}")
        }
    }
}

async fn assert_finds<S: Store>(store: &S, stripe_id: &str, expected: &BillableId, when: &str) {
    let found = find(store, stripe_id).await.map(|record| record.id);
    assert!(
        found.as_ref() == Some(expected),
        "store did not find the billable with ID {expected} by Stripe customer ID {stripe_id} {when}: found {found:?}"
    );
}

async fn set<S: Store>(store: &S, id: &BillableId, stripe_id: Option<&str>) {
    if let Err(error) = store.set_billable_stripe_id(id, stripe_id).await {
        panic!("store failed to set the Stripe customer ID of the billable with ID {id}: {error}");
    }
}
