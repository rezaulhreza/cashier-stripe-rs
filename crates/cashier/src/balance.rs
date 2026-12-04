//! Transactions on the balance of a Stripe customer.

use stripe_shared::CustomerBalanceTransactionType as Type;

use crate::billable::Billable;
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::invoice::{self, Invoice, Owner};
use crate::money;
use crate::store::BillableId;

/// One change to the balance of the Stripe customer of a billable.
///
/// A negative amount is a credit: it lowers what the customer pays on the
/// next invoice. A positive amount is a debit.
#[derive(Debug, Clone)]
pub struct CustomerBalanceTransaction {
    owner: Owner,
    transaction: Box<stripe_shared::CustomerBalanceTransaction>,
}

impl CustomerBalanceTransaction {
    /// Wraps a balance transaction of the Stripe customer of `owner`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when `owner` has no usable Stripe
    /// customer ID, and [`Error::NotOwned`] when the transaction belongs to
    /// another Stripe customer.
    pub fn new<B: Billable>(
        owner: &B,
        transaction: stripe_shared::CustomerBalanceTransaction,
    ) -> Result<Self> {
        Self::owned_by(Owner::of(owner)?, Box::new(transaction))
    }

    /// Wraps a transaction after the check that `owner` owns it.
    pub(crate) fn owned_by(
        owner: Owner,
        transaction: Box<stripe_shared::CustomerBalanceTransaction>,
    ) -> Result<Self> {
        if transaction.customer.id().as_str() != owner.customer {
            return Err(Error::NotOwned {
                kind: "customer balance transaction",
                id: transaction.id.to_string(),
                customer: owner.customer,
            });
        }
        Ok(Self { owner, transaction })
    }

    /// The ID of the transaction, for example `"cbtxn_123"`.
    #[must_use]
    pub fn id(&self) -> &str {
        self.transaction.id.as_str()
    }

    /// The key of the billable that owns the transaction.
    #[must_use]
    pub fn owner(&self) -> &BillableId {
        &self.owner.id
    }

    /// The amount, formatted in the currency of the transaction.
    #[must_use]
    pub fn amount(&self) -> String {
        self.format(self.raw_amount())
    }

    /// The amount in the smallest unit of the currency. A credit is
    /// negative.
    #[must_use]
    pub fn raw_amount(&self) -> i64 {
        self.transaction.amount
    }

    /// The balance after the transaction, formatted.
    #[must_use]
    pub fn ending_balance(&self) -> String {
        self.format(self.raw_ending_balance())
    }

    /// The balance after the transaction.
    #[must_use]
    pub fn raw_ending_balance(&self) -> i64 {
        self.transaction.ending_balance
    }

    /// The type of the transaction, for example `"adjustment"` or
    /// `"applied_to_invoice"`.
    #[must_use]
    pub fn balance_type(&self) -> &str {
        self.transaction.type_.as_str()
    }

    /// The ID of the Checkout session that the transaction belongs to.
    #[must_use]
    pub fn checkout_session(&self) -> Option<&str> {
        self.transaction
            .checkout_session
            .as_ref()
            .map(|session| session.id().as_str())
    }

    /// Whether the transaction holds a subscription payment of a Checkout
    /// session.
    #[must_use]
    pub fn is_checkout_session_subscription_payment(&self) -> bool {
        self.transaction.type_ == Type::CheckoutSessionSubscriptionPayment
    }

    /// Whether the transaction returns a subscription payment of a cancelled
    /// Checkout session.
    #[must_use]
    pub fn is_checkout_session_subscription_payment_canceled(&self) -> bool {
        self.transaction.type_ == Type::CheckoutSessionSubscriptionPaymentCanceled
    }

    /// The invoice of the transaction, or `None` when it has none.
    ///
    /// Sends `GET /invoices/{id}` like
    /// [`ManagesInvoices::find_invoice`](crate::ManagesInvoices::find_invoice).
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`ManagesInvoices::find_invoice`](crate::ManagesInvoices::find_invoice).
    pub async fn invoice(&self) -> Result<Option<Invoice>> {
        let Some(id) = self
            .transaction
            .invoice
            .as_ref()
            .and_then(|invoice| invoice.id().as_ref())
        else {
            return Ok(None);
        };
        let cashier = Cashier::current()?;
        Box::pin(invoice::find(&cashier, &self.owner, id.as_str())).await
    }

    /// The Stripe customer balance transaction.
    #[must_use]
    pub fn as_stripe_customer_balance_transaction(
        &self,
    ) -> &stripe_shared::CustomerBalanceTransaction {
        &self.transaction
    }

    fn format(&self, amount: i64) -> String {
        money::display(amount, Some(&self.transaction.currency.to_string()))
    }
}
