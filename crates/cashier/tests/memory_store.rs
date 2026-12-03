//! Runs the `Store` conformance suite against `MemoryStore`, and checks that
//! the suite rejects stores that break a rule.

use cashier::{
    store::{BillableId, BillableRecord, MemoryStore, Store, StoreError},
    testing::store_conformance,
};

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
