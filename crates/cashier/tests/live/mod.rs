//! Shared harness for the Stripe test-mode tests in `stripe_*.rs`.
//!
//! A test calls [`Live::start`], runs its code inside [`Cashier::scope`] with
//! `live.cashier`, and calls [`Live::finish`] when it passes. `finish`
//! deletes or deactivates what the test created, newest first: customers
//! and coupons are deleted; prices, products, promotion codes, tax rates and
//! meters are deactivated, because Stripe keeps them.
#![allow(dead_code, reason = "every test target uses a different part")]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};

use cashier::prelude::*;
use cashier::store::MemoryStore;
use cashier::{StripeMethod, opts};
use chrono::{DateTime, Utc};
use tokio::sync::{Mutex, MutexGuard};

/// Serialises the tests of one target, so their requests stay below the
/// rate limit of the Stripe test mode.
static LOCK: Mutex<()> = Mutex::const_new(());

/// A billable whose payment method, trial and tax rates the tests set.
#[derive(Debug, Default)]
pub struct Account {
    pub id: i64,
    pub stripe_id: Option<String>,
    pub pm_type: Option<String>,
    pub pm_last_four: Option<String>,
    pub trial_ends_at: Option<DateTime<Utc>>,
    pub tax_rates: Vec<String>,
    pub price_tax_rates: HashMap<String, Vec<String>>,
}

impl Account {
    /// The account with key `id` and no Stripe customer.
    pub fn new(id: i64) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
}

impl Billable for Account {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(self.id)
    }

    fn stripe_id(&self) -> Option<&str> {
        self.stripe_id.as_deref()
    }

    fn set_stripe_id(&mut self, stripe_id: Option<String>) {
        self.stripe_id = stripe_id;
    }

    fn stripe_name(&self) -> Option<String> {
        Some("Ada Lovelace".to_owned())
    }

    fn stripe_email(&self) -> Option<String> {
        Some("ada@example.com".to_owned())
    }

    fn pm_type(&self) -> Option<&str> {
        self.pm_type.as_deref()
    }

    fn set_pm_type(&mut self, pm_type: Option<String>) {
        self.pm_type = pm_type;
    }

    fn pm_last_four(&self) -> Option<&str> {
        self.pm_last_four.as_deref()
    }

    fn set_pm_last_four(&mut self, pm_last_four: Option<String>) {
        self.pm_last_four = pm_last_four;
    }

    fn trial_ends_at(&self) -> Option<DateTime<Utc>> {
        self.trial_ends_at
    }

    fn set_trial_ends_at(&mut self, trial_ends_at: Option<DateTime<Utc>>) {
        self.trial_ends_at = trial_ends_at;
    }

    fn tax_rates(&self) -> Vec<String> {
        self.tax_rates.clone()
    }

    fn price_tax_rates(&self) -> HashMap<String, Vec<String>> {
        self.price_tax_rates.clone()
    }
}

/// Loads `.env.test` from the workspace root when the file exists. Variables
/// that are already set keep their value.
fn load_env_file() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env.test");
    if file.is_file() {
        dotenvy::from_path(&file)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
    }
}

/// The part of a created Stripe object that the tests read.
#[derive(miniserde::Deserialize)]
struct Created {
    id: String,
}

/// One test: its `Cashier`, its store, what it must clean up, and the lock
/// that keeps it alone.
pub struct Live {
    pub cashier: Arc<Cashier>,
    pub store: MemoryStore,
    cleanup: StdMutex<Vec<(StripeMethod, String, Options)>>,
    _turn: MutexGuard<'static, ()>,
}

impl Live {
    /// Waits for its turn, then creates a `Cashier` for the Stripe test mode
    /// account with a store that holds billables 1 and 2. Panics before any
    /// request when the key is not a test mode key.
    pub async fn start() -> Self {
        Self::start_with(|config| config).await
    }

    /// Like [`Live::start`], with changes to the configuration.
    pub async fn start_with(
        configure: impl FnOnce(cashier::CashierConfigBuilder) -> cashier::CashierConfigBuilder,
    ) -> Self {
        let turn = LOCK.lock().await;
        load_env_file();
        let config = CashierConfig::from_env().expect("STRIPE_SECRET must be set");
        assert!(
            config.secret().starts_with("sk_test_") || config.secret().starts_with("rk_test_"),
            "STRIPE_SECRET must be a test mode key that starts with sk_test_ or rk_test_"
        );
        let config = configure(cashier::CashierConfig::builder(config.secret())).build();
        let store = MemoryStore::default();
        store.insert_billable(1);
        store.insert_billable(2);
        Self {
            cashier: Arc::new(
                Cashier::new(config, store.clone()).expect("the Stripe client must build"),
            ),
            store,
            cleanup: StdMutex::new(Vec::new()),
            _turn: turn,
        }
    }

    /// Creates a Stripe object and returns its ID.
    pub async fn create(&self, path: &str, options: &Options) -> String {
        let created: Created = self
            .cashier
            .request(StripeMethod::Post, path, options)
            .await
            .unwrap_or_else(|error| panic!("{path} must be created: {error}"));
        created.id
    }

    /// Records a request that [`Live::finish`] sends.
    pub fn clean_up(&self, method: StripeMethod, path: impl Into<String>, options: Options) {
        self.cleanup
            .lock()
            .expect("the cleanup list is not poisoned")
            .push((method, path.into(), options));
    }

    /// Deletes the Stripe customer of `account` in [`Live::finish`].
    pub fn delete_customer_of(&self, account: &Account) {
        let id = account
            .stripe_id
            .clone()
            .expect("the account has a Stripe customer");
        self.clean_up(
            StripeMethod::Delete,
            format!("/customers/{id}"),
            Options::new(),
        );
    }

    /// A unique suffix for names and codes.
    pub fn suffix() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }

    /// A new product with one price for each amount in cents: monthly when
    /// `recurring`, one-time otherwise.
    pub async fn prices(&self, amounts: &[i64], recurring: bool) -> (String, Vec<String>) {
        let suffix = Self::suffix();
        let product = self
            .create(
                "/products",
                &opts!({ "name": format!("Billing test product {suffix}") }),
            )
            .await;
        let mut prices = Vec::new();
        for amount in amounts {
            let mut options = opts!({
                "product": product,
                "currency": "usd",
                "unit_amount": amount,
                "nickname": format!("{amount} {suffix}"),
            });
            if recurring {
                options.insert("recurring", serde_json::json!({ "interval": "month" }));
            }
            let price = self.create("/prices", &options).await;
            self.clean_up(
                StripeMethod::Post,
                format!("/prices/{price}"),
                opts!({ "active": false }),
            );
            prices.push(price);
        }
        self.clean_up(
            StripeMethod::Post,
            format!("/products/{product}"),
            opts!({ "active": false }),
        );
        (product, prices)
    }

    /// A tax rate of 21% that is added to the price.
    pub async fn tax_rate(&self) -> String {
        let rate = self
            .create(
                "/tax_rates",
                &opts!({
                    "display_name": "VAT",
                    "description": "VAT Belgium",
                    "jurisdiction": "BE",
                    "percentage": 21,
                    "inclusive": false,
                }),
            )
            .await;
        self.clean_up(
            StripeMethod::Post,
            format!("/tax_rates/{rate}"),
            opts!({ "active": false }),
        );
        rate
    }

    /// Sends the cleanup requests, newest first.
    pub async fn finish(self) {
        let requests = std::mem::take(
            &mut *self
                .cleanup
                .lock()
                .expect("the cleanup list is not poisoned"),
        );
        for (method, path, options) in requests.into_iter().rev() {
            self.cashier
                .request::<miniserde::json::Value>(method, &path, &options)
                .await
                .unwrap_or_else(|error| panic!("cleanup {path} must succeed: {error}"));
        }
    }
}
