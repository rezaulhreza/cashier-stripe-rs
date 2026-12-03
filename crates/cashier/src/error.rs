//! Error type shared by every fallible `cashier` function.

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

    /// The store failed. The payload says why.
    #[error(transparent)]
    Store(#[from] crate::store::StoreError),

    /// Stripe or the Stripe client failed: Stripe returned an API error, the
    /// network failed, the response did not decode, or the client
    /// configuration is invalid. The payload says which.
    #[error(transparent)]
    Stripe(#[from] stripe::StripeError),

    /// A request option holds an idempotency key that Stripe would reject.
    /// The source says why: the key is empty or longer than 255 characters.
    #[error("invalid idempotency key")]
    InvalidIdempotencyKey(#[from] stripe::IdempotentKeyError),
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
    }
}
