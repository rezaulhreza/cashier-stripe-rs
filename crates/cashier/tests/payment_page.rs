//! Tests for the payment confirmation page. Each test runs against a mock
//! Stripe server.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::sync::Arc;

use cashier::payment_page::{self, PaymentPage, PaymentPageRequest, RedirectError};
use cashier::store::MemoryStore;
use cashier::{Cashier, CashierConfig, Error};
use httpmock::{Method::GET, MockServer};
use serde_json::{Value, json};

fn cashier(server: &MockServer, key: Option<&str>) -> Arc<Cashier> {
    let mut config = CashierConfig::builder("sk_test_123").api_base(server.base_url());
    if let Some(key) = key {
        config = config.key(key);
    }
    Arc::new(Cashier::new(config.build(), MemoryStore::default()).unwrap())
}

/// A payment intent with an expanded customer and payment method.
fn intent(status: &str, types: &[&str], method_type: Option<&str>) -> Value {
    let mut intent = json!({
        "object": "payment_intent",
        "id": "pi_123",
        "amount": 1250,
        "amount_capturable": 0,
        "amount_received": 0,
        "capture_method": "automatic",
        "confirmation_method": "automatic",
        "created": 1_700_000_000,
        "currency": "eur",
        "livemode": false,
        "metadata": {},
        "payment_method_types": types,
        "status": status,
        "client_secret": "pi_123_secret_abc",
        "customer": {
            "object": "customer",
            "id": "cus_123",
            "created": 1_700_000_000,
            "livemode": false,
            "name": "Ada </script> Lovelace",
            "email": "ada@example.com",
        },
    });
    if let Some(method_type) = method_type {
        intent["payment_method"] = json!({
            "object": "payment_method",
            "id": "pm_123",
            "created": 1_700_000_000,
            "livemode": false,
            "type": method_type,
            "billing_details": {},
            "allow_redisplay": "unspecified",
        });
    }
    intent
}

async fn mock_intent<'a>(server: &'a MockServer, body: &Value) -> httpmock::Mock<'a> {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/v1/payment_intents/pi_123")
                .query_param("expand[0]", "customer")
                .query_param("expand[1]", "payment_method");
            then.status(200).json_body(body.clone());
        })
        .await
}

#[tokio::test]
async fn page_shows_the_payment_intent() {
    let server = MockServer::start_async().await;
    let mock = mock_intent(&server, &intent("requires_action", &["card"], Some("card"))).await;
    let request = PaymentPageRequest::new("example.com").query("redirect=%2Fbilling");

    let response = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        payment_page::show("pi_123", &request),
    )
    .await;

    mock.assert_async().await;
    assert_eq!(response.status(), 200, "{:?}", response.error());
    assert_eq!(response.content_type(), "text/html; charset=utf-8");
    let body = response.body();
    assert!(body.contains("Your €12.50 payment"), "{body}");
    assert!(body.contains(r#"href="/billing""#));
    assert!(body.contains(r#""stripe_key":"pk_test_123""#));
    assert!(body.contains(r#""client_secret":"pi_123_secret_abc""#));
    assert!(body.contains(r#""payment_method":"pm_123""#));
}

#[tokio::test]
async fn page_data_holds_the_customer_and_the_redirect() {
    let server = MockServer::start_async().await;
    mock_intent(
        &server,
        &intent("requires_payment_method", &["card", "sepa_debit"], None),
    )
    .await;
    let request = PaymentPageRequest::new("example.com");

    let page = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        PaymentPage::load("pi_123", &request),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(page.amount, "€12.50");
    assert_eq!(page.payment_intent.id, "pi_123");
    assert_eq!(page.payment_intent.status, "requires_payment_method");
    assert_eq!(
        page.payment_intent.payment_method_types,
        ["card", "sepa_debit"]
    );
    assert_eq!(page.payment_intent.payment_method, None);
    assert_eq!(
        page.customer_name.as_deref(),
        Some("Ada </script> Lovelace")
    );
    assert_eq!(page.customer_email.as_deref(), Some("ada@example.com"));
    assert_eq!(page.redirect, "/");
    assert_eq!(page.payment_method, None);
    assert_eq!(page.error_message, None);
}

#[tokio::test]
async fn values_from_stripe_cannot_close_the_script_element() {
    let server = MockServer::start_async().await;
    mock_intent(&server, &intent("requires_payment_method", &["card"], None)).await;
    let request = PaymentPageRequest::new("example.com");

    let response = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        payment_page::show("pi_123", &request),
    )
    .await;

    assert_eq!(response.status(), 200);
    assert!(!response.body().contains("Ada </script>"));
    assert!(
        response
            .body()
            .contains(r"Ada \u003c/script\u003e Lovelace")
    );
}

#[tokio::test]
async fn supported_source_type_is_offered_first() {
    let server = MockServer::start_async().await;
    mock_intent(
        &server,
        &intent(
            "requires_payment_method",
            &["card", "bancontact"],
            Some("card"),
        ),
    )
    .await;
    let request = PaymentPageRequest::new("example.com").query("source_type=bancontact");

    let page = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        PaymentPage::load("pi_123", &request),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(page.payment_method.as_deref(), Some("bancontact"));
}

#[tokio::test]
async fn unsupported_source_type_falls_back_to_the_attached_method() {
    let server = MockServer::start_async().await;
    mock_intent(&server, &intent("requires_action", &["card"], Some("card"))).await;
    let request = PaymentPageRequest::new("example.com").query("?source_type=ideal");

    let page = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        PaymentPage::load("pi_123", &request),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(page.payment_method.as_deref(), Some("card"));
}

#[tokio::test]
async fn failed_redirect_status_shows_an_error_message() {
    let server = MockServer::start_async().await;
    mock_intent(
        &server,
        &intent("requires_payment_method", &["ideal"], None),
    )
    .await;
    let request = PaymentPageRequest::new("example.com")
        .query("payment_intent=pi_123&redirect_status=failed&redirect=%2F");

    let page = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        PaymentPage::load("pi_123", &request),
    )
    .await
    .unwrap()
    .unwrap();

    assert!(page.error_message.is_some());
}

#[tokio::test]
async fn unknown_payment_intent_returns_404() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/v1/payment_intents/pi_404");
            then.status(404).json_body(json!({
                "error": {
                    "type": "invalid_request_error",
                    "code": "resource_missing",
                    "message": "No such payment_intent: 'pi_404'",
                }
            }));
        })
        .await;

    let response = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        payment_page::show("pi_404", &PaymentPageRequest::new("example.com")),
    )
    .await;

    assert_eq!(response.status(), 404);
    assert!(response.error().is_none());
    assert!(response.body().contains("Payment not found."));
}

#[tokio::test]
async fn redirect_to_another_host_returns_403_before_stripe_is_called() {
    let server = MockServer::start_async().await;
    let mock = mock_intent(&server, &intent("requires_action", &["card"], None)).await;
    let request =
        PaymentPageRequest::new("example.com").query("redirect=https%3A%2F%2Fother.example%2F");

    let response = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        payment_page::show("pi_123", &request),
    )
    .await;

    assert_eq!(response.status(), 403);
    assert!(matches!(
        response.error(),
        Some(Error::Redirect(RedirectError::Host(host))) if host == "other.example"
    ));
    mock.assert_calls_async(0).await;
}

#[tokio::test]
async fn redirect_with_a_script_scheme_returns_403() {
    let server = MockServer::start_async().await;
    let request = PaymentPageRequest::new("example.com").query("redirect=javascript%3Aalert(1)");

    let response = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        payment_page::show("pi_123", &request),
    )
    .await;

    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn missing_publishable_key_returns_500() {
    let server = MockServer::start_async().await;

    let response = Cashier::scope(
        cashier(&server, None),
        payment_page::show("pi_123", &PaymentPageRequest::new("example.com")),
    )
    .await;

    assert_eq!(response.status(), 500);
    assert!(matches!(
        response.error(),
        Some(Error::MissingConfig("STRIPE_KEY"))
    ));
}

#[tokio::test]
async fn blank_payment_intent_id_returns_404() {
    let server = MockServer::start_async().await;

    let response = Cashier::scope(
        cashier(&server, Some("pk_test_123")),
        payment_page::show("..", &PaymentPageRequest::new("example.com")),
    )
    .await;

    assert_eq!(response.status(), 404);
}
