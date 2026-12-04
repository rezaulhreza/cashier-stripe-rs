//! Tests for Stripe Checkout: `Checkout`, `CheckoutBuilder`, the checkout
//! methods of `PerformsCharges` and `SubscriptionBuilder::checkout`. Each
//! test runs against a mock Stripe server and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::MemoryStore;
use cashier::{CashierConfig, Checkout, CheckoutBuilder, Error, opts};
use chrono::{Duration, Utc};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use serde_json::json;
use support::{User, customer_json};

/// A Checkout session with a URL, or with a client secret when `embedded`.
fn session_json(id: &str, mode: &str, embedded: bool) -> String {
    json!({
        "object": "checkout.session",
        "id": id,
        "automatic_tax": { "enabled": false },
        "created": 1_700_000_000,
        "custom_fields": [],
        "custom_text": {},
        "expires_at": 1_700_086_400,
        "livemode": false,
        "mode": mode,
        "payment_method_types": ["card"],
        "payment_status": "unpaid",
        "shipping_options": [],
        "url": if embedded { serde_json::Value::Null } else { format!("https://checkout.stripe.com/c/pay/{id}").into() },
        "client_secret": if embedded { format!("{id}_secret").into() } else { serde_json::Value::Null },
    })
    .to_string()
}

fn cashier_with(
    server: &MockServer,
    configure: impl FnOnce(cashier::CashierConfigBuilder) -> cashier::CashierConfigBuilder,
) -> Arc<Cashier> {
    let store = MemoryStore::default();
    store.insert_billable(1);
    let config =
        configure(CashierConfig::builder("sk_test_123").api_base(server.base_url())).build();
    Arc::new(Cashier::new(config, store).unwrap())
}

fn cashier(server: &MockServer) -> Arc<Cashier> {
    cashier_with(server, |config| config)
}

/// Mocks the fetch of the existing Stripe customer `cus_123`.
fn mock_customer(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(customer_json("cus_123"));
    });
}

#[tokio::test]
async fn guest_checkout_sends_the_items_in_payment_mode() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("mode", "payment")
            .form_urlencoded_tuple("line_items[0][price]", "price_1")
            .form_urlencoded_tuple("line_items[0][quantity]", "1")
            .form_urlencoded_tuple("line_items[1][price]", "price_2")
            .body_excludes("customer")
            .body_excludes("allow_promotion_codes")
            .body_excludes("success_url");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });

    let checkout = Cashier::scope(
        cashier(&server),
        Checkout::guest().create(["price_1", "price_2"], Options::new()),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(checkout.id(), "cs_1");
    assert_eq!(
        checkout.url(),
        Some("https://checkout.stripe.com/c/pay/cs_1")
    );
    assert!(checkout.owner().is_none());
}

#[tokio::test]
async fn billable_checkout_creates_the_stripe_customer_first() {
    let server = MockServer::start_async().await;
    let customer = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(customer_json("cus_new"));
    });
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("customer", "cus_new")
            .form_urlencoded_tuple("line_items[0][price]", "price_1")
            .form_urlencoded_tuple("line_items[0][quantity]", "3");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });
    let mut user = User::ada();

    let checkout = Cashier::scope(
        cashier(&server),
        user.checkout([("price_1", 3)], Options::new(), Options::new()),
    )
    .await
    .unwrap();

    customer.assert();
    create.assert();
    assert_eq!(user.stripe_id.as_deref(), Some("cus_new"));
    assert_eq!(checkout.owner(), Some(&BillableId::Int(1)));
}

#[tokio::test]
async fn full_line_items_get_a_default_quantity() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("line_items[0][price_data][product]", "prod_1")
            .form_urlencoded_tuple("line_items[0][quantity]", "1")
            .form_urlencoded_tuple("line_items[1][quantity]", "4");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });
    let items = vec![
        opts!({ "price_data": { "product": "prod_1", "currency": "usd", "unit_amount": 100 } }),
        opts!({ "price": "price_2", "quantity": 4 }),
    ];

    Cashier::scope(
        cashier(&server),
        User::with_stripe_id("cus_123").checkout(items, Options::new(), Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn builder_sends_discounts_and_the_promotion_code_field() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("discounts[0][coupon]", "co_1")
            .form_urlencoded_tuple("discounts[1][promotion_code]", "promo_1")
            .form_urlencoded_tuple("allow_promotion_codes", "true");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });
    let mut user = User::with_stripe_id("cus_123");

    Cashier::scope(
        cashier(&server),
        CheckoutBuilder::new()
            .with_coupon("co_1")
            .with_promotion_code("promo_1")
            .allow_promotion_codes()
            .create_for(&mut user, "price_1", Options::new(), Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn tax_id_collection_asks_for_the_billing_address_and_the_name() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("tax_id_collection[enabled]", "true")
            .form_urlencoded_tuple("billing_address_collection", "required")
            .form_urlencoded_tuple("customer_update[name]", "auto")
            .form_urlencoded_tuple("customer_update[address]", "auto");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });
    let mut user = User::with_stripe_id("cus_123");

    Cashier::scope(
        cashier(&server),
        CheckoutBuilder::new().collect_tax_ids().create_for(
            &mut user,
            "price_1",
            opts!({ "customer_update": { "address": "auto" } }),
            Options::new(),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn tax_id_collection_saves_the_collected_address() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("customer_update[address]", "auto")
            .form_urlencoded_tuple("customer_update[name]", "auto");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });
    let mut user = User::with_stripe_id("cus_123");

    Cashier::scope(
        cashier(&server),
        CheckoutBuilder::new().collect_tax_ids().create_for(
            &mut user,
            "price_1",
            Options::new(),
            Options::new(),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn billing_address_collection_of_the_options_is_kept() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("billing_address_collection", "auto");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });
    let mut user = User::with_stripe_id("cus_123");

    Cashier::scope(
        cashier(&server),
        CheckoutBuilder::new().collect_tax_ids().create_for(
            &mut user,
            "price_1",
            opts!({ "billing_address_collection": "auto" }),
            Options::new(),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn calculated_taxes_turn_on_automatic_tax_and_tax_ids() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("automatic_tax[enabled]", "true")
            .form_urlencoded_tuple("tax_id_collection[enabled]", "true")
            .body_excludes("billing_address_collection");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });

    Cashier::scope(
        cashier_with(&server, cashier::CashierConfigBuilder::calculate_taxes),
        Checkout::guest().create("price_1", Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn return_url_of_the_configuration_gives_the_success_and_cancel_urls() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple(
                "success_url",
                "https://example.com/billing?tab=1&checkout=success",
            )
            .form_urlencoded_tuple(
                "cancel_url",
                "https://example.com/billing?tab=1&checkout=cancelled",
            );
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });

    Cashier::scope(
        cashier_with(&server, |config| {
            config.checkout_return_url("https://example.com/billing?tab=1")
        }),
        Checkout::guest().create("price_1", Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn success_url_of_the_options_keeps_the_session_placeholder() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple(
                "success_url",
                "https://example.com/done?session={CHECKOUT_SESSION_ID}",
            )
            .form_urlencoded_tuple("cancel_url", "https://example.com?checkout=cancelled");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });

    Cashier::scope(
        cashier_with(&server, |config| {
            config.checkout_return_url("https://example.com")
        }),
        Checkout::guest().create(
            "price_1",
            opts!({ "success_url": "https://example.com/done?session={CHECKOUT_SESSION_ID}" }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn embedded_checkout_gets_a_return_url_and_the_current_ui_mode() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("ui_mode", "embedded_page")
            .form_urlencoded_tuple("return_url", "https://example.com")
            .body_excludes("success_url");
        then.status(200).body(session_json("cs_1", "payment", true));
    });

    let checkout = Cashier::scope(
        cashier_with(&server, |config| {
            config.checkout_return_url("https://example.com")
        }),
        Checkout::guest().create("price_1", opts!({ "ui_mode": "embedded" })),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(checkout.client_secret(), Some("cs_1_secret"));
}

#[tokio::test]
async fn embedded_checkout_without_redirect_sends_no_return_url() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("ui_mode", "elements")
            .form_urlencoded_tuple("redirect_on_completion", "never")
            .body_excludes("return_url");
        then.status(200).body(session_json("cs_1", "payment", true));
    });

    Cashier::scope(
        cashier_with(&server, |config| config.checkout_return_url("https://example.com")),
        Checkout::guest().create(
            "price_1",
            opts!({ "ui_mode": "custom", "redirect_on_completion": "never", "return_url": "https://x.test" }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn payment_checkout_that_creates_an_invoice_marks_it_on_session() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("invoice_creation[enabled]", "true")
            .form_urlencoded_tuple("invoice_creation[invoice_data][metadata][order]", "42")
            .form_urlencoded_tuple(
                "invoice_creation[invoice_data][metadata][is_on_session_checkout]",
                "true",
            );
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });

    Cashier::scope(
        cashier(&server),
        Checkout::guest().create(
            "price_1",
            opts!({ "invoice_creation": { "enabled": true, "invoice_data": { "metadata": { "order": "42" } } } }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn checkout_charge_sends_inline_price_data() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("line_items[0][price_data][currency]", "usd")
            .form_urlencoded_tuple("line_items[0][price_data][unit_amount_decimal]", "1200")
            .form_urlencoded_tuple("line_items[0][price_data][product_data][name]", "T-shirt")
            .form_urlencoded_tuple(
                "line_items[0][price_data][product_data][description]",
                "Cotton",
            )
            .form_urlencoded_tuple("line_items[0][quantity]", "2");
        then.status(200)
            .body(session_json("cs_1", "payment", false));
    });

    Cashier::scope(
        cashier(&server),
        User::with_stripe_id("cus_123").checkout_charge(
            1200,
            "T-shirt",
            2,
            Options::new(),
            Options::new(),
            opts!({ "description": "Cotton", "name": "replaced" }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

/// A billable for the subscription checkout.
#[derive(Billable)]
struct Member {
    id: i64,
    stripe_id: Option<String>,
}

#[tokio::test]
async fn subscription_checkout_sends_the_prices_metadata_and_on_session_flag() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("mode", "subscription")
            .form_urlencoded_tuple("line_items[0][price]", "price_monthly")
            .form_urlencoded_tuple("line_items[0][quantity]", "1")
            .form_urlencoded_tuple("subscription_data[billing_mode][type]", "classic")
            .form_urlencoded_tuple("subscription_data[metadata][type]", "default")
            .form_urlencoded_tuple("subscription_data[metadata][name]", "default")
            .form_urlencoded_tuple("subscription_data[metadata][plan]", "pro")
            .form_urlencoded_tuple("subscription_data[metadata][source]", "landing")
            .form_urlencoded_tuple(
                "subscription_data[metadata][is_on_session_checkout]",
                "true",
            )
            .form_urlencoded_tuple("discounts[0][coupon]", "co_1")
            .form_urlencoded_tuple("allow_promotion_codes", "true")
            .body_excludes("trial_end");
        then.status(200)
            .body(session_json("cs_1", "subscription", false));
    });
    let mut member = Member {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
    };
    let metadata = std::collections::BTreeMap::from([("plan".to_owned(), "pro".to_owned())]);

    Cashier::scope(
        cashier(&server),
        member
            .new_subscription("default", "price_monthly")
            .with_metadata(metadata)
            .with_coupon("co_1")
            .allow_promotion_codes()
            .checkout(
                opts!({ "subscription_data": { "metadata": { "source": "landing" } } }),
                Options::new(),
            ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn subscription_checkout_keeps_a_billing_mode_of_the_options() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("subscription_data[billing_mode][type]", "flexible");
        then.status(200)
            .body(session_json("cs_1", "subscription", false));
    });
    let mut member = Member {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
    };

    Cashier::scope(
        cashier(&server),
        member
            .new_subscription("default", "price_monthly")
            .checkout(
                opts!({ "subscription_data": { "billing_mode": { "type": "flexible" } } }),
                Options::new(),
            ),
    )
    .await
    .unwrap();

    create.assert();
}

/// The value of the form field `name` in a form-encoded body.
fn form_field(body: &[u8], name: &str) -> Option<String> {
    String::from_utf8_lossy(body).split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        let key = key.replace("%5B", "[").replace("%5D", "]");
        (key == name).then(|| value.to_owned())
    })
}

#[tokio::test]
async fn subscription_checkout_keeps_a_long_trial_and_extends_a_short_one() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let long_end = (Utc::now() + Duration::days(14)).timestamp();
    let long = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("subscription_data[metadata][type]", "long")
            .form_urlencoded_tuple("subscription_data[trial_end]", long_end.to_string());
        then.status(200)
            .body(session_json("cs_1", "subscription", false));
    });
    // The clamped end is 48 hours and 10 seconds after the request, so it
    // lies between these bounds unless the test takes more than a minute.
    let earliest = (Utc::now() + Duration::hours(48) + Duration::seconds(10)).timestamp();
    let short = server.mock(move |when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple("subscription_data[metadata][type]", "short")
            .is_true(move |request| {
                form_field(request.body().as_ref(), "subscription_data[trial_end]")
                    .and_then(|value| value.parse::<i64>().ok())
                    .is_some_and(|end| (earliest..earliest + 60).contains(&end))
            });
        then.status(200)
            .body(session_json("cs_2", "subscription", false));
    });
    let cashier = cashier(&server);
    let mut member = Member {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
    };

    Cashier::scope(
        cashier.clone(),
        member
            .new_subscription("long", "price_monthly")
            .trial_until(chrono::DateTime::from_timestamp(long_end, 0).unwrap())
            .checkout(Options::new(), Options::new()),
    )
    .await
    .unwrap();
    Cashier::scope(
        cashier,
        member
            .new_subscription("short", "price_monthly")
            .trial_days(1)
            .checkout(Options::new(), Options::new()),
    )
    .await
    .unwrap();

    long.assert();
    short.assert();
}

#[tokio::test]
async fn subscription_checkout_without_trial_sends_the_billing_cycle_anchor() {
    let server = MockServer::start_async().await;
    mock_customer(&server);
    let anchor = Utc::now() + Duration::days(5);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .form_urlencoded_tuple(
                "subscription_data[billing_cycle_anchor]",
                anchor.timestamp().to_string(),
            )
            .form_urlencoded_tuple("subscription_data[proration_behavior]", "none")
            .body_excludes("trial_end");
        then.status(200)
            .body(session_json("cs_1", "subscription", false));
    });
    let mut member = Member {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
    };

    Cashier::scope(
        cashier(&server),
        member
            .new_subscription("default", "price_monthly")
            .trial_days(3)
            .skip_trial()
            .anchor_billing_cycle_on(anchor)
            .no_prorate()
            .checkout(Options::new(), Options::new()),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn subscription_checkout_needs_a_price() {
    let server = MockServer::start_async().await;
    let mut member = Member {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
    };

    let result = Cashier::scope(
        cashier(&server),
        member
            .new_subscription("default", Vec::<String>::new())
            .checkout(Options::new(), Options::new()),
    )
    .await;

    assert!(matches!(result, Err(Error::NoPrices)));
}
