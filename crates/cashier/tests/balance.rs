//! Tests for the customer balance methods of `ManagesCustomer` and for
//! `CustomerBalanceTransaction`. The request tests run against a mock Stripe
//! server and a `MemoryStore`.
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
use cashier::testing::fake_cashier;
use cashier::{CustomerBalanceTransaction, Error, opts};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use serde_json::{Value, json};
use support::{User, invoice_value, list_json};

fn setup(server: &MockServer) -> Arc<Cashier> {
    let store = MemoryStore::default();
    store.insert_billable(1);
    fake_cashier(&server.base_url(), store)
}

fn transaction_value(id: &str, kind: &str, amount: i64, customer: &str) -> Value {
    json!({
        "object": "customer_balance_transaction",
        "id": id,
        "type": kind,
        "amount": amount,
        "created": 1_700_000_000,
        "currency": "usd",
        "customer": customer,
        "ending_balance": amount,
        "livemode": false,
        "checkout_session": null,
        "invoice": null,
    })
}

fn transaction(value: &Value, owner: &str) -> CustomerBalanceTransaction {
    CustomerBalanceTransaction::new(
        &User::with_stripe_id(owner),
        cashier::miniserde::json::from_str(&value.to_string()).unwrap(),
    )
    .unwrap()
}

#[test]
fn balance_type_and_checkout_session_are_read() {
    let mut value = transaction_value(
        "cbtxn_1",
        "checkout_session_subscription_payment",
        1000,
        "cus_456",
    );
    value["checkout_session"] = "cs_test_123".into();
    let transaction = transaction(&value, "cus_456");

    assert_eq!(
        transaction.balance_type(),
        "checkout_session_subscription_payment"
    );
    assert_eq!(transaction.checkout_session(), Some("cs_test_123"));
    assert!(transaction.is_checkout_session_subscription_payment());
    assert!(!transaction.is_checkout_session_subscription_payment_canceled());
    assert_eq!(transaction.amount(), "$10.00");
    assert_eq!(transaction.ending_balance(), "$10.00");
}

#[test]
fn cancelled_checkout_session_payments_are_detected() {
    let transaction = transaction(
        &transaction_value(
            "cbtxn_1",
            "checkout_session_subscription_payment_canceled",
            -1000,
            "cus_456",
        ),
        "cus_456",
    );

    assert!(!transaction.is_checkout_session_subscription_payment());
    assert!(transaction.is_checkout_session_subscription_payment_canceled());
    assert_eq!(transaction.raw_amount(), -1000);
}

#[tokio::test]
async fn invoice_is_none_when_the_transaction_has_none() {
    let transaction = transaction(
        &transaction_value("cbtxn_1", "adjustment", -500, "cus_456"),
        "cus_456",
    );

    assert!(transaction.invoice().await.unwrap().is_none());
}

#[tokio::test]
async fn invoice_of_the_transaction_is_fetched() {
    let server = MockServer::start_async().await;
    let cashier = setup(&server);
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1");
        then.status(200)
            .body(invoice_value(Some("in_1"), "cus_456", "paid").to_string());
    });
    let mut value = transaction_value("cbtxn_1", "applied_to_invoice", -500, "cus_456");
    value["invoice"] = "in_1".into();
    let transaction = transaction(&value, "cus_456");

    let invoice = Cashier::scope(cashier, transaction.invoice())
        .await
        .unwrap();

    assert_eq!(invoice.unwrap().id(), Some("in_1"));
}

#[test]
fn transaction_of_another_customer_is_rejected() {
    let result = CustomerBalanceTransaction::new(
        &User::with_stripe_id("cus_123"),
        cashier::miniserde::json::from_str(
            &transaction_value("cbtxn_1", "adjustment", 1, "cus_other").to_string(),
        )
        .unwrap(),
    );

    assert!(matches!(
        result,
        Err(Error::NotOwned {
            kind: "customer balance transaction",
            ..
        })
    ));
}

#[tokio::test]
async fn balance_is_read_from_the_stripe_customer() {
    let server = MockServer::start_async().await;
    let cashier = setup(&server);
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(
            json!({ "object": "customer", "id": "cus_123", "created": 1, "livemode": false, "balance": -500 })
                .to_string(),
        );
    });
    let user = User::with_stripe_id("cus_123");

    let raw = Cashier::scope(cashier.clone(), user.raw_balance())
        .await
        .unwrap();
    let formatted = Cashier::scope(cashier, user.balance()).await.unwrap();

    assert_eq!(raw, -500);
    assert_eq!(formatted, "-$5.00");
}

#[tokio::test]
async fn balance_is_zero_without_stripe_customer() {
    let server = MockServer::start_async().await;
    let cashier = setup(&server);

    let raw = Cashier::scope(cashier.clone(), User::ada().raw_balance())
        .await
        .unwrap();
    let transactions = Cashier::scope(
        cashier,
        User::ada().balance_transactions(10, Options::new()),
    )
    .await
    .unwrap();

    assert_eq!(raw, 0);
    assert!(transactions.is_empty());
}

#[tokio::test]
async fn balance_transactions_are_listed_with_the_limit() {
    let server = MockServer::start_async().await;
    let cashier = setup(&server);
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_123/balance_transactions")
            .query_param("limit", "5")
            .query_param("starting_after", "cbtxn_0");
        then.status(200).body(list_json(
            "/v1/customers/cus_123/balance_transactions",
            &[transaction_value("cbtxn_1", "adjustment", -500, "cus_123")],
        ));
    });

    let transactions = Cashier::scope(
        cashier,
        User::with_stripe_id("cus_123")
            .balance_transactions(5, opts!({ "starting_after": "cbtxn_0" })),
    )
    .await
    .unwrap();

    list.assert();
    assert_eq!(transactions[0].id(), "cbtxn_1");
    assert_eq!(transactions[0].owner(), &BillableId::Int(1));
}

#[tokio::test]
async fn credit_and_debit_change_the_sign_of_the_amount() {
    let server = MockServer::start_async().await;
    let cashier = setup(&server);
    let credit = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123/balance_transactions")
            .form_urlencoded_tuple("amount", "-500")
            .form_urlencoded_tuple("currency", "usd")
            .form_urlencoded_tuple("description", "Sorry");
        then.status(200)
            .body(transaction_value("cbtxn_1", "adjustment", -500, "cus_123").to_string());
    });
    let debit = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123/balance_transactions")
            .form_urlencoded_tuple("amount", "300")
            .body_excludes("description");
        then.status(200)
            .body(transaction_value("cbtxn_2", "adjustment", 300, "cus_123").to_string());
    });
    let user = User::with_stripe_id("cus_123");

    let credited = Cashier::scope(
        cashier.clone(),
        user.credit_balance(500, Some("Sorry"), Options::new()),
    )
    .await
    .unwrap();
    let debited = Cashier::scope(cashier, user.debit_balance(300, None, Options::new()))
        .await
        .unwrap();

    credit.assert();
    debit.assert();
    assert_eq!(credited.raw_amount(), -500);
    assert_eq!(debited.raw_amount(), 300);
}

#[tokio::test]
async fn applying_balance_needs_a_stripe_customer() {
    let server = MockServer::start_async().await;
    let cashier = setup(&server);

    let result = Cashier::scope(
        cashier,
        User::ada().apply_balance(100, None, Options::new()),
    )
    .await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
}
