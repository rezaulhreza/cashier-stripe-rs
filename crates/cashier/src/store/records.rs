//! The subscription rows that a [`Store`](super::Store) reads and writes.

use chrono::{DateTime, Utc};
use stripe_shared::SubscriptionStatus;

use super::BillableId;

/// One row of the `subscriptions` table, with its items.
///
/// A [`Store`](super::Store) returns records, and Cashier turns them into
/// [`Subscription`](crate::Subscription) values. Timestamps are UTC instants
/// with whole seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionRecord {
    /// The primary key of the row.
    pub id: i64,
    /// The key of the billable that owns the subscription.
    pub billable_id: BillableId,
    /// The name the application gives the subscription, for example
    /// `"default"`. The column is called `type`.
    pub type_: String,
    /// The Stripe subscription ID, for example `"sub_123"`.
    pub stripe_id: String,
    /// The status of the Stripe subscription.
    pub stripe_status: SubscriptionStatus,
    /// The Stripe price ID when the subscription has exactly one price, and
    /// `None` when it has several.
    pub stripe_price: Option<String>,
    /// The quantity when the subscription has exactly one price.
    pub quantity: Option<u64>,
    /// The end of the trial of the subscription.
    pub trial_ends_at: Option<DateTime<Utc>>,
    /// The end of the subscription after it was cancelled.
    pub ends_at: Option<DateTime<Utc>>,
    /// When the row was created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the row was last changed.
    pub updated_at: Option<DateTime<Utc>>,
    /// The items of the subscription, in the order they were created.
    pub items: Vec<SubscriptionItemRecord>,
}

/// One row of the `subscription_items` table.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionItemRecord {
    /// The primary key of the row.
    pub id: i64,
    /// The primary key of the subscription row that owns the item.
    pub subscription_id: i64,
    /// The Stripe subscription item ID, for example `"si_123"`.
    pub stripe_id: String,
    /// The Stripe product ID of the price.
    pub stripe_product: String,
    /// The Stripe price ID.
    pub stripe_price: String,
    /// The Stripe billing meter ID of a metered price.
    pub meter_id: Option<String>,
    /// The quantity. `None` for a metered price.
    pub quantity: Option<u64>,
    /// The event name of the billing meter of a metered price.
    pub meter_event_name: Option<String>,
    /// When the row was created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the row was last changed.
    pub updated_at: Option<DateTime<Utc>>,
}

/// A subscription to insert, with its items.
///
/// The store assigns the primary keys and sets `created_at` and `updated_at`
/// to the current time.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSubscription {
    /// The key of the billable that owns the subscription.
    pub billable_id: BillableId,
    /// The name the application gives the subscription, for example
    /// `"default"`.
    pub type_: String,
    /// The Stripe subscription ID.
    pub stripe_id: String,
    /// The status of the Stripe subscription.
    pub stripe_status: SubscriptionStatus,
    /// The Stripe price ID when the subscription has exactly one price.
    pub stripe_price: Option<String>,
    /// The quantity when the subscription has exactly one price.
    pub quantity: Option<u64>,
    /// The end of the trial of the subscription.
    pub trial_ends_at: Option<DateTime<Utc>>,
    /// The end of the subscription after it was cancelled.
    pub ends_at: Option<DateTime<Utc>>,
    /// The items to insert with the subscription.
    pub items: Vec<NewSubscriptionItem>,
}

/// A subscription item to insert or update.
///
/// The store assigns the primary key and the timestamps.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSubscriptionItem {
    /// The Stripe subscription item ID.
    pub stripe_id: String,
    /// The Stripe product ID of the price.
    pub stripe_product: String,
    /// The Stripe price ID.
    pub stripe_price: String,
    /// The Stripe billing meter ID of a metered price.
    pub meter_id: Option<String>,
    /// The quantity. `None` for a metered price.
    pub quantity: Option<u64>,
    /// The event name of the billing meter of a metered price.
    pub meter_event_name: Option<String>,
}
