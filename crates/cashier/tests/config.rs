//! Tests for `CashierConfig`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::collections::HashMap;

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
