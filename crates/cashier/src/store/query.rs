//! The filter that selects subscriptions from a [`Store`](super::Store).

use chrono::{DateTime, Utc};
use stripe_shared::SubscriptionStatus;

use super::{BillableId, SubscriptionRecord};

/// A state filter for subscriptions.
///
/// Each scope selects the subscriptions for which the predicate of the same
/// name on [`Subscription`](crate::Subscription) is true at the time of the
/// query.
///
/// The enum is `#[non_exhaustive]`: later releases can add scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SubscriptionScope {
    /// Subscriptions that have not ended and whose status counts as active.
    /// `incomplete_expired` and `unpaid` never count. `past_due` and
    /// `incomplete` count only when the query does not deactivate them.
    Active,
    /// Subscriptions with the status `incomplete`.
    Incomplete,
    /// Subscriptions with the status `past_due`.
    PastDue,
    /// Subscriptions that are not on trial and not cancelled.
    Recurring,
    /// Subscriptions with an end date: cancelled, on grace period or ended.
    Canceled,
    /// Subscriptions without an end date.
    NotCanceled,
    /// Subscriptions whose end date has passed.
    Ended,
    /// Subscriptions whose trial ends after the time of the query.
    OnTrial,
    /// Subscriptions whose trial ended before the time of the query.
    ExpiredTrial,
    /// Subscriptions without a trial, or whose trial ended at or before the
    /// time of the query.
    NotOnTrial,
    /// Subscriptions whose end date is after the time of the query.
    OnGracePeriod,
    /// Subscriptions without an end date, or whose end date is at or before
    /// the time of the query.
    NotOnGracePeriod,
}

impl SubscriptionScope {
    /// Every scope, in declaration order.
    pub const ALL: [SubscriptionScope; 12] = [
        Self::Active,
        Self::Incomplete,
        Self::PastDue,
        Self::Recurring,
        Self::Canceled,
        Self::NotCanceled,
        Self::Ended,
        Self::OnTrial,
        Self::ExpiredTrial,
        Self::NotOnTrial,
        Self::OnGracePeriod,
        Self::NotOnGracePeriod,
    ];

    /// Whether `record` is in this scope at the time and with the settings of
    /// `query`.
    #[must_use]
    pub fn matches(self, record: &SubscriptionRecord, query: &SubscriptionQuery) -> bool {
        let now = query.now;
        let trial = record.trial_ends_at;
        let ends = record.ends_at;
        match self {
            Self::Active => active(
                &record.stripe_status,
                ends,
                now,
                query.deactivate_past_due,
                query.deactivate_incomplete,
            ),
            Self::Incomplete => record.stripe_status == SubscriptionStatus::Incomplete,
            Self::PastDue => record.stripe_status == SubscriptionStatus::PastDue,
            Self::Recurring => recurring(trial, ends, now),
            Self::Canceled => canceled(ends),
            Self::NotCanceled => !canceled(ends),
            Self::Ended => ended(ends, now),
            Self::OnTrial => on_trial(trial, now),
            Self::ExpiredTrial => has_expired_trial(trial, now),
            Self::NotOnTrial => !on_trial(trial, now),
            Self::OnGracePeriod => on_grace_period(ends, now),
            Self::NotOnGracePeriod => !on_grace_period(ends, now),
        }
    }
}

/// Selects subscriptions from a [`Store`](super::Store).
///
/// Every filter that is set must match. The store returns the subscriptions
/// newest first: by `created_at` descending, rows without `created_at` last,
/// then by `id` descending.
///
/// The struct is `#[non_exhaustive]`: create it with
/// [`SubscriptionQuery::new`] and the builder methods.
///
/// ```
/// use cashier::store::{BillableId, SubscriptionQuery, SubscriptionScope};
///
/// let query = SubscriptionQuery::new()
///     .billable(BillableId::Int(1))
///     .type_("default")
///     .scope(SubscriptionScope::Active);
/// assert_eq!(query.scopes, [SubscriptionScope::Active]);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SubscriptionQuery {
    /// Only subscriptions of this billable.
    pub billable_id: Option<BillableId>,
    /// Only subscriptions with this type, for example `"default"`.
    pub type_: Option<String>,
    /// Only the subscription with this Stripe subscription ID.
    pub stripe_id: Option<String>,
    /// Only subscriptions in every one of these scopes.
    pub scopes: Vec<SubscriptionScope>,
    /// The time that the time-based scopes compare against.
    pub now: DateTime<Utc>,
    /// Whether a `past_due` subscription is excluded from
    /// [`SubscriptionScope::Active`]. The default is `true`.
    pub deactivate_past_due: bool,
    /// Whether an `incomplete` subscription is excluded from
    /// [`SubscriptionScope::Active`]. The default is `true`.
    pub deactivate_incomplete: bool,
}

impl Default for SubscriptionQuery {
    fn default() -> Self {
        Self::new()
    }
}

impl SubscriptionQuery {
    /// Creates a query that selects every subscription, at the current time,
    /// with `past_due` and `incomplete` subscriptions not active.
    #[must_use]
    pub fn new() -> Self {
        Self {
            billable_id: None,
            type_: None,
            stripe_id: None,
            scopes: Vec::new(),
            now: Utc::now(),
            deactivate_past_due: true,
            deactivate_incomplete: true,
        }
    }

    /// Selects only the subscriptions of `billable_id`.
    #[must_use]
    pub fn billable(mut self, billable_id: BillableId) -> Self {
        self.billable_id = Some(billable_id);
        self
    }

    /// Selects only the subscriptions with this type.
    #[must_use]
    pub fn type_(mut self, type_: impl Into<String>) -> Self {
        self.type_ = Some(type_.into());
        self
    }

    /// Selects only the subscription with this Stripe subscription ID.
    #[must_use]
    pub fn stripe_id(mut self, stripe_id: impl Into<String>) -> Self {
        self.stripe_id = Some(stripe_id.into());
        self
    }

    /// Adds a scope that every selected subscription must be in.
    #[must_use]
    pub fn scope(mut self, scope: SubscriptionScope) -> Self {
        self.scopes.push(scope);
        self
    }

    /// Sets the time that the time-based scopes compare against.
    #[must_use]
    pub fn now(mut self, now: DateTime<Utc>) -> Self {
        self.now = now;
        self
    }

    /// Sets whether a `past_due` subscription is excluded from
    /// [`SubscriptionScope::Active`].
    #[must_use]
    pub fn deactivate_past_due(mut self, deactivate: bool) -> Self {
        self.deactivate_past_due = deactivate;
        self
    }

    /// Sets whether an `incomplete` subscription is excluded from
    /// [`SubscriptionScope::Active`].
    #[must_use]
    pub fn deactivate_incomplete(mut self, deactivate: bool) -> Self {
        self.deactivate_incomplete = deactivate;
        self
    }

    /// Whether `record` matches every filter of the query.
    ///
    /// A store that filters in memory can use this method. A store that
    /// filters in SQL must select the same records.
    #[must_use]
    pub fn matches(&self, record: &SubscriptionRecord) -> bool {
        self.billable_id
            .as_ref()
            .is_none_or(|id| *id == record.billable_id)
            && self.type_.as_ref().is_none_or(|t| *t == record.type_)
            && self
                .stripe_id
                .as_ref()
                .is_none_or(|s| *s == record.stripe_id)
            && self.scopes.iter().all(|scope| scope.matches(record, self))
    }
}

/// Whether a trial that ends at `trial_ends_at` is running at `now`.
pub(crate) fn on_trial(trial_ends_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    trial_ends_at.is_some_and(|at| at > now)
}

/// Whether a trial that ends at `trial_ends_at` ended before `now`.
pub(crate) fn has_expired_trial(trial_ends_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    trial_ends_at.is_some_and(|at| at < now)
}

/// Whether a subscription that ends at `ends_at` is cancelled.
pub(crate) fn canceled(ends_at: Option<DateTime<Utc>>) -> bool {
    ends_at.is_some()
}

/// Whether a cancelled subscription is still running at `now`.
pub(crate) fn on_grace_period(ends_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    ends_at.is_some_and(|at| at > now)
}

/// Whether a subscription has ended at `now`.
pub(crate) fn ended(ends_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    canceled(ends_at) && !on_grace_period(ends_at, now)
}

/// Whether a subscription renews at `now`: not on trial and not cancelled.
pub(crate) fn recurring(
    trial_ends_at: Option<DateTime<Utc>>,
    ends_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    !on_trial(trial_ends_at, now) && !canceled(ends_at)
}

/// Whether a subscription counts as active at `now`.
pub(crate) fn active(
    status: &SubscriptionStatus,
    ends_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    deactivate_past_due: bool,
    deactivate_incomplete: bool,
) -> bool {
    if ended(ends_at, now) {
        return false;
    }
    match status {
        SubscriptionStatus::IncompleteExpired | SubscriptionStatus::Unpaid => false,
        SubscriptionStatus::Incomplete => !deactivate_incomplete,
        SubscriptionStatus::PastDue => !deactivate_past_due,
        _ => true,
    }
}
