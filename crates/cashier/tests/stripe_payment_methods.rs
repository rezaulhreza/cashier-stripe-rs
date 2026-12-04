//! Payment method tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_payment_methods -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::prelude::*;
use cashier::{DefaultPaymentMethod, opts};
use live::{Account, Live};

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn setup_intents_are_created_and_found() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let guest_intent = account.create_setup_intent(Options::new()).await.unwrap();
        assert!(guest_intent.customer.is_none());

        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);
        let intent = account.create_setup_intent(Options::new()).await.unwrap();
        let found = account
            .find_setup_intent(intent.id.as_str(), Options::new())
            .await
            .unwrap();
        assert_eq!(found.id, intent.id);
        assert_eq!(
            found.customer.as_ref().map(|c| c.id().to_string()),
            account.stripe_id.clone()
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn payment_methods_are_added_listed_and_deleted() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let method = account.add_payment_method("pm_card_visa").await.unwrap();
        let card = method.as_stripe_payment_method().card.as_ref().unwrap();
        assert_eq!(card.brand, "visa");
        assert_eq!(card.last4, "4242");
        assert!(account.has_payment_method(None).await.unwrap());
        assert!(!account.has_default_payment_method());
        assert_eq!(
            account
                .payment_methods(None, Options::new())
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            account
                .find_payment_method(method.id())
                .await
                .unwrap()
                .is_some()
        );

        method.delete(&mut account).await.unwrap();
        assert!(
            account
                .payment_methods(None, Options::new())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(!account.has_payment_method(None).await.unwrap());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn default_payment_method_is_set_read_and_deleted() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let method = account
            .update_default_payment_method("pm_card_visa")
            .await
            .unwrap();
        assert!(account.has_default_payment_method());
        assert_eq!(account.pm_type.as_deref(), Some("visa"));
        let again = account
            .update_default_payment_method(method.id())
            .await
            .unwrap();
        assert_eq!(again.id(), method.id());

        match account.default_payment_method().await.unwrap() {
            Some(DefaultPaymentMethod::PaymentMethod(default)) => {
                assert_eq!(default.id(), method.id());
            }
            other => panic!("expected the payment method, got {other:?}"),
        }

        account.delete_payment_method(method.id()).await.unwrap();
        assert!(
            account
                .payment_methods(None, Options::new())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(account.default_payment_method().await.unwrap().is_none());
        assert_eq!(account.pm_type, None);
        assert_eq!(account.pm_last_four, None);
        assert!(!account.has_default_payment_method());
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn sepa_debit_default_stores_its_type_and_last_four() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);
        let sepa = live
            .create(
                "/payment_methods",
                &opts!({
                    "type": "sepa_debit",
                    "billing_details": { "name": "Ada Lovelace", "email": "ada@example.com" },
                    "sepa_debit": { "iban": "BE62510007547061" },
                }),
            )
            .await;

        let method = account.update_default_payment_method(&sepa).await.unwrap();

        assert_eq!(
            method.as_stripe_payment_method().type_.as_str(),
            "sepa_debit"
        );
        assert_eq!(account.pm_type.as_deref(), Some("sepa_debit"));
        assert_eq!(account.pm_last_four.as_deref(), Some("7061"));
        assert!(
            account
                .has_payment_method(Some("sepa_debit"))
                .await
                .unwrap()
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn default_payment_method_is_synced_from_stripe() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let customer = account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);
        let attached = live
            .create(
                "/payment_methods/pm_card_visa/attach",
                &opts!({ "customer": customer.id.as_str() }),
            )
            .await;
        account
            .update_stripe_customer(
                opts!({ "invoice_settings": { "default_payment_method": attached } }),
            )
            .await
            .unwrap();
        assert_eq!(account.pm_type, None);

        account
            .update_default_payment_method_from_stripe()
            .await
            .unwrap();

        assert_eq!(account.pm_type.as_deref(), Some("visa"));
        assert_eq!(account.pm_last_four.as_deref(), Some("4242"));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn every_payment_method_is_listed_and_deleted() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let customer = account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);
        for method in ["pm_card_visa", "pm_card_mastercard"] {
            live.create(
                &format!("/payment_methods/{method}/attach"),
                &opts!({ "customer": customer.id.as_str() }),
            )
            .await;
        }

        let methods = account.payment_methods(None, Options::new()).await.unwrap();
        assert_eq!(methods.len(), 2);
        let brand = |index: usize| {
            methods[index]
                .as_stripe_payment_method()
                .card
                .as_ref()
                .unwrap()
                .brand
                .clone()
        };
        assert_eq!(brand(0), "mastercard");
        assert_eq!(brand(1), "visa");

        account.delete_payment_methods(None).await.unwrap();
        assert!(
            account
                .payment_methods(None, Options::new())
                .await
                .unwrap()
                .is_empty()
        );
    })
    .await;

    live.finish().await;
}
