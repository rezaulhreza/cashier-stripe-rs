//! Single charges and refunds for a billable.

use std::future::Future;

use stripe_client_core::StripeMethod;
use stripe_shared::{PaymentIntent, Refund};

use super::Billable;
use super::customer::customer_id;
use crate::cashier::Cashier;
use crate::checkout::{Checkout, CheckoutBuilder, CheckoutItems};
use crate::error::{Result, is_not_found};
use crate::options::Options;
use crate::path;
use crate::payment::Payment;

/// Charges a billable once, outside a subscription.
///
/// Every type that implements [`Billable`] has these methods. They use the
/// [`Cashier`] that [`Cashier::current`] returns and return the errors that
/// [`ManagesCustomer`](crate::ManagesCustomer) describes for all its methods.
/// Amounts are in the smallest unit of the currency, for example `1000` for
/// $10.00. The currency is [`Billable::preferred_currency`], or else the
/// currency from the configuration, unless the options set one.
///
/// ```no_run
/// use cashier::Error;
/// use cashier::prelude::*;
///
/// # async fn run(user: &impl Billable) -> Result<()> {
/// match user.charge(1000, "pm_123", Options::new()).await {
///     Ok(payment) => println!("paid {}", payment.amount()),
///     Err(Error::IncompletePayment { payment, .. }) => {
///         // Send the client secret to the front end to finish the payment.
///         println!("confirm {}", payment.id());
///     }
///     Err(error) => return Err(error),
/// }
/// # Ok(())
/// # }
/// ```
pub trait PerformsCharges: Billable {
    /// Charges a payment method and checks that the payment is complete.
    ///
    /// Creates a confirmed payment intent like
    /// [`create_payment`](PerformsCharges::create_payment), with
    /// `confirmation_method=automatic` and `confirm=true` unless `options`
    /// sets them, and always with `payment_method`. Send `off_session=true` in
    /// `options` to charge a customer who is not present.
    ///
    /// # Errors
    ///
    /// Returns [`Error::IncompletePayment`](crate::Error::IncompletePayment)
    /// when the payment needs a new payment method, an extra step such as
    /// 3D Secure, or a confirmation. Returns [`Error::Stripe`](crate::Error::Stripe)
    /// when Stripe fails, for example when the card is declined. Also returns
    /// the errors of [`create_payment`](PerformsCharges::create_payment).
    fn charge(
        &self,
        amount: i64,
        payment_method: &str,
        options: Options,
    ) -> impl Future<Output = Result<Payment>> + Send;

    /// Creates a payment intent that the customer completes with a payment
    /// method type that Stripe offers from the dashboard settings.
    ///
    /// Sends `automatic_payment_methods[enabled]=true`, and no
    /// `payment_method_types` or `allowed_payment_method_types` from
    /// `options`, then runs
    /// [`create_payment`](PerformsCharges::create_payment). The payment is not
    /// confirmed: send its client secret to the front end.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`create_payment`](PerformsCharges::create_payment).
    fn pay(&self, amount: i64, options: Options) -> impl Future<Output = Result<Payment>> + Send;

    /// Creates a payment intent that the customer completes with one of
    /// `payment_methods`, for example `["card", "sepa_debit"]`.
    ///
    /// Sends the list as `allowed_payment_method_types`, and no
    /// `automatic_payment_methods` or `payment_method_types` from `options`:
    /// the current Stripe API refuses `payment_method_types`, and refuses
    /// either key together with the list. Then runs
    /// [`create_payment`](PerformsCharges::create_payment). Stripe leaves out
    /// the types that do not suit the currency, amount or customer. The
    /// payment is not confirmed.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`create_payment`](PerformsCharges::create_payment).
    fn pay_with(
        &self,
        amount: i64,
        payment_methods: &[&str],
        options: Options,
    ) -> impl Future<Output = Result<Payment>> + Send;

    /// Creates a Stripe payment intent.
    ///
    /// Sends `POST /payment_intents` with `options`, the currency unless
    /// `options` sets one, always `amount`, and the Stripe customer when the
    /// billable has one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`](crate::Error::InvalidCustomer) when
    /// the Stripe customer ID is blank, `.` or `..`, and
    /// [`Error::Stripe`](crate::Error::Stripe) when Stripe fails.
    fn create_payment(
        &self,
        amount: i64,
        options: Options,
    ) -> impl Future<Output = Result<Payment>> + Send;

    /// Fetches a payment intent.
    ///
    /// Sends `GET /payment_intents/{id}`. Returns `None` when Stripe answers
    /// that the payment intent does not exist: status 404 with an
    /// `invalid_request_error`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`](crate::Error::InvalidId) when `id` is
    /// blank, `.` or `..`, and [`Error::Stripe`](crate::Error::Stripe) for any
    /// other Stripe failure.
    fn find_payment(&self, id: &str) -> impl Future<Output = Result<Option<Payment>>> + Send;

    /// Refunds a payment intent.
    ///
    /// Sends `POST /refunds` with `options` and always `payment_intent`. The
    /// whole amount is refunded unless `options` sets an `amount`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`](crate::Error::Stripe) when Stripe fails.
    fn refund(
        &self,
        payment_intent: &str,
        options: Options,
    ) -> impl Future<Output = Result<Refund>> + Send;

    /// Starts a Stripe Checkout session for `items`, for example a price ID
    /// or price and quantity pairs, and creates the Stripe customer first
    /// when the billable has none.
    ///
    /// Runs [`CheckoutBuilder::create_for`] with no discount. Use
    /// [`CheckoutBuilder`] for a coupon, a promotion code or tax ID
    /// collection.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`CheckoutBuilder::create_for`].
    fn checkout(
        &mut self,
        items: impl CheckoutItems + Send,
        session_options: Options,
        customer_options: Options,
    ) -> impl Future<Output = Result<Checkout>> + Send;

    /// Starts a Stripe Checkout session that charges `amount` once for a
    /// product called `name`, without a price in Stripe.
    ///
    /// Sends one line item with `quantity` and `price_data`: the currency of
    /// the billable, `unit_amount_decimal` and `product_data` from
    /// `product_data` with `name`. Then runs
    /// [`checkout`](PerformsCharges::checkout).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`CheckoutBuilder::create_for`].
    fn checkout_charge(
        &mut self,
        amount: i64,
        name: &str,
        quantity: u64,
        session_options: Options,
        customer_options: Options,
        product_data: Options,
    ) -> impl Future<Output = Result<Checkout>> + Send;
}

impl<T: Billable> PerformsCharges for T {
    async fn charge(&self, amount: i64, payment_method: &str, options: Options) -> Result<Payment> {
        let mut defaults = Options::new();
        defaults.insert("confirmation_method", "automatic");
        defaults.insert("confirm", true);
        let mut options = options.merged_over(defaults);
        options.insert("payment_method", payment_method);
        let payment = self.create_payment(amount, options).await?;
        payment.validate()?;
        Ok(payment)
    }

    async fn pay(&self, amount: i64, options: Options) -> Result<Payment> {
        let mut options = options;
        options.insert(
            "automatic_payment_methods",
            serde_json::json!({ "enabled": true }),
        );
        options.remove("payment_method_types");
        options.remove("allowed_payment_method_types");
        self.create_payment(amount, options).await
    }

    async fn pay_with(
        &self,
        amount: i64,
        payment_methods: &[&str],
        options: Options,
    ) -> Result<Payment> {
        let mut options = options;
        options.insert("allowed_payment_method_types", payment_methods);
        options.remove("automatic_payment_methods");
        options.remove("payment_method_types");
        self.create_payment(amount, options).await
    }

    async fn create_payment(&self, amount: i64, options: Options) -> Result<Payment> {
        let cashier = Cashier::current()?;
        let mut options = options;
        options.insert_default("currency", preferred_currency(self, &cashier));
        options.insert("amount", amount);
        if self.has_stripe_id() {
            options.insert("customer", customer_id(self)?);
        }
        let intent: Box<PaymentIntent> = Box::new(
            Box::pin(cashier.request(StripeMethod::Post, "/payment_intents", &options)).await?,
        );
        Ok(Payment::new(*intent))
    }

    async fn find_payment(&self, id: &str) -> Result<Option<Payment>> {
        let path = format!("/payment_intents/{}", path::id("payment intent", id)?);
        let cashier = Cashier::current()?;
        match Box::pin(cashier.request::<PaymentIntent>(StripeMethod::Get, &path, &Options::new()))
            .await
        {
            Ok(intent) => Ok(Some(Payment::new(intent))),
            Err(error) if is_not_found(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn checkout(
        &mut self,
        items: impl CheckoutItems + Send,
        session_options: Options,
        customer_options: Options,
    ) -> Result<Checkout> {
        CheckoutBuilder::new()
            .create_for(self, items, session_options, customer_options)
            .await
    }

    async fn checkout_charge(
        &mut self,
        amount: i64,
        name: &str,
        quantity: u64,
        session_options: Options,
        customer_options: Options,
        product_data: Options,
    ) -> Result<Checkout> {
        let currency = preferred_currency(self, &*Cashier::current()?);
        let mut product = product_data;
        product.insert("name", name);
        let mut item = Options::new();
        item.insert(
            "price_data",
            serde_json::json!({
                "currency": currency,
                "product_data": serde_json::Value::Object(product.into_iter().collect()),
                "unit_amount_decimal": amount,
            }),
        );
        item.insert("quantity", quantity);
        self.checkout(vec![item], session_options, customer_options)
            .await
    }

    async fn refund(&self, payment_intent: &str, options: Options) -> Result<Refund> {
        let mut options = options;
        options.insert("payment_intent", payment_intent);
        Box::pin(Cashier::current()?.request(StripeMethod::Post, "/refunds", &options)).await
    }
}

/// The currency of `billable`: its preferred currency, or else the currency
/// from the configuration.
pub(super) fn preferred_currency<B: Billable + ?Sized>(billable: &B, cashier: &Cashier) -> String {
    billable
        .preferred_currency()
        .unwrap_or_else(|| cashier.config().currency().to_owned())
}
