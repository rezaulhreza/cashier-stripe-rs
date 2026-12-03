//! Tests for `Options` and `format_amount`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::collections::BTreeMap;

use cashier::{
    Error, Options,
    money::{FormatOptions, format_amount},
    opts,
};

#[test]
fn formats_usd() {
    assert_eq!(
        format_amount(1000, "usd", "en", &FormatOptions::default()),
        "$10.00"
    );
}

#[test]
fn formats_without_fraction_digits() {
    // `FormatOptions` is `#[non_exhaustive]`: outside the crate, set fields on a default value.
    let mut o = FormatOptions::default();
    o.min_fraction_digits = Some(0);
    assert_eq!(format_amount(1000, "usd", "en", &o), "$10");
}

#[test]
fn min_fraction_digits_zero_trims_only_zero_fractions() {
    // `FormatOptions` is `#[non_exhaustive]`: outside the crate, set fields on a default value.
    let mut o = FormatOptions::default();
    o.min_fraction_digits = Some(0);
    assert_eq!(format_amount(1050, "usd", "en", &o), "$10.5");
}

#[test]
fn formats_negative() {
    assert_eq!(
        format_amount(-200, "usd", "en", &FormatOptions::default()),
        "-$2.00"
    );
}

#[test]
fn formats_thousands() {
    assert_eq!(
        format_amount(123_456, "usd", "en", &FormatOptions::default()),
        "$1,234.56"
    );
}

#[test]
fn formats_gbp_and_eur() {
    assert_eq!(
        format_amount(500, "gbp", "en", &FormatOptions::default()),
        "£5.00"
    );
    assert_eq!(
        format_amount(1000, "EUR", "en", &FormatOptions::default()),
        "€10.00"
    );
}

#[test]
fn formats_zero_decimal_currency() {
    assert_eq!(
        format_amount(1000, "jpy", "en", &FormatOptions::default()),
        "¥1,000"
    );
}

#[test]
fn formats_isk_and_ugx_in_whole_units() {
    // Stripe sends both as two-decimal amounts whose decimals are always 00.
    assert_eq!(
        format_amount(500, "isk", "en", &FormatOptions::default()),
        "ISK 5"
    );
    assert_eq!(
        format_amount(-123_400, "UGX", "en", &FormatOptions::default()),
        "-UGX 1,234"
    );
}

#[test]
fn isk_shows_fraction_digits_when_asked() {
    let mut o = FormatOptions::default();
    o.min_fraction_digits = Some(2);
    assert_eq!(format_amount(500, "isk", "en", &o), "ISK 5.00");
}

#[test]
fn formats_three_decimal_currency() {
    assert_eq!(
        format_amount(1_234_567, "kwd", "en", &FormatOptions::default()),
        "KWD 1,234.567"
    );
    assert_eq!(
        format_amount(5_000, "kwd", "en", &FormatOptions::default()),
        "KWD 5.000"
    );
}

#[test]
fn min_fraction_digits_above_the_exponent_pads_with_zeros() {
    let mut o = FormatOptions::default();
    o.min_fraction_digits = Some(4);
    assert_eq!(format_amount(1050, "usd", "en", &o), "$10.5000");
    o.min_fraction_digits = Some(2);
    assert_eq!(format_amount(1000, "jpy", "en", &o), "¥1,000.00");
}

#[test]
fn formats_small_and_extreme_amounts() {
    assert_eq!(
        format_amount(5, "usd", "en", &FormatOptions::default()),
        "$0.05"
    );
    assert_eq!(
        format_amount(0, "usd", "en", &FormatOptions::default()),
        "$0.00"
    );
    assert_eq!(
        format_amount(-5, "usd", "en", &FormatOptions::default()),
        "-$0.05"
    );
    assert_eq!(
        format_amount(i64::MIN, "jpy", "en", &FormatOptions::default()),
        "-¥9,223,372,036,854,775,808"
    );
}

#[test]
fn other_locales_use_en_rules() {
    assert_eq!(
        format_amount(123_456, "usd", "de", &FormatOptions::default()),
        "$1,234.56"
    );
}

#[test]
fn unknown_currency_falls_back_to_code() {
    assert_eq!(
        format_amount(1000, "xyz", "en", &FormatOptions::default()),
        "XYZ 10.00"
    );
    assert_eq!(
        format_amount(-1000, "xyz", "en", &FormatOptions::default()),
        "-XYZ 10.00"
    );
}

#[test]
fn empty_opts_macro_is_an_empty_map() {
    let o = opts!({});
    assert_eq!(o, Options::new());
    assert_eq!(o.into_iter().count(), 0);
}

#[test]
fn caller_options_win_over_defaults() {
    let merged = opts!({ "return_url": "https://app.test/x" })
        .merged_over(opts!({ "customer": "cus_1", "return_url": "https://app.test/home" }));
    assert_eq!(merged.get("return_url").unwrap(), "https://app.test/x");
    assert_eq!(merged.get("customer").unwrap(), "cus_1");
}

#[test]
fn insert_default_keeps_caller_value() {
    let mut o = opts!({ "name": "Caller" });
    o.insert_default("name", "Default");
    o.insert_default("email", "a@b.test");
    assert_eq!(o.get("name").unwrap(), "Caller");
    assert_eq!(o.get("email").unwrap(), "a@b.test");
    assert_eq!(Options::new(), Options::default());
}

#[test]
fn insert_returns_previous_value_and_contains_key_works() {
    let mut o = Options::new();
    assert!(!o.contains_key("a"));
    assert!(o.insert("a", 1).is_none());
    assert!(o.contains_key("a"));
    assert_eq!(o.insert("a", 2), Some(serde_json::json!(1)));
}

#[test]
fn iterates_entries() {
    let o = opts!({ "a": 1, "b": [1, 2] });
    let keys: Vec<String> = o.into_iter().map(|(k, _)| k).collect();
    assert_eq!(keys, vec!["a".to_owned(), "b".to_owned()]);
}

#[test]
fn try_from_serialize_accepts_struct() {
    #[derive(serde::Serialize)]
    struct Params {
        name: &'static str,
        limit: u8,
    }
    let o = Options::try_from_serialize(&Params {
        name: "Ada",
        limit: 3,
    })
    .unwrap();
    assert_eq!(o.get("name").unwrap(), "Ada");
    assert_eq!(o.get("limit").unwrap(), 3);
}

#[test]
fn try_from_serialize_rejects_non_object() {
    assert!(matches!(
        Options::try_from_serialize(&5),
        Err(Error::InvalidOptions(_))
    ));
}

#[test]
fn try_from_serialize_reports_serialize_failure() {
    // JSON object keys must be strings, so a byte-vector key fails to serialise.
    let map = BTreeMap::from([(vec![1_u8], 1_i32)]);
    assert!(matches!(
        Options::try_from_serialize(&map),
        Err(Error::InvalidOptions(_))
    ));
}
