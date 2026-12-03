//! Tests for `ManagesCustomer`. Each test runs against a mock Stripe server
//! and a `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use cashier::{
    Address, Billable, Cashier, CashierConfig, Error, ManagesCustomer, Options, RequestOptions,
    opts,
    store::{BillableId, MemoryStore, Store as _, StoreError},
    testing::fake_cashier,
};
use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use support::{User, customer_json};

/// A mock Stripe server and a store that holds billable 1.
async fn setup() -> (MockServer, MemoryStore, Arc<Cashier>) {
    let server = MockServer::start_async().await;
    let store = MemoryStore::default();
    store.insert_billable(1);
    let cashier = fake_cashier(&server.base_url(), store.clone());
    (server, store, cashier)
}

/// A billable that sets every accessor.
struct Studio {
    stripe_id: Option<String>,
}

impl Billable for Studio {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(1)
    }

    fn stripe_id(&self) -> Option<&str> {
        self.stripe_id.as_deref()
    }

    fn set_stripe_id(&mut self, stripe_id: Option<String>) {
        self.stripe_id = stripe_id;
    }

    fn stripe_name(&self) -> Option<String> {
        Some("Ferrolo".to_owned())
    }

    fn stripe_phone(&self) -> Option<String> {
        Some("+441234567890".to_owned())
    }

    fn stripe_address(&self) -> Option<Address> {
        Some(Address {
            city: Some("Little Rock".to_owned()),
            country: Some("US".to_owned()),
            ..Address::default()
        })
    }

    fn stripe_preferred_locales(&self) -> Vec<String> {
        vec!["en".to_owned()]
    }

    fn stripe_metadata(&self) -> BTreeMap<String, String> {
        BTreeMap::from([("plan".to_owned(), "pro".to_owned())])
    }
}

#[tokio::test]
async fn create_sends_accessor_details_and_stores_id() {
    let (server, store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("name", "Ada Lovelace")
            .form_urlencoded_tuple("email", "ada@example.com");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();

    let customer = Cashier::scope(cashier, async {
        user.create_as_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(customer.id.as_str(), "cus_123");
    assert_eq!(user.stripe_id.as_deref(), Some("cus_123"));
    let record = store.find_billable_by_stripe_id("cus_123").await.unwrap();
    assert_eq!(record.unwrap().id, BillableId::Int(1));
}

#[tokio::test]
async fn create_sends_address_locales_phone_and_metadata() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("name", "Ferrolo")
            .form_urlencoded_tuple("phone", "+441234567890")
            .form_urlencoded_tuple("address[city]", "Little Rock")
            .form_urlencoded_tuple("address[country]", "US")
            .form_urlencoded_tuple("preferred_locales[0]", "en")
            .form_urlencoded_tuple("metadata[plan]", "pro");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut studio = Studio { stripe_id: None };

    Cashier::scope(cashier, async {
        studio.create_as_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn create_omits_accessor_details_that_are_empty() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("email", "ada@example.com")
            .form_urlencoded_tuple_missing("name")
            .form_urlencoded_tuple_missing("phone")
            .form_urlencoded_tuple_missing("address[city]")
            .form_urlencoded_tuple_missing("preferred_locales[0]")
            .form_urlencoded_tuple_missing("metadata[plan]");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User {
        name: None,
        ..User::ada()
    };

    Cashier::scope(cashier, async {
        user.create_as_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn caller_options_override_accessor_details() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("name", "Override")
            .form_urlencoded_tuple("email", "ada@example.com");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();

    Cashier::scope(cashier, async {
        user.create_as_stripe_customer(opts!({ "name": "Override" }))
            .await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn create_keeps_caller_null_for_accessor_keys() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("name", "")
            .form_urlencoded_tuple("email", "ada@example.com");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();

    Cashier::scope(cashier, async {
        user.create_as_stripe_customer(opts!({ "name": null }))
            .await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn create_with_sends_the_idempotency_key() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .header("idempotency-key", "signup-1");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();
    let mut request_options = RequestOptions::default();
    request_options.idempotency_key = Some("signup-1".to_owned());

    Cashier::scope(cashier, async {
        user.create_as_stripe_customer_with(Options::new(), &request_options)
            .await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn create_fails_when_customer_exists() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(customer_json("cus_2"));
    });
    let mut user = User::with_stripe_id("cus_1");

    let error = Cashier::scope(cashier, async {
        user.create_as_stripe_customer(Options::new()).await
    })
    .await
    .unwrap_err();

    assert!(
        matches!(&error, Error::CustomerAlreadyCreated { stripe_id, .. } if stripe_id == "cus_1")
    );
    assert!(error.to_string().contains("User"));
    mock.assert_calls(0);
}

#[tokio::test]
async fn create_keeps_struct_unchanged_when_store_fails() {
    let server = MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(customer_json("cus_123"));
    });
    // The store does not hold billable 1.
    let cashier = fake_cashier(&server.base_url(), MemoryStore::default());
    let mut user = User::ada();

    let error = Cashier::scope(cashier, async {
        user.create_as_stripe_customer(Options::new()).await
    })
    .await
    .unwrap_err();

    mock.assert();
    assert!(matches!(
        error,
        Error::Store(StoreError::BillableNotFound(BillableId::Int(1)))
    ));
    assert_eq!(user.stripe_id, None);
}

#[tokio::test]
async fn as_stripe_customer_requires_stripe_id() {
    let (_server, _store, cashier) = setup().await;
    let user = User::ada();

    let error = Cashier::scope(cashier, async { user.as_stripe_customer(&[]).await })
        .await
        .unwrap_err();

    assert!(matches!(error, Error::InvalidCustomer { .. }));
}

#[tokio::test]
async fn as_stripe_customer_sends_expand() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_1")
            .query_param("expand[0]", "invoice_settings.default_payment_method");
        then.status(200).body(customer_json("cus_1"));
    });
    let user = User::with_stripe_id("cus_1");

    let customer = Cashier::scope(cashier, async {
        user.as_stripe_customer(&["invoice_settings.default_payment_method"])
            .await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(customer.id.as_str(), "cus_1");
}

#[tokio::test]
async fn create_or_get_returns_existing_customer_without_creating() {
    let (server, _store, cashier) = setup().await;
    let create = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(customer_json("cus_2"));
    });
    let retrieve = server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_1");
        then.status(200).body(customer_json("cus_1"));
    });
    let mut user = User::with_stripe_id("cus_1");

    let customer = Cashier::scope(cashier, async {
        user.create_or_get_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    assert_eq!(customer.id.as_str(), "cus_1");
    retrieve.assert();
    create.assert_calls(0);
}

#[tokio::test]
async fn create_or_get_passes_the_expand_option_to_retrieve() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/customers/cus_1")
            .query_param("expand[0]", "tax");
        then.status(200).body(customer_json("cus_1"));
    });
    let mut user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async {
        user.create_or_get_stripe_customer(opts!({ "expand": ["tax"] }))
            .await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn create_or_get_rejects_an_expand_option_that_is_not_a_list_of_strings() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_1");
        then.status(200).body(customer_json("cus_1"));
    });
    let mut user = User::with_stripe_id("cus_1");

    for expand in [opts!({ "expand": "tax" }), opts!({ "expand": ["tax", 5] })] {
        let error = Cashier::scope(cashier.clone(), async {
            user.create_or_get_stripe_customer(expand).await
        })
        .await
        .unwrap_err();
        assert!(matches!(error, Error::InvalidOptions(_)));
    }

    mock.assert_calls(0);
}

#[tokio::test]
async fn create_or_get_creates_when_there_is_no_stripe_id() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();

    Cashier::scope(cashier, async {
        user.create_or_get_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(user.stripe_id.as_deref(), Some("cus_123"));
}

#[tokio::test]
async fn update_requires_stripe_id() {
    let (_server, _store, cashier) = setup().await;
    let user = User::ada();

    let error = Cashier::scope(cashier, async {
        user.update_stripe_customer(opts!({ "description": "Hello World" }))
            .await
    })
    .await
    .unwrap_err();

    assert!(matches!(error, Error::InvalidCustomer { .. }));
}

#[tokio::test]
async fn update_or_create_updates_when_id_exists() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_1")
            .form_urlencoded_tuple("description", "Hello World")
            .form_urlencoded_tuple_missing("name");
        then.status(200).body(customer_json("cus_1"));
    });
    let mut user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async {
        user.update_or_create_stripe_customer(opts!({ "description": "Hello World" }))
            .await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn update_or_create_creates_when_there_is_no_stripe_id() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .form_urlencoded_tuple("description", "Hello World");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();

    Cashier::scope(cashier, async {
        user.update_or_create_stripe_customer(opts!({ "description": "Hello World" }))
            .await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(user.stripe_id.as_deref(), Some("cus_123"));
}

#[tokio::test]
async fn sync_sends_empty_values_to_unset_fields() {
    let (server, _store, cashier) = setup().await;
    // The name and phone are `None`, so they are sent empty. The address,
    // locales and metadata are empty, so they are left out.
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_1")
            .form_urlencoded_tuple("email", "ada@example.com")
            .form_urlencoded_tuple("name", "")
            .form_urlencoded_tuple("phone", "")
            .form_urlencoded_tuple_missing("address[city]")
            .form_urlencoded_tuple_missing("preferred_locales[0]")
            .form_urlencoded_tuple_missing("metadata[plan]");
        then.status(200).body(customer_json("cus_1"));
    });
    let user = User {
        name: None,
        stripe_id: Some("cus_1".to_owned()),
        ..User::ada()
    };

    Cashier::scope(cashier, async { user.sync_stripe_customer_details().await })
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn sync_sends_every_set_accessor() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_1")
            .form_urlencoded_tuple("name", "Ferrolo")
            .form_urlencoded_tuple("email", "")
            .form_urlencoded_tuple("address[city]", "Little Rock")
            .form_urlencoded_tuple("preferred_locales[0]", "en")
            .form_urlencoded_tuple("metadata[plan]", "pro");
        then.status(200).body(customer_json("cus_1"));
    });
    let studio = Studio {
        stripe_id: Some("cus_1".to_owned()),
    };

    Cashier::scope(cashier, async {
        studio.sync_stripe_customer_details().await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn sync_requires_stripe_id() {
    let (_server, _store, cashier) = setup().await;
    let user = User::ada();

    let error = Cashier::scope(cashier, async { user.sync_stripe_customer_details().await })
        .await
        .unwrap_err();

    assert!(matches!(error, Error::InvalidCustomer { .. }));
}

#[tokio::test]
async fn sync_or_create_creates_when_no_id() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body(customer_json("cus_123"));
    });
    let mut user = User::ada();

    Cashier::scope(cashier, async {
        user.sync_or_create_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(user.stripe_id.as_deref(), Some("cus_123"));
}

#[tokio::test]
async fn sync_or_create_syncs_when_id_exists() {
    let (server, _store, cashier) = setup().await;
    let sync = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_1")
            .form_urlencoded_tuple("name", "Ada Lovelace");
        then.status(200).body(customer_json("cus_1"));
    });
    let mut user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async {
        user.sync_or_create_stripe_customer(Options::new()).await
    })
    .await
    .unwrap();

    sync.assert();
}

#[tokio::test]
async fn billing_portal_url_returns_session_url() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing_portal/sessions")
            .form_urlencoded_tuple("customer", "cus_1")
            .form_urlencoded_tuple("return_url", "https://app.test/home");
        then.status(200).json_body(serde_json::json!({
            "object": "billing_portal.session",
            "id": "bps_1",
            "url": "https://billing.stripe.com/p/session/test_1",
        }));
    });
    let user = User::with_stripe_id("cus_1");

    let url = Cashier::scope(cashier, async {
        user.billing_portal_url(Some("https://app.test/home"), Options::new())
            .await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(url, "https://billing.stripe.com/p/session/test_1");
}

#[tokio::test]
async fn billing_portal_url_uses_the_configured_return_url() {
    let server = MockServer::start_async().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing_portal/sessions")
            .form_urlencoded_tuple("return_url", "https://app.test/settings");
        then.status(200)
            .json_body(serde_json::json!({ "url": "https://billing.stripe.com/p/session/test_2" }));
    });
    let config = CashierConfig::builder("sk_test_123")
        .api_base(server.base_url())
        .billing_portal_return_url("https://app.test/settings")
        .build();
    let cashier = Arc::new(Cashier::new(config, MemoryStore::default()).unwrap());
    let user = User::with_stripe_id("cus_1");

    let url = Cashier::scope(cashier, async {
        user.billing_portal_url(None, Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
    assert_eq!(url, "https://billing.stripe.com/p/session/test_2");
}

#[tokio::test]
async fn billing_portal_url_lets_caller_options_win() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing_portal/sessions")
            .form_urlencoded_tuple("return_url", "https://other.test")
            .form_urlencoded_tuple("locale", "en");
        then.status(200)
            .json_body(serde_json::json!({ "url": "https://billing.stripe.com/p/session/test_3" }));
    });
    let user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async {
        user.billing_portal_url(
            Some("https://app.test/home"),
            opts!({ "return_url": "https://other.test", "locale": "en" }),
        )
        .await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn billing_portal_url_omits_return_url_when_none_is_known() {
    let (server, _store, cashier) = setup().await;
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/billing_portal/sessions")
            .form_urlencoded_tuple("customer", "cus_1")
            .form_urlencoded_tuple_missing("return_url");
        then.status(200)
            .json_body(serde_json::json!({ "url": "https://billing.stripe.com/p/session/test_4" }));
    });
    let user = User::with_stripe_id("cus_1");

    Cashier::scope(cashier, async {
        user.billing_portal_url(None, Options::new()).await
    })
    .await
    .unwrap();

    mock.assert();
}

#[tokio::test]
async fn billing_portal_url_requires_stripe_id() {
    let (_server, _store, cashier) = setup().await;
    let user = User::ada();

    let error = Cashier::scope(cashier, async {
        user.billing_portal_url(None, Options::new()).await
    })
    .await
    .unwrap_err();

    assert!(matches!(error, Error::InvalidCustomer { .. }));
}

#[tokio::test]
async fn a_customer_id_with_a_slash_stays_in_one_path_segment() {
    let (server, _store, cashier) = setup().await;
    let encoded = server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus%2Fx");
        then.status(200).body(customer_json("cus_1"));
    });
    let split = server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus/x");
        then.status(200).body(customer_json("cus_2"));
    });
    let user = User::with_stripe_id("cus/x");

    let customer = Cashier::scope(cashier, async { user.as_stripe_customer(&[]).await })
        .await
        .unwrap();

    assert_eq!(customer.id.as_str(), "cus_1");
    encoded.assert();
    split.assert_calls(0);
}

#[tokio::test]
async fn a_blank_or_dot_segment_customer_id_is_invalid_before_any_request() {
    let (server, _store, cashier) = setup().await;
    let any_request = server.mock(|when, then| {
        when.any_request();
        then.status(200).body(customer_json("cus_1"));
    });

    for blank in ["", "  ", "\t\n", ".", ".."] {
        let user = User::with_stripe_id(blank);
        let (retrieved, updated, synced, portal) = Cashier::scope(cashier.clone(), async {
            (
                user.as_stripe_customer(&[]).await,
                user.update_stripe_customer(opts!({ "description": "x" }))
                    .await,
                user.sync_stripe_customer_details().await,
                user.billing_portal_url(None, Options::new()).await,
            )
        })
        .await;

        assert!(matches!(retrieved, Err(Error::InvalidCustomer { .. })));
        assert!(matches!(updated, Err(Error::InvalidCustomer { .. })));
        assert!(matches!(synced, Err(Error::InvalidCustomer { .. })));
        assert!(matches!(portal, Err(Error::InvalidCustomer { .. })));
    }

    any_request.assert_calls(0);
}

/// Compiles only when the futures are `Send` for every `Billable`, so a
/// handler or a spawned task can hold them.
fn futures_are_send<B: Billable + 'static>(billable: &mut B) {
    fn assert_send<T: Send>(_: T) {}
    assert_send(billable.create_as_stripe_customer(Options::new()));
    assert_send(billable.create_or_get_stripe_customer(Options::new()));
    assert_send(billable.update_or_create_stripe_customer(Options::new()));
    assert_send(billable.sync_or_create_stripe_customer(Options::new()));
}

fn read_only_futures_are_send<B: Billable + 'static>(billable: &B) {
    fn assert_send<T: Send>(_: T) {}
    assert_send(billable.update_stripe_customer(Options::new()));
    assert_send(billable.as_stripe_customer(&[]));
    assert_send(billable.sync_stripe_customer_details());
    assert_send(billable.billing_portal_url(None, Options::new()));
}

#[test]
fn futures_of_a_generic_billable_are_send() {
    let mut user = User::ada();
    futures_are_send(&mut user);
    read_only_futures_are_send(&user);
}
