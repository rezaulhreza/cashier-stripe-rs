//! Changes to a subscription: behaviours and quantities.

use super::remote::{self, LATEST_INVOICE_SECRET};
use super::{PaymentBehaviour, ProrationBehaviour, Subscription};
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::options::Options;
use crate::time::now;

/// # Proration and payment behaviour
///
/// These setters change how Stripe handles the next changes made through
/// this value. They are not stored, so a subscription loaded again starts
/// with the defaults: [`ProrationBehaviour::CreateProrations`] and
/// [`PaymentBehaviour::DefaultIncomplete`]. They return the subscription, so
/// a change can follow: `subscription.no_prorate().swap("price_yearly")`.
impl Subscription {
    /// Does not prorate the next changes: [`ProrationBehaviour::None`].
    pub fn no_prorate(&mut self) -> &mut Self {
        self.set_proration_behaviour(ProrationBehaviour::None)
    }

    /// Prorates the next changes on the next invoice:
    /// [`ProrationBehaviour::CreateProrations`].
    pub fn prorate(&mut self) -> &mut Self {
        self.set_proration_behaviour(ProrationBehaviour::CreateProrations)
    }

    /// Prorates the next changes and invoices them at once:
    /// [`ProrationBehaviour::AlwaysInvoice`].
    pub fn always_invoice(&mut self) -> &mut Self {
        self.set_proration_behaviour(ProrationBehaviour::AlwaysInvoice)
    }

    /// Sets how Stripe prorates the next changes.
    pub fn set_proration_behaviour(&mut self, behaviour: ProrationBehaviour) -> &mut Self {
        self.proration_behaviour = behaviour;
        self
    }

    /// How Stripe prorates the next changes.
    #[must_use]
    pub fn proration_behaviour(&self) -> ProrationBehaviour {
        self.proration_behaviour
    }

    /// Leaves a failed payment of the next changes incomplete for the
    /// customer to complete: [`PaymentBehaviour::DefaultIncomplete`].
    pub fn default_incomplete(&mut self) -> &mut Self {
        self.set_payment_behaviour(PaymentBehaviour::DefaultIncomplete)
    }

    /// Makes the next changes even when their payment fails:
    /// [`PaymentBehaviour::AllowIncomplete`].
    pub fn allow_payment_failures(&mut self) -> &mut Self {
        self.set_payment_behaviour(PaymentBehaviour::AllowIncomplete)
    }

    /// Keeps the next changes pending until their payment succeeds:
    /// [`PaymentBehaviour::PendingIfIncomplete`].
    pub fn pending_if_payment_fails(&mut self) -> &mut Self {
        self.set_payment_behaviour(PaymentBehaviour::PendingIfIncomplete)
    }

    /// Rejects the next changes when their payment fails:
    /// [`PaymentBehaviour::ErrorIfIncomplete`]. Stripe then returns an error
    /// and nothing changes.
    pub fn error_if_payment_fails(&mut self) -> &mut Self {
        self.set_payment_behaviour(PaymentBehaviour::ErrorIfIncomplete)
    }

    /// Sets what Stripe does when the payment for the next changes fails.
    pub fn set_payment_behaviour(&mut self, behaviour: PaymentBehaviour) -> &mut Self {
        self.payment_behaviour = behaviour;
        self
    }

    /// What Stripe does when the payment for the next changes fails.
    #[must_use]
    pub fn payment_behaviour(&self) -> PaymentBehaviour {
        self.payment_behaviour
    }

    /// The `payment_behavior` and `proration_behavior` parameters.
    pub(crate) fn behaviour_options(&self) -> Options {
        let mut options = Options::new();
        options.insert("payment_behavior", self.payment_behaviour.as_str());
        options.insert("proration_behavior", self.proration_behaviour.as_str());
        options
    }
}

/// # Quantities
///
/// The methods without `_for` need a subscription with one price. The `_for`
/// methods change the item with the given price, through
/// [`SubscriptionItem`](super::SubscriptionItem). Each method sends the
/// change to Stripe first, then writes the store, then changes this value.
///
/// # Errors of the quantity methods
///
/// Every quantity method returns
/// [`Error::SubscriptionUpdateFailure`](crate::Error::SubscriptionUpdateFailure)
/// when the subscription is incomplete, and the methods without `_for` return
/// [`Error::PriceRequired`] when it has several prices, both before any
/// request. The `_for` methods return [`Error::SubscriptionItemNotFound`]
/// when no item has the price. All return [`Error::Stripe`] when Stripe
/// fails, [`Error::Store`] when the store fails,
/// [`Error::NotInitialised`] when there is no [`Cashier`], and
/// [`Error::IncompletePayment`] when the change leaves a payment incomplete.
impl Subscription {
    /// Adds `count` to the quantity.
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn increment_quantity(&mut self, count: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        self.guard_against_multiple_prices()?;
        let quantity = self.quantity.unwrap_or(0).saturating_add(count);
        self.update_quantity(quantity).await
    }

    /// Adds `count` to the quantity of the item with `price`.
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn increment_quantity_for(&mut self, price: &str, count: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        let mut item = self.find_item_or_fail(price)?.clone();
        item.increment_quantity(self, count).await
    }

    /// Adds `count` to the quantity and invoices the change at once. The
    /// proration behaviour stays [`ProrationBehaviour::AlwaysInvoice`].
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn increment_and_invoice(&mut self, count: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        self.always_invoice();
        self.increment_quantity(count).await
    }

    /// Adds `count` to the quantity of the item with `price` and invoices the
    /// change at once. The proration behaviour stays
    /// [`ProrationBehaviour::AlwaysInvoice`].
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn increment_and_invoice_for(&mut self, price: &str, count: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        self.always_invoice();
        self.increment_quantity_for(price, count).await
    }

    /// Subtracts `count` from the quantity. The quantity does not go below
    /// 1.
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn decrement_quantity(&mut self, count: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        self.guard_against_multiple_prices()?;
        let quantity = self.quantity.unwrap_or(0).saturating_sub(count).max(1);
        self.update_quantity(quantity).await
    }

    /// Subtracts `count` from the quantity of the item with `price`. The
    /// quantity does not go below 1.
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn decrement_quantity_for(&mut self, price: &str, count: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        let mut item = self.find_item_or_fail(price)?.clone();
        item.decrement_quantity(self, count).await
    }

    /// Sets the quantity.
    ///
    /// Sends `POST /subscriptions/{id}` with the new quantity on the only
    /// item, the payment and proration behaviour, and
    /// `expand[]=latest_invoice.confirmation_secret`. Then stores the status
    /// and the quantity on the subscription and on its item.
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods. Also returns
    /// [`Error::SubscriptionItemNotFound`] when the subscription has no
    /// stored item.
    pub async fn update_quantity(&mut self, quantity: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        self.guard_against_multiple_prices()?;
        let Some(item) = self.items.first() else {
            return Err(Error::SubscriptionItemNotFound(
                self.stripe_price.clone().unwrap_or_default(),
            ));
        };
        let cashier = Cashier::current()?;
        let mut options = self.behaviour_options();
        options.insert(
            "items",
            serde_json::json!([{ "id": item.stripe_id.as_str(), "quantity": quantity }]),
        );
        options.insert("expand", [LATEST_INVOICE_SECRET]);
        let stripe = remote::update(&cashier, &self.stripe_id, &options).await?;

        let (_, stored_quantity) = remote::single_price(&stripe);
        let mut next = self.clone();
        next.stripe_status = stripe.status.clone();
        next.quantity = stored_quantity;
        if let Some(item) = next.items.first_mut() {
            item.quantity = stored_quantity;
            item.updated_at = Some(now());
            cashier
                .store()
                .update_subscription_item(&item.to_record())
                .await?;
        }
        next.write(&cashier).await?;
        *self = next;
        Box::pin(self.handle_payment_failure(&cashier, None)).await
    }

    /// Sets the quantity of the item with `price`.
    ///
    /// # Errors
    ///
    /// See the errors of the quantity methods.
    pub async fn update_quantity_for(&mut self, price: &str, quantity: u64) -> Result<()> {
        self.guard_against_incomplete()?;
        let mut item = self.find_item_or_fail(price)?.clone();
        item.update_quantity(self, quantity).await
    }
}
