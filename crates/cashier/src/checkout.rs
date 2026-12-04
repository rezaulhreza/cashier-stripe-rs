//! Stripe Checkout sessions.

use serde_json::{Map, Value};
use stripe_client_core::StripeMethod;
use stripe_shared::CheckoutSession;

use crate::billable::{Billable, ManagesCustomer};
use crate::cashier::Cashier;
use crate::error::Result;
use crate::options::Options;
use crate::store::BillableId;

/// The `ui_mode` values whose session returns to one `return_url` instead of
/// a success and a cancel URL.
const EMBEDDED_UI_MODES: [&str; 4] = ["embedded", "embedded_page", "custom", "elements"];

/// A Stripe Checkout session: a page that Stripe hosts, or a form that the
/// application embeds, where the customer pays.
///
/// Send the customer to [`url`](Checkout::url) with a `303 See Other`
/// redirect, or give [`client_secret`](Checkout::client_secret) to an
/// embedded checkout.
#[derive(Debug, Clone)]
pub struct Checkout {
    owner: Option<BillableId>,
    session: Box<CheckoutSession>,
}

impl Checkout {
    /// Starts a checkout for a customer who is not a billable.
    pub fn guest() -> CheckoutBuilder {
        CheckoutBuilder::new()
    }

    /// The ID of the session, for example `"cs_test_123"`.
    #[must_use]
    pub fn id(&self) -> &str {
        self.session.id.as_str()
    }

    /// The URL of the page that Stripe hosts for the session. `None` for an
    /// embedded checkout.
    #[must_use]
    pub fn url(&self) -> Option<&str> {
        self.session.url.as_deref()
    }

    /// The client secret that an embedded checkout needs.
    #[must_use]
    pub fn client_secret(&self) -> Option<&str> {
        self.session.client_secret.as_deref()
    }

    /// The key of the billable that the session is for, or `None` for a
    /// guest.
    #[must_use]
    pub fn owner(&self) -> Option<&BillableId> {
        self.owner.as_ref()
    }

    /// The Stripe Checkout session.
    #[must_use]
    pub fn as_stripe_checkout_session(&self) -> &CheckoutSession {
        &self.session
    }
}

/// Line items for a Checkout session.
///
/// Implemented for one price ID (`&str`, `String`), lists of price IDs
/// (`[&str; N]`, `&[&str]`, `Vec<&str>`, `Vec<String>`), lists of price IDs
/// with quantities (`[(&str, u64); N]`, `Vec<(&str, u64)>`,
/// `Vec<(String, u64)>`), and full line items (`Vec<Options>`), for example
/// with `price_data`. A line item without a quantity gets quantity 1.
pub trait CheckoutItems {
    /// The line items, in order.
    fn into_line_items(self) -> Vec<Options>;
}

fn price_item(price: impl Into<String>, quantity: u64) -> Options {
    let mut item = Options::new();
    item.insert("price", price.into());
    item.insert("quantity", quantity);
    item
}

impl CheckoutItems for &str {
    fn into_line_items(self) -> Vec<Options> {
        vec![price_item(self, 1)]
    }
}

impl CheckoutItems for String {
    fn into_line_items(self) -> Vec<Options> {
        vec![price_item(self, 1)]
    }
}

impl<const N: usize> CheckoutItems for [&str; N] {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter().map(|price| price_item(price, 1)).collect()
    }
}

impl CheckoutItems for &[&str] {
    fn into_line_items(self) -> Vec<Options> {
        self.iter().map(|price| price_item(*price, 1)).collect()
    }
}

impl CheckoutItems for Vec<&str> {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter().map(|price| price_item(price, 1)).collect()
    }
}

impl CheckoutItems for Vec<String> {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter().map(|price| price_item(price, 1)).collect()
    }
}

impl<const N: usize> CheckoutItems for [(&str, u64); N] {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter()
            .map(|(price, quantity)| price_item(price, quantity))
            .collect()
    }
}

impl CheckoutItems for Vec<(&str, u64)> {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter()
            .map(|(price, quantity)| price_item(price, quantity))
            .collect()
    }
}

impl CheckoutItems for Vec<(String, u64)> {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter()
            .map(|(price, quantity)| price_item(price, quantity))
            .collect()
    }
}

impl CheckoutItems for Vec<Options> {
    fn into_line_items(self) -> Vec<Options> {
        self.into_iter()
            .map(|mut item| {
                item.insert_default("quantity", 1);
                item
            })
            .collect()
    }
}

/// Builds a Stripe Checkout session.
///
/// Set a coupon, a promotion code, the promotion code field and tax ID
/// collection, then finish with [`create`](CheckoutBuilder::create) for a
/// guest or [`create_for`](CheckoutBuilder::create_for) for a billable.
/// [`PerformsCharges::checkout`](crate::PerformsCharges::checkout) is the
/// short form for a billable without these settings.
///
/// ```no_run
/// use cashier::prelude::*;
/// use cashier::CheckoutBuilder;
///
/// # async fn run(user: &mut impl Billable) -> Result<()> {
/// let checkout = CheckoutBuilder::new()
///     .allow_promotion_codes()
///     .create_for(
///         user,
///         [("price_tshirt", 2)],
///         opts!({ "success_url": "https://example.com/thanks?session={CHECKOUT_SESSION_ID}" }),
///         Options::new(),
///     )
///     .await?;
/// println!("redirect to {:?}", checkout.url());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default)]
#[must_use = "finish the builder with `create` or `create_for`"]
pub struct CheckoutBuilder {
    coupon: Option<String>,
    promotion_code: Option<String>,
    allow_promotion_codes: bool,
    collect_tax_ids: bool,
}

impl CheckoutBuilder {
    /// Starts a builder with no discount and no tax ID collection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies a Stripe coupon to the session.
    pub fn with_coupon(mut self, coupon: impl Into<String>) -> Self {
        self.coupon = Some(coupon.into());
        self
    }

    /// Applies a Stripe promotion code, by its ID, to the session.
    pub fn with_promotion_code(mut self, promotion_code: impl Into<String>) -> Self {
        self.promotion_code = Some(promotion_code.into());
        self
    }

    /// Shows a field where the customer enters a promotion code.
    pub fn allow_promotion_codes(mut self) -> Self {
        self.allow_promotion_codes = true;
        self
    }

    /// Asks the customer for a tax ID. This is on when the configuration
    /// calculates taxes.
    pub fn collect_tax_ids(mut self) -> Self {
        self.collect_tax_ids = true;
        self
    }

    /// Creates a session for a guest: a customer who is not a billable.
    ///
    /// See [`create_for`](CheckoutBuilder::create_for) for the parameters.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`](crate::Error::NotInitialised) when
    /// there is no [`Cashier`] for the current code, and
    /// [`Error::Stripe`](crate::Error::Stripe) when Stripe fails.
    pub async fn create(
        self,
        items: impl CheckoutItems,
        session_options: Options,
    ) -> Result<Checkout> {
        let cashier = Cashier::current()?;
        let data = session_options.merged_over(self.payload(&cashier, items));
        create_session(&cashier, None, data).await
    }

    /// Creates a session for a billable, and creates its Stripe customer
    /// first when it has none.
    ///
    /// Sends `POST /checkout/sessions` with `session_options` over the
    /// builder's line items, discounts, promotion code field, automatic tax
    /// (when the configuration calculates taxes) and tax ID collection.
    /// Then these rules apply:
    ///
    /// - `mode` is `payment` unless the options set it.
    /// - `customer` is the Stripe customer of the billable.
    /// - With tax ID collection, `billing_address_collection` is `required`
    ///   and `customer_update[address]` is `auto` unless the options set
    ///   them, and `customer_update[name]` is `auto`. Stripe needs the
    ///   address of the Stripe customer to collect tax IDs, and saves the
    ///   collected address on it.
    /// - A subscription session sets
    ///   `subscription_data[metadata][is_on_session_checkout]`, and a payment
    ///   session that creates an invoice sets the same flag on the invoice
    ///   metadata, so the webhook knows the customer is present.
    /// - An embedded session (`ui_mode` of `embedded`, `embedded_page`,
    ///   `custom` or `elements`) gets the `return_url` of the configuration
    ///   unless the options set one or `redirect_on_completion` is `never`.
    ///   Any other session gets `success_url` and `cancel_url` from the
    ///   configuration, with `?checkout=success` and `?checkout=cancelled`,
    ///   unless the options set them. Without
    ///   [`checkout_return_url`](crate::CashierConfigBuilder::checkout_return_url)
    ///   these URLs are not sent.
    /// - `ui_mode` values `hosted`, `embedded` and `custom` are sent as
    ///   `hosted_page`, `embedded_page` and `elements`.
    ///
    /// Stripe puts the session ID in a URL that holds
    /// `{CHECKOUT_SESSION_ID}`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stripe`](crate::Error::Stripe) when Stripe fails, and
    /// the errors of
    /// [`ManagesCustomer::create_or_get_stripe_customer`].
    pub async fn create_for<B: Billable>(
        self,
        owner: &mut B,
        items: impl CheckoutItems,
        session_options: Options,
        customer_options: Options,
    ) -> Result<Checkout> {
        let cashier = Cashier::current()?;
        let data = session_options.merged_over(self.payload(&cashier, items));
        let customer = Box::pin(owner.create_or_get_stripe_customer(customer_options)).await?;
        let mut data = data;
        data.insert("customer", customer.id.as_str());
        create_session(&cashier, Some(owner.billable_id()), data).await
    }

    /// The parameters that the builder adds, before the session options.
    fn payload(&self, cashier: &Cashier, items: impl CheckoutItems) -> Options {
        let mut payload = Options::new();
        if self.allow_promotion_codes {
            payload.insert("allow_promotion_codes", true);
        }
        if cashier.config().calculate_taxes() {
            payload.insert("automatic_tax", serde_json::json!({ "enabled": true }));
        }
        let mut discounts = Vec::new();
        if let Some(coupon) = &self.coupon {
            discounts.push(serde_json::json!({ "coupon": coupon }));
        }
        if let Some(promotion_code) = &self.promotion_code {
            discounts.push(serde_json::json!({ "promotion_code": promotion_code }));
        }
        if !discounts.is_empty() {
            payload.insert("discounts", discounts);
        }
        let items: Vec<Value> = items
            .into_line_items()
            .into_iter()
            .map(|item| Value::Object(item.into_iter().collect()))
            .collect();
        if !items.is_empty() {
            payload.insert("line_items", items);
        }
        if cashier.config().calculate_taxes() || self.collect_tax_ids {
            payload.insert("tax_id_collection", serde_json::json!({ "enabled": true }));
        }
        payload
    }
}

/// Applies the session rules and creates the session.
async fn create_session(
    cashier: &Cashier,
    owner: Option<BillableId>,
    data: Options,
) -> Result<Checkout> {
    let mut defaults = Options::new();
    defaults.insert("mode", "payment");
    let mut data = data.merged_over(defaults);

    let collects_tax_ids = data
        .get("tax_id_collection")
        .and_then(|collection| collection.get("enabled"))
        .is_some_and(is_truthy);
    if data.contains_key("customer") && collects_tax_ids {
        data.insert_default("billing_address_collection", "required");
        let sets_address = data
            .get("customer_update")
            .and_then(|update| update.get("address"))
            .is_some();
        if !sets_address {
            set_path(&mut data, &["customer_update", "address"], "auto".into());
        }
        set_path(&mut data, &["customer_update", "name"], "auto".into());
    }

    let mode = data
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let creates_invoice = data
        .get("invoice_creation")
        .and_then(|creation| creation.get("enabled"))
        .is_some_and(is_truthy);
    if mode == "payment" && creates_invoice {
        set_path(
            &mut data,
            &[
                "invoice_creation",
                "invoice_data",
                "metadata",
                "is_on_session_checkout",
            ],
            true.into(),
        );
    } else if mode == "subscription" {
        set_path(
            &mut data,
            &["subscription_data", "metadata", "is_on_session_checkout"],
            true.into(),
        );
    }

    let ui_mode = data
        .get("ui_mode")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let return_url = cashier.config().checkout_return_url();
    if ui_mode
        .as_deref()
        .is_some_and(|mode| EMBEDDED_UI_MODES.contains(&mode))
    {
        if let Some(url) = return_url {
            data.insert_default("return_url", url);
        }
        if data.get("redirect_on_completion").and_then(Value::as_str) == Some("never") {
            data.remove("return_url");
        }
    } else if let Some(url) = return_url {
        data.insert_default("success_url", with_query(url, "checkout=success"));
        data.insert_default("cancel_url", with_query(url, "checkout=cancelled"));
    }
    if let Some(ui_mode) = ui_mode {
        let current = match ui_mode.as_str() {
            "hosted" => "hosted_page",
            "embedded" => "embedded_page",
            "custom" => "elements",
            other => other,
        };
        data.insert("ui_mode", current);
    }

    let session: Box<CheckoutSession> =
        Box::new(Box::pin(cashier.request(StripeMethod::Post, "/checkout/sessions", &data)).await?);
    Ok(Checkout { owner, session })
}

/// Whether a JSON value counts as on: `true`, a non-zero number, or a
/// non-empty string other than `"false"` and `"0"`.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty() && text != "false" && text != "0",
        Value::Null | Value::Array(_) | Value::Object(_) => false,
    }
}

/// Sets the value at `path` in `options`, creating objects on the way and
/// replacing a value on the way that is not an object.
fn set_path(options: &mut Options, path: &[&str], value: Value) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        options.insert(*first, value);
        return;
    }
    let mut root = match options.remove(first) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let mut current = &mut root;
    for (index, key) in rest.iter().enumerate() {
        if index == rest.len() - 1 {
            current.insert((*key).to_owned(), value);
            break;
        }
        let entry = current
            .entry((*key).to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let Value::Object(next) = entry else {
            break;
        };
        current = next;
    }
    options.insert(*first, Value::Object(root));
}

/// Adds `query` to `url`, after `?` or `&`.
fn with_query(url: &str, query: &str) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}{query}")
}

/// Merges `options` into `base`: objects merge key by key at every depth,
/// and any other value in `options` replaces the one in `base`.
pub(crate) fn merge_deep(base: Options, options: Options) -> Options {
    let mut merged: Map<String, Value> = base.into_iter().collect();
    for (key, value) in options {
        merge_value(&mut merged, key, value);
    }
    Options::from(merged)
}

fn merge_value(map: &mut Map<String, Value>, key: String, value: Value) {
    match (map.get_mut(&key), value) {
        (Some(Value::Object(existing)), Value::Object(incoming)) => {
            for (inner_key, inner_value) in incoming {
                merge_value(existing, inner_key, inner_value);
            }
        }
        (_, value) => {
            map.insert(key, value);
        }
    }
}
