//! Invoices, their lines, payments and taxes.

mod document;
mod line_item;
mod payment;
mod tax;

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::Value;
use stripe::StripeError;
use stripe_billing::InvoiceItem;
use stripe_client_core::StripeMethod;
use stripe_shared::{
    ApiErrorsCode, BillingBillResourceInvoicingParentsInvoiceParent as Parent,
    BillingBillResourceInvoicingParentsInvoiceParentType as ParentType,
    BillingBillResourceInvoicingParentsInvoiceSubscriptionParent as SubscriptionParent,
    BillingBillResourceInvoicingTaxesTaxType as TaxType, Customer, DeletedInvoice,
    InvoiceCollectionMethod, InvoiceCustomerTaxExempt, InvoiceStatus, InvoicesResourceInvoiceTaxId,
    TaxId, TaxRate,
};
use stripe_types::{Expandable, List};

pub use document::{
    InvoiceData, InvoiceDocument, InvoiceDocumentAmount, InvoiceDocumentLine, InvoiceFile,
    InvoiceRenderer, RenderError, TaxNote,
};
pub use line_item::InvoiceLineItem;
pub use payment::InvoicePayment;
pub use tax::Tax;

use crate::billable::{Billable, customer_id};
use crate::cashier::Cashier;
use crate::discount::Discount;
use crate::error::{Error, Result, is_not_found};
use crate::money;
use crate::options::Options;
use crate::path;
use crate::payment::Payment;
use crate::store::{BillableId, SubscriptionQuery, SubscriptionScope};
use crate::subscription::remote::{expand, is_card_error};
use crate::time::from_stripe;

/// The expansions that every list of invoice lines asks for, so the tax
/// rates and prices of the lines are objects.
const LINE_EXPANSIONS: [&str; 2] = [
    "data.taxes.tax_rate_details.tax_rate",
    "data.pricing.price_details.price",
];

/// The options of `invoice` that go to the payment of the invoice instead of
/// its creation.
const PAY_OPTIONS: [&str; 5] = [
    "forgive",
    "mandate",
    "off_session",
    "payment_method",
    "source",
];

/// The billable that an invoice belongs to: its key and its Stripe customer
/// ID.
#[derive(Debug, Clone)]
pub(crate) struct Owner {
    pub(crate) id: BillableId,
    pub(crate) customer: String,
}

impl Owner {
    /// The owner from a billable.
    pub(crate) fn of<B: Billable>(billable: &B) -> Result<Self> {
        Ok(Self {
            id: billable.billable_id(),
            customer: customer_id(billable)?.to_owned(),
        })
    }

    /// The owner from the store record of a billable.
    pub(crate) async fn stored(cashier: &Cashier, id: &BillableId) -> Result<Self> {
        let record = cashier
            .store()
            .find_billable(id)
            .await?
            .ok_or_else(|| crate::store::StoreError::BillableNotFound(id.clone()))?;
        let customer = record
            .stripe_id
            .filter(|stripe_id| {
                !stripe_id.trim().is_empty() && !matches!(stripe_id.as_str(), "." | "..")
            })
            .ok_or(Error::InvalidCustomer {
                billable: "the billable of the subscription",
            })?;
        Ok(Self {
            id: id.clone(),
            customer,
        })
    }
}

/// A Stripe invoice of a billable.
///
/// The methods of [`ManagesInvoices`](crate::ManagesInvoices) return it. It
/// keeps the key of the billable that owns it. The amounts come in two
/// forms: a formatted string, such as [`total`](Invoice::total), and the
/// amount in the smallest unit of the currency, such as
/// [`raw_total`](Invoice::raw_total). Formatting uses
/// [`Cashier::format_amount`].
///
/// An upcoming invoice from
/// [`upcoming_invoice`](crate::ManagesInvoices::upcoming_invoice) is a
/// preview: [`is_upcoming`](Invoice::is_upcoming) is `true`, Stripe gives it
/// an ID that starts with `upcoming_`, and the methods that change an
/// invoice return [`Error::InvalidId`] for it.
#[derive(Debug, Clone)]
pub struct Invoice {
    owner: BillableId,
    customer: String,
    stripe: Box<stripe_shared::Invoice>,
    /// The parameters of the preview request, for an upcoming invoice.
    preview: Option<Options>,
}

impl Invoice {
    /// Wraps a Stripe invoice of the Stripe customer of `owner`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when `owner` has no usable Stripe
    /// customer ID, and [`Error::NotOwned`] when the invoice belongs to
    /// another Stripe customer.
    pub fn new<B: Billable>(owner: &B, invoice: stripe_shared::Invoice) -> Result<Self> {
        Self::owned_by(&Owner::of(owner)?, Box::new(invoice), None)
    }

    /// Wraps an invoice after the check that `owner` owns it.
    pub(crate) fn owned_by(
        owner: &Owner,
        invoice: Box<stripe_shared::Invoice>,
        preview: Option<Options>,
    ) -> Result<Self> {
        let customer = invoice.customer.as_ref().map(|c| c.id().as_str());
        if customer != Some(owner.customer.as_str()) {
            return Err(Error::NotOwned {
                kind: "invoice",
                id: invoice
                    .id
                    .as_ref()
                    .map_or_else(|| "upcoming".to_owned(), ToString::to_string),
                customer: owner.customer.clone(),
            });
        }
        Ok(Self {
            owner: owner.id.clone(),
            customer: owner.customer.clone(),
            stripe: invoice,
            preview,
        })
    }

    /// Whether the invoice is a preview of the next invoice, from
    /// [`upcoming_invoice`](crate::ManagesInvoices::upcoming_invoice).
    #[must_use]
    pub fn is_upcoming(&self) -> bool {
        self.preview.is_some()
    }

    /// The ID of the invoice. Stripe sends none for some previews.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.stripe
            .id
            .as_ref()
            .map(stripe_shared::InvoiceId::as_str)
    }

    /// The key of the billable that owns the invoice.
    #[must_use]
    pub fn owner(&self) -> &BillableId {
        &self.owner
    }

    /// When the invoice was created.
    #[must_use]
    pub fn date(&self) -> DateTime<Utc> {
        // Stripe timestamps are always in range; the default is unreachable.
        from_stripe(self.stripe.created).unwrap_or_default()
    }

    /// When payment of the invoice is due, for an invoice that is sent to the
    /// customer.
    #[must_use]
    pub fn due_date(&self) -> Option<DateTime<Utc>> {
        self.stripe.due_date.and_then(from_stripe)
    }

    /// The total after the starting balance of the customer, formatted.
    #[must_use]
    pub fn total(&self) -> String {
        self.format(self.raw_total())
    }

    /// The total after the starting balance of the customer: the invoice
    /// total plus the starting balance, which is negative for a credit.
    #[must_use]
    pub fn raw_total(&self) -> i64 {
        self.stripe.total + self.raw_starting_balance()
    }

    /// The invoice total before the starting balance, formatted.
    #[must_use]
    pub fn real_total(&self) -> String {
        self.format(self.raw_real_total())
    }

    /// The invoice total before the starting balance.
    #[must_use]
    pub fn raw_real_total(&self) -> i64 {
        self.stripe.total
    }

    /// The subtotal before discounts and taxes, formatted.
    #[must_use]
    pub fn subtotal(&self) -> String {
        self.format(self.stripe.subtotal)
    }

    /// The amount due, formatted.
    #[must_use]
    pub fn amount_due(&self) -> String {
        self.format(self.raw_amount_due())
    }

    /// The amount due.
    #[must_use]
    pub fn raw_amount_due(&self) -> i64 {
        self.stripe.amount_due
    }

    /// The amount paid, formatted.
    #[must_use]
    pub fn amount_paid(&self) -> String {
        self.format(self.raw_amount_paid())
    }

    /// The amount paid.
    #[must_use]
    pub fn raw_amount_paid(&self) -> i64 {
        self.stripe.amount_paid
    }

    /// Whether the customer had a credit before the invoice: the starting
    /// balance is negative.
    #[must_use]
    pub fn has_starting_balance(&self) -> bool {
        self.raw_starting_balance() < 0
    }

    /// The balance of the customer before the invoice, formatted.
    #[must_use]
    pub fn starting_balance(&self) -> String {
        self.format(self.raw_starting_balance())
    }

    /// The balance of the customer before the invoice. A credit is negative.
    #[must_use]
    pub fn raw_starting_balance(&self) -> i64 {
        self.stripe.starting_balance
    }

    /// Whether the invoice has an ending balance: it is finalized.
    #[must_use]
    pub fn has_ending_balance(&self) -> bool {
        self.stripe.ending_balance.is_some()
    }

    /// The balance of the customer after the invoice, formatted.
    #[must_use]
    pub fn ending_balance(&self) -> String {
        self.format(self.raw_ending_balance())
    }

    /// The balance of the customer after the invoice, or zero before the
    /// invoice is finalized.
    #[must_use]
    pub fn raw_ending_balance(&self) -> i64 {
        self.stripe.ending_balance.unwrap_or(0)
    }

    /// Whether the invoice used credit from the balance of the customer.
    #[must_use]
    pub fn has_applied_balance(&self) -> bool {
        self.raw_applied_balance() < 0
    }

    /// The balance that the invoice used, formatted.
    #[must_use]
    pub fn applied_balance(&self) -> String {
        self.format(self.raw_applied_balance())
    }

    /// The balance that the invoice used: the starting balance minus the
    /// ending balance. Used credit is negative.
    #[must_use]
    pub fn raw_applied_balance(&self) -> i64 {
        self.raw_starting_balance() - self.raw_ending_balance()
    }

    /// Whether the invoice has discounts.
    #[must_use]
    pub fn has_discount(&self) -> bool {
        !self.stripe.discounts.is_empty()
    }

    /// The discounts of the invoice.
    ///
    /// When Stripe sent the discounts as IDs, fetches the invoice again with
    /// the discounts expanded. The invoice itself does not change.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when a request is needed and there
    /// is no [`Cashier`] for the current code, and [`Error::Stripe`] when
    /// Stripe fails.
    pub async fn discounts(&self) -> Result<Vec<Discount>> {
        if self.stripe.discounts.iter().all(Expandable::is_object) {
            return Ok(self
                .stripe
                .discounts
                .iter()
                .filter_map(Expandable::as_object)
                .cloned()
                .map(Discount::new)
                .collect());
        }
        let expanded = self.fetch(&["discounts"]).await?;
        Ok(expanded
            .discounts
            .into_iter()
            .filter_map(Expandable::into_object)
            .map(Discount::new)
            .collect())
    }

    /// The amount that `discount` took off the invoice, formatted, or `None`
    /// when the discount did not apply.
    #[must_use]
    pub fn discount_for(&self, discount: &Discount) -> Option<String> {
        self.raw_discount_for(discount)
            .map(|amount| self.format(amount))
    }

    /// The amount that `discount` took off the invoice, or `None` when the
    /// discount did not apply.
    #[must_use]
    pub fn raw_discount_for(&self, discount: &Discount) -> Option<i64> {
        self.stripe
            .total_discount_amounts
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|amount| amount.discount.id().as_str() == discount.id())
            .map(|amount| amount.amount)
    }

    /// The amount that every discount took off, formatted.
    #[must_use]
    pub fn discount(&self) -> String {
        self.format(self.raw_discount())
    }

    /// The amount that every discount took off.
    #[must_use]
    pub fn raw_discount(&self) -> i64 {
        self.stripe
            .total_discount_amounts
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|amount| amount.amount)
            .sum()
    }

    /// The sum of the taxes, formatted.
    #[must_use]
    pub fn tax(&self) -> String {
        let total: i64 = self
            .stripe
            .total_taxes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|tax| tax.amount)
            .sum();
        self.format(total)
    }

    /// The taxes of the invoice, each with its tax rate when it has one.
    ///
    /// Sends `GET /tax_rates/{id}` for each tax rate that Stripe sent as an
    /// ID only, once for each ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when a request is needed and there
    /// is no [`Cashier`] for the current code, and [`Error::Stripe`] when
    /// Stripe fails.
    pub async fn taxes(&self) -> Result<Vec<Tax>> {
        let currency = self.currency();
        let mut fetched: HashMap<String, TaxRate> = HashMap::new();
        let mut taxes = Vec::new();
        for tax in self.stripe.total_taxes.as_deref().unwrap_or_default() {
            let rate = match (&tax.type_, &tax.tax_rate_details) {
                (TaxType::TaxRateDetails, Some(details)) => match &details.tax_rate {
                    Expandable::Object(rate) => Some((**rate).clone()),
                    Expandable::Id(id) => {
                        if !fetched.contains_key(id.as_str()) {
                            let rate = fetch_tax_rate(id.as_str()).await?;
                            fetched.insert(id.to_string(), rate);
                        }
                        fetched.get(id.as_str()).cloned()
                    }
                },
                _ => None,
            };
            taxes.push(Tax::new(tax.amount, currency.clone(), rate));
        }
        Ok(taxes)
    }

    /// Whether a subscription or invoice item line of the invoice has taxes.
    ///
    /// Fetches the lines of the invoice.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`invoice_line_items`](Invoice::invoice_line_items).
    pub async fn has_tax(&self) -> Result<bool> {
        Ok(self
            .invoice_line_items(Options::new())
            .await?
            .iter()
            .any(|item| (item.is_invoice_item() || item.is_subscription()) && item.has_tax_rates()))
    }

    /// Whether the customer was not exempt from tax: `customer_tax_exempt`
    /// is `none`.
    #[must_use]
    pub fn is_not_tax_exempt(&self) -> bool {
        self.stripe.customer_tax_exempt == Some(InvoiceCustomerTaxExempt::None)
    }

    /// Whether the customer was exempt from tax: `customer_tax_exempt` is
    /// `exempt`.
    #[must_use]
    pub fn is_tax_exempt(&self) -> bool {
        self.stripe.customer_tax_exempt == Some(InvoiceCustomerTaxExempt::Exempt)
    }

    /// Whether the reverse charge applies: `customer_tax_exempt` is
    /// `reverse`.
    #[must_use]
    pub fn reverse_charge_applies(&self) -> bool {
        self.stripe.customer_tax_exempt == Some(InvoiceCustomerTaxExempt::Reverse)
    }

    /// Whether Stripe charges the default payment method for the invoice.
    #[must_use]
    pub fn charges_automatically(&self) -> bool {
        self.stripe.collection_method == InvoiceCollectionMethod::ChargeAutomatically
    }

    /// Whether Stripe emails the invoice to the customer.
    #[must_use]
    pub fn sends_invoice(&self) -> bool {
        self.stripe.collection_method == InvoiceCollectionMethod::SendInvoice
    }

    /// The lines of the invoice that come from invoice items.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`invoice_line_items`](Invoice::invoice_line_items).
    pub async fn invoice_items(&self) -> Result<Vec<InvoiceLineItem>> {
        let mut items = self.invoice_line_items(Options::new()).await?;
        items.retain(InvoiceLineItem::is_invoice_item);
        Ok(items)
    }

    /// The lines of the invoice that come from subscription items.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`invoice_line_items`](Invoice::invoice_line_items).
    pub async fn subscriptions(&self) -> Result<Vec<InvoiceLineItem>> {
        let mut items = self.invoice_line_items(Options::new()).await?;
        items.retain(InvoiceLineItem::is_subscription);
        Ok(items)
    }

    /// The lines of the invoice.
    ///
    /// Sends `GET /invoices/{id}/lines` with `options`, for example `limit`,
    /// and with the tax rates and prices of the lines expanded. The result is
    /// one page. An upcoming invoice returns the lines it holds, without a
    /// request.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when there is no [`Cashier`] for
    /// the current code, [`Error::InvalidOptions`] when `expand` in `options`
    /// is not a list, and [`Error::Stripe`] when Stripe fails.
    pub async fn invoice_line_items(&self, options: Options) -> Result<Vec<InvoiceLineItem>> {
        let Some(id) = self.id().filter(|_| !self.is_upcoming()) else {
            return Ok(self
                .stripe
                .lines
                .data
                .iter()
                .cloned()
                .map(InvoiceLineItem::new)
                .collect());
        };
        let mut options = options;
        let mut entries = match options.remove("expand") {
            None => Vec::new(),
            Some(Value::Array(entries)) => entries,
            Some(_) => {
                return Err(Error::InvalidOptions(
                    "expand must be an array of strings".to_owned(),
                ));
            }
        };
        for entry in LINE_EXPANSIONS {
            if !entries.iter().any(|existing| existing == entry) {
                entries.push(entry.into());
            }
        }
        options.insert("expand", entries);
        let path = format!("{}/lines", invoice_path(id)?);
        let lines: List<stripe_shared::InvoiceLineItem> =
            Box::pin(Cashier::current()?.request(StripeMethod::Get, &path, &options)).await?;
        Ok(lines.data.into_iter().map(InvoiceLineItem::new).collect())
    }

    /// Adds an invoice item to this draft invoice and fetches the invoice
    /// again.
    ///
    /// Runs [`ManagesInvoices::tab`](crate::ManagesInvoices::tab) for the
    /// owner with `invoice` set to this invoice, in the currency of the
    /// invoice.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] for an upcoming invoice, and the errors
    /// of [`ManagesInvoices::tab`](crate::ManagesInvoices::tab).
    pub async fn tab(
        &mut self,
        description: &str,
        amount: i64,
        options: Options,
    ) -> Result<InvoiceItem> {
        let mut options = options;
        options.insert("invoice", self.required_id()?);
        let cashier = Cashier::current()?;
        let item = create_tab(
            &cashier,
            &self.customer,
            &self.currency(),
            description,
            Some(amount),
            options,
        )
        .await?;
        self.refresh(&[]).await?;
        Ok(item)
    }

    /// Adds an invoice item of a price to this draft invoice and fetches the
    /// invoice again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] for an upcoming invoice, and the errors
    /// of [`ManagesInvoices::tab_price`](crate::ManagesInvoices::tab_price).
    pub async fn tab_price(
        &mut self,
        price: &str,
        quantity: u64,
        options: Options,
    ) -> Result<InvoiceItem> {
        let mut options = options;
        options.insert("invoice", self.required_id()?);
        let cashier = Cashier::current()?;
        let item = create_price_tab(&cashier, &self.customer, price, quantity, options).await?;
        self.refresh(&[]).await?;
        Ok(item)
    }

    /// Fetches the invoice again, with the fields in `expand` expanded, and
    /// keeps it.
    ///
    /// Sends `GET /invoices/{id}`, or for an upcoming invoice the preview
    /// request again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when there is no [`Cashier`] for
    /// the current code, and [`Error::Stripe`] when Stripe fails.
    pub async fn refresh(&mut self, expand_entries: &[&str]) -> Result<()> {
        self.stripe = self.fetch(expand_entries).await?;
        Ok(())
    }

    /// The tax IDs of the Stripe account shown on the invoice.
    #[must_use]
    pub fn account_tax_ids(&self) -> &[Expandable<TaxId>] {
        self.stripe.account_tax_ids.as_deref().unwrap_or_default()
    }

    /// The tax IDs of the customer shown on the invoice.
    #[must_use]
    pub fn customer_tax_ids(&self) -> &[InvoicesResourceInvoiceTaxId] {
        self.stripe.customer_tax_ids.as_deref().unwrap_or_default()
    }

    /// Finalizes this draft invoice.
    ///
    /// Sends `POST /invoices/{id}/finalize` with `options` and keeps the
    /// result.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] for an upcoming invoice,
    /// [`Error::NotInitialised`] when there is no [`Cashier`] for the current
    /// code, and [`Error::Stripe`] when Stripe fails.
    pub async fn finalize(&mut self, options: Options) -> Result<()> {
        self.action("finalize", &options).await
    }

    /// Pays the invoice.
    ///
    /// Sends `POST /invoices/{id}/pay` with `options`, for example
    /// `payment_method` or `off_session`, and keeps the result.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize). A declined card
    /// is [`Error::Stripe`].
    pub async fn pay(&mut self, options: Options) -> Result<()> {
        self.action("pay", &options).await
    }

    /// Emails the invoice to the customer.
    ///
    /// Sends `POST /invoices/{id}/send` with `options` and keeps the result.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize).
    pub async fn send(&mut self, options: Options) -> Result<()> {
        self.action("send", &options).await
    }

    /// Voids the invoice.
    ///
    /// Sends `POST /invoices/{id}/void` with `options` and keeps the result.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize).
    pub async fn void(&mut self, options: Options) -> Result<()> {
        self.action("void", &options).await
    }

    /// Marks the invoice as uncollectible.
    ///
    /// Sends `POST /invoices/{id}/mark_uncollectible` with `options` and
    /// keeps the result.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize).
    pub async fn mark_uncollectible(&mut self, options: Options) -> Result<()> {
        self.action("mark_uncollectible", &options).await
    }

    /// Deletes this draft invoice.
    ///
    /// Sends `DELETE /invoices/{id}` with `options`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize).
    pub async fn delete(self, options: Options) -> Result<()> {
        let path = invoice_path(self.required_id()?)?;
        let _: DeletedInvoice =
            Box::pin(Cashier::current()?.request(StripeMethod::Delete, &path, &options)).await?;
        Ok(())
    }

    /// Whether the status is `open`.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.stripe.status == Some(InvoiceStatus::Open)
    }

    /// Whether the status is `draft`.
    #[must_use]
    pub fn is_draft(&self) -> bool {
        self.stripe.status == Some(InvoiceStatus::Draft)
    }

    /// Whether the status is `paid`.
    #[must_use]
    pub fn is_paid(&self) -> bool {
        self.stripe.status == Some(InvoiceStatus::Paid)
    }

    /// Whether the status is `uncollectible`.
    #[must_use]
    pub fn is_uncollectible(&self) -> bool {
        self.stripe.status == Some(InvoiceStatus::Uncollectible)
    }

    /// Whether the status is `void`.
    #[must_use]
    pub fn is_void(&self) -> bool {
        self.stripe.status == Some(InvoiceStatus::Void)
    }

    /// The payments of the invoice.
    ///
    /// Uses the payments that the invoice holds when it was fetched with
    /// `payments` expanded. Otherwise sends `GET /invoice_payments` for the
    /// invoice. The result is one page.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidId`] for an upcoming invoice,
    /// [`Error::NotInitialised`] when there is no [`Cashier`] for the current
    /// code, and [`Error::Stripe`] when Stripe fails.
    pub async fn payments(&self) -> Result<Vec<InvoicePayment>> {
        if let Some(payments) = &self.stripe.payments {
            return Ok(payments
                .data
                .iter()
                .cloned()
                .map(InvoicePayment::new)
                .collect());
        }
        payments_of_invoice(self.required_id()?).await
    }

    /// The client secret that the front end uses to pay the invoice.
    #[must_use]
    pub fn confirmation_secret(&self) -> Option<&str> {
        self.stripe
            .confirmation_secret
            .as_ref()
            .map(|secret| secret.client_secret.as_str())
    }

    /// The ID of the subscription that the invoice is for.
    #[must_use]
    pub fn subscription_id(&self) -> Option<&str> {
        self.subscription_details()
            .map(|details| details.subscription.id().as_str())
    }

    /// The ID of the quote that the invoice is for.
    #[must_use]
    pub fn quote_id(&self) -> Option<&str> {
        let parent = self.parent()?;
        match parent.type_ {
            ParentType::QuoteDetails => Some(parent.quote_details.as_ref()?.quote.as_str()),
            _ => None,
        }
    }

    /// The subscription details of the invoice, when it is for a
    /// subscription.
    #[must_use]
    pub fn subscription_details(&self) -> Option<&SubscriptionParent> {
        let parent = self.parent()?;
        match parent.type_ {
            ParentType::SubscriptionDetails => parent.subscription_details.as_ref(),
            _ => None,
        }
    }

    /// The time that the prorations of the subscription invoice are
    /// computed for.
    #[must_use]
    pub fn subscription_proration_date(&self) -> Option<DateTime<Utc>> {
        self.subscription_details()?
            .subscription_proration_date
            .and_then(from_stripe)
    }

    /// Replaces the discounts of this draft invoice with a coupon.
    ///
    /// Sends `POST /invoices/{id}` with `discounts[0][coupon]` and `options`,
    /// and keeps the result.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize).
    pub async fn apply_coupon(&mut self, coupon: &str, options: Options) -> Result<()> {
        let mut defaults = Options::new();
        defaults.insert("discounts", serde_json::json!([{ "coupon": coupon }]));
        self.update(&options.merged_over(defaults)).await
    }

    /// Replaces the discounts of this draft invoice with one discount, for
    /// example `{"promotion_code": "promo_123"}`.
    ///
    /// Sends `POST /invoices/{id}` with `discounts[0]` and keeps the result.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finalize`](Invoice::finalize).
    pub async fn apply_discount(&mut self, discount: Options) -> Result<()> {
        let mut options = Options::new();
        options.insert(
            "discounts",
            vec![Value::Object(discount.into_iter().collect())],
        );
        self.update(&options).await
    }

    /// What the invoice is for: a subscription or a quote.
    #[must_use]
    pub fn parent(&self) -> Option<&Parent> {
        self.stripe.parent.as_ref()
    }

    /// The Stripe invoice.
    #[must_use]
    pub fn as_stripe_invoice(&self) -> &stripe_shared::Invoice {
        &self.stripe
    }

    /// The currency code of the invoice, for example `"usd"`.
    fn currency(&self) -> String {
        self.stripe.currency.to_string()
    }

    fn format(&self, amount: i64) -> String {
        money::display(amount, Some(&self.currency()))
    }

    /// The ID, or [`Error::InvalidId`] for an upcoming invoice.
    fn required_id(&self) -> Result<&str> {
        self.id()
            .filter(|_| !self.is_upcoming())
            .ok_or_else(|| Error::InvalidId {
                kind: "invoice",
                id: self.id().unwrap_or_default().to_owned(),
            })
    }

    /// Fetches the invoice, or the preview again, with `expand_entries`.
    async fn fetch(&self, expand_entries: &[&str]) -> Result<Box<stripe_shared::Invoice>> {
        let cashier = Cashier::current()?;
        let invoice = if let Some(preview) = &self.preview {
            let mut options = preview.clone();
            options.insert("customer", self.customer.as_str());
            options.insert("expand", expand_entries);
            Box::pin(cashier.request(StripeMethod::Post, "/invoices/create_preview", &options))
                .await?
        } else {
            let path = invoice_path(self.required_id()?)?;
            Box::pin(cashier.request(StripeMethod::Get, &path, &expand(expand_entries))).await?
        };
        Ok(Box::new(invoice))
    }

    /// Sends `POST /invoices/{id}/{action}` and keeps the result.
    async fn action(&mut self, action: &str, options: &Options) -> Result<()> {
        let path = format!("{}/{action}", invoice_path(self.required_id()?)?);
        *self.stripe =
            Box::pin(Cashier::current()?.request(StripeMethod::Post, &path, options)).await?;
        Ok(())
    }

    /// Sends `POST /invoices/{id}` and keeps the result.
    async fn update(&mut self, options: &Options) -> Result<()> {
        let path = invoice_path(self.required_id()?)?;
        *self.stripe =
            Box::pin(Cashier::current()?.request(StripeMethod::Post, &path, options)).await?;
        Ok(())
    }
}

/// The request path of an invoice.
fn invoice_path(id: &str) -> Result<String> {
    Ok(format!("/invoices/{}", path::id("invoice", id)?))
}

/// Fetches a tax rate.
async fn fetch_tax_rate(id: &str) -> Result<TaxRate> {
    let path = format!("/tax_rates/{}", path::id("tax rate", id)?);
    Box::pin(Cashier::current()?.request(StripeMethod::Get, &path, &Options::new())).await
}

/// The `automatic_tax` parameter: enabled when the configuration calculates
/// taxes, else empty, which the encoder leaves out.
pub(crate) fn automatic_tax(cashier: &Cashier) -> Value {
    if cashier.config().calculate_taxes() {
        serde_json::json!({ "enabled": true })
    } else {
        serde_json::json!({})
    }
}

/// Lists the payments of an invoice.
pub(crate) async fn payments_of_invoice(invoice: &str) -> Result<Vec<InvoicePayment>> {
    let mut options = Options::new();
    options.insert("invoice", invoice);
    list_invoice_payments(&options).await
}

/// Lists the invoice payments made with a payment intent.
pub(crate) async fn payments_of_payment_intent(
    payment_intent: &str,
) -> Result<Vec<InvoicePayment>> {
    let mut options = Options::new();
    options.insert(
        "payment",
        serde_json::json!({ "type": "payment_intent", "payment_intent": payment_intent }),
    );
    list_invoice_payments(&options).await
}

async fn list_invoice_payments(options: &Options) -> Result<Vec<InvoicePayment>> {
    let list: List<stripe_shared::InvoicePayment> =
        Box::pin(Cashier::current()?.request(StripeMethod::Get, "/invoice_payments", options))
            .await?;
    Ok(list.data.into_iter().map(InvoicePayment::new).collect())
}

/// Checks that the options of a tab have `price_data` when taxes are
/// calculated, because Stripe Tax needs the tax behaviour of a price.
pub(crate) fn check_tab_options(cashier: &Cashier, options: &Options) -> Result<()> {
    if cashier.config().calculate_taxes() && !options.contains_key("price_data") {
        return Err(Error::InvalidOptions(
            "a tab needs price_data in its options when taxes are calculated".to_owned(),
        ));
    }
    Ok(())
}

/// Creates an invoice item for `customer`.
pub(crate) async fn create_tab(
    cashier: &Cashier,
    customer: &str,
    currency: &str,
    description: &str,
    amount: Option<i64>,
    options: Options,
) -> Result<InvoiceItem> {
    check_tab_options(cashier, &options)?;
    let mut defaults = Options::new();
    defaults.insert("customer", customer);
    defaults.insert("currency", currency);
    defaults.insert("description", description);
    let mut options = options.merged_over(defaults);
    if let Some(price_data) = options.remove("price_data") {
        let mut merged = Options::new();
        merged.insert("unit_amount_decimal", amount);
        merged.insert("currency", currency);
        let given = match price_data {
            Value::Object(map) => Options::from(map),
            _ => {
                return Err(Error::InvalidOptions(
                    "price_data must be an object".to_owned(),
                ));
            }
        };
        options.insert(
            "price_data",
            Value::Object(given.merged_over(merged).into_iter().collect()),
        );
    } else if options.contains_key("quantity") {
        options.insert_default("unit_amount_decimal", amount);
    } else {
        options.insert("amount", amount);
    }
    Box::pin(cashier.request(StripeMethod::Post, "/invoiceitems", &options)).await
}

/// Creates an invoice item of a price for `customer`.
pub(crate) async fn create_price_tab(
    cashier: &Cashier,
    customer: &str,
    price: &str,
    quantity: u64,
    options: Options,
) -> Result<InvoiceItem> {
    let mut defaults = Options::new();
    defaults.insert("customer", customer);
    defaults.insert("pricing", serde_json::json!({ "price": price }));
    defaults.insert("quantity", quantity);
    Box::pin(cashier.request(
        StripeMethod::Post,
        "/invoiceitems",
        &options.merged_over(defaults),
    ))
    .await
}

/// Creates an invoice for `owner`.
///
/// The currency is the currency of the Stripe customer, or else the
/// configured one; an invoice for a subscription sends none. An invoice for
/// a subscription sends no `pending_invoice_items_behavior`.
pub(crate) async fn create(cashier: &Cashier, owner: &Owner, options: Options) -> Result<Invoice> {
    let customer_path = format!("/customers/{}", path::id("customer", &owner.customer)?);
    let customer: Box<Customer> = Box::new(
        Box::pin(cashier.request(StripeMethod::Get, &customer_path, &Options::new())).await?,
    );
    let mut defaults = Options::new();
    defaults.insert("automatic_tax", automatic_tax(cashier));
    defaults.insert("customer", owner.customer.as_str());
    defaults.insert(
        "currency",
        customer.currency.as_ref().map_or_else(
            || cashier.config().currency().to_owned(),
            ToString::to_string,
        ),
    );
    let mut options = options.merged_over(defaults);
    if options
        .get("subscription")
        .is_some_and(|value| !value.is_null())
    {
        options.remove("currency");
    }
    if options.contains_key("subscription") {
        options.remove("pending_invoice_items_behavior");
    }
    let invoice: Box<stripe_shared::Invoice> =
        Box::new(Box::pin(cashier.request(StripeMethod::Post, "/invoices", &options)).await?);
    Invoice::owned_by(owner, invoice, None)
}

/// Creates an invoice for `owner` with its pending invoice items and pays it,
/// or sends it when it is not charged automatically.
///
/// A declined card returns [`Error::IncompletePayment`] when the last payment
/// of the invoice needs more from the customer, and the card error otherwise.
pub(crate) async fn invoice_now(
    cashier: &Cashier,
    owner: &Owner,
    options: Options,
) -> Result<Invoice> {
    let mut options = options;
    let mut pay_options = Options::new();
    for key in PAY_OPTIONS {
        if let Some(value) = options.remove(key) {
            pay_options.insert(key, value);
        }
    }
    let mut defaults = Options::new();
    defaults.insert("pending_invoice_items_behavior", "include");
    let mut invoice = Box::pin(create(cashier, owner, options.merged_over(defaults))).await?;

    let result = if invoice.charges_automatically() {
        invoice.pay(pay_options).await
    } else {
        invoice.send(Options::new()).await
    };
    match result {
        Ok(()) => Ok(invoice),
        Err(error) if is_card_error(&error) => {
            invoice.refresh(&["payments"]).await?;
            let intent = invoice
                .stripe
                .payments
                .as_ref()
                .and_then(|payments| payments.data.last())
                .and_then(|payment| payment.payment.payment_intent.as_ref())
                .map(|intent| intent.id().to_string());
            if let Some(intent) = intent {
                let path = format!("/payment_intents/{}", path::id("payment intent", &intent)?);
                let intent: Box<stripe_shared::PaymentIntent> = Box::new(
                    Box::pin(cashier.request(StripeMethod::Get, &path, &Options::new())).await?,
                );
                Payment::new(*intent).validate()?;
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

/// Previews the next invoice of `owner`, or returns `None` when Stripe has
/// none to preview.
///
/// Without a subscription, schedule or invoice items in `options`, the first
/// active subscription of the owner in the store is previewed.
pub(crate) async fn upcoming(
    cashier: &Cashier,
    owner: &Owner,
    options: Options,
) -> Result<Option<Invoice>> {
    let mut defaults = Options::new();
    defaults.insert("automatic_tax", automatic_tax(cashier));
    defaults.insert("customer", owner.customer.as_str());
    let mut options = options.merged_over(defaults);
    let has_details = [
        "subscription",
        "subscription_details",
        "schedule",
        "schedule_details",
        "invoice_items",
    ]
    .iter()
    .any(|key| options.get(key).is_some_and(|value| !value.is_null()));
    if !has_details {
        let query = SubscriptionQuery::new()
            .billable(owner.id.clone())
            .scope(SubscriptionScope::Active)
            .deactivate_past_due(cashier.config().deactivate_past_due())
            .deactivate_incomplete(cashier.config().deactivate_incomplete());
        if let Some(active) = cashier
            .store()
            .subscriptions(&query)
            .await?
            .into_iter()
            .next()
        {
            options.insert("subscription", active.stripe_id);
        } else {
            // Stripe previews only a subscription, a schedule or invoice
            // items, so there is nothing to preview.
            return Ok(None);
        }
    }
    match Box::pin(cashier.request::<stripe_shared::Invoice>(
        StripeMethod::Post,
        "/invoices/create_preview",
        &options,
    ))
    .await
    {
        Ok(invoice) => {
            options.remove("customer");
            Invoice::owned_by(owner, Box::new(invoice), Some(options)).map(Some)
        }
        Err(error) if is_not_found(&error) || is_no_upcoming_invoice(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether Stripe answered that there is no upcoming invoice to preview.
fn is_no_upcoming_invoice(error: &Error) -> bool {
    matches!(
        error,
        Error::Stripe(StripeError::Stripe(api_errors, _))
            if api_errors.code == Some(ApiErrorsCode::InvoiceUpcomingNone)
    )
}

/// Fetches an invoice of `owner`, or returns `None` when Stripe answers that
/// it does not exist.
pub(crate) async fn find(cashier: &Cashier, owner: &Owner, id: &str) -> Result<Option<Invoice>> {
    let path = invoice_path(id)?;
    match Box::pin(cashier.request::<stripe_shared::Invoice>(
        StripeMethod::Get,
        &path,
        &Options::new(),
    ))
    .await
    {
        Ok(invoice) => Invoice::owned_by(owner, Box::new(invoice), None).map(Some),
        Err(error) if is_not_found(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Lists the invoices of `owner`: only paid ones unless `include_pending`.
pub(crate) async fn list(
    cashier: &Cashier,
    owner: &Owner,
    include_pending: bool,
    options: Options,
) -> Result<Vec<Invoice>> {
    let mut defaults = Options::new();
    defaults.insert("limit", 24);
    let mut options = options.merged_over(defaults);
    options.insert("customer", owner.customer.as_str());
    let invoices: List<stripe_shared::Invoice> =
        Box::pin(cashier.request(StripeMethod::Get, "/invoices", &options)).await?;
    invoices
        .data
        .into_iter()
        .map(|invoice| Invoice::owned_by(owner, Box::new(invoice), None))
        .filter(|invoice| include_pending || invoice.as_ref().map_or(true, Invoice::is_paid))
        .collect()
}
