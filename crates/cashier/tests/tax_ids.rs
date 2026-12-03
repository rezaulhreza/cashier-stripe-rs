//! Tests for the tax ID and tax exemption methods of `ManagesCustomer`. Each
//! test runs against a mock Stripe server.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::{
    Cashier, Error, ManagesCustomer, Options, store::MemoryStore, testing::fake_cashier,
};
use httpmock::{
    Method::{DELETE, GET, POST},
    MockServer,
};
use serde_json::{Value, json};
use support::{User, customer_json};

/// A mock Stripe server and a `Cashier` that talks to it.
async fn setup() -> (MockServer, Arc<Cashier>) {
    let server = MockServer::start_async().await;
    let cashier = fake_cashier(&server.base_url(), MemoryStore::default());
    (server, cashier)
}

/// A Stripe tax ID object that `stripe_shared::TaxId` can decode.
fn tax_id_json(id: &str) -> Value {
    json!({
        "object": "tax_id",
        "id": id,
        "created": 1_700_000_000,
        "livemode": false,
        "type": "eu_vat",
        "value": "BE0123456789",
    })
}

/// A Stripe error body of the given type.
fn error_json(error_type: &str) -> Value {
    json!({ "error": { "type": error_type, "message": "No such tax ID" } })
}

#[tokio::test]
async fn create_tax_id_posts_type_and_value() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_1/tax_ids")
            .form_urlencoded_tuple("type", "eu_vat")
            .form_urlencoded_tuple("value", "BE0123456789");
        then.status(200).json_body(tax_id_json("txi_1"));
    });
    let user = User::with_stripe_id("cus_1");

    let tax_id = Cashier::scope(cashier, async {
        user.create_tax_id("eu_vat", "BE0123456789").await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(tax_id.id.as_str(), "txi_1");
    assert_eq!(tax_id.value, "BE0123456789");
}

#[tokio::test]
async fn tax_ids_lists_customer_tax_ids() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_1/tax_ids")
            .query_param("limit", "5");
        then.status(200).json_body(json!({
            "object": "list",
            "url": "/v1/customers/cus_1/tax_ids",
            "has_more": false,
            "data": [tax_id_json("txi_1")],
        }));
    });
    let user = User::with_stripe_id("cus_1");

    let tax_ids = Cashier::scope(cashier, async {
        user.tax_ids(cashier::opts!({ "limit": 5 })).await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(tax_ids.len(), 1);
    assert_eq!(tax_ids[0].id.as_str(), "txi_1");
}

#[tokio::test]
async fn find_tax_id_returns_the_tax_id() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_1/tax_ids/txi_1");
        then.status(200).json_body(tax_id_json("txi_1"));
    });
    let user = User::with_stripe_id("cus_1");

    let tax_id = Cashier::scope(cashier, async { user.find_tax_id("txi_1").await })
        .await
        .unwrap();

    mock.assert();
    assert_eq!(tax_id.unwrap().id.as_str(), "txi_1");
}

#[tokio::test]
async fn find_tax_id_returns_none_when_stripe_answers_not_found() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_1/tax_ids/txi_gone");
        then.status(404)
            .json_body(error_json("invalid_request_error"));
    });
    let user = User::with_stripe_id("cus_1");

    let tax_id = Cashier::scope(cashier, async { user.find_tax_id("txi_gone").await })
        .await
        .unwrap();

    mock.assert();
    assert!(tax_id.is_none());
}

#[tokio::test]
async fn find_tax_id_propagates_invalid_request_errors_that_are_not_not_found() {
    for status in [401, 403, 429] {
        let (server, cashier) = setup().await;
        server.mock(|when, then| {
            when.method(GET).path("/v1/customers/cus_1/tax_ids/txi_1");
            then.status(status)
                .json_body(error_json("invalid_request_error"));
        });
        let user = User::with_stripe_id("cus_1");

        let result = Cashier::scope(cashier, async { user.find_tax_id("txi_1").await }).await;

        match result {
            Err(Error::Stripe(stripe::StripeError::Stripe(_, code))) => {
                assert_eq!(code, status);
            }
            other => panic!("status {status}: expected a Stripe API error, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn find_tax_id_propagates_not_found_errors_of_another_type() {
    let (server, cashier) = setup().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_1/tax_ids/txi_1");
        then.status(404).json_body(error_json("api_error"));
    });
    let user = User::with_stripe_id("cus_1");

    let result = Cashier::scope(cashier, async { user.find_tax_id("txi_1").await }).await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn find_tax_id_propagates_failures_that_are_not_api_errors() {
    let (server, cashier) = setup().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_1/tax_ids/txi_1");
        then.status(200).body("not json");
    });
    let user = User::with_stripe_id("cus_1");

    let result = Cashier::scope(cashier, async { user.find_tax_id("txi_1").await }).await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn delete_tax_id_sends_delete_request() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(DELETE)
            .path("/v1/customers/cus_1/tax_ids/txi_1");
        then.status(200)
            .json_body(json!({ "object": "tax_id", "id": "txi_1", "deleted": true }));
    });
    let user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async { user.delete_tax_id("txi_1").await })
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn delete_tax_id_succeeds_when_stripe_answers_not_found() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(DELETE)
            .path("/v1/customers/cus_1/tax_ids/txi_gone");
        then.status(404)
            .json_body(error_json("invalid_request_error"));
    });
    let user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async { user.delete_tax_id("txi_gone").await })
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn delete_tax_id_propagates_invalid_request_errors_that_are_not_not_found() {
    for status in [401, 403, 429] {
        let (server, cashier) = setup().await;
        server.mock(|when, then| {
            when.method(DELETE)
                .path("/v1/customers/cus_1/tax_ids/txi_1");
            then.status(status)
                .json_body(error_json("invalid_request_error"));
        });
        let user = User::with_stripe_id("cus_1");

        let result = Cashier::scope(cashier, async { user.delete_tax_id("txi_1").await }).await;

        match result {
            Err(Error::Stripe(stripe::StripeError::Stripe(_, code))) => {
                assert_eq!(code, status);
            }
            other => panic!("status {status}: expected a Stripe API error, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn delete_tax_id_propagates_not_found_errors_of_another_type() {
    let (server, cashier) = setup().await;
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/v1/customers/cus_1/tax_ids/txi_1");
        then.status(404).json_body(error_json("api_error"));
    });
    let user = User::with_stripe_id("cus_1");

    let result = Cashier::scope(cashier, async { user.delete_tax_id("txi_1").await }).await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn tax_id_with_unsafe_characters_stays_in_one_path_segment() {
    let (server, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_1/tax_ids/txi%2F%2E%2E%2Fx");
        then.status(404)
            .json_body(error_json("invalid_request_error"));
    });
    let user = User::with_stripe_id("cus_1");

    let tax_id = Cashier::scope(cashier, async { user.find_tax_id("txi/../x").await })
        .await
        .unwrap();

    mock.assert();
    assert!(tax_id.is_none());
}

#[tokio::test]
async fn tax_id_that_is_blank_or_a_dot_segment_is_rejected_before_any_request() {
    let (server, cashier) = setup().await;
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(200).json_body(tax_id_json("txi_1"));
    });
    let user = User::with_stripe_id("cus_1");

    let results = Cashier::scope(cashier, async {
        let mut results = Vec::new();
        for id in ["", "   ", ".", ".."] {
            let found = user.find_tax_id(id).await.map(|_| ());
            let deleted = user.delete_tax_id(id).await;
            results.push((id, found, deleted));
        }
        results
    })
    .await;

    for (id, found, deleted) in results {
        assert!(
            matches!(found, Err(Error::InvalidTaxId(_))),
            "find_tax_id({id:?})"
        );
        assert!(
            matches!(deleted, Err(Error::InvalidTaxId(_))),
            "delete_tax_id({id:?})"
        );
    }
    any.assert_calls(0);
}

#[tokio::test]
async fn tax_exemption_flags_follow_customer() {
    for (tax_exempt, exempt, not_exempt, reverse) in [
        ("exempt", true, false, false),
        ("none", false, true, false),
        ("reverse", false, false, true),
    ] {
        let (server, cashier) = setup().await;
        server.mock(|when, then| {
            when.method(GET).path("/v1/customers/cus_1");
            let mut body: Value = serde_json::from_str(&customer_json("cus_1")).unwrap();
            body["tax_exempt"] = json!(tax_exempt);
            then.status(200).json_body(body);
        });
        let user = User::with_stripe_id("cus_1");

        let flags = Cashier::scope(cashier, async {
            (
                user.is_tax_exempt().await.unwrap(),
                user.is_not_tax_exempt().await.unwrap(),
                user.reverse_charge_applies().await.unwrap(),
            )
        })
        .await;

        assert_eq!(
            flags,
            (exempt, not_exempt, reverse),
            "tax_exempt {tax_exempt}"
        );
    }
}

#[tokio::test]
async fn tax_exemption_flags_are_false_when_customer_has_no_tax_exempt_value() {
    let (server, cashier) = setup().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_1");
        then.status(200).body(customer_json("cus_1"));
    });
    let user = User::with_stripe_id("cus_1");

    let flags = Cashier::scope(cashier, async {
        (
            user.is_tax_exempt().await.unwrap(),
            user.is_not_tax_exempt().await.unwrap(),
            user.reverse_charge_applies().await.unwrap(),
        )
    })
    .await;

    assert_eq!(flags, (false, false, false));
}

#[tokio::test]
async fn tax_methods_require_stripe_id() {
    let (server, cashier) = setup().await;
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(200).body(customer_json("cus_1"));
    });
    let user = User::ada();

    let errors = Cashier::scope(cashier, async {
        vec![
            user.tax_ids(Options::new()).await.map(|_| ()),
            user.find_tax_id("txi_1").await.map(|_| ()),
            user.create_tax_id("eu_vat", "BE0123456789")
                .await
                .map(|_| ()),
            user.delete_tax_id("txi_1").await,
            user.is_tax_exempt().await.map(|_| ()),
            user.is_not_tax_exempt().await.map(|_| ()),
            user.reverse_charge_applies().await.map(|_| ()),
        ]
    })
    .await;

    for error in errors {
        assert!(matches!(error, Err(Error::InvalidCustomer { .. })));
    }
    any.assert_calls(0);
}
