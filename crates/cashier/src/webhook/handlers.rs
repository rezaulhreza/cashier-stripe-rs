//! The handlers for the event types that Cashier handles itself.

use serde_json::Value;
use stripe_client_core::StripeMethod;
use stripe_shared::{PaymentIntent, SubscriptionStatus};

use super::payload::{self, ItemList, TrialEnd};
use crate::billable::sync_default_payment_method;
use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::options::Options;
use crate::path;
use crate::payment::Payment;
use crate::store::{
    BillableRecord, NewSubscription, NewSubscriptionItem, StoreError, SubscriptionQuery,
    SubscriptionRecord,
};
use crate::subscription::remote::{self, InvoicePayments};
use crate::time::{from_stripe, now};

/// Runs the built-in handler for `event_type`. Returns `false` when there is
/// none.
pub(super) async fn run(cashier: &Cashier, event_type: &str, payload: &Value) -> Result<bool> {
    match event_type {
        "customer.subscription.created" => {
            subscription_created(cashier, payload::object(payload, event_type)?).await
        }
        "customer.subscription.updated" => {
            subscription_updated(cashier, payload::object(payload, event_type)?).await
        }
        "customer.subscription.deleted" => {
            subscription_deleted(cashier, payload::object(payload, event_type)?).await
        }
        "customer.updated" => {
            customer_updated(cashier, payload::object(payload, event_type)?).await
        }
        "customer.deleted" => {
            customer_deleted(cashier, payload::object(payload, event_type)?).await
        }
        "payment_method.automatically_updated" => {
            payment_method_updated(cashier, payload::object(payload, event_type)?).await
        }
        "invoice.payment_action_required" => {
            payment_action_required(cashier, payload::object(payload, event_type)?).await
        }
        "invoice.payment_succeeded" => {
            payment_succeeded(cashier, payload::object(payload, event_type)?).await
        }
        _ => return Ok(false),
    }?;
    Ok(true)
}

/// The billable with the Stripe customer ID, if any.
async fn billable(cashier: &Cashier, stripe_id: Option<&str>) -> Result<Option<BillableRecord>> {
    match stripe_id {
        Some(stripe_id) => cashier.find_billable(stripe_id).await,
        None => Ok(None),
    }
}

/// A status as Stripe names it. Unknown names are kept as they are.
fn status(name: &str) -> SubscriptionStatus {
    name.parse().unwrap_or_else(|never| match never {})
}

async fn subscription_created(cashier: &Cashier, data: payload::Subscription) -> Result<()> {
    let Some(billable) = billable(cashier, Some(&data.customer)).await? else {
        return Ok(());
    };
    let store = cashier.store();
    if store
        .find_subscription_by_stripe_id(&data.id)
        .await?
        .is_none()
    {
        let stripe_status = data.status.as_deref().map(status).ok_or_else(|| {
            Error::InvalidWebhookPayload(format!("subscription {} has no status", data.id))
        })?;
        let (stripe_price, quantity, items) = match &data.items {
            Some(list) => {
                let (price, quantity) = list.single_price();
                (price, quantity, new_items(cashier, list, None).await?)
            }
            None => (None, None, Vec::new()),
        };
        let inserted = store
            .insert_subscription(&NewSubscription {
                billable_id: billable.id.clone(),
                type_: data.type_name(),
                stripe_id: data.id.clone(),
                stripe_status,
                stripe_price,
                quantity,
                trial_ends_at: data.trial_end.at().and_then(from_stripe),
                ends_at: None,
                items,
            })
            .await;
        match inserted {
            // The subscription builder stored it first.
            Ok(_) | Err(StoreError::DuplicateStripeId(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }

    // A subscription replaces the generic trial of the billable.
    if billable.trial_ends_at.is_some() {
        store.set_billable_trial_ends_at(&billable.id, None).await?;
    }
    Ok(())
}

async fn subscription_updated(cashier: &Cashier, data: payload::Subscription) -> Result<()> {
    let Some(billable) = billable(cashier, Some(&data.customer)).await? else {
        return Ok(());
    };
    let store = cashier.store();
    let existing = store.find_subscription_by_stripe_id(&data.id).await?;

    // The first payment was never made, so the subscription is gone for good.
    if data.status.as_deref() == Some("incomplete_expired") {
        if let Some(existing) = existing {
            store.delete_subscription(existing.id).await?;
        }
        return Ok(());
    }

    let items = match &data.items {
        Some(list) => Some(new_items(cashier, list, existing.as_ref()).await?),
        None => None,
    };

    // Stripe does not promise the order of events, so an update can arrive
    // before the creation.
    let mut record = if let Some(record) = existing {
        record
    } else {
        let stripe_status = data.status.as_deref().map(status).ok_or_else(|| {
            Error::InvalidWebhookPayload(format!("subscription {} has no status", data.id))
        })?;
        let inserted = store
            .insert_subscription(&NewSubscription {
                billable_id: billable.id.clone(),
                type_: data.type_name(),
                stripe_id: data.id.clone(),
                stripe_status,
                stripe_price: None,
                quantity: None,
                trial_ends_at: None,
                ends_at: None,
                items: Vec::new(),
            })
            .await;
        match inserted {
            Ok(record) => record,
            // The subscription builder or another delivery stored it first.
            Err(StoreError::DuplicateStripeId(id)) => store
                .find_subscription_by_stripe_id(&data.id)
                .await?
                .ok_or(StoreError::DuplicateStripeId(id))?,
            Err(error) => return Err(error.into()),
        }
    };

    let now = now();
    if let Some(list) = &data.items {
        (record.stripe_price, record.quantity) = list.single_price();
    }
    match data.trial_end {
        TrialEnd::Missing => {}
        TrialEnd::Cleared => record.trial_ends_at = None,
        TrialEnd::At(seconds) => record.trial_ends_at = from_stripe(seconds),
    }
    record.ends_at = if data.cancel_at_period_end == Some(true) {
        if record
            .trial_ends_at
            .is_some_and(|trial_end| trial_end > now)
        {
            record.trial_ends_at
        } else {
            current_period_end(cashier, &data).await?
        }
    } else {
        data.cancel_at.or(data.canceled_at).and_then(from_stripe)
    };
    if let Some(name) = &data.status {
        record.stripe_status = status(name);
    }
    record.updated_at = Some(now);
    store.update_subscription(&record).await?;

    if let Some(items) = items {
        for item in &items {
            store.upsert_subscription_item(record.id, item).await?;
        }
        let keep: Vec<&str> = items.iter().map(|item| item.stripe_id.as_str()).collect();
        store.delete_subscription_items(record.id, &keep).await?;
    }
    Ok(())
}

/// The latest period end of the items in the event, or of the subscription
/// in Stripe when the event items have none.
async fn current_period_end(
    cashier: &Cashier,
    data: &payload::Subscription,
) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
    let seconds = match data.items.as_ref().and_then(ItemList::current_period_end) {
        Some(seconds) => Some(seconds),
        None => remote::retrieve(cashier, &data.id, &[])
            .await?
            .items
            .data
            .iter()
            .map(|item| item.current_period_end)
            .max(),
    };
    Ok(seconds.and_then(from_stripe))
}

/// The rows of the event items. A metered item keeps the meter event name of
/// the stored item with the same meter; otherwise the meter is fetched.
async fn new_items(
    cashier: &Cashier,
    list: &ItemList,
    existing: Option<&SubscriptionRecord>,
) -> Result<Vec<NewSubscriptionItem>> {
    let mut items = Vec::with_capacity(list.data.len());
    for item in &list.data {
        let meter_id = item
            .price
            .recurring
            .as_ref()
            .and_then(|recurring| recurring.meter.clone());
        let meter_event_name = match &meter_id {
            Some(meter_id) => {
                let stored = existing
                    .into_iter()
                    .flat_map(|record| &record.items)
                    .find(|stored| {
                        stored.stripe_id == item.id && stored.meter_id.as_ref() == Some(meter_id)
                    })
                    .and_then(|stored| stored.meter_event_name.clone());
                match stored {
                    Some(name) => Some(name),
                    None => Some(remote::meter_event_name(cashier, meter_id).await?),
                }
            }
            None => None,
        };
        items.push(NewSubscriptionItem {
            stripe_id: item.id.clone(),
            stripe_product: item.price.product.clone(),
            stripe_price: item.price.id.clone(),
            meter_id,
            quantity: item.quantity,
            meter_event_name,
        });
    }
    Ok(items)
}

/// Marks a subscription as cancelled now, with no trial.
async fn mark_as_canceled(cashier: &Cashier, mut record: SubscriptionRecord) -> Result<()> {
    let now = now();
    record.trial_ends_at = None;
    record.stripe_status = SubscriptionStatus::Canceled;
    record.ends_at = Some(now);
    record.updated_at = Some(now);
    cashier.store().update_subscription(&record).await?;
    Ok(())
}

async fn subscription_deleted(cashier: &Cashier, data: payload::Subscription) -> Result<()> {
    let Some(billable) = billable(cashier, Some(&data.customer)).await? else {
        return Ok(());
    };
    let found = cashier
        .store()
        .find_subscription_by_stripe_id(&data.id)
        .await?;
    if let Some(record) = found.filter(|record| record.billable_id == billable.id) {
        mark_as_canceled(cashier, record).await?;
    }
    Ok(())
}

async fn customer_updated(cashier: &Cashier, data: payload::Customer) -> Result<()> {
    if let Some(billable) = billable(cashier, Some(&data.id)).await? {
        sync_default_payment_method(cashier, &billable.id, &data.id).await?;
    }
    Ok(())
}

async fn customer_deleted(cashier: &Cashier, data: payload::Customer) -> Result<()> {
    let Some(billable) = billable(cashier, Some(&data.id)).await? else {
        return Ok(());
    };
    let store = cashier.store();
    let subscriptions = store
        .subscriptions(&SubscriptionQuery::new().billable(billable.id.clone()))
        .await?;
    for record in subscriptions {
        mark_as_canceled(cashier, record).await?;
    }
    store.set_billable_stripe_id(&billable.id, None).await?;
    store.set_billable_trial_ends_at(&billable.id, None).await?;
    store
        .set_billable_payment_method(&billable.id, None, None)
        .await?;
    Ok(())
}

async fn payment_method_updated(cashier: &Cashier, data: payload::CustomerOwned) -> Result<()> {
    let customer = data.customer.as_deref();
    if let (Some(billable), Some(customer)) = (billable(cashier, customer).await?, customer) {
        sync_default_payment_method(cashier, &billable.id, customer).await?;
    }
    Ok(())
}

async fn payment_action_required(cashier: &Cashier, invoice: payload::Invoice) -> Result<()> {
    // Without a listener nobody would hear about the payment, so nothing is
    // fetched. An on-session checkout shows the customer the step itself.
    let Some(events) = cashier.config().events() else {
        return Ok(());
    };
    if invoice.is_on_session_checkout() {
        return Ok(());
    }
    let Some(billable) = billable(cashier, invoice.customer.as_deref()).await? else {
        return Ok(());
    };

    let path = format!("/invoices/{}", path::id("invoice", &invoice.id)?);
    let payments: InvoicePayments = cashier
        .request(StripeMethod::Get, &path, &remote::expand(&["payments"]))
        .await?;
    let Some(intent) = payments.payment_intent() else {
        return Ok(());
    };
    let path = format!("/payment_intents/{}", path::id("payment intent", intent)?);
    let intent: Box<PaymentIntent> =
        Box::new(Box::pin(cashier.request(StripeMethod::Get, &path, &Options::new())).await?);
    events
        .payment_action_required(&billable, &Payment::new(*intent))
        .await;
    Ok(())
}

async fn payment_succeeded(cashier: &Cashier, invoice: payload::Invoice) -> Result<()> {
    if !invoice.is_on_session_checkout() {
        return Ok(());
    }
    let Some(subscription) = invoice.subscription() else {
        return Ok(());
    };
    if billable(cashier, invoice.customer.as_deref())
        .await?
        .is_none()
    {
        return Ok(());
    }
    // The checkout is over, so later invoices of the subscription are off
    // session. An empty value removes the key.
    let mut options = Options::new();
    options.insert(
        "metadata",
        serde_json::json!({ "is_on_session_checkout": "" }),
    );
    let _: miniserde::json::Value = cashier
        .request(
            StripeMethod::Post,
            &remote::subscription_path(subscription)?,
            &options,
        )
        .await?;
    Ok(())
}
