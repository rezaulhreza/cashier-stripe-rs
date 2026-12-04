//! Coupon, discount and promotion code tests against the Stripe API in test
//! mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_discounts -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::prelude::*;
use cashier::{StripeMethod, opts};
use live::{Account, Live};

/// What each test discounts with: a price, two coupons and a promotion code
/// for the second coupon.
struct Discounts {
    price: String,
    coupon: String,
    second_coupon: String,
    promotion_code: String,
    code: String,
}

async fn discounts(live: &Live) -> Discounts {
    let (_, prices) = live.prices(&[1000], true).await;
    let coupon = coupon(
        live,
        &opts!({ "duration": "repeating", "duration_in_months": 3, "percent_off": 25 }),
    )
    .await;
    let second_coupon = coupon_for(live, 50).await;
    let code = format!("NEWYEAR{}", &Live::suffix()[..10]).to_uppercase();
    let promotion_code = live
        .create(
            "/promotion_codes",
            &opts!({ "code": code, "promotion": { "type": "coupon", "coupon": second_coupon } }),
        )
        .await;
    live.clean_up(
        StripeMethod::Post,
        format!("/promotion_codes/{promotion_code}"),
        opts!({ "active": false }),
    );
    Discounts {
        price: prices[0].clone(),
        coupon,
        second_coupon,
        promotion_code,
        code,
    }
}

async fn coupon(live: &Live, options: &Options) -> String {
    let id = live.create("/coupons", options).await;
    live.clean_up(
        StripeMethod::Delete,
        format!("/coupons/{id}"),
        Options::new(),
    );
    id
}

async fn coupon_for(live: &Live, percent_off: u64) -> String {
    coupon(
        live,
        &opts!({ "duration": "forever", "percent_off": percent_off }),
    )
    .await
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn discounts_are_applied_to_the_primary_subscription() {
    let live = Live::start().await;
    let set = discounts(&live).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        account
            .new_subscription("main", set.price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);

        account.apply_coupon(&set.coupon).await.unwrap();
        let discount = account.discount().await.unwrap().unwrap();
        assert_eq!(discount.coupon().await.unwrap().id(), set.coupon);
        assert!(discount.promotion_code().await.unwrap().is_none());

        account
            .apply_promotion_code(&set.promotion_code)
            .await
            .unwrap();
        let discount = account.discount().await.unwrap().unwrap();
        assert_eq!(discount.coupon().await.unwrap().id(), set.second_coupon);
        let code = discount.promotion_code().await.unwrap().unwrap();
        assert_eq!(code.id(), set.promotion_code);
        assert_eq!(code.code(), set.code);
        assert_eq!(code.coupon().await.unwrap().id(), set.second_coupon);
        assert_eq!(account.discounts().await.unwrap().len(), 1);
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn discounts_are_applied_to_subscriptions_of_some_types_or_all() {
    let live = Live::start().await;
    let set = discounts(&live).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let main = account
            .new_subscription("main", set.price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);
        let premium = account
            .new_subscription("premium", set.price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        let coupon_of = |subscription: &Subscription| {
            let subscription = subscription.clone();
            async move {
                match subscription.discount().await.unwrap() {
                    Some(discount) => Some(discount.coupon().await.unwrap().id().to_owned()),
                    None => None,
                }
            }
        };

        account
            .apply_coupon_for(&set.coupon, &["premium"])
            .await
            .unwrap();
        assert_eq!(coupon_of(&main).await, None);
        assert_eq!(
            coupon_of(&premium).await.as_deref(),
            Some(set.coupon.as_str())
        );

        account
            .apply_promotion_code_for(&set.promotion_code, &["main", "premium"])
            .await
            .unwrap();
        assert_eq!(
            coupon_of(&main).await.as_deref(),
            Some(set.second_coupon.as_str())
        );
        assert_eq!(
            coupon_of(&premium).await.as_deref(),
            Some(set.second_coupon.as_str())
        );

        account
            .apply_coupon_to_all_subscriptions(&set.coupon)
            .await
            .unwrap();
        assert_eq!(coupon_of(&main).await.as_deref(), Some(set.coupon.as_str()));
        assert_eq!(
            coupon_of(&premium).await.as_deref(),
            Some(set.coupon.as_str())
        );

        account
            .apply_promotion_code_to_all_subscriptions(&set.promotion_code)
            .await
            .unwrap();
        assert_eq!(
            coupon_of(&main).await.as_deref(),
            Some(set.second_coupon.as_str())
        );
        assert_eq!(account.discounts().await.unwrap().len(), 2);
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn discounts_are_applied_to_a_subscription_directly() {
    let live = Live::start().await;
    let set = discounts(&live).await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("main", set.price.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);

        subscription.apply_coupon(&set.coupon).await.unwrap();
        let coupon = subscription
            .discount()
            .await
            .unwrap()
            .unwrap()
            .coupon()
            .await
            .unwrap();
        assert_eq!(coupon.id(), set.coupon);
        assert!((coupon.percent_off().unwrap() - 25.0).abs() < f64::EPSILON);
        assert_eq!(coupon.duration(), "repeating");

        subscription
            .apply_promotion_code(&set.promotion_code)
            .await
            .unwrap();
        let discount = subscription.discount().await.unwrap().unwrap();
        assert_eq!(discount.coupon().await.unwrap().id(), set.second_coupon);
        assert_eq!(
            discount.promotion_code().await.unwrap().unwrap().code(),
            set.code
        );
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn forever_amount_off_coupon_is_applied_by_the_builder() {
    let live = Live::start().await;
    let set = discounts(&live).await;
    let forever = coupon(
        &live,
        &opts!({ "duration": "forever", "amount_off": 500, "currency": "usd" }),
    )
    .await;
    let mut account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let subscription = account
            .new_subscription("main", set.price.as_str())
            .with_coupon(forever.as_str())
            .create(Some("pm_card_visa"))
            .await
            .unwrap();
        live.delete_customer_of(&account);

        let coupon = subscription
            .discount()
            .await
            .unwrap()
            .unwrap()
            .coupon()
            .await
            .unwrap();
        assert_eq!(coupon.id(), forever);
        assert!(coupon.is_forever_amount_off());
        assert_eq!(coupon.amount_off().as_deref(), Some("$5.00"));

        subscription.apply_coupon(&set.coupon).await.unwrap();
        subscription.apply_coupon(&forever).await.unwrap();
        account.apply_coupon(&set.coupon).await.unwrap();
        account.apply_coupon(&forever).await.unwrap();
        let coupon = account
            .discount()
            .await
            .unwrap()
            .unwrap()
            .coupon()
            .await
            .unwrap();
        assert_eq!(coupon.id(), forever);

        let invoice = subscription.latest_invoice(&[]).await.unwrap().unwrap();
        assert!(invoice.has_discount());
        let discounts = invoice.discounts().await.unwrap();
        assert_eq!(invoice.raw_discount_for(&discounts[0]), Some(500));
        assert_eq!(invoice.raw_total(), 500);
    })
    .await;

    live.finish().await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn promotion_codes_are_found_by_code() {
    let live = Live::start().await;
    let set = discounts(&live).await;
    let inactive_code = format!("OLD{}", &Live::suffix()[..10]).to_uppercase();
    live.create(
        "/promotion_codes",
        &opts!({ "active": false, "code": inactive_code, "promotion": { "type": "coupon", "coupon": set.coupon } }),
    )
    .await;
    let account = Account::new(1);

    Cashier::scope(live.cashier.clone(), async {
        let found = account
            .find_promotion_code(&set.code, Options::new())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.code(), set.code);
        assert!(
            account
                .find_active_promotion_code(&set.code, Options::new())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            account
                .find_promotion_code(&inactive_code, Options::new())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            account
                .find_active_promotion_code(&inactive_code, Options::new())
                .await
                .unwrap()
                .is_none()
        );
    })
    .await;

    live.finish().await;
}
