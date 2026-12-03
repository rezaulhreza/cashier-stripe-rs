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
}
