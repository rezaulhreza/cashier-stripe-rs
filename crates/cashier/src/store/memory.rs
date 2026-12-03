//! An in-process [`Store`].

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::{BillableId, BillableRecord, Store, StoreError};

/// A [`Store`] that keeps billables in process memory.
///
/// Use it in tests and prototypes. It holds no data between runs. Clones
/// share the same billables, so a test can keep one handle and give another
/// to Cashier.
///
/// # Example
///
/// ```no_run
/// use cashier::store::MemoryStore;
///
/// let store = MemoryStore::default();
/// store.insert_billable(1);
/// store.insert_billable("01HX");
/// ```
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    billables: Arc<Mutex<HashMap<BillableId, BillableRecord>>>,
}

impl MemoryStore {
    /// Adds a billable that has no Stripe customer ID.
    ///
    /// A billable that already has the key stays unchanged.
    pub fn insert_billable(&self, id: impl Into<BillableId>) {
        let id = id.into();
        // Every write leaves the map consistent, so the data behind a
        // poisoned lock is still valid.
        let mut billables = self
            .billables
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        billables.entry(id.clone()).or_insert(BillableRecord {
            id,
            stripe_id: None,
            pm_type: None,
            pm_last_four: None,
            trial_ends_at: None,
        });
    }

    fn lock(&self) -> Result<MutexGuard<'_, HashMap<BillableId, BillableRecord>>, StoreError> {
        self.billables
            .lock()
            .map_err(|_| StoreError::Backend("memory store lock is poisoned".into()))
    }
}

#[async_trait::async_trait]
impl Store for MemoryStore {
    async fn find_billable_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<BillableRecord>, StoreError> {
        let billables = self.lock()?;
        Ok(billables
            .values()
            .find(|record| record.stripe_id.as_deref() == Some(stripe_id))
            .cloned())
    }

    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut billables = self.lock()?;
        let record = billables
            .get_mut(id)
            .ok_or_else(|| StoreError::BillableNotFound(id.clone()))?;
        record.stripe_id = stripe_id.map(str::to_owned);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)] // Tests may unwrap and panic.
mod tests {
    use super::*;

    async fn billable_id_for(store: &MemoryStore, stripe_id: &str) -> Option<BillableId> {
        store
            .find_billable_by_stripe_id(stripe_id)
            .await
            .unwrap()
            .map(|record| record.id)
    }

    #[tokio::test]
    async fn clones_share_the_same_billables() {
        let store = MemoryStore::default();
        let handle = store.clone();
        handle.insert_billable(7);

        store
            .set_billable_stripe_id(&BillableId::Int(7), Some("cus_7"))
            .await
            .unwrap();

        assert_eq!(
            billable_id_for(&handle, "cus_7").await,
            Some(BillableId::Int(7))
        );
    }

    #[tokio::test]
    async fn insert_keeps_an_existing_billable() {
        let store = MemoryStore::default();
        store.insert_billable(1);
        store
            .set_billable_stripe_id(&BillableId::Int(1), Some("cus_1"))
            .await
            .unwrap();

        store.insert_billable(1);

        assert_eq!(
            billable_id_for(&store, "cus_1").await,
            Some(BillableId::Int(1))
        );
    }

    #[tokio::test]
    async fn poisoned_lock_returns_a_backend_error() {
        let store = MemoryStore::default();
        let poisoner = store.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.billables.lock();
            panic!("poison the lock");
        })
        .join();

        let found = store.find_billable_by_stripe_id("cus_1").await;
        let set = store
            .set_billable_stripe_id(&BillableId::Int(1), Some("cus_1"))
            .await;

        assert!(matches!(found, Err(StoreError::Backend(_))));
        assert!(matches!(set, Err(StoreError::Backend(_))));
    }
}
