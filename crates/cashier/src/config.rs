//! Cashier configuration: settings and feature toggles.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::error::{Error, Result};
use crate::events::CashierEvents;
use crate::invoice::InvoiceRenderer;
use crate::webhook::{HandlerFuture, HandlerResult, WebhookHandler};

type CurrencyFormatter = Arc<dyn Fn(i64, &str, &str) -> String + Send + Sync>;

const DEFAULT_PATH: &str = "stripe";
const DEFAULT_CURRENCY: &str = "usd";
const DEFAULT_CURRENCY_LOCALE: &str = "en";
const DEFAULT_WEBHOOK_TOLERANCE: Duration = Duration::from_secs(300);

/// Configuration for Cashier.
///
/// Build one with [`CashierConfig::builder`], or read it from the environment
/// with [`CashierConfig::from_env`].
///
/// ```
/// use cashier::CashierConfig;
///
/// let config = CashierConfig::builder("sk_test_123")
///     .currency("gbp")
///     .currency_locale("en_GB")
///     .build();
/// assert_eq!(config.currency(), "gbp");
/// ```
#[derive(Clone)]
pub struct CashierConfig {
    secret: String,
    key: Option<String>,
    path: String,
    currency: String,
    currency_locale: String,
    deactivate_past_due: bool,
    deactivate_incomplete: bool,
    calculate_taxes: bool,
    billing_portal_return_url: Option<String>,
    checkout_return_url: Option<String>,
    api_base: Option<String>,
    format_currency_using: Option<CurrencyFormatter>,
    webhook_secret: Option<String>,
    webhook_tolerance: Duration,
    events: Option<Arc<dyn CashierEvents>>,
    invoice_renderer: Option<Arc<dyn InvoiceRenderer>>,
    webhook_handlers: BTreeMap<String, WebhookHandler>,
}

impl CashierConfig {
    /// Starts a [`CashierConfigBuilder`] with the Stripe secret key.
    pub fn builder(secret: impl Into<String>) -> CashierConfigBuilder {
        CashierConfigBuilder {
            config: CashierConfig {
                secret: secret.into(),
                key: None,
                path: DEFAULT_PATH.to_owned(),
                currency: DEFAULT_CURRENCY.to_owned(),
                currency_locale: DEFAULT_CURRENCY_LOCALE.to_owned(),
                deactivate_past_due: true,
                deactivate_incomplete: true,
                calculate_taxes: false,
                billing_portal_return_url: None,
                checkout_return_url: None,
                api_base: None,
                format_currency_using: None,
                webhook_secret: None,
                webhook_tolerance: DEFAULT_WEBHOOK_TOLERANCE,
                events: None,
                invoice_renderer: None,
                webhook_handlers: BTreeMap::new(),
            },
        }
    }

    /// Reads the configuration from the process environment.
    ///
    /// See [`CashierConfig::from_lookup`] for the variable names.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingConfig`] when `STRIPE_SECRET` is not set or is
    /// blank.
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Turns the configuration back into a builder, to add what the
    /// environment cannot hold, such as event listeners, webhook handlers or
    /// an invoice renderer.
    ///
    /// ```
    /// use cashier::CashierConfig;
    ///
    /// let config = CashierConfig::builder("sk_test_123").currency("eur").build();
    /// let config = config.into_builder().currency_locale("de_DE").build();
    /// assert_eq!(config.currency(), "eur");
    /// assert_eq!(config.currency_locale(), "de_DE");
    /// ```
    pub fn into_builder(self) -> CashierConfigBuilder {
        CashierConfigBuilder { config: self }
    }

    /// Reads the configuration through a lookup function.
    ///
    /// The lookup maps a variable name to its value. The names are
    /// `STRIPE_SECRET` (required), `STRIPE_KEY`, `STRIPE_WEBHOOK_SECRET`,
    /// `STRIPE_WEBHOOK_TOLERANCE` (whole seconds), `CASHIER_PATH`,
    /// `CASHIER_CURRENCY` and `CASHIER_CURRENCY_LOCALE`. A variable that the
    /// lookup does not return keeps its default value. A blank
    /// `STRIPE_WEBHOOK_SECRET` counts as not set.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingConfig`] when the lookup has no `STRIPE_SECRET`,
    /// or the value is empty or only whitespace, and
    /// [`Error::InvalidConfig`] when `STRIPE_WEBHOOK_TOLERANCE` is not a
    /// whole number of seconds.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let secret = lookup("STRIPE_SECRET")
            .filter(|secret| !secret.trim().is_empty())
            .ok_or(Error::MissingConfig("STRIPE_SECRET"))?;
        let mut builder = Self::builder(secret);
        if let Some(key) = lookup("STRIPE_KEY") {
            builder = builder.key(key);
        }
        if let Some(secret) = lookup("STRIPE_WEBHOOK_SECRET").filter(|s| !s.trim().is_empty()) {
            builder = builder.webhook_secret(secret);
        }
        if let Some(tolerance) = lookup("STRIPE_WEBHOOK_TOLERANCE") {
            let seconds = tolerance
                .trim()
                .parse::<u64>()
                .map_err(|_| Error::InvalidConfig {
                    name: "STRIPE_WEBHOOK_TOLERANCE",
                    value: tolerance.clone(),
                })?;
            builder = builder.webhook_tolerance(Duration::from_secs(seconds));
        }
        if let Some(path) = lookup("CASHIER_PATH") {
            builder = builder.path(path);
        }
        if let Some(currency) = lookup("CASHIER_CURRENCY") {
            builder = builder.currency(currency);
        }
        if let Some(locale) = lookup("CASHIER_CURRENCY_LOCALE") {
            builder = builder.currency_locale(locale);
        }
        Ok(builder.build())
    }

    /// The Stripe secret API key.
    #[must_use]
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// The Stripe publishable API key, if set.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// The path prefix that the application mounts its Stripe webhook route
    /// under. The default is `stripe`.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The default currency code. The default is `usd`.
    #[must_use]
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// The locale used to format money. The default is `en`.
    #[must_use]
    pub fn currency_locale(&self) -> &str {
        &self.currency_locale
    }

    /// Whether a `past_due` subscription counts as inactive. The default is
    /// `true`.
    #[must_use]
    pub fn deactivate_past_due(&self) -> bool {
        self.deactivate_past_due
    }

    /// Whether an `incomplete` subscription counts as inactive. The default is
    /// `true`.
    #[must_use]
    pub fn deactivate_incomplete(&self) -> bool {
        self.deactivate_incomplete
    }

    /// Whether Stripe Tax calculates taxes automatically. The default is
    /// `false`.
    #[must_use]
    pub fn calculate_taxes(&self) -> bool {
        self.calculate_taxes
    }

    /// The default return URL for the billing portal, if set.
    #[must_use]
    pub fn billing_portal_return_url(&self) -> Option<&str> {
        self.billing_portal_return_url.as_deref()
    }

    /// The URL that a Checkout session returns to when the options name
    /// none, if set. See
    /// [`CashierConfigBuilder::checkout_return_url`].
    #[must_use]
    pub fn checkout_return_url(&self) -> Option<&str> {
        self.checkout_return_url.as_deref()
    }

    /// A custom Stripe API base URL, if set. Use it to point at `stripe-mock`.
    #[must_use]
    pub fn api_base(&self) -> Option<&str> {
        self.api_base.as_deref()
    }

    /// The secret that signs the webhook requests of the Stripe endpoint,
    /// `whsec_...`, if set. Webhook requests are refused without it.
    #[must_use]
    pub fn webhook_secret(&self) -> Option<&str> {
        self.webhook_secret.as_deref()
    }

    /// How far the timestamp of a webhook signature may be from the current
    /// time. The default is 300 seconds. Zero turns the time check off.
    #[must_use]
    pub fn webhook_tolerance(&self) -> Duration {
        self.webhook_tolerance
    }

    /// The listener from [`CashierConfigBuilder::events`].
    pub(crate) fn events(&self) -> Option<&dyn CashierEvents> {
        self.events.as_deref()
    }

    /// The renderer that [`Invoice::pdf`](crate::Invoice::pdf) uses, if one
    /// is registered.
    #[must_use]
    pub fn invoice_renderer(&self) -> Option<&dyn InvoiceRenderer> {
        self.invoice_renderer.as_deref()
    }

    /// The handler that the application registered for an event type.
    pub(crate) fn webhook_handler(&self, event_type: &str) -> Option<&WebhookHandler> {
        self.webhook_handlers.get(event_type)
    }

    /// Formats an amount with the function from
    /// [`CashierConfigBuilder::format_currency_using`], or returns `None` when
    /// no such function is set.
    pub(crate) fn format_with_custom_formatter(
        &self,
        amount: i64,
        currency: &str,
        locale: &str,
    ) -> Option<String> {
        self.format_currency_using
            .as_ref()
            .map(|format| format(amount, currency, locale))
    }
}

/// Prints `..` without quotes, so the formatter shows as `Some(..)`.
struct Elided;

impl fmt::Debug for Elided {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("..")
    }
}

impl fmt::Debug for CashierConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CashierConfig")
            .field("secret", &"sk_***")
            .field("key", &self.key)
            .field("path", &self.path)
            .field("currency", &self.currency)
            .field("currency_locale", &self.currency_locale)
            .field("deactivate_past_due", &self.deactivate_past_due)
            .field("deactivate_incomplete", &self.deactivate_incomplete)
            .field("calculate_taxes", &self.calculate_taxes)
            .field("billing_portal_return_url", &self.billing_portal_return_url)
            .field("checkout_return_url", &self.checkout_return_url)
            .field("api_base", &self.api_base)
            .field(
                "format_currency_using",
                &self.format_currency_using.as_ref().map(|_| Elided),
            )
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "whsec_***"),
            )
            .field("webhook_tolerance", &self.webhook_tolerance)
            .field("events", &self.events.as_ref().map(|_| Elided))
            .field(
                "invoice_renderer",
                &self.invoice_renderer.as_ref().map(|_| Elided),
            )
            .field(
                "webhook_handlers",
                &self.webhook_handlers.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// Builds a [`CashierConfig`]. Create it with [`CashierConfig::builder`].
#[derive(Debug, Clone)]
#[must_use = "call `build()` to get the `CashierConfig`"]
pub struct CashierConfigBuilder {
    config: CashierConfig,
}

impl CashierConfigBuilder {
    /// Sets the Stripe publishable API key.
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.config.key = Some(key.into());
        self
    }

    /// Sets the path prefix that the application mounts its Stripe webhook
    /// route under.
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.config.path = path.into();
        self
    }

    /// Sets the default currency code.
    pub fn currency(mut self, currency: impl Into<String>) -> Self {
        self.config.currency = currency.into();
        self
    }

    /// Sets the locale used to format money.
    pub fn currency_locale(mut self, locale: impl Into<String>) -> Self {
        self.config.currency_locale = locale.into();
        self
    }

    /// Sets the default return URL for the billing portal.
    pub fn billing_portal_return_url(mut self, url: impl Into<String>) -> Self {
        self.config.billing_portal_return_url = Some(url.into());
        self
    }

    /// Sets the URL that a Checkout session returns to when its options name
    /// none, for example the home page of the application.
    ///
    /// A hosted session gets it as `success_url` with `?checkout=success` and
    /// as `cancel_url` with `?checkout=cancelled`. An embedded session gets
    /// it as `return_url`.
    pub fn checkout_return_url(mut self, url: impl Into<String>) -> Self {
        self.config.checkout_return_url = Some(url.into());
        self
    }

    /// Sets a custom Stripe API base URL, for example for `stripe-mock`.
    pub fn api_base(mut self, url: impl Into<String>) -> Self {
        self.config.api_base = Some(url.into());
        self
    }

    /// Counts `past_due` subscriptions as active.
    pub fn keep_past_due_subscriptions_active(mut self) -> Self {
        self.config.deactivate_past_due = false;
        self
    }

    /// Counts `incomplete` subscriptions as active.
    pub fn keep_incomplete_subscriptions_active(mut self) -> Self {
        self.config.deactivate_incomplete = false;
        self
    }

    /// Turns on automatic tax calculation.
    pub fn calculate_taxes(mut self) -> Self {
        self.config.calculate_taxes = true;
        self
    }

    /// Sets the function that formats money.
    ///
    /// The function receives the amount in minor units, the currency code and
    /// the locale.
    pub fn format_currency_using(
        mut self,
        formatter: impl Fn(i64, &str, &str) -> String + Send + Sync + 'static,
    ) -> Self {
        self.config.format_currency_using = Some(Arc::new(formatter));
        self
    }

    /// Sets the secret that signs the webhook requests of the Stripe
    /// endpoint. The Stripe dashboard shows it, and `stripe listen` prints it
    /// for local work.
    pub fn webhook_secret(mut self, secret: impl Into<String>) -> Self {
        self.config.webhook_secret = Some(secret.into());
        self
    }

    /// Sets how far the timestamp of a webhook signature may be from the
    /// current time. Zero turns the time check off.
    pub fn webhook_tolerance(mut self, tolerance: Duration) -> Self {
        self.config.webhook_tolerance = tolerance;
        self
    }

    /// Sets the listener for the events that Cashier fires.
    pub fn events(mut self, listener: impl CashierEvents) -> Self {
        self.config.events = Some(Arc::new(listener));
        self
    }

    /// Registers the renderer that turns invoices into files for
    /// [`Invoice::pdf`](crate::Invoice::pdf) and
    /// [`Invoice::download`](crate::Invoice::download).
    ///
    /// The crate `cashier-stripe-rs-pdf` has one that writes PDF files.
    pub fn invoice_renderer(mut self, renderer: impl InvoiceRenderer) -> Self {
        self.config.invoice_renderer = Some(Arc::new(renderer));
        self
    }

    /// Registers a handler for one Stripe event type, for example
    /// `"charge.succeeded"`.
    ///
    /// The handler receives the whole Stripe event. A handler for an event
    /// type that Cashier handles itself replaces the built-in handler. A
    /// second handler for the same type replaces the first. When the handler
    /// returns an error, the webhook responds with status 500 and Stripe
    /// sends the event again later.
    ///
    /// ```
    /// use cashier::CashierConfig;
    ///
    /// let config = CashierConfig::builder("sk_test_123")
    ///     .webhook_handler("charge.succeeded", |event: serde_json::Value| async move {
    ///         println!("charge {}", event["data"]["object"]["id"]);
    ///         Ok(())
    ///     })
    ///     .build();
    /// ```
    pub fn webhook_handler<F, Fut>(mut self, event_type: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let handler: WebhookHandler =
            Arc::new(move |event: Value| -> HandlerFuture { Box::pin(handler(event)) });
        self.config
            .webhook_handlers
            .insert(event_type.into(), handler);
        self
    }

    /// Finishes the builder.
    #[must_use]
    pub fn build(self) -> CashierConfig {
        self.config
    }
}
