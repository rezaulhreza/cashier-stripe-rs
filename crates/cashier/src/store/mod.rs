//! Storage for the billable and subscription data that Cashier reads and
//! writes.
//!
//! A [`Store`] holds the Stripe customer columns that Cashier adds to a
//! billable, such as `stripe_id`, and the `subscriptions` and
//! `subscription_items` rows. [`MemoryStore`] keeps them in process. A
//! database crate provides the persistent implementations.

mod memory;
mod query;
mod records;

use std::fmt;

use chrono::{DateTime, Utc};

pub use memory::MemoryStore;
pub use query::{SubscriptionQuery, SubscriptionScope};
pub(crate) use query::{
    active, canceled, ended, has_expired_trial, on_grace_period, on_trial, recurring,
};
pub use records::{
    NewSubscription, NewSubscriptionItem, SubscriptionItemRecord, SubscriptionRecord,
};

/// The primary key of a billable.
///
/// Applications use integer, UUID or string keys. Each form has its
/// own variant, so a store binds the key with the right column type.
///
/// The enum is `#[non_exhaustive]`: later releases can add key types.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BillableId {
    /// An integer key, for example an auto-incrementing `bigint` column.
    Int(i64),
    /// A UUID key.
    Uuid(uuid::Uuid),
    /// A string key, for example a ULID.
    Text(String),
}

impl From<i64> for BillableId {
    fn from(id: i64) -> Self {
        Self::Int(id)
    }
}

impl From<i32> for BillableId {
    fn from(id: i32) -> Self {
        Self::Int(i64::from(id))
    }
}

impl From<u32> for BillableId {
    fn from(id: u32) -> Self {
        Self::Int(i64::from(id))
    }
}

impl From<uuid::Uuid> for BillableId {
    fn from(id: uuid::Uuid) -> Self {
        Self::Uuid(id)
    }
}

impl From<String> for BillableId {
    fn from(id: String) -> Self {
        Self::Text(id)
    }
}

impl From<&str> for BillableId {
    fn from(id: &str) -> Self {
        Self::Text(id.to_owned())
    }
}

impl fmt::Display for BillableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(id) => write!(f, "{id}"),
            Self::Uuid(id) => write!(f, "{id}"),
            Self::Text(id) => f.write_str(id),
        }
    }
}

/// The Cashier columns of one billable, as a [`Store`] returns them.
///
/// The fields match the columns that the Cashier migration adds to the billable
/// table.
#[derive(Debug, Clone, PartialEq)]
pub struct BillableRecord {
    /// The primary key of the billable.
    pub id: BillableId,
    /// The Stripe customer ID, or `None` before the Stripe customer exists.
    pub stripe_id: Option<String>,
    /// The brand of the default payment method, for example `"visa"`.
    pub pm_type: Option<String>,
    /// The last four digits of the default payment method.
    pub pm_last_four: Option<String>,
    /// The end of the generic trial.
    pub trial_ends_at: Option<DateTime<Utc>>,
}

/// The error returned by a [`Store`].
///
/// The enum is `#[non_exhaustive]`: later releases add variants, so match
/// with a wildcard arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// No billable has the given key.
    #[error("no billable with ID {0}")]
    BillableNotFound(BillableId),

    /// No subscription has the given primary key.
    #[error("no subscription with ID {0}")]
    SubscriptionNotFound(i64),

    /// No subscription item has the given primary key.
    #[error("no subscription item with ID {0}")]
    SubscriptionItemNotFound(i64),

    /// Another subscription or subscription item has the same Stripe ID. The
    /// payload is the Stripe ID.
    #[error("a row with Stripe ID {0} already exists")]
    DuplicateStripeId(String),

    /// A table or column name is not a safe SQL identifier. The payload names
    /// the rejected value.
    #[error("invalid store identifier: {0}")]
    InvalidIdentifier(String),

    /// The type of a billable key does not match the key type the store is
    /// set up for. The store rejects the key before it runs a query. The
    /// payload names both types, for example `"integer"` and `"UUID"`.
    #[error("billable key type {actual} does not match the store key type {expected}")]
    KeyTypeMismatch {
        /// The key type the store expects.
        expected: &'static str,
        /// The key type of the billable key that the caller passed.
        actual: &'static str,
    },

    /// The storage backend failed, for example a lost database connection.
    #[error("store backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Reads and writes the Cashier columns of billables and the subscription
/// rows.
///
/// Cashier holds the store as `Arc<dyn Store>`, so the trait is object safe.
/// It uses [`async_trait`] for that reason.
///
/// Timestamps cross the trait as UTC instants. Cashier passes them with whole
/// seconds, which a `timestamp(0)` column holds without loss.
///
/// Run `cashier::testing::store_conformance` against every implementation.
/// It needs the `test-support` feature.
///
/// # Example
///
/// ```no_run
/// use cashier::store::{BillableId, MemoryStore, Store, StoreError};
///
/// async fn link_customer() -> Result<(), StoreError> {
///     let store = MemoryStore::default();
///     store.insert_billable(1);
///
///     store
///         .set_billable_stripe_id(&BillableId::Int(1), Some("cus_123"))
///         .await?;
///
///     let record = store.find_billable_by_stripe_id("cus_123").await?;
///     assert_eq!(record.map(|r| r.id), Some(BillableId::Int(1)));
///     Ok(())
/// }
/// ```
#[async_trait::async_trait]
pub trait Store: Send + Sync + fmt::Debug + 'static {
    /// Finds the billable that has the given Stripe customer ID.
    ///
    /// Returns `Ok(None)` when no billable has the ID.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Backend`] when the storage backend fails.
    async fn find_billable_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<BillableRecord>, StoreError>;

    /// Sets the Stripe customer ID of a billable, or clears it with `None`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::BillableNotFound`] when no billable has the key,
    /// [`StoreError::KeyTypeMismatch`] when a store that is set up for one key
    /// type receives another, and [`StoreError::Backend`] when the storage
    /// backend fails.
    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), StoreError>;

    /// Finds the billable with the given key.
    ///
    /// Returns `Ok(None)` when no billable has the key.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::KeyTypeMismatch`] when a store that is set up for
    /// one key type receives another, and [`StoreError::Backend`] when the
    /// storage backend fails.
    async fn find_billable(&self, id: &BillableId) -> Result<Option<BillableRecord>, StoreError>;

    /// Sets the `pm_type` and `pm_last_four` columns of a billable.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::BillableNotFound`] when no billable has the key,
    /// [`StoreError::KeyTypeMismatch`] when a store that is set up for one key
    /// type receives another, and [`StoreError::Backend`] when the storage
    /// backend fails.
    async fn set_billable_payment_method(
        &self,
        id: &BillableId,
        pm_type: Option<&str>,
        pm_last_four: Option<&str>,
    ) -> Result<(), StoreError>;

    /// Sets the `trial_ends_at` column of a billable: the end of its generic
    /// trial.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::BillableNotFound`] when no billable has the key,
    /// [`StoreError::KeyTypeMismatch`] when a store that is set up for one key
    /// type receives another, and [`StoreError::Backend`] when the storage
    /// backend fails.
    async fn set_billable_trial_ends_at(
        &self,
        id: &BillableId,
        trial_ends_at: Option<DateTime<Utc>>,
    ) -> Result<(), StoreError>;

    /// Inserts a subscription and its items, as one unit.
    ///
    /// The store assigns the primary keys and sets `created_at` and
    /// `updated_at` of every new row to the current time, with whole seconds.
    /// It returns the stored subscription with its items in the order given.
    /// When an insert fails, no row of the subscription stays.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::DuplicateStripeId`] when a subscription or an
    /// item with one of the Stripe IDs exists,
    /// [`StoreError::KeyTypeMismatch`] when a store that is set up for one key
    /// type receives another, and [`StoreError::Backend`] when the storage
    /// backend fails.
    async fn insert_subscription(
        &self,
        subscription: &NewSubscription,
    ) -> Result<SubscriptionRecord, StoreError>;

    /// Writes every column of a subscription row, found by its `id`.
    ///
    /// The store writes the values of the record as they are, `updated_at`
    /// included, and leaves the items unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::SubscriptionNotFound`] when no subscription has
    /// the `id`, [`StoreError::DuplicateStripeId`] when another subscription
    /// has the Stripe ID, [`StoreError::KeyTypeMismatch`] when a store that
    /// is set up for one key type receives another, and
    /// [`StoreError::Backend`] when the storage backend fails.
    async fn update_subscription(
        &self,
        subscription: &SubscriptionRecord,
    ) -> Result<(), StoreError>;

    /// Deletes a subscription row and its items, found by the primary key of
    /// the subscription.
    ///
    /// Deleting a subscription that does not exist succeeds and changes
    /// nothing.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Backend`] when the storage backend fails.
    async fn delete_subscription(&self, id: i64) -> Result<(), StoreError>;

    /// Finds the subscription with the given Stripe subscription ID, with its
    /// items.
    ///
    /// Returns `Ok(None)` when no subscription has the ID.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Backend`] when the storage backend fails.
    async fn find_subscription_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<SubscriptionRecord>, StoreError>;

    /// Returns the subscriptions that match `query`, with their items, newest
    /// first.
    ///
    /// [`SubscriptionQuery`] describes the filters and the order.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::KeyTypeMismatch`] when a store that is set up for
    /// one key type receives another billable key, and
    /// [`StoreError::Backend`] when the storage backend fails.
    async fn subscriptions(
        &self,
        query: &SubscriptionQuery,
    ) -> Result<Vec<SubscriptionRecord>, StoreError>;

    /// Inserts an item of a subscription, or updates the item of that
    /// subscription that has the same Stripe ID.
    ///
    /// An update writes every column of `item` and sets `updated_at` to the
    /// current time. An insert also sets `created_at`. Times have whole
    /// seconds. Returns the stored item.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::SubscriptionNotFound`] when no subscription has
    /// the `subscription_id`, [`StoreError::DuplicateStripeId`] when an item
    /// of another subscription has the Stripe ID, and
    /// [`StoreError::Backend`] when the storage backend fails.
    async fn upsert_subscription_item(
        &self,
        subscription_id: i64,
        item: &NewSubscriptionItem,
    ) -> Result<SubscriptionItemRecord, StoreError>;

    /// Writes every column of a subscription item row, found by its `id`.
    ///
    /// The store writes the values of the record as they are, `updated_at`
    /// included.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::SubscriptionItemNotFound`] when no item has the
    /// `id`, [`StoreError::DuplicateStripeId`] when another item has the
    /// Stripe ID, and [`StoreError::Backend`] when the storage backend fails.
    async fn update_subscription_item(
        &self,
        item: &SubscriptionItemRecord,
    ) -> Result<(), StoreError>;

    /// Deletes the items of a subscription whose Stripe ID is not in
    /// `keep_stripe_ids`.
    ///
    /// An empty `keep_stripe_ids` deletes every item of the subscription.
    /// Items of other subscriptions stay.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Backend`] when the storage backend fails.
    async fn delete_subscription_items(
        &self,
        subscription_id: i64,
        keep_stripe_ids: &[&str],
    ) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billable_id_displays_each_key_form() {
        let uuid = uuid::Uuid::nil();
        assert_eq!(BillableId::from(42).to_string(), "42");
        assert_eq!(BillableId::from(uuid).to_string(), uuid.to_string());
        assert_eq!(BillableId::from("01HX").to_string(), "01HX");
    }

    #[test]
    fn billable_id_converts_from_owned_and_borrowed_strings() {
        assert_eq!(BillableId::from("abc"), BillableId::from("abc".to_owned()));
    }

    #[test]
    fn store_error_is_send_sync_static() {
        fn assert_bounds<T: Send + Sync + 'static>() {}
        assert_bounds::<StoreError>();
    }

    #[test]
    fn store_error_messages_name_the_cause() {
        assert_eq!(
            StoreError::BillableNotFound(BillableId::Int(99)).to_string(),
            "no billable with ID 99"
        );
        assert_eq!(
            StoreError::InvalidIdentifier("users; drop table x".to_owned()).to_string(),
            "invalid store identifier: users; drop table x"
        );
    }

    #[test]
    fn key_type_mismatch_names_both_types() {
        let error = StoreError::KeyTypeMismatch {
            expected: "UUID",
            actual: "integer",
        };
        assert_eq!(
            error.to_string(),
            "billable key type integer does not match the store key type UUID"
        );
    }

    #[test]
    fn store_trait_is_object_safe() {
        fn assert_object_safe(_: &dyn Store) {}
        assert_object_safe(&MemoryStore::default());
    }
}
