//! Tests for the `Cashier` instance. Only `init_sets_the_global_once` touches
//! the process-wide global.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::{
    Cashier, CashierConfig, Error, RequestOptions, StripeMethod,
    money::FormatOptions,
    opts,
    store::{BillableId, MemoryStore, Store as _},
    testing::fake_cashier,
};
use httpmock::Method::{GET, POST};

#[tokio::test]
async fn scope_overrides_current() {
    let c = fake_cashier("http://127.0.0.1:1", MemoryStore::default());
    Cashier::scope(c.clone(), async {
        assert!(Arc::ptr_eq(&Cashier::current().unwrap(), &c));
    })
    .await;
}

#[tokio::test]
async fn scope_covers_tasks_awaited_inside_it() {
    let c = fake_cashier("http://127.0.0.1:1", MemoryStore::default());
    let seen = Cashier::scope(c.clone(), async {
        tokio::task::yield_now().await;
        Cashier::current().unwrap()
    })
    .await;
    assert!(Arc::ptr_eq(&seen, &c));
}

#[tokio::test]
async fn request_posts_form_and_decodes_customer() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .header("authorization", "Bearer sk_test_123")
            .body_includes("name=Ada");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let customer: stripe_shared::Customer = c
        .request(StripeMethod::Post, "/customers", &opts!({ "name": "Ada" }))
        .await
        .unwrap();
    assert_eq!(customer.id.as_str(), "cus_123");
    mock.assert();
}

#[tokio::test]
async fn request_encodes_nested_options_as_stripe_form_fields() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .body_includes("metadata[plan]=pro")
            .body_includes("preferred_locales[0]=en");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let options = opts!({ "metadata": { "plan": "pro" }, "preferred_locales": ["en"] });
    let _: stripe_shared::Customer = c
        .request(StripeMethod::Post, "/customers", &options)
        .await
        .unwrap();
    mock.assert();
}

#[tokio::test]
async fn request_sends_null_option_as_empty_value() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .body("name=");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let _: stripe_shared::Customer = c
        .request(
            StripeMethod::Post,
            "/customers/cus_123",
            &opts!({ "name": null }),
        )
        .await
        .unwrap();
    mock.assert();
}

#[tokio::test]
async fn empty_object_and_array_are_omitted() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST).path("/v1/customers").body("name=Ada");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let options = opts!({
        "name": "Ada",
        "metadata": {},
        "expand": [],
        "nested": { "inner": { "list": [] } },
    });
    let _: stripe_shared::Customer = c
        .request(StripeMethod::Post, "/customers", &options)
        .await
        .unwrap();
    mock.assert();
}

#[tokio::test]
async fn request_accepts_options_nested_five_levels_below_the_key() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .body("a[b][c][d][e][f]=deep");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let options = opts!({ "a": { "b": { "c": { "d": { "e": { "f": "deep" } } } } } });
    let _: stripe_shared::Customer = c
        .request(StripeMethod::Post, "/customers", &options)
        .await
        .unwrap();
    mock.assert();
}

#[tokio::test]
async fn request_rejects_options_nested_too_deep() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.any_request();
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let options = opts!({ "a": { "b": { "c": { "d": { "e": { "f": { "g": "deep" } } } } } } });
    let result: Result<stripe_shared::Customer, _> =
        c.request(StripeMethod::Post, "/customers", &options).await;
    assert!(matches!(result, Err(Error::InvalidOptions(_))));
    mock.assert_calls(0);
}

#[tokio::test]
async fn empty_options_send_no_body_or_query() {
    let server = httpmock::MockServer::start_async().await;
    let post = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .is_true(|req| req.body_ref().is_empty());
        then.status(200).body(support::customer_json("cus_123"));
    });
    let get = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_123")
            .is_true(|req| !req.uri_str().contains('?'));
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let _: stripe_shared::Customer = c
        .request(StripeMethod::Post, "/customers", &opts!({}))
        .await
        .unwrap();
    let _: stripe_shared::Customer = c
        .request(StripeMethod::Get, "/customers/cus_123", &opts!({}))
        .await
        .unwrap();
    post.assert();
    get.assert();
}

#[tokio::test]
async fn request_sends_get_options_as_query_string() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_123")
            .query_param("expand[0]", "tax");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let customer: stripe_shared::Customer = c
        .request(
            StripeMethod::Get,
            "/customers/cus_123",
            &opts!({ "expand": ["tax"] }),
        )
        .await
        .unwrap();
    assert_eq!(customer.id.as_str(), "cus_123");
    mock.assert();
}

#[tokio::test]
async fn request_with_sends_idempotency_key_and_connected_account() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .header("idempotency-key", "key_1")
            .header("stripe-account", "acct_9");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let mut request_options = RequestOptions::default();
    request_options.idempotency_key = Some("key_1".to_owned());
    request_options.stripe_account = Some("acct_9".to_owned());
    let _: stripe_shared::Customer = c
        .request_with(
            StripeMethod::Post,
            "/customers",
            &opts!({ "name": "Ada" }),
            &request_options,
        )
        .await
        .unwrap();
    mock.assert();
}

#[tokio::test]
async fn request_with_rejects_an_empty_idempotency_key_before_sending() {
    let server = httpmock::MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.any_request();
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let mut request_options = RequestOptions::default();
    request_options.idempotency_key = Some(String::new());
    let result: Result<stripe_shared::Customer, _> = c
        .request_with(
            StripeMethod::Post,
            "/customers",
            &opts!({}),
            &request_options,
        )
        .await;
    assert!(matches!(result, Err(Error::InvalidIdempotencyKey(_))));
    mock.assert_calls(0);
}

#[tokio::test]
async fn request_returns_the_stripe_error_for_an_api_failure() {
    let server = httpmock::MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(400).body(
            r#"{"error":{"type":"invalid_request_error","message":"Missing required param"}}"#,
        );
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let result: Result<stripe_shared::Customer, _> = c
        .request(StripeMethod::Post, "/customers", &opts!({}))
        .await;
    match result {
        Err(Error::Stripe(stripe::StripeError::Stripe(_, status))) => assert_eq!(status, 400),
        other => panic!("expected a Stripe API error, got {other:?}"),
    }
}

#[tokio::test]
async fn format_amount_uses_config_and_custom_formatter() {
    let config = CashierConfig::builder("sk").currency("gbp").build();
    let c = Cashier::new(config, MemoryStore::default()).unwrap();
    assert_eq!(
        c.format_amount(500, None, None, &FormatOptions::default()),
        "£5.00"
    );

    let config = CashierConfig::builder("sk")
        .format_currency_using(|a, cur, _| format!("{a} {cur}"))
        .build();
    let c = Cashier::new(config, MemoryStore::default()).unwrap();
    assert_eq!(
        c.format_amount(500, Some("usd"), None, &FormatOptions::default()),
        "500 usd"
    );
}

#[tokio::test]
async fn format_amount_passes_config_locale_to_the_custom_formatter() {
    let config = CashierConfig::builder("sk")
        .currency_locale("en_GB")
        .format_currency_using(|_, _, locale| locale.to_owned())
        .build();
    let c = Cashier::new(config, MemoryStore::default()).unwrap();
    assert_eq!(
        c.format_amount(1, None, None, &FormatOptions::default()),
        "en_GB"
    );
    assert_eq!(
        c.format_amount(1, None, Some("fr"), &FormatOptions::default()),
        "fr"
    );
}

#[tokio::test]
async fn format_amount_honours_min_fraction_digits() {
    let c = fake_cashier("http://127.0.0.1:1", MemoryStore::default());
    let mut options = FormatOptions::default();
    options.min_fraction_digits = Some(0);
    assert_eq!(c.format_amount(1000, None, None, &options), "$10");
}

#[tokio::test]
async fn find_billable_reads_through_the_store() {
    let store = MemoryStore::default();
    store.insert_billable(7);
    let c = fake_cashier("http://127.0.0.1:1", store.clone());
    assert!(c.find_billable("cus_123").await.unwrap().is_none());

    store
        .set_billable_stripe_id(&BillableId::Int(7), Some("cus_123"))
        .await
        .unwrap();
    let record = c.find_billable("cus_123").await.unwrap().unwrap();
    assert_eq!(record.id, BillableId::Int(7));
}

#[tokio::test]
async fn debug_output_hides_the_secret() {
    let config = CashierConfig::builder("sk_live_very_secret").build();
    let c = Cashier::new(config, MemoryStore::default()).unwrap();
    let debug = format!("{c:?}");
    assert!(debug.contains("Cashier"));
    assert!(!debug.contains("very_secret"));
}

#[tokio::test]
async fn new_rejects_a_malformed_api_base() {
    let config = CashierConfig::builder("sk").api_base("not a url").build();
    let result = Cashier::new(config, MemoryStore::default());
    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn init_sets_the_global_once_and_scope_still_wins() {
    // The only test in this binary that touches the global.
    Cashier::init(CashierConfig::builder("sk").build(), MemoryStore::default()).unwrap();
    let global = Cashier::current().unwrap();

    let other = fake_cashier("http://127.0.0.1:1", MemoryStore::default());
    Cashier::scope(other.clone(), async {
        assert!(Arc::ptr_eq(&Cashier::current().unwrap(), &other));
    })
    .await;
    assert!(Arc::ptr_eq(&Cashier::current().unwrap(), &global));

    let again = Cashier::init(CashierConfig::builder("sk").build(), MemoryStore::default());
    assert!(matches!(again, Err(Error::AlreadyInitialised)));
}

#[tokio::test]
async fn request_future_can_run_on_a_spawned_task() {
    let server = httpmock::MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(support::customer_json("cus_123"));
    });
    let c = fake_cashier(&server.base_url(), MemoryStore::default());
    let customer = tokio::spawn(async move {
        c.request::<stripe_shared::Customer>(StripeMethod::Post, "/customers", &opts!({}))
            .await
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(customer.id.as_str(), "cus_123");
}
