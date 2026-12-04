//! Tests for the invoice document and invoice files. The invoices carry
//! their lines, discounts and tax rates, so no request is sent.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

mod support;

use std::sync::{Arc, Mutex};

use cashier::store::MemoryStore;
use cashier::{
    Cashier, CashierConfig, Error, Invoice, InvoiceData, InvoiceDocument, InvoiceRenderer,
    RenderError, TaxNote,
};
use serde_json::{Value, json};
use support::{
    User, coupon_value, discount_value, invoice_value, line_value, tax_rate_value, tax_value,
};

fn decode<T: cashier::miniserde::Deserialize>(value: &Value) -> T {
    cashier::miniserde::json::from_str(&value.to_string()).unwrap()
}

/// A paid invoice with one taxed line, one percentage discount and the
/// customer details.
fn invoice(changes: &Value) -> Invoice {
    let vat = tax_rate_value("txr_1", 20.0, false);
    let mut line = line_value("il_1", 1000);
    line["description"] = json!("1 × Pro (at $10.00 / month)");
    line["taxes"] = json!([tax_value(180, vat.clone(), "exclusive", 900)]);
    let mut coupon = coupon_value("co_1", Some(10.0), None);
    coupon["name"] = json!("WELCOME");
    let discount = discount_value("di_1", coupon, None);

    let mut value = invoice_value(Some("in_1"), "cus_123", "paid");
    value["number"] = json!("ABC-0001");
    value["created"] = json!(1_764_806_400);
    value["account_name"] = json!("Example Ltd");
    value["customer_name"] = json!("Ada Lovelace");
    value["customer_email"] = json!("ada@example.com");
    value["customer_address"] = json!({
        "line1": "12 St James's Square",
        "line2": null,
        "city": "London",
        "postal_code": "SW1Y 4JH",
        "state": "",
        "country": "GB",
    });
    value["customer_tax_ids"] = json!([{ "type": "gb_vat", "value": "GB123456789" }]);
    value["customer_tax_exempt"] = json!("none");
    value["lines"]["data"] = json!([line]);
    value["discounts"] = json!([discount]);
    value["total_discount_amounts"] = json!([{ "amount": 100, "discount": "di_1" }]);
    value["total_taxes"] = json!([tax_value(180, vat, "exclusive", 900)]);
    value["subtotal"] = json!(1000);
    value["total"] = json!(1080);
    value["amount_due"] = json!(1080);
    value["amount_paid"] = json!(1080);
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    // Without an ID the invoice reads its own lines and sends no request.
    value["id"] = Value::Null;
    Invoice::new(&User::with_stripe_id("cus_123"), decode(&value)).unwrap()
}

#[tokio::test]
async fn document_holds_the_invoice_details() {
    let data = InvoiceData::default()
        .vendor("Example Ltd")
        .product("Example Pro");

    let document = invoice(&json!({})).document(&data).await.unwrap();

    assert_eq!(document.data, data);
    assert_eq!(document.number.as_deref(), Some("ABC-0001"));
    assert_eq!(document.date.to_rfc3339(), "2025-12-04T00:00:00+00:00");
    assert!(document.paid);
    assert_eq!(document.account_name.as_deref(), Some("Example Ltd"));
    assert_eq!(document.customer_name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(document.customer_email.as_deref(), Some("ada@example.com"));
    assert_eq!(
        document.customer_address,
        ["12 St James's Square", "London SW1Y 4JH", "GB"]
    );
    assert_eq!(document.customer_tax_ids, ["gb_vat GB123456789"]);
    assert_eq!(document.subtotal, "$10.00");
    assert_eq!(document.total, "$10.80");
    assert_eq!(document.amount_due, "$10.80");
    assert_eq!(document.applied_balance, None);
}

#[tokio::test]
async fn document_lists_lines_discounts_and_taxes() {
    let document = invoice(&json!({}))
        .document(&InvoiceData::default())
        .await
        .unwrap();

    assert!(document.has_tax);
    let line = &document.lines[0];
    assert_eq!(line.description, "1 × Pro (at $10.00 / month)");
    assert_eq!(line.quantity, Some(1));
    assert_eq!(line.tax.as_deref(), Some("20%"));
    assert_eq!(line.amount, "$10.00");
    assert!(line.period.is_some());

    assert_eq!(document.discounts.len(), 1);
    assert_eq!(document.discounts[0].label, "WELCOME (10% off)");
    assert_eq!(document.discounts[0].amount, "-$1.00");
    assert_eq!(document.taxes.len(), 1);
    assert_eq!(document.taxes[0].label, "VAT (20%)");
    assert_eq!(document.taxes[0].amount, "$1.80");
    assert_eq!(document.tax_note, None);
}

#[tokio::test]
async fn exempt_customer_gets_a_tax_note_instead_of_taxes() {
    let exempt = invoice(&json!({ "customer_tax_exempt": "exempt" }))
        .document(&InvoiceData::default())
        .await
        .unwrap();
    assert_eq!(exempt.tax_note, Some(TaxNote::Exempt));
    assert_eq!(exempt.taxes, []);

    let reverse = invoice(&json!({ "customer_tax_exempt": "reverse" }))
        .document(&InvoiceData::default())
        .await
        .unwrap();
    assert_eq!(reverse.tax_note, Some(TaxNote::ReverseCharge));
}

#[tokio::test]
async fn applied_balance_is_shown_when_credit_was_used() {
    let document = invoice(&json!({ "starting_balance": -500, "ending_balance": 0, "total": 400 }))
        .document(&InvoiceData::default())
        .await
        .unwrap();
    assert!(document.has_starting_balance);
    assert!(document.applied_balance.is_some());
}

/// A renderer that records the document it received.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Option<String>>>);

impl InvoiceRenderer for Recorder {
    fn render(&self, document: &InvoiceDocument) -> Result<Vec<u8>, RenderError> {
        self.0.lock().unwrap().clone_from(&document.number);
        Ok(b"%PDF-test".to_vec())
    }
}

#[derive(Debug)]
struct Failing;

impl InvoiceRenderer for Failing {
    fn render(&self, _: &InvoiceDocument) -> Result<Vec<u8>, RenderError> {
        Err("out of paper".into())
    }
}

fn cashier_with(renderer: Option<impl InvoiceRenderer>) -> Arc<Cashier> {
    let mut config = CashierConfig::builder("sk_test_123").api_base("http://127.0.0.1:1");
    if let Some(renderer) = renderer {
        config = config.invoice_renderer(renderer);
    }
    Arc::new(Cashier::new(config.build(), MemoryStore::default()).unwrap())
}

#[tokio::test]
async fn download_names_the_file_after_the_product_and_month() {
    let recorder = Recorder::default();
    let data = InvoiceData::default().product("Example Pro");

    let file = Cashier::scope(cashier_with(Some(recorder.clone())), async {
        invoice(&json!({})).download(&data).await
    })
    .await
    .unwrap();

    assert_eq!(file.filename, "example-pro_12_2025.pdf");
    assert_eq!(file.bytes, b"%PDF-test");
    assert_eq!(file.content_type(), "application/pdf");
    assert_eq!(
        file.content_disposition(),
        "attachment; filename=\"example-pro_12_2025.pdf\""
    );
    assert_eq!(recorder.0.lock().unwrap().as_deref(), Some("ABC-0001"));
}

#[tokio::test]
async fn download_without_a_product_uses_the_vendor_then_invoice() {
    let scope = |data: InvoiceData| {
        Cashier::scope(cashier_with(Some(Recorder::default())), async move {
            invoice(&json!({})).download(&data).await.unwrap().filename
        })
    };
    assert_eq!(
        scope(InvoiceData::default().vendor("Example Ltd")).await,
        "example-ltd_12_2025.pdf"
    );
    assert_eq!(scope(InvoiceData::default()).await, "invoice_12_2025.pdf");
}

#[tokio::test]
async fn download_as_uses_the_given_name() {
    let file = Cashier::scope(cashier_with(Some(Recorder::default())), async {
        invoice(&json!({}))
            .download_as("receipt-42", &InvoiceData::default())
            .await
    })
    .await
    .unwrap();
    assert_eq!(file.filename, "receipt-42.pdf");
}

#[tokio::test]
async fn pdf_without_a_renderer_is_a_configuration_error() {
    let result = Cashier::scope(cashier_with(None::<Recorder>), async {
        invoice(&json!({})).pdf(&InvoiceData::default()).await
    })
    .await;
    assert!(matches!(
        result,
        Err(Error::MissingConfig("invoice renderer"))
    ));
}

#[tokio::test]
async fn renderer_failure_is_returned_with_its_cause() {
    let result = Cashier::scope(cashier_with(Some(Failing)), async {
        invoice(&json!({})).pdf(&InvoiceData::default()).await
    })
    .await;
    match result {
        Err(Error::InvoiceRender(source)) => assert_eq!(source.to_string(), "out of paper"),
        other => panic!("expected a render error, got {other:?}"),
    }
}
