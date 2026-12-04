//! Webhook endpoint tests against the Stripe API in test mode.
//!
//! Every test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, or in the file `.env.test` in
//! the workspace root, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs --all-features --test stripe_webhook_endpoint -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod live;

use cashier::webhook::{DEFAULT_EVENTS, WebhookEndpointOptions, create_endpoint};
use cashier::{Cashier, Options, StripeMethod};
use live::Live;

#[tokio::test]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn endpoint_is_created_disabled_with_its_signing_secret() {
    let live = Live::start().await;
    let url = format!("https://example.com/stripe/webhook/{}", Live::suffix());

    let endpoint = Cashier::scope(
        live.cashier.clone(),
        create_endpoint(&WebhookEndpointOptions::new(&url).disabled()),
    )
    .await
    .unwrap();
    live.clean_up(
        StripeMethod::Delete,
        format!("/webhook_endpoints/{}", endpoint.id),
        Options::new(),
    );

    assert!(endpoint.id.starts_with("we_"));
    assert_eq!(endpoint.url, url);
    assert!(endpoint.secret.as_deref().unwrap().starts_with("whsec_"));
    assert_eq!(
        endpoint.api_version.as_deref(),
        Some(stripe_version().as_str())
    );
    // Stripe may add the legacy name of a renamed event type to the list.
    for event in DEFAULT_EVENTS {
        assert!(
            endpoint.enabled_events.iter().any(|e| e == event),
            "{event}"
        );
    }
    assert!(endpoint.disabled);

    live.finish().await;
}

fn stripe_version() -> String {
    cashier::stripe_shared::version::VERSION.as_str().to_owned()
}
