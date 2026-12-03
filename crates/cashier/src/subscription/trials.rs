//! Trials, the billing cycle, and reads of the Stripe subscription.

use super::remote;
use super::{Subscription, SubscriptionItem};
use crate::billable::Billable;
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::options::Options;
use crate::store;
use crate::time::from_stripe;

use chrono::{DateTime, Utc};
use serde_json::Value;

/// # Trials and the billing cycle
///
/// # Errors of these methods
///
/// The async methods return [`Error::Stripe`] when Stripe fails,
/// [`Error::Store`] when the store fails, [`Error::InvalidId`] when a Stripe
/// ID is blank, `.` or `..`, and [`Error::NotInitialised`] when there is no
/// [`Cashier`].
impl Subscription {
    /// Ends the trial at once.
    ///
    /// Does nothing when the subscription has no trial end. Otherwise sends
    /// `POST /subscriptions/{id}` with `trial_end=now` and the proration
    /// behaviour, and clears `trial_ends_at`.
    ///
    /// # Errors
    ///
    /// See the errors of these methods.
    pub async fn end_trial(&mut self) -> Result<()> {
        if self.trial_ends_at.is_none() {
            return Ok(());
        }
        let cashier = Cashier::current()?;
        let mut options = Options::new();
        options.insert("trial_end", "now");
        options.insert("proration_behavior", self.proration_behaviour.as_str());
        remote::update(&cashier, &self.stripe_id, &options).await?;

        let mut next = self.clone();
        next.trial_ends_at = None;
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }

    /// Moves the end of the trial to `trial_ends_at`.
    ///
    /// Sends `POST /subscriptions/{id}` with the new `trial_end` and the
    /// proration behaviour, and stores the new trial end.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TrialEndInPast`] when `trial_ends_at` is not in the
    /// future, before any request. Also returns the errors of these methods.
    pub async fn extend_trial(&mut self, trial_ends_at: DateTime<Utc>) -> Result<()> {
        if trial_ends_at <= Utc::now() {
            return Err(Error::TrialEndInPast(trial_ends_at));
        }
        let cashier = Cashier::current()?;
        let mut options = Options::new();
        options.insert("trial_end", trial_ends_at.timestamp());
        options.insert("proration_behavior", self.proration_behaviour.as_str());
        remote::update(&cashier, &self.stripe_id, &options).await?;

        let mut next = self.clone();
        next.trial_ends_at = Some(trial_ends_at);
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }

    /// Resets the billing cycle to now with the next swap: the swap sends
    /// `billing_cycle_anchor=now`.
    ///
    /// Stripe accepts only `now` or `unchanged` as the anchor of an existing
    /// subscription. Set an anchor date when the subscription is created,
    /// with
    /// [`SubscriptionBuilder::anchor_billing_cycle_on`](crate::SubscriptionBuilder::anchor_billing_cycle_on).
    pub fn anchor_billing_cycle_now(&mut self) -> &mut Self {
        self.anchor_billing_cycle_now = true;
        self
    }

    /// Reads the status of the Stripe subscription and stores it.
    ///
    /// # Errors
    ///
    /// See the errors of these methods.
    pub async fn sync_stripe_status(&mut self) -> Result<()> {
        let cashier = Cashier::current()?;
        let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
        let mut next = self.clone();
        next.stripe_status = stripe.status.clone();
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }

    /// Whether the Stripe subscription has a pending update: a change that
    /// waits for its payment.
    ///
    /// # Errors
    ///
    /// See the errors of these methods.
    pub async fn pending(&self) -> Result<bool> {
        let cashier = Cashier::current()?;
        let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
        Ok(stripe.pending_update.is_some())
    }

    /// The start of the current billing period: the earliest period start
    /// of the items of the Stripe subscription, or `None` when it has no
    /// items.
    ///
    /// # Errors
    ///
    /// See the errors of these methods.
    pub async fn current_period_start(&self) -> Result<Option<DateTime<Utc>>> {
        let cashier = Cashier::current()?;
        let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
        Ok(stripe
            .items
            .data
            .iter()
            .map(|item| item.current_period_start)
            .min()
            .and_then(from_stripe))
    }

    /// The end of the current billing period: the latest period end of the
    /// items of the Stripe subscription, or `None` when it has no items.
    ///
    /// # Errors
    ///
    /// See the errors of these methods.
    pub async fn current_period_end(&self) -> Result<Option<DateTime<Utc>>> {
        let cashier = Cashier::current()?;
        let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
        Ok(stripe
            .items
            .data
            .iter()
            .map(|item| item.current_period_end)
            .max()
            .and_then(from_stripe))
    }

    /// Sends the tax rates of `owner` to the Stripe subscription and its
    /// items.
    ///
    /// Sends `default_tax_rates` from [`Billable::tax_rates`] to the
    /// subscription, and `tax_rates` from [`Billable::price_tax_rates`] to
    /// each item, with the proration behaviour. Empty rates are sent as an
    /// empty value, which removes the rates in Stripe. Use it after
    /// [`swap`](Subscription::swap) or [`add_price`](Subscription::add_price),
    /// which send no per-price tax rates.
    ///
    /// # Errors
    ///
    /// See the errors of these methods.
    pub async fn sync_tax_rates<B: Billable>(&self, owner: &B) -> Result<()> {
        let cashier = Cashier::current()?;
        let mut options = Options::new();
        options.insert("default_tax_rates", rates_value(owner.tax_rates()));
        options.insert("proration_behavior", self.proration_behaviour.as_str());
        remote::update(&cashier, &self.stripe_id, &options).await?;

        let mut price_rates = owner.price_tax_rates();
        for item in &self.items {
            let mut options = Options::new();
            options.insert(
                "tax_rates",
                rates_value(price_rates.remove(&item.stripe_price).unwrap_or_default()),
            );
            options.insert("proration_behavior", self.proration_behaviour.as_str());
            remote::update_item(&cashier, &item.stripe_id, &options).await?;
        }
        Ok(())
    }
}

/// Tax rate IDs as a parameter: the list, or `null` to remove the rates.
fn rates_value(rates: Vec<String>) -> Value {
    if rates.is_empty() {
        Value::Null
    } else {
        rates.into()
    }
}

/// # Reads
impl SubscriptionItem {
    /// Whether the subscription that owns the item is on trial.
    #[must_use]
    pub fn on_trial(&self, subscription: &Subscription) -> bool {
        store::on_trial(subscription.trial_ends_at, Utc::now())
    }

    /// Whether the subscription that owns the item is on its grace period.
    #[must_use]
    pub fn on_grace_period(&self, subscription: &Subscription) -> bool {
        store::on_grace_period(subscription.ends_at, Utc::now())
    }

    /// The start of the current billing period of the item.
    ///
    /// Fetches the Stripe subscription item.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_subscription_item`](SubscriptionItem::as_stripe_subscription_item).
    pub async fn current_period_start(&self) -> Result<Option<DateTime<Utc>>> {
        let item = self.as_stripe_subscription_item(&[]).await?;
        Ok(from_stripe(item.current_period_start))
    }

    /// The end of the current billing period of the item.
    ///
    /// Fetches the Stripe subscription item.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_subscription_item`](SubscriptionItem::as_stripe_subscription_item).
    pub async fn current_period_end(&self) -> Result<Option<DateTime<Utc>>> {
        let item = self.as_stripe_subscription_item(&[]).await?;
        Ok(from_stripe(item.current_period_end))
    }

    /// Updates the Stripe subscription item with `options`.
    ///
    /// Sends `POST /subscription_items/{id}`. The local row does not change.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_subscription_item`](SubscriptionItem::as_stripe_subscription_item).
    pub async fn update_stripe_subscription_item(
        &self,
        options: Options,
    ) -> Result<stripe_shared::SubscriptionItem> {
        let cashier = Cashier::current()?;
        Ok(*remote::update_item(&cashier, &self.stripe_id, &options).await?)
    }

    /// Fetches the Stripe subscription item.
    ///
    /// Sends `GET /subscription_items/{id}` with the fields to expand.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when there is no [`Cashier`] for the
    /// current code, [`Error::InvalidId`] when the Stripe item ID is blank,
    /// `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    pub async fn as_stripe_subscription_item(
        &self,
        expand: &[&str],
    ) -> Result<stripe_shared::SubscriptionItem> {
        let cashier = Cashier::current()?;
        let path = remote::item_path(&self.stripe_id)?;
        cashier
            .request(
                stripe_client_core::StripeMethod::Get,
                &path,
                &remote::expand(expand),
            )
            .await
    }
}
