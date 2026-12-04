//! A PDF invoice test against the Stripe API in test mode.
//!
//! The test is ignored by default because it needs a Stripe test mode secret
//! key. Set `STRIPE_SECRET` in the environment, then run:
//!
//! ```text
//! cargo test -p cashier-stripe-rs-pdf --test stripe_invoice_pdf -- --ignored
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test reports a failure by panicking"
)]

use std::sync::Arc;

use cashier::prelude::*;
use cashier::store::MemoryStore;
use cashier::{Cashier, CashierConfig, InvoiceData, StripeMethod};
use cashier_pdf::PdfInvoiceRenderer;

#[derive(Debug, Billable)]
struct User {
    id: i64,
    name: Option<String>,
    email: Option<String>,
    stripe_id: Option<String>,
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs STRIPE_SECRET (Stripe test mode)"]
async fn paid_stripe_invoice_downloads_as_pdf() {
    let secret = CashierConfig::from_env().expect("STRIPE_SECRET must be set");
    assert!(
        secret.secret().starts_with("sk_test_") || secret.secret().starts_with("rk_test_"),
        "STRIPE_SECRET must be a test mode key"
    );
    let config = CashierConfig::builder(secret.secret())
        .invoice_renderer(PdfInvoiceRenderer::new())
        .build();
    let store = MemoryStore::default();
    store.insert_billable(1);
    let cashier = Arc::new(Cashier::new(config, store).unwrap());

    let mut user = User {
        id: 1,
        name: Some("Ada Lovelace".to_owned()),
        email: Some("ada@example.com".to_owned()),
        stripe_id: None,
    };
    Cashier::scope(cashier.clone(), async {
        user.create_as_stripe_customer(Options::new())
            .await
            .unwrap();
        let result = async {
            user.update_default_payment_method("pm_card_visa").await?;
            let invoice = user
                .invoice_for(
                    "Example Pro, one seat",
                    1250,
                    Options::new(),
                    Options::new(),
                )
                .await?;
            let id = invoice.id().unwrap().to_owned();
            let data = InvoiceData::default()
                .vendor("Example Ltd")
                .product("Example Pro");
            user.download_invoice(&id, &data, None).await
        }
        .await;

        let customer = user.stripe_id.clone().unwrap();
        let _: cashier::miniserde::json::Value = cashier
            .request(
                StripeMethod::Delete,
                &format!("/customers/{customer}"),
                &Options::new(),
            )
            .await
            .unwrap();

        let file = result.unwrap();
        assert!(file.bytes.starts_with(b"%PDF-"));
        let (name, extension) = file.filename.rsplit_once('.').unwrap();
        assert!(name.starts_with("example-pro_"));
        assert_eq!(extension, "pdf");
        let text = String::from_utf8_lossy(&file.bytes);
        assert!(text.contains("(Example Pro, one seat)"));
        assert!(text.contains("($12.50)"));
        assert!(text.contains("(Paid)"));
    })
    .await;
}
