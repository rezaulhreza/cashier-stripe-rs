//! The fields of Stripe event objects that the built-in handlers read.
//!
//! Each struct holds only what a handler needs, so an event from an endpoint
//! on another API version still decodes.

use std::collections::HashMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::error::{Error, Result};

/// Decodes the `data.object` of an event.
pub(super) fn object<T: for<'de> Deserialize<'de>>(payload: &Value, event_type: &str) -> Result<T> {
    let object = payload.pointer("/data/object").ok_or_else(|| {
        Error::InvalidWebhookPayload(format!("the {event_type} event has no data.object"))
    })?;
    T::deserialize(object).map_err(|error| {
        Error::InvalidWebhookPayload(format!("the {event_type} event object is invalid: {error}"))
    })
}

/// Metadata as Stripe sends it: string values, or `null`.
type Metadata = Option<HashMap<String, String>>;

/// Whether `metadata` has a non-empty value for `key`.
fn is_set(metadata: Option<&HashMap<String, String>>, key: &str) -> bool {
    metadata
        .and_then(|metadata| metadata.get(key))
        .is_some_and(|value| !value.is_empty())
}

/// A Stripe subscription.
#[derive(Debug, Deserialize)]
pub(super) struct Subscription {
    pub id: String,
    pub customer: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub metadata: Metadata,
    #[serde(default)]
    pub items: Option<ItemList>,
    #[serde(default, deserialize_with = "trial_end")]
    pub trial_end: TrialEnd,
    #[serde(default)]
    pub cancel_at_period_end: Option<bool>,
    #[serde(default)]
    pub cancel_at: Option<i64>,
    #[serde(default)]
    pub canceled_at: Option<i64>,
}

impl Subscription {
    /// The name of the subscription in the application: `metadata.type`,
    /// then `metadata.name`, then `"default"` for a subscription made
    /// elsewhere, such as the Stripe dashboard.
    pub fn type_name(&self) -> String {
        let metadata = self.metadata.as_ref();
        metadata
            .and_then(|metadata| metadata.get("type").or_else(|| metadata.get("name")))
            .map_or_else(|| "default".to_owned(), Clone::clone)
    }
}

/// The `trial_end` field of a subscription, which tells a `null` from a
/// missing field.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrialEnd {
    /// The event leaves the field out.
    #[default]
    Missing,
    /// The field is `null`: the subscription has no trial.
    Cleared,
    /// The trial ends at this Stripe timestamp.
    At(i64),
}

impl TrialEnd {
    /// The timestamp of the trial end, if the event has one.
    pub fn at(self) -> Option<i64> {
        match self {
            Self::At(seconds) => Some(seconds),
            Self::Missing | Self::Cleared => None,
        }
    }
}

/// The items of a subscription.
#[derive(Debug, Deserialize)]
pub(super) struct ItemList {
    pub data: Vec<Item>,
}

impl ItemList {
    /// The price and quantity of the only item, or `None` for both when
    /// there are several items or none.
    pub fn single_price(&self) -> (Option<String>, Option<u64>) {
        match self.data.as_slice() {
            [only] => (Some(only.price.id.clone()), only.quantity),
            _ => (None, None),
        }
    }

    /// The latest period end of the items, when any item has one.
    pub fn current_period_end(&self) -> Option<i64> {
        self.data
            .iter()
            .filter_map(|item| item.current_period_end)
            .max()
    }
}

/// A Stripe subscription item.
#[derive(Debug, Deserialize)]
pub(super) struct Item {
    pub id: String,
    pub price: Price,
    #[serde(default)]
    pub quantity: Option<u64>,
    #[serde(default)]
    pub current_period_end: Option<i64>,
}

/// The price of a subscription item.
#[derive(Debug, Deserialize)]
pub(super) struct Price {
    pub id: String,
    pub product: String,
    #[serde(default)]
    pub recurring: Option<Recurring>,
}

/// The recurring part of a price.
#[derive(Debug, Deserialize)]
pub(super) struct Recurring {
    #[serde(default)]
    pub meter: Option<String>,
}

/// A Stripe customer.
#[derive(Debug, Deserialize)]
pub(super) struct Customer {
    pub id: String,
}

/// An object that belongs to a Stripe customer, such as a payment method.
#[derive(Debug, Deserialize)]
pub(super) struct CustomerOwned {
    #[serde(default)]
    pub customer: Option<String>,
}

/// A Stripe invoice.
#[derive(Debug, Deserialize)]
pub(super) struct Invoice {
    pub id: String,
    #[serde(default)]
    pub customer: Option<String>,
    #[serde(default)]
    pub metadata: Metadata,
    #[serde(default)]
    pub parent: Option<InvoiceParent>,
}

impl Invoice {
    /// Whether the invoice belongs to a checkout that the customer completes
    /// in the browser. The flag is on the invoice for a one-time payment, and
    /// on the subscription metadata for a subscription.
    pub fn is_on_session_checkout(&self) -> bool {
        const FLAG: &str = "is_on_session_checkout";
        is_set(self.metadata.as_ref(), FLAG)
            || is_set(
                self.subscription_details()
                    .and_then(|details| details.metadata.as_ref()),
                FLAG,
            )
    }

    /// The Stripe subscription ID of a subscription invoice.
    pub fn subscription(&self) -> Option<&str> {
        self.subscription_details()?.subscription.as_deref()
    }

    fn subscription_details(&self) -> Option<&SubscriptionDetails> {
        self.parent.as_ref()?.subscription_details.as_ref()
    }
}

/// What an invoice was made for.
#[derive(Debug, Deserialize)]
pub(super) struct InvoiceParent {
    #[serde(default)]
    pub subscription_details: Option<SubscriptionDetails>,
}

/// The subscription of a subscription invoice.
#[derive(Debug, Deserialize)]
pub(super) struct SubscriptionDetails {
    #[serde(default)]
    pub subscription: Option<String>,
    #[serde(default)]
    pub metadata: Metadata,
}

/// Reads a present `trial_end` field. A missing one is `TrialEnd::Missing`
/// through `#[serde(default)]`.
fn trial_end<'de, D: Deserializer<'de>>(deserializer: D) -> Result<TrialEnd, D::Error> {
    Ok(Option::<i64>::deserialize(deserializer)?.map_or(TrialEnd::Cleared, TrialEnd::At))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test reports a failure by panicking")]
mod tests {
    use serde_json::json;

    use super::*;

    fn subscription(value: &Value) -> Subscription {
        object(&json!({ "data": { "object": value } }), "test").unwrap()
    }

    #[test]
    fn trial_end_tells_null_from_missing() {
        let base = json!({ "id": "sub_1", "customer": "cus_1" });
        assert_eq!(subscription(&base).trial_end, TrialEnd::Missing);
        let mut null = base.clone();
        null["trial_end"] = Value::Null;
        assert_eq!(subscription(&null).trial_end, TrialEnd::Cleared);
        let mut set = base;
        set["trial_end"] = json!(1_800_000_000);
        assert_eq!(subscription(&set).trial_end, TrialEnd::At(1_800_000_000));
    }

    #[test]
    fn type_name_prefers_type_then_name_then_default() {
        let with = |metadata: Value| {
            subscription(&json!({ "id": "sub_1", "customer": "cus_1", "metadata": metadata }))
                .type_name()
        };
        assert_eq!(with(json!({ "type": "main", "name": "old" })), "main");
        assert_eq!(with(json!({ "name": "old" })), "old");
        assert_eq!(with(json!({})), "default");
        assert_eq!(with(Value::Null), "default");
    }

    #[test]
    fn missing_object_is_an_invalid_payload() {
        let error = object::<Customer>(&json!({ "type": "customer.updated" }), "customer.updated");
        assert!(matches!(error, Err(Error::InvalidWebhookPayload(_))));
    }
}
