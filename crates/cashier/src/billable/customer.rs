//! Stripe customer management for a billable.

use std::any::type_name;
use std::future::Future;

use serde_json::Value;
use stripe_client_core::StripeMethod;
use stripe_shared::Customer;

use super::Billable;
use crate::cashier::{Cashier, RequestOptions};
use crate::error::{Error, Result};
use crate::options::Options;
use crate::path;

/// Creates, reads and updates the Stripe customer of a billable.
///
/// Every type that implements [`Billable`] has these methods, so there is
/// nothing to implement. Import the trait to call them. The methods use the
/// [`Cashier`] that [`Cashier::current`] returns. They return
/// [`Customer`](stripe_shared::Customer), which is `stripe_shared::Customer`
/// and is also in the [prelude](crate::prelude).
///
/// A method that changes the billable takes `&mut self`. The
/// Stripe customer ID goes to the [`Store`](crate::store::Store) first. The
/// struct changes only after the store succeeds, so a store failure leaves
/// the struct as it was.
///
/// A value in the options you pass replaces the value that Cashier would
/// send.
///
/// # Errors shared by all methods
///
/// Every method returns [`Error::NotInitialised`] when there is no [`Cashier`]
/// for the current code. This happens when [`Cashier::init`] has not run and
/// the code is not inside [`Cashier::scope`], for example in a task started
/// with `tokio::spawn`. Every method returns [`Error::InvalidOptions`] when
/// its options cannot be encoded for Stripe, for example when they nest too
/// deeply. The `# Errors` section of a method lists the other errors.
///
/// ```no_run
/// use cashier::prelude::*;
/// use cashier::{CashierConfig, store::MemoryStore};
///
/// struct User {
///     id: i64,
///     email: String,
///     stripe_id: Option<String>,
/// }
///
/// impl Billable for User {
///     fn billable_id(&self) -> BillableId {
///         BillableId::Int(self.id)
///     }
///
///     fn stripe_id(&self) -> Option<&str> {
///         self.stripe_id.as_deref()
///     }
///
///     fn set_stripe_id(&mut self, stripe_id: Option<String>) {
///         self.stripe_id = stripe_id;
///     }
///
///     fn stripe_email(&self) -> Option<String> {
///         Some(self.email.clone())
///     }
/// }
///
/// # async fn run() -> Result<()> {
/// // `MemoryStore` keeps IDs in memory.
/// let store = MemoryStore::default();
/// store.insert_billable(1);
/// Cashier::init(CashierConfig::from_env()?, store)?;
///
/// let mut user = User {
///     id: 1,
///     email: "ada@example.com".to_owned(),
///     stripe_id: None,
/// };
/// let customer = user.create_as_stripe_customer(Options::new()).await?;
/// assert_eq!(user.stripe_id(), Some(customer.id.as_str()));
/// # Ok(())
/// # }
/// ```
pub trait ManagesCustomer: Billable {
    /// Creates a Stripe customer for this billable and saves its ID.
    ///
    /// Sends `POST /customers`. The name, email, phone, address, preferred
    /// locales and metadata come from the [`Billable`] methods. A value is
    /// sent only when it is not empty and `options` does not set the same key.
    /// Then the ID goes to the store, and after that to
    /// [`Billable::set_stripe_id`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::CustomerAlreadyCreated`] when the billable has a
    /// Stripe customer ID, before anything is sent. Returns [`Error::Stripe`]
    /// when Stripe fails. Returns [`Error::Store`] when the store cannot save
    /// the ID. Also returns the errors shared by all methods, described on
    /// [`ManagesCustomer`].
    ///
    /// When the store fails, the Stripe customer exists and the struct does not
    /// know it. Call
    /// [`create_as_stripe_customer_with`](ManagesCustomer::create_as_stripe_customer_with)
    /// with an idempotency key, so that a retry returns the same Stripe
    /// customer and does not create a second one.
    fn create_as_stripe_customer(
        &mut self,
        options: Options,
    ) -> impl Future<Output = Result<Customer>> + Send;

    /// Creates a Stripe customer like
    /// [`create_as_stripe_customer`](ManagesCustomer::create_as_stripe_customer),
    /// with an idempotency key or a connected account.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`create_as_stripe_customer`](ManagesCustomer::create_as_stripe_customer),
    /// and [`Error::InvalidIdempotencyKey`] when the key is empty or longer
    /// than 255 characters.
    fn create_as_stripe_customer_with(
        &mut self,
        options: Options,
        request_options: &RequestOptions,
    ) -> impl Future<Output = Result<Customer>> + Send;

    /// Updates the Stripe customer with `options`.
    ///
    /// Sends `POST /customers/{id}`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`, and [`Error::Stripe`] when
    /// Stripe fails. Also returns the errors shared by all methods, described on
    /// [`ManagesCustomer`].
    fn update_stripe_customer(
        &self,
        options: Options,
    ) -> impl Future<Output = Result<Customer>> + Send;

    /// Returns the Stripe customer, and creates it first when the billable has
    /// none.
    ///
    /// When the Stripe customer exists, the `expand` option is passed on to
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer) and the
    /// other options are ignored. Otherwise `options` go to
    /// [`create_as_stripe_customer`](ManagesCustomer::create_as_stripe_customer).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidOptions`] when the Stripe customer exists and
    /// `expand` is not an array of strings. Returns the errors of the method
    /// that runs, and the errors shared by all methods, described on
    /// [`ManagesCustomer`].
    fn create_or_get_stripe_customer(
        &mut self,
        options: Options,
    ) -> impl Future<Output = Result<Customer>> + Send;

    /// Updates the Stripe customer with `options`, and creates it first when
    /// the billable has none.
    ///
    /// # Errors
    ///
    /// Returns the errors of the method that runs, and the errors shared by
    /// all methods, described on [`ManagesCustomer`].
    fn update_or_create_stripe_customer(
        &mut self,
        options: Options,
    ) -> impl Future<Output = Result<Customer>> + Send;

    /// Sends the billable's details to the Stripe customer, and creates the
    /// customer first when the billable has none.
    ///
    /// When the Stripe customer exists, `options` is ignored. Use
    /// [`update_stripe_customer`](ManagesCustomer::update_stripe_customer) to
    /// send other values.
    ///
    /// # Errors
    ///
    /// Returns the errors of the method that runs, and the errors shared by
    /// all methods, described on [`ManagesCustomer`].
    fn sync_or_create_stripe_customer(
        &mut self,
        options: Options,
    ) -> impl Future<Output = Result<Customer>> + Send;

    /// Fetches the Stripe customer.
    ///
    /// Sends `GET /customers/{id}`. `expand` lists the fields to expand, for
    /// example `"invoice_settings.default_payment_method"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`, and [`Error::Stripe`] when
    /// Stripe fails. Also returns the errors shared by all methods, described on
    /// [`ManagesCustomer`].
    fn as_stripe_customer(&self, expand: &[&str]) -> impl Future<Output = Result<Customer>> + Send;

    /// Sends the name, email, phone, address, preferred locales and metadata of
    /// the billable to the Stripe customer.
    ///
    /// A name, email or phone of `None` is sent as an empty value, which
    /// clears the field in Stripe. An address, locales or metadata that is
    /// empty is not sent, so Stripe keeps its value. A field of
    /// [`Address`](crate::Address) that is `None` is not sent either, so this
    /// method cannot clear one address field, such as `line2`. Use
    /// [`update_stripe_customer`](ManagesCustomer::update_stripe_customer)
    /// with an empty value for that field.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`, and [`Error::Stripe`] when
    /// Stripe fails. Also returns the errors shared by all methods, described on
    /// [`ManagesCustomer`].
    fn sync_stripe_customer_details(&self) -> impl Future<Output = Result<Customer>> + Send;

    /// Creates a billing portal session for the Stripe customer and returns
    /// its URL.
    ///
    /// Sends `POST /billing_portal/sessions`. The customer returns to
    /// `return_url`, or else to the return URL from the configuration. When
    /// neither is set, Stripe uses the default from the portal settings.
    /// A `return_url` in `options` replaces both.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`, and [`Error::Stripe`] when
    /// Stripe fails or the response has no `url`. Also returns the errors shared by
    /// all methods, described on [`ManagesCustomer`].
    fn billing_portal_url(
        &self,
        return_url: Option<&str>,
        options: Options,
    ) -> impl Future<Output = Result<String>> + Send;
}

impl<T: Billable> ManagesCustomer for T {
    async fn create_as_stripe_customer(&mut self, options: Options) -> Result<Customer> {
        self.create_as_stripe_customer_with(options, &RequestOptions::default())
            .await
    }

    async fn create_as_stripe_customer_with(
        &mut self,
        options: Options,
        request_options: &RequestOptions,
    ) -> Result<Customer> {
        if let Some(stripe_id) = self.stripe_id() {
            return Err(Error::CustomerAlreadyCreated {
                billable: type_name::<Self>(),
                stripe_id: stripe_id.to_owned(),
            });
        }

        let mut options = options;
        for (key, value) in customer_details(self)? {
            if !is_blank(&value) {
                options.insert_default(key, value);
            }
        }

        let cashier = Cashier::current()?;
        let customer: Customer = cashier
            .request_with(StripeMethod::Post, "/customers", &options, request_options)
            .await?;

        // The struct changes only once the store has the ID, so memory and
        // storage cannot disagree.
        cashier
            .store()
            .set_billable_stripe_id(&self.billable_id(), Some(customer.id.as_str()))
            .await?;
        self.set_stripe_id(Some(customer.id.to_string()));
        Ok(customer)
    }

    async fn update_stripe_customer(&self, options: Options) -> Result<Customer> {
        let path = customer_path(self)?;
        let customer = Cashier::current()?
            .request(StripeMethod::Post, &path, &options)
            .await?;
        Ok(customer)
    }

    async fn create_or_get_stripe_customer(&mut self, options: Options) -> Result<Customer> {
        if self.has_stripe_id() {
            return self.as_stripe_customer(&expand_entries(&options)?).await;
        }
        self.create_as_stripe_customer(options).await
    }

    async fn update_or_create_stripe_customer(&mut self, options: Options) -> Result<Customer> {
        if self.has_stripe_id() {
            return self.update_stripe_customer(options).await;
        }
        self.create_as_stripe_customer(options).await
    }

    async fn sync_or_create_stripe_customer(&mut self, options: Options) -> Result<Customer> {
        if self.has_stripe_id() {
            return self.sync_stripe_customer_details().await;
        }
        self.create_as_stripe_customer(options).await
    }

    async fn as_stripe_customer(&self, expand: &[&str]) -> Result<Customer> {
        let path = customer_path(self)?;
        let mut options = Options::new();
        options.insert("expand", expand);
        let customer = Cashier::current()?
            .request(StripeMethod::Get, &path, &options)
            .await?;
        Ok(customer)
    }

    async fn sync_stripe_customer_details(&self) -> Result<Customer> {
        // `null` clears a field in Stripe. An empty address, list or map is
        // left out of the request when it is encoded.
        let mut details = Options::new();
        for (key, value) in customer_details(self)? {
            details.insert(key, value);
        }
        self.update_stripe_customer(details).await
    }

    async fn billing_portal_url(
        &self,
        return_url: Option<&str>,
        options: Options,
    ) -> Result<String> {
        let stripe_id = customer_id(self)?;
        let cashier = Cashier::current()?;

        let mut defaults = Options::new();
        defaults.insert("customer", stripe_id);
        if let Some(url) = return_url.or_else(|| cashier.config().billing_portal_return_url()) {
            defaults.insert("return_url", url);
        }

        let session: PortalSession = cashier
            .request(
                StripeMethod::Post,
                "/billing_portal/sessions",
                &options.merged_over(defaults),
            )
            .await?;
        Ok(session.url)
    }
}

/// The part of a billing portal session that Cashier reads.
#[derive(miniserde::Deserialize)]
struct PortalSession {
    url: String,
}

/// Returns the Stripe customer ID of `billable`, or an error when it has none
/// or the ID is blank, `.` or `..`.
fn customer_id<B: Billable>(billable: &B) -> Result<&str> {
    billable
        .stripe_id()
        .filter(|id| !id.trim().is_empty() && !matches!(*id, "." | ".."))
        .ok_or(Error::InvalidCustomer {
            billable: type_name::<B>(),
        })
}

/// The request path of the Stripe customer of `billable`.
fn customer_path<B: Billable>(billable: &B) -> Result<String> {
    Ok(format!(
        "/customers/{}",
        path::segment(customer_id(billable)?)
    ))
}

/// The entries of the `expand` option, or none when it is not set.
fn expand_entries(options: &Options) -> Result<Vec<&str>> {
    let invalid = || Error::InvalidOptions("expand must be an array of strings".to_owned());
    match options.get("expand") {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| entry.as_str().ok_or_else(invalid))
            .collect(),
        Some(_) => Err(invalid()),
    }
}

/// The details that Cashier sends to Stripe for `billable`: `name`, `email`,
/// `phone`, `address`, `preferred_locales` and `metadata`.
///
/// A missing name, email or phone is `null`. A missing address, locale list or
/// metadata map is empty.
fn customer_details<B: Billable>(billable: &B) -> Result<Options> {
    let address = serde_json::to_value(billable.stripe_address().unwrap_or_default())
        .map_err(|e| Error::InvalidOptions(e.to_string()))?;

    let mut details = Options::new();
    details.insert("name", billable.stripe_name());
    details.insert("email", billable.stripe_email());
    details.insert("phone", billable.stripe_phone());
    details.insert("address", address);
    details.insert("preferred_locales", billable.stripe_preferred_locales());
    details.insert(
        "metadata",
        billable.stripe_metadata().into_iter().collect::<Value>(),
    );
    Ok(details)
}

/// Whether Stripe would get no information from `value`.
fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        Value::Bool(_) | Value::Number(_) => false,
    }
}
