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

    /// A value cannot become an options map: it does not serialise, or it
    /// serialises to something other than a JSON object. The payload says why.
    #[error("invalid options: {0}")]
    InvalidOptions(String),

    /// The store failed. The payload says why.
    #[error(transparent)]
    Store(#[from] crate::store::StoreError),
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
}
