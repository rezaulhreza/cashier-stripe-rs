//! A payment method of a billable.

use crate::billable::{Billable, ManagesPaymentMethods};
use crate::error::{Error, Result};
use crate::store::BillableId;

/// A Stripe payment method that is attached to the Stripe customer of a
/// billable.
///
/// The methods of [`ManagesPaymentMethods`] return it. It keeps the key of
/// the billable that owns it, so [`delete`](PaymentMethod::delete) can check
/// that it gets the same billable.
#[derive(Debug, Clone)]
pub struct PaymentMethod {
    owner: BillableId,
    method: Box<stripe_shared::PaymentMethod>,
}

impl PaymentMethod {
    /// Wraps a Stripe payment method of the Stripe customer of `owner`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`] when `owner` has no usable Stripe
    /// customer ID, and [`Error::NotOwned`] when the payment method is
    /// attached to another Stripe customer or to none.
    pub fn new<B: Billable>(owner: &B, method: stripe_shared::PaymentMethod) -> Result<Self> {
        let customer = crate::billable::customer_id(owner)?;
        Self::owned_by(owner.billable_id(), customer, Box::new(method))
    }

    /// Wraps a payment method after the check that `customer` owns it.
    pub(crate) fn owned_by(
        owner: BillableId,
        customer: &str,
        method: Box<stripe_shared::PaymentMethod>,
    ) -> Result<Self> {
        let attached_to = method.customer.as_ref().map(|c| c.id().as_str());
        if attached_to != Some(customer) {
            return Err(Error::NotOwned {
                kind: "payment method",
                id: method.id.to_string(),
                customer: customer.to_owned(),
            });
        }
        Ok(Self { owner, method })
    }

    /// The ID of the payment method, for example `"pm_123"`.
    #[must_use]
    pub fn id(&self) -> &str {
        self.method.id.as_str()
    }

    /// The key of the billable that owns the payment method.
    #[must_use]
    pub fn owner(&self) -> &BillableId {
        &self.owner
    }

    /// The Stripe payment method.
    #[must_use]
    pub fn as_stripe_payment_method(&self) -> &stripe_shared::PaymentMethod {
        &self.method
    }

    /// Detaches the payment method from the Stripe customer of `owner`.
    ///
    /// Runs [`ManagesPaymentMethods::delete_payment_method`] on `owner`, so a
    /// default payment method also clears the `pm_type` and `pm_last_four`
    /// columns.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotOwned`] when `owner` is another billable than the
    /// one that owns the payment method, before any request. Also returns the
    /// errors of [`ManagesPaymentMethods::delete_payment_method`].
    pub async fn delete<B: Billable>(&self, owner: &mut B) -> Result<()> {
        if owner.billable_id() != self.owner {
            return Err(Error::NotOwned {
                kind: "payment method",
                id: self.id().to_owned(),
                customer: owner.stripe_id().unwrap_or_default().to_owned(),
            });
        }
        owner.delete_payment_method(self.id()).await
    }
}

/// The default payment method of a Stripe customer: a payment method, or a
/// card, bank account or source attached with the API that came before
/// payment methods.
///
/// The enum is `#[non_exhaustive]`: later releases can add kinds.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum DefaultPaymentMethod {
    /// The default payment method from the invoice settings of the Stripe
    /// customer.
    PaymentMethod(PaymentMethod),
    /// The legacy default source of the Stripe customer.
    Source(Box<stripe_shared::PaymentSource>),
}
