//! The content of an invoice document, and the trait that turns it into a
//! file such as a PDF.

use std::fmt;

use chrono::{DateTime, Datelike, Utc};

use super::{Invoice, InvoiceLineItem};
use crate::error::Result;
use crate::options::Options;

/// The error type that an [`InvoiceRenderer`] returns.
pub type RenderError = Box<dyn std::error::Error + Send + Sync>;

/// Turns an [`InvoiceDocument`] into a file, for example a PDF.
///
/// Register one with
/// [`CashierConfigBuilder::invoice_renderer`](crate::CashierConfigBuilder::invoice_renderer).
/// [`Invoice::pdf`] and [`Invoice::download`] use it. The crate
/// `cashier-stripe-rs-pdf` has a renderer that writes PDF files.
pub trait InvoiceRenderer: Send + Sync + 'static {
    /// Renders `document` and returns the bytes of the file.
    ///
    /// # Errors
    ///
    /// Returns any error that stops the file being written.
    fn render(&self, document: &InvoiceDocument) -> std::result::Result<Vec<u8>, RenderError>;
}

/// Your business details for the invoice document: who sends the invoice.
///
/// Every field is optional. The renderer leaves out what is not set.
///
/// ```
/// use cashier::InvoiceData;
///
/// let data = InvoiceData::default()
///     .vendor("Example Ltd")
///     .product("Example Pro")
///     .street("1 High Street")
///     .location("London, SW1A 1AA")
///     .email("billing@example.com")
///     .vendor_vat("GB123456789");
/// assert_eq!(data.vendor.as_deref(), Some("Example Ltd"));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvoiceData {
    /// The title of the document. The renderer uses `"Invoice"` when it is
    /// not set.
    pub header: Option<String>,
    /// The name of your business.
    pub vendor: Option<String>,
    /// The name of the product. [`Invoice::download`] also uses it for the
    /// file name.
    pub product: Option<String>,
    /// The street address of your business.
    pub street: Option<String>,
    /// The town, postcode and country of your business.
    pub location: Option<String>,
    /// The phone number of your business.
    pub phone: Option<String>,
    /// The email address of your business.
    pub email: Option<String>,
    /// The website of your business.
    pub url: Option<String>,
    /// The VAT number of your business.
    pub vendor_vat: Option<String>,
}

macro_rules! setters {
    ($($(#[$doc:meta])* $name:ident;)*) => {
        $(
            $(#[$doc])*
            #[must_use]
            pub fn $name(mut self, value: impl Into<String>) -> Self {
                self.$name = Some(value.into());
                self
            }
        )*
    };
}

impl InvoiceData {
    setters! {
        /// Sets the title of the document.
        header;
        /// Sets the name of your business.
        vendor;
        /// Sets the name of the product.
        product;
        /// Sets the street address of your business.
        street;
        /// Sets the town, postcode and country of your business.
        location;
        /// Sets the phone number of your business.
        phone;
        /// Sets the email address of your business.
        email;
        /// Sets the website of your business.
        url;
        /// Sets the VAT number of your business.
        vendor_vat;
    }
}

/// Everything an invoice document shows, with every amount formatted in the
/// currency of the invoice.
///
/// [`Invoice::document`] builds it from Stripe. A renderer reads it and makes
/// no requests of its own.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct InvoiceDocument {
    /// Your business details.
    pub data: InvoiceData,
    /// The invoice number, for example `"ABC-0001"`. Drafts and previews
    /// have none.
    pub number: Option<String>,
    /// When the invoice was created.
    pub date: DateTime<Utc>,
    /// When payment is due, for an invoice that is sent to the customer.
    pub due_date: Option<DateTime<Utc>>,
    /// Whether the invoice is paid.
    pub paid: bool,
    /// The name of the Stripe account that sends the invoice.
    pub account_name: Option<String>,
    /// The tax IDs of the Stripe account, for example `"gb_vat GB123456789"`.
    pub account_tax_ids: Vec<String>,
    /// The name of the customer on the invoice.
    pub customer_name: Option<String>,
    /// The email address of the customer on the invoice.
    pub customer_email: Option<String>,
    /// The phone number of the customer on the invoice.
    pub customer_phone: Option<String>,
    /// The address of the customer, one line per entry.
    pub customer_address: Vec<String>,
    /// The tax IDs of the customer, for example `"eu_vat DE123456789"`.
    pub customer_tax_ids: Vec<String>,
    /// The description, or memo, of the invoice.
    pub description: Option<String>,
    /// The lines of the invoice.
    pub lines: Vec<InvoiceDocumentLine>,
    /// Whether any line has tax rates. A renderer shows a tax column then.
    pub has_tax: bool,
    /// The subtotal. A renderer shows it when there are discounts, taxes or
    /// a starting balance.
    pub subtotal: String,
    /// Whether the invoice has a starting balance from the customer.
    pub has_starting_balance: bool,
    /// One entry per discount, for example `"WELCOME (10% off)"` and
    /// `"-$1.00"`.
    pub discounts: Vec<InvoiceDocumentAmount>,
    /// One entry per tax rate, for example `"VAT - UK (20% incl.)"` and
    /// `"$2.00"`. Empty when [`tax_note`](Self::tax_note) is set.
    pub taxes: Vec<InvoiceDocumentAmount>,
    /// Why the invoice has no taxes, when the customer is exempt or pays
    /// tax by reverse charge.
    pub tax_note: Option<TaxNote>,
    /// The total, before any customer balance.
    pub total: String,
    /// The customer balance applied to the invoice, when there is one.
    pub applied_balance: Option<String>,
    /// The amount the customer must still pay.
    pub amount_due: String,
}

/// One line of an [`InvoiceDocument`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct InvoiceDocumentLine {
    /// What the line is for, for example `"1 × Pro (at $10.00 / month)"`.
    pub description: String,
    /// The service period, when its start and end differ.
    pub period: Option<(DateTime<Utc>, DateTime<Utc>)>,
    /// The quantity, when the line has one.
    pub quantity: Option<u64>,
    /// The tax rates of the line, for example `"20% incl."` or
    /// `"10% incl. + 5%"`. `None` when the line has none.
    pub tax: Option<String>,
    /// The amount of the line, formatted.
    pub amount: String,
}

/// A labelled amount of an [`InvoiceDocument`], such as a discount or a tax.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvoiceDocumentAmount {
    /// What the amount is, for example `"VAT - UK (20%)"`.
    pub label: String,
    /// The amount, formatted.
    pub amount: String,
}

/// Why an invoice shows no taxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TaxNote {
    /// The customer is exempt from tax.
    Exempt,
    /// The customer pays the tax by reverse charge.
    ReverseCharge,
}

impl fmt::Display for TaxNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exempt => "Tax exempt",
            Self::ReverseCharge => "Tax to be paid by reverse charge",
        })
    }
}

/// A rendered invoice file with the name to save it under.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvoiceFile {
    /// The file name, for example `"example-pro_12_2026.pdf"`.
    pub filename: String,
    /// The bytes of the file.
    pub bytes: Vec<u8>,
}

impl fmt::Debug for InvoiceFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InvoiceFile")
            .field("filename", &self.filename)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

impl InvoiceFile {
    /// The `Content-Type` header value, `application/pdf`.
    #[must_use]
    pub fn content_type(&self) -> &'static str {
        "application/pdf"
    }

    /// The `Content-Disposition` header value that makes a browser save the
    /// file, for example `attachment; filename="example-pro_12_2026.pdf"`.
    #[must_use]
    pub fn content_disposition(&self) -> String {
        let name: String = self
            .filename
            .chars()
            .map(|c| {
                if c == '"' || c == '\\' || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        format!("attachment; filename=\"{name}\"")
    }
}

impl Invoice {
    /// Collects everything an invoice document shows.
    ///
    /// Fetches the lines of the invoice, its discounts with their coupons
    /// and its tax rates when they are not in the invoice object already.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`](crate::Error::Stripe) when a request to
    /// Stripe fails.
    pub async fn document(&self, data: &InvoiceData) -> Result<InvoiceDocument> {
        let items = self.invoice_line_items(Options::new()).await?;
        let has_tax = items
            .iter()
            .any(|item| (item.is_invoice_item() || item.is_subscription()) && item.has_tax_rates());

        let mut discounts = Vec::new();
        for discount in self.discounts().await? {
            let coupon = discount.coupon().await?;
            let off = match (coupon.percent_off(), coupon.amount_off()) {
                (Some(percent), _) => format!("{}%", percent_text(percent)),
                (None, Some(amount)) => amount,
                (None, None) => String::new(),
            };
            let label = if off.is_empty() {
                coupon.name().to_owned()
            } else {
                format!("{} ({off} off)", coupon.name())
            };
            let amount = self
                .raw_discount_for(&discount)
                .map(|amount| format!("-{}", self.format(amount)))
                .unwrap_or_default();
            discounts.push(InvoiceDocumentAmount { label, amount });
        }

        let tax_note = if self.is_tax_exempt() {
            Some(TaxNote::Exempt)
        } else if self.reverse_charge_applies() {
            Some(TaxNote::ReverseCharge)
        } else {
            None
        };
        let mut taxes = Vec::new();
        if tax_note.is_none() {
            for tax in self.taxes().await? {
                let label = tax.tax_rate().map_or_else(
                    || "Tax".to_owned(),
                    |rate| {
                        let jurisdiction = rate
                            .jurisdiction
                            .as_deref()
                            .map(|place| format!(" - {place}"))
                            .unwrap_or_default();
                        let inclusive = if rate.inclusive { " incl." } else { "" };
                        format!(
                            "{}{jurisdiction} ({}%{inclusive})",
                            rate.display_name,
                            percent_text(rate.percentage)
                        )
                    },
                );
                taxes.push(InvoiceDocumentAmount {
                    label,
                    amount: tax.amount(),
                });
            }
        }

        let stripe = self.as_stripe_invoice();
        Ok(InvoiceDocument {
            data: data.clone(),
            number: stripe.number.clone(),
            date: self.date(),
            due_date: self.due_date(),
            paid: self.is_paid(),
            account_name: stripe.account_name.clone(),
            account_tax_ids: self
                .account_tax_ids()
                .iter()
                .filter_map(|id| id.as_object())
                .map(|id| format!("{} {}", id.type_, id.value))
                .collect(),
            customer_name: stripe.customer_name.clone(),
            customer_email: stripe.customer_email.clone(),
            customer_phone: stripe.customer_phone.clone(),
            customer_address: stripe
                .customer_address
                .as_ref()
                .map(address_lines)
                .unwrap_or_default(),
            customer_tax_ids: self
                .customer_tax_ids()
                .iter()
                .filter_map(|id| Some(format!("{} {}", id.type_, id.value.as_deref()?)))
                .collect(),
            description: stripe.description.clone(),
            lines: items.iter().map(|item| line(item, has_tax)).collect(),
            has_tax,
            subtotal: self.subtotal(),
            has_starting_balance: self.has_starting_balance(),
            discounts,
            taxes,
            tax_note,
            total: self.real_total(),
            applied_balance: self.has_applied_balance().then(|| self.applied_balance()),
            amount_due: self.amount_due(),
        })
    }

    /// Renders the invoice with the renderer from
    /// [`CashierConfigBuilder::invoice_renderer`](crate::CashierConfigBuilder::invoice_renderer)
    /// and returns the bytes of the file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingConfig`](crate::Error::MissingConfig) when no
    /// renderer is registered, [`Error::InvoiceRender`](crate::Error::InvoiceRender)
    /// when the renderer fails, and the errors of [`Invoice::document`].
    pub async fn pdf(&self, data: &InvoiceData) -> Result<Vec<u8>> {
        let cashier = crate::Cashier::current()?;
        let renderer = cashier
            .config()
            .invoice_renderer()
            .ok_or(crate::Error::MissingConfig("invoice renderer"))?;
        let document = self.document(data).await?;
        renderer
            .render(&document)
            .map_err(crate::Error::InvoiceRender)
    }

    /// Renders the invoice like [`Invoice::pdf`] and names the file after
    /// the product (or the vendor) and the month and year of the invoice,
    /// for example `example-pro_12_2026.pdf`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Invoice::pdf`].
    pub async fn download(&self, data: &InvoiceData) -> Result<InvoiceFile> {
        let name = data
            .product
            .as_deref()
            .or(data.vendor.as_deref())
            .map(slug)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "invoice".to_owned());
        let created = self.date();
        let filename = format!("{name}_{}_{}", created.month(), created.year());
        self.download_as(&filename, data).await
    }

    /// Renders the invoice like [`Invoice::pdf`] and names the file
    /// `{filename}.pdf`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Invoice::pdf`].
    pub async fn download_as(&self, filename: &str, data: &InvoiceData) -> Result<InvoiceFile> {
        Ok(InvoiceFile {
            filename: format!("{filename}.pdf"),
            bytes: self.pdf(data).await?,
        })
    }
}

fn line(item: &InvoiceLineItem, has_tax: bool) -> InvoiceDocumentLine {
    let stripe = item.as_stripe_invoice_line_item();
    let period = match (item.period_start(), item.period_end()) {
        (Some(start), Some(end)) if start != end => Some((start, end)),
        _ => None,
    };
    let tax = has_tax
        .then(|| {
            let inclusive = item.inclusive_tax_percentage();
            let exclusive = item.exclusive_tax_percentage();
            let mut parts = Vec::new();
            if inclusive != 0.0 {
                parts.push(format!("{}% incl.", percent_text(inclusive)));
            }
            if exclusive != 0.0 {
                parts.push(format!("{}%", percent_text(exclusive)));
            }
            parts.join(" + ")
        })
        .filter(|text| !text.is_empty());
    InvoiceDocumentLine {
        description: stripe.description.clone().unwrap_or_default(),
        period,
        quantity: stripe.quantity,
        tax,
        amount: item.total(),
    }
}

fn address_lines(address: &stripe_shared::Address) -> Vec<String> {
    let town = [
        address.city.as_deref(),
        address.state.as_deref(),
        address.postal_code.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    [
        address.line1.clone(),
        address.line2.clone(),
        Some(town),
        address.country.clone(),
    ]
    .into_iter()
    .flatten()
    .filter(|line| !line.is_empty())
    .collect()
}

/// Writes a percentage without trailing zeros: `20.0` as `20`, `7.25` as
/// `7.25`.
fn percent_text(percent: f64) -> String {
    let text = format!("{percent:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Lowercases `text` and joins its letters and digits with `-`.
fn slug(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_text_drops_trailing_zeros() {
        assert_eq!(percent_text(20.0), "20");
        assert_eq!(percent_text(7.25), "7.25");
        assert_eq!(percent_text(0.5), "0.5");
    }

    #[test]
    fn slug_joins_words_with_hyphens() {
        assert_eq!(slug("Example Pro: Team Plan"), "example-pro-team-plan");
        assert_eq!(slug("  "), "");
    }

    #[test]
    fn content_disposition_quotes_the_file_name() {
        let file = InvoiceFile {
            filename: "a\"b.pdf".to_owned(),
            bytes: Vec::new(),
        };
        assert_eq!(
            file.content_disposition(),
            "attachment; filename=\"a_b.pdf\""
        );
    }
}
