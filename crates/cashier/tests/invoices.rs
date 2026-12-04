//! Tests for invoices: the `Invoice`, `InvoiceLineItem`, `InvoicePayment`
//! and `Tax` values, `ManagesInvoices`, and the invoice methods of
//! `Subscription`. The request tests run against a mock Stripe server and a
//! `MemoryStore`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::{MemoryStore, Store as _};
use cashier::stripe_shared::SubscriptionStatus;
use cashier::testing::fake_cashier;
use cashier::{
    CashierConfig, Discount, Error, IncompletePaymentKind, InvoiceLineItem, InvoicePayment, Tax,
    opts,
};
use httpmock::{
    Method::{DELETE, GET, POST},
    MockServer,
};
use serde_json::{Value, json};
use support::{
    StripeItem, User, coupon_value, discount_value, invoice_item_json, invoice_value, line_value,
    list_json, new_subscription, payment_intent_json, subscription_value, tax_rate_value,
    tax_value,
};

fn decode<T: cashier::miniserde::Deserialize>(value: &Value) -> T {
    cashier::miniserde::json::from_str(&value.to_string()).unwrap()
}

/// An invoice of `foo` with `changes` applied.
fn invoice(changes: &Value) -> Invoice {
    let mut value = invoice_value(Some("in_1"), "foo", "draft");
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    Invoice::new(&User::with_stripe_id("foo"), decode(&value)).unwrap()
}

fn line(changes: &Value) -> InvoiceLineItem {
    let mut value = line_value("il_1", 1000);
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    InvoiceLineItem::new(decode(&value))
}

fn setup(server: &MockServer) -> (MemoryStore, Arc<Cashier>) {
    let store = MemoryStore::default();
    store.insert_billable(1);
    let cashier = fake_cashier(&server.base_url(), store.clone());
    (store, cashier)
}

fn customer() -> User {
    User::with_stripe_id("cus_123")
}

fn invoice_json(id: &str, status: &str) -> String {
    invoice_value(Some(id), "cus_123", status).to_string()
}

fn mock_customer(server: &MockServer, currency: Option<&str>) {
    let body = json!({
        "object": "customer",
        "id": "cus_123",
        "created": 1_700_000_000,
        "livemode": false,
        "currency": currency,
    })
    .to_string();
    server.mock(|when, then| {
        when.method(GET).path("/v1/customers/cus_123");
        then.status(200).body(body);
    });
}

// The values of an invoice, read without requests.

#[test]
fn date_is_the_creation_time() {
    let invoice = invoice(&json!({ "created": 1_600_000_000, "due_date": 1_600_086_400 }));
    assert_eq!(invoice.date().timestamp(), 1_600_000_000);
    assert_eq!(
        invoice.due_date().map(|due| due.timestamp()),
        Some(1_600_086_400)
    );
}

#[test]
fn real_total_ignores_the_starting_balance() {
    let invoice = invoice(&json!({ "total": 1000, "starting_balance": -450 }));
    assert_eq!(invoice.real_total(), "$10.00");
    assert_eq!(invoice.raw_real_total(), 1000);
}

#[test]
fn total_is_lower_after_a_starting_credit() {
    let invoice = invoice(&json!({ "total": 1000, "starting_balance": -450 }));
    assert_eq!(invoice.total(), "$5.50");
    assert_eq!(invoice.raw_total(), 550);
}

#[test]
fn subtotal_and_amounts_are_formatted() {
    let invoice = invoice(&json!({ "subtotal": 500, "amount_due": 300, "amount_paid": 200 }));
    assert_eq!(invoice.subtotal(), "$5.00");
    assert_eq!(invoice.amount_due(), "$3.00");
    assert_eq!(invoice.raw_amount_due(), 300);
    assert_eq!(invoice.amount_paid(), "$2.00");
    assert_eq!(invoice.raw_amount_paid(), 200);
}

#[test]
fn starting_balance_counts_only_a_credit() {
    assert!(invoice(&json!({ "starting_balance": -450 })).has_starting_balance());
    assert!(!invoice(&json!({ "starting_balance": 0 })).has_starting_balance());
    let invoice = invoice(&json!({ "starting_balance": -450 }));
    assert_eq!(invoice.starting_balance(), "-$4.50");
    assert_eq!(invoice.raw_starting_balance(), -450);
}

#[test]
fn ending_balance_is_read_when_finalized() {
    let invoice_with = invoice(&json!({ "ending_balance": -450 }));
    assert!(invoice_with.has_ending_balance());
    assert_eq!(invoice_with.ending_balance(), "-$4.50");
    assert_eq!(invoice_with.raw_ending_balance(), -450);
    let draft = invoice(&json!({}));
    assert!(!draft.has_ending_balance());
    assert_eq!(draft.raw_ending_balance(), 0);
}

#[test]
fn applied_balance_is_the_credit_used() {
    let invoice_used = invoice(&json!({ "starting_balance": -500, "ending_balance": -350 }));
    assert!(invoice_used.has_applied_balance());
    assert_eq!(invoice_used.applied_balance(), "-$1.50");
    assert_eq!(invoice_used.raw_applied_balance(), -150);

    let depleted = invoice(&json!({ "starting_balance": -500, "ending_balance": 0 }));
    assert!(depleted.has_applied_balance());
    assert_eq!(depleted.applied_balance(), "-$5.00");
    assert_eq!(depleted.raw_applied_balance(), -500);
}

#[test]
fn discount_amounts_are_summed_and_found_by_discount() {
    let foo = discount_value("foo", "co_1".into(), None);
    let bar = discount_value("bar", "co_2".into(), None);
    let invoice = invoice(&json!({
        "discounts": [foo, bar],
        "total_discount_amounts": [
            { "amount": 50, "discount": "foo" },
            { "amount": 100, "discount": discount_value("bar", "co_2".into(), None) },
        ],
    }));
    let discount = |id: &str| Discount::new(decode(&discount_value(id, "co_1".into(), None)));

    assert!(invoice.has_discount());
    assert_eq!(invoice.raw_discount(), 150);
    assert_eq!(invoice.discount(), "$1.50");
    assert_eq!(invoice.raw_discount_for(&discount("foo")), Some(50));
    assert_eq!(invoice.raw_discount_for(&discount("bar")), Some(100));
    assert_eq!(
        invoice.discount_for(&discount("foo")).as_deref(),
        Some("$0.50")
    );
    assert_eq!(invoice.raw_discount_for(&discount("baz")), None);
    assert!(!self::invoice(&json!({})).has_discount());
}

#[test]
fn tax_is_the_sum_of_the_total_taxes() {
    let taxed = invoice(&json!({
        "total_taxes": [
            tax_value(30, "txr_1".into(), "exclusive", 100),
            tax_value(20, "txr_2".into(), "exclusive", 100),
        ],
    }));
    assert_eq!(taxed.tax(), "$0.50");
    assert_eq!(invoice(&json!({ "total_taxes": [] })).tax(), "$0.00");
}

#[test]
fn tax_exemption_reads_the_customer_tax_exempt_field() {
    let exempt = invoice(&json!({ "customer_tax_exempt": "exempt" }));
    assert!(exempt.is_tax_exempt());
    assert!(!exempt.is_not_tax_exempt());
    assert!(!exempt.reverse_charge_applies());
    assert!(invoice(&json!({ "customer_tax_exempt": "reverse" })).reverse_charge_applies());
    assert!(invoice(&json!({ "customer_tax_exempt": "none" })).is_not_tax_exempt());
}

#[test]
fn collection_method_and_status_predicates() {
    let paid = invoice(&json!({ "status": "paid", "collection_method": "send_invoice" }));
    assert!(paid.is_paid());
    assert!(paid.sends_invoice());
    assert!(!paid.charges_automatically());
    assert!(invoice(&json!({ "status": "open" })).is_open());
    assert!(invoice(&json!({ "status": "draft" })).is_draft());
    assert!(invoice(&json!({ "status": "void" })).is_void());
    assert!(invoice(&json!({ "status": "uncollectible" })).is_uncollectible());
}

#[test]
fn subscription_parent_gives_the_subscription_id() {
    let invoice = invoice(&json!({
        "parent": {
            "type": "subscription_details",
            "subscription_details": { "subscription": "sub_1", "subscription_proration_date": 1_700_000_100 },
        },
        "confirmation_secret": { "client_secret": "in_secret", "type": "payment_intent" },
    }));
    assert_eq!(invoice.subscription_id(), Some("sub_1"));
    assert_eq!(invoice.quote_id(), None);
    assert_eq!(
        invoice
            .subscription_proration_date()
            .map(|date| date.timestamp()),
        Some(1_700_000_100)
    );
    assert_eq!(invoice.confirmation_secret(), Some("in_secret"));
}

#[test]
fn invoice_of_another_customer_is_rejected() {
    let value = invoice_value(Some("in_1"), "cus_other", "paid");

    let result = Invoice::new(&User::with_stripe_id("cus_123"), decode(&value));

    assert!(matches!(
        result,
        Err(Error::NotOwned { kind: "invoice", ref id, ref customer }) if id == "in_1" && customer == "cus_123"
    ));
}

// Line items.

#[test]
fn inclusive_tax_percentage_sums_the_inclusive_rates() {
    let item = line(&json!({ "taxes": [
        tax_value(100, tax_rate_value("txr_1", 5.24, true), "inclusive", 0),
        tax_value(200, tax_rate_value("txr_2", 15.92, true), "inclusive", 0),
        tax_value(300, tax_rate_value("txr_3", 21.12, false), "exclusive", 0),
    ] }));

    assert!((item.inclusive_tax_percentage() - 21.16).abs() < 1e-9);
    assert!(item.has_both_inclusive_and_exclusive_tax());
}

#[test]
fn exclusive_tax_percentage_sums_the_exclusive_rates() {
    let item = line(&json!({ "taxes": [
        tax_value(100, tax_rate_value("txr_1", 5.54, true), "inclusive", 0),
        tax_value(200, tax_rate_value("txr_2", 15.28, false), "exclusive", 0),
        tax_value(300, tax_rate_value("txr_3", 21.85, false), "exclusive", 0),
    ] }));

    assert!((item.exclusive_tax_percentage() - 37.13).abs() < 1e-9);
    assert_eq!(item.total_tax_amount(), 600);
    assert_eq!(item.tax_rate_details().len(), 3);
}

#[test]
fn unexpanded_tax_rates_count_as_absent() {
    let item = line(&json!({ "taxes": [tax_value(100, "txr_1".into(), "inclusive", 0)] }));
    assert!(item.has_tax_rates());
    assert!(item.tax_rate_details().is_empty());
    assert!(item.inclusive_tax_percentage().abs() < f64::EPSILON);
}

#[test]
fn unit_amount_excluding_tax_without_taxes_is_the_unit_amount() {
    let item = line(&json!({
        "taxes": [],
        "pricing": { "type": "price_details", "unit_amount_decimal": "1000" },
    }));
    assert_eq!(item.unit_amount(), Some(1000));
    assert_eq!(item.formatted_unit_amount(), "$10.00");
    assert_eq!(item.unit_amount_excluding_tax(), "$10.00");
}

#[test]
fn unit_amount_excluding_inclusive_tax_is_the_taxable_amount() {
    let item = line(&json!({ "taxes": [tax_value(9, "txr_test".into(), "inclusive", 91)] }));
    assert_eq!(item.unit_amount_excluding_tax(), "$0.91");
}

#[test]
fn unit_amount_excluding_exclusive_tax_is_the_unit_amount() {
    let item = line(&json!({
        "taxes": [tax_value(200, "txr_test".into(), "exclusive", 1000)],
        "pricing": { "type": "price_details", "unit_amount_decimal": "1000" },
    }));
    assert_eq!(item.unit_amount_excluding_tax(), "$10.00");
}

#[test]
fn unit_amount_excluding_inclusive_tax_divides_by_the_quantity() {
    let item = line(&json!({
        "quantity": 2,
        "taxes": [tax_value(18, "txr_test".into(), "inclusive", 182)],
    }));
    assert_eq!(item.unit_amount_excluding_tax(), "$0.91");
}

#[test]
fn price_is_read_when_expanded() {
    let mut price = support::price_json("price_test", "prod_1", None);
    price["tax_behavior"] = "exclusive".into();
    let expanded = line(&json!({
        "pricing": { "type": "price_details", "price_details": { "price": price, "product": "prod_1" } },
    }));
    let id_only = line(&json!({
        "pricing": { "type": "price_details", "price_details": { "price": "price_test", "product": "prod_1" } },
    }));

    assert_eq!(expanded.price().map(|p| p.id.as_str()), Some("price_test"));
    assert_eq!(expanded.tax_behavior(), Some("exclusive"));
    assert_eq!(id_only.price_id(), Some("price_test"));
    assert!(id_only.price().is_none());
}

#[test]
fn parent_tells_invoice_items_from_subscription_items() {
    let item = line(&json!({}));
    assert!(item.is_invoice_item());
    assert!(!item.is_subscription());
    assert_eq!(item.invoice_item_id(), Some("ii_il_1"));
    assert!(!item.is_proration());

    let subscription = line(&json!({ "parent": {
        "type": "subscription_item_details",
        "subscription_item_details": { "subscription": "sub_1", "subscription_item": "si_1", "proration": true },
    } }));
    assert!(subscription.is_subscription());
    assert_eq!(subscription.subscription_id(), Some("sub_1"));
    assert_eq!(subscription.subscription_item_id(), Some("si_1"));
    assert!(subscription.is_proration());
    assert_eq!(subscription.invoice_item_id(), None);
}

#[test]
fn period_is_read_from_the_line() {
    let item = line(&json!({ "period": { "start": 1_700_000_000, "end": 1_700_000_000 } }));
    assert_eq!(
        item.period_start().map(|d| d.timestamp()),
        Some(1_700_000_000)
    );
    assert!(item.period_start_and_end_are_equal());
    assert_eq!(item.total(), "$10.00");
}

#[test]
fn tax_and_invoice_payment_values_are_formatted() {
    let rate: cashier::stripe_shared::TaxRate = decode(&tax_rate_value("txr_1", 20.0, true));
    let tax = Tax::new(150, "gbp", Some(rate));
    assert_eq!(tax.amount(), "£1.50");
    assert_eq!(tax.raw_amount(), 150);
    assert!(tax.is_inclusive());
    assert!(!Tax::new(150, "gbp", None).is_inclusive());

    let payment = InvoicePayment::new(decode(&invoice_payment_value(
        "inpay_1",
        Some(1000),
        "paid",
        "pi_1",
    )));
    assert_eq!(payment.amount(), "$10.00");
    assert!(payment.is_completed());
    assert_eq!(payment.payment_intent(), Some("pi_1"));
    let open = InvoicePayment::new(decode(&invoice_payment_value(
        "inpay_2", None, "open", "pi_2",
    )));
    assert_eq!(open.raw_amount(), 700);
    assert!(!open.is_completed());
}

fn invoice_payment_value(id: &str, paid: Option<i64>, status: &str, intent: &str) -> Value {
    json!({
        "object": "invoice_payment",
        "id": id,
        "amount_paid": paid,
        "amount_requested": 700,
        "created": 1_700_000_000,
        "currency": "usd",
        "invoice": "in_1",
        "is_default": true,
        "livemode": false,
        "payment": { "type": "payment_intent", "payment_intent": intent },
        "status": status,
        "status_transitions": {},
    })
}

// Tabs.

#[tokio::test]
async fn tab_sends_the_amount_the_currency_and_the_description() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("currency", "usd")
            .form_urlencoded_tuple("description", "Laracon")
            .form_urlencoded_tuple("amount", "49900");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 49900));
    });

    let item = Cashier::scope(
        cashier,
        customer().tab("Laracon", Some(49900), Options::new()),
    )
    .await
    .unwrap();

    create.assert();
    assert_eq!(item.amount, 49900);
}

#[tokio::test]
async fn tab_with_a_quantity_sends_the_unit_amount() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .form_urlencoded_tuple("unit_amount_decimal", "1000")
            .form_urlencoded_tuple("quantity", "5")
            .body_excludes("amount=");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 5000));
    });

    Cashier::scope(
        cashier,
        customer().tab("Seats", Some(1000), opts!({ "quantity": 5 })),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn tab_with_price_data_puts_the_amount_in_the_price_data() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .form_urlencoded_tuple("price_data[unit_amount_decimal]", "599")
            .form_urlencoded_tuple("price_data[currency]", "usd")
            .form_urlencoded_tuple("price_data[product]", "prod_1")
            .form_urlencoded_tuple("price_data[tax_behavior]", "exclusive");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 599));
    });

    Cashier::scope(
        cashier,
        customer().tab(
            "T-shirt",
            Some(599),
            opts!({ "price_data": { "product": "prod_1", "tax_behavior": "exclusive" } }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn tab_without_price_data_is_rejected_when_taxes_are_calculated() {
    let server = MockServer::start_async().await;
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });
    let config = CashierConfig::builder("sk_test_123")
        .api_base(server.base_url())
        .calculate_taxes()
        .build();
    let cashier = Arc::new(Cashier::new(config, MemoryStore::default()).unwrap());

    let result = Cashier::scope(
        cashier,
        User::ada().tab("Laracon", Some(100), Options::new()),
    )
    .await;

    assert!(matches!(result, Err(Error::InvalidOptions(_))));
    any.assert_calls(0);
}

#[tokio::test]
async fn tab_price_sends_the_price_and_quantity() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .form_urlencoded_tuple("pricing[price]", "price_1")
            .form_urlencoded_tuple("quantity", "2")
            .form_urlencoded_tuple("customer", "cus_123");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 998));
    });

    Cashier::scope(cashier, customer().tab_price("price_1", 2, Options::new()))
        .await
        .unwrap();

    create.assert();
}

// Creating and paying invoices.

#[tokio::test]
async fn invoice_includes_pending_items_and_pays_with_the_pay_options() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, Some("eur"));
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("currency", "eur")
            .form_urlencoded_tuple("pending_invoice_items_behavior", "include")
            .form_urlencoded_tuple("description", "March")
            .body_excludes("off_session")
            .body_excludes("automatic_tax");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    let pay = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/in_1/pay")
            .form_urlencoded_tuple("off_session", "true")
            .form_urlencoded_tuple("payment_method", "pm_1");
        then.status(200).body(invoice_json("in_1", "paid"));
    });

    let invoice = Cashier::scope(
        cashier,
        customer().invoice(
            opts!({ "description": "March", "off_session": true, "payment_method": "pm_1" }),
        ),
    )
    .await
    .unwrap();

    create.assert();
    pay.assert();
    assert!(invoice.is_paid());
    assert_eq!(invoice.owner(), &BillableId::Int(1));
}

#[tokio::test]
async fn invoice_for_creates_an_item_then_the_invoice() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, None);
    let item = server.mock(|when, then| {
        when.method(POST).path("/v1/invoiceitems");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 49900));
    });
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices")
            .form_urlencoded_tuple("currency", "usd");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/pay");
        then.status(200).body(invoice_json("in_1", "paid"));
    });

    Cashier::scope(
        cashier,
        customer().invoice_for("Laracon", 49900, Options::new(), Options::new()),
    )
    .await
    .unwrap();

    item.assert();
    create.assert();
}

#[tokio::test]
async fn invoice_price_creates_a_price_item_then_the_invoice() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, None);
    let item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .form_urlencoded_tuple("pricing[price]", "price_1");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 998));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/pay");
        then.status(200).body(invoice_json("in_1", "paid"));
    });

    Cashier::scope(
        cashier,
        customer().invoice_price("price_1", 2, Options::new(), Options::new()),
    )
    .await
    .unwrap();

    item.assert();
}

#[tokio::test]
async fn invoice_that_is_emailed_is_sent() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, None);
    let mut emailed = invoice_value(Some("in_1"), "cus_123", "draft");
    emailed["collection_method"] = "send_invoice".into();
    let emailed = emailed.to_string();
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).body(emailed);
    });
    let send = server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/send");
        then.status(200).body(invoice_json("in_1", "open"));
    });
    let pay = server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/pay");
        then.status(500);
    });

    Cashier::scope(
        cashier,
        customer().invoice(opts!({ "collection_method": "send_invoice", "days_until_due": 30 })),
    )
    .await
    .unwrap();

    send.assert();
    pay.assert_calls(0);
}

fn card_error() -> &'static str {
    r#"{"error":{"type":"card_error","code":"card_declined","message":"Your card was declined."}}"#
}

#[tokio::test]
async fn declined_invoice_payment_that_needs_an_extra_step_is_incomplete() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, None);
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/pay");
        then.status(402).body(card_error());
    });
    let mut with_payments = invoice_value(Some("in_1"), "cus_123", "open");
    with_payments["payments"] = serde_json::from_str(&list_json(
        "/v1/invoice_payments",
        &[invoice_payment_value("inpay_1", None, "open", "pi_1")],
    ))
    .unwrap();
    let with_payments = with_payments.to_string();
    let refresh = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices/in_1")
            .query_param("expand[0]", "payments");
        then.status(200).body(with_payments);
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_1");
        then.status(200)
            .body(payment_intent_json("pi_1", "requires_action"));
    });

    let result = Cashier::scope(cashier, customer().invoice(Options::new())).await;

    refresh.assert();
    assert!(matches!(
        result,
        Err(Error::IncompletePayment {
            kind: IncompletePaymentKind::PaymentActionRequired,
            ..
        })
    ));
}

#[tokio::test]
async fn declined_invoice_payment_without_payments_is_the_card_error() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, None);
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/pay");
        then.status(402).body(card_error());
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1");
        then.status(200).body(invoice_json("in_1", "open"));
    });

    let result = Cashier::scope(cashier, customer().invoice(Options::new())).await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn invoicing_needs_a_stripe_customer() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);

    let result = Cashier::scope(cashier, User::ada().invoice(Options::new())).await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
}

#[tokio::test]
async fn invoice_for_a_subscription_sends_no_currency_or_pending_items() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    mock_customer(&server, Some("usd"));
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices")
            .form_urlencoded_tuple("subscription", "sub_1")
            .body_excludes("currency")
            .body_excludes("pending_invoice_items_behavior");
        then.status(200).body(invoice_json("in_1", "draft"));
    });

    Cashier::scope(
        cashier,
        customer().create_invoice(
            opts!({ "subscription": "sub_1", "pending_invoice_items_behavior": "exclude" }),
        ),
    )
    .await
    .unwrap();

    create.assert();
}

#[tokio::test]
async fn invoices_send_automatic_tax_when_taxes_are_calculated() {
    let server = MockServer::start_async().await;
    mock_customer(&server, None);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices")
            .form_urlencoded_tuple("automatic_tax[enabled]", "true");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    let config = CashierConfig::builder("sk_test_123")
        .api_base(server.base_url())
        .calculate_taxes()
        .build();
    let cashier = Arc::new(Cashier::new(config, MemoryStore::default()).unwrap());

    Cashier::scope(cashier, customer().create_invoice(Options::new()))
        .await
        .unwrap();

    create.assert();
}

// Previews.

#[tokio::test]
async fn upcoming_invoice_previews_the_active_subscription() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    store
        .insert_subscription(&new_subscription(
            "default",
            "sub_1",
            SubscriptionStatus::Active,
        ))
        .await
        .unwrap();
    let preview = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/create_preview")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("subscription", "sub_1");
        then.status(200)
            .body(invoice_value(None, "cus_123", "draft").to_string());
    });

    let invoice = Cashier::scope(cashier, customer().upcoming_invoice(Options::new()))
        .await
        .unwrap()
        .unwrap();

    preview.assert();
    assert!(invoice.is_upcoming());
}

#[tokio::test]
async fn upcoming_invoice_keeps_the_details_of_the_options() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    store
        .insert_subscription(&new_subscription(
            "default",
            "sub_1",
            SubscriptionStatus::Active,
        ))
        .await
        .unwrap();
    let preview = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/create_preview")
            .form_urlencoded_tuple("schedule", "sub_sched_1")
            .body_excludes("subscription=");
        then.status(200)
            .body(invoice_value(None, "cus_123", "draft").to_string());
    });

    Cashier::scope(
        cashier,
        customer().upcoming_invoice(opts!({ "schedule": "sub_sched_1" })),
    )
    .await
    .unwrap();

    preview.assert();
}

#[tokio::test]
async fn upcoming_invoice_is_none_when_stripe_has_nothing_to_preview() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/create_preview");
        then.status(400).body(
            r#"{"error":{"type":"invalid_request_error","code":"invoice_upcoming_none","message":"No upcoming invoices"}}"#,
        );
    });

    let invoice = Cashier::scope(
        cashier.clone(),
        customer().upcoming_invoice(opts!({ "subscription": "sub_1" })),
    )
    .await
    .unwrap();
    let without_customer = Cashier::scope(cashier, User::ada().upcoming_invoice(Options::new()))
        .await
        .unwrap();

    assert!(invoice.is_none());
    assert!(without_customer.is_none());
}

#[tokio::test]
async fn upcoming_invoice_without_anything_to_preview_sends_nothing() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });

    let invoice = Cashier::scope(cashier, customer().upcoming_invoice(Options::new()))
        .await
        .unwrap();

    assert!(invoice.is_none());
    any.assert_calls(0);
}

#[tokio::test]
async fn upcoming_invoice_with_an_id_is_still_a_preview() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let preview = server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/create_preview");
        then.status(200)
            .body(invoice_value(Some("upcoming_in_1"), "cus_123", "draft").to_string());
    });
    let fetch = server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/upcoming_in_1");
        then.status(500);
    });
    let mut invoice = Cashier::scope(
        cashier.clone(),
        customer().upcoming_invoice(opts!({ "subscription": "sub_1" })),
    )
    .await
    .unwrap()
    .unwrap();

    let paid = Cashier::scope(cashier.clone(), invoice.pay(Options::new())).await;
    let lines = Cashier::scope(cashier.clone(), invoice.invoice_line_items(Options::new())).await;
    Cashier::scope(cashier, invoice.refresh(&[])).await.unwrap();

    assert!(
        matches!(paid, Err(Error::InvalidId { kind: "invoice", ref id }) if id == "upcoming_in_1")
    );
    assert!(lines.unwrap().is_empty());
    preview.assert_calls(2);
    fetch.assert_calls(0);
}

#[tokio::test]
async fn upcoming_invoice_returns_other_stripe_errors() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/create_preview");
        then.status(400).body(
            r#"{"error":{"type":"invalid_request_error","code":"parameter_unknown","message":"Unknown"}}"#,
        );
    });

    let result = Cashier::scope(
        cashier,
        customer().upcoming_invoice(opts!({ "subscription": "sub_1" })),
    )
    .await;

    assert!(matches!(result, Err(Error::Stripe(_))));
}

#[tokio::test]
async fn upcoming_invoice_cannot_be_changed_and_refreshes_by_previewing_again() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let preview = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/create_preview")
            .form_urlencoded_tuple("customer", "cus_123");
        then.status(200)
            .body(invoice_value(None, "cus_123", "draft").to_string());
    });
    let mut invoice = Cashier::scope(
        cashier.clone(),
        customer().upcoming_invoice(opts!({ "subscription": "sub_1" })),
    )
    .await
    .unwrap()
    .unwrap();

    let paid = Cashier::scope(cashier.clone(), invoice.pay(Options::new())).await;
    Cashier::scope(cashier, invoice.refresh(&["discounts"]))
        .await
        .unwrap();

    assert!(matches!(
        paid,
        Err(Error::InvalidId {
            kind: "invoice",
            ..
        })
    ));
    preview.assert_calls(2);
}

// Finding and listing.

#[tokio::test]
async fn find_invoice_returns_an_invoice_of_the_customer() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1");
        then.status(200).body(invoice_json("in_1", "paid"));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_missing");
        then.status(404)
            .body(r#"{"error":{"type":"invalid_request_error","message":"No such invoice"}}"#);
    });
    let user = customer();

    let found = Cashier::scope(cashier.clone(), user.find_invoice("in_1"))
        .await
        .unwrap();
    let missing = Cashier::scope(cashier.clone(), user.find_invoice("in_missing"))
        .await
        .unwrap();
    let or_fail = Cashier::scope(cashier, user.find_invoice_or_fail("in_missing")).await;

    assert_eq!(found.unwrap().id(), Some("in_1"));
    assert!(missing.is_none());
    assert!(
        matches!(or_fail, Err(Error::NotFound { kind: "invoice", ref id }) if id == "in_missing")
    );
}

#[tokio::test]
async fn find_invoice_of_another_customer_is_not_owned() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1");
        then.status(200)
            .body(invoice_value(Some("in_1"), "cus_other", "paid").to_string());
    });

    let found = Cashier::scope(cashier.clone(), customer().find_invoice("in_1")).await;
    let or_fail = Cashier::scope(cashier, customer().find_invoice_or_fail("in_1")).await;

    assert!(matches!(found, Err(Error::NotOwned { .. })));
    assert!(matches!(or_fail, Err(Error::NotOwned { .. })));
}

#[tokio::test]
async fn invoices_lists_only_paid_invoices_unless_pending_ones_are_asked_for() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices")
            .query_param("customer", "cus_123")
            .query_param("limit", "24");
        then.status(200).body(list_json(
            "/v1/invoices",
            &[
                invoice_value(Some("in_1"), "cus_123", "paid"),
                invoice_value(Some("in_2"), "cus_123", "open"),
            ],
        ));
    });
    let user = customer();

    let paid = Cashier::scope(cashier.clone(), user.invoices(Options::new()))
        .await
        .unwrap();
    let all = Cashier::scope(cashier, user.invoices_including_pending(Options::new()))
        .await
        .unwrap();

    list.assert_calls(2);
    assert_eq!(paid.len(), 1);
    assert_eq!(all.len(), 2);
}

#[tokio::test]
async fn invoices_are_empty_without_stripe_customer() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);

    let invoices = Cashier::scope(cashier, User::ada().invoices(Options::new()))
        .await
        .unwrap();

    assert!(invoices.is_empty());
}

#[tokio::test]
async fn invoice_payments_are_listed_by_invoice_or_payment_intent() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let by_invoice = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoice_payments")
            .query_param("invoice", "in_1");
        then.status(200).body(list_json(
            "/v1/invoice_payments",
            &[invoice_payment_value("inpay_1", Some(1000), "paid", "pi_1")],
        ));
    });
    let by_intent = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoice_payments")
            .query_param("payment[type]", "payment_intent")
            .query_param("payment[payment_intent]", "pi_1");
        then.status(200)
            .body(list_json("/v1/invoice_payments", &[]));
    });
    let user = customer();

    let for_invoice = Cashier::scope(cashier.clone(), user.invoice_payments_for_invoice("in_1"))
        .await
        .unwrap();
    let for_intent = Cashier::scope(cashier, user.invoice_payments_for_payment_intent("pi_1"))
        .await
        .unwrap();

    by_invoice.assert();
    by_intent.assert();
    assert_eq!(for_invoice.len(), 1);
    assert!(for_intent.is_empty());
}

// Requests of an invoice.

#[tokio::test]
async fn invoice_actions_keep_the_returned_invoice() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    for (action, status) in [
        ("finalize", "open"),
        ("send", "open"),
        ("pay", "paid"),
        ("void", "void"),
        ("mark_uncollectible", "uncollectible"),
    ] {
        let body = invoice_json("in_1", status);
        server.mock(move |when, then| {
            when.method(POST)
                .path(format!("/v1/invoices/in_1/{action}"));
            then.status(200).body(body);
        });
    }
    let delete = server.mock(|when, then| {
        when.method(DELETE).path("/v1/invoices/in_1");
        then.status(200)
            .body(r#"{"id":"in_1","object":"invoice","deleted":true}"#);
    });
    let mut invoice = Invoice::new(
        &customer(),
        decode(&invoice_value(Some("in_1"), "cus_123", "draft")),
    )
    .unwrap();

    Cashier::scope(cashier.clone(), async {
        invoice.finalize(Options::new()).await.unwrap();
        assert!(invoice.is_open());
        invoice.send(Options::new()).await.unwrap();
        invoice.pay(Options::new()).await.unwrap();
        assert!(invoice.is_paid());
        invoice.void(Options::new()).await.unwrap();
        assert!(invoice.is_void());
        invoice.mark_uncollectible(Options::new()).await.unwrap();
        assert!(invoice.is_uncollectible());
        invoice.delete(Options::new()).await.unwrap();
    })
    .await;

    delete.assert();
}

#[tokio::test]
async fn line_items_are_fetched_with_tax_rates_and_prices_expanded() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let lines = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices/in_1/lines")
            .query_param("limit", "5")
            .query_param("expand[0]", "data.discounts")
            .query_param("expand[1]", "data.taxes.tax_rate_details.tax_rate")
            .query_param("expand[2]", "data.pricing.price_details.price");
        then.status(200).body(list_json(
            "/v1/invoices/in_1/lines",
            &[line_value("il_1", 1000)],
        ));
    });
    let invoice = Invoice::new(
        &customer(),
        decode(&invoice_value(Some("in_1"), "cus_123", "paid")),
    )
    .unwrap();

    let items = Cashier::scope(
        cashier.clone(),
        invoice.invoice_line_items(opts!({ "limit": 5, "expand": ["data.discounts"] })),
    )
    .await
    .unwrap();
    let invoice_items = Cashier::scope(cashier.clone(), invoice.invoice_items()).await;
    let has_tax = Cashier::scope(cashier, invoice.has_tax()).await;

    lines.assert();
    assert_eq!(items.len(), 1);
    // The other calls send no limit, so they do not match the mock.
    assert!(invoice_items.is_err());
    assert!(has_tax.is_err());
}

#[tokio::test]
async fn line_item_filters_split_invoice_items_and_subscriptions() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let mut subscription_line = line_value("il_2", 500);
    subscription_line["parent"] = json!({
        "type": "subscription_item_details",
        "subscription_item_details": { "subscription": "sub_1", "subscription_item": "si_1", "proration": false },
    });
    subscription_line["taxes"] = json!([tax_value(50, "txr_1".into(), "exclusive", 500)]);
    let body = list_json(
        "/v1/invoices/in_1/lines",
        &[line_value("il_1", 1000), subscription_line],
    );
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1/lines");
        then.status(200).body(body);
    });
    let invoice = Invoice::new(
        &customer(),
        decode(&invoice_value(Some("in_1"), "cus_123", "paid")),
    )
    .unwrap();

    let invoice_items = Cashier::scope(cashier.clone(), invoice.invoice_items())
        .await
        .unwrap();
    let subscriptions = Cashier::scope(cashier.clone(), invoice.subscriptions())
        .await
        .unwrap();
    let has_tax = Cashier::scope(cashier, invoice.has_tax()).await.unwrap();

    assert_eq!(invoice_items.len(), 1);
    assert_eq!(subscriptions.len(), 1);
    assert!(has_tax);
}

#[tokio::test]
async fn taxes_fetch_each_tax_rate_that_is_an_id_once() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let fetch = server.mock(|when, then| {
        when.method(GET).path("/v1/tax_rates/txr_1");
        then.status(200)
            .body(tax_rate_value("txr_1", 20.0, true).to_string());
    });
    let invoice = invoice_owned_by_customer(&json!({
        "total_taxes": [
            tax_value(100, "txr_1".into(), "inclusive", 500),
            tax_value(50, "txr_1".into(), "inclusive", 250),
            tax_value(30, tax_rate_value("txr_2", 5.0, false), "exclusive", 600),
        ],
    }));

    let taxes = Cashier::scope(cashier, invoice.taxes()).await.unwrap();

    fetch.assert_calls(1);
    assert_eq!(taxes.len(), 3);
    assert!(taxes[0].is_inclusive());
    assert!(!taxes[2].is_inclusive());
    assert_eq!(taxes[1].amount(), "$0.50");
}

fn invoice_owned_by_customer(changes: &Value) -> Invoice {
    let mut value = invoice_value(Some("in_1"), "cus_123", "paid");
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    Invoice::new(&customer(), decode(&value)).unwrap()
}

#[tokio::test]
async fn discounts_that_are_ids_are_fetched_expanded() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let mut expanded = invoice_value(Some("in_1"), "cus_123", "paid");
    expanded["discounts"] = json!([discount_value(
        "di_1",
        coupon_value("co_1", Some(10.0), None),
        None
    )]);
    let expanded = expanded.to_string();
    let fetch = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices/in_1")
            .query_param("expand[0]", "discounts");
        then.status(200).body(expanded);
    });
    let with_ids = invoice_owned_by_customer(&json!({ "discounts": ["di_1"] }));
    let with_objects = invoice_owned_by_customer(&json!({
        "discounts": [discount_value("di_2", "co_1".into(), None)],
    }));

    let fetched = Cashier::scope(cashier.clone(), with_ids.discounts())
        .await
        .unwrap();
    let held = Cashier::scope(cashier, with_objects.discounts())
        .await
        .unwrap();

    fetch.assert_calls(1);
    assert_eq!(fetched[0].id(), "di_1");
    assert_eq!(held[0].id(), "di_2");
}

#[tokio::test]
async fn payments_use_the_expanded_list_or_ask_stripe() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let listed = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoice_payments")
            .query_param("invoice", "in_1");
        then.status(200).body(list_json(
            "/v1/invoice_payments",
            &[invoice_payment_value("inpay_1", Some(1000), "paid", "pi_1")],
        ));
    });
    let plain = invoice_owned_by_customer(&json!({}));
    let expanded = invoice_owned_by_customer(&json!({
        "payments": serde_json::from_str::<Value>(&list_json(
            "/v1/invoice_payments",
            &[invoice_payment_value("inpay_2", Some(500), "paid", "pi_2")],
        ))
        .unwrap(),
    }));

    let asked = Cashier::scope(cashier.clone(), plain.payments())
        .await
        .unwrap();
    let held = Cashier::scope(cashier, expanded.payments()).await.unwrap();

    listed.assert_calls(1);
    assert_eq!(asked[0].payment_intent(), Some("pi_1"));
    assert_eq!(held[0].payment_intent(), Some("pi_2"));
}

#[tokio::test]
async fn tab_on_an_invoice_names_the_invoice_and_refreshes_it() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .form_urlencoded_tuple("invoice", "in_1")
            .form_urlencoded_tuple("customer", "cus_123")
            .form_urlencoded_tuple("amount", "49900");
        then.status(200)
            .body(invoice_item_json("ii_1", "cus_123", 49900));
    });
    let mut refreshed = invoice_value(Some("in_1"), "cus_123", "draft");
    refreshed["total"] = 49900.into();
    let refreshed = refreshed.to_string();
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1");
        then.status(200).body(refreshed);
    });
    let mut invoice = invoice_owned_by_customer(&json!({ "status": "draft" }));

    Cashier::scope(cashier, invoice.tab("Laracon", 49900, Options::new()))
        .await
        .unwrap();

    create.assert();
    assert_eq!(invoice.raw_total(), 49900);
}

#[tokio::test]
async fn coupons_and_discounts_replace_the_discounts_of_a_draft_invoice() {
    let server = MockServer::start_async().await;
    let (_, cashier) = setup(&server);
    let coupon = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/in_1")
            .form_urlencoded_tuple("discounts[0][coupon]", "co_1");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    let code = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/in_1")
            .form_urlencoded_tuple("discounts[0][promotion_code]", "promo_1");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    let mut invoice = invoice_owned_by_customer(&json!({ "status": "draft" }));

    Cashier::scope(
        cashier.clone(),
        invoice.apply_coupon("co_1", Options::new()),
    )
    .await
    .unwrap();
    Cashier::scope(
        cashier,
        invoice.apply_discount(opts!({ "promotion_code": "promo_1" })),
    )
    .await
    .unwrap();

    coupon.assert();
    code.assert();
}

// Subscription invoices.

async fn stored_subscription(store: &MemoryStore, status: SubscriptionStatus) -> Subscription {
    store
        .set_billable_stripe_id(&BillableId::Int(1), Some("cus_123"))
        .await
        .unwrap();
    let record = store
        .insert_subscription(&new_subscription("default", "sub_1", status))
        .await
        .unwrap();
    Subscription::from_record(record)
}

#[tokio::test]
async fn subscription_invoice_stores_the_status_when_the_payment_is_incomplete() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription = stored_subscription(&store, SubscriptionStatus::Active).await;
    mock_customer(&server, None);
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices")
            .form_urlencoded_tuple("subscription", "sub_1");
        then.status(200).body(invoice_json("in_1", "draft"));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_1/pay");
        then.status(402).body(card_error());
    });
    let mut with_payments = invoice_value(Some("in_1"), "cus_123", "open");
    with_payments["payments"] = serde_json::from_str(&list_json(
        "/v1/invoice_payments",
        &[invoice_payment_value("inpay_1", None, "open", "pi_1")],
    ))
    .unwrap();
    let with_payments = with_payments.to_string();
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_1");
        then.status(200).body(with_payments);
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/payment_intents/pi_1");
        then.status(200)
            .body(payment_intent_json("pi_1", "requires_payment_method"));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_1");
        then.status(200).body(
            subscription_value(
                "sub_1",
                "past_due",
                &[StripeItem::new("si_sub_1", "price_1", Some(1))],
            )
            .to_string(),
        );
    });

    let result = Cashier::scope(cashier, subscription.invoice(Options::new())).await;

    create.assert();
    assert!(matches!(
        result,
        Err(Error::IncompletePayment {
            kind: IncompletePaymentKind::PaymentFailure,
            ..
        })
    ));
    assert_eq!(subscription.stripe_status, SubscriptionStatus::PastDue);
    let stored = store
        .find_subscription_by_stripe_id("sub_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.stripe_status, SubscriptionStatus::PastDue);
}

#[tokio::test]
async fn latest_invoice_is_read_from_the_expanded_subscription() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let subscription = stored_subscription(&store, SubscriptionStatus::Active).await;
    let mut stripe = subscription_value(
        "sub_1",
        "active",
        &[StripeItem::new("si_sub_1", "price_1", Some(1))],
    );
    stripe["latest_invoice"] = invoice_value(Some("in_9"), "cus_123", "paid");
    let stripe = stripe.to_string();
    let fetch = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/subscriptions/sub_1")
            .query_param("expand[0]", "latest_invoice")
            .query_param("expand[1]", "latest_invoice.payments");
        then.status(200).body(stripe);
    });

    let latest = Cashier::scope(
        cashier,
        subscription.latest_invoice(&["latest_invoice.payments"]),
    )
    .await
    .unwrap();

    fetch.assert();
    assert_eq!(latest.unwrap().id(), Some("in_9"));
}

#[tokio::test]
async fn upcoming_invoice_of_a_cancelled_subscription_is_none() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let mut subscription = stored_subscription(&store, SubscriptionStatus::Active).await;
    subscription.ends_at = Some(chrono::Utc::now() + chrono::Duration::days(3));
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });

    let upcoming = Cashier::scope(
        cashier.clone(),
        subscription.upcoming_invoice(Options::new()),
    )
    .await
    .unwrap();
    let preview = Cashier::scope(
        cashier,
        subscription.preview_invoice("price_2", Options::new()),
    )
    .await
    .unwrap();

    assert!(upcoming.is_none());
    assert!(preview.is_none());
    any.assert_calls(0);
}

#[tokio::test]
async fn upcoming_invoice_of_a_subscription_names_it() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let subscription = stored_subscription(&store, SubscriptionStatus::Active).await;
    let preview = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/create_preview")
            .form_urlencoded_tuple("subscription", "sub_1")
            .form_urlencoded_tuple("customer", "cus_123");
        then.status(200)
            .body(invoice_value(None, "cus_123", "draft").to_string());
    });

    Cashier::scope(cashier, subscription.upcoming_invoice(Options::new()))
        .await
        .unwrap();

    preview.assert();
}

#[tokio::test]
async fn preview_invoice_sends_the_swap_as_subscription_details() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let subscription = stored_subscription(&store, SubscriptionStatus::Active).await;
    server.mock(|when, then| {
        when.method(GET).path("/v1/subscriptions/sub_1");
        then.status(200).body(
            subscription_value(
                "sub_1",
                "active",
                &[StripeItem::new("si_sub_1", "price_1", Some(1))],
            )
            .to_string(),
        );
    });
    let preview = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/create_preview")
            .form_urlencoded_tuple("subscription", "sub_1")
            .form_urlencoded_tuple("subscription_details[items][0][price]", "price_2")
            .form_urlencoded_tuple("subscription_details[items][0][quantity]", "1")
            .form_urlencoded_tuple("subscription_details[items][1][id]", "si_sub_1")
            .form_urlencoded_tuple("subscription_details[items][1][deleted]", "true")
            .form_urlencoded_tuple(
                "subscription_details[proration_behavior]",
                "create_prorations",
            )
            .form_urlencoded_tuple("subscription_details[cancel_at_period_end]", "false")
            .form_urlencoded_tuple("subscription_details[trial_end]", "now")
            .body_excludes("payment_behavior")
            .body_excludes("expand");
        then.status(200)
            .body(invoice_value(None, "cus_123", "draft").to_string());
    });

    let invoice = Cashier::scope(
        cashier,
        subscription.preview_invoice("price_2", Options::new()),
    )
    .await
    .unwrap();

    preview.assert();
    assert!(invoice.is_some());
}

#[tokio::test]
async fn preview_invoice_needs_a_price() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let subscription = stored_subscription(&store, SubscriptionStatus::Active).await;

    let result = Cashier::scope(
        cashier,
        subscription.preview_invoice(Vec::<String>::new(), Options::new()),
    )
    .await;

    assert!(matches!(result, Err(Error::NoPrices)));
}

#[tokio::test]
async fn subscription_invoices_are_filtered_by_the_subscription() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let subscription = stored_subscription(&store, SubscriptionStatus::Active).await;
    let list = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices")
            .query_param("subscription", "sub_1")
            .query_param("customer", "cus_123");
        then.status(200).body(list_json(
            "/v1/invoices",
            &[
                invoice_value(Some("in_1"), "cus_123", "paid"),
                invoice_value(Some("in_2"), "cus_123", "draft"),
            ],
        ));
    });

    let paid = Cashier::scope(cashier.clone(), subscription.invoices(Options::new()))
        .await
        .unwrap();
    let all = Cashier::scope(
        cashier,
        subscription.invoices_including_pending(Options::new()),
    )
    .await
    .unwrap();

    list.assert_calls(2);
    assert_eq!(paid.len(), 1);
    assert_eq!(all.len(), 2);
}

#[tokio::test]
async fn subscription_invoices_need_a_stored_stripe_customer() {
    let server = MockServer::start_async().await;
    let (store, cashier) = setup(&server);
    let record = store
        .insert_subscription(&new_subscription(
            "default",
            "sub_1",
            SubscriptionStatus::Active,
        ))
        .await
        .unwrap();
    let subscription = Subscription::from_record(record);

    let result = Cashier::scope(cashier, subscription.invoices(Options::new())).await;

    assert!(matches!(result, Err(Error::InvalidCustomer { .. })));
}
