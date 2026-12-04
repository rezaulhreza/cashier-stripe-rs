//! One payment of an invoice.

use crate::money;

/// One payment of an invoice: a payment intent or charge that pays it, in
/// full or in part.
#[derive(Debug, Clone)]
pub struct InvoicePayment {
    payment: Box<stripe_shared::InvoicePayment>,
}

impl InvoicePayment {
    /// Wraps a Stripe invoice payment.
    #[must_use]
    pub fn new(payment: stripe_shared::InvoicePayment) -> Self {
        Self {
            payment: Box::new(payment),
        }
    }

    /// The amount, formatted in the currency, for example `"$10.00"`.
    #[must_use]
    pub fn amount(&self) -> String {
        money::display(self.raw_amount(), Some(&self.currency()))
    }

    /// The amount paid, or the amount requested while nothing is paid, in
    /// the smallest unit of the currency.
    #[must_use]
    pub fn raw_amount(&self) -> i64 {
        self.payment
            .amount_paid
            .unwrap_or(self.payment.amount_requested)
    }

    /// The currency code, for example `"usd"`.
    #[must_use]
    pub fn currency(&self) -> String {
        self.payment.currency.to_string()
    }

    /// The status, for example `"open"`, `"paid"` or `"canceled"`.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.payment.status
    }

    /// Whether the payment is complete: the status is `paid`.
    #[must_use]
    pub fn is_completed(&self) -> bool {
        self.payment.status == "paid"
    }

    /// The ID of the payment intent of the payment, when it has one.
    #[must_use]
    pub fn payment_intent(&self) -> Option<&str> {
        self.payment
            .payment
            .payment_intent
            .as_ref()
            .map(|intent| intent.id().as_str())
    }

    /// The Stripe invoice payment.
    #[must_use]
    pub fn as_stripe_invoice_payment(&self) -> &stripe_shared::InvoicePayment {
        &self.payment
    }
}
