//! Invoice, tax and customer balance tests against the Stripe API in test
//! mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_invoices -- --ignored --test-threads=1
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

/// Creates the Stripe customer of `account` with a default Visa card.
async fn paying_customer(live: &Live, account: &mut Account) {
    account
        .create_as_stripe_customer(Options::new())
        .await
        .unwrap();
    live.delete_customer_of(account);
    account
        .update_default_payment_method("pm_card_visa")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn invoicing_needs_a_stripe_customer() {
    let live = Live::start().await;
    let account = Account::new(1);

    let result = Cashier::scope(live.cashier.clone(), account.invoice(Options::new())).await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn draft_invoices_are_created_tabbed_and_deleted() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let mut invoice = account.create_invoice(Options::new()).await.unwrap();
        assert_eq!(invoice.raw_total(), 0);
        assert!(invoice.is_draft());

        invoice
            .tab("Conference ticket", 49900, Options::new())
            .await
            .unwrap();
        assert_eq!(invoice.raw_total(), 49900);
        assert_eq!(invoice.total(), "$499.00");

        invoice.delete(Options::new()).await.unwrap();
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_is_invoiced_and_the_invoice_is_found_and_listed() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        paying_customer(&live, &mut account).await;

        let invoice = account
            .invoice_for("Conference ticket", 49900, Options::new(), Options::new())
            .await
            .unwrap();
        assert!(invoice.is_paid());
        assert_eq!(invoice.raw_total(), 49900);
        assert_eq!(invoice.raw_amount_paid(), 49900);
        let id = invoice.id().unwrap().to_owned();

        let found = account.find_invoice(&id).await.unwrap().unwrap();
        assert_eq!(found.raw_total(), 49900);
        assert!(
            account
                .find_invoice("in_does_not_exist")
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            account.find_invoice_or_fail("in_does_not_exist").await,
            Err(Error::NotFound { .. })
        ));

        let invoices = account.invoices(Options::new()).await.unwrap();
        assert_eq!(invoices.len(), 1);
        assert_eq!(invoices[0].total(), "$499.00");

        let items = found.invoice_items().await.unwrap();
        assert_eq!(
            items[0]
                .as_stripe_invoice_line_item()
                .description
                .as_deref(),
            Some("Conference ticket")
        );
        assert!(found.subscriptions().await.unwrap().is_empty());
        assert!(!found.has_tax().await.unwrap());
        assert_eq!(found.payments().await.unwrap().len(), 1);
        assert_eq!(
            account
                .invoice_payments_for_invoice(&id)
                .await
                .unwrap()
                .len(),
            1
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_is_invoiced_for_a_price() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[499], false).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        paying_customer(&live, &mut account).await;

        let invoice = account
            .invoice_price(&prices[0], 2, Options::new(), Options::new())
            .await
            .unwrap();

        assert_eq!(invoice.raw_total(), 998);
        let lines = invoice.invoice_line_items(Options::new()).await.unwrap();
        assert_eq!(lines[0].price_id(), Some(prices[0].as_str()));
        assert_eq!(
            lines[0].price().map(|price| price.id.as_str()),
            Some(prices[0].as_str())
        );
        assert_eq!(lines[0].unit_amount(), Some(499));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_is_invoiced_with_inline_price_data() {
    let live = Live::start().await;
    let (product, _) = live.prices(&[], false).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        paying_customer(&live, &mut account).await;

        let invoice = account
            .invoice_for(
                "T-shirt",
                599,
                opts!({ "price_data": { "product": product, "tax_behavior": "exclusive" } }),
                Options::new(),
            )
            .await
            .unwrap();

        assert_eq!(invoice.raw_total(), 599);
        let lines = invoice.invoice_line_items(Options::new()).await.unwrap();
        assert_eq!(lines[0].tax_behavior(), Some("exclusive"));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_is_invoiced_with_a_quantity() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        paying_customer(&live, &mut account).await;

        let invoice = account
            .invoice_for("Seat", 1000, opts!({ "quantity": 5 }), Options::new())
            .await
            .unwrap();
        assert_eq!(invoice.raw_total(), 5000);

        let item = account
            .tab(
                "Seat",
                None,
                opts!({ "unit_amount_decimal": 1000, "quantity": 2 }),
            )
            .await
            .unwrap();
        assert_eq!(item.quantity, 2);
        assert_eq!(
            item.pricing
                .as_ref()
                .and_then(|pricing| pricing.unit_amount_decimal.as_deref()),
            Some("1000")
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn invoice_of_another_customer_is_not_owned() {
    let live = Live::start().await;
    let mut account = Account::new(1);
    let mut other = Account::new(2);

    Cashier::scope(live.cashier.clone(), async {
        paying_customer(&live, &mut account).await;
        other
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&other);
        let invoice = account
            .invoice_for("Conference ticket", 49900, Options::new(), Options::new())
            .await
            .unwrap();
        let id = invoice.id().unwrap();

        assert!(matches!(
            other.find_invoice(id).await,
            Err(Error::NotOwned { .. })
        ));
        assert!(matches!(
            other.find_invoice_or_fail(id).await,
            Err(Error::NotOwned { .. })
        ));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn upcoming_invoice_is_none_without_anything_to_preview() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        assert!(
            account
                .upcoming_invoice(Options::new())
                .await
                .unwrap()
                .is_none()
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn subscription_invoices_are_read_previewed_and_listed() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000, 2000], true).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let latest = subscription.latest_invoice(&[]).await.unwrap().unwrap();
        assert!(latest.is_paid());
        assert_eq!(latest.raw_total(), 1000);
        assert_eq!(
            latest.subscription_id(),
            Some(subscription.stripe_id.as_str())
        );

        let mut upcoming = subscription
            .upcoming_invoice(Options::new())
            .await
            .unwrap()
            .unwrap();
        assert!(upcoming.is_upcoming());
        assert!(matches!(
            upcoming.pay(Options::new()).await,
            Err(Error::InvalidId {
                kind: "invoice",
                ..
            })
        ));
        upcoming.refresh(&["discounts"]).await.unwrap();
        assert_eq!(upcoming.raw_total(), 1000);
        let billable_upcoming = account
            .upcoming_invoice(Options::new())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(billable_upcoming.raw_total(), 1000);
        assert!(
            !upcoming
                .invoice_line_items(Options::new())
                .await
                .unwrap()
                .is_empty()
        );

        let preview = subscription
            .preview_invoice(prices[1].as_str(), Options::new())
            .await
            .unwrap()
            .unwrap();
        assert!(preview.raw_total() > 1000);

        assert_eq!(
            subscription.invoices(Options::new()).await.unwrap().len(),
            1
        );
        assert_eq!(
            subscription
                .invoices_including_pending(Options::new())
                .await
                .unwrap()
                .len(),
            1
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn tax_rates_of_invoice_items_appear_as_taxes() {
    let live = Live::start().await;
    let rate = live.tax_rate().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        paying_customer(&live, &mut account).await;

        let invoice = account
            .invoice_for(
                "Consulting",
                1000,
                opts!({ "tax_rates": [rate] }),
                Options::new(),
            )
            .await
            .unwrap();

        assert_eq!(invoice.raw_total(), 1210);
        assert_eq!(invoice.tax(), "$2.10");
        assert!(invoice.has_tax().await.unwrap());
        let taxes = invoice.taxes().await.unwrap();
        assert_eq!(taxes.len(), 1);
        assert_eq!(taxes[0].raw_amount(), 210);
        assert!(!taxes[0].is_inclusive());
        assert!((taxes[0].tax_rate().unwrap().percentage - 21.0).abs() < f64::EPSILON);
        let lines = invoice.invoice_line_items(Options::new()).await.unwrap();
        assert!((lines[0].exclusive_tax_percentage() - 21.0).abs() < f64::EPSILON);
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn balance_is_credited_debited_and_listed() {
    let live = Live::start().await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        assert_eq!(account.raw_balance().await.unwrap(), 0);
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let credit = account
            .credit_balance(500, Some("Goodwill"), Options::new())
            .await
            .unwrap();
        assert_eq!(credit.raw_amount(), -500);
        assert_eq!(account.balance().await.unwrap(), "-$5.00");

        account
            .debit_balance(200, None, Options::new())
            .await
            .unwrap();
        assert_eq!(account.raw_balance().await.unwrap(), -300);

        let transactions = account
            .balance_transactions(10, Options::new())
            .await
            .unwrap();
        assert_eq!(transactions.len(), 2);
        assert_eq!(transactions[0].raw_ending_balance(), -300);
        assert_eq!(transactions[0].balance_type(), "adjustment");
        assert!(transactions[0].invoice().await.unwrap().is_none());
    })
    .await;

    live.finish().await;
}
