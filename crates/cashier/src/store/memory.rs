//! An in-process [`Store`].

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use chrono::{DateTime, SubsecRound, Utc};

use super::{
    BillableId, BillableRecord, NewSubscription, NewSubscriptionItem, Store, StoreError,
    SubscriptionItemRecord, SubscriptionQuery, SubscriptionRecord,
};

/// A [`Store`] that keeps billables and subscriptions in process memory.
///
/// Use it in tests and prototypes. It holds no data between runs. Clones
/// share the same data, so a test can keep one handle and give another to
/// Cashier.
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
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    billables: HashMap<BillableId, BillableRecord>,
    /// Subscriptions in insertion order, each with its items.
    subscriptions: Vec<SubscriptionRecord>,
    last_subscription_id: i64,
    last_item_id: i64,
}

impl State {
    fn billable_mut(&mut self, id: &BillableId) -> Result<&mut BillableRecord, StoreError> {
        self.billables
            .get_mut(id)
            .ok_or_else(|| StoreError::BillableNotFound(id.clone()))
    }

    fn subscription_mut(&mut self, id: i64) -> Result<&mut SubscriptionRecord, StoreError> {
        self.subscriptions
            .iter_mut()
            .find(|subscription| subscription.id == id)
            .ok_or(StoreError::SubscriptionNotFound(id))
    }

    fn items(&self) -> impl Iterator<Item = &SubscriptionItemRecord> {
        self.subscriptions
            .iter()
            .flat_map(|subscription| &subscription.items)
    }
}

/// The current time with whole seconds, as a `timestamp(0)` column holds it.
fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(0)
}

impl MemoryStore {
    /// Adds a billable that has no Stripe customer ID.
    ///
    /// A billable that already has the key stays unchanged.
    pub fn insert_billable(&self, id: impl Into<BillableId>) {
        let id = id.into();
        // Every write leaves the data consistent, so the data behind a
        // poisoned lock is still valid.
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.billables.entry(id.clone()).or_insert(BillableRecord {
            id,
            stripe_id: None,
            pm_type: None,
            pm_last_four: None,
            trial_ends_at: None,
        });
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, StoreError> {
        self.state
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
        let state = self.lock()?;
        Ok(state
            .billables
            .values()
            .find(|record| record.stripe_id.as_deref() == Some(stripe_id))
            .cloned())
    }

    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        state.billable_mut(id)?.stripe_id = stripe_id.map(str::to_owned);
        Ok(())
    }

    async fn find_billable(&self, id: &BillableId) -> Result<Option<BillableRecord>, StoreError> {
        Ok(self.lock()?.billables.get(id).cloned())
    }

    async fn set_billable_payment_method(
        &self,
        id: &BillableId,
        pm_type: Option<&str>,
        pm_last_four: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        let record = state.billable_mut(id)?;
        record.pm_type = pm_type.map(str::to_owned);
        record.pm_last_four = pm_last_four.map(str::to_owned);
        Ok(())
    }

    async fn set_billable_trial_ends_at(
        &self,
        id: &BillableId,
        trial_ends_at: Option<DateTime<Utc>>,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        state.billable_mut(id)?.trial_ends_at = trial_ends_at;
        Ok(())
    }

    async fn insert_subscription(
        &self,
        subscription: &NewSubscription,
    ) -> Result<SubscriptionRecord, StoreError> {
        let mut state = self.lock()?;
        if state
            .subscriptions
            .iter()
            .any(|existing| existing.stripe_id == subscription.stripe_id)
        {
            return Err(StoreError::DuplicateStripeId(
                subscription.stripe_id.clone(),
            ));
        }
        for (index, item) in subscription.items.iter().enumerate() {
            let repeated = subscription.items[..index]
                .iter()
                .any(|earlier| earlier.stripe_id == item.stripe_id);
            if repeated
                || state
                    .items()
                    .any(|existing| existing.stripe_id == item.stripe_id)
            {
                return Err(StoreError::DuplicateStripeId(item.stripe_id.clone()));
            }
        }

        let now = now();
        state.last_subscription_id += 1;
        let id = state.last_subscription_id;
        let mut items = Vec::with_capacity(subscription.items.len());
        for item in &subscription.items {
            state.last_item_id += 1;
            items.push(new_item(state.last_item_id, id, item, now));
        }
        let record = SubscriptionRecord {
            id,
            billable_id: subscription.billable_id.clone(),
            type_: subscription.type_.clone(),
            stripe_id: subscription.stripe_id.clone(),
            stripe_status: subscription.stripe_status.clone(),
            stripe_price: subscription.stripe_price.clone(),
            quantity: subscription.quantity,
            trial_ends_at: subscription.trial_ends_at,
            ends_at: subscription.ends_at,
            created_at: Some(now),
            updated_at: Some(now),
            items,
        };
        state.subscriptions.push(record.clone());
        Ok(record)
    }

    async fn update_subscription(
        &self,
        subscription: &SubscriptionRecord,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        if state
            .subscriptions
            .iter()
            .any(|other| other.id != subscription.id && other.stripe_id == subscription.stripe_id)
        {
            return Err(StoreError::DuplicateStripeId(
                subscription.stripe_id.clone(),
            ));
        }
        let stored = state.subscription_mut(subscription.id)?;
        let items = std::mem::take(&mut stored.items);
        *stored = SubscriptionRecord {
            items,
            ..subscription.clone()
        };
        Ok(())
    }

    async fn delete_subscription(&self, id: i64) -> Result<(), StoreError> {
        self.lock()?
            .subscriptions
            .retain(|subscription| subscription.id != id);
        Ok(())
    }

    async fn find_subscription_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<SubscriptionRecord>, StoreError> {
        let state = self.lock()?;
        Ok(state
            .subscriptions
            .iter()
            .find(|subscription| subscription.stripe_id == stripe_id)
            .cloned())
    }

    async fn subscriptions(
        &self,
        query: &SubscriptionQuery,
    ) -> Result<Vec<SubscriptionRecord>, StoreError> {
        let state = self.lock()?;
        let mut found: Vec<SubscriptionRecord> = state
            .subscriptions
            .iter()
            .filter(|subscription| query.matches(subscription))
            .cloned()
            .collect();
        // Newest first; rows without a creation time last.
        found.sort_by(|a, b| {
            a.created_at
                .is_none()
                .cmp(&b.created_at.is_none())
                .then(b.created_at.cmp(&a.created_at))
                .then(b.id.cmp(&a.id))
        });
        Ok(found)
    }

    async fn upsert_subscription_item(
        &self,
        subscription_id: i64,
        item: &NewSubscriptionItem,
    ) -> Result<SubscriptionItemRecord, StoreError> {
        let mut state = self.lock()?;
        state.subscription_mut(subscription_id)?;
        if state.items().any(|other| {
            other.stripe_id == item.stripe_id && other.subscription_id != subscription_id
        }) {
            return Err(StoreError::DuplicateStripeId(item.stripe_id.clone()));
        }

        let now = now();
        let next_id = state.last_item_id + 1;
        let subscription = state.subscription_mut(subscription_id)?;
        if let Some(existing) = subscription
            .items
            .iter_mut()
            .find(|existing| existing.stripe_id == item.stripe_id)
        {
            existing.stripe_product.clone_from(&item.stripe_product);
            existing.stripe_price.clone_from(&item.stripe_price);
            existing.meter_id.clone_from(&item.meter_id);
            existing.quantity = item.quantity;
            existing.meter_event_name.clone_from(&item.meter_event_name);
            existing.updated_at = Some(now);
            return Ok(existing.clone());
        }
        let record = new_item(next_id, subscription_id, item, now);
        subscription.items.push(record.clone());
        state.last_item_id = next_id;
        Ok(record)
    }

    async fn update_subscription_item(
        &self,
        item: &SubscriptionItemRecord,
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        if state
            .items()
            .any(|other| other.id != item.id && other.stripe_id == item.stripe_id)
        {
            return Err(StoreError::DuplicateStripeId(item.stripe_id.clone()));
        }
        let Some(position) = state.subscriptions.iter().find_map(|subscription| {
            subscription
                .items
                .iter()
                .position(|existing| existing.id == item.id)
                .map(|index| (subscription.id, index))
        }) else {
            return Err(StoreError::SubscriptionItemNotFound(item.id));
        };
        let (owner, index) = position;
        if owner == item.subscription_id {
            state.subscription_mut(owner)?.items[index] = item.clone();
        } else {
            // The item moves to another subscription.
            state.subscription_mut(item.subscription_id)?;
            state.subscription_mut(owner)?.items.remove(index);
            let target = state.subscription_mut(item.subscription_id)?;
            target.items.push(item.clone());
            target.items.sort_by_key(|existing| existing.id);
        }
        Ok(())
    }

    async fn delete_subscription_items(
        &self,
        subscription_id: i64,
        keep_stripe_ids: &[&str],
    ) -> Result<(), StoreError> {
        let mut state = self.lock()?;
        if let Some(subscription) = state
            .subscriptions
            .iter_mut()
            .find(|subscription| subscription.id == subscription_id)
        {
            subscription
                .items
                .retain(|item| keep_stripe_ids.contains(&item.stripe_id.as_str()));
        }
        Ok(())
    }
}

fn new_item(
    id: i64,
    subscription_id: i64,
    item: &NewSubscriptionItem,
    now: DateTime<Utc>,
) -> SubscriptionItemRecord {
    SubscriptionItemRecord {
        id,
        subscription_id,
        stripe_id: item.stripe_id.clone(),
        stripe_product: item.stripe_product.clone(),
        stripe_price: item.stripe_price.clone(),
        meter_id: item.meter_id.clone(),
        quantity: item.quantity,
        meter_event_name: item.meter_event_name.clone(),
        created_at: Some(now),
        updated_at: Some(now),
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
            let _guard = poisoner.state.lock();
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
