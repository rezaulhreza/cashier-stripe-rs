//! The subscriptions of a billable.

use std::future::Future;

use chrono::{DateTime, Utc};

use super::Billable;
use crate::cashier::Cashier;
use crate::error::Result;
use crate::store::{self, SubscriptionQuery};
use crate::subscription::{IntoPrices, Subscription, SubscriptionBuilder};

/// Creates and checks the subscriptions of a billable.
///
/// Every type that implements [`Billable`] has these methods. They read the
/// subscriptions from the [`Store`](crate::store::Store) of the [`Cashier`]
/// that [`Cashier::current`] returns, and send no request to Stripe.
///
/// A billable can have several subscriptions of one type, for example after
/// a cancelled one was replaced. The methods that take a type use the newest
/// subscription of that type.
///
/// # Errors shared by the async methods
///
/// Every async method returns [`Error::NotInitialised`](crate::Error::NotInitialised)
/// when there is no [`Cashier`] for the current code, and
/// [`Error::Store`](crate::Error::Store) when the store fails.
///
/// ```no_run
/// use cashier::prelude::*;
///
/// #[derive(Billable)]
/// struct User {
///     id: i64,
///     email: String,
///     stripe_id: Option<String>,
/// }
///
/// # async fn run(user: &mut User) -> Result<()> {
/// user.new_subscription("default", "price_monthly")
///     .trial_days(14)
///     .create(Some("pm_card_visa"))
///     .await?;
///
/// if user.subscribed("default").await? {
///     println!("welcome back");
/// }
/// # Ok(())
/// # }
/// ```
pub trait ManagesSubscriptions: Billable {
    /// Starts a new subscription of `type_`, for example `"default"`, with
    /// `prices`. Finish it with a method of [`SubscriptionBuilder`].
    fn new_subscription(
        &mut self,
        type_: &str,
        prices: impl IntoPrices,
    ) -> SubscriptionBuilder<'_, Self>
    where
        Self: Sized;

    /// The newest subscription of `type_`, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn subscription(
        &self,
        type_: &str,
    ) -> impl Future<Output = Result<Option<Subscription>>> + Send;

    /// Every subscription of the billable, newest first.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn subscriptions(&self) -> impl Future<Output = Result<Vec<Subscription>>> + Send;

    /// Whether the newest subscription of `type_` is
    /// [valid](Subscription::valid): active, on trial or on its grace period.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn subscribed(&self, type_: &str) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the billable is on a trial: its generic trial runs, or the
    /// newest subscription of `type_` is on trial.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn on_trial(&self, type_: &str) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the newest subscription of `type_` is on trial and has
    /// `price`. The generic trial does not count.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn on_trial_for_price(
        &self,
        type_: &str,
        price: &str,
    ) -> impl Future<Output = Result<bool>> + Send;

    /// Whether a trial has ended: the generic trial of the billable, or the
    /// trial of the newest subscription of `type_`.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn has_expired_trial(&self, type_: &str) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the trial of the newest subscription of `type_` has ended and
    /// the subscription has `price`. The generic trial does not count.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn has_expired_trial_for_price(
        &self,
        type_: &str,
        price: &str,
    ) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the generic trial runs: [`Billable::trial_ends_at`] is in the
    /// future. A generic trial needs no subscription.
    fn on_generic_trial(&self) -> bool;

    /// Whether the generic trial has ended: [`Billable::trial_ends_at`] is in
    /// the past.
    fn has_expired_generic_trial(&self) -> bool;

    /// The end of the trial: the generic trial end while the generic trial
    /// runs, else the trial end of the newest subscription of `type_`, else
    /// the generic trial end.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn trial_ends_at_for(
        &self,
        type_: &str,
    ) -> impl Future<Output = Result<Option<DateTime<Utc>>>> + Send;

    /// Whether the newest subscription of `type_` has an incomplete payment.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn has_incomplete_payment(&self, type_: &str) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the newest subscription of `type_` is valid and has one of
    /// `products`.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn subscribed_to_product(
        &self,
        products: &[&str],
        type_: &str,
    ) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the newest subscription of `type_` is valid and has one of
    /// `prices`.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn subscribed_to_price(
        &self,
        prices: &[&str],
        type_: &str,
    ) -> impl Future<Output = Result<bool>> + Send;

    /// Whether any valid subscription of the billable has `product`.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn on_product(&self, product: &str) -> impl Future<Output = Result<bool>> + Send;

    /// Whether any valid subscription of the billable has `price`.
    ///
    /// # Errors
    ///
    /// Returns the errors shared by the async methods.
    fn on_price(&self, price: &str) -> impl Future<Output = Result<bool>> + Send;
}

impl<T: Billable> ManagesSubscriptions for T {
    fn new_subscription(
        &mut self,
        type_: &str,
        prices: impl IntoPrices,
    ) -> SubscriptionBuilder<'_, Self> {
        SubscriptionBuilder::new(self, type_, prices)
    }

    async fn subscription(&self, type_: &str) -> Result<Option<Subscription>> {
        let query = SubscriptionQuery::new()
            .billable(self.billable_id())
            .type_(type_);
        let found = Cashier::current()?.store().subscriptions(&query).await?;
        Ok(found.into_iter().next().map(Subscription::from_record))
    }

    async fn subscriptions(&self) -> Result<Vec<Subscription>> {
        let query = SubscriptionQuery::new().billable(self.billable_id());
        let found = Cashier::current()?.store().subscriptions(&query).await?;
        Ok(found.into_iter().map(Subscription::from_record).collect())
    }

    async fn subscribed(&self, type_: &str) -> Result<bool> {
        Ok(self
            .subscription(type_)
            .await?
            .is_some_and(|subscription| subscription.valid()))
    }

    async fn on_trial(&self, type_: &str) -> Result<bool> {
        if self.on_generic_trial() {
            return Ok(true);
        }
        Ok(self
            .subscription(type_)
            .await?
            .is_some_and(|subscription| subscription.on_trial()))
    }

    async fn on_trial_for_price(&self, type_: &str, price: &str) -> Result<bool> {
        Ok(self
            .subscription(type_)
            .await?
            .is_some_and(|subscription| subscription.on_trial() && subscription.has_price(price)))
    }

    async fn has_expired_trial(&self, type_: &str) -> Result<bool> {
        if self.has_expired_generic_trial() {
            return Ok(true);
        }
        Ok(self
            .subscription(type_)
            .await?
            .is_some_and(|subscription| subscription.has_expired_trial()))
    }

    async fn has_expired_trial_for_price(&self, type_: &str, price: &str) -> Result<bool> {
        Ok(self.subscription(type_).await?.is_some_and(|subscription| {
            subscription.has_expired_trial() && subscription.has_price(price)
        }))
    }

    fn on_generic_trial(&self) -> bool {
        store::on_trial(self.trial_ends_at(), Utc::now())
    }

    fn has_expired_generic_trial(&self) -> bool {
        store::has_expired_trial(self.trial_ends_at(), Utc::now())
    }

    async fn trial_ends_at_for(&self, type_: &str) -> Result<Option<DateTime<Utc>>> {
        if self.on_generic_trial() {
            return Ok(self.trial_ends_at());
        }
        Ok(match self.subscription(type_).await? {
            Some(subscription) => subscription.trial_ends_at,
            None => self.trial_ends_at(),
        })
    }

    async fn has_incomplete_payment(&self, type_: &str) -> Result<bool> {
        Ok(self
            .subscription(type_)
            .await?
            .is_some_and(|subscription| subscription.has_incomplete_payment()))
    }

    async fn subscribed_to_product(&self, products: &[&str], type_: &str) -> Result<bool> {
        Ok(self.subscription(type_).await?.is_some_and(|subscription| {
            subscription.valid()
                && products
                    .iter()
                    .any(|product| subscription.has_product(product))
        }))
    }

    async fn subscribed_to_price(&self, prices: &[&str], type_: &str) -> Result<bool> {
        Ok(self.subscription(type_).await?.is_some_and(|subscription| {
            subscription.valid() && prices.iter().any(|price| subscription.has_price(price))
        }))
    }

    async fn on_product(&self, product: &str) -> Result<bool> {
        Ok(self
            .subscriptions()
            .await?
            .iter()
            .any(|subscription| subscription.valid() && subscription.has_product(product)))
    }

    async fn on_price(&self, price: &str) -> Result<bool> {
        Ok(self
            .subscriptions()
            .await?
            .iter()
            .any(|subscription| subscription.valid() && subscription.has_price(price)))
    }
}
