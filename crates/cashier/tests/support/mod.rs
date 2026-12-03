//! Shared helpers for the integration tests.
#![allow(dead_code, reason = "every test target uses a different part")]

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
