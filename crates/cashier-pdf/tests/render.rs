//! Tests that render invoices built from Stripe invoice objects.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use cashier::{Billable, Invoice, InvoiceData, InvoiceRenderer};
use cashier_pdf::{Paper, PdfInvoiceRenderer};
use serde_json::{Value, json};

#[derive(Debug, Billable)]
struct User {
    id: i64,
    stripe_id: Option<String>,
}

fn line(index: usize, amount: i64) -> Value {
    json!({
        "object": "line_item",
        "id": format!("il_{index}"),
        "amount": amount,
        "currency": "eur",
        "description": format!("Seat {index} of the Example Pro plan, billed monthly"),
        "discountable": true,
        "discounts": [],
        "livemode": false,
        "metadata": {},
        "period": { "start": 1_764_806_400, "end": 1_767_484_800 },
        "subtotal": amount,
        "quantity": 1,
        "parent": {
            "type": "invoice_item_details",
            "invoice_item_details": { "invoice_item": format!("ii_{index}"), "proration": false },
        },
    })
}

/// A paid invoice in euros with `count` lines. It has no ID, so it reads its
/// own lines and sends no request.
fn invoice(count: usize) -> Invoice {
    from_value(&invoice_value(count))
}

fn invoice_value(count: usize) -> Value {
    let lines: Vec<Value> = (0..count).map(|index| line(index, 1250)).collect();
    let total = 1250 * i64::try_from(count).unwrap();
    json!({
        "object": "invoice",
        "id": null,
        "number": "ABC-0001",
        "customer": "cus_123",
        "customer_name": "Zoë Ångström",
        "customer_email": "zoe@example.com",
        "customer_tax_exempt": "none",
        "status": "paid",
        "amount_due": total,
        "amount_overpaid": 0,
        "amount_paid": total,
        "amount_remaining": 0,
        "amount_shipping": 0,
        "attempt_count": 1,
        "attempted": true,
        "automatic_tax": { "enabled": false },
        "collection_method": "charge_automatically",
        "created": 1_764_806_400,
        "currency": "eur",
        "default_tax_rates": [],
        "discounts": [],
        "issuer": { "type": "self" },
        "lines": { "object": "list", "data": lines, "has_more": false, "url": "/v1/invoices/lines" },
        "livemode": false,
        "payment_settings": {},
        "period_end": 1_764_806_400,
        "period_start": 1_764_806_400,
        "post_payment_credit_notes_amount": 0,
        "pre_payment_credit_notes_amount": 0,
        "starting_balance": 0,
        "status_transitions": {},
        "subtotal": total,
        "total": total,
    })
}

fn from_value(value: &Value) -> Invoice {
    let stripe = cashier::miniserde::json::from_str(&value.to_string()).unwrap();
    let user = User {
        id: 1,
        stripe_id: Some("cus_123".to_owned()),
    };
    Invoice::new(&user, stripe).unwrap()
}

fn data() -> InvoiceData {
    InvoiceData::default()
        .vendor("Example Ltd")
        .product("Example Pro")
        .street("1 High Street")
        .location("London, SW1A 1AA")
        .vendor_vat("GB123456789")
}

fn page_count(pdf: &[u8]) -> usize {
    String::from_utf8_lossy(pdf)
        .matches("/Type /Page\n")
        .count()
        + String::from_utf8_lossy(pdf).matches("/Type /Page ").count()
}

#[tokio::test]
async fn short_invoice_is_one_page_pdf() {
    let document = invoice(2).document(&data()).await.unwrap();

    let pdf = PdfInvoiceRenderer::new().render(&document).unwrap();

    assert!(pdf.starts_with(b"%PDF-"));
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/BaseFont /Helvetica"));
    assert!(text.contains("/Encoding /WinAnsiEncoding"));
    assert!(text.contains("(ABC-0001)"));
    assert!(text.contains("(Example Ltd)"));
    assert!(text.contains("(Page 1 of 1)"));
    assert!(text.contains("/MediaBox [0 0 595.28 841.89]"));
}

#[tokio::test]
async fn euro_amounts_and_accented_names_use_the_font_encoding() {
    let document = invoice(1).document(&data()).await.unwrap();

    let pdf = PdfInvoiceRenderer::new().render_document(&document);

    // Text with bytes above 0x7F is written as a hex string. "€12.50"
    // starts with the euro sign at code 0x80; "Zoë" has ë at code 0xEB.
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<8031322E3530> Tj"));
    assert!(text.contains("<5A6FEB20"));
}

#[tokio::test]
async fn long_invoice_continues_on_more_pages() {
    let document = invoice(80).document(&data()).await.unwrap();

    let pdf = PdfInvoiceRenderer::new().render_document(&document);

    let pages = page_count(&pdf);
    assert!(pages >= 3, "{pages} pages");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains(&format!("(Page {pages} of {pages})")));
}

#[tokio::test]
async fn letter_paper_sets_the_page_size() {
    let document = invoice(1).document(&data()).await.unwrap();

    let pdf = PdfInvoiceRenderer::new()
        .paper(Paper::Letter)
        .render_document(&document);

    assert!(String::from_utf8_lossy(&pdf).contains("/MediaBox [0 0 612 792]"));
}

#[tokio::test]
async fn same_document_gives_the_same_bytes() {
    let document = invoice(3).document(&data()).await.unwrap();
    let renderer = PdfInvoiceRenderer::new();

    assert_eq!(
        renderer.render_document(&document),
        renderer.render_document(&document)
    );
}
