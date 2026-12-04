//! Error type shared by every fallible `cashier` function.

use std::fmt;

use chrono::{DateTime, Utc};

use crate::payment::Payment;

/// The error returned by `cashier` functions.
///
/// The enum is `#[non_exhaustive]`: later releases add variants, so match
/// with a wildcard arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A required configuration value is missing. The payload names the value,
    /// for example the environment variable `STRIPE_SECRET`.
    #[error("missing required configuration: {0}")]
    MissingConfig(&'static str),

    /// A configuration value cannot be read. The payload names the value and
    /// holds what was given.
    #[error("invalid configuration value for {name}: {value:?}")]
    InvalidConfig {
        /// The name of the value, for example the environment variable
        /// `STRIPE_WEBHOOK_TOLERANCE`.
        name: &'static str,
        /// The value that was given.
        value: String,
    },

    /// `Cashier` was used before it was set up.
    #[error("Cashier is not initialised")]
    NotInitialised,

    /// `Cashier` was set up a second time.
    #[error("Cashier is already initialised")]
    AlreadyInitialised,

    /// The billable has no Stripe customer ID, or the ID is blank, `.` or `..`,
    /// so a Stripe customer operation cannot run. Create the Stripe customer
    /// first, or correct the stored ID.
    #[error("{billable} has no usable Stripe customer ID")]
    InvalidCustomer {
        /// The full type path from `std::any::type_name`, for example
        /// `"my_app::models::User"`.
        billable: &'static str,
    },

    /// The billable already has a Stripe customer ID.
    #[error("{billable} is already a Stripe customer with ID {stripe_id}")]
    CustomerAlreadyCreated {
        /// The full type path from `std::any::type_name`, for example
        /// `"my_app::models::User"`.
        billable: &'static str,
        /// The existing Stripe customer ID.
        stripe_id: String,
    },

    /// A value cannot become an options map, or an options map cannot be
    /// encoded for Stripe. The first happens when the value does not serialise
    /// or serialises to something other than a JSON object. The second happens
    /// when the options nest too deeply. The payload says why.
    #[error("invalid options: {0}")]
    InvalidOptions(String),

    /// A tax ID from the caller is blank, `.` or `..`, so it cannot name one
    /// tax ID in a request path. The payload is the rejected ID.
    #[error("tax ID must not be blank, \".\" or \"..\", got {0:?}")]
    InvalidTaxId(String),

    /// An ID from the caller or the store is blank, `.` or `..`, so it cannot
    /// name one Stripe object in a request path. Nothing was sent.
    #[error("{kind} ID must not be blank, \".\" or \"..\", got {id:?}")]
    InvalidId {
        /// What the ID names, for example `"subscription"` or `"price"`.
        kind: &'static str,
        /// The rejected ID.
        id: String,
    },

    /// A payment of a subscription is not complete. The subscription is
    /// stored with its new state. Show the customer what `kind` asks for, for
    /// example a 3D Secure step for [`IncompletePaymentKind::PaymentActionRequired`].
    #[error("payment {} is incomplete: {kind}", payment.id())]
    IncompletePayment {
        /// Why the payment is incomplete.
        kind: IncompletePaymentKind,
        /// The payment, with the Stripe payment intent.
        payment: Box<Payment>,
    },

    /// A subscription cannot be changed in the way the call asks. Nothing was
    /// sent to Stripe.
    #[error("subscription {subscription} cannot be updated: {reason}")]
    SubscriptionUpdateFailure {
        /// The Stripe subscription ID.
        subscription: String,
        /// Why the change is not possible.
        reason: SubscriptionUpdateFailureReason,
    },

    /// The subscription has no item with the given Stripe price ID.
    #[error("subscription has no item with price {0}")]
    SubscriptionItemNotFound(String),

    /// The call needs a price because the subscription has several prices,
    /// or the subscription builder has several prices.
    #[error("a price is required because the subscription has several prices")]
    PriceRequired,

    /// The call needs at least one price and got none.
    #[error("at least one price is required")]
    NoPrices,

    /// A new trial end is not in the future.
    #[error("trial end {0} is not in the future")]
    TrialEndInPast(DateTime<Utc>),

    /// The subscription is not on its grace period, so it cannot be resumed.
    /// The payload is the Stripe subscription ID.
    #[error("subscription {0} cannot be resumed because it is not on its grace period")]
    NotOnGracePeriod(String),

    /// A Stripe object belongs to another Stripe customer than the billable,
    /// or to no Stripe customer. Nothing was changed.
    #[error("{kind} {id} does not belong to Stripe customer {customer}")]
    NotOwned {
        /// What the object is, for example `"payment method"` or `"invoice"`.
        kind: &'static str,
        /// The ID of the Stripe object.
        id: String,
        /// The Stripe customer ID of the billable.
        customer: String,
    },

    /// The Stripe object does not exist.
    #[error("no {kind} with ID {id}")]
    NotFound {
        /// What the object is, for example `"invoice"`.
        kind: &'static str,
        /// The ID that was looked up.
        id: String,
    },

    /// A discount or promotion code has no coupon. The payload is its ID.
    #[error("{0} has no coupon")]
    NoCoupon(String),

    /// A price has no billing meter, so usage cannot be reported or read
    /// for it. The payload is the price ID.
    #[error("price {0} has no billing meter")]
    NotMetered(String),

    /// The store failed. The payload says why.
    #[error(transparent)]
    Store(#[from] crate::store::StoreError),

    /// Stripe or the Stripe client failed: Stripe returned an API error, the
    /// network failed, the response did not decode, or the client
    /// configuration is invalid. The payload says which.
    #[error(transparent)]
    Stripe(#[from] stripe::StripeError),

    /// The signature of a webhook request is missing or does not match. The
    /// payload says which check failed.
    #[error(transparent)]
    WebhookSignature(#[from] crate::webhook::WebhookSignatureError),

    /// A webhook request body is not a Stripe event, or the event object
    /// lacks a field that its handler needs. The payload says what is wrong.
    #[error("invalid webhook payload: {0}")]
    InvalidWebhookPayload(String),

    /// A webhook handler that the application registered failed. The source
    /// is the error the handler returned.
    #[error("webhook handler failed")]
    WebhookHandler(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// The `redirect` value of the payment page is refused. The payload says
    /// why.
    #[error(transparent)]
    Redirect(#[from] crate::payment_page::RedirectError),

    /// The invoice renderer failed. The source is the error it returned.
    #[error("invoice renderer failed")]
    InvoiceRender(#[source] crate::invoice::RenderError),

    /// A request option holds an idempotency key that Stripe would reject.
    /// The source says why: the key is empty or longer than 255 characters.
    #[error("invalid idempotency key")]
    InvalidIdempotencyKey(#[from] stripe::IdempotentKeyError),
}

/// Why a payment is incomplete.
///
/// The enum is `#[non_exhaustive]`: later releases can add kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IncompletePaymentKind {
    /// The payment method failed. The payment intent has the status
    /// `requires_payment_method`.
    PaymentFailure,
    /// The customer must take an extra step, such as 3D Secure. The payment
    /// intent has the status `requires_action`.
    PaymentActionRequired,
    /// The payment must be confirmed. The payment intent has the status
    /// `requires_confirmation`.
    RequiresConfirmation,
}

impl fmt::Display for IncompletePaymentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PaymentFailure => "the payment method failed",
            Self::PaymentActionRequired => "the customer must take an extra step",
            Self::RequiresConfirmation => "the payment must be confirmed",
        })
    }
}

/// Why a subscription cannot be changed.
///
/// The enum is `#[non_exhaustive]`: later releases can add reasons.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubscriptionUpdateFailureReason {
    /// The payment of the subscription is incomplete. Complete it first.
    Incomplete,
    /// The price is already on the subscription. The payload is the price ID.
    DuplicatePrice(String),
    /// The price is the last one of the subscription. Cancel the subscription
    /// instead.
    CannotDeleteLastItem,
}

impl fmt::Display for SubscriptionUpdateFailureReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Incomplete => f.write_str("its payment is incomplete"),
            Self::DuplicatePrice(price) => write!(f, "price {price} is already on it"),
            Self::CannotDeleteLastItem => f.write_str("its last price cannot be removed"),
        }
    }
}

/// Whether Stripe answered that the requested object does not exist.
///
/// Stripe also uses `invalid_request_error` for rate limits and for key and
/// permission failures, so the type alone is not enough. Only status 404 with
/// that type means the object is missing.
pub(crate) fn is_not_found(error: &Error) -> bool {
    matches!(
        error,
        Error::Stripe(stripe::StripeError::Stripe(api_errors, 404))
            if api_errors.type_ == stripe_shared::ApiErrorsType::InvalidRequestError
    )
}

/// A `Result` that uses [`Error`] as the default error type.
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_is_send_sync_static() {
        fn assert_bounds<T: Send + Sync + 'static>() {}
        assert_bounds::<Error>();
    }

    #[test]
    fn store_error_converts_and_keeps_its_message() {
        let e: Error = crate::store::StoreError::BillableNotFound(7.into()).into();
        assert!(matches!(e, Error::Store(_)));
        assert_eq!(e.to_string(), "no billable with ID 7");
    }

    #[test]
    fn messages_name_the_billable_and_id() {
        let e = Error::CustomerAlreadyCreated {
            billable: "User",
            stripe_id: "cus_123".to_owned(),
        };
        assert_eq!(
            e.to_string(),
            "User is already a Stripe customer with ID cus_123"
        );
        let e = Error::InvalidCustomer { billable: "User" };
        assert_eq!(e.to_string(), "User has no usable Stripe customer ID");
        assert_eq!(
            Error::MissingConfig("STRIPE_SECRET").to_string(),
            "missing required configuration: STRIPE_SECRET"
        );
        assert_eq!(
            Error::InvalidConfig {
                name: "STRIPE_WEBHOOK_TOLERANCE",
                value: "soon".to_owned()
            }
            .to_string(),
            "invalid configuration value for STRIPE_WEBHOOK_TOLERANCE: \"soon\""
        );
    }

    #[test]
    fn subscription_messages_name_the_subscription_and_the_reason() {
        let e = Error::SubscriptionUpdateFailure {
            subscription: "sub_1".to_owned(),
            reason: SubscriptionUpdateFailureReason::DuplicatePrice("price_1".to_owned()),
        };
        assert_eq!(
            e.to_string(),
            "subscription sub_1 cannot be updated: price price_1 is already on it"
        );
        let e = Error::InvalidId {
            kind: "subscription",
            id: "..".to_owned(),
        };
        assert_eq!(
            e.to_string(),
            "subscription ID must not be blank, \".\" or \"..\", got \"..\""
        );
        assert_eq!(
            Error::NotOnGracePeriod("sub_1".to_owned()).to_string(),
            "subscription sub_1 cannot be resumed because it is not on its grace period"
        );
    }
}
