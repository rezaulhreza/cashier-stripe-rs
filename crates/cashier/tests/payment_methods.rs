//! Tests for `ManagesPaymentMethods`. Each test runs against a mock Stripe
//! server and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use cashier::prelude::*;
use cashier::store::{MemoryStore, Store as _};
use cashier::testing::fake_cashier;
use cashier::{Error, ManagesPaymentMethods};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use support::{card_json, customer_with_default_json};

#[derive(Billable)]
struct Member {
    id: i64,
    stripe_id: Option<String>,
    pm_type: Option<String>,
    pm_last_four: Option<String>,
}

fn member() -> Member {
    Member {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
        pm_type: None,
        pm_last_four: None,
    }
}

fn store() -> MemoryStore {
    let store = MemoryStore::default();
    store.insert_billable(1);
    store
}

#[tokio::test]
async fn new_default_is_attached_set_and_stored() {
    let server = MockServer::start_async().await;
    let store = store();
    let cashier = fake_cashier(&server.base_url(), store.clone());
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", None));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", None));
    });
    let attach = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/payment_methods/pm_1/attach")
            .form_urlencoded_tuple("customer", "cus_123");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });
    let default = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .form_urlencoded_tuple("invoice_settings[default_payment_method]", "pm_1");
        then.status(200)
            .body(customer_with_default_json("cus_123", Some("pm_1")));
    });
    let mut member = member();

    let method = Cashier::scope(cashier, member.update_default_payment_method("pm_1"))
        .await
        .unwrap();

    attach.assert();
    default.assert();
    assert_eq!(method.id.as_str(), "pm_1");
    assert_eq!(member.pm_type.as_deref(), Some("visa"));
    assert_eq!(member.pm_last_four.as_deref(), Some("4242"));
    let record = store
        .find_billable(&BillableId::Int(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.pm_type.as_deref(), Some("visa"));
    assert_eq!(record.pm_last_four.as_deref(), Some("4242"));
}

#[tokio::test]
async fn current_default_is_returned_without_changes() {
    let server = MockServer::start_async().await;
    let store = store();
    let cashier = fake_cashier(&server.base_url(), store.clone());
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", Some("pm_1")));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });
    let writes = server.mock(|when, then| {
        when.method(POST);
        then.status(500);
    });
    let mut member = member();

    let method = Cashier::scope(cashier, member.update_default_payment_method("pm_1"))
        .await
        .unwrap();

    assert_eq!(method.id.as_str(), "pm_1");
    writes.assert_calls(0);
    assert_eq!(member.pm_type, None);
}

#[tokio::test]
async fn method_of_the_customer_is_not_attached_again() {
    let server = MockServer::start_async().await;
    let cashier = fake_cashier(&server.base_url(), store());
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", Some("pm_old")));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_2");
        then.status(200)
            .body(card_json("pm_2", "mastercard", "4444", Some("cus_123")));
    });
    let attach = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_2/attach");
        then.status(500);
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", Some("pm_2")));
    });
    let mut member = member();

    Cashier::scope(cashier, member.update_default_payment_method("pm_2"))
        .await
        .unwrap();

    attach.assert_calls(0);
    assert_eq!(member.pm_type.as_deref(), Some("mastercard"));
}

#[tokio::test]
async fn blank_payment_method_is_rejected_before_any_request() {
    let server = MockServer::start_async().await;
    let cashier = fake_cashier(&server.base_url(), store());
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });
    let mut member = member();

    for id in ["", " ", ".", ".."] {
        let result =
            Cashier::scope(cashier.clone(), member.update_default_payment_method(id)).await;
        assert!(
            matches!(&result, Err(Error::InvalidId { kind: "payment method", id: rejected }) if rejected == id),
            "{id:?}: {result:?}"
        );
    }
    any.assert_calls(0);
}

#[tokio::test]
async fn billable_without_stripe_customer_is_rejected() {
    let server = MockServer::start_async().await;
    let cashier = fake_cashier(&server.base_url(), store());
    let mut member = Member {
        stripe_id: None,
        ..member()
    };

    let result = Cashier::scope(cashier, member.update_default_payment_method("pm_1")).await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
}
