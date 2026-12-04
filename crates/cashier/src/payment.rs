//! A Stripe payment intent with the checks that charges and subscriptions
//! need.

use stripe_client_core::StripeMethod;
use stripe_shared::{PaymentIntent, PaymentIntentStatus};

use crate::cashier::Cashier;
use crate::error::{Error, IncompletePaymentKind, Result};
use crate::money;
use crate::options::Options;
use crate::path;
use crate::store::BillableRecord;
use crate::subscription::remote::expand;

/// A payment: one Stripe payment intent.
///
/// [`PerformsCharges`](crate::PerformsCharges) returns it, and
/// [`Error::IncompletePayment`] carries one when a payment needs more from
/// the customer. Read its status with the predicates, and send the customer
/// to the step that [`Payment::client_secret`] lets the front end complete.
#[derive(Debug, Clone)]
pub struct Payment {
    /// Boxed, so futures that hold or return a payment stay small.
    intent: Box<PaymentIntent>,
}

impl Payment {
    /// Wraps a Stripe payment intent.
    #[must_use]
    pub fn new(intent: PaymentIntent) -> Self {
        Self {
            intent: Box::new(intent),
        }
    }

    /// The ID of the payment intent, for example `"pi_123"`.
    #[must_use]
    pub fn id(&self) -> &str {
        self.intent.id.as_str()
    }

    /// The amount, formatted in the currency of the payment intent, for
    /// example `"$10.00"`.
    ///
    /// Uses the formatter of [`Cashier::format_amount`].
    #[must_use]
    pub fn amount(&self) -> String {
        money::display(self.raw_amount(), Some(&self.intent.currency.to_string()))
    }

    /// The amount in the smallest unit of the currency, for example `1000`
    /// for $10.00.
    #[must_use]
    pub fn raw_amount(&self) -> i64 {
        self.intent.amount
    }

    /// The status of the payment intent.
    #[must_use]
    pub fn status(&self) -> &PaymentIntentStatus {
        &self.intent.status
    }

    /// The client secret, which the front end uses to complete the payment.
    #[must_use]
    pub fn client_secret(&self) -> Option<&str> {
        self.intent.client_secret.as_deref()
    }

    /// Whether the payment needs a new payment method: the status is
    /// `requires_payment_method`.
    #[must_use]
    pub fn requires_payment_method(&self) -> bool {
        self.intent.status == PaymentIntentStatus::RequiresPaymentMethod
    }

    /// Whether the customer must take an extra step, such as 3D Secure: the
    /// status is `requires_action`.
    #[must_use]
    pub fn requires_action(&self) -> bool {
        self.intent.status == PaymentIntentStatus::RequiresAction
    }

    /// Whether the payment must be confirmed: the status is
    /// `requires_confirmation`.
    #[must_use]
    pub fn requires_confirmation(&self) -> bool {
        self.intent.status == PaymentIntentStatus::RequiresConfirmation
    }

    /// Whether the payment must be captured: the status is
    /// `requires_capture`.
    #[must_use]
    pub fn requires_capture(&self) -> bool {
        self.intent.status == PaymentIntentStatus::RequiresCapture
    }

    /// Whether the payment was cancelled: the status is `canceled`.
    #[must_use]
    pub fn is_canceled(&self) -> bool {
        self.intent.status == PaymentIntentStatus::Canceled
    }

    /// Whether the payment succeeded: the status is `succeeded`.
    #[must_use]
    pub fn is_succeeded(&self) -> bool {
        self.intent.status == PaymentIntentStatus::Succeeded
    }

    /// Whether the payment is in progress: the status is `processing`.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.intent.status == PaymentIntentStatus::Processing
    }

    /// Checks that the payment needs nothing more from the customer.
    ///
    /// # Errors
    ///
    /// Returns [`Error::IncompletePayment`] with a copy of this payment when
    /// it needs a new payment method, an extra step, or a confirmation.
    pub fn validate(&self) -> Result<()> {
        let kind = if self.requires_payment_method() {
            IncompletePaymentKind::PaymentFailure
        } else if self.requires_action() {
            IncompletePaymentKind::PaymentActionRequired
        } else if self.requires_confirmation() {
            IncompletePaymentKind::RequiresConfirmation
        } else {
            return Ok(());
        };
        Err(Error::IncompletePayment {
            kind,
            payment: Box::new(self.clone()),
        })
    }

    /// Confirms the payment intent and keeps the confirmed intent.
    ///
    /// Sends `POST /payment_intents/{id}/confirm` with `options`, for example
    /// a `payment_method` or a `return_url`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when there is no [`Cashier`] for the
    /// current code, [`Error::InvalidId`] when the payment intent ID is blank,
    /// `.` or `..`, and [`Error::Stripe`] when Stripe fails, for example when
    /// the card is declined. The payment stays unchanged on an error.
    pub async fn confirm(&mut self, options: Options) -> Result<()> {
        self.post("confirm", &options).await
    }

    /// Captures the amount that the payment intent holds, and keeps the
    /// captured intent.
    ///
    /// Sends `POST /payment_intents/{id}/capture` with `options`, for example
    /// an `amount_to_capture`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`confirm`](Payment::confirm).
    pub async fn capture(&mut self, options: Options) -> Result<()> {
        self.post("capture", &options).await
    }

    /// Cancels the payment intent and keeps the cancelled intent.
    ///
    /// Sends `POST /payment_intents/{id}/cancel` with `options`, for example
    /// a `cancellation_reason`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`confirm`](Payment::confirm).
    pub async fn cancel(&mut self, options: Options) -> Result<()> {
        self.post("cancel", &options).await
    }

    /// Fetches the payment intent again, with the fields in `expand`
    /// expanded, and keeps it.
    ///
    /// Sends `GET /payment_intents/{id}`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`confirm`](Payment::confirm).
    pub async fn refresh(&mut self, expand_entries: &[&str]) -> Result<()> {
        let path = format!(
            "/payment_intents/{}",
            path::id("payment intent", self.id())?
        );
        *self.intent = Box::pin(Cashier::current()?.request(
            StripeMethod::Get,
            &path,
            &expand(expand_entries),
        ))
        .await?;
        Ok(())
    }

    /// The billable whose Stripe customer made the payment, read from the
    /// store, or `None` when the payment intent has no Stripe customer or no
    /// billable has its ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when there is no [`Cashier`] for the
    /// current code, and [`Error::Store`] when the store fails.
    pub async fn customer(&self) -> Result<Option<BillableRecord>> {
        let Some(customer) = &self.intent.customer else {
            return Ok(None);
        };
        Cashier::current()?
            .find_billable(customer.id().as_str())
            .await
    }

    /// Sends `POST /payment_intents/{id}/{action}` and keeps the result.
    async fn post(&mut self, action: &str, options: &Options) -> Result<()> {
        let path = format!(
            "/payment_intents/{}/{action}",
            path::id("payment intent", self.id())?
        );
        self.intent =
            Box::pin(Cashier::current()?.request(StripeMethod::Post, &path, options)).await?;
        Ok(())
    }

    /// The Stripe payment intent.
    #[must_use]
    pub fn as_stripe_payment_intent(&self) -> &PaymentIntent {
        &self.intent
    }
}
