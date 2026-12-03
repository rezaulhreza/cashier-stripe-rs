//! One price of a subscription.

use chrono::{DateTime, Utc};

use crate::store::SubscriptionItemRecord;

/// One item of a subscription: a Stripe price and its quantity.
///
/// The fields hold one row of the `subscription_items` table.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionItem {
    /// The primary key of the row.
    pub id: i64,
    /// The primary key of the subscription row that owns the item.
    pub subscription_id: i64,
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
    /// When the row was created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the row was last changed.
    pub updated_at: Option<DateTime<Utc>>,
}

impl SubscriptionItem {
    /// The store record of the item.
    pub(crate) fn to_record(&self) -> SubscriptionItemRecord {
        SubscriptionItemRecord {
            id: self.id,
            subscription_id: self.subscription_id,
            stripe_id: self.stripe_id.clone(),
            stripe_product: self.stripe_product.clone(),
            stripe_price: self.stripe_price.clone(),
            meter_id: self.meter_id.clone(),
            quantity: self.quantity,
            meter_event_name: self.meter_event_name.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

impl From<SubscriptionItemRecord> for SubscriptionItem {
    fn from(record: SubscriptionItemRecord) -> Self {
        Self {
            id: record.id,
            subscription_id: record.subscription_id,
            stripe_id: record.stripe_id,
            stripe_product: record.stripe_product,
            stripe_price: record.stripe_price,
            meter_id: record.meter_id,
            quantity: record.quantity,
            meter_event_name: record.meter_event_name,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}
