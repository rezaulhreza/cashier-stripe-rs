//! Tests for `CashierConfig`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::collections::HashMap;
use std::time::Duration;

use cashier::{CashierConfig, Error};

fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |k| map.get(k).cloned()
}

#[test]
fn builder_uses_cashier_defaults() {
    let c = CashierConfig::builder("sk_test_123").build();
    assert_eq!(c.secret(), "sk_test_123");
    assert_eq!(c.key(), None);
    assert_eq!(c.path(), "stripe");
    assert_eq!(c.currency(), "usd");
    assert_eq!(c.currency_locale(), "en");
    assert!(c.deactivate_past_due());
    assert!(c.deactivate_incomplete());
    assert!(!c.calculate_taxes());
    assert_eq!(c.billing_portal_return_url(), None);
    assert_eq!(c.api_base(), None);
}

#[test]
fn toggles_change_the_subscription_and_tax_flags() {
    let c = CashierConfig::builder("sk")
        .keep_past_due_subscriptions_active()
        .keep_incomplete_subscriptions_active()
        .calculate_taxes()
        .build();
    assert!(!c.deactivate_past_due());
    assert!(!c.deactivate_incomplete());
    assert!(c.calculate_taxes());
}

#[test]
fn setters_override_defaults() {
    let c = CashierConfig::builder("sk")
        .key("pk_test_1")
        .path("billing")
        .currency("eur")
        .currency_locale("de")
        .billing_portal_return_url("https://example.test/account")
        .api_base("http://localhost:12111")
        .build();
    assert_eq!(c.key(), Some("pk_test_1"));
    assert_eq!(c.path(), "billing");
    assert_eq!(c.currency(), "eur");
    assert_eq!(c.currency_locale(), "de");
    assert_eq!(
        c.billing_portal_return_url(),
        Some("https://example.test/account")
    );
    assert_eq!(c.api_base(), Some("http://localhost:12111"));
}

#[test]
fn from_lookup_reads_cashier_env_names() {
    let c = CashierConfig::from_lookup(lookup(&[
        ("STRIPE_SECRET", "sk_test_9"),
        ("STRIPE_KEY", "pk_test_9"),
        ("CASHIER_PATH", "billing"),
        ("CASHIER_CURRENCY", "gbp"),
        ("CASHIER_CURRENCY_LOCALE", "en_GB"),
    ]))
    .unwrap();
    assert_eq!(c.secret(), "sk_test_9");
    assert_eq!(c.key(), Some("pk_test_9"));
    assert_eq!(c.path(), "billing");
    assert_eq!(c.currency(), "gbp");
    assert_eq!(c.currency_locale(), "en_GB");
}

#[test]
fn from_lookup_uses_defaults_for_optional_names() {
    let c = CashierConfig::from_lookup(lookup(&[("STRIPE_SECRET", "sk_test_9")])).unwrap();
    assert_eq!(c.key(), None);
    assert_eq!(c.path(), "stripe");
    assert_eq!(c.currency(), "usd");
    assert_eq!(c.currency_locale(), "en");
}

#[test]
fn from_lookup_requires_stripe_secret() {
    let err = CashierConfig::from_lookup(lookup(&[])).unwrap_err();
    assert!(matches!(err, Error::MissingConfig("STRIPE_SECRET")));
}

#[test]
fn from_lookup_rejects_a_blank_stripe_secret() {
    for secret in ["", "   ", "\t\n"] {
        let err = CashierConfig::from_lookup(lookup(&[("STRIPE_SECRET", secret)])).unwrap_err();
        assert!(
            matches!(err, Error::MissingConfig("STRIPE_SECRET")),
            "{secret:?}: {err:?}"
        );
    }
}

#[test]
fn debug_output_hides_the_secret() {
    let c = CashierConfig::builder("sk_live_supersecret")
        .format_currency_using(|amount, currency, _locale| format!("{amount} {currency}"))
        .build();
    let out = format!("{c:?}");
    assert!(!out.contains("supersecret"), "{out}");
    assert!(out.contains("sk_***"), "{out}");
    assert!(out.contains("format_currency_using: Some(..)"), "{out}");
}

#[test]
fn webhook_settings_default_to_no_secret_and_300_seconds() {
    let c = CashierConfig::builder("sk").build();
    assert_eq!(c.webhook_secret(), None);
    assert_eq!(c.webhook_tolerance(), Duration::from_secs(300));
}

#[test]
fn builder_sets_the_webhook_secret_and_tolerance() {
    let c = CashierConfig::builder("sk")
        .webhook_secret("whsec_1")
        .webhook_tolerance(Duration::from_secs(60))
        .build();
    assert_eq!(c.webhook_secret(), Some("whsec_1"));
    assert_eq!(c.webhook_tolerance(), Duration::from_secs(60));
}

#[test]
fn from_lookup_reads_the_webhook_names() {
    let c = CashierConfig::from_lookup(lookup(&[
        ("STRIPE_SECRET", "sk_test_9"),
        ("STRIPE_WEBHOOK_SECRET", "whsec_9"),
        ("STRIPE_WEBHOOK_TOLERANCE", "600"),
    ]))
    .unwrap();
    assert_eq!(c.webhook_secret(), Some("whsec_9"));
    assert_eq!(c.webhook_tolerance(), Duration::from_secs(600));
}

#[test]
fn from_lookup_treats_a_blank_webhook_secret_as_unset() {
    let c = CashierConfig::from_lookup(lookup(&[
        ("STRIPE_SECRET", "sk_test_9"),
        ("STRIPE_WEBHOOK_SECRET", "  "),
    ]))
    .unwrap();
    assert_eq!(c.webhook_secret(), None);
}

#[test]
fn from_lookup_rejects_a_tolerance_that_is_not_whole_seconds() {
    for value in ["soon", "-5", "1.5"] {
        let err = CashierConfig::from_lookup(lookup(&[
            ("STRIPE_SECRET", "sk_test_9"),
            ("STRIPE_WEBHOOK_TOLERANCE", value),
        ]))
        .unwrap_err();
        assert!(
            matches!(&err, Error::InvalidConfig { name: "STRIPE_WEBHOOK_TOLERANCE", value: v } if v == value),
            "{value:?}: {err:?}"
        );
    }
}

#[test]
fn debug_output_hides_the_webhook_secret_and_lists_handlers() {
    let c = CashierConfig::builder("sk")
        .webhook_secret("whsec_supersecret")
        .webhook_handler("charge.succeeded", |_event: serde_json::Value| async {
            Ok(())
        })
        .build();
    let out = format!("{c:?}");
    assert!(!out.contains("supersecret"), "{out}");
    assert!(out.contains("whsec_***"), "{out}");
    assert!(
        out.contains("webhook_handlers: [\"charge.succeeded\"]"),
        "{out}"
    );
}
