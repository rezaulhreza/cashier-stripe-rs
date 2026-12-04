//! Creating subscriptions.

use std::any::type_name;
use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value};
use stripe_client_core::StripeMethod;

use super::remote::{self, LATEST_INVOICE_SECRET};
use super::{PaymentBehaviour, ProrationBehaviour, Subscription};
use crate::billable::{Billable, ManagesCustomer, ManagesPaymentMethods};
use crate::cashier::Cashier;
use crate::checkout::{Checkout, CheckoutBuilder, merge_deep};
use crate::error::{Error, Result};
use crate::options::Options;
use crate::store::{NewSubscription, StoreError};
use crate::time::now;

/// One or more Stripe price IDs.
///
/// Implemented for `&str`, `String`, `&[&str]`, `[&str; N]`, `Vec<&str>` and
/// `Vec<String>`, so a call takes one price or a list.
pub trait IntoPrices {
    /// The price IDs, in order.
    fn into_prices(self) -> Vec<String>;
}

impl IntoPrices for &str {
    fn into_prices(self) -> Vec<String> {
        vec![self.to_owned()]
    }
}

impl IntoPrices for String {
    fn into_prices(self) -> Vec<String> {
        vec![self]
    }
}

impl IntoPrices for &[&str] {
    fn into_prices(self) -> Vec<String> {
        self.iter().map(|price| (*price).to_owned()).collect()
    }
}

impl<const N: usize> IntoPrices for [&str; N] {
    fn into_prices(self) -> Vec<String> {
        self.iter().map(|price| (*price).to_owned()).collect()
    }
}

impl IntoPrices for Vec<&str> {
    fn into_prices(self) -> Vec<String> {
        self.into_iter().map(str::to_owned).collect()
    }
}

impl IntoPrices for Vec<String> {
    fn into_prices(self) -> Vec<String> {
        self
    }
}

/// A builder mistake that the finishers report before any request.
#[derive(Debug, Clone, Copy)]
enum Mistake {
    /// `quantity` without a price on a builder with no price.
    NoPrices,
    /// `quantity` without a price on a builder with several prices.
    PriceRequired,
}

/// Builds and creates a new subscription for a billable.
///
/// Get one from
/// [`ManagesSubscriptions::new_subscription`](crate::ManagesSubscriptions::new_subscription)
/// or [`SubscriptionBuilder::new`]. Set prices, a trial and the other options,
/// then call a finisher: [`create`](SubscriptionBuilder::create) charges the
/// customer at once, [`add`](SubscriptionBuilder::add) uses the payment method
/// that the Stripe customer already has, and
/// [`create_and_send_invoice`](SubscriptionBuilder::create_and_send_invoice)
/// sends an invoice.
///
/// ```no_run
/// use cashier::prelude::*;
///
/// # async fn run(user: &mut impl Billable) -> Result<()> {
/// let subscription = user
///     .new_subscription("default", "price_monthly")
///     .trial_days(14)
///     .create(Some("pm_card_visa"))
///     .await?;
/// assert!(subscription.on_trial());
/// # Ok(())
/// # }
/// ```
pub struct SubscriptionBuilder<'a, B: Billable> {
    owner: &'a mut B,
    type_: String,
    /// The item parameters, one for each price, in the order added.
    items: Vec<(String, Options)>,
    trial_expires: Option<DateTime<Utc>>,
    skip_trial: bool,
    billing_cycle_anchor: Option<DateTime<Utc>>,
    metadata: BTreeMap<String, String>,
    coupon: Option<String>,
    promotion_code: Option<String>,
    /// The promotion code field and tax ID collection of a checkout.
    checkout_settings: CheckoutBuilder,
    customer_ip_address: Option<String>,
    estimation_billing_address: Map<String, Value>,
    proration_behaviour: ProrationBehaviour,
    payment_behaviour: PaymentBehaviour,
    confirm_incomplete_payment: bool,
    payment_confirmation_options: Options,
    mistake: Option<Mistake>,
}

// The owner is left out: it is the application's type and need not be
// `Debug`.
impl<B: Billable> fmt::Debug for SubscriptionBuilder<'_, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubscriptionBuilder")
            .field("owner", &type_name::<B>())
            .field("type_", &self.type_)
            .field("items", &self.items)
            .field("trial_expires", &self.trial_expires)
            .field("skip_trial", &self.skip_trial)
            .field("billing_cycle_anchor", &self.billing_cycle_anchor)
            .field("proration_behaviour", &self.proration_behaviour)
            .field("payment_behaviour", &self.payment_behaviour)
            .finish_non_exhaustive()
    }
}

impl<'a, B: Billable> SubscriptionBuilder<'a, B> {
    /// Starts a subscription of `type_`, for example `"default"`, with
    /// `prices`, each with quantity 1.
    pub fn new(owner: &'a mut B, type_: impl Into<String>, prices: impl IntoPrices) -> Self {
        let mut builder = Self {
            owner,
            type_: type_.into(),
            items: Vec::new(),
            trial_expires: None,
            skip_trial: false,
            billing_cycle_anchor: None,
            metadata: BTreeMap::new(),
            coupon: None,
            promotion_code: None,
            checkout_settings: CheckoutBuilder::new(),
            customer_ip_address: None,
            estimation_billing_address: Map::new(),
            proration_behaviour: ProrationBehaviour::default(),
            payment_behaviour: PaymentBehaviour::default(),
            confirm_incomplete_payment: true,
            payment_confirmation_options: Options::new(),
            mistake: None,
        };
        for price in prices.into_prices() {
            builder = builder.price(price);
        }
        builder
    }

    /// Adds a price with quantity 1, or sets the quantity of a price that the
    /// builder has to 1.
    #[must_use]
    pub fn price(self, price: impl Into<String>) -> Self {
        self.price_with_quantity(price, Some(1))
    }

    /// Adds a price with a quantity, or replaces the quantity of a price that
    /// the builder has. `None` sends no quantity, as a metered price needs.
    ///
    /// The tax rates that [`Billable::price_tax_rates`] gives for the price go
    /// with it.
    #[must_use]
    pub fn price_with_quantity(mut self, price: impl Into<String>, quantity: Option<u64>) -> Self {
        let price = price.into();
        let mut item = Options::new();
        item.insert("price", price.as_str());
        if let Some(quantity) = quantity {
            item.insert("quantity", quantity);
        }
        if let Some(rates) = self.owner.price_tax_rates().remove(&price)
            && !rates.is_empty()
        {
            item.insert("tax_rates", rates);
        }
        match self
            .items
            .iter_mut()
            .find(|(existing, _)| *existing == price)
        {
            Some(entry) => entry.1 = item,
            None => self.items.push((price, item)),
        }
        self
    }

    /// Adds a metered price: a price without quantity.
    #[must_use]
    pub fn metered_price(self, price: impl Into<String>) -> Self {
        self.price_with_quantity(price, None)
    }

    /// Sets the quantity of the only price of the builder.
    ///
    /// With no price or with several prices, the finishers return
    /// [`Error::NoPrices`] or [`Error::PriceRequired`]. Use
    /// [`quantity_for`](SubscriptionBuilder::quantity_for) to name the price.
    #[must_use]
    pub fn quantity(mut self, quantity: Option<u64>) -> Self {
        match self.items.as_slice() {
            [(price, _)] => {
                let price = price.clone();
                self.price_with_quantity(price, quantity)
            }
            [] => {
                self.mistake = Some(Mistake::NoPrices);
                self
            }
            _ => {
                self.mistake = Some(Mistake::PriceRequired);
                self
            }
        }
    }

    /// Sets the quantity of a price, and adds the price when the builder does
    /// not have it.
    #[must_use]
    pub fn quantity_for(self, price: impl Into<String>, quantity: Option<u64>) -> Self {
        self.price_with_quantity(price, quantity)
    }

    /// Starts the subscription with a trial of `days` days from now.
    #[must_use]
    pub fn trial_days(mut self, days: u32) -> Self {
        self.trial_expires = Some(now() + Duration::days(i64::from(days)));
        self
    }

    /// Starts the subscription with a trial that ends at `ends_at`.
    #[must_use]
    pub fn trial_until(mut self, ends_at: DateTime<Utc>) -> Self {
        self.trial_expires = Some(ends_at);
        self
    }

    /// Starts the subscription without a trial, even when the price has trial
    /// days. Sends `trial_end=now`.
    #[must_use]
    pub fn skip_trial(mut self) -> Self {
        self.skip_trial = true;
        self
    }

    /// Sets the date that the billing cycle is anchored on.
    #[must_use]
    pub fn anchor_billing_cycle_on(mut self, at: DateTime<Utc>) -> Self {
        self.billing_cycle_anchor = Some(at);
        self
    }

    /// Sets the metadata of the Stripe subscription.
    #[must_use]
    pub fn with_metadata(mut self, metadata: BTreeMap<String, String>) -> Self {
        self.metadata = metadata;
        self
    }

    /// Applies a Stripe coupon to the subscription.
    #[must_use]
    pub fn with_coupon(mut self, coupon: impl Into<String>) -> Self {
        self.coupon = Some(coupon.into());
        self
    }

    /// Applies a Stripe promotion code, by its ID, to the subscription.
    #[must_use]
    pub fn with_promotion_code(mut self, promotion_code: impl Into<String>) -> Self {
        self.promotion_code = Some(promotion_code.into());
        self
    }

    /// Shows a field for a promotion code in the Checkout session of
    /// [`checkout`](SubscriptionBuilder::checkout).
    #[must_use]
    pub fn allow_promotion_codes(mut self) -> Self {
        self.checkout_settings = self.checkout_settings.allow_promotion_codes();
        self
    }

    /// Asks the customer for a tax ID in the Checkout session of
    /// [`checkout`](SubscriptionBuilder::checkout).
    #[must_use]
    pub fn collect_tax_ids(mut self) -> Self {
        self.checkout_settings = self.checkout_settings.collect_tax_ids();
        self
    }

    /// Sends the IP address of the customer for automatic tax.
    #[must_use]
    pub fn with_tax_ip_address(mut self, ip_address: impl Into<String>) -> Self {
        self.customer_ip_address = Some(ip_address.into());
        self
    }

    /// Sends an address that estimates the location of the customer for
    /// automatic tax.
    #[must_use]
    pub fn with_tax_address(
        mut self,
        country: impl Into<String>,
        postal_code: Option<&str>,
        state: Option<&str>,
    ) -> Self {
        let mut address = Map::new();
        address.insert("country".to_owned(), country.into().into());
        if let Some(postal_code) = postal_code {
            address.insert("postal_code".to_owned(), postal_code.into());
        }
        if let Some(state) = state {
            address.insert("state".to_owned(), state.into());
        }
        self.estimation_billing_address = address;
        self
    }

    /// Leaves a failed first payment incomplete for the customer to complete:
    /// [`PaymentBehaviour::DefaultIncomplete`]. This is the default.
    #[must_use]
    pub fn default_incomplete(self) -> Self {
        self.set_payment_behaviour(PaymentBehaviour::DefaultIncomplete)
    }

    /// Creates the subscription even when the first payment fails:
    /// [`PaymentBehaviour::AllowIncomplete`].
    #[must_use]
    pub fn allow_payment_failures(self) -> Self {
        self.set_payment_behaviour(PaymentBehaviour::AllowIncomplete)
    }

    /// Uses [`PaymentBehaviour::PendingIfIncomplete`].
    #[must_use]
    pub fn pending_if_payment_fails(self) -> Self {
        self.set_payment_behaviour(PaymentBehaviour::PendingIfIncomplete)
    }

    /// Fails the creation when the first payment fails:
    /// [`PaymentBehaviour::ErrorIfIncomplete`].
    #[must_use]
    pub fn error_if_payment_fails(self) -> Self {
        self.set_payment_behaviour(PaymentBehaviour::ErrorIfIncomplete)
    }

    /// Sets the payment behaviour of the creation.
    #[must_use]
    pub fn set_payment_behaviour(mut self, behaviour: PaymentBehaviour) -> Self {
        self.payment_behaviour = behaviour;
        self
    }

    /// Does not prorate: [`ProrationBehaviour::None`].
    #[must_use]
    pub fn no_prorate(self) -> Self {
        self.set_proration_behaviour(ProrationBehaviour::None)
    }

    /// Prorates: [`ProrationBehaviour::CreateProrations`]. This is the
    /// default.
    #[must_use]
    pub fn prorate(self) -> Self {
        self.set_proration_behaviour(ProrationBehaviour::CreateProrations)
    }

    /// Prorates and invoices at once: [`ProrationBehaviour::AlwaysInvoice`].
    #[must_use]
    pub fn always_invoice(self) -> Self {
        self.set_proration_behaviour(ProrationBehaviour::AlwaysInvoice)
    }

    /// Sets the proration behaviour of the creation.
    #[must_use]
    pub fn set_proration_behaviour(mut self, behaviour: ProrationBehaviour) -> Self {
        self.proration_behaviour = behaviour;
        self
    }

    /// Returns the new subscription even when its first payment is
    /// incomplete, without [`Error::IncompletePayment`].
    #[must_use]
    pub fn ignore_incomplete_payments(mut self) -> Self {
        self.confirm_incomplete_payment = false;
        self
    }

    /// Sets the options of the payment confirmation that the creation sends
    /// when the first payment needs one, for example a `return_url`.
    #[must_use]
    pub fn with_payment_confirmation_options(mut self, options: Options) -> Self {
        self.payment_confirmation_options = options;
        self
    }

    /// Creates the subscription with the payment method that the Stripe
    /// customer has.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`create`](SubscriptionBuilder::create).
    pub async fn add(self) -> Result<Subscription> {
        self.create_with(None, Options::new(), Options::new()).await
    }

    /// Creates the subscription like [`add`](SubscriptionBuilder::add), with
    /// options for the Stripe customer and the Stripe subscription.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`create`](SubscriptionBuilder::create).
    pub async fn add_with(
        self,
        customer_options: Options,
        subscription_options: Options,
    ) -> Result<Subscription> {
        self.create_with(None, customer_options, subscription_options)
            .await
    }

    /// Creates the subscription in Stripe and stores it.
    ///
    /// Creates the Stripe customer first when the billable has none. With a
    /// `payment_method`, makes it the default payment method of the Stripe
    /// customer, as
    /// [`update_default_payment_method`](crate::ManagesPaymentMethods::update_default_payment_method)
    /// does. Then sends `POST /subscriptions` and stores the subscription
    /// and its items. When the store already has the Stripe subscription, the
    /// stored subscription is returned.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoPrices`] or [`Error::PriceRequired`] for a builder
    /// without prices or with a quantity that names no price, before any
    /// request. Returns [`Error::Stripe`] when Stripe fails and
    /// [`Error::Store`] when the store fails. Returns
    /// [`Error::IncompletePayment`] when the first payment is incomplete,
    /// after the subscription is stored, unless
    /// [`ignore_incomplete_payments`](SubscriptionBuilder::ignore_incomplete_payments)
    /// was called. Also returns the errors of
    /// [`ManagesCustomer::create_or_get_stripe_customer`].
    pub async fn create(self, payment_method: Option<&str>) -> Result<Subscription> {
        self.create_with(payment_method, Options::new(), Options::new())
            .await
    }

    /// Creates the subscription like [`create`](SubscriptionBuilder::create),
    /// with options for the Stripe customer and the Stripe subscription. A
    /// value in `subscription_options` replaces the value that the builder
    /// would send.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`create`](SubscriptionBuilder::create).
    pub async fn create_with(
        self,
        payment_method: Option<&str>,
        customer_options: Options,
        subscription_options: Options,
    ) -> Result<Subscription> {
        match self.mistake {
            Some(Mistake::NoPrices) => return Err(Error::NoPrices),
            Some(Mistake::PriceRequired) => return Err(Error::PriceRequired),
            None if self.items.is_empty() => return Err(Error::NoPrices),
            None => {}
        }
        let cashier = Cashier::current()?;
        // The customer and payment method futures hold large Stripe objects,
        // so they live on the heap to keep this future small.
        let customer = Box::pin(self.owner.create_or_get_stripe_customer(customer_options))
            .await?
            .id
            .to_string();
        if let Some(payment_method) = payment_method {
            Box::pin(self.owner.update_default_payment_method(payment_method)).await?;
        }

        let params = subscription_options.merged_over(self.payload(&cashier, &customer));
        let stripe: Box<stripe_shared::Subscription> = Box::new(
            Box::pin(cashier.request(StripeMethod::Post, "/subscriptions", &params)).await?,
        );
        let mut subscription = self.store(&cashier, &stripe).await?;
        subscription.confirm_incomplete_payment = self.confirm_incomplete_payment;
        subscription.payment_confirmation_options = self.payment_confirmation_options;
        Box::pin(subscription.handle_payment_failure(&cashier, payment_method)).await?;
        Ok(subscription)
    }

    /// Creates the subscription and has Stripe email an invoice for it.
    ///
    /// Sends `collection_method=send_invoice`, and `days_until_due=30` unless
    /// `subscription_options` sets another value.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`create`](SubscriptionBuilder::create).
    pub async fn create_and_send_invoice(
        self,
        customer_options: Options,
        subscription_options: Options,
    ) -> Result<Subscription> {
        let mut defaults = Options::new();
        defaults.insert("days_until_due", 30);
        let mut options = subscription_options.merged_over(defaults);
        options.insert("collection_method", "send_invoice");
        self.create_with(None, customer_options, options).await
    }

    /// Starts a Stripe Checkout session in which the customer pays for the
    /// subscription. Stripe creates the subscription when the customer
    /// completes the session, and the webhook stores it.
    ///
    /// Runs [`CheckoutBuilder::create_for`] with the coupon, promotion code,
    /// promotion code field and tax ID collection of this builder, and with
    /// `mode=subscription`, the prices as line items, and
    /// `subscription_data` with classic billing (unless the options set a
    /// billing mode), the tax rates of [`Billable::tax_rates`], the metadata
    /// with `name` and `type` set to the subscription type, and the trial
    /// end. Stripe needs a trial end at least 48 hours away and the customer
    /// can complete the session up to 24 hours later, so a trial that ends
    /// sooner ends 48 hours and 10 seconds from now. Without a trial, the
    /// billing cycle anchor goes with the proration behaviour. A value in
    /// `session_options` replaces the value that the builder would send;
    /// objects merge key by key.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoPrices`] or [`Error::PriceRequired`] for a builder
    /// without prices or with a quantity that names no price, before any
    /// request. Also returns the errors of [`CheckoutBuilder::create_for`].
    pub async fn checkout(
        self,
        session_options: Options,
        customer_options: Options,
    ) -> Result<Checkout> {
        match self.mistake {
            Some(Mistake::NoPrices) => return Err(Error::NoPrices),
            Some(Mistake::PriceRequired) => return Err(Error::PriceRequired),
            None if self.items.is_empty() => return Err(Error::NoPrices),
            None => {}
        }
        let trial_end = match self.trial_expires {
            Some(expires) if !self.skip_trial => {
                Some(expires.max(Utc::now() + Duration::hours(48) + Duration::seconds(10)))
            }
            _ => None,
        };
        let anchor = if trial_end.is_none() {
            self.billing_cycle_anchor
        } else {
            None
        };

        let mut data = Map::new();
        let sets_billing_mode = session_options
            .get("subscription_data")
            .and_then(|data| data.get("billing_mode"))
            .is_some();
        if !sets_billing_mode {
            data.insert(
                "billing_mode".to_owned(),
                serde_json::json!({ "type": "classic" }),
            );
        }
        let tax_rates = self.owner.tax_rates();
        if !tax_rates.is_empty() {
            data.insert("default_tax_rates".to_owned(), tax_rates.into());
        }
        if let Some(trial_end) = trial_end {
            data.insert("trial_end".to_owned(), trial_end.timestamp().into());
        }
        if let Some(anchor) = anchor {
            data.insert("billing_cycle_anchor".to_owned(), anchor.timestamp().into());
            data.insert(
                "proration_behavior".to_owned(),
                self.proration_behaviour.as_str().into(),
            );
        }
        let mut metadata: Map<String, Value> = self
            .metadata
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect();
        metadata.insert("name".to_owned(), self.type_.as_str().into());
        metadata.insert("type".to_owned(), self.type_.as_str().into());
        data.insert("metadata".to_owned(), Value::Object(metadata));

        let mut payload = Options::new();
        payload.insert(
            "line_items",
            self.items
                .iter()
                .map(|(_, item)| Value::Object(item.clone().into_iter().collect()))
                .collect::<Vec<_>>(),
        );
        payload.insert("mode", "subscription");
        payload.insert("subscription_data", Value::Object(data));

        let mut builder = self.checkout_settings;
        if let Some(coupon) = self.coupon {
            builder = builder.with_coupon(coupon);
        }
        if let Some(promotion_code) = self.promotion_code {
            builder = builder.with_promotion_code(promotion_code);
        }
        builder
            .create_for(
                self.owner,
                Vec::<Options>::new(),
                merge_deep(payload, session_options),
                customer_options,
            )
            .await
    }

    /// The parameters of `POST /subscriptions`, before the caller's options.
    fn payload(&self, cashier: &Cashier, customer: &str) -> Options {
        let mut payload = Options::new();
        payload.insert("customer", customer);

        let mut automatic_tax = Map::new();
        if cashier.config().calculate_taxes() {
            automatic_tax.insert("enabled".to_owned(), true.into());
        }
        if let Some(ip_address) = &self.customer_ip_address {
            automatic_tax.insert("customer_ip_address".to_owned(), ip_address.as_str().into());
        }
        if !self.estimation_billing_address.is_empty() {
            automatic_tax.insert(
                "estimation_billing_address".to_owned(),
                Value::Object(self.estimation_billing_address.clone()),
            );
        }
        payload.insert("automatic_tax", Value::Object(automatic_tax));

        if let Some(anchor) = self.billing_cycle_anchor {
            payload.insert("billing_cycle_anchor", anchor.timestamp());
        }
        // Classic billing keeps the proration and invoicing rules that the
        // other methods rely on.
        payload.insert("billing_mode", serde_json::json!({ "type": "classic" }));
        payload.insert("expand", [LATEST_INVOICE_SECRET]);
        payload.insert(
            "metadata",
            self.metadata
                .iter()
                .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                .collect::<Map<_, _>>(),
        );
        payload.insert(
            "items",
            self.items
                .iter()
                .map(|(_, item)| Value::Object(item.clone().into_iter().collect()))
                .collect::<Vec<_>>(),
        );
        payload.insert("payment_behavior", self.payment_behaviour.as_str());
        payload.insert("proration_behavior", self.proration_behaviour.as_str());
        if self.skip_trial {
            payload.insert("trial_end", "now");
        } else if let Some(trial_end) = self.trial_expires {
            payload.insert("trial_end", trial_end.timestamp());
        }
        payload.insert("off_session", true);

        let mut discounts = Vec::new();
        if let Some(coupon) = &self.coupon {
            discounts.push(serde_json::json!({ "coupon": coupon }));
        }
        if let Some(promotion_code) = &self.promotion_code {
            discounts.push(serde_json::json!({ "promotion_code": promotion_code }));
        }
        payload.insert("discounts", discounts);
        payload.insert("default_tax_rates", self.owner.tax_rates());
        payload
    }

    /// Stores the new Stripe subscription, or returns the stored one with the
    /// same Stripe ID.
    async fn store(
        &self,
        cashier: &Cashier,
        stripe: &stripe_shared::Subscription,
    ) -> Result<Subscription> {
        if let Some(existing) = cashier
            .store()
            .find_subscription_by_stripe_id(stripe.id.as_str())
            .await?
        {
            return Ok(Subscription::from_record(existing));
        }
        let (stripe_price, quantity) = remote::single_price(stripe);
        let new = NewSubscription {
            billable_id: self.owner.billable_id(),
            type_: self.type_.clone(),
            stripe_id: stripe.id.to_string(),
            stripe_status: stripe.status.clone(),
            stripe_price,
            quantity,
            trial_ends_at: if self.skip_trial {
                None
            } else {
                self.trial_expires
            },
            ends_at: None,
            items: remote::new_items(cashier, stripe).await?,
        };
        match cashier.store().insert_subscription(&new).await {
            Ok(record) => Ok(Subscription::from_record(record)),
            // The `customer.subscription.created` webhook can store the
            // subscription between the check above and this insert.
            Err(StoreError::DuplicateStripeId(id)) => cashier
                .store()
                .find_subscription_by_stripe_id(stripe.id.as_str())
                .await?
                .map(Subscription::from_record)
                .ok_or_else(|| StoreError::DuplicateStripeId(id).into()),
            Err(error) => Err(error.into()),
        }
    }
}
