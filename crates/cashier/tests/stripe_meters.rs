//! Usage billing tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_meters -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::prelude::*;
use cashier::{Error, StripeMethod, opts};
use chrono::{Duration, Utc};
use live::{Account, Live};

/// A new meter and a monthly metered price on it: the meter ID, its event
/// name and the price ID.
async fn metered_price(live: &Live) -> (String, String, String) {
    let event_name = format!("api_requests_{}", Live::suffix());
    let meter = live
        .create(
            "/billing/meters",
            &opts!({
                "display_name": "API requests",
                "event_name": event_name,
                "default_aggregation": { "formula": "sum" },
            }),
        )
        .await;
    live.clean_up(
        StripeMethod::Post,
        format!("/billing/meters/{meter}/deactivate"),
        Options::new(),
    );
    let (product, _) = live.prices(&[], true).await;
    let price = live
        .create(
            "/prices",
            &opts!({
                "product": product,
                "currency": "usd",
                "unit_amount": 10,
                "recurring": { "interval": "month", "usage_type": "metered", "meter": meter },
            }),
        )
        .await;
    live.clean_up(
        StripeMethod::Post,
        format!("/prices/{price}"),
        opts!({ "active": false }),
    );
    (meter, event_name, price)
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn usage_is_reported_for_a_metered_price() {
    let live = Live::start().await;
    let (meter, event_name, price) = metered_price(&live).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", Vec::<String>::new())
            .metered_price(price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);
        assert_eq!(
            subscription.items[0].meter_id.as_deref(),
            Some(meter.as_str())
        );
        assert_eq!(
            subscription.items[0].meter_event_name.as_deref(),
            Some(event_name.as_str())
        );

        let first = subscription.report_usage(5, None).await.unwrap();
        let second = subscription
            .report_usage_for(&price, 10, Some(Utc::now() - Duration::minutes(5)))
            .await
            .unwrap();

        assert_eq!(first.event_name, event_name);
        assert_eq!(first.payload.get("value").map(String::as_str), Some("5"));
        assert_eq!(second.payload.get("value").map(String::as_str), Some("10"));
        assert_eq!(
            first.payload.get("stripe_customer_id").map(String::as_str),
            account.stripe_id.as_deref()
        );
        subscription.usage_records(Options::new()).await.unwrap();
        subscription
            .usage_records_for(&price, Options::new())
            .await
            .unwrap();
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn meter_is_found_for_an_item_stored_without_it() {
    let live = Live::start().await;
    let (meter, event_name, price) = metered_price(&live).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", Vec::<String>::new())
            .metered_price(price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);
        subscription.items[0].meter_id = None;
        subscription.items[0].meter_event_name = None;

        subscription.report_usage(1, None).await.unwrap();

        assert_eq!(
            subscription.items[0].meter_id.as_deref(),
            Some(meter.as_str())
        );
        assert_eq!(
            subscription.items[0].meter_event_name.as_deref(),
            Some(event_name.as_str())
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn reporting_usage_for_a_licensed_price_is_not_metered() {
    let live = Live::start().await;
    let (_, prices) = live.prices(&[1000], true).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let result = subscription.report_usage(1, None).await;

        assert!(matches!(result, Err(Error::NotMetered(ref price)) if *price == prices[0]));
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn reporting_usage_with_several_prices_needs_a_price() {
    let live = Live::start().await;
    let (_, _, price) = metered_price(&live).await;
    let (_, prices) = live.prices(&[1000], true).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let mut subscription = account
            .new_subscription("main", prices[0].as_str())
            .metered_price(price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);
        assert_eq!(subscription.items.len(), 2);

        assert!(matches!(
            subscription.report_usage(1, None).await,
            Err(Error::PriceRequired)
        ));
        subscription
            .report_usage_for(&price, 3, None)
            .await
            .unwrap();
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn meters_events_and_summaries_are_read_for_the_billable() {
    let live = Live::start().await;
    let (meter, event_name, _) = metered_price(&live).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let meters = account
            .meters(opts!({ "status": "active", "limit": 100 }))
            .await
            .unwrap();
        assert!(meters.iter().any(|found| found.id.as_str() == meter));

        let event = account
            .report_meter_event(&event_name, 7, opts!({ "identifier": Live::suffix() }))
            .await
            .unwrap();
        assert_eq!(event.payload.get("value").map(String::as_str), Some("7"));

        account
            .meter_event_summaries(&meter, Utc::now() - Duration::days(1), None, Options::new())
            .await
            .unwrap();
    })
    .await;

    live.finish().await;
}
