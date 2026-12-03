//! Customer and tax ID tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root (two directories above `crates/cashier`), then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_customer -- --ignored
//! ```
//!
//! The tests refuse to run with a live mode key. Each test creates its own
//! Stripe customer and deletes it when the test passes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::path::Path;
use std::sync::Arc;

use cashier::{
    Address, Billable, Cashier, CashierConfig, ManagesCustomer, Options, StripeMethod, opts,
    store::{BillableId, MemoryStore},
};
use stripe_shared::DeletedCustomer;

/// A billable whose name, email address and phone number the tests change.
struct Account {
    name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    stripe_id: Option<String>,
}

impl Account {
    /// Ada Lovelace, with no phone number and no Stripe customer.
    fn ada() -> Self {
        Self {
            name: Some("Ada Lovelace".to_owned()),
            email: Some("ada@example.com".to_owned()),
            phone: None,
            stripe_id: None,
        }
    }
}

impl Billable for Account {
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
        self.name.clone()
    }

    fn stripe_email(&self) -> Option<String> {
        self.email.clone()
    }

    fn stripe_phone(&self) -> Option<String> {
        self.phone.clone()
    }

    fn stripe_address(&self) -> Option<Address> {
        Some(Address {
            line1: Some("Main Str. 1".to_owned()),
            city: Some("Little Rock".to_owned()),
            postal_code: Some("72201".to_owned()),
            country: Some("US".to_owned()),
            ..Address::default()
        })
    }
}

/// Loads `.env.test` from the workspace root, two directories above this
/// crate's `Cargo.toml`, when the file exists. Variables that are already set
/// keep their value.
fn load_env_file() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env.test");
    if file.is_file() {
        dotenvy::from_path(&file)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
    }
}

/// A `Cashier` for the Stripe test mode account, with an in-memory store that
/// holds billable 1. Panics before any request when the key is not a test
/// mode key.
fn live_cashier() -> Arc<Cashier> {
    load_env_file();
    let config = CashierConfig::from_env().expect("STRIPE_SECRET must be set");
    assert!(
        config.secret().starts_with("sk_test_") || config.secret().starts_with("rk_test_"),
        "STRIPE_SECRET must be a test mode key that starts with sk_test_ or rk_test_"
    );
    let store = MemoryStore::default();
    store.insert_billable(1);
    Arc::new(Cashier::new(config, store).expect("the Stripe client must build"))
}

/// Deletes a Stripe customer that a test created.
async fn delete_customer(cashier: &Cashier, id: &str) {
    cashier
        .request::<DeletedCustomer>(
            StripeMethod::Delete,
            &format!("/customers/{id}"),
            &Options::new(),
        )
        .await
        .expect("the test customer must be deleted");
}

/// The part of a billing portal configuration that the tests read.
#[derive(miniserde::Deserialize)]
struct PortalConfiguration {
    id: String,
}

/// A page of billing portal configurations.
#[derive(miniserde::Deserialize)]
struct PortalConfigurations {
    data: Vec<PortalConfiguration>,
}

/// The ID of an active billing portal configuration. Creates one when the
/// account has none.
async fn portal_configuration_id(cashier: &Cashier) -> String {
    let list: PortalConfigurations = cashier
        .request(
            StripeMethod::Get,
            "/billing_portal/configurations",
            &opts!({ "active": true, "limit": 1 }),
        )
        .await
        .expect("the portal configurations must be listed");
    if let Some(existing) = list.data.into_iter().next() {
        return existing.id;
    }

    let created: PortalConfiguration = cashier
        .request(
            StripeMethod::Post,
            "/billing_portal/configurations",
            &opts!({
                "business_profile": { "headline": "Manage your billing" },
                "features": { "invoice_history": { "enabled": true } },
            }),
        )
        .await
        .expect("the portal configuration must be created");
    created.id
}

/// Asserts the street line, city and postal code of the Stripe customer.
fn assert_address(customer: &stripe_shared::Customer, line1: &str, city: &str, postal_code: &str) {
    let address = customer
        .address
        .as_ref()
        .expect("the Stripe customer must have an address");
    assert_eq!(address.line1.as_deref(), Some(line1));
    assert_eq!(address.city.as_deref(), Some(city));
    assert_eq!(address.postal_code.as_deref(), Some(postal_code));
}

/// Asserts the address that `Account` sends to Stripe.
fn assert_account_address(customer: &stripe_shared::Customer) {
    assert_address(customer, "Main Str. 1", "Little Rock", "72201");
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customers_in_stripe_can_be_updated() {
    let cashier = live_cashier();
    let mut account = Account::ada();

    let customer = Cashier::scope(cashier.clone(), async {
        let created = account
            .create_as_stripe_customer(Options::new())
            .await
            .expect("the Stripe customer must be created");
        assert_account_address(&created);

        account
            .update_stripe_customer(opts!({
                "description": "Analytical engine customer",
                "address": {
                    "line1": "Second Str. 2",
                    "city": "Fayetteville",
                    "postal_code": "72701",
                },
            }))
            .await
            .expect("the Stripe customer must be updated")
    })
    .await;

    assert_address(&customer, "Second Str. 2", "Fayetteville", "72701");
    assert_eq!(
        customer.description.as_deref(),
        Some("Analytical engine customer")
    );
    delete_customer(
        &cashier,
        account.stripe_id().expect("the billable has an ID"),
    )
    .await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customers_in_stripe_can_be_created_or_updated() {
    let cashier = live_cashier();
    let mut account = Account::ada();

    let (created, updated) = Cashier::scope(cashier.clone(), async {
        let created = account
            .update_or_create_stripe_customer(opts!({ "description": "First description" }))
            .await
            .expect("the Stripe customer must be created");
        let updated = account
            .update_or_create_stripe_customer(opts!({ "description": "Second description" }))
            .await
            .expect("the Stripe customer must be updated");
        (created, updated)
    })
    .await;

    assert_account_address(&created);
    assert_eq!(created.description.as_deref(), Some("First description"));
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.description.as_deref(), Some("Second description"));
    delete_customer(&cashier, created.id.as_str()).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_details_can_be_synced_with_stripe() {
    let cashier = live_cashier();
    let mut account = Account::ada();

    let customer = Cashier::scope(cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .expect("the Stripe customer must be created");

        account.name = Some("Grace Hopper".to_owned());
        account.email = Some("grace@example.com".to_owned());
        account.phone = Some("+44 20 7946 0000".to_owned());
        account
            .sync_stripe_customer_details()
            .await
            .expect("the details must be synced")
    })
    .await;

    assert_eq!(customer.name.as_deref(), Some("Grace Hopper"));
    assert_eq!(customer.email.as_deref(), Some("grace@example.com"));
    assert_eq!(customer.phone.as_deref(), Some("+44 20 7946 0000"));
    assert_account_address(&customer);
    delete_customer(&cashier, customer.id.as_str()).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customer_details_can_be_synced_or_created_with_stripe() {
    let cashier = live_cashier();
    let mut account = Account::ada();

    let (created, synced) = Cashier::scope(cashier.clone(), async {
        let created = account
            .sync_or_create_stripe_customer(opts!({ "description": "First description" }))
            .await
            .expect("the Stripe customer must be created");

        account.name = Some("Grace Hopper".to_owned());
        account.email = Some("grace@example.com".to_owned());
        account.phone = Some("+44 20 7946 0000".to_owned());
        let synced = account
            .sync_or_create_stripe_customer(Options::new())
            .await
            .expect("the details must be synced");
        (created, synced)
    })
    .await;

    assert_account_address(&created);
    assert_eq!(created.description.as_deref(), Some("First description"));
    assert_eq!(created.name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(created.email.as_deref(), Some("ada@example.com"));

    assert_eq!(synced.id, created.id);
    assert_eq!(synced.name.as_deref(), Some("Grace Hopper"));
    assert_eq!(synced.email.as_deref(), Some("grace@example.com"));
    assert_eq!(synced.phone.as_deref(), Some("+44 20 7946 0000"));
    assert_account_address(&synced);
    delete_customer(&cashier, created.id.as_str()).await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customers_can_generate_a_billing_portal_url() {
    let cashier = live_cashier();
    let configuration = portal_configuration_id(&cashier).await;
    let mut account = Account::ada();

    let url = Cashier::scope(cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .expect("the Stripe customer must be created");
        account
            .billing_portal_url(
                Some("https://example.com"),
                opts!({ "configuration": configuration }),
            )
            .await
            .expect("the billing portal URL must be created")
    })
    .await;

    assert!(
        url.starts_with("https://billing.stripe.com/"),
        "unexpected portal URL: {url}"
    );
    delete_customer(
        &cashier,
        account.stripe_id().expect("the billable has an ID"),
    )
    .await;
}

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn customers_can_manage_tax_ids() {
    let cashier = live_cashier();
    let mut account = Account::ada();

    Cashier::scope(cashier.clone(), async {
        account
            .create_as_stripe_customer(Options::new())
            .await
            .expect("the Stripe customer must be created");

        let tax_id = account
            .create_tax_id("eu_vat", "BE0123456789")
            .await
            .expect("the tax ID must be created");
        assert_eq!(tax_id.type_.as_str(), "eu_vat");
        assert_eq!(tax_id.value, "BE0123456789");
        assert_eq!(tax_id.country.as_deref(), Some("BE"));

        let listed = account
            .tax_ids(Options::new())
            .await
            .expect("the tax IDs must be listed");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, tax_id.id);

        let found = account
            .find_tax_id(tax_id.id.as_str())
            .await
            .expect("the tax ID must be fetched")
            .expect("the tax ID must exist");
        assert_eq!(found.type_.as_str(), "eu_vat");
        assert_eq!(found.value, "BE0123456789");

        account
            .delete_tax_id(tax_id.id.as_str())
            .await
            .expect("the tax ID must be deleted");
        assert!(
            account
                .tax_ids(Options::new())
                .await
                .expect("the tax IDs must be listed")
                .is_empty()
        );
        assert!(
            account
                .find_tax_id(tax_id.id.as_str())
                .await
                .expect("the lookup must not fail")
                .is_none()
        );
    })
    .await;

    delete_customer(
        &cashier,
        account.stripe_id().expect("the billable has an ID"),
    )
    .await;
}
