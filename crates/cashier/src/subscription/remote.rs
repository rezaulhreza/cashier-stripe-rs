//! Requests and conversions that the subscription code shares.

use miniserde::json::Value as JsonValue;
use stripe::StripeError;
use stripe_client_core::StripeMethod;
use stripe_shared::{
    ApiErrorsType, RecurringUsageType, SubscriptionItem as StripeItem,
    SubscriptionsResourceBillingModeType,
};

use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::options::Options;
use crate::path;
use crate::store::NewSubscriptionItem;

/// The expansion that every subscription create and update asks for, so the
/// response carries what the front end needs to confirm a payment.
pub(crate) const LATEST_INVOICE_SECRET: &str = "latest_invoice.confirmation_secret";

/// The request path of a Stripe subscription.
pub(crate) fn subscription_path(stripe_id: &str) -> Result<String> {
    Ok(format!(
        "/subscriptions/{}",
        path::id("subscription", stripe_id)?
    ))
}

/// The request path of a Stripe subscription item.
pub(crate) fn item_path(stripe_id: &str) -> Result<String> {
    Ok(format!(
        "/subscription_items/{}",
        path::id("subscription item", stripe_id)?
    ))
}

/// Options with only an `expand` list.
pub(crate) fn expand(entries: &[&str]) -> Options {
    let mut options = Options::new();
    options.insert("expand", entries);
    options
}

/// Fetches a Stripe subscription.
pub(crate) async fn retrieve(
    cashier: &Cashier,
    stripe_id: &str,
    expand_entries: &[&str],
) -> Result<Box<stripe_shared::Subscription>> {
    let path = subscription_path(stripe_id)?;
    subscription_from(
        Box::pin(cashier.request(StripeMethod::Get, &path, &expand(expand_entries))).await?,
    )
}

/// Updates a Stripe subscription.
pub(crate) async fn update(
    cashier: &Cashier,
    stripe_id: &str,
    options: &Options,
) -> Result<Box<stripe_shared::Subscription>> {
    let path = subscription_path(stripe_id)?;
    subscription_from(Box::pin(cashier.request(StripeMethod::Post, &path, options)).await?)
}

/// Decodes a Stripe subscription response.
///
/// A pending update lists the items it deletes as `{id, object, deleted}`
/// stubs, which the subscription item type cannot hold. The stubs are
/// dropped before decoding; the pending update keeps every item that stays
/// or is added.
fn subscription_from(mut value: JsonValue) -> Result<Box<stripe_shared::Subscription>> {
    if let JsonValue::Object(subscription) = &mut value
        && let Some(JsonValue::Object(pending)) = subscription.get_mut("pending_update")
        && let Some(JsonValue::Array(items)) = pending.get_mut("subscription_items")
    {
        items.retain(|item| {
            !matches!(item, JsonValue::Object(item) if matches!(item.get("deleted"), Some(JsonValue::Bool(true))))
        });
    }
    miniserde::json::from_str(&miniserde::json::to_string(&value))
        .map(Box::new)
        .map_err(|_| {
            Error::Stripe(StripeError::JSONDeserialize(
                "error deserializing a Stripe subscription".to_owned(),
            ))
        })
}

/// Updates a Stripe subscription item.
pub(crate) async fn update_item(
    cashier: &Cashier,
    stripe_id: &str,
    options: &Options,
) -> Result<Box<StripeItem>> {
    let path = item_path(stripe_id)?;
    Ok(Box::new(
        Box::pin(cashier.request(StripeMethod::Post, &path, options)).await?,
    ))
}

/// Fetches a Stripe subscription item.
pub(crate) async fn retrieve_item(cashier: &Cashier, stripe_id: &str) -> Result<Box<StripeItem>> {
    let path = item_path(stripe_id)?;
    Ok(Box::new(
        Box::pin(cashier.request(StripeMethod::Get, &path, &Options::new())).await?,
    ))
}

/// Fetches a Stripe price.
pub(crate) async fn price(cashier: &Cashier, price: &str) -> Result<Box<stripe_shared::Price>> {
    let path = format!("/prices/{}", path::id("price", price)?);
    Ok(Box::new(
        Box::pin(cashier.request(StripeMethod::Get, &path, &Options::new())).await?,
    ))
}

/// Whether a price is metered.
pub(crate) fn is_metered(price: &stripe_shared::Price) -> bool {
    price
        .recurring
        .as_ref()
        .is_some_and(|recurring| recurring.usage_type == RecurringUsageType::Metered)
}

/// Whether a Stripe subscription uses flexible billing.
pub(crate) fn is_flexible(subscription: &stripe_shared::Subscription) -> bool {
    subscription.billing_mode.type_ == SubscriptionsResourceBillingModeType::Flexible
}

/// The part of a Stripe billing meter that Cashier stores.
#[derive(miniserde::Deserialize)]
struct Meter {
    event_name: String,
}

/// The event name of a Stripe billing meter.
pub(crate) async fn meter_event_name(cashier: &Cashier, meter_id: &str) -> Result<String> {
    let path = format!("/billing/meters/{}", path::id("billing meter", meter_id)?);
    let meter: Meter = cashier
        .request(StripeMethod::Get, &path, &Options::new())
        .await?;
    Ok(meter.event_name)
}

/// The meter ID and event name of a price, fetching the meter when the price
/// has one.
pub(crate) async fn meter_of(
    cashier: &Cashier,
    price: &stripe_shared::Price,
) -> Result<(Option<String>, Option<String>)> {
    match price.recurring.as_ref().and_then(|r| r.meter.as_deref()) {
        Some(meter_id) => Ok((
            Some(meter_id.to_owned()),
            Some(meter_event_name(cashier, meter_id).await?),
        )),
        None => Ok((None, None)),
    }
}

/// The row of a Stripe subscription item, with its meter.
pub(crate) async fn new_item(cashier: &Cashier, item: &StripeItem) -> Result<NewSubscriptionItem> {
    let (meter_id, meter_event_name) = meter_of(cashier, &item.price).await?;
    Ok(NewSubscriptionItem {
        stripe_id: item.id.to_string(),
        stripe_product: item.price.product.id().to_string(),
        stripe_price: item.price.id.to_string(),
        meter_id,
        quantity: item.quantity,
        meter_event_name,
    })
}

/// The rows of the items of a Stripe subscription, in Stripe's order.
pub(crate) async fn new_items(
    cashier: &Cashier,
    subscription: &stripe_shared::Subscription,
) -> Result<Vec<NewSubscriptionItem>> {
    let mut items = Vec::with_capacity(subscription.items.data.len());
    for item in &subscription.items.data {
        items.push(new_item(cashier, item).await?);
    }
    Ok(items)
}

/// The price and quantity that the `subscriptions` row holds: those of the
/// only item, or `None` for a subscription with several items.
pub(crate) fn single_price(
    subscription: &stripe_shared::Subscription,
) -> (Option<String>, Option<u64>) {
    match subscription.items.data.as_slice() {
        [only] => (Some(only.price.id.to_string()), only.quantity),
        _ => (None, None),
    }
}

/// Whether Stripe declined a card.
pub(crate) fn is_card_error(error: &Error) -> bool {
    matches!(
        error,
        Error::Stripe(StripeError::Stripe(api_errors, _))
            if api_errors.type_ == ApiErrorsType::CardError
    )
}

/// The path from a subscription to the payment intent of its latest invoice.
/// Only this path is decoded, so the expanded invoice does not need every
/// invoice field.
#[derive(miniserde::Deserialize)]
pub(crate) struct LatestInvoice {
    latest_invoice: Option<InvoicePayments>,
}

/// The payments of an invoice fetched with `expand[]=payments`. Only this
/// path is decoded.
#[derive(miniserde::Deserialize)]
pub(crate) struct InvoicePayments {
    payments: Option<InvoicePaymentList>,
}

impl InvoicePayments {
    /// The payment intent of the last payment of the invoice.
    pub(crate) fn payment_intent(&self) -> Option<&str> {
        self.payments
            .as_ref()?
            .data
            .last()?
            .payment
            .payment_intent
            .as_deref()
    }
}

#[derive(miniserde::Deserialize)]
struct InvoicePaymentList {
    data: Vec<InvoicePayment>,
}

#[derive(miniserde::Deserialize)]
struct InvoicePayment {
    payment: AssociatedPayment,
}

#[derive(miniserde::Deserialize)]
struct AssociatedPayment {
    payment_intent: Option<String>,
}

impl LatestInvoice {
    /// The payment intent of the last payment of the latest invoice.
    pub(crate) fn payment_intent(&self) -> Option<&str> {
        self.latest_invoice.as_ref()?.payment_intent()
    }
}
