//! The page layout of a PDF invoice.

use cashier::InvoiceDocument;
use chrono::{DateTime, Utc};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str, TextStr};

use crate::text::{Font, encode, width, wrap};

const MARGIN: f32 = 50.0;
/// Space kept free at the bottom of each page for the page number.
const FOOTER: f32 = 30.0;
const BODY: f32 = 9.5;
const SMALL: f32 = 8.0;
const LINE: f32 = 13.0;

const TEXT: Colour = Colour(0.13, 0.14, 0.16);
const MUTED: Colour = Colour(0.42, 0.45, 0.49);
const RULE: Colour = Colour(0.84, 0.86, 0.88);

const REGULAR: Name<'static> = Name(b"F1");
const BOLD: Name<'static> = Name(b"F2");

#[derive(Debug, Clone, Copy)]
struct Colour(f32, f32, f32);

/// The content of each page, filled from the top down.
struct Pages {
    width: f32,
    height: f32,
    contents: Vec<Content>,
    /// The baseline of the next line on the current page.
    y: f32,
}

impl Pages {
    fn new((width, height): (f32, f32)) -> Self {
        Self {
            width,
            height,
            contents: vec![Content::new()],
            y: height - MARGIN,
        }
    }

    fn right(&self) -> f32 {
        self.width - MARGIN
    }

    fn content(&mut self) -> &mut Content {
        // `contents` starts with one page and only grows.
        let last = self.contents.len() - 1;
        &mut self.contents[last]
    }

    /// Starts a new page when less than `needed` points are left.
    /// Returns whether it did.
    fn ensure(&mut self, needed: f32) -> bool {
        if self.y - needed < MARGIN + FOOTER {
            self.contents.push(Content::new());
            self.y = self.height - MARGIN;
            true
        } else {
            false
        }
    }

    fn text(&mut self, x: f32, y: f32, text: &str, font: Font, size: f32, colour: Colour) {
        draw(self.content(), x, y, text, font, size, colour);
    }

    fn text_right(
        &mut self,
        right: f32,
        y: f32,
        text: &str,
        font: Font,
        size: f32,
        colour: Colour,
    ) {
        let x = right - width(text, font, size);
        self.text(x, y, text, font, size, colour);
    }

    fn rule(&mut self, y: f32, from: f32, to: f32) {
        self.content()
            .set_stroke_rgb(RULE.0, RULE.1, RULE.2)
            .set_line_width(0.6)
            .move_to(from, y)
            .line_to(to, y)
            .stroke();
    }
}

/// Writes `document` as a PDF with pages of `size` points.
pub(crate) fn render(document: &InvoiceDocument, size: (f32, f32)) -> Vec<u8> {
    let mut pages = Pages::new(size);
    let title = document.data.header.as_deref().unwrap_or("Invoice");

    header(&mut pages, document, title);
    parties(&mut pages, document);
    if let Some(description) = document.description.as_deref().filter(|d| !d.is_empty()) {
        let max = pages.right() - MARGIN;
        for line in wrap(description, Font::Regular, BODY, max) {
            pages.ensure(LINE);
            pages.text(MARGIN, pages.y, &line, Font::Regular, BODY, MUTED);
            pages.y -= LINE;
        }
        pages.y -= LINE;
    }
    lines(&mut pages, document);
    totals(&mut pages, document);
    footers(&mut pages, title, document.number.as_deref());
    write(pages, document, title)
}

/// The title on the left and your business details on the right.
fn header(pages: &mut Pages, document: &InvoiceDocument, title: &str) {
    let top = pages.y;
    pages.text(MARGIN, top - 8.0, title, Font::Bold, 22.0, TEXT);

    let data = &document.data;
    let mut vendor: Vec<(String, Font)> = Vec::new();
    if let Some(name) = data.vendor.as_deref().or(document.account_name.as_deref()) {
        vendor.push((name.to_owned(), Font::Bold));
    }
    for line in [
        &data.street,
        &data.location,
        &data.phone,
        &data.email,
        &data.url,
    ]
    .into_iter()
    .flatten()
    {
        vendor.push((line.clone(), Font::Regular));
    }
    if let Some(vat) = &data.vendor_vat {
        vendor.push((format!("VAT {vat}"), Font::Regular));
    }
    for id in &document.account_tax_ids {
        vendor.push((id.clone(), Font::Regular));
    }

    let mut y = top;
    for (line, font) in &vendor {
        let colour = if *font == Font::Bold { TEXT } else { MUTED };
        pages.text_right(pages.right(), y, line, *font, BODY, colour);
        y -= LINE;
    }
    pages.y = y.min(top - 30.0) - 22.0;
}

/// The invoice details on the left and the customer on the right.
fn parties(pages: &mut Pages, document: &InvoiceDocument) {
    let top = pages.y;
    let label_width = 80.0;

    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(number) = &document.number {
        rows.push(("Invoice number", number.clone()));
    }
    rows.push(("Date", date(document.date)));
    if let Some(due) = document.due_date {
        rows.push(("Due date", date(due)));
    }
    if let Some(product) = &document.data.product {
        rows.push(("Product", product.clone()));
    }
    if document.paid {
        rows.push(("Status", "Paid".to_owned()));
    }
    let mut y = top;
    for (label, value) in &rows {
        pages.text(MARGIN, y, label, Font::Regular, BODY, MUTED);
        pages.text(MARGIN + label_width, y, value, Font::Regular, BODY, TEXT);
        y -= LINE;
    }
    let left_bottom = y;

    let column = pages.width / 2.0 + 20.0;
    let max = pages.right() - column;
    let mut y = top;
    pages.text(column, y, "Bill to", Font::Regular, BODY, MUTED);
    y -= LINE;
    let mut customer: Vec<(String, Font)> = Vec::new();
    if let Some(name) = &document.customer_name {
        customer.push((name.clone(), Font::Bold));
    }
    for line in document
        .customer_email
        .iter()
        .chain(&document.customer_phone)
        .chain(&document.customer_address)
        .chain(&document.customer_tax_ids)
    {
        customer.push((line.clone(), Font::Regular));
    }
    for (line, font) in customer {
        for part in wrap(&line, font, BODY, max) {
            pages.text(column, y, &part, font, BODY, TEXT);
            y -= LINE;
        }
    }
    pages.y = left_bottom.min(y) - 16.0;
}

/// The column positions of the line table.
struct Columns {
    description: f32,
    description_width: f32,
    quantity_right: f32,
    tax_right: Option<f32>,
    amount_right: f32,
}

impl Columns {
    fn new(pages: &Pages, has_tax: bool) -> Self {
        let amount_right = pages.right();
        let tax_right = has_tax.then_some(amount_right - 90.0);
        let quantity_right = tax_right.unwrap_or(amount_right - 90.0) - 70.0;
        Self {
            description: MARGIN,
            description_width: quantity_right - 40.0 - MARGIN,
            quantity_right,
            tax_right,
            amount_right,
        }
    }
}

fn table_head(pages: &mut Pages, columns: &Columns) {
    let y = pages.y;
    pages.text(
        columns.description,
        y,
        "Description",
        Font::Bold,
        SMALL,
        MUTED,
    );
    pages.text_right(columns.quantity_right, y, "Qty", Font::Bold, SMALL, MUTED);
    if let Some(tax_right) = columns.tax_right {
        pages.text_right(tax_right, y, "Tax", Font::Bold, SMALL, MUTED);
    }
    pages.text_right(columns.amount_right, y, "Amount", Font::Bold, SMALL, MUTED);
    pages.rule(y - 6.0, MARGIN, pages.right());
    pages.y -= 20.0;
}

fn lines(pages: &mut Pages, document: &InvoiceDocument) {
    let columns = Columns::new(pages, document.has_tax);
    pages.ensure(40.0);
    table_head(pages, &columns);

    for line in &document.lines {
        let description = wrap(
            &line.description,
            Font::Regular,
            BODY,
            columns.description_width,
        );
        let period = line
            .period
            .map(|(start, end)| format!("{} - {}", date(start), date(end)));
        #[allow(clippy::cast_precision_loss, reason = "a line has a few lines of text")]
        let height =
            description.len() as f32 * LINE + if period.is_some() { 11.0 } else { 0.0 } + 8.0;
        if pages.ensure(height) {
            table_head(pages, &columns);
        }

        let top = pages.y;
        if let Some(quantity) = line.quantity {
            pages.text_right(
                columns.quantity_right,
                top,
                &quantity.to_string(),
                Font::Regular,
                BODY,
                TEXT,
            );
        }
        if let (Some(tax_right), Some(tax)) = (columns.tax_right, &line.tax) {
            pages.text_right(tax_right, top, tax, Font::Regular, BODY, TEXT);
        }
        pages.text_right(
            columns.amount_right,
            top,
            &line.amount,
            Font::Regular,
            BODY,
            TEXT,
        );
        for part in &description {
            pages.text(
                columns.description,
                pages.y,
                part,
                Font::Regular,
                BODY,
                TEXT,
            );
            pages.y -= LINE;
        }
        if let Some(period) = &period {
            pages.text(
                columns.description,
                pages.y + 2.0,
                period,
                Font::Regular,
                SMALL,
                MUTED,
            );
            pages.y -= 11.0;
        }
        pages.rule(pages.y + 6.0, MARGIN, pages.right());
        pages.y -= 8.0;
    }
    pages.y -= 6.0;
}

fn totals(pages: &mut Pages, document: &InvoiceDocument) {
    let amount_right = pages.right();
    let label_right = amount_right - 100.0;
    let label_width = 240.0;

    let mut rows: Vec<(String, String, Font)> = Vec::new();
    if !document.discounts.is_empty() || document.has_tax || document.has_starting_balance {
        rows.push((
            "Subtotal".to_owned(),
            document.subtotal.clone(),
            Font::Regular,
        ));
    }
    for discount in &document.discounts {
        rows.push((
            discount.label.clone(),
            discount.amount.clone(),
            Font::Regular,
        ));
    }
    if let Some(note) = document.tax_note {
        rows.push((note.to_string(), String::new(), Font::Regular));
    }
    for tax in &document.taxes {
        rows.push((tax.label.clone(), tax.amount.clone(), Font::Regular));
    }
    rows.push(("Total".to_owned(), document.total.clone(), Font::Bold));
    if let Some(applied) = &document.applied_balance {
        rows.push(("Applied balance".to_owned(), applied.clone(), Font::Regular));
    }
    rows.push((
        "Amount due".to_owned(),
        document.amount_due.clone(),
        Font::Bold,
    ));

    for (label, amount, font) in rows {
        let parts = wrap(&label, font, BODY, label_width);
        #[allow(
            clippy::cast_precision_loss,
            reason = "a label has a few lines of text"
        )]
        let height = parts.len() as f32 * LINE + 4.0;
        pages.ensure(height);
        if label == "Total" {
            pages.rule(pages.y + 10.0, label_right - label_width, amount_right);
        }
        pages.text_right(amount_right, pages.y, &amount, font, BODY, TEXT);
        for part in parts {
            let colour = if font == Font::Bold { TEXT } else { MUTED };
            pages.text_right(label_right, pages.y, &part, font, BODY, colour);
            pages.y -= LINE;
        }
        pages.y -= 4.0;
    }
}

/// Writes the title, number and page number at the bottom of every page.
fn footers(pages: &mut Pages, title: &str, number: Option<&str>) {
    let count = pages.contents.len();
    let left = match number {
        Some(number) => format!("{title} {number}"),
        None => title.to_owned(),
    };
    let right = pages.right();
    for (index, content) in pages.contents.iter_mut().enumerate() {
        let page = format!("Page {} of {count}", index + 1);
        let y = MARGIN - 10.0;
        draw(content, MARGIN, y, &left, Font::Regular, SMALL, MUTED);
        let x = right - width(&page, Font::Regular, SMALL);
        draw(content, x, y, &page, Font::Regular, SMALL, MUTED);
    }
}

/// Draws `text` with its baseline starting at `x`, `y`.
fn draw(content: &mut Content, x: f32, y: f32, text: &str, font: Font, size: f32, colour: Colour) {
    let encoded = encode(text);
    let name = match font {
        Font::Regular => REGULAR,
        Font::Bold => BOLD,
    };
    content
        .set_fill_rgb(colour.0, colour.1, colour.2)
        .begin_text()
        .set_font(name, size)
        .next_line(x, y)
        .show(Str(&encoded))
        .end_text();
}

fn write(pages: Pages, document: &InvoiceDocument, title: &str) -> Vec<u8> {
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let regular = Ref::new(3);
    let bold = Ref::new(4);
    let info = Ref::new(5);
    let count = pages.contents.len();
    let ids: Vec<(Ref, Ref)> = (0..count)
        .map(|index| {
            // Object numbers stay small: two per page after the first five.
            let base = i32::try_from(6 + 2 * index).unwrap_or(i32::MAX - 1);
            (Ref::new(base), Ref::new(base + 1))
        })
        .collect();

    let mut pdf = Pdf::new();
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree)
        .kids(ids.iter().map(|(page, _)| *page))
        .count(i32::try_from(count).unwrap_or(i32::MAX));
    for (content, (page_id, content_id)) in pages.contents.into_iter().zip(&ids) {
        let mut page = pdf.page(*page_id);
        page.media_box(Rect::new(0.0, 0.0, pages.width, pages.height))
            .parent(tree)
            .contents(*content_id);
        page.resources()
            .fonts()
            .pair(REGULAR, regular)
            .pair(BOLD, bold);
        page.finish();
        pdf.stream(*content_id, &content.finish());
    }
    pdf.type1_font(regular)
        .base_font(Name(b"Helvetica"))
        .encoding_predefined(Name(b"WinAnsiEncoding"));
    pdf.type1_font(bold)
        .base_font(Name(b"Helvetica-Bold"))
        .encoding_predefined(Name(b"WinAnsiEncoding"));
    let full_title = match &document.number {
        Some(number) => format!("{title} {number}"),
        None => title.to_owned(),
    };
    pdf.document_info(info)
        .title(TextStr(&full_title))
        .producer(TextStr("cashier-stripe-rs-pdf"));
    pdf.finish()
}

fn date(value: DateTime<Utc>) -> String {
    value.format("%-d %b %Y").to_string()
}
