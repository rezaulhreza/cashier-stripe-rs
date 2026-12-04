//! Usage billing with Stripe billing meters.

use std::future::Future;

use chrono::{DateTime, DurationRound, TimeDelta, Utc};
use stripe_billing::{BillingMeter, BillingMeterEvent, BillingMeterEventSummary};
use stripe_client_core::StripeMethod;
use stripe_types::List;

use super::Billable;
use super::customer::customer_id;
use crate::cashier::Cashier;
use crate::error::Result;
use crate::options::Options;
use crate::path;

/// Reports usage to Stripe billing meters and reads it back.
///
/// Every type that implements [`Billable`] has these methods. They use the
/// [`Cashier`] that [`Cashier::current`] returns and return the errors that
/// [`ManagesCustomer`](crate::ManagesCustomer) describes for all its methods.
/// A subscription with a metered price reports usage with
/// [`Subscription::report_usage`](crate::Subscription::report_usage), which
/// finds the meter of the price.
///
/// ```no_run
/// use cashier::prelude::*;
///
/// # async fn run(user: &impl Billable) -> Result<()> {
/// user.report_meter_event("api_requests", 25, Options::new()).await?;
/// # Ok(())
/// # }
/// ```
pub trait ManagesUsageBilling: Billable {
    /// Lists the billing meters of the Stripe account.
    ///
    /// Sends `GET /billing/meters` with `options`, for example
    /// `{"status": "active"}`. The result is one page.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`](crate::Error::Stripe) when Stripe fails.
    fn meters(&self, options: Options) -> impl Future<Output = Result<Vec<BillingMeter>>> + Send;

    /// Reports `quantity` units of usage for the Stripe customer to the
    /// meter with the event name `event_name`.
    ///
    /// Sends `POST /billing/meter_events` with the event name,
    /// `payload[stripe_customer_id]`, `payload[value]` and `options`, for
    /// example a `timestamp` or an `identifier` that Stripe uses to drop a
    /// repeated event. Without an `identifier`, Stripe makes one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`](crate::Error::InvalidCustomer) when
    /// the billable has no usable Stripe customer ID, and
    /// [`Error::Stripe`](crate::Error::Stripe) when Stripe fails.
    fn report_meter_event(
        &self,
        event_name: &str,
        quantity: u64,
        options: Options,
    ) -> impl Future<Output = Result<BillingMeterEvent>> + Send;

    /// Lists the usage of the Stripe customer on a meter between `start` and
    /// `end`, or now when `end` is `None`.
    ///
    /// Sends `GET /billing/meters/{id}/event_summaries` with the customer,
    /// `start_time`, `end_time` and `options`, for example
    /// `{"value_grouping_window": "day"}`. Stripe needs both times on whole
    /// minutes, so `start` is rounded down and `end` up to the minute.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCustomer`](crate::Error::InvalidCustomer) when
    /// the billable has no usable Stripe customer ID,
    /// [`Error::InvalidId`](crate::Error::InvalidId) when `meter` is blank,
    /// `.` or `..`, and [`Error::Stripe`](crate::Error::Stripe) when Stripe
    /// fails.
    fn meter_event_summaries(
        &self,
        meter: &str,
        start: DateTime<Utc>,
        end: Option<DateTime<Utc>>,
        options: Options,
    ) -> impl Future<Output = Result<Vec<BillingMeterEventSummary>>> + Send;
}

impl<T: Billable> ManagesUsageBilling for T {
    async fn meters(&self, options: Options) -> Result<Vec<BillingMeter>> {
        let list: List<BillingMeter> =
            Box::pin(Cashier::current()?.request(StripeMethod::Get, "/billing/meters", &options))
                .await?;
        Ok(list.data)
    }

    async fn report_meter_event(
        &self,
        event_name: &str,
        quantity: u64,
        options: Options,
    ) -> Result<BillingMeterEvent> {
        let customer = customer_id(self)?;
        let cashier = Cashier::current()?;
        report(&cashier, customer, event_name, quantity, options).await
    }

    async fn meter_event_summaries(
        &self,
        meter: &str,
        start: DateTime<Utc>,
        end: Option<DateTime<Utc>>,
        options: Options,
    ) -> Result<Vec<BillingMeterEventSummary>> {
        let customer = customer_id(self)?;
        let cashier = Cashier::current()?;
        summaries(&cashier, customer, meter, start, end, options).await
    }
}

/// Reports usage of `customer` to the meter of `event_name`.
pub(crate) async fn report(
    cashier: &Cashier,
    customer: &str,
    event_name: &str,
    quantity: u64,
    options: Options,
) -> Result<BillingMeterEvent> {
    let mut defaults = Options::new();
    defaults.insert("event_name", event_name);
    defaults.insert(
        "payload",
        serde_json::json!({
            "stripe_customer_id": customer,
            "value": quantity.to_string(),
        }),
    );
    Box::pin(cashier.request(
        StripeMethod::Post,
        "/billing/meter_events",
        &options.merged_over(defaults),
    ))
    .await
}

/// Lists the usage of `customer` on `meter` between `start` and `end`.
pub(crate) async fn summaries(
    cashier: &Cashier,
    customer: &str,
    meter: &str,
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
    options: Options,
) -> Result<Vec<BillingMeterEventSummary>> {
    let path = format!(
        "/billing/meters/{}/event_summaries",
        path::id("billing meter", meter)?
    );
    let minute = TimeDelta::minutes(1);
    let start = start.duration_trunc(minute).unwrap_or(start);
    let end = end.unwrap_or_else(Utc::now);
    let end = end.duration_round_up(minute).unwrap_or(end);
    let mut defaults = Options::new();
    defaults.insert("customer", customer);
    defaults.insert("start_time", start.timestamp());
    defaults.insert("end_time", end.timestamp());
    let list: List<BillingMeterEventSummary> =
        Box::pin(cashier.request(StripeMethod::Get, &path, &options.merged_over(defaults))).await?;
    Ok(list.data)
}
