//! Tests for creating the Stripe webhook endpoint. Each test runs against a
//! mock Stripe server.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use cashier::store::MemoryStore;
use cashier::testing::fake_cashier;
use cashier::webhook::{DEFAULT_EVENTS, WebhookEndpointOptions, create_endpoint};
use cashier::{Cashier, Error};
use httpmock::{Method::POST, MockServer};
use serde_json::json;

fn endpoint_json(status: &str, secret: Option<&str>) -> serde_json::Value {
    json!({
        "object": "webhook_endpoint",
        "id": "we_123",
        "url": "https://example.com/stripe/webhook",
        "api_version": "2026-09-30.endive",
        "enabled_events": DEFAULT_EVENTS,
        "status": status,
        "secret": secret,
        "livemode": false,
        "created": 1_700_000_000,
        "metadata": {},
    })
}

#[tokio::test]
async fn endpoint_is_created_with_the_default_events_and_client_version() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            let mut when = when
                .method(POST)
                .path("/v1/webhook_endpoints")
                .form_urlencoded_tuple("url", "https://example.com/stripe/webhook")
                .form_urlencoded_tuple("api_version", "2026-09-30.endive");
            for (index, event) in DEFAULT_EVENTS.iter().enumerate() {
                when = when.form_urlencoded_tuple(format!("enabled_events[{index}]"), *event);
            }
            then.status(200)
                .json_body(endpoint_json("enabled", Some("whsec_123")));
        })
        .await;

    let endpoint = Cashier::scope(
        fake_cashier(&server.base_url(), MemoryStore::default()),
        create_endpoint(&WebhookEndpointOptions::new(
            "https://example.com/stripe/webhook",
        )),
    )
    .await
    .unwrap();

    create.assert_async().await;
    assert_eq!(endpoint.id, "we_123");
    assert_eq!(endpoint.secret.as_deref(), Some("whsec_123"));
    assert_eq!(endpoint.enabled_events, DEFAULT_EVENTS);
    assert!(!endpoint.disabled);
}

#[tokio::test]
async fn events_and_api_version_can_be_chosen() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/webhook_endpoints")
                .form_urlencoded_tuple("url", "https://example.com/hook")
                .form_urlencoded_tuple("enabled_events[0]", "invoice.paid")
                .form_urlencoded_tuple("api_version", "2025-01-27.acacia");
            then.status(200)
                .json_body(endpoint_json("enabled", Some("whsec_123")));
        })
        .await;

    let options = WebhookEndpointOptions::new("https://example.com/hook")
        .events(["invoice.paid"])
        .api_version("2025-01-27.acacia");
    Cashier::scope(
        fake_cashier(&server.base_url(), MemoryStore::default()),
        create_endpoint(&options),
    )
    .await
    .unwrap();

    create.assert_async().await;
}

#[tokio::test]
async fn disabled_endpoint_is_created_then_disabled() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/webhook_endpoints");
            then.status(200)
                .json_body(endpoint_json("enabled", Some("whsec_123")));
        })
        .await;
    let disable = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/webhook_endpoints/we_123")
                .body("disabled=true");
            then.status(200).json_body(endpoint_json("disabled", None));
        })
        .await;

    let endpoint = Cashier::scope(
        fake_cashier(&server.base_url(), MemoryStore::default()),
        create_endpoint(&WebhookEndpointOptions::new("https://example.com/hook").disabled()),
    )
    .await
    .unwrap();

    create.assert_async().await;
    disable.assert_async().await;
    assert!(endpoint.disabled);
    assert_eq!(endpoint.secret.as_deref(), Some("whsec_123"));
}

#[tokio::test]
async fn empty_event_list_is_refused_before_stripe_is_called() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/webhook_endpoints");
            then.status(200).json_body(endpoint_json("enabled", None));
        })
        .await;

    let result = Cashier::scope(
        fake_cashier(&server.base_url(), MemoryStore::default()),
        create_endpoint(
            &WebhookEndpointOptions::new("https://example.com/hook").events(Vec::<String>::new()),
        ),
    )
    .await;

    assert!(matches!(result, Err(Error::InvalidOptions(_))));
    create.assert_calls_async(0).await;
}
