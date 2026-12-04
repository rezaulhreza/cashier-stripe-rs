//! The payment confirmation page.
//!
//! Some payments need the customer to finish them: a bank asks for
//! 3D Secure, or a card fails and the customer must enter another one.
//! [`Error::IncompletePayment`](crate::Error::IncompletePayment) carries such
//! a payment. Send the customer to a route of your application that serves
//! [`show`] for the payment intent ID, for example
//! `/stripe/payment/{id}?redirect=/billing`. The page shows the state of the
//! payment and confirms it with Stripe.js. After confirmation, the "Go back"
//! link leads to `redirect`.
//!
//! The page needs the publishable key from
//! [`CashierConfigBuilder::key`](crate::CashierConfigBuilder::key) or
//! `STRIPE_KEY`.
//!
//! ```no_run
//! use cashier::payment_page::{self, PaymentPageRequest};
//!
//! # async fn run(id: &str, host: &str, raw_query: &str) {
//! let request = PaymentPageRequest::new(host).query(raw_query);
//! let response = payment_page::show(id, &request).await;
//! if let Some(error) = response.error() {
//!     eprintln!("payment page failed: {error}");
//! }
//! // Send `response.status()`, `response.content_type()` and
//! // `response.body()` back to the browser.
//! # }
//! ```
//!
//! To use your own template, build the data with [`PaymentPage::load`] and
//! render it yourself.

mod redirect;
mod template;

use serde::Serialize;
use stripe_client_core::StripeMethod;
use stripe_shared::PaymentIntent;
use stripe_types::Expandable;

pub use redirect::{RedirectError, verify_redirect_url};

use crate::cashier::Cashier;
use crate::error::{Error, Result, is_not_found};
use crate::options::Options;
use crate::path;
use crate::payment::Payment;

/// The values of the browser request that the payment page reads.
///
/// Build it with the host of the request and the raw query string.
#[derive(Debug, Clone, Default)]
pub struct PaymentPageRequest {
    host: String,
    redirect: Option<String>,
    redirect_status: Option<String>,
    source_type: Option<String>,
}

impl PaymentPageRequest {
    /// Starts a request for the page served on `host`, for example
    /// `"example.com"` or `"example.com:8080"`.
    ///
    /// A `redirect` URL with a host must name this host.
    #[must_use]
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            ..Self::default()
        }
    }

    /// Reads `redirect`, `redirect_status` and `source_type` from the raw
    /// query string, for example `"redirect=%2Fbilling"`.
    ///
    /// Stripe adds `redirect_status` when it sends the customer back to the
    /// page after a payment method that redirects. A leading `?` is ignored.
    #[must_use]
    pub fn query(mut self, raw_query: &str) -> Self {
        let raw_query = raw_query.strip_prefix('?').unwrap_or(raw_query);
        for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
            let value = Some(value.into_owned());
            match key.as_ref() {
                "redirect" => self.redirect = value,
                "redirect_status" => self.redirect_status = value,
                "source_type" => self.source_type = value,
                _ => {}
            }
        }
        self
    }
}

/// The data that the payment page shows.
///
/// [`show`] renders it with the built-in template. Serialize it to render it
/// with your own.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct PaymentPage {
    /// The Stripe publishable key for Stripe.js.
    pub stripe_key: String,
    /// The formatted amount, for example `"$10.00"`.
    pub amount: String,
    /// The fields of the payment intent that Stripe.js needs.
    pub payment_intent: PaymentPageIntent,
    /// The payment method type to offer first, for example `"card"`.
    ///
    /// The `source_type` query value when the payment intent allows that
    /// type, else the type of the payment method on the payment intent.
    pub payment_method: Option<String>,
    /// The message to show when Stripe sent the customer back with
    /// `redirect_status=failed`.
    pub error_message: Option<String>,
    /// The name of the Stripe customer, used as the default billing name.
    pub customer_name: Option<String>,
    /// The email address of the Stripe customer, used as the default
    /// billing email address.
    pub customer_email: Option<String>,
    /// Where the "Go back" link leads: the `redirect` query value, else `/`.
    pub redirect: String,
}

/// The fields of a payment intent that the payment page passes to
/// Stripe.js.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct PaymentPageIntent {
    /// The payment intent ID, for example `"pi_123"`.
    pub id: String,
    /// The status, for example `"requires_action"`.
    pub status: String,
    /// The client secret that lets Stripe.js confirm the payment intent.
    pub client_secret: Option<String>,
    /// The payment method types the payment intent accepts.
    pub payment_method_types: Vec<String>,
    /// The ID of the payment method attached to the payment intent.
    pub payment_method: Option<String>,
}

const FAILED_REDIRECT_MESSAGE: &str =
    "The payment could not be confirmed. Try again, or use another payment method.";

impl PaymentPage {
    /// Loads the data for the payment intent `id`.
    ///
    /// Checks the `redirect` value first, then sends
    /// `GET /payment_intents/{id}` with the customer and the payment method
    /// expanded. Returns `None` when Stripe has no payment intent with that
    /// ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Redirect`] when the `redirect` value is refused,
    /// [`Error::MissingConfig`] when no publishable key is configured,
    /// [`Error::InvalidId`] for a blank ID, and [`Error::Stripe`] when
    /// Stripe fails.
    pub async fn load(id: &str, request: &PaymentPageRequest) -> Result<Option<Self>> {
        if let Some(redirect) = &request.redirect {
            verify_redirect_url(redirect, &request.host)?;
        }
        let cashier = Cashier::current()?;
        let stripe_key = cashier
            .config()
            .key()
            .ok_or(Error::MissingConfig("STRIPE_KEY"))?
            .to_owned();

        let path = format!("/payment_intents/{}", path::id("payment intent", id)?);
        let mut params = Options::new();
        params.insert(
            "expand".to_owned(),
            serde_json::json!(["customer", "payment_method"]),
        );
        let intent =
            match Box::pin(cashier.request::<PaymentIntent>(StripeMethod::Get, &path, &params))
                .await
            {
                Ok(intent) => intent,
                Err(error) if is_not_found(&error) => return Ok(None),
                Err(error) => return Err(error),
            };
        Ok(Some(Self::from_intent(stripe_key, intent, request)))
    }

    fn from_intent(
        stripe_key: String,
        intent: PaymentIntent,
        request: &PaymentPageRequest,
    ) -> Self {
        let (customer_name, customer_email) = match &intent.customer {
            Some(Expandable::Object(customer)) => (customer.name.clone(), customer.email.clone()),
            _ => (None, None),
        };
        let (payment_method, attached_type) = match &intent.payment_method {
            Some(Expandable::Object(method)) => {
                (Some(method.id.to_string()), Some(method.type_.to_string()))
            }
            Some(Expandable::Id(id)) => (Some(id.to_string()), None),
            None => (None, None),
        };
        let allowed = |kind: &String| intent.payment_method_types.contains(kind);
        let selected = request
            .source_type
            .clone()
            .filter(allowed)
            .or(attached_type.filter(allowed));

        let payment = Payment::new(intent);
        let intent = payment.as_stripe_payment_intent();
        Self {
            stripe_key,
            amount: payment.amount(),
            payment_intent: PaymentPageIntent {
                id: payment.id().to_owned(),
                status: intent.status.to_string(),
                client_secret: intent.client_secret.clone(),
                payment_method_types: intent.payment_method_types.clone(),
                payment_method,
            },
            payment_method: selected,
            error_message: (request.redirect_status.as_deref() == Some("failed"))
                .then(|| FAILED_REDIRECT_MESSAGE.to_owned()),
            customer_name,
            customer_email,
            redirect: request.redirect.clone().unwrap_or_else(|| "/".to_owned()),
        }
    }

    /// Renders the page with the built-in HTML template.
    ///
    /// The page loads Stripe.js from `js.stripe.com` and confirms the
    /// payment in the browser. Every value is escaped for its place in the
    /// HTML.
    #[must_use]
    pub fn render(&self) -> String {
        template::render(self)
    }
}

/// The response of the payment page route.
#[derive(Debug)]
pub struct PaymentPageResponse {
    status: u16,
    body: String,
    error: Option<Error>,
}

impl PaymentPageResponse {
    /// The HTTP status code: 200 for the page, 403 for a refused `redirect`,
    /// 404 for an unknown payment intent and 500 for any other failure.
    #[must_use]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The HTML body.
    #[must_use]
    pub fn body(&self) -> &str {
        &self.body
    }

    /// The `Content-Type` header value, `text/html; charset=utf-8`.
    #[must_use]
    pub fn content_type(&self) -> &'static str {
        "text/html; charset=utf-8"
    }

    /// The error behind a status other than 200, for your logs.
    #[must_use]
    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }

    fn failed(status: u16, message: &str, error: Option<Error>) -> Self {
        Self {
            status,
            body: template::message_page(message),
            error,
        }
    }
}

/// Serves the payment page for the payment intent `id`.
///
/// Runs [`PaymentPage::load`] and renders the result. It never fails: every
/// error becomes a status, and [`PaymentPageResponse::error`] keeps the
/// cause.
pub async fn show(id: &str, request: &PaymentPageRequest) -> PaymentPageResponse {
    match PaymentPage::load(id, request).await {
        Ok(Some(page)) => PaymentPageResponse {
            status: 200,
            body: page.render(),
            error: None,
        },
        Ok(None) => PaymentPageResponse::failed(404, "Payment not found.", None),
        Err(error @ Error::Redirect(_)) => {
            PaymentPageResponse::failed(403, "This redirect is not allowed.", Some(error))
        }
        Err(error @ Error::InvalidId { .. }) => {
            PaymentPageResponse::failed(404, "Payment not found.", Some(error))
        }
        Err(error) => PaymentPageResponse::failed(
            500,
            "The payment cannot be shown right now. Try again later.",
            Some(error),
        ),
    }
}
