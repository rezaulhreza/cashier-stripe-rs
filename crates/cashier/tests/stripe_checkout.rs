//! Checkout tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_checkout -- --ignored --test-threads=1
//! ```
//!
//! Checkout sessions expire on their own after 24 hours, so the tests leave
//! them open.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::prelude::*;
use cashier::stripe_shared::{CheckoutSessionBillingAddressCollection, CheckoutSessionUiMode};
use cashier::{Checkout, CheckoutBuilder, StripeMethod, opts};
use live::{Account, Live};

const RETURN_URL: &str = "https://example.com";

async fn start() -> Live {
    Live::start_with(|config| config.checkout_return_url(RETURN_URL)).await
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn product_checkout_session_is_started() {
    let live = start().await;
    let (_, prices) = live.prices(&[1500, 1000], false).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let checkout = account
            .checkout(
                vec![(prices[0].as_str(), 1), (prices[1].as_str(), 2)],
                opts!({ "success_url": "https://example.com/done?session={CHECKOUT_SESSION_ID}" }),
                Options::new(),
            )
            .await
            .unwrap();
        live.delete_customer_of(&account);

        assert!(checkout.url().is_some());
        let session = checkout.as_stripe_checkout_session();
        assert_eq!(session.amount_total, Some(3500));
        assert_eq!(
            session.success_url.as_deref(),
            Some("https://example.com/done?session={CHECKOUT_SESSION_ID}")
        );
        assert_eq!(
            session.cancel_url.as_deref(),
            Some("https://example.com?checkout=cancelled")
        );
        assert_eq!(
            session
                .customer
                .as_ref()
                .map(|customer| customer.id().to_string()),
            account.stripe_id.clone()
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn product_checkout_session_takes_a_coupon() {
    let live = start().await;
    let (_, prices) = live.prices(&[1500], false).await;
    let coupon = live
        .create(
            "/coupons",
            &opts!({ "duration": "once", "amount_off": 500, "currency": "usd" }),
        )
        .await;
    live.clean_up(
        StripeMethod::Delete,
        format!("/coupons/{coupon}"),
        Options::new(),
    );
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let checkout = CheckoutBuilder::new()
            .with_coupon(coupon.as_str())
            .create_for(
                &mut account,
                prices[0].as_str(),
                Options::new(),
                Options::new(),
            )
            .await
            .unwrap();
        live.delete_customer_of(&account);

        assert_eq!(
            checkout.as_stripe_checkout_session().amount_total,
            Some(1000)
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn one_off_charge_checkout_session_is_started() {
    let live = start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let checkout = account
            .checkout_charge(
                1200,
                "T-shirt",
                2,
                Options::new(),
                Options::new(),
                Options::new(),
            )
            .await
            .unwrap();
        live.delete_customer_of(&account);

        assert!(checkout.url().is_some());
        assert_eq!(
            checkout.as_stripe_checkout_session().amount_total,
            Some(2400)
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscription_checkout_session_is_started() {
    let live = start().await;
    let (_, prices) = live.prices(&[1500], true).await;
    let rate = live.tax_rate().await;
    let coupon = live
        .create(
            "/coupons",
            &opts!({ "duration": "forever", "amount_off": 500, "currency": "usd" }),
        )
        .await;
    live.clean_up(
        StripeMethod::Delete,
        format!("/coupons/{coupon}"),
        Options::new(),
    );
    let mut account = Account {
        tax_rates: vec![rate],
        ..Account::new(1)
    };

    Cashier::scope(live.cashier.clone(), async {
        let checkout = account
            .new_subscription("default", prices[0].as_str())
            .allow_promotion_codes()
            .checkout(Options::new(), Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);
        let session = checkout.as_stripe_checkout_session();
        assert_eq!(session.allow_promotion_codes, Some(true));
        assert_eq!(session.amount_total, Some(1815));

        // A one-day trial ends 48 hours away, which Stripe accepts; nothing
        // is charged today.
        let trial = account
            .new_subscription("default", prices[0].as_str())
            .trial_days(1)
            .checkout(Options::new(), Options::new())
            .await
            .unwrap();
        assert_eq!(trial.as_stripe_checkout_session().amount_total, Some(0));

        let discounted = account
            .new_subscription("default", prices[0].as_str())
            .with_coupon(coupon.as_str())
            .checkout(Options::new(), Options::new())
            .await
            .unwrap();
        let session = discounted.as_stripe_checkout_session();
        assert_ne!(session.allow_promotion_codes, Some(true));
        assert_eq!(session.amount_total, Some(1210));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn guest_checkout_session_is_started() {
    let live = start().await;
    let (_, prices) = live.prices(&[1500], false).await;

    Cashier::scope(live.cashier.clone(), async {
        let checkout = Checkout::guest()
            .create(prices[0].as_str(), Options::new())
            .await
            .unwrap();

        assert!(checkout.url().is_some());
        assert!(checkout.owner().is_none());
        assert!(checkout.as_stripe_checkout_session().customer.is_none());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn embedded_and_custom_checkout_sessions_have_a_client_secret() {
    let live = start().await;
    let (_, prices) = live.prices(&[1500], false).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let embedded = account
            .checkout(
                prices[0].as_str(),
                opts!({ "ui_mode": "embedded" }),
                Options::new(),
            )
            .await
            .unwrap();
        live.delete_customer_of(&account);
        assert!(embedded.client_secret().is_some());
        assert_eq!(
            embedded.as_stripe_checkout_session().ui_mode,
            Some(CheckoutSessionUiMode::EmbeddedPage)
        );
        assert_eq!(
            embedded.as_stripe_checkout_session().return_url.as_deref(),
            Some(RETURN_URL)
        );

        let no_redirect = account
            .checkout(
                prices[0].as_str(),
                opts!({ "ui_mode": "embedded", "redirect_on_completion": "never" }),
                Options::new(),
            )
            .await
            .unwrap();
        assert!(
            no_redirect
                .as_stripe_checkout_session()
                .return_url
                .is_none()
        );

        let custom = account
            .checkout(
                prices[0].as_str(),
                opts!({ "ui_mode": "custom" }),
                Options::new(),
            )
            .await
            .unwrap();
        assert!(custom.client_secret().is_some());
        assert_eq!(
            custom.as_stripe_checkout_session().ui_mode,
            Some(CheckoutSessionUiMode::Elements)
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn tax_id_collection_requires_the_billing_address() {
    let live = start().await;
    let (_, prices) = live.prices(&[1500], false).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let checkout = CheckoutBuilder::new()
            .collect_tax_ids()
            .create_for(
                &mut account,
                prices[0].as_str(),
                Options::new(),
                Options::new(),
            )
            .await
            .unwrap();
        live.delete_customer_of(&account);
        let session = checkout.as_stripe_checkout_session();
        assert!(session.tax_id_collection.as_ref().unwrap().enabled);
        assert_eq!(
            session.billing_address_collection,
            Some(CheckoutSessionBillingAddressCollection::Required)
        );

        let auto = CheckoutBuilder::new()
            .collect_tax_ids()
            .create_for(
                &mut account,
                prices[0].as_str(),
                opts!({ "billing_address_collection": "auto" }),
                Options::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            auto.as_stripe_checkout_session().billing_address_collection,
            Some(CheckoutSessionBillingAddressCollection::Auto)
        );
    })
    .await;

    live.finish().await;
}
