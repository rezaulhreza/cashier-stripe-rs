//! One price of a subscription.

use chrono::{DateTime, Utc};

use super::Subscription;
use super::remote;
use crate::cashier::Cashier;
use crate::error::Result;
use crate::options::Options;
use crate::store::SubscriptionItemRecord;
use crate::time::now;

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

/// # Changes
///
/// An item changes together with its subscription: each method takes the
/// subscription that owns the item, uses its proration and payment
/// behaviour, and updates both the item and the copy in
/// `subscription.items`. Call them on a copy of the item:
///
/// ```no_run
/// # async fn run(subscription: &mut cashier::Subscription) -> cashier::Result<()> {
/// let mut item = subscription.find_item_or_fail("price_seats")?.clone();
/// item.increment_quantity(subscription, 3).await?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors of the change methods
///
/// Every change method returns
/// [`Error::SubscriptionUpdateFailure`](crate::Error::SubscriptionUpdateFailure)
/// when the subscription is incomplete, before any request. It returns
/// [`Error::Stripe`](crate::Error::Stripe) when Stripe fails,
/// [`Error::Store`](crate::Error::Store) when the store fails,
/// [`Error::NotInitialised`](crate::Error::NotInitialised) when there is no
/// [`Cashier`], and [`Error::IncompletePayment`](crate::Error::IncompletePayment)
/// when the change leaves a payment incomplete.
impl SubscriptionItem {
    /// Adds `count` to the quantity.
    ///
    /// # Errors
    ///
    /// See the errors of the change methods.
    pub async fn increment_quantity(
        &mut self,
        subscription: &mut Subscription,
        count: u64,
    ) -> Result<()> {
        let quantity = self.quantity.unwrap_or(0).saturating_add(count);
        self.update_quantity(subscription, quantity).await
    }

    /// Adds `count` to the quantity and invoices the change at once. The
    /// subscription keeps [`ProrationBehaviour::AlwaysInvoice`](crate::ProrationBehaviour::AlwaysInvoice).
    ///
    /// # Errors
    ///
    /// See the errors of the change methods.
    pub async fn increment_and_invoice(
        &mut self,
        subscription: &mut Subscription,
        count: u64,
    ) -> Result<()> {
        subscription.always_invoice();
        self.increment_quantity(subscription, count).await
    }

    /// Subtracts `count` from the quantity. The quantity does not go below
    /// 1.
    ///
    /// # Errors
    ///
    /// See the errors of the change methods.
    pub async fn decrement_quantity(
        &mut self,
        subscription: &mut Subscription,
        count: u64,
    ) -> Result<()> {
        let quantity = self.quantity.unwrap_or(0).saturating_sub(count).max(1);
        self.update_quantity(subscription, quantity).await
    }

    /// Sets the quantity.
    ///
    /// Sends `POST /subscription_items/{id}` with the quantity and the
    /// behaviours of the subscription. Stores the new quantity on the item,
    /// and on the subscription when it has one price, then the status that
    /// Stripe reports for the subscription.
    ///
    /// # Errors
    ///
    /// See the errors of the change methods.
    pub async fn update_quantity(
        &mut self,
        subscription: &mut Subscription,
        quantity: u64,
    ) -> Result<()> {
        subscription.guard_against_incomplete()?;
        let cashier = Cashier::current()?;
        let mut options = subscription.behaviour_options();
        options.insert("quantity", quantity);
        let stripe_item = remote::update_item(&cashier, &self.stripe_id, &options).await?;

        let mut next = self.clone();
        next.quantity = stripe_item.quantity;
        next.updated_at = Some(now());
        cashier
            .store()
            .update_subscription_item(&next.to_record())
            .await?;
        *self = next;

        let stripe = remote::retrieve(&cashier, &subscription.stripe_id, &[]).await?;
        let mut parent = subscription.clone();
        if parent.has_single_price() {
            parent.quantity = stripe_item.quantity;
        }
        parent.stripe_status = stripe.status.clone();
        parent.replace_item(self);
        parent.write(&cashier).await?;
        *subscription = parent;
        Box::pin(subscription.handle_payment_failure(&cashier, None)).await
    }
}

impl SubscriptionItem {
    /// Replaces the price of the item.
    ///
    /// Fetches the price (and its billing meter when it has one), then sends
    /// `POST /subscription_items/{id}` with the price, the current quantity
    /// when it is set, the behaviours of the subscription, and `options`.
    /// Stores the item, and on a subscription with one price also the new
    /// price and quantity, then the status that Stripe reports.
    ///
    /// # Errors
    ///
    /// See the errors of the change methods.
    pub async fn swap(
        &mut self,
        subscription: &mut Subscription,
        price: &str,
        options: Options,
    ) -> Result<()> {
        subscription.guard_against_incomplete()?;
        let cashier = Cashier::current()?;
        let stripe_price = remote::price(&cashier, price).await?;
        let (meter_id, meter_event_name) = remote::meter_of(&cashier, &stripe_price).await?;

        let mut payload = subscription.behaviour_options();
        payload.insert("price", price);
        if let Some(quantity) = self.quantity {
            payload.insert("quantity", quantity);
        }
        let payload = options.merged_over(payload);
        let stripe_item = remote::update_item(&cashier, &self.stripe_id, &payload).await?;

        let mut next = self.clone();
        next.stripe_product = stripe_item.price.product.id().to_string();
        next.stripe_price = stripe_item.price.id.to_string();
        next.meter_id = meter_id;
        next.quantity = stripe_item.quantity;
        next.meter_event_name = meter_event_name;
        next.updated_at = Some(now());
        cashier
            .store()
            .update_subscription_item(&next.to_record())
            .await?;
        *self = next;

        let stripe = remote::retrieve(&cashier, &subscription.stripe_id, &[]).await?;
        let mut parent = subscription.clone();
        if parent.has_single_price() {
            parent.stripe_price = Some(self.stripe_price.clone());
            parent.quantity = stripe_item.quantity;
        }
        parent.stripe_status = stripe.status.clone();
        parent.replace_item(self);
        parent.write(&cashier).await?;
        *subscription = parent;
        Box::pin(subscription.handle_payment_failure(&cashier, None)).await
    }

    /// Replaces the price like [`swap`](SubscriptionItem::swap) and invoices
    /// the change at once. The subscription keeps
    /// [`ProrationBehaviour::AlwaysInvoice`](crate::ProrationBehaviour::AlwaysInvoice).
    ///
    /// # Errors
    ///
    /// See the errors of the change methods.
    pub async fn swap_and_invoice(
        &mut self,
        subscription: &mut Subscription,
        price: &str,
        options: Options,
    ) -> Result<()> {
        subscription.always_invoice();
        self.swap(subscription, price, options).await
    }
}
