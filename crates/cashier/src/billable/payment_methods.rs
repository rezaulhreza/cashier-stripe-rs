//! The payment methods of a billable.

use std::future::Future;

use stripe_client_core::StripeMethod;
use stripe_shared::{Customer, SetupIntent};
use stripe_types::{Expandable, List};

use super::Billable;
use super::customer::{customer_id, customer_path};
use crate::cashier::Cashier;
use crate::error::{Error, Result, is_not_found};
use crate::options::Options;
use crate::path;
use crate::payment_method::{DefaultPaymentMethod, PaymentMethod};
use crate::store::BillableId;
use crate::subscription::remote::expand;

/// Manages the payment methods of the Stripe customer of a billable.
///
/// Every type that implements [`Billable`] has these methods. They use the
/// [`Cashier`] that [`Cashier::current`] returns and return the errors that
/// [`ManagesCustomer`](crate::ManagesCustomer) describes for all its methods.
///
/// ```no_run
/// use cashier::prelude::*;
///
/// # async fn run(user: &mut impl Billable) -> Result<()> {
/// let intent = user.create_setup_intent(Options::new()).await?;
/// // The front end confirms the setup intent with Stripe.js, then:
/// let method = user.update_default_payment_method("pm_123").await?;
/// assert!(user.has_default_payment_method());
///
/// for method in user.payment_methods(Some("card"), Options::new()).await? {
///     println!("{}", method.id());
/// }
/// # Ok(())
/// # }
/// ```
pub trait ManagesPaymentMethods: Billable {
    /// Creates a Stripe setup intent, which the front end uses to collect a
    /// payment method for later payments.
    ///
    /// Sends `POST /setup_intents` with `options`, and with the Stripe
    /// customer when the billable has one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`] when Stripe fails.
    fn create_setup_intent(
        &self,
        options: Options,
    ) -> impl Future<Output = Result<SetupIntent>> + Send;

    /// Fetches a Stripe setup intent.
    ///
    /// Sends `GET /setup_intents/{id}` with `options` as query parameters,
    /// for example `expand`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] when `id` is blank, `.` or `..`, and
    /// [`Error::Stripe`] when Stripe fails.
    fn find_setup_intent(
        &self,
        id: &str,
        options: Options,
    ) -> impl Future<Output = Result<SetupIntent>> + Send;

    /// Whether the billable has a default payment method: the `pm_type`
    /// column is set. Sends no request.
    fn has_default_payment_method(&self) -> bool;

    /// Whether the Stripe customer has at least one payment method, of
    /// `type_` when it is given, for example `"card"`.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`payment_methods`](ManagesPaymentMethods::payment_methods).
    fn has_payment_method(&self, type_: Option<&str>) -> impl Future<Output = Result<bool>> + Send;

    /// Lists the payment methods of the Stripe customer, of `type_` when it
    /// is given.
    ///
    /// Sends `GET /payment_methods` with the Stripe customer, the type,
    /// `limit=24` unless `options` sets a limit, and `options`. The result is
    /// one page. Without a Stripe customer the list is empty and nothing is
    /// sent.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the Stripe customer ID is
    /// blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    fn payment_methods(
        &self,
        type_: Option<&str>,
        options: Options,
    ) -> impl Future<Output = Result<Vec<PaymentMethod>>> + Send;

    /// Attaches a payment method to the Stripe customer.
    ///
    /// Fetches the payment method with `GET /payment_methods/{id}`. When it
    /// belongs to no customer or another one, sends
    /// `POST /payment_methods/{id}/attach`. The default payment method does
    /// not change.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, [`Error::InvalidId`] when `payment_method` is
    /// blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    fn add_payment_method(
        &self,
        payment_method: &str,
    ) -> impl Future<Output = Result<PaymentMethod>> + Send;

    /// Detaches a payment method from the Stripe customer.
    ///
    /// Fetches the payment method. When it belongs to another Stripe customer
    /// or to none, nothing else happens. Otherwise fetches the Stripe customer
    /// and sends `POST /payment_methods/{id}/detach`. When the payment method
    /// was the default, the store clears the `pm_type` and `pm_last_four`
    /// columns, and after that the struct.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, [`Error::InvalidId`] when `payment_method` is
    /// blank, `.` or `..`, [`Error::Stripe`] when Stripe fails, and
    /// [`Error::Store`] when the store fails.
    fn delete_payment_method(
        &mut self,
        payment_method: &str,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Detaches every payment method of the Stripe customer, of `type_` when
    /// it is given, then reads the default payment method from Stripe again
    /// like
    /// [`update_default_payment_method_from_stripe`](ManagesPaymentMethods::update_default_payment_method_from_stripe).
    ///
    /// Only the first page of
    /// [`payment_methods`](ManagesPaymentMethods::payment_methods) is
    /// detached: up to 24 payment methods.
    ///
    /// # Errors
    ///
    /// Returns the errors of the methods it runs.
    fn delete_payment_methods(
        &mut self,
        type_: Option<&str>,
    ) -> impl Future<Output = Result<()>> + Send;

    /// The default payment method of the Stripe customer, or else its legacy
    /// default source, or `None`.
    ///
    /// Sends `GET /customers/{id}` with both expanded. Without a Stripe
    /// customer it returns `None` and sends nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the Stripe customer ID is
    /// blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    fn default_payment_method(
        &self,
    ) -> impl Future<Output = Result<Option<DefaultPaymentMethod>>> + Send;

    /// Makes a payment method the default of the Stripe customer, and stores
    /// its brand and last four digits.
    ///
    /// Fetches the Stripe customer, then the payment method with
    /// `GET /payment_methods/{id}`. When it is already the default, nothing
    /// else is sent. Otherwise it is attached to the Stripe customer when it
    /// belongs to no customer or another one, and set as
    /// `invoice_settings.default_payment_method`. Then the store gets the
    /// `pm_type` and `pm_last_four` columns, and after that the struct
    /// through [`Billable::set_pm_type`] and [`Billable::set_pm_last_four`].
    /// For a card, `pm_type` is the brand, such as `"visa"`. For another type
    /// it is the type, such as `"sepa_debit"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, [`Error::InvalidId`] when `payment_method` is
    /// blank, `.` or `..`, [`Error::Stripe`] when Stripe fails, and
    /// [`Error::Store`] when the store fails.
    fn update_default_payment_method(
        &mut self,
        payment_method: &str,
    ) -> impl Future<Output = Result<PaymentMethod>> + Send;

    /// Reads the default payment method of the Stripe customer and stores its
    /// brand and last four digits.
    ///
    /// Sends `GET /customers/{id}` with the default payment method and the
    /// default source expanded. Without a default payment method, the legacy
    /// default source is used. Without either, both columns are cleared. A
    /// default source of an unknown kind leaves the columns as they are. The
    /// store changes first, and after that the struct.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, [`Error::Stripe`] when Stripe fails, and
    /// [`Error::Store`] when the store fails.
    fn update_default_payment_method_from_stripe(
        &mut self,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Fetches a payment method of the Stripe customer.
    ///
    /// Sends `GET /payment_methods/{id}`. Returns `None` when Stripe answers
    /// that the payment method does not exist (status 404 with an
    /// `invalid_request_error`), and when it belongs to another Stripe
    /// customer or to none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, [`Error::InvalidId`] when `payment_method` is
    /// blank, `.` or `..`, and [`Error::Stripe`] for any other Stripe failure.
    fn find_payment_method(
        &self,
        payment_method: &str,
    ) -> impl Future<Output = Result<Option<PaymentMethod>>> + Send;
}

impl<T: Billable> ManagesPaymentMethods for T {
    async fn create_setup_intent(&self, options: Options) -> Result<SetupIntent> {
        let mut options = options;
        if self.has_stripe_id() {
            options.insert("customer", customer_id(self)?);
        }
        Box::pin(Cashier::current()?.request(StripeMethod::Post, "/setup_intents", &options)).await
    }

    async fn find_setup_intent(&self, id: &str, options: Options) -> Result<SetupIntent> {
        let path = format!("/setup_intents/{}", path::id("setup intent", id)?);
        Box::pin(Cashier::current()?.request(StripeMethod::Get, &path, &options)).await
    }

    fn has_default_payment_method(&self) -> bool {
        self.pm_type().is_some_and(|pm_type| !pm_type.is_empty())
    }

    async fn has_payment_method(&self, type_: Option<&str>) -> Result<bool> {
        Ok(!self
            .payment_methods(type_, Options::new())
            .await?
            .is_empty())
    }

    async fn payment_methods(
        &self,
        type_: Option<&str>,
        options: Options,
    ) -> Result<Vec<PaymentMethod>> {
        if !self.has_stripe_id() {
            return Ok(Vec::new());
        }
        let customer = customer_id(self)?;
        let mut defaults = Options::new();
        defaults.insert("limit", 24);
        let mut options = options.merged_over(defaults);
        options.insert("customer", customer);
        if let Some(type_) = type_ {
            options.insert("type", type_);
        }
        let list: List<stripe_shared::PaymentMethod> =
            Box::pin(Cashier::current()?.request(StripeMethod::Get, "/payment_methods", &options))
                .await?;
        list.data
            .into_iter()
            .map(|method| PaymentMethod::owned_by(self.billable_id(), customer, Box::new(method)))
            .collect()
    }

    async fn add_payment_method(&self, payment_method: &str) -> Result<PaymentMethod> {
        let customer = customer_id(self)?;
        let cashier = Cashier::current()?;
        let method = attach(
            &cashier,
            retrieve(&cashier, payment_method).await?,
            customer,
        )
        .await?;
        PaymentMethod::owned_by(self.billable_id(), customer, method)
    }

    async fn delete_payment_method(&mut self, payment_method: &str) -> Result<()> {
        let customer = customer_id(self)?.to_owned();
        let cashier = Cashier::current()?;
        let method = retrieve(&cashier, payment_method).await?;
        if method.customer.as_ref().map(|c| c.id().as_str()) != Some(customer.as_str()) {
            return Ok(());
        }
        let stripe_customer: Box<Customer> = Box::new(
            Box::pin(cashier.request(StripeMethod::Get, &customer_path(self)?, &Options::new()))
                .await?,
        );
        let was_default = stripe_customer
            .invoice_settings
            .as_ref()
            .and_then(|settings| settings.default_payment_method.as_ref())
            .is_some_and(|default| default.id() == &method.id);
        detach(&cashier, method.id.as_str()).await?;

        if was_default {
            cashier
                .store()
                .set_billable_payment_method(&self.billable_id(), None, None)
                .await?;
            self.set_pm_type(None);
            self.set_pm_last_four(None);
        }
        Ok(())
    }

    async fn delete_payment_methods(&mut self, type_: Option<&str>) -> Result<()> {
        let cashier = Cashier::current()?;
        for method in self.payment_methods(type_, Options::new()).await? {
            detach(&cashier, method.id()).await?;
        }
        self.update_default_payment_method_from_stripe().await
    }

    async fn default_payment_method(&self) -> Result<Option<DefaultPaymentMethod>> {
        if !self.has_stripe_id() {
            return Ok(None);
        }
        let customer = customer_id(self)?;
        let options = expand(&["default_source", "invoice_settings.default_payment_method"]);
        let stripe_customer: Box<Customer> = Box::new(
            Box::pin(Cashier::current()?.request(
                StripeMethod::Get,
                &customer_path(self)?,
                &options,
            ))
            .await?,
        );
        let Customer {
            invoice_settings,
            default_source,
            ..
        } = *stripe_customer;
        if let Some(method) = invoice_settings
            .and_then(|settings| settings.default_payment_method)
            .and_then(Expandable::into_object)
        {
            let method = PaymentMethod::owned_by(self.billable_id(), customer, Box::new(method))?;
            return Ok(Some(DefaultPaymentMethod::PaymentMethod(method)));
        }
        Ok(default_source
            .and_then(Expandable::into_object)
            .map(|source| DefaultPaymentMethod::Source(Box::new(source))))
    }

    async fn update_default_payment_method(
        &mut self,
        payment_method: &str,
    ) -> Result<PaymentMethod> {
        let stripe_id = customer_id(self)?.to_owned();
        let customer_path = customer_path(self)?;
        path::id("payment method", payment_method)?;
        let cashier = Cashier::current()?;

        let customer: Box<Customer> = Box::new(
            Box::pin(cashier.request(StripeMethod::Get, &customer_path, &Options::new())).await?,
        );
        let current_default = customer
            .invoice_settings
            .and_then(|settings| settings.default_payment_method)
            .map(|default| default.id().to_string());
        let method = retrieve(&cashier, payment_method).await?;
        if current_default.as_deref() == Some(method.id.as_str()) {
            return PaymentMethod::owned_by(self.billable_id(), &stripe_id, method);
        }
        let method = attach(&cashier, method, &stripe_id).await?;

        let mut default = Options::new();
        default.insert(
            "invoice_settings",
            serde_json::json!({ "default_payment_method": method.id.as_str() }),
        );
        let _: Box<Customer> = Box::new(
            Box::pin(cashier.request(StripeMethod::Post, &customer_path, &default)).await?,
        );

        let (pm_type, pm_last_four) = payment_method_details(&method);
        cashier
            .store()
            .set_billable_payment_method(
                &self.billable_id(),
                Some(pm_type.as_str()),
                pm_last_four.as_deref(),
            )
            .await?;
        self.set_pm_type(Some(pm_type));
        self.set_pm_last_four(pm_last_four);
        PaymentMethod::owned_by(self.billable_id(), &stripe_id, method)
    }

    async fn update_default_payment_method_from_stripe(&mut self) -> Result<()> {
        let stripe_id = customer_id(self)?.to_owned();
        let cashier = Cashier::current()?;
        let id = self.billable_id();
        if let Some((pm_type, pm_last_four)) =
            sync_default_payment_method(&cashier, &id, &stripe_id).await?
        {
            self.set_pm_type(pm_type);
            self.set_pm_last_four(pm_last_four);
        }
        Ok(())
    }

    async fn find_payment_method(&self, payment_method: &str) -> Result<Option<PaymentMethod>> {
        let customer = customer_id(self)?;
        let cashier = Cashier::current()?;
        let method = match retrieve(&cashier, payment_method).await {
            Ok(method) => method,
            Err(error) if is_not_found(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        match PaymentMethod::owned_by(self.billable_id(), customer, method) {
            Ok(method) => Ok(Some(method)),
            Err(Error::NotOwned { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Fetches a payment method. Payment methods are large, so they live on the
/// heap while later requests are awaited.
async fn retrieve(
    cashier: &Cashier,
    payment_method: &str,
) -> Result<Box<stripe_shared::PaymentMethod>> {
    let path = format!(
        "/payment_methods/{}",
        path::id("payment method", payment_method)?
    );
    Ok(Box::new(
        Box::pin(cashier.request(StripeMethod::Get, &path, &Options::new())).await?,
    ))
}

/// Attaches a payment method to `customer` unless it is attached to it.
async fn attach(
    cashier: &Cashier,
    method: Box<stripe_shared::PaymentMethod>,
    customer: &str,
) -> Result<Box<stripe_shared::PaymentMethod>> {
    if method.customer.as_ref().map(|c| c.id().as_str()) == Some(customer) {
        return Ok(method);
    }
    let path = format!(
        "/payment_methods/{}/attach",
        path::id("payment method", method.id.as_str())?
    );
    let mut options = Options::new();
    options.insert("customer", customer);
    Ok(Box::new(
        Box::pin(cashier.request(StripeMethod::Post, &path, &options)).await?,
    ))
}

/// Detaches a payment method from its Stripe customer.
async fn detach(cashier: &Cashier, payment_method: &str) -> Result<()> {
    let path = format!(
        "/payment_methods/{}/detach",
        path::id("payment method", payment_method)?
    );
    let _: Box<stripe_shared::PaymentMethod> =
        Box::new(Box::pin(cashier.request(StripeMethod::Post, &path, &Options::new())).await?);
    Ok(())
}

/// The `pm_type` and `pm_last_four` values of a payment method: the brand and
/// last four digits of a card, or the type and the last four digits of
/// another method when it has them.
fn payment_method_details(method: &stripe_shared::PaymentMethod) -> (String, Option<String>) {
    if let Some(card) = &method.card {
        return (card.brand.clone(), Some(card.last4.clone()));
    }
    let last4 = method
        .sepa_debit
        .as_ref()
        .and_then(|m| m.last4.clone())
        .or_else(|| {
            method
                .us_bank_account
                .as_ref()
                .and_then(|m| m.last4.clone())
        })
        .or_else(|| method.bacs_debit.as_ref().and_then(|m| m.last4.clone()))
        .or_else(|| method.au_becs_debit.as_ref().and_then(|m| m.last4.clone()))
        .or_else(|| method.acss_debit.as_ref().and_then(|m| m.last4.clone()));
    (method.type_.as_str().to_owned(), last4)
}

/// The default payment method and legacy default source of a Stripe
/// customer, fetched with both expanded. Only these fields are decoded.
#[derive(miniserde::Deserialize)]
struct CustomerDefaults {
    invoice_settings: Option<InvoiceSettings>,
    default_source: Option<LegacySource>,
}

#[derive(miniserde::Deserialize)]
struct InvoiceSettings {
    default_payment_method: Option<Box<stripe_shared::PaymentMethod>>,
}

/// A card, bank account or source attached with the API that came before
/// payment methods.
#[derive(miniserde::Deserialize)]
struct LegacySource {
    object: String,
    #[serde(rename = "type")]
    type_: Option<String>,
    brand: Option<String>,
    last4: Option<String>,
    card: Option<LegacySourceCard>,
}

#[derive(miniserde::Deserialize)]
struct LegacySourceCard {
    brand: Option<String>,
    last4: Option<String>,
}

impl LegacySource {
    /// The `pm_type` and `pm_last_four` values, or `None` for an object of
    /// another kind.
    fn details(self) -> Option<(Option<String>, Option<String>)> {
        match self.object.as_str() {
            "card" => Some((self.brand, self.last4)),
            "bank_account" => Some((Some("Bank Account".to_owned()), self.last4)),
            "source" => {
                let (brand, last4) = self
                    .card
                    .map_or((None, None), |card| (card.brand, card.last4));
                Some((brand.or(self.type_), last4))
            }
            _ => None,
        }
    }
}

/// The `pm_type` and `pm_last_four` values that a sync stored.
pub(crate) type StoredDetails = (Option<String>, Option<String>);

/// Reads the default payment method of the Stripe customer of a stored
/// billable, and stores its brand and last four digits.
///
/// Sends `GET /customers/{id}` with the default payment method and the
/// default source expanded. Without a default payment method, the legacy
/// default source is used; without either, both columns are cleared. A
/// default source of an unknown kind leaves the columns as they are and
/// returns `None`; otherwise the stored values are returned.
pub(crate) async fn sync_default_payment_method(
    cashier: &Cashier,
    billable: &BillableId,
    stripe_id: &str,
) -> Result<Option<StoredDetails>> {
    let path = format!("/customers/{}", path::id("customer", stripe_id)?);
    let options = expand(&["default_source", "invoice_settings.default_payment_method"]);
    let defaults: CustomerDefaults =
        Box::pin(cashier.request(StripeMethod::Get, &path, &options)).await?;
    let default_method = defaults
        .invoice_settings
        .and_then(|settings| settings.default_payment_method);
    let details = match (default_method, defaults.default_source) {
        (Some(method), _) => {
            let (pm_type, pm_last_four) = payment_method_details(&method);
            Some((Some(pm_type), pm_last_four))
        }
        (None, Some(source)) => source.details(),
        (None, None) => Some((None, None)),
    };
    if let Some((pm_type, pm_last_four)) = &details {
        cashier
            .store()
            .set_billable_payment_method(billable, pm_type.as_deref(), pm_last_four.as_deref())
            .await?;
    }
    Ok(details)
}
