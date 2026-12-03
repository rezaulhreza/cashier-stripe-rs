//! Shared helpers for the integration tests.
#![allow(dead_code, reason = "every test target uses a different part")]

use cashier::{Billable, store::BillableId};

/// A minimal Stripe customer object that `stripe_shared::Customer` can decode.
pub fn customer_json(id: &str) -> String {
    serde_json::json!({
        "object": "customer",
        "id": id,
        "created": 1_700_000_000,
        "livemode": false,
    })
    .to_string()
}

/// A billable with an integer key, a name and an email address.
#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub name: Option<String>,
    pub email: Option<String>,
    pub stripe_id: Option<String>,
}

impl User {
    /// Ada Lovelace, the user with key 1 and no Stripe customer.
    pub fn ada() -> Self {
        Self {
            id: 1,
            name: Some("Ada Lovelace".to_owned()),
            email: Some("ada@example.com".to_owned()),
            stripe_id: None,
        }
    }

    /// Ada Lovelace with the given Stripe customer ID.
    pub fn with_stripe_id(stripe_id: &str) -> Self {
        Self {
            stripe_id: Some(stripe_id.to_owned()),
            ..Self::ada()
        }
    }
}

impl Billable for User {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(self.id)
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
}
