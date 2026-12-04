//! Usage of the metered prices of a subscription.

use chrono::{DateTime, Utc};
use stripe_billing::{BillingMeterEvent, BillingMeterEventSummary};

use super::{Subscription, SubscriptionItem, remote};
use crate::billable::usage;
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::invoice::Owner;
use crate::options::Options;
use crate::time::now;

/// # Usage
///
/// These methods report and read the usage of a metered price through its
/// Stripe billing meter. Besides the errors in their `# Errors` sections,
/// they return [`Error::NotInitialised`] when there is no [`Cashier`],
/// [`Error::Store`] when the store fails or has no row for the owner,
/// [`Error::InvalidCustomer`] when the owner has no usable Stripe customer
/// ID, and [`Error::Stripe`] when Stripe fails.
impl Subscription {
    /// Reports `quantity` units of usage for the only price of the
    /// subscription, at `timestamp` or now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::PriceRequired`] when the subscription has several
    /// prices, and the errors of
    /// [`SubscriptionItem::report_usage`].
    pub async fn report_usage(
        &mut self,
        quantity: u64,
        timestamp: Option<DateTime<Utc>>,
    ) -> Result<BillingMeterEvent> {
        self.guard_against_multiple_prices()?;
        let price = self.stripe_price.clone().unwrap_or_default();
        self.report_usage_for(&price, quantity, timestamp).await
    }

    /// Reports `quantity` units of usage for `price`, at `timestamp` or now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::SubscriptionItemNotFound`] when no item has the
    /// price, and the errors of [`SubscriptionItem::report_usage`].
    pub async fn report_usage_for(
        &mut self,
        price: &str,
        quantity: u64,
        timestamp: Option<DateTime<Utc>>,
    ) -> Result<BillingMeterEvent> {
        let mut item = self.find_item_or_fail(price)?.clone();
        item.report_usage(self, quantity, timestamp).await
    }

    /// The usage of the only price of the subscription, from the start of
    /// the current period of its item until now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::PriceRequired`] when the subscription has several
    /// prices, and the errors of [`SubscriptionItem::usage_records`].
    pub async fn usage_records(
        &mut self,
        options: Options,
    ) -> Result<Vec<BillingMeterEventSummary>> {
        self.guard_against_multiple_prices()?;
        let price = self.stripe_price.clone().unwrap_or_default();
        self.usage_records_for(&price, options).await
    }

    /// The usage of `price`, from the start of the current period of its
    /// item until now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::SubscriptionItemNotFound`] when no item has the
    /// price, and the errors of [`SubscriptionItem::usage_records`].
    pub async fn usage_records_for(
        &mut self,
        price: &str,
        options: Options,
    ) -> Result<Vec<BillingMeterEventSummary>> {
        let mut item = self.find_item_or_fail(price)?.clone();
        item.usage_records(self, options).await
    }
}

/// # Usage
impl SubscriptionItem {
    /// Reports `quantity` units of usage of the price of the item, at
    /// `timestamp` or now.
    ///
    /// Uses the stored meter event name. Without one, fetches the price for
    /// its meter (unless the meter ID is stored) and the meter for its event
    /// name, and stores both on the item and in `subscription.items`. Then
    /// sends `POST /billing/meter_events` with the event name, the Stripe
    /// customer of the owner, the quantity and the timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotMetered`] when the price has no billing meter.
    /// See the errors of the usage methods of [`Subscription`].
    pub async fn report_usage(
        &mut self,
        subscription: &mut Subscription,
        quantity: u64,
        timestamp: Option<DateTime<Utc>>,
    ) -> Result<BillingMeterEvent> {
        let cashier = Cashier::current()?;
        let event_name = if let Some(event_name) = &self.meter_event_name {
            event_name.clone()
        } else {
            let meter_id = self.meter(&cashier).await?;
            let event_name = remote::meter_event_name(&cashier, &meter_id).await?;
            let mut next = self.clone();
            next.meter_id = Some(meter_id);
            next.meter_event_name = Some(event_name.clone());
            self.store(&cashier, subscription, next).await?;
            event_name
        };
        let owner = Owner::stored(&cashier, &subscription.billable_id).await?;
        let mut options = Options::new();
        options.insert("timestamp", timestamp.unwrap_or_else(now).timestamp());
        usage::report(&cashier, &owner.customer, &event_name, quantity, options).await
    }

    /// The usage of the price of the item, from the start of its current
    /// period until now.
    ///
    /// Uses the stored meter ID. Without one, fetches the price for its meter
    /// and stores it on the item and in `subscription.items`. Then fetches the
    /// item for its period and runs
    /// [`ManagesUsageBilling::meter_event_summaries`](crate::ManagesUsageBilling::meter_event_summaries)
    /// for the owner, with `options` over the period.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotMetered`] when the price has no billing meter.
    /// See the errors of the usage methods of [`Subscription`].
    pub async fn usage_records(
        &mut self,
        subscription: &mut Subscription,
        options: Options,
    ) -> Result<Vec<BillingMeterEventSummary>> {
        let cashier = Cashier::current()?;
        let meter_id = if let Some(meter_id) = &self.meter_id {
            meter_id.clone()
        } else {
            let meter_id = self.meter(&cashier).await?;
            let mut next = self.clone();
            next.meter_id = Some(meter_id.clone());
            self.store(&cashier, subscription, next).await?;
            meter_id
        };
        let owner = Owner::stored(&cashier, &subscription.billable_id).await?;
        let start = self
            .current_period_start()
            .await?
            .unwrap_or(DateTime::UNIX_EPOCH);
        usage::summaries(&cashier, &owner.customer, &meter_id, start, None, options).await
    }

    /// The meter of the price of the item, fetched from Stripe.
    async fn meter(&self, cashier: &Cashier) -> Result<String> {
        let price = remote::price(cashier, &self.stripe_price).await?;
        price
            .recurring
            .as_ref()
            .and_then(|recurring| recurring.meter.clone())
            .ok_or_else(|| Error::NotMetered(self.stripe_price.clone()))
    }

    /// Stores `next` and keeps it on the item and in `subscription.items`.
    async fn store(
        &mut self,
        cashier: &Cashier,
        subscription: &mut Subscription,
        mut next: SubscriptionItem,
    ) -> Result<()> {
        next.updated_at = Some(now());
        cashier
            .store()
            .update_subscription_item(&next.to_record())
            .await?;
        *self = next;
        subscription.replace_item(self);
        Ok(())
    }
}
