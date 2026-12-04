//! Changes to a subscription: behaviours, quantities and prices.

use serde_json::Value;
use stripe_client_core::StripeMethod;
use stripe_shared::{DeletedSubscriptionItem, SubscriptionItem as StripeItem};

use super::remote::{self, LATEST_INVOICE_SECRET};
use super::{IntoPrices, PaymentBehaviour, ProrationBehaviour, Subscription, SubscriptionItem};
use crate::cashier::Cashier;
use crate::error::{Error, Result, SubscriptionUpdateFailureReason};
use crate::options::Options;
use crate::store::NewSubscriptionItem;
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

/// # Prices
///
/// Swapping replaces the prices of the subscription. Adding and removing
/// change one price. Each method sends the change to Stripe first, then
/// writes the store, then changes this value.
///
/// A subscription does not hold its billable, so these methods send no tax
/// rates from [`Billable::price_tax_rates`](crate::Billable::price_tax_rates).
/// Pass `tax_rates` in the options, or call
/// [`sync_tax_rates`](Subscription::sync_tax_rates) after the change.
///
/// # Errors of the price methods
///
/// Every price method returns [`Error::Stripe`] when Stripe fails,
/// [`Error::Store`] when the store fails, [`Error::NotInitialised`] when
/// there is no [`Cashier`], and [`Error::IncompletePayment`] when the change
/// leaves a payment incomplete. The `# Errors` section of a method lists the
/// errors it returns before any request.
impl Subscription {
    /// Replaces the prices of the subscription with `prices`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`swap_with`](Subscription::swap_with).
    pub async fn swap(&mut self, prices: impl IntoPrices) -> Result<()> {
        let prices = prices
            .into_prices()
            .into_iter()
            .map(|price| (price, Options::new()));
        self.swap_with(prices, Options::new()).await
    }

    /// Replaces the prices of the subscription, with options for each price
    /// and for the subscription.
    ///
    /// Each entry of `prices` is a price ID and the options of its item, for
    /// example `{"quantity": 3}`. An item with a `price_data` option is sent
    /// without the price ID, which then only names the entry. When the
    /// subscription has one price and one price replaces it, the new item
    /// keeps the quantity unless its options set one.
    ///
    /// Fetches the Stripe subscription, then sends `POST /subscriptions/{id}`
    /// with the new items, the current items whose price is not in `prices`
    /// as deleted, the payment and proration behaviour,
    /// `cancel_at_period_end=false` (unless the payment behaviour is
    /// [`PaymentBehaviour::PendingIfIncomplete`]), and `options`. The trial
    /// end is kept while the subscription is on trial and is `now`
    /// otherwise; call [`skip_trial`](Subscription::skip_trial) first to end
    /// the trial. After
    /// [`anchor_billing_cycle_now`](Subscription::anchor_billing_cycle_now),
    /// `billing_cycle_anchor=now` is sent too. Then stores the status, the price, the quantity and the
    /// items, and clears `ends_at`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoPrices`] when `prices` is empty, and
    /// [`Error::SubscriptionUpdateFailure`] when the subscription is
    /// incomplete, both before any request. Also returns the errors of the
    /// price methods.
    pub async fn swap_with<I, P>(&mut self, prices: I, options: Options) -> Result<()>
    where
        I: IntoIterator<Item = (P, Options)>,
        P: Into<String>,
    {
        let prices: Vec<(String, Options)> = prices
            .into_iter()
            .map(|(price, options)| (price.into(), options))
            .collect();
        if prices.is_empty() {
            return Err(Error::NoPrices);
        }
        self.guard_against_incomplete()?;
        let cashier = Cashier::current()?;
        let payload = self.swap_payload(&cashier, prices, options).await?;
        let stripe = remote::update(&cashier, &self.stripe_id, &payload).await?;

        let (stripe_price, quantity) = remote::single_price(&stripe);
        let mut next = self.clone();
        next.stripe_status = stripe.status.clone();
        next.stripe_price = stripe_price;
        next.quantity = quantity;
        next.ends_at = None;
        next.write(&cashier).await?;
        next.items = sync_items(&cashier, next.id, &stripe.items.data).await?;
        *self = next;
        Box::pin(self.handle_payment_failure(&cashier, None)).await
    }

    /// The parameters of `POST /subscriptions/{id}` for a swap to `prices`,
    /// with `options` over them. Fetches the Stripe subscription to delete
    /// the items whose price is not in `prices`.
    pub(crate) async fn swap_payload(
        &self,
        cashier: &Cashier,
        prices: Vec<(String, Options)>,
        options: Options,
    ) -> Result<Options> {
        if prices.is_empty() {
            return Err(Error::NoPrices);
        }
        self.guard_against_incomplete()?;

        let single_swap = self.has_single_price() && prices.len() == 1;
        let mut items: Vec<(String, Options)> = prices
            .into_iter()
            .map(|(price, item_options)| {
                let mut item = Options::new();
                if !item_options.contains_key("price_data") {
                    item.insert("price", price.as_str());
                }
                if single_swap && let Some(quantity) = self.quantity {
                    item.insert("quantity", quantity);
                }
                (price, item_options.merged_over(item))
            })
            .collect();

        let current = remote::retrieve(cashier, &self.stripe_id, &[]).await?;
        let flexible = remote::is_flexible(&current);
        for stripe_item in &current.items.data {
            let price = stripe_item.price.id.as_str();
            if let Some((_, item)) = items.iter_mut().find(|(entry, _)| entry == price) {
                item.insert_default("id", stripe_item.id.as_str());
            } else {
                let mut deleted = Options::new();
                deleted.insert("id", stripe_item.id.as_str());
                deleted.insert("deleted", true);
                // Flexible billing keeps the usage of a deleted metered item.
                if remote::is_metered(&stripe_item.price) && !flexible {
                    deleted.insert("clear_usage", true);
                }
                items.push((price.to_owned(), deleted));
            }
        }

        let mut payload = self.behaviour_options();
        payload.insert(
            "items",
            items
                .into_iter()
                .map(|(_, item)| Value::Object(item.into_iter().collect()))
                .collect::<Vec<_>>(),
        );
        payload.insert("expand", [LATEST_INVOICE_SECRET]);
        if self.payment_behaviour != PaymentBehaviour::PendingIfIncomplete {
            payload.insert("cancel_at_period_end", false);
        }
        let mut payload = options.merged_over(payload);
        self.apply_trial_and_anchor(&mut payload);
        Ok(payload)
    }

    /// Swaps the prices like [`swap`](Subscription::swap) and invoices the
    /// change at once. The proration behaviour stays
    /// [`ProrationBehaviour::AlwaysInvoice`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`swap_with`](Subscription::swap_with).
    pub async fn swap_and_invoice(&mut self, prices: impl IntoPrices) -> Result<()> {
        self.always_invoice();
        self.swap(prices).await
    }

    /// Swaps the prices like [`swap_with`](Subscription::swap_with) and
    /// invoices the change at once. The proration behaviour stays
    /// [`ProrationBehaviour::AlwaysInvoice`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`swap_with`](Subscription::swap_with).
    pub async fn swap_and_invoice_with<I, P>(&mut self, prices: I, options: Options) -> Result<()>
    where
        I: IntoIterator<Item = (P, Options)>,
        P: Into<String>,
    {
        self.always_invoice();
        self.swap_with(prices, options).await
    }

    /// Adds a price to the subscription.
    ///
    /// Fetches the price (and its billing meter when it has one), then sends
    /// `POST /subscription_items` with the subscription, the price, the
    /// quantity when it is `Some`, the payment and proration behaviour, and
    /// `options`. Stores the new item and the status. A subscription that had
    /// one price now has several, so `stripe_price` and `quantity` become
    /// `None`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::SubscriptionUpdateFailure`] when the subscription is
    /// incomplete or already has the price, before any request. Also returns
    /// the errors of the price methods.
    pub async fn add_price(
        &mut self,
        price: &str,
        quantity: Option<u64>,
        options: Options,
    ) -> Result<()> {
        self.guard_against_incomplete()?;
        if self.items.iter().any(|item| item.stripe_price == price) {
            return Err(Error::SubscriptionUpdateFailure {
                subscription: self.stripe_id.clone(),
                reason: SubscriptionUpdateFailureReason::DuplicatePrice(price.to_owned()),
            });
        }
        let cashier = Cashier::current()?;
        let stripe_price = remote::price(&cashier, price).await?;
        let (meter_id, meter_event_name) = remote::meter_of(&cashier, &stripe_price).await?;

        let mut payload = self.behaviour_options();
        payload.insert("subscription", self.stripe_id.as_str());
        payload.insert("price", price);
        if let Some(quantity) = quantity {
            payload.insert("quantity", quantity);
        }
        let payload = options.merged_over(payload);
        let stripe_item: Box<StripeItem> = Box::new(
            Box::pin(cashier.request(StripeMethod::Post, "/subscription_items", &payload)).await?,
        );
        let new = NewSubscriptionItem {
            stripe_id: stripe_item.id.to_string(),
            stripe_product: stripe_item.price.product.id().to_string(),
            stripe_price: stripe_item.price.id.to_string(),
            meter_id,
            quantity: stripe_item.quantity,
            meter_event_name,
        };
        let record = cashier
            .store()
            .upsert_subscription_item(self.id, &new)
            .await?;

        let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
        let mut next = self.clone();
        next.items.push(SubscriptionItem::from(record));
        if next.has_single_price() {
            next.stripe_price = None;
            next.quantity = None;
        }
        next.stripe_status = stripe.status.clone();
        next.write(&cashier).await?;
        *self = next;
        Box::pin(self.handle_payment_failure(&cashier, None)).await
    }

    /// Adds a price like [`add_price`](Subscription::add_price) and invoices
    /// the change at once. The proration behaviour stays
    /// [`ProrationBehaviour::AlwaysInvoice`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`add_price`](Subscription::add_price).
    pub async fn add_price_and_invoice(
        &mut self,
        price: &str,
        quantity: Option<u64>,
        options: Options,
    ) -> Result<()> {
        self.always_invoice();
        self.add_price(price, quantity, options).await
    }

    /// Adds a metered price: a price without quantity.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`add_price`](Subscription::add_price).
    pub async fn add_metered_price(&mut self, price: &str, options: Options) -> Result<()> {
        self.add_price(price, None, options).await
    }

    /// Adds a metered price and invoices the change at once.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`add_price`](Subscription::add_price).
    pub async fn add_metered_price_and_invoice(
        &mut self,
        price: &str,
        options: Options,
    ) -> Result<()> {
        self.guard_against_incomplete()?;
        self.add_price_and_invoice(price, None, options).await
    }

    /// Removes a price from a subscription with several prices.
    ///
    /// Fetches the item, then sends `DELETE /subscription_items/{id}` with
    /// the proration behaviour, and `clear_usage=true` for a metered price on
    /// classic billing. Deletes the stored item. When one price is left, it
    /// becomes `stripe_price` and its quantity becomes `quantity`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::SubscriptionUpdateFailure`] when the subscription has
    /// one price, and [`Error::SubscriptionItemNotFound`] when no item has
    /// the price, both before any request. Also returns the errors of the
    /// price methods.
    pub async fn remove_price(&mut self, price: &str) -> Result<()> {
        if self.has_single_price() {
            return Err(Error::SubscriptionUpdateFailure {
                subscription: self.stripe_id.clone(),
                reason: SubscriptionUpdateFailureReason::CannotDeleteLastItem,
            });
        }
        let item = self.find_item_or_fail(price)?.clone();
        let cashier = Cashier::current()?;
        let stripe_item = remote::retrieve_item(&cashier, &item.stripe_id).await?;

        let mut payload = Options::new();
        if remote::is_metered(&stripe_item.price) && !self.uses_flexible_billing().await? {
            payload.insert("clear_usage", true);
        }
        payload.insert("proration_behavior", self.proration_behaviour.as_str());
        let path = remote::item_path(&item.stripe_id)?;
        let _: DeletedSubscriptionItem = cashier
            .request(StripeMethod::Delete, &path, &payload)
            .await?;

        let mut next = self.clone();
        next.items.retain(|kept| kept.id != item.id);
        let keep: Vec<&str> = next
            .items
            .iter()
            .map(|kept| kept.stripe_id.as_str())
            .collect();
        cashier
            .store()
            .delete_subscription_items(next.id, &keep)
            .await?;
        if next.items.len() < 2 {
            let only = next
                .items
                .first()
                .map(|only| (only.stripe_price.clone(), only.quantity));
            if let Some((stripe_price, quantity)) = only {
                next.stripe_price = Some(stripe_price);
                next.quantity = quantity;
            }
            next.write(&cashier).await?;
        }
        *self = next;
        Ok(())
    }

    /// Whether the Stripe subscription uses flexible billing.
    ///
    /// Fetches the Stripe subscription.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_subscription`](Subscription::as_stripe_subscription).
    pub async fn uses_flexible_billing(&self) -> Result<bool> {
        let cashier = Cashier::current()?;
        let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
        Ok(remote::is_flexible(&stripe))
    }

    /// Clears the trial end of this value, so the next change ends the trial
    /// at once. The store changes with that change.
    pub fn skip_trial(&mut self) -> &mut Self {
        self.trial_ends_at = None;
        self
    }

    /// Sets the trial end of a change (kept while on trial, `now`
    /// otherwise) and the billing cycle anchor when one was asked for.
    fn apply_trial_and_anchor(&self, payload: &mut Options) {
        if self.anchor_billing_cycle_now {
            payload.insert("billing_cycle_anchor", "now");
        }
        match self.trial_ends_at {
            Some(trial_end) if self.on_trial() => {
                payload.insert("trial_end", trial_end.timestamp())
            }
            _ => payload.insert("trial_end", "now"),
        };
    }
}

/// Stores the items of a Stripe subscription for the subscription row
/// `subscription_id`, deletes the stored items that Stripe no longer has,
/// and returns the stored items in the order they were created.
async fn sync_items(
    cashier: &Cashier,
    subscription_id: i64,
    stripe_items: &[StripeItem],
) -> Result<Vec<SubscriptionItem>> {
    let mut items = Vec::with_capacity(stripe_items.len());
    for stripe_item in stripe_items {
        let new = remote::new_item(cashier, stripe_item).await?;
        let record = cashier
            .store()
            .upsert_subscription_item(subscription_id, &new)
            .await?;
        items.push(SubscriptionItem::from(record));
    }
    let keep: Vec<&str> = items.iter().map(|item| item.stripe_id.as_str()).collect();
    cashier
        .store()
        .delete_subscription_items(subscription_id, &keep)
        .await?;
    items.sort_by_key(|item| item.id);
    Ok(items)
}
