//! Times as Cashier stores them.

use chrono::{DateTime, SubsecRound, Utc};

/// The current time with whole seconds, which a `timestamp(0)` column holds
/// without loss.
pub(crate) fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(0)
}

/// The instant of a Stripe timestamp in seconds, or `None` when it is out of
/// range.
pub(crate) fn from_stripe(seconds: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(seconds, 0)
}
