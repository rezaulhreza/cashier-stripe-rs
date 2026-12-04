//! The invoices of a subscription.

use stripe_types::Expandable;

use super::{IntoPrices, Subscription, remote};
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::invoice::{self, Invoice, Owner};
use crate::options::Options;

/// The parameters of a swap that a preview of the swap sends as
/// `subscription_details`.
const PREVIEW_KEYS: [&str; 5] = [
    "billing_cycle_anchor",
    "cancel_at_period_end",
    "items",
    "proration_behavior",
    "trial_end",
];

/// # Invoices
///
/// These methods read the Stripe customer ID of the owner from the store.
/// Besides the errors in their `# Errors` sections, they return
/// [`Error::NotInitialised`] when there is no [`Cashier`],
/// [`Error::Store`] when the store fails or has no row for the owner, and
/// [`Error::InvalidCustomer`] when the owner has no usable Stripe customer
/// ID.
impl Subscription {
    /// Invoices the Stripe customer for the pending items of this
    /// subscription and pays the invoice at once.
    ///
    /// Runs [`ManagesInvoices::invoice`](crate::ManagesInvoices::invoice) for
    /// the owner with `subscription` set. When the payment is incomplete,
    /// the status of the Stripe subscription is stored before the error
    /// returns.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`ManagesInvoices::invoice`](crate::ManagesInvoices::invoice).
    pub async fn invoice(&mut self, options: Options) -> Result<Invoice> {
        let cashier = Cashier::current()?;
        let owner = Owner::stored(&cashier, &self.billable_id).await?;
        let mut options = options;
        options.insert("subscription", self.stripe_id.as_str());
        match Box::pin(invoice::invoice_now(&cashier, &owner, options)).await {
            Err(error @ Error::IncompletePayment { .. }) => {
                let stripe = remote::retrieve(&cashier, &self.stripe_id, &[]).await?;
                let mut next = self.clone();
                next.stripe_status = stripe.status.clone();
                next.write(&cashier).await?;
                *self = next;
                Err(error)
            }
            other => other,
        }
    }

    /// The latest invoice of the Stripe subscription, or `None`.
    ///
    /// Fetches the subscription with `latest_invoice` and the fields in
    /// `expand` expanded, for example `"latest_invoice.payments"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotOwned`] when the invoice belongs to another
    /// Stripe customer, [`Error::InvalidId`] when the Stripe subscription ID
    /// is blank, `.` or `..`, and [`Error::Stripe`] when Stripe fails.
    pub async fn latest_invoice(&self, expand: &[&str]) -> Result<Option<Invoice>> {
        let cashier = Cashier::current()?;
        let owner = Owner::stored(&cashier, &self.billable_id).await?;
        let mut entries = vec!["latest_invoice"];
        entries.extend_from_slice(expand);
        let stripe = remote::retrieve(&cashier, &self.stripe_id, &entries).await?;
        match stripe
            .latest_invoice
            .clone()
            .and_then(Expandable::into_object)
        {
            Some(latest) => Invoice::owned_by(&owner, Box::new(latest), None).map(Some),
            None => Ok(None),
        }
    }

    /// Previews the next invoice of this subscription, or returns `None`.
    ///
    /// A cancelled subscription has no next invoice: it returns `None` and
    /// sends nothing. Otherwise runs
    /// [`ManagesInvoices::upcoming_invoice`](crate::ManagesInvoices::upcoming_invoice)
    /// with `options` over `subscription`.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`ManagesInvoices::upcoming_invoice`](crate::ManagesInvoices::upcoming_invoice).
    pub async fn upcoming_invoice(&self, options: Options) -> Result<Option<Invoice>> {
        if self.canceled() {
            return Ok(None);
        }
        let mut defaults = Options::new();
        defaults.insert("subscription", self.stripe_id.as_str());
        self.preview(options.merged_over(defaults)).await
    }

    /// Previews the invoice that a swap to `prices` would produce, without
    /// the swap. A cancelled subscription returns `None`.
    ///
    /// Builds the swap like [`swap`](Subscription::swap) does, with the
    /// proration and payment behaviour of this value, and sends its items,
    /// proration behaviour, trial end, billing cycle anchor and
    /// `cancel_at_period_end` as `subscription_details` of
    /// `POST /invoices/create_preview`. `options` go over the preview
    /// parameters.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoPrices`] when `prices` is empty, and
    /// [`Error::SubscriptionUpdateFailure`] when the subscription is
    /// incomplete, both before any request. Also returns the errors of
    /// [`ManagesInvoices::upcoming_invoice`](crate::ManagesInvoices::upcoming_invoice).
    pub async fn preview_invoice(
        &self,
        prices: impl IntoPrices,
        options: Options,
    ) -> Result<Option<Invoice>> {
        let prices: Vec<(String, Options)> = prices
            .into_prices()
            .into_iter()
            .map(|price| (price, Options::new()))
            .collect();
        if prices.is_empty() {
            return Err(Error::NoPrices);
        }
        self.guard_against_incomplete()?;
        if self.canceled() {
            return Ok(None);
        }
        let cashier = Cashier::current()?;
        let payload = self.swap_payload(&cashier, prices, Options::new()).await?;
        let mut details = serde_json::Map::new();
        for (key, value) in payload {
            if PREVIEW_KEYS.contains(&key.as_str()) {
                details.insert(key, value);
            }
        }
        let mut defaults = Options::new();
        defaults.insert("subscription", self.stripe_id.as_str());
        defaults.insert("subscription_details", serde_json::Value::Object(details));
        self.preview(options.merged_over(defaults)).await
    }

    /// The paid invoices of this subscription, like
    /// [`ManagesInvoices::invoices`](crate::ManagesInvoices::invoices) with
    /// `subscription` set.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`ManagesInvoices::invoices`](crate::ManagesInvoices::invoices).
    pub async fn invoices(&self, options: Options) -> Result<Vec<Invoice>> {
        self.list_invoices(false, options).await
    }

    /// The invoices of this subscription, paid or not.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`ManagesInvoices::invoices`](crate::ManagesInvoices::invoices).
    pub async fn invoices_including_pending(&self, options: Options) -> Result<Vec<Invoice>> {
        self.list_invoices(true, options).await
    }

    async fn list_invoices(&self, include_pending: bool, options: Options) -> Result<Vec<Invoice>> {
        let cashier = Cashier::current()?;
        let owner = Owner::stored(&cashier, &self.billable_id).await?;
        let mut options = options;
        options.insert("subscription", self.stripe_id.as_str());
        Box::pin(invoice::list(&cashier, &owner, include_pending, options)).await
    }

    async fn preview(&self, options: Options) -> Result<Option<Invoice>> {
        let cashier = Cashier::current()?;
        let owner = Owner::stored(&cashier, &self.billable_id).await?;
        Box::pin(invoice::upcoming(&cashier, &owner, options)).await
    }
}
