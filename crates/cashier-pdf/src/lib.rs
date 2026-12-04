//! PDF invoices for `cashier-stripe-rs`.
//!
//! [`PdfInvoiceRenderer`] turns an [`InvoiceDocument`] into a PDF file. It is
//! pure Rust: it uses the standard PDF font Helvetica, so it embeds no font
//! files and needs no system libraries or external programs. Text is
//! written in `WinAnsiEncoding`, which covers English and Western European
//! languages and the common currency signs; other characters show as `?`.
//!
//! Register it once, then render invoices from any billable:
//!
//! ```no_run
//! use cashier::prelude::*;
//! use cashier::{CashierConfig, InvoiceData};
//! use cashier_pdf::PdfInvoiceRenderer;
//!
//! # async fn run(user: &impl Billable) -> cashier::Result<()> {
//! let config = CashierConfig::builder("sk_test_...")
//!     .invoice_renderer(PdfInvoiceRenderer::new())
//!     .build();
//! # let _ = config;
//! let data = InvoiceData::default()
//!     .vendor("Example Ltd")
//!     .product("Example Pro")
//!     .street("1 High Street")
//!     .location("London, SW1A 1AA");
//! let file = user.download_invoice("in_123", &data, None).await?;
//! // Send `file.bytes` with `file.content_type()` and
//! // `file.content_disposition()`.
//! # Ok(())
//! # }
//! ```

mod layout;
mod metrics;
mod text;

use cashier::{InvoiceDocument, InvoiceRenderer, RenderError};

/// The paper size of the PDF.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Paper {
    /// A4, 210 × 297 mm. The default.
    #[default]
    A4,
    /// US Letter, 8.5 × 11 inches.
    Letter,
}

impl Paper {
    /// The width and height in points.
    fn size(self) -> (f32, f32) {
        match self {
            Self::A4 => (595.28, 841.89),
            Self::Letter => (612.0, 792.0),
        }
    }
}

/// Writes invoices as PDF files.
///
/// The PDF shows your business details, the customer, the lines of the
/// invoice with their periods and tax rates, the discounts, the taxes and
/// the totals. Long invoices continue on more pages, and every page shows
/// its number.
///
/// ```
/// use cashier_pdf::{Paper, PdfInvoiceRenderer};
///
/// let renderer = PdfInvoiceRenderer::new().paper(Paper::Letter);
/// # let _ = renderer;
/// ```
#[derive(Debug, Clone, Default)]
pub struct PdfInvoiceRenderer {
    paper: Paper,
}

impl PdfInvoiceRenderer {
    /// A renderer for A4 paper.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the paper size.
    #[must_use]
    pub fn paper(mut self, paper: Paper) -> Self {
        self.paper = paper;
        self
    }

    /// Writes `document` as a PDF file and returns its bytes.
    #[must_use]
    pub fn render_document(&self, document: &InvoiceDocument) -> Vec<u8> {
        layout::render(document, self.paper.size())
    }
}

impl InvoiceRenderer for PdfInvoiceRenderer {
    fn render(&self, document: &InvoiceDocument) -> Result<Vec<u8>, RenderError> {
        Ok(self.render_document(document))
    }
}
