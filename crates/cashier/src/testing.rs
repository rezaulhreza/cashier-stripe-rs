//! Helpers for testing code that uses Cashier.
//!
//! [`store_conformance`] checks a [`Store`] implementation.
//!
//! Available with the `test-support` feature.
// The suite reports a broken rule by panicking, as an assertion does.
#![allow(clippy::panic)]

use crate::store::{BillableId, BillableRecord, Store, StoreError};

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
        panic!("store did not find a billable by the Stripe customer ID that was just set");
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
