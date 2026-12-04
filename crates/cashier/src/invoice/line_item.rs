//! One line of an invoice.

use chrono::{DateTime, Utc};
use stripe_shared::{
    BillingBillResourceInvoicingLinesCommonProrationDetails as ProrationDetails,
    BillingBillResourceInvoicingLinesParentsInvoiceLineItemParent as Parent,
    BillingBillResourceInvoicingLinesParentsInvoiceLineItemParentType as ParentType,
    BillingBillResourceInvoicingTaxesTax as LineTax,
    BillingBillResourceInvoicingTaxesTaxTaxBehavior as TaxBehavior,
    BillingBillResourceInvoicingTaxesTaxType as TaxType, Price, TaxRate,
};

use crate::money;
use crate::time::from_stripe;

/// One line of an invoice: a subscription item or an invoice item.
///
/// [`Invoice::invoice_line_items`](crate::Invoice::invoice_line_items)
/// fetches the lines with their tax rates and prices expanded, so the reads
/// here send no request. A tax rate or price that is only an ID counts as
/// absent.
#[derive(Debug, Clone)]
pub struct InvoiceLineItem {
    item: Box<stripe_shared::InvoiceLineItem>,
}

impl InvoiceLineItem {
    /// Wraps a Stripe invoice line item.
    #[must_use]
    pub fn new(item: stripe_shared::InvoiceLineItem) -> Self {
        Self {
            item: Box::new(item),
        }
    }

    /// The amount of the line, formatted in its currency.
    #[must_use]
    pub fn total(&self) -> String {
        self.format(self.item.amount)
    }

    /// The unit amount, in the smallest unit of the currency, from the
    /// pricing of the line. A fraction of the smallest unit is dropped.
    #[must_use]
    pub fn unit_amount(&self) -> Option<i64> {
        let decimal = self.item.pricing.as_ref()?.unit_amount_decimal.as_deref()?;
        decimal.split('.').next()?.parse().ok()
    }

    /// The unit amount, formatted in the currency of the line. Zero when the
    /// line has no unit amount.
    #[must_use]
    pub fn formatted_unit_amount(&self) -> String {
        self.format(self.unit_amount().unwrap_or(0))
    }

    /// The unit amount without tax, formatted in the currency of the line.
    ///
    /// With an inclusive tax, this is the taxable amount of that tax divided
    /// by the quantity, rounded. Otherwise it is the unit amount.
    #[must_use]
    pub fn unit_amount_excluding_tax(&self) -> String {
        let inclusive = self
            .taxes()
            .iter()
            .find(|tax| tax.tax_behavior == TaxBehavior::Inclusive);
        if let Some(tax) = inclusive {
            let quantity = self.item.quantity.filter(|q| *q > 0).unwrap_or(1);
            let taxable = tax.taxable_amount.unwrap_or(0);
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                reason = "amounts and quantities are far below 2^52"
            )]
            let unit = (taxable as f64 / quantity as f64).round() as i64;
            return self.format(unit);
        }
        self.format(self.unit_amount().unwrap_or(0))
    }

    /// Whether the line has both an inclusive and an exclusive tax rate.
    #[must_use]
    pub fn has_both_inclusive_and_exclusive_tax(&self) -> bool {
        self.inclusive_tax_percentage() != 0.0 && self.exclusive_tax_percentage() != 0.0
    }

    /// The sum of the percentages of the inclusive tax rates of the line.
    #[must_use]
    pub fn inclusive_tax_percentage(&self) -> f64 {
        self.tax_percentage(true)
    }

    /// The sum of the percentages of the exclusive tax rates of the line.
    #[must_use]
    pub fn exclusive_tax_percentage(&self) -> f64 {
        self.tax_percentage(false)
    }

    fn tax_percentage(&self, inclusive: bool) -> f64 {
        self.tax_rate_details()
            .into_iter()
            .filter(|rate| rate.inclusive == inclusive)
            .map(|rate| rate.percentage)
            .sum()
    }

    /// Whether the line has taxes.
    #[must_use]
    pub fn has_tax_rates(&self) -> bool {
        !self.taxes().is_empty()
    }

    /// The taxes of the line.
    #[must_use]
    pub fn taxes(&self) -> &[LineTax] {
        self.item.taxes.as_deref().unwrap_or_default()
    }

    /// The expanded tax rates of the taxes of the line.
    #[must_use]
    pub fn tax_rate_details(&self) -> Vec<&TaxRate> {
        self.taxes()
            .iter()
            .filter(|tax| tax.type_ == TaxType::TaxRateDetails)
            .filter_map(|tax| tax.tax_rate_details.as_ref()?.tax_rate.as_object())
            .collect()
    }

    /// The sum of the tax amounts of the line, in the smallest unit of the
    /// currency.
    #[must_use]
    pub fn total_tax_amount(&self) -> i64 {
        self.taxes().iter().map(|tax| tax.amount).sum()
    }

    /// The tax behaviour of the price of the line, for example `"exclusive"`.
    #[must_use]
    pub fn tax_behavior(&self) -> Option<&str> {
        self.price()?
            .tax_behavior
            .as_ref()
            .map(stripe_shared::PriceTaxBehavior::as_str)
    }

    /// The start of the period of the line.
    #[must_use]
    pub fn period_start(&self) -> Option<DateTime<Utc>> {
        from_stripe(self.item.period.start)
    }

    /// The end of the period of the line.
    #[must_use]
    pub fn period_end(&self) -> Option<DateTime<Utc>> {
        from_stripe(self.item.period.end)
    }

    /// Whether the period starts and ends at the same time.
    #[must_use]
    pub fn period_start_and_end_are_equal(&self) -> bool {
        self.item.period.start == self.item.period.end
    }

    /// Whether the line comes from a subscription item.
    #[must_use]
    pub fn is_subscription(&self) -> bool {
        self.parent()
            .is_some_and(|parent| parent.type_ == ParentType::SubscriptionItemDetails)
    }

    /// Whether the line comes from an invoice item.
    #[must_use]
    pub fn is_invoice_item(&self) -> bool {
        self.parent()
            .is_some_and(|parent| parent.type_ == ParentType::InvoiceItemDetails)
    }

    /// The ID of the subscription that the line comes from.
    #[must_use]
    pub fn subscription_id(&self) -> Option<&str> {
        let parent = self.parent()?;
        match parent.type_ {
            ParentType::SubscriptionItemDetails => parent
                .subscription_item_details
                .as_ref()?
                .subscription
                .as_deref(),
            _ => None,
        }
    }

    /// The ID of the subscription item that the line comes from.
    #[must_use]
    pub fn subscription_item_id(&self) -> Option<&str> {
        let parent = self.parent()?;
        match parent.type_ {
            ParentType::SubscriptionItemDetails => Some(
                parent
                    .subscription_item_details
                    .as_ref()?
                    .subscription_item
                    .as_str(),
            ),
            _ => None,
        }
    }

    /// The ID of the invoice item that the line comes from.
    #[must_use]
    pub fn invoice_item_id(&self) -> Option<&str> {
        let parent = self.parent()?;
        match parent.type_ {
            ParentType::InvoiceItemDetails => {
                Some(parent.invoice_item_details.as_ref()?.invoice_item.as_str())
            }
            _ => None,
        }
    }

    /// Whether the line is a proration.
    #[must_use]
    pub fn is_proration(&self) -> bool {
        self.parent().is_some_and(|parent| match parent.type_ {
            ParentType::SubscriptionItemDetails => parent
                .subscription_item_details
                .as_ref()
                .is_some_and(|details| details.proration),
            ParentType::InvoiceItemDetails => parent
                .invoice_item_details
                .as_ref()
                .is_some_and(|details| details.proration),
            _ => false,
        })
    }

    /// The details of the proration, when the line is one.
    #[must_use]
    pub fn proration_details(&self) -> Option<&ProrationDetails> {
        let parent = self.parent()?;
        match parent.type_ {
            ParentType::SubscriptionItemDetails => parent
                .subscription_item_details
                .as_ref()?
                .proration_details
                .as_ref(),
            ParentType::InvoiceItemDetails => parent
                .invoice_item_details
                .as_ref()?
                .proration_details
                .as_ref(),
            _ => None,
        }
    }

    /// The ID of the price of the line.
    #[must_use]
    pub fn price_id(&self) -> Option<&str> {
        let details = self.item.pricing.as_ref()?.price_details.as_ref()?;
        Some(details.price.id().as_str())
    }

    /// The expanded price of the line.
    #[must_use]
    pub fn price(&self) -> Option<&Price> {
        self.item
            .pricing
            .as_ref()?
            .price_details
            .as_ref()?
            .price
            .as_object()
    }

    /// Where the line comes from.
    #[must_use]
    pub fn parent(&self) -> Option<&Parent> {
        self.item.parent.as_ref()
    }

    /// The Stripe invoice line item.
    #[must_use]
    pub fn as_stripe_invoice_line_item(&self) -> &stripe_shared::InvoiceLineItem {
        &self.item
    }

    fn format(&self, amount: i64) -> String {
        money::display(amount, Some(&self.item.currency.to_string()))
    }
}
