//! Stripe webhooks.
//!
//! Point a Stripe webhook endpoint at a route of your application, and pass
//! the raw request body and the `Stripe-Signature` header to [`handle`]. It
//! checks the signature with the secret from
//! [`CashierConfigBuilder::webhook_secret`](crate::CashierConfigBuilder::webhook_secret),
//! keeps the store in step with Stripe, fires the hooks of
//! [`CashierEvents`](crate::CashierEvents) and returns the response to send.
//!
//! Cashier handles these event types:
//!
//! | Event type | Change |
//! | --- | --- |
//! | `customer.subscription.created` | Stores the subscription and its items when the store does not have it, and ends the generic trial of the billable. |
//! | `customer.subscription.updated` | Writes the status, prices, quantities, trial end and cancellation end, and syncs the items. Deletes the subscription when its status is `incomplete_expired`. |
//! | `customer.subscription.deleted` | Marks the subscription as cancelled now and ends its trial. |
//! | `customer.updated` | Stores the brand and last four digits of the default payment method. |
//! | `customer.deleted` | Cancels every subscription of the billable and clears its Stripe customer ID, trial and payment method columns. |
//! | `payment_method.automatically_updated` | Stores the brand and last four digits of the default payment method. |
//! | `invoice.payment_action_required` | Fires [`CashierEvents::payment_action_required`](crate::CashierEvents::payment_action_required), unless the invoice belongs to an on-session checkout. |
//! | `invoice.payment_succeeded` | Clears the on-session checkout flag from the subscription metadata in Stripe. |
//!
//! An event for a Stripe customer that no billable has changes nothing.
//! [`CashierConfigBuilder::webhook_handler`](crate::CashierConfigBuilder::webhook_handler)
//! adds handlers for other event types, or replaces a built-in one.
//!
//! ```no_run
//! # async fn run(body: &[u8], signature: Option<&str>) {
//! let response = cashier::webhook::handle(body, signature).await;
//! if let Some(error) = response.error() {
//!     eprintln!("Stripe webhook failed: {error}");
//! }
//! // Send `response.status()` and `response.body()` back to Stripe.
//! # }
//! ```

mod endpoint;
mod handlers;
mod payload;
mod signature;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

pub use endpoint::{
    CreatedWebhookEndpoint, DEFAULT_EVENTS, WebhookEndpointOptions, create_endpoint,
};
#[cfg(feature = "test-support")]
pub(crate) use signature::signer;
pub use signature::{WebhookSignatureError, verify_signature};

use crate::cashier::Cashier;
use crate::error::{Error, Result};

/// What a handler registered with
/// [`CashierConfigBuilder::webhook_handler`](crate::CashierConfigBuilder::webhook_handler)
/// returns.
pub(crate) type HandlerResult = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// The future of a registered handler.
pub(crate) type HandlerFuture = Pin<Box<dyn Future<Output = HandlerResult> + Send>>;

/// A registered handler.
pub(crate) type WebhookHandler = Arc<dyn Fn(Value) -> HandlerFuture + Send + Sync>;

/// The body sent for an event that a handler handled.
const HANDLED: &str = "Webhook Handled";

/// The response to send to Stripe for one webhook request.
#[derive(Debug)]
#[must_use = "send the status back to Stripe"]
pub struct WebhookResponse {
    status: u16,
    body: &'static str,
    error: Option<Error>,
}

impl WebhookResponse {
    /// The HTTP status code.
    ///
    /// - 200 when the event was handled, or has no handler.
    /// - 400 when the body is not a Stripe event, or the event object lacks a
    ///   field that its handler needs.
    /// - 403 when the signature check fails or no webhook secret is set.
    /// - 500 when a handler fails, for example on a store or Stripe error.
    ///   Stripe sends the event again later.
    #[must_use]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The response body: `"Webhook Handled"` for a handled event, and empty
    /// otherwise.
    #[must_use]
    pub fn body(&self) -> &'static str {
        self.body
    }

    /// The error behind a status other than 200, for the application log.
    #[must_use]
    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }

    fn ok(body: &'static str) -> Self {
        Self {
            status: 200,
            body,
            error: None,
        }
    }

    fn failed(error: Error) -> Self {
        let status = match &error {
            Error::WebhookSignature(_) => 403,
            Error::InvalidWebhookPayload(_) => 400,
            _ => 500,
        };
        Self {
            status,
            body: "",
            error: Some(error),
        }
    }
}

/// Handles one Stripe webhook request.
///
/// `body` is the raw request body, exactly as received: the signature covers
/// its bytes. `signature_header` is the value of the `Stripe-Signature`
/// header. The function checks the signature, fires
/// [`CashierEvents::webhook_received`](crate::CashierEvents::webhook_received),
/// runs the handler for the event type and then fires
/// [`CashierEvents::webhook_handled`](crate::CashierEvents::webhook_handled).
/// The [module documentation](self) lists the built-in handlers.
///
/// It uses the [`Cashier`] that [`Cashier::current`] returns. Every failure
/// becomes a status in the response; see [`WebhookResponse::status`].
pub async fn handle(body: &[u8], signature_header: Option<&str>) -> WebhookResponse {
    let result = match Cashier::current() {
        // The handlers hold Stripe objects across awaits, so their state
        // lives on the heap and the future of `handle` stays small.
        Ok(cashier) => Box::pin(run(&cashier, body, signature_header)).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(true) => WebhookResponse::ok(HANDLED),
        Ok(false) => WebhookResponse::ok(""),
        Err(error) => WebhookResponse::failed(error),
    }
}

/// Checks and handles one event. Returns whether a handler ran.
async fn run(cashier: &Cashier, body: &[u8], signature_header: Option<&str>) -> Result<bool> {
    let config = cashier.config();
    let secret = config
        .webhook_secret()
        .ok_or(WebhookSignatureError::MissingSecret)?;
    let header = signature_header.ok_or(WebhookSignatureError::MissingHeader)?;
    verify_signature(body, header, secret, config.webhook_tolerance())?;

    let payload: Value = serde_json::from_slice(body)
        .map_err(|error| Error::InvalidWebhookPayload(format!("the body is not JSON: {error}")))?;
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::InvalidWebhookPayload("the event has no type".to_owned()))?;

    let events = config.events();
    if let Some(events) = events {
        events.webhook_received(&payload).await;
    }

    if let Some(handler) = config.webhook_handler(event_type) {
        handler(payload.clone())
            .await
            .map_err(Error::WebhookHandler)?;
    } else if !handlers::run(cashier, event_type, &payload).await? {
        return Ok(false);
    }

    if let Some(events) = events {
        events.webhook_handled(&payload).await;
    }
    Ok(true)
}
