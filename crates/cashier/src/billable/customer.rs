//! Stripe customer management for a billable.

use std::any::type_name;
use std::future::Future;

use serde_json::Value;
use stripe_client_core::StripeMethod;
use stripe_shared::{Customer, CustomerTaxExempt, DeletedTaxId, TaxId};
use stripe_types::List;

use super::Billable;
use super::discounts::{self, Target};
use super::tax_ids::tax_id_path;
use crate::balance::CustomerBalanceTransaction;
use crate::cashier::{Cashier, RequestOptions};
use crate::discount::{Discount, PromotionCode};
use crate::error::{Error, Result, is_not_found};
use crate::invoice::Owner;
use crate::money;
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
/// // `MemoryStore` keeps IDs in memory. An application uses the sqlx store crate.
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

    /// Lists the tax IDs of the Stripe customer.
    ///
    /// Sends `GET /customers/{id}/tax_ids`. `options` are sent as query
    /// parameters, for example `limit`. The result is one page of the list.
    /// Stripe's default page size applies, and the result does not say whether
    /// more pages exist.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`, and [`Error::Stripe`] when
    /// Stripe fails. Also returns the errors shared by all methods, described on
    /// [`ManagesCustomer`].
    fn tax_ids(&self, options: Options) -> impl Future<Output = Result<Vec<TaxId>>> + Send;

    /// Fetches one tax ID of the Stripe customer.
    ///
    /// Sends `GET /customers/{id}/tax_ids/{tax_id}`. Returns `None` when
    /// Stripe answers that the tax ID does not exist: status 404 with an
    /// `invalid_request_error`. Stripe gives the same answer when the Stripe
    /// customer is deleted or unknown, so that case also returns `None`. Any
    /// other Stripe error, including rate limits and key or permission
    /// failures, is returned as [`Error::Stripe`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`. Returns
    /// [`Error::InvalidTaxId`] when `id` is blank, `.` or `..`, before
    /// anything is sent. Returns [`Error::Stripe`] when Stripe fails and the
    /// tax ID is not reported as missing. Also returns
    /// the errors shared by all methods, described on [`ManagesCustomer`].
    fn find_tax_id(&self, id: &str) -> impl Future<Output = Result<Option<TaxId>>> + Send;

    /// Adds a tax ID to the Stripe customer.
    ///
    /// Sends `POST /customers/{id}/tax_ids`. `type_` is the Stripe tax ID type,
    /// for example `"eu_vat"`, and `value` is the number, for example
    /// `"BE0123456789"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`, and [`Error::Stripe`] when
    /// Stripe fails, for example when it rejects the type or the value. Also returns
    /// the errors shared by all methods, described on [`ManagesCustomer`].
    fn create_tax_id(&self, type_: &str, value: &str)
    -> impl Future<Output = Result<TaxId>> + Send;

    /// Deletes one tax ID of the Stripe customer.
    ///
    /// Sends `DELETE /customers/{id}/tax_ids/{tax_id}`. Returns `Ok` when
    /// Stripe answers that the tax ID does not exist: status 404 with an
    /// `invalid_request_error`. Stripe gives the same answer when the Stripe
    /// customer is deleted or unknown, so that case also returns `Ok`. Any
    /// other Stripe error, including rate limits and key or permission
    /// failures, is returned as [`Error::Stripe`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no Stripe
    /// customer ID, or the ID is blank, `.` or `..`. Returns
    /// [`Error::InvalidTaxId`] when `id` is blank, `.` or `..`, before
    /// anything is sent. Returns [`Error::Stripe`] when Stripe fails and the
    /// tax ID is not reported as missing. Also returns
    /// the errors shared by all methods, described on [`ManagesCustomer`].
    fn delete_tax_id(&self, id: &str) -> impl Future<Output = Result<()>> + Send;

    /// Whether the Stripe customer is not exempt from tax.
    ///
    /// This is `true` when the `tax_exempt` field of the Stripe customer is
    /// `none`. It is `false` for `exempt`, for `reverse`, and when the field is
    /// not set. Fetches the Stripe customer with
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer).
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer).
    fn is_not_tax_exempt(&self) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the Stripe customer is exempt from tax.
    ///
    /// This is `true` when the `tax_exempt` field of the Stripe customer is
    /// `exempt`. It is `false` for `none`, for `reverse`, and when the field is
    /// not set. Fetches the Stripe customer with
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer).
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer).
    fn is_tax_exempt(&self) -> impl Future<Output = Result<bool>> + Send;

    /// Whether the reverse charge applies to the Stripe customer.
    ///
    /// This is `true` when the `tax_exempt` field of the Stripe customer is
    /// `reverse`. It is `false` for `none`, for `exempt`, and when the field is
    /// not set. Fetches the Stripe customer with
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer).
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`as_stripe_customer`](ManagesCustomer::as_stripe_customer).
    fn reverse_charge_applies(&self) -> impl Future<Output = Result<bool>> + Send;

    /// The first discount of the primary subscription, or `None`.
    ///
    /// The primary subscription is the one of type `"default"`, or else the
    /// first one with the Stripe status `active`. A Stripe customer has no
    /// discount of its own in the current Stripe API, so the discount comes
    /// from the subscription. See [`Subscription::discount`](crate::Subscription::discount).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Store`] when the store fails, and the errors of
    /// [`Subscription::discount`](crate::Subscription::discount).
    fn discount(&self) -> impl Future<Output = Result<Option<Discount>>> + Send;

    /// The discounts of every subscription of the billable.
    ///
    /// Fetches each Stripe subscription. See
    /// [`Subscription::discounts`](crate::Subscription::discounts).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Store`] when the store fails, and the errors of
    /// [`Subscription::discounts`](crate::Subscription::discounts).
    fn discounts(&self) -> impl Future<Output = Result<Vec<Discount>>> + Send;

    /// Applies a coupon to the primary subscription: the one of type
    /// `"default"`, or else the first one with the Stripe status `active`.
    ///
    /// Without such a subscription nothing is sent. See
    /// [`Subscription::apply_coupon`](crate::Subscription::apply_coupon).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, [`Error::Store`] when the store fails, and the
    /// errors of [`Subscription::apply_coupon`](crate::Subscription::apply_coupon).
    fn apply_coupon(&self, coupon: &str) -> impl Future<Output = Result<()>> + Send;

    /// Applies a coupon to the subscriptions of `types` whose Stripe status
    /// is `active`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_coupon`](ManagesCustomer::apply_coupon).
    fn apply_coupon_for(
        &self,
        coupon: &str,
        types: &[&str],
    ) -> impl Future<Output = Result<()>> + Send;

    /// Applies a coupon to every subscription whose Stripe status is
    /// `active`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_coupon`](ManagesCustomer::apply_coupon).
    fn apply_coupon_to_all_subscriptions(
        &self,
        coupon: &str,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Applies a promotion code, by its ID, to the primary subscription, as
    /// [`apply_coupon`](ManagesCustomer::apply_coupon) does for a coupon.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_coupon`](ManagesCustomer::apply_coupon).
    fn apply_promotion_code(&self, promotion_code: &str)
    -> impl Future<Output = Result<()>> + Send;

    /// Applies a promotion code, by its ID, to the subscriptions of `types`
    /// whose Stripe status is `active`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_coupon`](ManagesCustomer::apply_coupon).
    fn apply_promotion_code_for(
        &self,
        promotion_code: &str,
        types: &[&str],
    ) -> impl Future<Output = Result<()>> + Send;

    /// Applies a promotion code, by its ID, to every subscription whose
    /// Stripe status is `active`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_coupon`](ManagesCustomer::apply_coupon).
    fn apply_promotion_code_to_all_subscriptions(
        &self,
        promotion_code: &str,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Finds a promotion code by the code that customers enter, for example
    /// `"WELCOME"`.
    ///
    /// Sends `GET /promotion_codes` with `code`, `limit=1` and `options`, for
    /// example `{"active": true}`, and returns the first result. The Stripe
    /// customer is not needed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`] when Stripe fails. Also returns the errors
    /// shared by all methods, described on [`ManagesCustomer`].
    fn find_promotion_code(
        &self,
        code: &str,
        options: Options,
    ) -> impl Future<Output = Result<Option<PromotionCode>>> + Send;

    /// Finds an active promotion code by the code that customers enter, like
    /// [`find_promotion_code`](ManagesCustomer::find_promotion_code) with
    /// `active=true`.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`find_promotion_code`](ManagesCustomer::find_promotion_code).
    fn find_active_promotion_code(
        &self,
        code: &str,
        options: Options,
    ) -> impl Future<Output = Result<Option<PromotionCode>>> + Send;

    /// The balance of the Stripe customer, formatted in the currency of the
    /// billable, for example `"-$5.00"` for a credit.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`raw_balance`](ManagesCustomer::raw_balance).
    fn balance(&self) -> impl Future<Output = Result<String>> + Send;

    /// The balance of the Stripe customer in the smallest unit of the
    /// currency. A credit is negative. Without a Stripe customer it is zero
    /// and nothing is sent.
    ///
    /// Fetches the Stripe customer.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the Stripe customer ID is
    /// blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    fn raw_balance(&self) -> impl Future<Output = Result<i64>> + Send;

    /// The newest balance transactions of the Stripe customer.
    ///
    /// Sends `GET /customers/{id}/balance_transactions` with `limit` and
    /// `options`. Without a Stripe customer the list is empty and nothing is
    /// sent.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the Stripe customer ID is
    /// blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    fn balance_transactions(
        &self,
        limit: u64,
        options: Options,
    ) -> impl Future<Output = Result<Vec<CustomerBalanceTransaction>>> + Send;

    /// Adds a credit of `amount` to the balance of the Stripe customer: a
    /// transaction of minus `amount`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_balance`](ManagesCustomer::apply_balance).
    fn credit_balance(
        &self,
        amount: i64,
        description: Option<&str>,
        options: Options,
    ) -> impl Future<Output = Result<CustomerBalanceTransaction>> + Send;

    /// Adds a debit of `amount` to the balance of the Stripe customer.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`apply_balance`](ManagesCustomer::apply_balance).
    fn debit_balance(
        &self,
        amount: i64,
        description: Option<&str>,
        options: Options,
    ) -> impl Future<Output = Result<CustomerBalanceTransaction>> + Send;

    /// Adds a transaction of `amount` to the balance of the Stripe customer.
    /// A negative amount is a credit.
    ///
    /// Sends `POST /customers/{id}/balance_transactions` with `options` over
    /// the amount, the currency of the billable and the description when it
    /// is given.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, and [`Error::Stripe`] when Stripe fails.
    fn apply_balance(
        &self,
        amount: i64,
        description: Option<&str>,
        options: Options,
    ) -> impl Future<Output = Result<CustomerBalanceTransaction>> + Send;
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

    async fn tax_ids(&self, options: Options) -> Result<Vec<TaxId>> {
        let path = format!("{}/tax_ids", customer_path(self)?);
        let list: List<TaxId> = Cashier::current()?
            .request(StripeMethod::Get, &path, &options)
            .await?;
        Ok(list.data)
    }

    async fn find_tax_id(&self, id: &str) -> Result<Option<TaxId>> {
        let path = tax_id_path(&customer_path(self)?, id)?;
        match Cashier::current()?
            .request(StripeMethod::Get, &path, &Options::new())
            .await
        {
            Ok(tax_id) => Ok(Some(tax_id)),
            Err(error) if is_not_found(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn create_tax_id(&self, type_: &str, value: &str) -> Result<TaxId> {
        let path = format!("{}/tax_ids", customer_path(self)?);
        let mut options = Options::new();
        options.insert("type", type_);
        options.insert("value", value);
        Cashier::current()?
            .request(StripeMethod::Post, &path, &options)
            .await
    }

    async fn delete_tax_id(&self, id: &str) -> Result<()> {
        let path = tax_id_path(&customer_path(self)?, id)?;
        match Cashier::current()?
            .request::<DeletedTaxId>(StripeMethod::Delete, &path, &Options::new())
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if is_not_found(&error) => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn is_not_tax_exempt(&self) -> Result<bool> {
        let customer = self.as_stripe_customer(&[]).await?;
        Ok(matches!(customer.tax_exempt, Some(CustomerTaxExempt::None)))
    }

    async fn is_tax_exempt(&self) -> Result<bool> {
        let customer = self.as_stripe_customer(&[]).await?;
        Ok(matches!(
            customer.tax_exempt,
            Some(CustomerTaxExempt::Exempt)
        ))
    }

    async fn reverse_charge_applies(&self) -> Result<bool> {
        let customer = self.as_stripe_customer(&[]).await?;
        Ok(matches!(
            customer.tax_exempt,
            Some(CustomerTaxExempt::Reverse)
        ))
    }

    async fn discount(&self) -> Result<Option<Discount>> {
        match discounts::primary_subscription(self).await? {
            Some(subscription) => subscription.discount().await,
            None => Ok(None),
        }
    }

    async fn discounts(&self) -> Result<Vec<Discount>> {
        let mut all = Vec::new();
        for subscription in crate::ManagesSubscriptions::subscriptions(self).await? {
            all.extend(subscription.discounts().await?);
        }
        Ok(all)
    }

    async fn apply_coupon(&self, coupon: &str) -> Result<()> {
        discounts::apply(self, "coupon", coupon, Target::Primary).await
    }

    async fn apply_coupon_for(&self, coupon: &str, types: &[&str]) -> Result<()> {
        discounts::apply(self, "coupon", coupon, Target::Types(types)).await
    }

    async fn apply_coupon_to_all_subscriptions(&self, coupon: &str) -> Result<()> {
        discounts::apply(self, "coupon", coupon, Target::All).await
    }

    async fn apply_promotion_code(&self, promotion_code: &str) -> Result<()> {
        discounts::apply(self, "promotion_code", promotion_code, Target::Primary).await
    }

    async fn apply_promotion_code_for(&self, promotion_code: &str, types: &[&str]) -> Result<()> {
        discounts::apply(self, "promotion_code", promotion_code, Target::Types(types)).await
    }

    async fn apply_promotion_code_to_all_subscriptions(&self, promotion_code: &str) -> Result<()> {
        discounts::apply(self, "promotion_code", promotion_code, Target::All).await
    }

    async fn find_promotion_code(
        &self,
        code: &str,
        options: Options,
    ) -> Result<Option<PromotionCode>> {
        discounts::find_promotion_code(code, options).await
    }

    async fn find_active_promotion_code(
        &self,
        code: &str,
        options: Options,
    ) -> Result<Option<PromotionCode>> {
        let mut options = options;
        options.insert("active", true);
        discounts::find_promotion_code(code, options).await
    }

    async fn balance(&self) -> Result<String> {
        let raw = self.raw_balance().await?;
        Ok(money::display(raw, self.preferred_currency().as_deref()))
    }

    async fn raw_balance(&self) -> Result<i64> {
        if !self.has_stripe_id() {
            return Ok(0);
        }
        Ok(Box::pin(self.as_stripe_customer(&[]))
            .await?
            .balance
            .unwrap_or(0))
    }

    async fn balance_transactions(
        &self,
        limit: u64,
        options: Options,
    ) -> Result<Vec<CustomerBalanceTransaction>> {
        if !self.has_stripe_id() {
            return Ok(Vec::new());
        }
        let owner = Owner::of(self)?;
        let path = format!("{}/balance_transactions", customer_path(self)?);
        let mut defaults = Options::new();
        defaults.insert("limit", limit);
        let list: List<stripe_shared::CustomerBalanceTransaction> = Box::pin(
            Cashier::current()?.request(StripeMethod::Get, &path, &options.merged_over(defaults)),
        )
        .await?;
        list.data
            .into_iter()
            .map(|transaction| {
                CustomerBalanceTransaction::owned_by(owner.clone(), Box::new(transaction))
            })
            .collect()
    }

    async fn credit_balance(
        &self,
        amount: i64,
        description: Option<&str>,
        options: Options,
    ) -> Result<CustomerBalanceTransaction> {
        self.apply_balance(-amount, description, options).await
    }

    async fn debit_balance(
        &self,
        amount: i64,
        description: Option<&str>,
        options: Options,
    ) -> Result<CustomerBalanceTransaction> {
        self.apply_balance(amount, description, options).await
    }

    async fn apply_balance(
        &self,
        amount: i64,
        description: Option<&str>,
        options: Options,
    ) -> Result<CustomerBalanceTransaction> {
        let owner = Owner::of(self)?;
        let cashier = Cashier::current()?;
        let path = format!("{}/balance_transactions", customer_path(self)?);
        let mut defaults = Options::new();
        defaults.insert("amount", amount);
        defaults.insert(
            "currency",
            self.preferred_currency()
                .unwrap_or_else(|| cashier.config().currency().to_owned()),
        );
        if let Some(description) = description {
            defaults.insert("description", description);
        }
        let transaction: Box<stripe_shared::CustomerBalanceTransaction> = Box::new(
            Box::pin(cashier.request(StripeMethod::Post, &path, &options.merged_over(defaults)))
                .await?,
        );
        CustomerBalanceTransaction::owned_by(owner, transaction)
    }
}

/// The part of a billing portal session that Cashier reads.
#[derive(miniserde::Deserialize)]
struct PortalSession {
    url: String,
}

/// Returns the Stripe customer ID of `billable`, or an error when it has none
/// or the ID is blank, `.` or `..`.
pub(crate) fn customer_id<B: Billable>(billable: &B) -> Result<&str> {
    billable
        .stripe_id()
        .filter(|id| !id.trim().is_empty() && !matches!(*id, "." | ".."))
        .ok_or(Error::InvalidCustomer {
            billable: type_name::<B>(),
        })
}

/// The request path of the Stripe customer of `billable`.
pub(crate) fn customer_path<B: Billable>(billable: &B) -> Result<String> {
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
