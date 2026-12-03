//! Tests for `#[derive(Billable)]`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use cashier::prelude::*;
use chrono::{DateTime, TimeZone, Utc};

#[derive(Billable)]
struct User {
    id: i64,
    name: String,
    email: Option<String>,
    phone: Option<String>,
    stripe_id: Option<String>,
    pm_type: Option<String>,
    pm_last_four: Option<String>,
    trial_ends_at: Option<DateTime<Utc>>,
}

impl User {
    fn ada() -> Self {
        Self {
            id: 7,
            name: "Ada Lovelace".to_owned(),
            email: Some("ada@example.com".to_owned()),
            phone: None,
            stripe_id: Some("cus_7".to_owned()),
            pm_type: None,
            pm_last_four: None,
            trial_ends_at: None,
        }
    }
}

#[derive(Billable)]
struct Team {
    #[billable(id)]
    team_id: uuid::Uuid,
    stripe_id: Option<String>,
}

#[derive(Billable)]
struct Minimal {
    id: i32,
    stripe_id: Option<String>,
}

#[derive(Billable)]
struct Member {
    id: u32,
    name: Option<String>,
    #[billable(name)]
    display_name: String,
    #[billable(email)]
    contact: String,
    #[billable(phone)]
    mobile: Option<String>,
    stripe_id: Option<String>,
}

mod renamed {
    pub use cashier as billing;
}

#[derive(Billable)]
#[billable(crate = "renamed::billing")]
struct Renamed {
    id: i64,
    stripe_id: Option<String>,
}

#[test]
fn derive_reads_id_and_stripe_id() {
    let mut user = User::ada();

    assert_eq!(user.billable_id(), BillableId::Int(7));
    assert_eq!(user.stripe_id(), Some("cus_7"));

    user.set_stripe_id(Some("cus_8".to_owned()));
    assert_eq!(user.stripe_id.as_deref(), Some("cus_8"));
    user.set_stripe_id(None);
    assert!(!user.has_stripe_id());
}

#[test]
fn derive_maps_name_email_phone_from_string_and_option_fields() {
    let user = User::ada();

    assert_eq!(user.stripe_name().as_deref(), Some("Ada Lovelace"));
    assert_eq!(user.stripe_email().as_deref(), Some("ada@example.com"));
    assert_eq!(user.stripe_phone(), None);
}

#[test]
fn derive_uses_marked_id_field() {
    let id = uuid::Uuid::new_v4();
    let team = Team {
        team_id: id,
        stripe_id: None,
    };

    assert_eq!(team.billable_id(), BillableId::Uuid(id));
}

#[test]
fn derive_picks_up_payment_method_and_trial_columns() {
    let mut user = User::ada();
    let trial_end = Utc.with_ymd_and_hms(2026, 12, 24, 9, 0, 0).unwrap();

    user.set_pm_type(Some("visa".to_owned()));
    user.set_pm_last_four(Some("4242".to_owned()));
    user.set_trial_ends_at(Some(trial_end));

    assert_eq!(user.pm_type.as_deref(), Some("visa"));
    assert_eq!(user.pm_last_four.as_deref(), Some("4242"));
    assert_eq!(user.trial_ends_at, Some(trial_end));
    assert_eq!(user.pm_type(), Some("visa"));
    assert_eq!(user.pm_last_four(), Some("4242"));
    assert_eq!(Billable::trial_ends_at(&user), Some(trial_end));
}

#[test]
fn derive_without_optional_columns_uses_defaults() {
    let mut minimal = Minimal {
        id: 3,
        stripe_id: None,
    };

    minimal.set_pm_type(Some("visa".to_owned()));
    minimal.set_trial_ends_at(Some(Utc::now()));

    assert_eq!(minimal.billable_id(), BillableId::Int(3));
    assert_eq!(minimal.pm_type(), None);
    assert_eq!(minimal.pm_last_four(), None);
    assert_eq!(minimal.trial_ends_at(), None);
    assert_eq!(minimal.stripe_name(), None);
    assert_eq!(minimal.stripe_email(), None);
    assert_eq!(minimal.tax_rates(), Vec::<String>::new());
    assert_eq!(minimal.price_tax_rates().len(), 0);
}

#[test]
fn field_attributes_choose_other_fields() {
    let member = Member {
        id: 9,
        name: Some("Ignored".to_owned()),
        display_name: "Ferrolo".to_owned(),
        contact: "billing@example.com".to_owned(),
        mobile: Some("+441234567890".to_owned()),
        stripe_id: None,
    };

    assert_eq!(member.billable_id(), BillableId::Int(9));
    assert_eq!(member.stripe_name().as_deref(), Some("Ferrolo"));
    assert_ne!(member.stripe_name(), member.name);
    assert_eq!(
        member.stripe_email().as_deref(),
        Some("billing@example.com")
    );
    assert_eq!(member.stripe_phone().as_deref(), Some("+441234567890"));
}

#[test]
fn crate_attribute_names_a_renamed_dependency() {
    let renamed = Renamed {
        id: 5,
        stripe_id: Some("cus_5".to_owned()),
    };

    assert_eq!(renamed.billable_id(), BillableId::Int(5));
    assert_eq!(renamed.stripe_id(), Some("cus_5"));
}

#[test]
fn invalid_input_fails_to_compile() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}
