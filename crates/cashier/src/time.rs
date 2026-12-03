//! Times as Cashier stores them.

use chrono::{DateTime, SubsecRound, Utc};

/// The current time with whole seconds, which a `timestamp(0)` column holds
/// without loss.
pub(crate) fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(0)
}
