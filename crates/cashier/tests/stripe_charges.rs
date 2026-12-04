//! Charge tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_charges -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::prelude::*;
use cashier::{Error, opts};
use live::{Account, Live};

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_can_be_charged() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let payment = account
            .charge(
                1000,
                "pm_card_visa",
                opts!({ "return_url": "https://example.com/return" }),
            )
            .await
            .unwrap();

        assert!(payment.is_succeeded());
        assert_eq!(payment.raw_amount(), 1000);
        assert_eq!(payment.amount(), "$10.00");
        let customer = payment
            .as_stripe_payment_intent()
            .customer
            .as_ref()
            .unwrap();
        assert_eq!(Some(customer.id().as_str()), account.stripe_id.as_deref());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn non_stripe_customer_can_be_charged() {
    let live = Live::start().await;
    let account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let payment = account
            .charge(
                1000,
                "pm_card_visa",
                opts!({ "return_url": "https://example.com/return" }),
            )
            .await
            .unwrap();

        assert_eq!(payment.raw_amount(), 1000);
        assert!(payment.as_stripe_payment_intent().customer.is_none());
        assert!(payment.customer().await.unwrap().is_none());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_can_pay_and_the_payment_is_found() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let mut payment = account.pay(1000, Options::new()).await.unwrap();

        assert!(payment.requires_payment_method());
        assert!(
            payment
                .as_stripe_payment_intent()
                .automatic_payment_methods
                .as_ref()
                .unwrap()
                .enabled
        );
        let found = account.find_payment(payment.id()).await.unwrap().unwrap();
        assert_eq!(found.id(), payment.id());
        assert!(
            account
                .find_payment("pi_does_not_exist")
                .await
                .unwrap()
                .is_none()
        );
        let record = payment.customer().await.unwrap().unwrap();
        assert_eq!(record.id, BillableId::Int(1));

        payment.cancel(Options::new()).await.unwrap();
        assert!(payment.is_canceled());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn payment_is_limited_to_the_listed_types() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account.create_as_stripe_customer(Options::new()).await.unwrap();
        live.delete_customer_of(&account);

        let mut payment = account
            .pay_with(
                1000,
                &["card"],
                opts!({ "automatic_payment_methods": { "enabled": true }, "payment_method_types": ["card"] }),
            )
            .await
            .unwrap();

        assert!(payment.requires_payment_method());
        assert_eq!(payment.as_stripe_payment_intent().payment_method_types, ["card"]);
        payment
            .confirm(opts!({ "payment_method": "pm_card_visa" }))
            .await
            .unwrap();
        assert!(payment.is_succeeded());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn manual_payment_is_captured_later() {
    let live = Live::start().await;
    let account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let mut payment = account
            .pay(
                1000,
                opts!({
                    "capture_method": "manual",
                    "payment_method": "pm_card_visa",
                    "confirm": true,
                    "return_url": "https://example.com/return",
                }),
            )
            .await
            .unwrap();
        assert!(payment.requires_capture());

        payment
            .capture(opts!({ "amount_to_capture": 800 }))
            .await
            .unwrap();

        assert!(payment.is_succeeded());
        assert_eq!(payment.as_stripe_payment_intent().amount_received, 800);
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn charging_may_require_an_extra_step() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let result = account
            .charge(
                1000,
                "pm_card_threeDSecure2Required",
                opts!({ "return_url": "https://example.com/return" }),
            )
            .await;

        match result {
            Err(Error::IncompletePayment { payment, .. }) => {
                assert!(payment.requires_action());
                assert_eq!(payment.raw_amount(), 1000);
            }
            other => panic!("expected an incomplete payment, got {other:?}"),
        }
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn invoiced_payment_can_be_refunded() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);
        account
            .update_default_payment_method("pm_card_visa")
            .await
            .unwrap();

        let mut invoice = account
            .invoice_for("One-off setup", 1000, Options::new(), Options::new())
            .await
            .unwrap();
        invoice.refresh(&["payments"]).await.unwrap();
        let payments = invoice.payments().await.unwrap();
        let intent = payments
            .last()
            .unwrap()
            .payment_intent()
            .unwrap()
            .to_owned();

        let refund = account.refund(&intent, Options::new()).await.unwrap();

        assert_eq!(refund.amount, 1000);
        let for_intent = account
            .invoice_payments_for_payment_intent(&intent)
            .await
            .unwrap();
        assert_eq!(for_intent.len(), 1);
    })
    .await;

    live.finish().await;
}
