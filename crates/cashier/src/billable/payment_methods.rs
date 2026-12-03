//! The default payment method of a billable.

use std::future::Future;

use stripe_client_core::StripeMethod;
use stripe_shared::{Customer, PaymentMethod};

use super::Billable;
use super::customer::{customer_id, customer_path};
use crate::cashier::Cashier;
use crate::error::Result;
use crate::options::Options;
use crate::path;

/// Manages the payment methods of the Stripe customer of a billable.
///
/// Every type that implements [`Billable`] has these methods. They use the
/// [`Cashier`] that [`Cashier::current`] returns and return the errors that
/// [`ManagesCustomer`](crate::ManagesCustomer) describes for all its methods.
pub trait ManagesPaymentMethods: Billable {
    /// Makes a payment method the default of the Stripe customer, and stores
    /// its brand and last four digits.
    ///
    /// Fetches the payment method with `GET /payment_methods/{id}`. When it is
    /// already the default, nothing else is sent. Otherwise it is attached to
    /// the Stripe customer when it belongs to no customer or another one, and
    /// set as `invoice_settings.default_payment_method`. Then the store gets
    /// the `pm_type` and `pm_last_four` columns, and after that the struct
    /// through [`Billable::set_pm_type`] and [`Billable::set_pm_last_four`].
    /// For a card, `pm_type` is the brand, such as `"visa"`. For another type
    /// it is the type, such as `"sepa_debit"`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`](crate::Error::InvalidCustomer) when
    /// the billable has no usable Stripe customer ID,
    /// [`Error::InvalidId`](crate::Error::InvalidId) when `payment_method` is
    /// blank, `.` or `..`, [`Error::Stripe`](crate::Error::Stripe) when Stripe
    /// fails, and [`Error::Store`](crate::Error::Store) when the store fails.
    fn update_default_payment_method(
        &mut self,
        payment_method: &str,
    ) -> impl Future<Output = Result<PaymentMethod>> + Send;
}

impl<T: Billable> ManagesPaymentMethods for T {
    async fn update_default_payment_method(
        &mut self,
        payment_method: &str,
    ) -> Result<PaymentMethod> {
        let stripe_id = customer_id(self)?.to_owned();
        let customer_path = customer_path(self)?;
        let method_path = format!(
            "/payment_methods/{}",
            path::id("payment method", payment_method)?
        );
        let cashier = Cashier::current()?;

        let customer: Customer = cashier
            .request(StripeMethod::Get, &customer_path, &Options::new())
            .await?;
        let current_default = customer
            .invoice_settings
            .and_then(|settings| settings.default_payment_method)
            .map(|default| default.id().to_string());
        // Payment methods are large, so they live on the heap while the
        // requests that follow are awaited.
        let mut method: Box<PaymentMethod> = Box::new(
            cashier
                .request(StripeMethod::Get, &method_path, &Options::new())
                .await?,
        );
        if current_default.as_deref() == Some(method.id.as_str()) {
            return Ok(*method);
        }

        let owner = method.customer.as_ref().map(|owner| owner.id().as_str());
        if owner != Some(stripe_id.as_str()) {
            let attach_path = format!(
                "/payment_methods/{}/attach",
                path::id("payment method", method.id.as_str())?
            );
            let mut attach = Options::new();
            attach.insert("customer", stripe_id.as_str());
            *method = cashier
                .request(StripeMethod::Post, &attach_path, &attach)
                .await?;
        }

        let mut default = Options::new();
        default.insert(
            "invoice_settings",
            serde_json::json!({ "default_payment_method": method.id.as_str() }),
        );
        let _: Customer = cashier
            .request(StripeMethod::Post, &customer_path, &default)
            .await?;

        let (pm_type, pm_last_four) = payment_method_details(&method);
        cashier
            .store()
            .set_billable_payment_method(
                &self.billable_id(),
                Some(pm_type.as_str()),
                pm_last_four.as_deref(),
            )
            .await?;
        self.set_pm_type(Some(pm_type));
        self.set_pm_last_four(pm_last_four);
        Ok(*method)
    }
}

/// The `pm_type` and `pm_last_four` values of a payment method: the brand and
/// last four digits of a card, or the type and the last four digits of
/// another method when it has them.
fn payment_method_details(method: &PaymentMethod) -> (String, Option<String>) {
    if let Some(card) = &method.card {
        return (card.brand.clone(), Some(card.last4.clone()));
    }
    let last4 = method
        .sepa_debit
        .as_ref()
        .and_then(|m| m.last4.clone())
        .or_else(|| {
            method
                .us_bank_account
                .as_ref()
                .and_then(|m| m.last4.clone())
        })
        .or_else(|| method.bacs_debit.as_ref().and_then(|m| m.last4.clone()))
        .or_else(|| method.au_becs_debit.as_ref().and_then(|m| m.last4.clone()))
        .or_else(|| method.acss_debit.as_ref().and_then(|m| m.last4.clone()));
    (method.type_.as_str().to_owned(), last4)
}
