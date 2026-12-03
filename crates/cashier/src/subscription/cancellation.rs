//! Cancelling and resuming subscriptions.

use stripe_client_core::StripeMethod;
use stripe_shared::SubscriptionStatus;

use super::Subscription;
use super::remote;
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::options::Options;
use crate::time::{from_stripe, now};

/// # Cancelling and resuming
///
/// A cancelled subscription keeps running until `ends_at`: its grace period.
/// Each method sends the change to Stripe first, then writes the store, then
/// changes this value. A value in `options` is sent to Stripe as well, for
/// example `cancellation_details`; the values that a method sets itself
/// replace the same keys in `options`.
///
/// # Errors of the cancel methods
///
/// Every method returns [`Error::Stripe`] when Stripe fails,
/// [`Error::Store`] when the store fails, [`Error::InvalidId`] when the
/// Stripe subscription ID is blank, `.` or `..`, and
/// [`Error::NotInitialised`] when there is no [`Cashier`].
impl Subscription {
    /// Cancels the subscription at the end of the billing period.
    ///
    /// Sends `POST /subscriptions/{id}` with `cancel_at_period_end=true`. A
    /// subscription on trial ends when the trial ends. Any other subscription
    /// ends at the latest period end of its items, as Stripe reports it.
    ///
    /// # Errors
    ///
    /// See the errors of the cancel methods.
    pub async fn cancel(&mut self, options: Options) -> Result<()> {
        let cashier = Cashier::current()?;
        let mut options = options;
        options.insert("cancel_at_period_end", true);
        let stripe = remote::update(&cashier, &self.stripe_id, &options).await?;

        let mut next = self.clone();
        next.stripe_status = stripe.status.clone();
        next.ends_at = if self.on_trial() {
            self.trial_ends_at
        } else {
            stripe
                .items
                .data
                .iter()
                .map(|item| item.current_period_end)
                .max()
                .and_then(from_stripe)
        };
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }

    /// Cancels the subscription at `ends_at`.
    ///
    /// Sends `POST /subscriptions/{id}` with `cancel_at` and the proration
    /// behaviour, and stores the cancellation time that Stripe reports as
    /// `ends_at`.
    ///
    /// # Errors
    ///
    /// See the errors of the cancel methods.
    pub async fn cancel_at(
        &mut self,
        ends_at: chrono::DateTime<chrono::Utc>,
        options: Options,
    ) -> Result<()> {
        let cashier = Cashier::current()?;
        let mut options = options;
        options.insert("cancel_at", ends_at.timestamp());
        options.insert("proration_behavior", self.proration_behaviour.as_str());
        let stripe = remote::update(&cashier, &self.stripe_id, &options).await?;

        let mut next = self.clone();
        next.stripe_status = stripe.status.clone();
        next.ends_at = stripe.cancel_at.and_then(from_stripe);
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }

    /// Cancels the subscription at once.
    ///
    /// Sends `DELETE /subscriptions/{id}` with `prorate=true` when the
    /// proration behaviour is [`ProrationBehaviour::CreateProrations`](crate::ProrationBehaviour::CreateProrations),
    /// then marks the subscription as cancelled like
    /// [`mark_as_canceled`](Subscription::mark_as_canceled).
    ///
    /// # Errors
    ///
    /// See the errors of the cancel methods.
    pub async fn cancel_now(&mut self, options: Options) -> Result<()> {
        self.cancel_now_with(options, false).await
    }

    /// Cancels the subscription at once like
    /// [`cancel_now`](Subscription::cancel_now), and invoices the pending
    /// usage and prorations with `invoice_now=true`.
    ///
    /// # Errors
    ///
    /// See the errors of the cancel methods.
    pub async fn cancel_now_and_invoice(&mut self, options: Options) -> Result<()> {
        self.cancel_now_with(options, true).await
    }

    async fn cancel_now_with(&mut self, options: Options, invoice_now: bool) -> Result<()> {
        let cashier = Cashier::current()?;
        let mut options = options;
        if invoice_now {
            options.insert("invoice_now", true);
        }
        options.insert(
            "prorate",
            self.proration_behaviour == super::ProrationBehaviour::CreateProrations,
        );
        let path = remote::subscription_path(&self.stripe_id)?;
        let _: Box<stripe_shared::Subscription> =
            Box::new(Box::pin(cashier.request(StripeMethod::Delete, &path, &options)).await?);
        self.mark_as_canceled().await
    }

    /// Marks the subscription as cancelled in the store: the status becomes
    /// `canceled` and `ends_at` becomes now. Sends nothing to Stripe.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Store`] when the store fails and
    /// [`Error::NotInitialised`] when there is no [`Cashier`].
    pub async fn mark_as_canceled(&mut self) -> Result<()> {
        let cashier = Cashier::current()?;
        let mut next = self.clone();
        next.stripe_status = SubscriptionStatus::Canceled;
        next.ends_at = Some(now());
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }

    /// Resumes a subscription on its grace period.
    ///
    /// Sends `POST /subscriptions/{id}` with `cancel_at_period_end=false` and
    /// the trial end: kept while on trial, `now` otherwise. Then stores the
    /// status and clears `ends_at`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotOnGracePeriod`] when the subscription is not on
    /// its grace period, before any request. Also returns the errors of the
    /// cancel methods.
    pub async fn resume(&mut self) -> Result<()> {
        if !self.on_grace_period() {
            return Err(Error::NotOnGracePeriod(self.stripe_id.clone()));
        }
        let cashier = Cashier::current()?;
        let mut options = Options::new();
        options.insert("cancel_at_period_end", false);
        match self.trial_ends_at {
            Some(trial_end) if self.on_trial() => {
                options.insert("trial_end", trial_end.timestamp())
            }
            _ => options.insert("trial_end", "now"),
        };
        let stripe = remote::update(&cashier, &self.stripe_id, &options).await?;

        let mut next = self.clone();
        next.stripe_status = stripe.status.clone();
        next.ends_at = None;
        next.write(&cashier).await?;
        *self = next;
        Ok(())
    }
}
