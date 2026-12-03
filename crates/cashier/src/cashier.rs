//! The `Cashier` instance: configuration, Stripe client and store in one place.

use std::fmt;
use std::future::Future;
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use stripe::{AccountId, Client, ClientBuilder, IdempotencyKey, RequestStrategy};
use stripe_client_core::{RequestBuilder, StripeMethod};

use crate::config::CashierConfig;
use crate::error::{Error, Result};
use crate::money::{self, FormatOptions};
use crate::options::Options;
use crate::store::{BillableRecord, Store};

static GLOBAL: OnceLock<Arc<Cashier>> = OnceLock::new();

tokio::task_local! {
    static SCOPED: Arc<Cashier>;
}

/// Per-request settings for a Stripe API call.
///
/// The struct is `#[non_exhaustive]`: build it with `RequestOptions::default()`
/// and set the fields you need.
///
/// ```
/// let mut request_options = cashier::RequestOptions::default();
/// request_options.idempotency_key = Some("signup-42".to_owned());
/// ```
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct RequestOptions {
    /// The idempotency key to send. Stripe returns the first result again when
    /// a request repeats a key. The key must not be empty and must not be
    /// longer than 255 characters.
    pub idempotency_key: Option<String>,
    /// The ID of the connected account to act for, for example
    /// `"acct_123"`. Stripe's `Stripe-Account` header.
    pub stripe_account: Option<String>,
}

/// The Cashier instance. It holds the configuration, the Stripe client and the
/// [`Store`].
///
/// Set up one instance for the whole process with [`Cashier::init`], and read
/// it anywhere with [`Cashier::current`]. Use [`Cashier::scope`] to run code
/// against a different instance, for example in a test or for a second Stripe
/// account.
///
/// ```no_run
/// use cashier::{opts, store::MemoryStore, Cashier, CashierConfig, StripeMethod};
///
/// # async fn run() -> cashier::Result<()> {
/// Cashier::init(CashierConfig::from_env()?, MemoryStore::default())?;
///
/// let cashier = Cashier::current()?;
/// let customer: cashier::stripe_shared::Customer = cashier
///     .request(StripeMethod::Post, "/customers", &opts!({ "name": "Ada" }))
///     .await?;
/// println!("{}", customer.id);
/// # Ok(())
/// # }
/// ```
pub struct Cashier {
    config: CashierConfig,
    stripe: Client,
    store: Arc<dyn Store>,
}

// The Stripe client is left out: it holds the secret key.
impl fmt::Debug for Cashier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cashier")
            .field("config", &self.config)
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl Cashier {
    /// Creates an instance from a configuration and a store.
    ///
    /// The instance does not become the global one. Use [`Cashier::init`] for
    /// that.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`] when the Stripe client cannot be built, for
    /// example when the secret key or the API base URL is invalid.
    pub fn new(config: CashierConfig, store: impl Store) -> Result<Self> {
        let mut builder = ClientBuilder::new(config.secret());
        if let Some(api_base) = config.api_base() {
            builder = builder.url(api_base);
        }
        Ok(Self {
            stripe: builder.build()?,
            config,
            store: Arc::new(store),
        })
    }

    /// Creates an instance and makes it the global one for the process.
    ///
    /// Call it once at start-up, before the first [`Cashier::current`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::AlreadyInitialised`] when a global instance exists,
    /// and [`Error::Stripe`] when the Stripe client cannot be built.
    pub fn init(config: CashierConfig, store: impl Store) -> Result<()> {
        let cashier = Arc::new(Self::new(config, store)?);
        GLOBAL.set(cashier).map_err(|_| Error::AlreadyInitialised)
    }

    /// Returns the instance for the current code.
    ///
    /// Inside [`Cashier::scope`] this is the scoped instance. Everywhere else
    /// it is the global instance from [`Cashier::init`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when there is no scoped instance and
    /// [`Cashier::init`] has not run.
    pub fn current() -> Result<Arc<Cashier>> {
        SCOPED
            .try_with(Arc::clone)
            .ok()
            .or_else(|| GLOBAL.get().cloned())
            .ok_or(Error::NotInitialised)
    }

    /// Runs a future with `cashier` as the current instance.
    ///
    /// The scope covers the future and everything it awaits. A task started
    /// with `tokio::spawn` inside the future does not inherit the scope.
    pub async fn scope<F: Future>(cashier: Arc<Cashier>, f: F) -> F::Output {
        SCOPED.scope(cashier, f).await
    }

    /// The configuration.
    #[must_use]
    pub fn config(&self) -> &CashierConfig {
        &self.config
    }

    /// The Stripe client. Use it for Stripe calls that [`Cashier::request`]
    /// does not cover.
    #[must_use]
    pub fn stripe(&self) -> &Client {
        &self.stripe
    }

    /// The store.
    #[must_use]
    pub fn store(&self) -> &dyn Store {
        &*self.store
    }

    /// Sends a request to the Stripe API and decodes the response as `T`.
    ///
    /// `path` follows the API version prefix, for example `"/customers"`.
    /// Cashier sends `params` as the query string for `GET` and as a
    /// form-encoded body for every other method, with nested values written as
    /// `metadata[plan]=pro`. The encoding rules are:
    ///
    /// - A `null` value is sent as an empty string, which unsets the field in
    ///   Stripe.
    /// - An empty array or object is left out, at any depth. To clear such a
    ///   field in Stripe, send `null`.
    /// - A value nested more than 5 levels below its top-level key, as in
    ///   `a[b][c][d][e][f][g]`, is an error.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidOptions`] when `params` cannot be encoded, for
    /// example when it nests deeper than 5 levels, and
    /// [`Error::Stripe`] when Stripe returns an error, the network fails or the
    /// response does not decode as `T`.
    pub async fn request<T: miniserde::Deserialize>(
        &self,
        method: StripeMethod,
        path: &str,
        params: &Options,
    ) -> Result<T> {
        self.request_with(method, path, params, &RequestOptions::default())
            .await
    }

    /// Sends a request to the Stripe API with per-request settings.
    ///
    /// This is [`Cashier::request`] with an idempotency key and a connected
    /// account from [`RequestOptions`]. `params` follows the same encoding
    /// rules and the same nesting limit.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdempotencyKey`] when the key is empty or
    /// longer than 255 characters, before anything is sent. It returns the
    /// same errors as [`Cashier::request`] otherwise.
    pub async fn request_with<T: miniserde::Deserialize>(
        &self,
        method: StripeMethod,
        path: &str,
        params: &Options,
        request_options: &RequestOptions,
    ) -> Result<T> {
        let encoded = encode_params(params)?;
        let mut builder = RequestBuilder::new(method, path);
        match method {
            StripeMethod::Get => builder.query = encoded,
            _ => builder.body = encoded,
        }

        let mut request = builder.customize::<T>();
        if let Some(key) = &request_options.idempotency_key {
            request =
                request.request_strategy(RequestStrategy::Idempotent(IdempotencyKey::new(key)?));
        }
        if let Some(account) = &request_options.stripe_account {
            request = request.account_id(AccountId::from(account.as_str()));
        }
        Ok(request.send(&self.stripe).await?)
    }

    /// Formats an amount in minor units as money, for example `500` as
    /// `"$5.00"`.
    ///
    /// `currency` and `locale` default to the values in the configuration. The
    /// function from [`CashierConfigBuilder::format_currency_using`] runs
    /// instead of the built-in formatter when it is set.
    ///
    /// [`CashierConfigBuilder::format_currency_using`]: crate::CashierConfigBuilder::format_currency_using
    #[must_use]
    pub fn format_amount(
        &self,
        amount: i64,
        currency: Option<&str>,
        locale: Option<&str>,
        options: &FormatOptions,
    ) -> String {
        let currency = currency.unwrap_or_else(|| self.config.currency());
        let locale = locale.unwrap_or_else(|| self.config.currency_locale());
        self.config
            .format_with_custom_formatter(amount, currency, locale)
            .unwrap_or_else(|| money::format_amount(amount, currency, locale, options))
    }

    /// Finds the billable that has the given Stripe customer ID.
    ///
    /// Returns `Ok(None)` when no billable has the ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Store`] when the store fails.
    pub async fn find_billable(&self, stripe_id: &str) -> Result<Option<BillableRecord>> {
        Ok(self.store.find_billable_by_stripe_id(stripe_id).await?)
    }
}

/// Encodes options in the form that Stripe reads: `metadata[plan]=pro`.
///
/// Returns `None` when nothing is left to send, so a `GET` has no trailing `?`
/// and a `POST` has no body. Two rules apply: a `null` becomes an empty string, which
/// unsets the field in Stripe, and an empty array or object is left out,
/// because it holds no fields. Encoding here keeps a failure an error:
/// `RequestBuilder::form` panics on one.
fn encode_params(params: &Options) -> Result<Option<String>> {
    let Some(params) = prune(&Value::Object(params.as_map().clone())) else {
        return Ok(None);
    };
    let encoded = serde_qs::to_string(&params).map_err(|e| Error::InvalidOptions(e.to_string()))?;
    Ok(Some(encoded))
}

/// Applies the two encoding rules. Returns `None` for a value that holds no
/// fields: an empty array or object, or one whose members all vanish.
fn prune(value: &Value) -> Option<Value> {
    match value {
        Value::Null => Some(Value::String(String::new())),
        Value::Array(items) => {
            let kept: Vec<Value> = items.iter().filter_map(prune).collect();
            (!kept.is_empty()).then_some(Value::Array(kept))
        }
        Value::Object(map) => {
            let kept: serde_json::Map<String, Value> = map
                .iter()
                .filter_map(|(key, value)| Some((key.clone(), prune(value)?)))
                .collect();
            (!kept.is_empty()).then_some(Value::Object(kept))
        }
        other => Some(other.clone()),
    }
}
