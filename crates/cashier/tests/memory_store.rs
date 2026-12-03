//! Runs the `Store` conformance suite against `MemoryStore`, and checks that
//! the suite rejects stores that break a rule.

use cashier::{
    store::{
        BillableId, BillableRecord, MemoryStore, NewSubscription, NewSubscriptionItem, Store,
        StoreError, SubscriptionItemRecord, SubscriptionQuery, SubscriptionRecord,
    },
    testing::store_conformance,
};
use chrono::{DateTime, Utc};

#[tokio::test]
async fn memory_store_passes_conformance() {
    let store = MemoryStore::default();
    let s = store.clone();
    store_conformance(&store, async |id| s.insert_billable(id.clone())).await;
}

/// A `MemoryStore` with one deliberate fault.
#[derive(Debug)]
enum Fault {
    FindsUnknownStripeId,
    IgnoresClear,
    /// Setting the second billable also overwrites the first, as an `UPDATE`
    /// without a `WHERE` clause would.
    OverwritesFirstBillable,
    AcceptsUnknownBillable,
    WrongNotFoundId,
    /// The active scope keeps `past_due` subscriptions even when the query
    /// deactivates them.
    ActiveKeepsPastDue,
    /// Updating a subscription leaves `updated_at` as it was.
    KeepsUpdatedAt,
}

#[derive(Debug)]
struct FaultyStore {
    inner: MemoryStore,
    fault: Fault,
}

#[async_trait::async_trait]
impl Store for FaultyStore {
    async fn find_billable_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<BillableRecord>, StoreError> {
        if matches!(self.fault, Fault::FindsUnknownStripeId) && stripe_id == "cus_missing" {
            return Ok(Some(BillableRecord {
                id: BillableId::Int(1),
                stripe_id: Some(stripe_id.to_owned()),
                pm_type: None,
                pm_last_four: None,
                trial_ends_at: None,
            }));
        }
        self.inner.find_billable_by_stripe_id(stripe_id).await
    }

    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), StoreError> {
        match self.fault {
            Fault::IgnoresClear if stripe_id.is_none() => Ok(()),
            Fault::OverwritesFirstBillable if *id == BillableId::Int(2) => {
                self.inner
                    .set_billable_stripe_id(&BillableId::Int(1), stripe_id)
                    .await?;
                self.inner.set_billable_stripe_id(id, stripe_id).await
            }
            Fault::AcceptsUnknownBillable if *id == BillableId::Int(99) => Ok(()),
            Fault::WrongNotFoundId if *id == BillableId::Int(99) => {
                Err(StoreError::BillableNotFound(BillableId::Int(0)))
            }
            _ => self.inner.set_billable_stripe_id(id, stripe_id).await,
        }
    }

    async fn find_billable(&self, id: &BillableId) -> Result<Option<BillableRecord>, StoreError> {
        self.inner.find_billable(id).await
    }

    async fn set_billable_payment_method(
        &self,
        id: &BillableId,
        pm_type: Option<&str>,
        pm_last_four: Option<&str>,
    ) -> Result<(), StoreError> {
        self.inner
            .set_billable_payment_method(id, pm_type, pm_last_four)
            .await
    }

    async fn set_billable_trial_ends_at(
        &self,
        id: &BillableId,
        trial_ends_at: Option<DateTime<Utc>>,
    ) -> Result<(), StoreError> {
        self.inner
            .set_billable_trial_ends_at(id, trial_ends_at)
            .await
    }

    async fn insert_subscription(
        &self,
        subscription: &NewSubscription,
    ) -> Result<SubscriptionRecord, StoreError> {
        self.inner.insert_subscription(subscription).await
    }

    async fn update_subscription(
        &self,
        subscription: &SubscriptionRecord,
    ) -> Result<(), StoreError> {
        if matches!(self.fault, Fault::KeepsUpdatedAt)
            && let Some(stored) = self
                .inner
                .find_subscription_by_stripe_id(&subscription.stripe_id)
                .await?
        {
            let mut kept = subscription.clone();
            kept.updated_at = stored.updated_at;
            return self.inner.update_subscription(&kept).await;
        }
        self.inner.update_subscription(subscription).await
    }

    async fn find_subscription_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<SubscriptionRecord>, StoreError> {
        self.inner.find_subscription_by_stripe_id(stripe_id).await
    }

    async fn subscriptions(
        &self,
        query: &SubscriptionQuery,
    ) -> Result<Vec<SubscriptionRecord>, StoreError> {
        if matches!(self.fault, Fault::ActiveKeepsPastDue) {
            let query = query.clone().deactivate_past_due(false);
            return self.inner.subscriptions(&query).await;
        }
        self.inner.subscriptions(query).await
    }

    async fn upsert_subscription_item(
        &self,
        subscription_id: i64,
        item: &NewSubscriptionItem,
    ) -> Result<SubscriptionItemRecord, StoreError> {
        self.inner
            .upsert_subscription_item(subscription_id, item)
            .await
    }

    async fn update_subscription_item(
        &self,
        item: &SubscriptionItemRecord,
    ) -> Result<(), StoreError> {
        self.inner.update_subscription_item(item).await
    }

    async fn delete_subscription_items(
        &self,
        subscription_id: i64,
        keep_stripe_ids: &[&str],
    ) -> Result<(), StoreError> {
        self.inner
            .delete_subscription_items(subscription_id, keep_stripe_ids)
            .await
    }

    async fn delete_subscription(&self, id: i64) -> Result<(), StoreError> {
        self.inner.delete_subscription(id).await
    }
}

async fn run_with_fault(fault: Fault) {
    let inner = MemoryStore::default();
    let handle = inner.clone();
    let store = FaultyStore { inner, fault };
    store_conformance(&store, async |id| handle.insert_billable(id.clone())).await;
}

#[tokio::test]
#[should_panic(expected = "unknown Stripe customer ID")]
async fn conformance_rejects_a_store_that_finds_an_unknown_stripe_id() {
    run_with_fault(Fault::FindsUnknownStripeId).await;
}

#[tokio::test]
#[should_panic(expected = "was cleared")]
async fn conformance_rejects_a_store_that_ignores_clearing_the_stripe_id() {
    run_with_fault(Fault::IgnoresClear).await;
}

#[tokio::test]
#[should_panic(expected = "after setting the Stripe customer ID of another billable")]
async fn conformance_rejects_a_store_that_overwrites_other_billables() {
    run_with_fault(Fault::OverwritesFirstBillable).await;
}

#[tokio::test]
#[should_panic(expected = "unknown billable")]
async fn conformance_rejects_a_store_that_accepts_an_unknown_billable() {
    run_with_fault(Fault::AcceptsUnknownBillable).await;
}

#[tokio::test]
#[should_panic(expected = "unknown billable")]
async fn conformance_rejects_a_not_found_error_with_the_wrong_id() {
    run_with_fault(Fault::WrongNotFoundId).await;
}

#[tokio::test]
#[should_panic(expected = "wrong subscriptions for scopes [Active]")]
async fn conformance_rejects_a_store_whose_active_scope_keeps_past_due() {
    run_with_fault(Fault::ActiveKeepsPastDue).await;
}

#[tokio::test]
#[should_panic(expected = "did not write every column of an updated subscription")]
async fn conformance_rejects_a_store_that_keeps_updated_at() {
    run_with_fault(Fault::KeepsUpdatedAt).await;
}
