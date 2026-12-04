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
use cashier::{DefaultPaymentMethod, Error, ManagesPaymentMethods, opts};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use support::{card_json, card_value, customer_with_default_json};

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
    assert_eq!(method.id(), "pm_1");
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

    assert_eq!(method.id(), "pm_1");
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

fn setup_intent_json(id: &str, customer: Option<&str>) -> String {
    serde_json::json!({
        "object": "setup_intent",
        "id": id,
        "created": 1_700_000_000,
        "livemode": false,
        "payment_method_types": ["card"],
        "status": "requires_payment_method",
        "usage": "off_session",
        "customer": customer,
        "client_secret": format!("{id}_secret_x"),
    })
    .to_string()
}

fn list_json(data: &[serde_json::Value]) -> String {
    serde_json::json!({
        "object": "list",
        "data": data,
        "has_more": false,
        "url": "/v1/payment_methods",
    })
    .to_string()
}

fn with_member<F: std::future::Future>(
    server: &MockServer,
    store: MemoryStore,
    f: F,
) -> impl std::future::Future<Output = F::Output> {
    Cashier::scope(fake_cashier(&server.base_url(), store), f)
}

#[tokio::test]
async fn setup_intent_is_created_for_the_stripe_customer() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/setup_intents")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("usage", "on_session");
        then.status(200)
            .body(setup_intent_json("seti_1", Some("cus_123")));
    });
    let member = member();

    let intent = with_member(
        &server,
        store(),
        member.create_setup_intent(opts!({ "usage": "on_session" })),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(intent.id.as_str(), "seti_1");
}

#[tokio::test]
async fn setup_intent_without_stripe_customer_names_no_customer() {
    let server = MockServer::start_async().await;
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/setup_intents")
            .body_excludes("customer");
        then.status(200).body(setup_intent_json("seti_1", None));
    });
    let member = Member {
        stripe_id: None,
        ..member()
    };

    with_member(&server, store(), member.create_setup_intent(Options::new()))
        .await
        .unwrap();

    create.assert();
}

#[tokio::test]
async fn setup_intent_is_found_by_id() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/setup_intents/seti_1");
        then.status(200)
            .body(setup_intent_json("seti_1", Some("cus_123")));
    });

    let intent = with_member(
        &server,
        store(),
        member().find_setup_intent("seti_1", Options::new()),
    )
    .await
    .unwrap();

    assert_eq!(intent.id.as_str(), "seti_1");
}

#[test]
fn default_payment_method_presence_reads_the_pm_type_column() {
    let mut member = member();
    assert!(!member.has_default_payment_method());
    member.pm_type = Some(String::new());
    assert!(!member.has_default_payment_method());
    member.pm_type = Some("visa".to_owned());
    assert!(member.has_default_payment_method());
}

#[tokio::test]
async fn payment_methods_lists_the_methods_of_the_customer() {
    let server = MockServer::start_async().await;
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/payment_methods")
            .query_param("customer", "cus_123")
            .query_param("type", "card")
            .query_param("limit", "24");
        then.status(200).body(list_json(&[
            card_value("pm_1", "visa", "4242", Some("cus_123")),
            card_value("pm_2", "mastercard", "4444", Some("cus_123")),
        ]));
    });

    let methods = with_member(
        &server,
        store(),
        member().payment_methods(Some("card"), Options::new()),
    )
    .await
    .unwrap();

    list.assert();
    let ids: Vec<&str> = methods.iter().map(cashier::PaymentMethod::id).collect();
    assert_eq!(ids, ["pm_1", "pm_2"]);
    assert_eq!(methods[0].owner(), &BillableId::Int(1));
}

#[tokio::test]
async fn payment_methods_limit_can_be_changed() {
    let server = MockServer::start_async().await;
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/payment_methods")
            .query_param("limit", "3")
            .query_param_missing("type");
        then.status(200).body(list_json(&[]));
    });

    let methods = with_member(
        &server,
        store(),
        member().payment_methods(None, opts!({ "limit": 3 })),
    )
    .await
    .unwrap();

    list.assert();
    assert!(methods.is_empty());
}

#[tokio::test]
async fn payment_methods_are_empty_without_stripe_customer() {
    let server = MockServer::start_async().await;
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });
    let member = Member {
        stripe_id: None,
        ..member()
    };

    let methods = with_member(
        &server,
        store(),
        member.payment_methods(None, Options::new()),
    )
    .await
    .unwrap();
    let has = with_member(&server, store(), member.has_payment_method(None))
        .await
        .unwrap();

    assert!(methods.is_empty());
    assert!(!has);
    any.assert_calls(0);
}

#[tokio::test]
async fn has_payment_method_is_true_when_the_list_has_one() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/payment_methods")
            .query_param("type", "sepa_debit");
        then.status(200).body(list_json(&[card_value(
            "pm_1",
            "visa",
            "4242",
            Some("cus_123"),
        )]));
    });

    let has = with_member(
        &server,
        store(),
        member().has_payment_method(Some("sepa_debit")),
    )
    .await
    .unwrap();

    assert!(has);
}

#[tokio::test]
async fn add_payment_method_attaches_a_method_of_no_customer() {
    let server = MockServer::start_async().await;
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
        when.method(POST).path("/v1/customers/cus_123");
        then.status(500);
    });

    let method = with_member(&server, store(), member().add_payment_method("pm_1"))
        .await
        .unwrap();

    attach.assert();
    default.assert_calls(0);
    assert_eq!(method.id(), "pm_1");
    assert_eq!(
        method
            .as_stripe_payment_method()
            .card
            .as_ref()
            .unwrap()
            .last4,
        "4242"
    );
}

#[tokio::test]
async fn add_payment_method_keeps_a_method_of_the_customer() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });
    let attach = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_1/attach");
        then.status(500);
    });

    with_member(&server, store(), member().add_payment_method("pm_1"))
        .await
        .unwrap();

    attach.assert_calls(0);
}

/// Mocks a customer whose default payment method is `default`, and the
/// payment method `pm_1` of `owner`, with its detach request.
fn mock_delete<'a>(
    server: &'a MockServer,
    default: Option<&str>,
    owner: Option<&str>,
) -> httpmock::Mock<'a> {
    let default = default.map(str::to_owned);
    let owner = owner.map(str::to_owned);
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", default.as_deref()));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", owner.as_deref()));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_1/detach");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", None));
    })
}

#[tokio::test]
async fn deleting_the_default_payment_method_clears_its_columns() {
    let server = MockServer::start_async().await;
    let store = store();
    store
        .set_billable_payment_method(&BillableId::Int(1), Some("visa"), Some("4242"))
        .await
        .unwrap();
    let detach = mock_delete(&server, Some("pm_1"), Some("cus_123"));
    let mut member = Member {
        pm_type: Some("visa".to_owned()),
        pm_last_four: Some("4242".to_owned()),
        ..member()
    };

    with_member(&server, store.clone(), member.delete_payment_method("pm_1"))
        .await
        .unwrap();

    detach.assert();
    assert_eq!(member.pm_type, None);
    assert_eq!(member.pm_last_four, None);
    let record = store
        .find_billable(&BillableId::Int(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.pm_type, None);
    assert_eq!(record.pm_last_four, None);
}

#[tokio::test]
async fn deleting_another_payment_method_keeps_the_default_columns() {
    let server = MockServer::start_async().await;
    let detach = mock_delete(&server, Some("pm_default"), Some("cus_123"));
    let mut member = Member {
        pm_type: Some("visa".to_owned()),
        pm_last_four: Some("1111".to_owned()),
        ..member()
    };

    with_member(&server, store(), member.delete_payment_method("pm_1"))
        .await
        .unwrap();

    detach.assert();
    assert_eq!(member.pm_last_four.as_deref(), Some("1111"));
}

#[tokio::test]
async fn deleting_a_payment_method_of_another_customer_does_nothing() {
    let server = MockServer::start_async().await;
    let detach = mock_delete(&server, Some("pm_1"), Some("cus_other"));
    let mut member = member();

    with_member(&server, store(), member.delete_payment_method("pm_1"))
        .await
        .unwrap();

    detach.assert_calls(0);
}

#[tokio::test]
async fn delete_on_the_wrapper_rejects_another_billable() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });
    let detach = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_1/detach");
        then.status(500);
    });
    let method = with_member(&server, store(), member().add_payment_method("pm_1"))
        .await
        .unwrap();
    let mut other = Member { id: 2, ..member() };

    let result = with_member(&server, store(), method.delete(&mut other)).await;

    assert!(matches!(
        result,
        Err(Error::NotOwned {
            kind: "payment method",
            ..
        })
    ));
    detach.assert_calls(0);
}

#[tokio::test]
async fn delete_payment_methods_detaches_every_method_and_syncs_the_default() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/payment_methods")
            .query_param("type", "card");
        then.status(200).body(list_json(&[
            card_value("pm_1", "visa", "4242", Some("cus_123")),
            card_value("pm_2", "mastercard", "4444", Some("cus_123")),
        ]));
    });
    let detach_1 = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_1/detach");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", None));
    });
    let detach_2 = server.mock(|when, then| {
        when.method(POST).path("/v1/payment_methods/pm_2/detach");
        then.status(200)
            .body(card_json("pm_2", "mastercard", "4444", None));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200)
            .body(customer_with_default_json("cus_123", None));
    });
    let mut member = Member {
        pm_type: Some("visa".to_owned()),
        pm_last_four: Some("4242".to_owned()),
        ..member()
    };

    with_member(
        &server,
        store(),
        member.delete_payment_methods(Some("card")),
    )
    .await
    .unwrap();

    detach_1.assert();
    detach_2.assert();
    assert_eq!(member.pm_type, None);
    assert_eq!(member.pm_last_four, None);
}

fn expanded_customer_json(
    default: Option<&serde_json::Value>,
    source: Option<&serde_json::Value>,
) -> String {
    serde_json::json!({
        "object": "customer",
        "id": "cus_123",
        "created": 1_700_000_000,
        "livemode": false,
        "invoice_settings": { "default_payment_method": default },
        "default_source": source,
    })
    .to_string()
}

#[tokio::test]
async fn default_payment_method_is_the_invoice_settings_method() {
    let server = MockServer::start_async().await;
    let fetch = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_123")
            .query_param("expand[0]", "default_source")
            .query_param("expand[1]", "invoice_settings.default_payment_method");
        then.status(200).body(expanded_customer_json(
            Some(&card_value("pm_1", "visa", "4242", Some("cus_123"))),
            None,
        ));
    });

    let default = with_member(&server, store(), member().default_payment_method())
        .await
        .unwrap();

    fetch.assert();
    match default {
        Some(DefaultPaymentMethod::PaymentMethod(method)) => assert_eq!(method.id(), "pm_1"),
        other => panic!("expected a payment method, got {other:?}"),
    }
}

#[tokio::test]
async fn default_payment_method_falls_back_to_the_legacy_source() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(expanded_customer_json(
            None,
            Some(&serde_json::json!({
                "object": "card",
                "id": "card_1",
                "brand": "Visa",
                "exp_month": 12,
                "exp_year": 2030,
                "funding": "credit",
                "last4": "4242",
            })),
        ));
    });

    let default = with_member(&server, store(), member().default_payment_method())
        .await
        .unwrap();

    match default {
        Some(DefaultPaymentMethod::Source(source)) => {
            assert!(
                matches!(*source, cashier::stripe_shared::PaymentSource::Card(ref card) if card.last4 == "4242")
            );
        }
        other => panic!("expected a legacy source, got {other:?}"),
    }
}

#[tokio::test]
async fn default_payment_method_is_none_without_stripe_customer() {
    let server = MockServer::start_async().await;
    let member = Member {
        stripe_id: None,
        ..member()
    };

    let default = with_member(&server, store(), member.default_payment_method())
        .await
        .unwrap();

    assert!(default.is_none());
}

#[tokio::test]
async fn default_payment_method_from_stripe_is_stored_on_the_struct() {
    let server = MockServer::start_async().await;
    let store = store();
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(expanded_customer_json(
            Some(&card_value("pm_1", "visa", "4242", Some("cus_123"))),
            None,
        ));
    });
    let mut member = member();

    with_member(
        &server,
        store.clone(),
        member.update_default_payment_method_from_stripe(),
    )
    .await
    .unwrap();

    assert_eq!(member.pm_type.as_deref(), Some("visa"));
    assert_eq!(member.pm_last_four.as_deref(), Some("4242"));
    let record = store
        .find_billable(&BillableId::Int(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.pm_type.as_deref(), Some("visa"));
}

#[tokio::test]
async fn default_payment_method_from_stripe_clears_the_columns_without_default() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(expanded_customer_json(None, None));
    });
    let mut member = Member {
        pm_type: Some("visa".to_owned()),
        pm_last_four: Some("4242".to_owned()),
        ..member()
    };

    with_member(
        &server,
        store(),
        member.update_default_payment_method_from_stripe(),
    )
    .await
    .unwrap();

    assert_eq!(member.pm_type, None);
    assert_eq!(member.pm_last_four, None);
}

#[tokio::test]
async fn find_payment_method_returns_a_method_of_the_customer() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(200)
            .body(card_json("pm_1", "visa", "4242", Some("cus_123")));
    });

    let found = with_member(&server, store(), member().find_payment_method("pm_1"))
        .await
        .unwrap();

    assert_eq!(
        found.map(|method| method.id().to_owned()).as_deref(),
        Some("pm_1")
    );
}

#[tokio::test]
async fn find_payment_method_is_none_for_another_customer_or_a_missing_method() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_other");
        then.status(200)
            .body(card_json("pm_other", "visa", "4242", Some("cus_other")));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_missing");
        then.status(404).body(
            r#"{"error":{"type":"invalid_request_error","message":"No such PaymentMethod"}}"#,
        );
    });

    let other = with_member(&server, store(), member().find_payment_method("pm_other"))
        .await
        .unwrap();
    let missing = with_member(&server, store(), member().find_payment_method("pm_missing"))
        .await
        .unwrap();

    assert!(other.is_none());
    assert!(missing.is_none());
}

#[tokio::test]
async fn find_payment_method_returns_other_stripe_errors() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_methods/pm_1");
        then.status(429)
            .body(r#"{"error":{"type":"invalid_request_error","message":"Too many requests"}}"#);
    });

    let result = with_member(&server, store(), member().find_payment_method("pm_1")).await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[test]
fn wrapper_rejects_an_unattached_payment_method() {
    let method: cashier::stripe_shared::PaymentMethod =
        cashier::miniserde::json::from_str(&card_json("pm_1", "visa", "4242", None)).unwrap();

    let result = cashier::PaymentMethod::new(&member(), method);

    assert!(matches!(
        result,
        Err(Error::NotOwned { kind: "payment method", ref id, ref customer }) if id == "pm_1" && customer == "cus_123"
    ));
}
