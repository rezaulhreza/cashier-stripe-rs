//! Storage for the billable data that Cashier reads and writes.
//!
//! A [`Store`] holds the Stripe customer columns that Cashier adds to a
//! billable, such as `stripe_id`. [`MemoryStore`] keeps them in process. A
//! database crate provides the persistent implementations.

mod memory;

use std::fmt;

pub use memory::MemoryStore;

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
    /// The end of the generic trial, in UTC.
    pub trial_ends_at: Option<chrono::NaiveDateTime>,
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

/// Reads and writes the Cashier columns of billables.
///
/// Cashier holds the store as `Arc<dyn Store>`, so the trait is object safe.
/// It uses [`async_trait`] for that reason.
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
