//! Shared helpers for the integration tests.
#![allow(dead_code, reason = "every test target uses a different part")]

use cashier::{Billable, store::BillableId};

/// A minimal Stripe customer object that `stripe_shared::Customer` can decode.
pub fn customer_json(id: &str) -> String {
    serde_json::json!({
        "object": "customer",
        "id": id,
        "created": 1_700_000_000,
        "livemode": false,
    })
    .to_string()
}

/// A billable with an integer key, a name and an email address.
#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub name: Option<String>,
    pub email: Option<String>,
    pub stripe_id: Option<String>,
}

impl User {
    /// Ada Lovelace, the user with key 1 and no Stripe customer.
    pub fn ada() -> Self {
        Self {
            id: 1,
            name: Some("Ada Lovelace".to_owned()),
            email: Some("ada@example.com".to_owned()),
            stripe_id: None,
        }
    }

    /// Ada Lovelace with the given Stripe customer ID.
    pub fn with_stripe_id(stripe_id: &str) -> Self {
        Self {
            stripe_id: Some(stripe_id.to_owned()),
            ..Self::ada()
        }
    }
}

impl Billable for User {
    fn billable_id(&self) -> BillableId {
        BillableId::Int(self.id)
    }

    fn stripe_id(&self) -> Option<&str> {
        self.stripe_id.as_deref()
    }

    fn set_stripe_id(&mut self, stripe_id: Option<String>) {
        self.stripe_id = stripe_id;
    }

    fn stripe_name(&self) -> Option<String> {
        self.name.clone()
    }

    fn stripe_email(&self) -> Option<String> {
        self.email.clone()
    }
}

/// A minimal Stripe payment intent object with the given status.
pub fn payment_intent_json(id: &str, status: &str) -> String {
    serde_json::json!({
        "object": "payment_intent",
        "id": id,
        "amount": 1000,
        "amount_capturable": 0,
        "amount_received": 0,
        "capture_method": "automatic",
        "confirmation_method": "automatic",
        "created": 1_700_000_000,
        "currency": "usd",
        "livemode": false,
        "metadata": {},
        "payment_method_types": ["card"],
        "status": status,
        "client_secret": format!("{id}_secret_x"),
    })
    .to_string()
}

/// A Stripe price object. `meter` makes it a metered price.
pub fn price_json(id: &str, product: &str, meter: Option<&str>) -> serde_json::Value {
    let mut recurring = serde_json::json!({
        "interval": "month",
        "interval_count": 1,
        "usage_type": if meter.is_some() { "metered" } else { "licensed" },
    });
    if let Some(meter) = meter {
        recurring["meter"] = serde_json::json!(meter);
    }
    serde_json::json!({
        "object": "price",
        "id": id,
        "active": true,
        "billing_scheme": "per_unit",
        "created": 1_700_000_000,
        "currency": "usd",
        "livemode": false,
        "metadata": {},
        "product": product,
        "recurring": recurring,
        "type": "recurring",
        "unit_amount": 1000,
    })
}

/// One item of a Stripe subscription.
#[derive(Debug, Clone)]
pub struct StripeItem {
    pub id: &'static str,
    pub price: &'static str,
    pub product: &'static str,
    pub quantity: Option<u64>,
    pub meter: Option<&'static str>,
    pub period_start: i64,
    pub period_end: i64,
}

impl StripeItem {
    /// A licensed item with the given IDs and quantity, in a period from
    /// 1 700 000 000 to 1 702 592 000.
    pub fn new(id: &'static str, price: &'static str, quantity: Option<u64>) -> Self {
        Self {
            id,
            price,
            product: "prod_1",
            quantity,
            meter: None,
            period_start: 1_700_000_000,
            period_end: 1_702_592_000,
        }
    }

    /// The Stripe subscription item object.
    pub fn json(&self, subscription: &str) -> serde_json::Value {
        serde_json::json!({
            "object": "subscription_item",
            "id": self.id,
            "created": 1_700_000_000,
            "current_period_start": self.period_start,
            "current_period_end": self.period_end,
            "discounts": [],
            "metadata": {},
            "plan": {
                "object": "plan",
                "id": self.price,
                "active": true,
                "billing_scheme": "per_unit",
                "created": 1_700_000_000,
                "currency": "usd",
                "interval": "month",
                "interval_count": 1,
                "livemode": false,
                "usage_type": if self.meter.is_some() { "metered" } else { "licensed" },
            },
            "price": price_json(self.price, self.product, self.meter),
            "quantity": self.quantity,
            "subscription": subscription,
        })
    }
}

/// A Stripe subscription object with the given status and items.
pub fn subscription_value(id: &str, status: &str, items: &[StripeItem]) -> serde_json::Value {
    serde_json::json!({
        "object": "subscription",
        "id": id,
        "automatic_tax": { "enabled": false },
        "billing_cycle_anchor": 1_700_000_000,
        "billing_mode": { "type": "classic" },
        "billing_schedules": [],
        "cancel_at_period_end": false,
        "collection_method": "charge_automatically",
        "created": 1_700_000_000,
        "currency": "usd",
        "customer": "cus_123",
        "discounts": [],
        "invoice_settings": { "issuer": { "type": "self" } },
        "items": {
            "object": "list",
            "data": items.iter().map(|item| item.json(id)).collect::<Vec<_>>(),
            "has_more": false,
            "url": "/v1/subscription_items",
        },
        "livemode": false,
        "metadata": {},
        "start_date": 1_700_000_000,
        "status": status,
    })
}

/// [`subscription_value`] as a response body.
pub fn subscription_json(id: &str, status: &str, items: &[StripeItem]) -> String {
    subscription_value(id, status, items).to_string()
}

/// A card payment method of the given brand and last four digits, attached
/// to `customer` when it is set.
pub fn card_json(id: &str, brand: &str, last4: &str, customer: Option<&str>) -> String {
    card_value(id, brand, last4, customer).to_string()
}

/// [`card_json`] as a JSON value.
pub fn card_value(id: &str, brand: &str, last4: &str, customer: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "object": "payment_method",
        "id": id,
        "billing_details": {},
        "created": 1_700_000_000,
        "livemode": false,
        "type": "card",
        "customer": customer,
        "card": {
            "brand": brand,
            "exp_month": 12,
            "exp_year": 2030,
            "funding": "credit",
            "last4": last4,
        },
    })
}

/// A Stripe customer whose default payment method is `default`.
pub fn customer_with_default_json(id: &str, default: Option<&str>) -> String {
    serde_json::json!({
        "object": "customer",
        "id": id,
        "created": 1_700_000_000,
        "livemode": false,
        "invoice_settings": { "default_payment_method": default },
    })
    .to_string()
}

/// A subscription whose latest invoice was paid by `payment_intent`, as
/// Stripe returns it with `latest_invoice.payments` expanded. Only the fields
/// on that path are present.
pub fn latest_payment_json(subscription: &str, payment_intent: &str) -> String {
    serde_json::json!({
        "object": "subscription",
        "id": subscription,
        "latest_invoice": {
            "object": "invoice",
            "payments": {
                "object": "list",
                "data": [{ "payment": { "type": "payment_intent", "payment_intent": payment_intent } }],
            },
        },
    })
    .to_string()
}

/// A Stripe coupon that takes `percent_off` percent or `amount_off` off.
pub fn coupon_value(
    id: &str,
    percent_off: Option<f64>,
    amount_off: Option<i64>,
) -> serde_json::Value {
    serde_json::json!({
        "object": "coupon",
        "id": id,
        "name": null,
        "amount_off": amount_off,
        "currency": amount_off.map(|_| "usd"),
        "percent_off": percent_off,
        "created": 1_700_000_000,
        "duration": "forever",
        "livemode": false,
        "times_redeemed": 0,
        "valid": true,
    })
}

/// A Stripe promotion code with the given code and coupon (an ID or an
/// object).
pub fn promotion_code_value(id: &str, code: &str, coupon: serde_json::Value) -> serde_json::Value {
    let mut value = serde_json::json!({
        "object": "promotion_code",
        "id": id,
        "active": true,
        "code": code,
        "created": 1_700_000_000,
        "livemode": false,
        "times_redeemed": 0,
        "promotion": { "type": "coupon" },
        "restrictions": { "first_time_transaction": false },
    });
    value["promotion"]["coupon"] = coupon;
    value
}

/// A Stripe discount from `coupon` (an ID or an object) and, when it is set,
/// `promotion_code` (an ID or an object).
pub fn discount_value(
    id: &str,
    coupon: serde_json::Value,
    promotion_code: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut value = serde_json::json!({
        "object": "discount",
        "id": id,
        "start": 1_700_000_000,
        "end": null,
        "source": { "type": "coupon" },
    });
    value["source"]["coupon"] = coupon;
    value["promotion_code"] = promotion_code.unwrap_or_default();
    value
}

/// A stored subscription of billable 1 with one item of `price_1`.
pub fn new_subscription(
    type_: &str,
    stripe_id: &str,
    status: cashier::stripe_shared::SubscriptionStatus,
) -> cashier::store::NewSubscription {
    cashier::store::NewSubscription {
        billable_id: BillableId::Int(1),
        type_: type_.to_owned(),
        stripe_id: stripe_id.to_owned(),
        stripe_status: status,
        stripe_price: Some("price_1".to_owned()),
        quantity: Some(1),
        trial_ends_at: None,
        ends_at: None,
        items: vec![cashier::store::NewSubscriptionItem {
            stripe_id: format!("si_{stripe_id}"),
            stripe_product: "prod_1".to_owned(),
            stripe_price: "price_1".to_owned(),
            meter_id: None,
            quantity: Some(1),
            meter_event_name: None,
        }],
    }
}

/// A Stripe invoice of `customer`. `id` is `None` for an upcoming invoice.
pub fn invoice_value(id: Option<&str>, customer: &str, status: &str) -> serde_json::Value {
    serde_json::json!({
        "object": "invoice",
        "id": id,
        "customer": customer,
        "status": status,
        "amount_due": 0,
        "amount_overpaid": 0,
        "amount_paid": 0,
        "amount_remaining": 0,
        "amount_shipping": 0,
        "attempt_count": 0,
        "attempted": false,
        "automatic_tax": { "enabled": false },
        "collection_method": "charge_automatically",
        "created": 1_700_000_000,
        "currency": "usd",
        "default_tax_rates": [],
        "discounts": [],
        "issuer": { "type": "self" },
        "lines": { "object": "list", "data": [], "has_more": false, "url": "/v1/invoices/lines" },
        "livemode": false,
        "payment_settings": {},
        "period_end": 1_700_000_000,
        "period_start": 1_700_000_000,
        "post_payment_credit_notes_amount": 0,
        "pre_payment_credit_notes_amount": 0,
        "starting_balance": 0,
        "status_transitions": {},
        "subtotal": 0,
        "total": 0,
    })
}

/// A Stripe tax rate.
pub fn tax_rate_value(id: &str, percentage: f64, inclusive: bool) -> serde_json::Value {
    serde_json::json!({
        "object": "tax_rate",
        "id": id,
        "active": true,
        "created": 1_700_000_000,
        "display_name": "VAT",
        "inclusive": inclusive,
        "livemode": false,
        "percentage": percentage,
    })
}

/// A tax amount of an invoice or line, from `tax_rate` (an ID or an object).
pub fn tax_value(
    amount: i64,
    tax_rate: serde_json::Value,
    behavior: &str,
    taxable_amount: i64,
) -> serde_json::Value {
    let mut value = serde_json::json!({
        "amount": amount,
        "tax_behavior": behavior,
        "taxability_reason": "standard_rated",
        "taxable_amount": taxable_amount,
        "type": "tax_rate_details",
        "tax_rate_details": {},
    });
    value["tax_rate_details"]["tax_rate"] = tax_rate;
    value
}

/// A Stripe invoice line item from an invoice item.
pub fn line_value(id: &str, amount: i64) -> serde_json::Value {
    serde_json::json!({
        "object": "line_item",
        "id": id,
        "amount": amount,
        "currency": "usd",
        "discountable": true,
        "discounts": [],
        "livemode": false,
        "metadata": {},
        "period": { "start": 1_700_000_000, "end": 1_702_592_000 },
        "subtotal": amount,
        "quantity": 1,
        "parent": {
            "type": "invoice_item_details",
            "invoice_item_details": { "invoice_item": format!("ii_{id}"), "proration": false },
        },
    })
}

/// A Stripe invoice item of `customer`.
pub fn invoice_item_json(id: &str, customer: &str, amount: i64) -> String {
    serde_json::json!({
        "object": "invoiceitem",
        "id": id,
        "amount": amount,
        "currency": "usd",
        "customer": customer,
        "date": 1_700_000_000,
        "discountable": true,
        "livemode": false,
        "period": { "start": 1_700_000_000, "end": 1_700_000_000 },
        "proration": false,
        "quantity": 1,
        "quantity_decimal": "1",
    })
    .to_string()
}

/// A Stripe list object.
pub fn list_json(url: &str, data: &[serde_json::Value]) -> String {
    serde_json::json!({ "object": "list", "data": data, "has_more": false, "url": url }).to_string()
}

/// A store in which another writer stores `rival` right after the first
/// lookup of its Stripe ID misses, as a webhook running at the same time as
/// the subscription builder does.
#[derive(Debug, Clone)]
pub struct RacingStore {
    pub inner: cashier::store::MemoryStore,
    rival: std::sync::Arc<std::sync::Mutex<Option<cashier::store::NewSubscription>>>,
}

impl RacingStore {
    pub fn new(inner: cashier::store::MemoryStore, rival: cashier::store::NewSubscription) -> Self {
        Self {
            inner,
            rival: std::sync::Arc::new(std::sync::Mutex::new(Some(rival))),
        }
    }
}

#[cashier::async_trait]
impl cashier::store::Store for RacingStore {
    async fn find_billable_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<cashier::store::BillableRecord>, cashier::store::StoreError> {
        self.inner.find_billable_by_stripe_id(stripe_id).await
    }

    async fn set_billable_stripe_id(
        &self,
        id: &BillableId,
        stripe_id: Option<&str>,
    ) -> Result<(), cashier::store::StoreError> {
        self.inner.set_billable_stripe_id(id, stripe_id).await
    }

    async fn find_billable(
        &self,
        id: &BillableId,
    ) -> Result<Option<cashier::store::BillableRecord>, cashier::store::StoreError> {
        self.inner.find_billable(id).await
    }

    async fn set_billable_payment_method(
        &self,
        id: &BillableId,
        pm_type: Option<&str>,
        pm_last_four: Option<&str>,
    ) -> Result<(), cashier::store::StoreError> {
        self.inner
            .set_billable_payment_method(id, pm_type, pm_last_four)
            .await
    }

    async fn set_billable_trial_ends_at(
        &self,
        id: &BillableId,
        trial_ends_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), cashier::store::StoreError> {
        self.inner
            .set_billable_trial_ends_at(id, trial_ends_at)
            .await
    }

    async fn insert_subscription(
        &self,
        subscription: &cashier::store::NewSubscription,
    ) -> Result<cashier::store::SubscriptionRecord, cashier::store::StoreError> {
        self.inner.insert_subscription(subscription).await
    }

    async fn update_subscription(
        &self,
        subscription: &cashier::store::SubscriptionRecord,
    ) -> Result<(), cashier::store::StoreError> {
        self.inner.update_subscription(subscription).await
    }

    async fn delete_subscription(&self, id: i64) -> Result<(), cashier::store::StoreError> {
        self.inner.delete_subscription(id).await
    }

    async fn find_subscription_by_stripe_id(
        &self,
        stripe_id: &str,
    ) -> Result<Option<cashier::store::SubscriptionRecord>, cashier::store::StoreError> {
        let found = self.inner.find_subscription_by_stripe_id(stripe_id).await?;
        let rival = self
            .rival
            .lock()
            .ok()
            .and_then(|mut rival| rival.take_if(|rival| rival.stripe_id == stripe_id));
        if let Some(rival) = rival {
            self.inner.insert_subscription(&rival).await?;
        }
        Ok(found)
    }

    async fn subscriptions(
        &self,
        query: &cashier::store::SubscriptionQuery,
    ) -> Result<Vec<cashier::store::SubscriptionRecord>, cashier::store::StoreError> {
        self.inner.subscriptions(query).await
    }

    async fn upsert_subscription_item(
        &self,
        subscription_id: i64,
        item: &cashier::store::NewSubscriptionItem,
    ) -> Result<cashier::store::SubscriptionItemRecord, cashier::store::StoreError> {
        self.inner
            .upsert_subscription_item(subscription_id, item)
            .await
    }

    async fn update_subscription_item(
        &self,
        item: &cashier::store::SubscriptionItemRecord,
    ) -> Result<(), cashier::store::StoreError> {
        self.inner.update_subscription_item(item).await
    }

    async fn delete_subscription_items(
        &self,
        subscription_id: i64,
        keep_stripe_ids: &[&str],
    ) -> Result<(), cashier::store::StoreError> {
        self.inner
            .delete_subscription_items(subscription_id, keep_stripe_ids)
            .await
    }
}
