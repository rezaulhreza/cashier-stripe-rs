//! One tax amount of an invoice.

use stripe_shared::TaxRate;

use crate::money;

/// One tax amount of an invoice, with the Stripe tax rate it comes from when
/// Stripe names one.
#[derive(Debug, Clone)]
pub struct Tax {
    amount: i64,
    currency: String,
    rate: Option<Box<TaxRate>>,
}

impl Tax {
    /// Creates a tax of `amount` in the smallest unit of `currency`.
    #[must_use]
    pub fn new(amount: i64, currency: impl Into<String>, tax_rate: Option<TaxRate>) -> Self {
        Self {
            amount,
            currency: currency.into(),
            rate: tax_rate.map(Box::new),
        }
    }

    /// The currency code, for example `"usd"`.
    #[must_use]
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// The amount, formatted in the currency, for example `"$1.50"`.
    #[must_use]
    pub fn amount(&self) -> String {
        money::display(self.amount, Some(&self.currency))
    }

    /// The amount in the smallest unit of the currency.
    #[must_use]
    pub fn raw_amount(&self) -> i64 {
        self.amount
    }

    /// Whether the tax is included in the price: the tax rate is inclusive.
    /// A tax without a tax rate is not inclusive.
    #[must_use]
    pub fn is_inclusive(&self) -> bool {
        self.rate.as_ref().is_some_and(|rate| rate.inclusive)
    }

    /// The Stripe tax rate, or `None` when the tax has none, for example a
    /// tax from Stripe Tax.
    #[must_use]
    pub fn tax_rate(&self) -> Option<&TaxRate> {
        self.rate.as_deref()
    }
}
