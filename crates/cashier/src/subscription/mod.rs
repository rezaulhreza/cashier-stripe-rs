//! Subscriptions and their items, as Cashier stores them.

mod behaviour;
mod item;

use chrono::{DateTime, Utc};
use stripe_shared::SubscriptionStatus;

pub use behaviour::{PaymentBehaviour, ProrationBehaviour};
pub use item::SubscriptionItem;

use crate::cashier::Cashier;
use crate::error::{Error, Result, SubscriptionUpdateFailureReason};
use crate::store::{self, BillableId, SubscriptionRecord};

/// A Stripe subscription of a billable, with its local state.
///
/// The fields hold one row of the `subscriptions` table and its items. The
/// state predicates, such as [`active`](Subscription::active) and
/// [`on_trial`](Subscription::on_trial), read only these fields and the
/// current time, so they need no request.
///
/// Get subscriptions from the methods of
/// [`ManagesSubscriptions`](crate::ManagesSubscriptions), or build one from a
/// store record with [`Subscription::from_record`].
#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    /// The primary key of the row.
    pub id: i64,
    /// The key of the billable that owns the subscription.
    pub billable_id: BillableId,
    /// The name the application gives the subscription, for example
    /// `"default"`.
    pub type_: String,
    /// The Stripe subscription ID.
    pub stripe_id: String,
    /// The status of the Stripe subscription.
    pub stripe_status: SubscriptionStatus,
    /// The Stripe price ID when the subscription has exactly one price, and
    /// `None` when it has several.
    pub stripe_price: Option<String>,
    /// The quantity when the subscription has exactly one price.
    pub quantity: Option<u64>,
    /// The end of the trial.
    pub trial_ends_at: Option<DateTime<Utc>>,
    /// The end of the subscription after it was cancelled.
    pub ends_at: Option<DateTime<Utc>>,
    /// When the row was created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the row was last changed.
    pub updated_at: Option<DateTime<Utc>>,
    /// The items: one for each price.
    pub items: Vec<SubscriptionItem>,
}

impl Subscription {
    /// Builds a subscription from a store record.
    #[must_use]
    pub fn from_record(record: SubscriptionRecord) -> Self {
        Self {
            id: record.id,
            billable_id: record.billable_id,
            type_: record.type_,
            stripe_id: record.stripe_id,
            stripe_status: record.stripe_status,
            stripe_price: record.stripe_price,
            quantity: record.quantity,
            trial_ends_at: record.trial_ends_at,
            ends_at: record.ends_at,
            created_at: record.created_at,
            updated_at: record.updated_at,
            items: record
                .items
                .into_iter()
                .map(SubscriptionItem::from)
                .collect(),
        }
    }

    /// Whether the subscription has several prices: `stripe_price` is `None`.
    #[must_use]
    pub fn has_multiple_prices(&self) -> bool {
        self.stripe_price.is_none()
    }

    /// Whether the subscription has exactly one price: `stripe_price` is set.
    #[must_use]
    pub fn has_single_price(&self) -> bool {
        !self.has_multiple_prices()
    }

    /// Whether an item of the subscription has the Stripe product.
    #[must_use]
    pub fn has_product(&self, product: &str) -> bool {
        self.items.iter().any(|item| item.stripe_product == product)
    }

    /// Whether the subscription has the Stripe price: in an item when it has
    /// several prices, or in `stripe_price` when it has one.
    #[must_use]
    pub fn has_price(&self, price: &str) -> bool {
        if self.has_multiple_prices() {
            self.items.iter().any(|item| item.stripe_price == price)
        } else {
            self.stripe_price.as_deref() == Some(price)
        }
    }

    /// The item with the Stripe price.
    ///
    /// # Errors
    ///
    /// Returns [`Error::SubscriptionItemNotFound`] when no item has the price.
    pub fn find_item_or_fail(&self, price: &str) -> Result<&SubscriptionItem> {
        self.items
            .iter()
            .find(|item| item.stripe_price == price)
            .ok_or_else(|| Error::SubscriptionItemNotFound(price.to_owned()))
    }

    /// Whether the subscription gives access: it is active, on trial, or on
    /// its grace period.
    ///
    /// Reads the deactivate settings like [`active`](Subscription::active).
    #[must_use]
    pub fn valid(&self) -> bool {
        self.active() || self.on_trial() || self.on_grace_period()
    }

    /// Whether the status is `incomplete`.
    #[must_use]
    pub fn incomplete(&self) -> bool {
        self.stripe_status == SubscriptionStatus::Incomplete
    }

    /// Whether the status is `past_due`.
    #[must_use]
    pub fn past_due(&self) -> bool {
        self.stripe_status == SubscriptionStatus::PastDue
    }

    /// Whether the subscription is active: it has not ended, and its status is
    /// not `incomplete_expired` or `unpaid`.
    ///
    /// A `past_due` or `incomplete` subscription is active only when the
    /// configuration keeps it active, with
    /// [`keep_past_due_subscriptions_active`](crate::CashierConfigBuilder::keep_past_due_subscriptions_active)
    /// or
    /// [`keep_incomplete_subscriptions_active`](crate::CashierConfigBuilder::keep_incomplete_subscriptions_active).
    /// The settings come from [`Cashier::current`]. Without a [`Cashier`],
    /// neither status is active.
    #[must_use]
    pub fn active(&self) -> bool {
        let (deactivate_past_due, deactivate_incomplete) = deactivate_settings();
        store::active(
            &self.stripe_status,
            self.ends_at,
            Utc::now(),
            deactivate_past_due,
            deactivate_incomplete,
        )
    }

    /// Whether the subscription renews: it is not on trial and not cancelled.
    #[must_use]
    pub fn recurring(&self) -> bool {
        store::recurring(self.trial_ends_at, self.ends_at, Utc::now())
    }

    /// Whether the subscription was cancelled: it has an end date.
    #[must_use]
    pub fn canceled(&self) -> bool {
        store::canceled(self.ends_at)
    }

    /// Whether the subscription has ended: it was cancelled and its end date
    /// has passed.
    #[must_use]
    pub fn ended(&self) -> bool {
        store::ended(self.ends_at, Utc::now())
    }

    /// Whether the trial ends in the future.
    #[must_use]
    pub fn on_trial(&self) -> bool {
        store::on_trial(self.trial_ends_at, Utc::now())
    }

    /// Whether the trial ended in the past.
    #[must_use]
    pub fn has_expired_trial(&self) -> bool {
        store::has_expired_trial(self.trial_ends_at, Utc::now())
    }

    /// Whether the subscription was cancelled and runs until its end date in
    /// the future.
    #[must_use]
    pub fn on_grace_period(&self) -> bool {
        store::on_grace_period(self.ends_at, Utc::now())
    }

    /// Whether a payment is incomplete: the status is `past_due` or
    /// `incomplete`.
    #[must_use]
    pub fn has_incomplete_payment(&self) -> bool {
        self.past_due() || self.incomplete()
    }

    /// Checks that the payment of the subscription is complete, before a
    /// change.
    ///
    /// # Errors
    ///
    /// Returns [`Error::SubscriptionUpdateFailure`] with
    /// [`SubscriptionUpdateFailureReason::Incomplete`] when the status is
    /// `incomplete`.
    pub fn guard_against_incomplete(&self) -> Result<()> {
        if self.incomplete() {
            return Err(self.update_failure(SubscriptionUpdateFailureReason::Incomplete));
        }
        Ok(())
    }

    /// Checks that the subscription has one price, for a call that has no
    /// price argument.
    ///
    /// # Errors
    ///
    /// Returns [`Error::PriceRequired`] when the subscription has several
    /// prices.
    pub fn guard_against_multiple_prices(&self) -> Result<()> {
        if self.has_multiple_prices() {
            return Err(Error::PriceRequired);
        }
        Ok(())
    }

    fn update_failure(&self, reason: SubscriptionUpdateFailureReason) -> Error {
        Error::SubscriptionUpdateFailure {
            subscription: self.stripe_id.clone(),
            reason,
        }
    }
}

/// The deactivate settings of the current [`Cashier`]: past due, then
/// incomplete. Both default to `true` when there is no instance.
pub(crate) fn deactivate_settings() -> (bool, bool) {
    Cashier::current().map_or((true, true), |cashier| {
        (
            cashier.config().deactivate_past_due(),
            cashier.config().deactivate_incomplete(),
        )
    })
}
