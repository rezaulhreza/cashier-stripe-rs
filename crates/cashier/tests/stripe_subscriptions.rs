//! Subscription tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root (two directories above `crates/cashier`), then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_subscriptions -- --ignored
//! ```
//!
//! The tests refuse to run with a live mode key. Each test creates its own
//! product and prices, and deletes its Stripe customer when it passes, which
//! also cancels the customer's subscriptions. The tests run one at a time to
//! stay below the rate limit of the Stripe test mode.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};

use cashier::prelude::*;
use cashier::store::{MemoryStore, Store as _};
use cashier::stripe_shared::{DeletedCustomer, SubscriptionStatus};
use cashier::{Error, IncompletePaymentKind, StripeMethod, opts};
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use tokio::sync::{Mutex, MutexGuard};

/// Serialises the tests, so their requests stay below the rate limit.
static LOCK: Mutex<()> = Mutex::const_new(());

/// A billable whose trial and tax rates the tests set.
#[derive(Default)]
struct Account {
    stripe_id: Option<String>,
    pm_type: Option<String>,
    pm_last_four: Option<String>,
    trial_ends_at: Option<DateTime<Utc>>,
    tax_rates: Vec<String>,
    price_tax_rates: HashMap<String, Vec<String>>,
}

impl Billable for Account {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(1)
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

/// One test: its `Cashier`, its store, the Stripe objects to retire at the
/// end, and the lock that keeps it alone.
struct Live {
    cashier: Arc<Cashier>,
    store: MemoryStore,
    cleanup: StdMutex<Vec<(StripeMethod, String, Options)>>,
    _turn: MutexGuard<'static, ()>,
}

impl Live {
    /// Waits for its turn, then creates a `Cashier` for the Stripe test mode
    /// account with a store that holds billable 1. Panics before any request
    /// when the key is not a test mode key.
    async fn start() -> Self {
        let turn = LOCK.lock().await;
        load_env_file();
        let config = CashierConfig::from_env().expect("STRIPE_SECRET must be set");
        assert!(
            config.secret().starts_with("sk_test_") || config.secret().starts_with("rk_test_"),
            "STRIPE_SECRET must be a test mode key that starts with sk_test_ or rk_test_"
        );
        let store = MemoryStore::default();
        store.insert_billable(1);
        Self {
            cashier: Arc::new(
                Cashier::new(config, store.clone()).expect("the Stripe client must build"),
            ),
            store,
            cleanup: StdMutex::new(Vec::new()),
            _turn: turn,
        }
    }

    /// Queues a request for [`Live::finish`], which retires a Stripe object
    /// the test created.
    fn clean_up(&self, method: StripeMethod, path: String, options: Options) {
        self.cleanup
            .lock()
            .expect("the cleanup list is not poisoned")
            .push((method, path, options));
    }

    async fn create(&self, path: &str, options: &Options) -> String {
        let created: Created = self
            .cashier
            .request(StripeMethod::Post, path, options)
            .await
            .unwrap_or_else(|error| panic!("{path} must be created: {error}"));
        created.id
    }

    /// A new product with one monthly USD price for each amount in cents.
    async fn prices(&self, amounts: &[i64]) -> (String, Vec<String>) {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let product = self
            .create(
                "/products",
                &opts!({ "name": format!("Subscription test product {suffix}") }),
            )
            .await;
        let mut prices = Vec::new();
        for amount in amounts {
            let price = self
                .create(
                    "/prices",
                    &opts!({
                        "product": product,
                        "currency": "usd",
                        "recurring": { "interval": "month" },
                        "billing_scheme": "per_unit",
                        "unit_amount": amount,
                        "nickname": format!("{amount} {suffix}"),
                    }),
                )
                .await;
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
    async fn tax_rate(&self) -> String {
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

    /// The stored subscription with this Stripe ID.
    async fn reload(&self, stripe_id: &str) -> Subscription {
        Subscription::from_record(
            self.store
                .find_subscription_by_stripe_id(stripe_id)
                .await
                .unwrap()
                .expect("the subscription must be stored"),
        )
    }

    /// Deletes the Stripe customer of the account.
    async fn finish(self, account: &Account) {
        let id = account
            .stripe_id()
            .expect("the account has a Stripe customer");
        self.cashier
            .request::<DeletedCustomer>(
                StripeMethod::Delete,
                &format!("/customers/{id}"),
                &Options::new(),
            )
            .await
            .expect("the test customer must be deleted");
        let requests = std::mem::take(
            &mut *self
                .cleanup
                .lock()
                .expect("the cleanup list is not poisoned"),
        );
        // Prices must be retired before their product.
        for (method, path, options) in requests {
            self.cashier
                .request::<cashier::miniserde::json::Value>(method, &path, &options)
                .await
                .unwrap_or_else(|error| panic!("{path} must be retired: {error}"));
        }
    }
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscriptions_can_be_created_cancelled_resumed_and_swapped() {
    let live = Live::start().await;
    let (product, prices) = live.prices(&[1000, 1000]).await;
    let (price, other) = (prices[0].as_str(), prices[1].as_str());
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", price)
            .with_metadata(BTreeMap::from([("order_id".to_owned(), "8".to_owned())]))
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        assert_eq!(account.subscriptions().await.unwrap().len(), 1);
        assert_eq!(account.pm_type.as_deref(), Some("visa"));
        assert_eq!(account.pm_last_four.as_deref(), Some("4242"));
        let stripe = subscription.as_stripe_subscription(&[]).await.unwrap();
        assert_eq!(
            stripe.metadata.get("order_id").map(String::as_str),
            Some("8")
        );
        assert!(account.subscribed("main").await.unwrap());
        assert!(
            account
                .subscribed_to_product(&[&product], "main")
                .await
                .unwrap()
        );
        assert!(account.subscribed_to_price(&[price], "main").await.unwrap());
        assert!(
            !account
                .subscribed_to_price(&[price], "something")
                .await
                .unwrap()
        );
        assert!(!account.subscribed_to_price(&[other], "main").await.unwrap());
        assert!(subscription.active());
        assert!(!subscription.canceled());
        assert!(!subscription.on_grace_period());
        assert!(subscription.recurring());
        assert!(!subscription.ended());

        subscription.cancel(Options::new()).await.unwrap();
        assert!(subscription.active());
        assert!(subscription.canceled());
        assert!(subscription.on_grace_period());
        assert!(!subscription.recurring());
        assert!(!subscription.ended());

        let grace_end = subscription.ends_at;
        subscription.ends_at = Some(Utc::now() - Duration::days(5));
        assert!(!subscription.active());
        assert!(subscription.canceled());
        assert!(!subscription.on_grace_period());
        assert!(!subscription.recurring());
        assert!(subscription.ended());
        subscription.ends_at = grace_end;

        subscription.resume().await.unwrap();
        assert!(subscription.active());
        assert!(!subscription.canceled());
        assert!(!subscription.on_grace_period());
        assert!(subscription.recurring());
        assert!(!subscription.ended());

        subscription.increment_quantity(1).await.unwrap();
        assert_eq!(subscription.quantity, Some(2));
        subscription.decrement_quantity(1).await.unwrap();
        assert_eq!(subscription.quantity, Some(1));

        subscription.swap_and_invoice(other).await.unwrap();
        assert_eq!(subscription.stripe_price.as_deref(), Some(other));
        assert_eq!(
            live.reload(&subscription.stripe_id)
                .await
                .stripe_price
                .as_deref(),
            Some(other)
        );
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn swapping_keeps_or_replaces_the_quantity() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 1000, 1000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .quantity(Some(5))
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        subscription.swap(prices[1].as_str()).await.unwrap();
        assert_eq!(subscription.quantity, Some(5));
        let stripe = subscription.as_stripe_subscription(&[]).await.unwrap();
        assert_eq!(stripe.items.data[0].quantity, Some(5));

        subscription
            .swap_with(
                [(prices[2].as_str(), opts!({ "quantity": 3 }))],
                Options::new(),
            )
            .await
            .unwrap();
        assert_eq!(subscription.quantity, Some(3));
        let stripe = subscription.as_stripe_subscription(&[]).await.unwrap();
        assert_eq!(stripe.items.data[0].quantity, Some(3));
        assert_eq!(subscription.items.len(), 1);
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn declined_card_during_subscribing_is_an_incomplete_payment() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();

    let result = Cashier::scope(
        live.cashier.clone(),
        account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_chargeCustomerFail")),
    )
    .await;

    match result {
        Err(Error::IncompletePayment { kind, payment }) => {
            assert_eq!(
                kind,
                IncompletePaymentKind::RequiresConfirmation,
                "{payment:?}"
            );
            assert!(payment.requires_confirmation());
        }
        other => panic!("expected an incomplete payment, got {other:?}"),
    }
    let subscription = Cashier::scope(live.cashier.clone(), account.subscription("main"))
        .await
        .unwrap()
        .expect("the subscription must be stored");
    assert!(subscription.incomplete());
    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn card_that_needs_an_extra_step_during_subscribing_is_an_incomplete_payment() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();

    let result = Cashier::scope(
        live.cashier.clone(),
        account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_threeDSecure2Required")),
    )
    .await;

    match result {
        Err(Error::IncompletePayment { kind, payment }) => {
            assert_eq!(kind, IncompletePaymentKind::PaymentActionRequired);
            assert!(payment.requires_action());
            assert!(payment.client_secret().is_some());
        }
        other => panic!("expected an incomplete payment, got {other:?}"),
    }
    Cashier::scope(live.cashier.clone(), async {
        let subscription = account.subscription("main").await.unwrap().unwrap();
        assert!(subscription.incomplete());
        let latest = subscription.latest_payment().await.unwrap().unwrap();
        assert!(latest.requires_action());
    })
    .await;
    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn declined_card_during_a_quantity_change_leaves_the_subscription_past_due() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .quantity(Some(5))
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        account
            .update_default_payment_method("pm_card_chargeCustomerFail")
            .await
            .unwrap();

        let result = subscription.increment_and_invoice(3).await;

        match result {
            Err(Error::IncompletePayment { kind, .. }) => {
                assert_eq!(kind, IncompletePaymentKind::RequiresConfirmation);
            }
            other => panic!("expected an incomplete payment, got {other:?}"),
        }
        assert_eq!(subscription.quantity, Some(8));
        let stored = live.reload(&subscription.stripe_id).await;
        assert_eq!(stored.quantity, Some(8));
        assert!(stored.past_due());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn card_that_needs_an_extra_step_during_a_swap_leaves_the_subscription_past_due() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 2000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        account
            .update_default_payment_method("pm_card_threeDSecure2Required")
            .await
            .unwrap();

        let result = subscription.swap_and_invoice(prices[1].as_str()).await;

        match result {
            Err(Error::IncompletePayment { kind, payment }) => {
                assert_eq!(kind, IncompletePaymentKind::PaymentActionRequired);
                assert!(payment.requires_action());
            }
            other => panic!("expected an incomplete payment, got {other:?}"),
        }
        let stored = live.reload(&subscription.stripe_id).await;
        assert_eq!(stored.stripe_price.as_deref(), Some(prices[1].as_str()));
        assert!(stored.past_due());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn downgrade_with_a_failing_card_keeps_the_subscription_active() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 2000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[1].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        account
            .update_default_payment_method("pm_card_chargeCustomerFail")
            .await
            .unwrap();

        subscription.swap(prices[0].as_str()).await.unwrap();

        assert_eq!(
            subscription.stripe_price.as_deref(),
            Some(prices[0].as_str())
        );
        assert!(subscription.active());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn error_if_payment_fails_rejects_the_swap() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 2000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        account
            .update_default_payment_method("pm_card_threeDSecure2Required")
            .await
            .unwrap();

        let result = subscription
            .error_if_payment_fails()
            .swap_and_invoice(prices[1].as_str())
            .await;

        assert!(matches!(result, Err(Error::Stripe(_))), "{result:?}");
        let stored = live.reload(&subscription.stripe_id).await;
        assert_eq!(stored.stripe_price.as_deref(), Some(prices[0].as_str()));
        assert!(stored.active());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn pending_if_payment_fails_keeps_the_change_pending() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 2000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        account
            .update_default_payment_method("pm_card_chargeCustomerFail")
            .await
            .unwrap();

        subscription
            .pending_if_payment_fails()
            .swap_and_invoice(prices[1].as_str())
            .await
            .unwrap();

        assert!(subscription.pending().await.unwrap());
        assert_eq!(
            subscription.stripe_price.as_deref(),
            Some(prices[0].as_str())
        );
        assert!(subscription.active());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscription_trials_survive_cancelling_and_resuming() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .trial_days(7)
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        let expected_day = (Utc::now() + Duration::days(7)).day();
        assert!(subscription.active());
        assert!(subscription.on_trial());
        assert!(!subscription.recurring());
        assert!(!subscription.ended());
        let trial_end = account.trial_ends_at_for("main").await.unwrap().unwrap();
        assert_eq!(trial_end.day(), expected_day);

        subscription.cancel(Options::new()).await.unwrap();
        assert!(subscription.active());
        assert!(subscription.on_grace_period());
        assert!(!subscription.recurring());
        assert_eq!(subscription.ends_at, Some(trial_end));

        subscription.resume().await.unwrap();
        assert!(subscription.active());
        assert!(!subscription.on_grace_period());
        assert!(subscription.on_trial());
        assert_eq!(
            subscription.trial_ends_at.map(|at| at.day()),
            Some(expected_day)
        );
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn explicit_trials_can_be_extended_and_ended() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();
    let tomorrow = (Utc::now() + Duration::days(1))
        .with_hour(3)
        .and_then(|at| at.with_minute(15))
        .and_then(|at| at.with_second(0))
        .and_then(|at| at.with_nanosecond(0))
        .unwrap();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .trial_until(tomorrow)
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        assert!(subscription.on_trial());
        assert_eq!(subscription.trial_ends_at, Some(tomorrow));

        let later = tomorrow + Duration::days(2);
        subscription.extend_trial(later).await.unwrap();
        assert_eq!(subscription.trial_ends_at, Some(later));
        let stripe = subscription.as_stripe_subscription(&[]).await.unwrap();
        assert_eq!(stripe.trial_end, Some(later.timestamp()));

        subscription.end_trial().await.unwrap();
        assert_eq!(subscription.trial_ends_at, None);
        assert!(!subscription.on_trial());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn generic_trial_needs_no_subscription() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let tomorrow = Utc::now() + Duration::days(1);
    let mut account = Account {
        trial_ends_at: Some(tomorrow),
        ..Account::default()
    };

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("default", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        assert!(account.on_generic_trial());
        assert!(account.on_trial("default").await.unwrap());
        assert!(!subscription.on_trial());
        assert_eq!(
            account.trial_ends_at_for("default").await.unwrap(),
            Some(tomorrow)
        );
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscriptions_can_have_several_prices() {
    let live = Live::start().await;
    let (product, prices) = live.prices(&[1000, 1000, 2000]).await;
    let (price, other, premium) = (prices[0].as_str(), prices[1].as_str(), prices[2].as_str());
    let tax_rate = live.tax_rate().await;
    let mut account = Account {
        price_tax_rates: HashMap::from([(other.to_owned(), vec![tax_rate.clone()])]),
        ..Account::default()
    };

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("main", [price, other])
            .price_with_quantity(premium, Some(5))
            .quantity_for(price, Some(10))
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        assert!(account.subscribed_to_price(&[price], "main").await.unwrap());
        assert!(account.on_product(&product).await.unwrap());
        assert!(account.on_price(price).await.unwrap());
        assert_eq!(subscription.items.len(), 3);
        assert!(subscription.has_multiple_prices());
        assert_eq!(
            subscription.find_item_or_fail(price).unwrap().quantity,
            Some(10)
        );
        assert_eq!(
            subscription.find_item_or_fail(premium).unwrap().quantity,
            Some(5)
        );
        let other_item = subscription.find_item_or_fail(other).unwrap();
        assert_eq!(other_item.quantity, Some(1));
        let stripe_item = other_item.as_stripe_subscription_item(&[]).await.unwrap();
        let rates = stripe_item.tax_rates.unwrap_or_default();
        assert_eq!(
            rates.first().map(|rate| rate.id.as_str()),
            Some(tax_rate.as_str())
        );
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn prices_can_be_added_changed_and_removed() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 1000, 2000]).await;
    let (price, other, premium) = (prices[0].as_str(), prices[1].as_str(), prices[2].as_str());
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", price)
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        subscription
            .add_price(other, Some(5), Options::new())
            .await
            .unwrap();
        assert!(account.on_price(price).await.unwrap());
        assert!(!account.on_price(premium).await.unwrap());
        assert_eq!(subscription.items.len(), 2);
        assert_eq!(
            subscription.find_item_or_fail(other).unwrap().quantity,
            Some(5)
        );
        assert!(subscription.has_multiple_prices());

        let wrong = subscription.update_quantity(5).await;
        assert!(matches!(wrong, Err(Error::PriceRequired)), "{wrong:?}");

        subscription.update_quantity_for(other, 7).await.unwrap();
        subscription.increment_quantity_for(other, 3).await.unwrap();
        subscription.decrement_quantity_for(other, 2).await.unwrap();
        assert_eq!(
            subscription.find_item_or_fail(other).unwrap().quantity,
            Some(8)
        );
        let mut item = subscription.find_item_or_fail(other).unwrap().clone();
        item.increment_quantity(&mut subscription, 3).await.unwrap();
        assert_eq!(item.quantity, Some(11));
        assert_eq!(
            subscription.find_item_or_fail(other).unwrap().quantity,
            Some(11)
        );

        subscription.remove_price(price).await.unwrap();
        assert_eq!(subscription.items.len(), 1);
        assert_eq!(subscription.stripe_price.as_deref(), Some(other));
        assert_eq!(subscription.quantity, Some(11));

        let last = subscription.remove_price(other).await;
        assert!(
            matches!(last, Err(Error::SubscriptionUpdateFailure { .. })),
            "{last:?}"
        );
        let stored = live.reload(&subscription.stripe_id).await;
        assert_eq!(stored.items.len(), 1);
        assert_eq!(stored.stripe_price.as_deref(), Some(other));
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn several_prices_can_be_swapped_and_resumed() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 1000, 2000]).await;
    let (price, other, premium) = (prices[0].as_str(), prices[1].as_str(), prices[2].as_str());
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", price)
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        subscription
            .swap_with(
                [(other, Options::new()), (premium, opts!({ "quantity": 3 }))],
                Options::new(),
            )
            .await
            .unwrap();
        let mut stored_prices: Vec<&str> = subscription
            .items
            .iter()
            .map(|item| item.stripe_price.as_str())
            .collect();
        stored_prices.sort_unstable();
        let mut expected = vec![other, premium];
        expected.sort_unstable();
        assert_eq!(stored_prices, expected);
        assert_eq!(
            subscription.find_item_or_fail(premium).unwrap().quantity,
            Some(3)
        );

        subscription.cancel(Options::new()).await.unwrap();
        assert!(subscription.on_grace_period());
        subscription.resume().await.unwrap();
        assert!(subscription.active());
        assert!(!subscription.on_grace_period());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn an_item_can_swap_its_price() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 1000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        let mut item = subscription.items[0].clone();

        item.swap(
            &mut subscription,
            prices[1].as_str(),
            opts!({ "quantity": 3 }),
        )
        .await
        .unwrap();

        assert_eq!(item.stripe_price, prices[1]);
        assert_eq!(item.quantity, Some(3));
        assert_eq!(
            subscription.stripe_price.as_deref(),
            Some(prices[1].as_str())
        );
        assert_eq!(subscription.items.len(), 1);
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscriptions_can_be_cancelled_at_a_time_or_at_once() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();

    Cashier::scope(live.cashier.clone(), async {
        let mut later = account
            .new_subscription("later", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        let ends_at = Utc::now() + Duration::days(90);
        later
            .cancel_at(
                ends_at,
                opts!({ "cancellation_details": { "feedback": "switched_service" } }),
            )
            .await
            .unwrap();
        assert!(later.active());
        assert_eq!(
            later.ends_at.map(|at| at.timestamp()),
            Some(ends_at.timestamp())
        );
        let stripe = later.as_stripe_subscription(&[]).await.unwrap();
        assert_eq!(stripe.cancel_at, Some(ends_at.timestamp()));

        let mut now = account
            .new_subscription("now", prices[0].as_str())
            .add()
            .await
            .unwrap();
        now.cancel_now(opts!({
            "cancellation_details": { "comment": "No longer needed.", "feedback": "unused" },
        }))
        .await
        .unwrap();
        assert!(now.ended());
        let stripe = now.as_stripe_subscription(&[]).await.unwrap();
        assert_eq!(stripe.status, SubscriptionStatus::Canceled);
        let details = stripe.cancellation_details.unwrap();
        assert_eq!(details.comment.as_deref(), Some("No longer needed."));
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn tax_rates_coupons_and_options_reach_the_new_subscription() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let tax_rate = live.tax_rate().await;
    let coupon = live
        .create(
            "/coupons",
            &opts!({ "duration": "repeating", "amount_off": 500, "duration_in_months": 3, "currency": "usd" }),
        )
        .await;
    live.clean_up(
        StripeMethod::Delete,
        format!("/coupons/{coupon}"),
        Options::new(),
    );
    let mut account = Account {
        tax_rates: vec![tax_rate.clone()],
        ..Account::default()
    };
    let backdate = (Utc::now() - Duration::days(30)).timestamp();

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("main", prices[0].as_str())
            .with_coupon(coupon.as_str())
            .create_with(
                Some("pm_card_visa"),
                Options::new(),
                opts!({ "backdate_start_date": backdate }),
            )
            .await
            .unwrap();

        assert!(subscription.active());
        let stripe = subscription.as_stripe_subscription(&[]).await.unwrap();
        let rates = stripe.default_tax_rates.unwrap_or_default();
        assert_eq!(
            rates.first().map(|rate| rate.id.as_str()),
            Some(tax_rate.as_str())
        );
        assert_eq!(stripe.start_date, backdate);
        assert_eq!(stripe.discounts.len(), 1);
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn invoiced_subscription_without_proration_can_be_swapped() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 1000]).await;
    let mut account = Account::default();
    let anchor = (Utc::now() + Duration::days(5)).timestamp();

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .no_prorate()
            .create_and_send_invoice(
                Options::new(),
                opts!({
                    "backdate_start_date": (Utc::now() - Duration::days(360)).timestamp(),
                    "billing_cycle_anchor": anchor,
                }),
            )
            .await
            .unwrap();
        assert_eq!(
            subscription.stripe_price.as_deref(),
            Some(prices[0].as_str())
        );
        assert!(subscription.active());

        subscription.swap(prices[1].as_str()).await.unwrap();
        assert_eq!(
            subscription.stripe_price.as_deref(),
            Some(prices[1].as_str())
        );
        assert!(subscription.active());
    })
    .await;

    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn anchored_billing_cycle_and_period_dates() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();
    let anchor = Utc::now() + Duration::days(10);

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("main", prices[0].as_str())
            .anchor_billing_cycle_on(anchor)
            .create(Some("pm_card_visa"))
            .await
            .unwrap();

        assert!(subscription.active());
        let end = subscription.current_period_end().await.unwrap().unwrap();
        assert_eq!(end.timestamp(), anchor.timestamp());
        let start = subscription.current_period_start().await.unwrap().unwrap();
        assert!(start <= Utc::now());
        assert!(!subscription.uses_flexible_billing().await.unwrap());
    })
    .await;

    live.finish(&account).await;
}

// Webhooks with real Stripe objects.

const WEBHOOK_SECRET: &str = "whsec_live_test";

/// A page of a Stripe list, with the IDs of its objects.
#[derive(miniserde::Deserialize)]
struct Invoices {
    data: Vec<Created>,
}

/// The payments that `payment_action_required` reported.
#[derive(Clone, Default)]
struct PaymentLog(Arc<std::sync::Mutex<Vec<String>>>);

#[cashier::async_trait]
impl cashier::CashierEvents for PaymentLog {
    async fn payment_action_required(
        &self,
        _billable: &cashier::store::BillableRecord,
        payment: &cashier::Payment,
    ) {
        self.0.lock().unwrap().push(payment.id().to_owned());
    }
}

impl Live {
    /// A `Cashier` on the same account and store, with a webhook secret and
    /// `log` as its listener.
    fn webhook_cashier(&self, log: &PaymentLog) -> Arc<Cashier> {
        let config = CashierConfig::builder(self.cashier.config().secret())
            .webhook_secret(WEBHOOK_SECRET)
            .events(log.clone())
            .build();
        Arc::new(Cashier::new(config, self.store.clone()).unwrap())
    }
}

/// Signs and sends an event, and checks that it was handled.
async fn send_webhook(cashier: Arc<Cashier>, type_: &str, object: serde_json::Value) {
    let body = serde_json::json!({ "id": "evt_test", "type": type_, "data": { "object": object } })
        .to_string();
    let header =
        cashier::testing::sign_webhook(body.as_bytes(), WEBHOOK_SECRET, Utc::now().timestamp());
    let response = Cashier::scope(
        cashier,
        cashier::webhook::handle(body.as_bytes(), Some(&header)),
    )
    .await;
    assert_eq!(response.status(), 200, "{:?}", response.error());
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn payment_action_required_webhook_reports_the_payment() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();
    let result = Cashier::scope(
        live.cashier.clone(),
        account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_threeDSecure2Required")),
    )
    .await;
    let Err(Error::IncompletePayment { payment, .. }) = result else {
        panic!("expected an incomplete payment, got {result:?}");
    };
    let customer = account.stripe_id.clone().unwrap();

    let invoices: Invoices = live
        .cashier
        .request(
            StripeMethod::Get,
            "/invoices",
            &opts!({ "customer": customer, "limit": 1 }),
        )
        .await
        .unwrap();
    let log = PaymentLog::default();
    send_webhook(
        live.webhook_cashier(&log),
        "invoice.payment_action_required",
        serde_json::json!({ "id": invoices.data[0].id, "customer": customer }),
    )
    .await;

    assert_eq!(*log.0.lock().unwrap(), [payment.id().to_owned()]);
    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn payment_succeeded_webhook_clears_the_on_session_checkout_flag() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();
    let subscription = Cashier::scope(
        live.cashier.clone(),
        account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa")),
    )
    .await
    .unwrap();
    let path = format!("/subscriptions/{}", subscription.stripe_id);
    let metadata =
        opts!({ "metadata": { "name": "main", "type": "main", "is_on_session_checkout": "true" } });
    let _: Created = live
        .cashier
        .request(StripeMethod::Post, &path, &metadata)
        .await
        .unwrap();

    send_webhook(
        live.webhook_cashier(&PaymentLog::default()),
        "invoice.payment_succeeded",
        serde_json::json!({
            "id": "in_test",
            "customer": account.stripe_id,
            "parent": {
                "type": "subscription_details",
                "subscription_details": {
                    "subscription": subscription.stripe_id,
                    "metadata": { "name": "main", "type": "main", "is_on_session_checkout": "true" },
                },
            },
        }),
    )
    .await;

    let stripe = Cashier::scope(
        live.cashier.clone(),
        subscription.as_stripe_subscription(&[]),
    )
    .await
    .unwrap();
    assert_eq!(
        stripe.metadata.get("type").map(String::as_str),
        Some("main")
    );
    assert_eq!(
        stripe.metadata.get("name").map(String::as_str),
        Some("main")
    );
    assert!(!stripe.metadata.contains_key("is_on_session_checkout"));
    live.finish(&account).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscription_webhooks_cancel_and_remove_real_subscriptions() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000]).await;
    let mut account = Account::default();
    let subscription = Cashier::scope(
        live.cashier.clone(),
        account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa")),
    )
    .await
    .unwrap();
    let customer = account.stripe_id.clone().unwrap();
    assert!(!subscription.canceled());
    let webhooks = live.webhook_cashier(&PaymentLog::default());

    send_webhook(
        webhooks.clone(),
        "customer.subscription.deleted",
        serde_json::json!({ "id": subscription.stripe_id, "customer": customer }),
    )
    .await;
    assert!(live.reload(&subscription.stripe_id).await.canceled());

    send_webhook(
        webhooks,
        "customer.subscription.updated",
        serde_json::json!({
            "id": subscription.stripe_id,
            "customer": customer,
            "status": "incomplete_expired",
        }),
    )
    .await;
    let stored = live
        .store
        .find_subscription_by_stripe_id(&subscription.stripe_id)
        .await
        .unwrap();
    assert!(stored.is_none());
    live.finish(&account).await;
}
