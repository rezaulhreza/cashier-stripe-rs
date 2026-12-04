//! Creating the Stripe webhook endpoint.

use stripe_client_core::StripeMethod;

use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::options::Options;
use crate::path;

/// The event types that Cashier handles, which a new endpoint receives by
/// default.
pub const DEFAULT_EVENTS: [&str; 8] = [
    "customer.subscription.created",
    "customer.subscription.updated",
    "customer.subscription.deleted",
    "customer.updated",
    "customer.deleted",
    "payment_method.automatically_updated",
    "invoice.payment_action_required",
    "invoice.payment_succeeded",
];

/// The settings of a new Stripe webhook endpoint.
#[derive(Debug, Clone)]
pub struct WebhookEndpointOptions {
    url: String,
    events: Vec<String>,
    api_version: Option<String>,
    disabled: bool,
}

impl WebhookEndpointOptions {
    /// Starts the settings for an endpoint that receives events at `url`,
    /// for example `"https://example.com/stripe/webhook"`.
    ///
    /// The endpoint receives the [`DEFAULT_EVENTS`] with the API version of
    /// the Stripe client, and is enabled.
    #[must_use]
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            events: DEFAULT_EVENTS
                .iter()
                .map(|&event| event.to_owned())
                .collect(),
            api_version: None,
            disabled: false,
        }
    }

    /// Sets the event types the endpoint receives, in place of the
    /// [`DEFAULT_EVENTS`].
    #[must_use]
    pub fn events<I, S>(mut self, events: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.events = events.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the Stripe API version of the events, for example
    /// `"2026-09-30.endive"`.
    ///
    /// The built-in handlers read events of the version the Stripe client
    /// uses, so change it only for an application that reads other fields.
    #[must_use]
    pub fn api_version(mut self, version: impl Into<String>) -> Self {
        self.api_version = Some(version.into());
        self
    }

    /// Disables the endpoint right after it is created. Enable it later in
    /// the Stripe dashboard.
    #[must_use]
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
}

/// A Stripe webhook endpoint that [`create_endpoint`] created.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CreatedWebhookEndpoint {
    /// The endpoint ID, for example `"we_123"`.
    pub id: String,
    /// The URL that receives the events.
    pub url: String,
    /// The signing secret, for example `"whsec_123"`. Set it with
    /// [`CashierConfigBuilder::webhook_secret`](crate::CashierConfigBuilder::webhook_secret)
    /// or `STRIPE_WEBHOOK_SECRET`. Stripe returns it only when the endpoint
    /// is created.
    pub secret: Option<String>,
    /// The API version of the events.
    pub api_version: Option<String>,
    /// The event types the endpoint receives.
    pub enabled_events: Vec<String>,
    /// Whether the endpoint is disabled.
    pub disabled: bool,
}

#[derive(miniserde::Deserialize)]
struct Endpoint {
    id: String,
    url: String,
    secret: Option<String>,
    api_version: Option<String>,
    enabled_events: Vec<String>,
    status: String,
}

/// Creates a Stripe webhook endpoint for the Cashier webhook route.
///
/// Sends `POST /webhook_endpoints` with the URL, the event types and the
/// API version. When the options disable the endpoint, it then sends
/// `POST /webhook_endpoints/{id}` with `disabled=true`, because Stripe
/// creates every endpoint enabled.
///
/// ```no_run
/// use cashier::webhook::{WebhookEndpointOptions, create_endpoint};
///
/// # async fn run() -> cashier::Result<()> {
/// let endpoint =
///     create_endpoint(&WebhookEndpointOptions::new("https://example.com/stripe/webhook")).await?;
/// println!("STRIPE_WEBHOOK_SECRET={}", endpoint.secret.unwrap_or_default());
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// Returns [`Error::NotInitialised`] when no `Cashier` is set up,
/// [`Error::InvalidOptions`] when the event list is empty, and
/// [`Error::Stripe`] when Stripe refuses the endpoint, for example for a
/// URL that is not public HTTPS in live mode.
pub async fn create_endpoint(options: &WebhookEndpointOptions) -> Result<CreatedWebhookEndpoint> {
    if options.events.is_empty() {
        return Err(Error::InvalidOptions(
            "a webhook endpoint needs at least one event type".to_owned(),
        ));
    }
    let cashier = Cashier::current()?;
    let api_version = options
        .api_version
        .clone()
        .unwrap_or_else(|| stripe_shared::version::VERSION.as_str().to_owned());

    let mut params = Options::new();
    params.insert("url", options.url.as_str());
    params.insert("enabled_events", options.events.clone());
    params.insert("api_version", api_version);
    let mut endpoint: Endpoint = cashier
        .request(StripeMethod::Post, "/webhook_endpoints", &params)
        .await?;

    if options.disabled {
        let path = format!(
            "/webhook_endpoints/{}",
            path::id("webhook endpoint", &endpoint.id)?
        );
        let mut params = Options::new();
        params.insert("disabled", true);
        let updated: Endpoint = cashier.request(StripeMethod::Post, &path, &params).await?;
        endpoint.status = updated.status;
    }

    Ok(CreatedWebhookEndpoint {
        disabled: endpoint.status == "disabled",
        id: endpoint.id,
        url: endpoint.url,
        secret: endpoint.secret,
        api_version: endpoint.api_version,
        enabled_events: endpoint.enabled_events,
    })
}
