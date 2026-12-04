//! Payment page tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_payment_page -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::payment_page::{self, PaymentPage, PaymentPageRequest};
use cashier::prelude::*;
use cashier::{Error, opts};
use live::{Account, Live};

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn page_shows_a_payment_that_needs_confirmation() {
    let live = Live::start_with(|config| config.key("pk_test_page")).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(
                opts!({ "name": "Ada Lovelace", "email": "ada@example.com" }),
            )
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let payment = match account
            .charge(
                1000,
                "pm_card_threeDSecure2Required",
                opts!({ "return_url": "https://example.com/return" }),
            )
            .await
        {
            Err(Error::IncompletePayment { payment, .. }) => payment,
            other => panic!("expected an incomplete payment, got {other:?}"),
        };
        let request = PaymentPageRequest::new("example.com").query("redirect=%2Fbilling");

        let page = PaymentPage::load(payment.id(), &request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.amount, "$10.00");
        assert_eq!(page.payment_intent.status, "requires_action");
        assert_eq!(
            page.payment_intent.client_secret.as_deref(),
            payment.client_secret()
        );
        assert!(page.payment_intent.payment_method.is_some());
        assert_eq!(page.payment_method.as_deref(), Some("card"));
        assert_eq!(page.customer_name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(page.customer_email.as_deref(), Some("ada@example.com"));

        let response = payment_page::show(payment.id(), &request).await;
        assert_eq!(response.status(), 200, "{:?}", response.error());
        assert!(response.body().contains("Your $10.00 payment"));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn page_for_an_unknown_payment_is_not_found() {
    let live = Live::start_with(|config| config.key("pk_test_page")).await;

    let response = Cashier::scope(
        live.cashier.clone(),
        payment_page::show("pi_doesnotexist", &PaymentPageRequest::new("example.com")),
    )
    .await;
    assert_eq!(response.status(), 404, "{:?}", response.error());

    live.finish().await;
}
