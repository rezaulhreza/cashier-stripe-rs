//! The invoices of a billable.

use std::future::Future;

use stripe_billing::InvoiceItem;

use super::Billable;
use super::charges::preferred_currency;
use super::customer::customer_id;
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::invoice::{self, Invoice, InvoiceData, InvoiceFile, InvoicePayment, Owner};
use crate::options::Options;

/// Creates, finds and lists the invoices of a billable.
///
/// Every type that implements [`Billable`] has these methods. They use the
/// [`Cashier`] that [`Cashier::current`] returns and return the errors that
/// [`ManagesCustomer`](crate::ManagesCustomer) describes for all its methods.
/// Amounts are in the smallest unit of the currency. When the configuration
/// calculates taxes, new invoices and previews send
/// `automatic_tax[enabled]=true`.
///
/// ```no_run
/// use cashier::prelude::*;
///
/// # async fn run(user: &impl Billable) -> Result<()> {
/// let invoice = user.invoice_for("One-off setup", 4900, Options::new(), Options::new()).await?;
/// println!("{} paid: {}", invoice.total(), invoice.is_paid());
///
/// for invoice in user.invoices(Options::new()).await? {
///     println!("{} {}", invoice.date(), invoice.total());
/// }
/// # Ok(())
/// # }
/// ```
pub trait ManagesInvoices: Billable {
    /// Adds an invoice item to the next invoice of the Stripe customer.
    ///
    /// Sends `POST /invoiceitems` with `options` over the customer, the
    /// currency and `description`. With `price_data` in `options`, the amount
    /// goes to `price_data[unit_amount_decimal]`; with a `quantity`, to
    /// `unit_amount_decimal` unless `options` sets it; otherwise to `amount`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidOptions`] when the configuration calculates
    /// taxes and `options` has no `price_data`, before any request.
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, and [`Error::Stripe`] when Stripe fails.
    fn tab(
        &self,
        description: &str,
        amount: Option<i64>,
        options: Options,
    ) -> impl Future<Output = Result<InvoiceItem>> + Send;

    /// Adds an invoice item and invoices the Stripe customer at once, like
    /// [`tab`](ManagesInvoices::tab) and then
    /// [`invoice`](ManagesInvoices::invoice).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`tab`](ManagesInvoices::tab) and
    /// [`invoice`](ManagesInvoices::invoice).
    fn invoice_for(
        &self,
        description: &str,
        amount: i64,
        tab_options: Options,
        invoice_options: Options,
    ) -> impl Future<Output = Result<Invoice>> + Send;

    /// Adds an invoice item of a Stripe price to the next invoice.
    ///
    /// Sends `POST /invoiceitems` with `options` over the customer,
    /// `pricing[price]` and `quantity`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, and [`Error::Stripe`] when Stripe fails.
    fn tab_price(
        &self,
        price: &str,
        quantity: u64,
        options: Options,
    ) -> impl Future<Output = Result<InvoiceItem>> + Send;

    /// Adds an invoice item of a Stripe price and invoices the Stripe
    /// customer at once.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`tab_price`](ManagesInvoices::tab_price) and
    /// [`invoice`](ManagesInvoices::invoice).
    fn invoice_price(
        &self,
        price: &str,
        quantity: u64,
        tab_options: Options,
        invoice_options: Options,
    ) -> impl Future<Output = Result<Invoice>> + Send;

    /// Invoices the Stripe customer for its pending invoice items and pays
    /// the invoice at once.
    ///
    /// Creates the invoice like
    /// [`create_invoice`](ManagesInvoices::create_invoice) with
    /// `pending_invoice_items_behavior=include`. The options `forgive`,
    /// `mandate`, `off_session`, `payment_method` and `source` go to the
    /// payment instead. Then sends `POST /invoices/{id}/pay`, or
    /// `POST /invoices/{id}/send` when the invoice is emailed to the
    /// customer.
    ///
    /// # Errors
    ///
    /// Returns [`Error::IncompletePayment`] when the card is declined and the
    /// payment of the invoice needs more from the customer, for example
    /// 3D Secure. Returns [`Error::Stripe`] when Stripe fails, including any
    /// other declined card. Also returns the errors of
    /// [`create_invoice`](ManagesInvoices::create_invoice).
    fn invoice(&self, options: Options) -> impl Future<Output = Result<Invoice>> + Send;

    /// Creates a draft invoice for the Stripe customer.
    ///
    /// Fetches the Stripe customer for its currency, then sends
    /// `POST /invoices` with `options` over the customer, the currency of the
    /// Stripe customer (or else the configured one) and the automatic tax
    /// setting. An invoice for a `subscription` sends no currency and no
    /// `pending_invoice_items_behavior`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the billable has no usable
    /// Stripe customer ID, and [`Error::Stripe`] when Stripe fails.
    fn create_invoice(&self, options: Options) -> impl Future<Output = Result<Invoice>> + Send;

    /// Previews the next invoice of the Stripe customer, or returns `None`.
    ///
    /// Sends `POST /invoices/create_preview` with `options` over the
    /// customer and the automatic tax setting. Without a `subscription`,
    /// `subscription_details`, `schedule`, `schedule_details` or
    /// `invoice_items` in `options`, the newest active subscription in the
    /// store is previewed; without one, `None` returns and nothing is sent.
    /// Returns `None` without a Stripe customer, and when
    /// Stripe answers that there is nothing to preview: status 404 with an
    /// `invalid_request_error`, or the error code `invoice_upcoming_none`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the Stripe customer ID is
    /// blank, `.` or `..`, [`Error::Store`] when the store fails, and
    /// [`Error::Stripe`] for any other Stripe failure.
    fn upcoming_invoice(
        &self,
        options: Options,
    ) -> impl Future<Output = Result<Option<Invoice>>> + Send;

    /// Fetches an invoice of the Stripe customer.
    ///
    /// Sends `GET /invoices/{id}`. Returns `None` when Stripe answers that
    /// the invoice does not exist: status 404 with an
    /// `invalid_request_error`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotOwned`] when the invoice belongs to another
    /// Stripe customer, [`Error::InvalidCustomer`] when the billable has no
    /// usable Stripe customer ID, [`Error::InvalidId`] when `id` is blank,
    /// `.` or `..`, and [`Error::Stripe`] for any other Stripe failure.
    fn find_invoice(&self, id: &str) -> impl Future<Output = Result<Option<Invoice>>> + Send;

    /// Fetches an invoice of the Stripe customer, or fails.
    ///
    /// An application that shows invoices answers [`Error::NotOwned`] with
    /// status 403 and [`Error::NotFound`] with status 404.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the invoice does not exist, and the
    /// errors of [`find_invoice`](ManagesInvoices::find_invoice).
    fn find_invoice_or_fail(&self, id: &str) -> impl Future<Output = Result<Invoice>> + Send;

    /// Fetches an invoice of the Stripe customer and renders it with the
    /// registered invoice renderer.
    ///
    /// The file is named `{filename}.pdf`, or after the product and the
    /// month of the invoice when `filename` is `None`, as
    /// [`Invoice::download`] does. Send [`InvoiceFile::content_type`] and
    /// [`InvoiceFile::content_disposition`] with the bytes.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`find_invoice_or_fail`](ManagesInvoices::find_invoice_or_fail) and of
    /// [`Invoice::pdf`].
    fn download_invoice(
        &self,
        id: &str,
        data: &InvoiceData,
        filename: Option<&str>,
    ) -> impl Future<Output = Result<InvoiceFile>> + Send;

    /// Lists the paid invoices of the Stripe customer.
    ///
    /// Sends `GET /invoices` with the customer, `limit=24` unless `options`
    /// sets a limit, and `options`, for example `starting_after` to read the
    /// next page. Unpaid invoices of the page are left out. Without a Stripe
    /// customer the list is empty and nothing is sent.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when the Stripe customer ID is
    /// blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    fn invoices(&self, options: Options) -> impl Future<Output = Result<Vec<Invoice>>> + Send;

    /// Lists the invoices of the Stripe customer, paid or not, like
    /// [`invoices`](ManagesInvoices::invoices).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`invoices`](ManagesInvoices::invoices).
    fn invoices_including_pending(
        &self,
        options: Options,
    ) -> impl Future<Output = Result<Vec<Invoice>>> + Send;

    /// Lists the invoice payments made with a payment intent.
    ///
    /// Sends `GET /invoice_payments` with `payment[type]=payment_intent`. The
    /// result is one page.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`] when Stripe fails.
    fn invoice_payments_for_payment_intent(
        &self,
        payment_intent: &str,
    ) -> impl Future<Output = Result<Vec<InvoicePayment>>> + Send;

    /// Lists the payments of an invoice.
    ///
    /// Sends `GET /invoice_payments` with `invoice`. The result is one page.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`] when Stripe fails.
    fn invoice_payments_for_invoice(
        &self,
        invoice: &str,
    ) -> impl Future<Output = Result<Vec<InvoicePayment>>> + Send;
}

impl<T: Billable> ManagesInvoices for T {
    async fn tab(
        &self,
        description: &str,
        amount: Option<i64>,
        options: Options,
    ) -> Result<InvoiceItem> {
        let cashier = Cashier::current()?;
        invoice::check_tab_options(&cashier, &options)?;
        let customer = customer_id(self)?;
        let currency = preferred_currency(self, &cashier);
        invoice::create_tab(&cashier, customer, &currency, description, amount, options).await
    }

    async fn invoice_for(
        &self,
        description: &str,
        amount: i64,
        tab_options: Options,
        invoice_options: Options,
    ) -> Result<Invoice> {
        self.tab(description, Some(amount), tab_options).await?;
        self.invoice(invoice_options).await
    }

    async fn tab_price(&self, price: &str, quantity: u64, options: Options) -> Result<InvoiceItem> {
        let cashier = Cashier::current()?;
        invoice::create_price_tab(&cashier, customer_id(self)?, price, quantity, options).await
    }

    async fn invoice_price(
        &self,
        price: &str,
        quantity: u64,
        tab_options: Options,
        invoice_options: Options,
    ) -> Result<Invoice> {
        self.tab_price(price, quantity, tab_options).await?;
        self.invoice(invoice_options).await
    }

    async fn invoice(&self, options: Options) -> Result<Invoice> {
        let owner = Owner::of(self)?;
        let cashier = Cashier::current()?;
        Box::pin(invoice::invoice_now(&cashier, &owner, options)).await
    }

    async fn create_invoice(&self, options: Options) -> Result<Invoice> {
        let owner = Owner::of(self)?;
        let cashier = Cashier::current()?;
        Box::pin(invoice::create(&cashier, &owner, options)).await
    }

    async fn upcoming_invoice(&self, options: Options) -> Result<Option<Invoice>> {
        if !self.has_stripe_id() {
            return Ok(None);
        }
        let owner = Owner::of(self)?;
        let cashier = Cashier::current()?;
        Box::pin(invoice::upcoming(&cashier, &owner, options)).await
    }

    async fn find_invoice(&self, id: &str) -> Result<Option<Invoice>> {
        let owner = Owner::of(self)?;
        let cashier = Cashier::current()?;
        Box::pin(invoice::find(&cashier, &owner, id)).await
    }

    async fn find_invoice_or_fail(&self, id: &str) -> Result<Invoice> {
        self.find_invoice(id).await?.ok_or_else(|| Error::NotFound {
            kind: "invoice",
            id: id.to_owned(),
        })
    }

    async fn download_invoice(
        &self,
        id: &str,
        data: &InvoiceData,
        filename: Option<&str>,
    ) -> Result<InvoiceFile> {
        let invoice = self.find_invoice_or_fail(id).await?;
        match filename {
            Some(filename) => Box::pin(invoice.download_as(filename, data)).await,
            None => Box::pin(invoice.download(data)).await,
        }
    }

    async fn invoices(&self, options: Options) -> Result<Vec<Invoice>> {
        list(self, false, options).await
    }

    async fn invoices_including_pending(&self, options: Options) -> Result<Vec<Invoice>> {
        list(self, true, options).await
    }

    async fn invoice_payments_for_payment_intent(
        &self,
        payment_intent: &str,
    ) -> Result<Vec<InvoicePayment>> {
        invoice::payments_of_payment_intent(payment_intent).await
    }

    async fn invoice_payments_for_invoice(&self, invoice: &str) -> Result<Vec<InvoicePayment>> {
        invoice::payments_of_invoice(invoice).await
    }
}

async fn list<B: Billable>(
    billable: &B,
    include_pending: bool,
    options: Options,
) -> Result<Vec<Invoice>> {
    if !billable.has_stripe_id() {
        return Ok(Vec::new());
    }
    let owner = Owner::of(billable)?;
    let cashier = Cashier::current()?;
    Box::pin(invoice::list(&cashier, &owner, include_pending, options)).await
}
