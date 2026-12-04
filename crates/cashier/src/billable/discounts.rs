//! Helpers for the discount and promotion code methods of
//! [`ManagesCustomer`](super::ManagesCustomer).

use stripe_client_core::StripeMethod;
use stripe_shared::SubscriptionStatus;
use stripe_types::List;

use super::{Billable, ManagesSubscriptions};
use crate::cashier::Cashier;
use crate::discount::PromotionCode;
use crate::error::Result;
use crate::options::Options;
use crate::subscription::Subscription;

/// The subscriptions that a coupon or promotion code goes to.
#[derive(Debug, Clone, Copy)]
pub(super) enum Target<'a> {
    /// The subscription of type `"default"`, or else the first one with the
    /// status `active`.
    Primary,
    /// The subscriptions of these types with the status `active`.
    Types(&'a [&'a str]),
    /// Every subscription with the status `active`.
    All,
}

/// The subscription of type `"default"`, or else the first one with the
/// status `active`.
pub(super) async fn primary_subscription<B: Billable>(
    billable: &B,
) -> Result<Option<Subscription>> {
    if let Some(subscription) = billable.subscription("default").await? {
        return Ok(Some(subscription));
    }
    Ok(billable
        .subscriptions()
        .await?
        .into_iter()
        .find(|subscription| subscription.stripe_status == SubscriptionStatus::Active))
}

/// The subscriptions of `target`.
pub(super) async fn targets<B: Billable>(
    billable: &B,
    target: Target<'_>,
) -> Result<Vec<Subscription>> {
    let active =
        |subscription: &Subscription| subscription.stripe_status == SubscriptionStatus::Active;
    Ok(match target {
        Target::Primary => primary_subscription(billable).await?.into_iter().collect(),
        Target::Types(types) => billable
            .subscriptions()
            .await?
            .into_iter()
            .filter(|subscription| {
                active(subscription) && types.contains(&subscription.type_.as_str())
            })
            .collect(),
        Target::All => billable
            .subscriptions()
            .await?
            .into_iter()
            .filter(active)
            .collect(),
    })
}

/// Applies a discount to the subscriptions of `target`. `kind` is the
/// parameter name of the discount: `"coupon"` or `"promotion_code"`.
pub(super) async fn apply<B: Billable>(
    billable: &B,
    kind: &str,
    id: &str,
    target: Target<'_>,
) -> Result<()> {
    super::customer_id(billable)?;
    for subscription in targets(billable, target).await? {
        subscription.apply_discount(kind, id).await?;
    }
    Ok(())
}

/// The first promotion code with the code `code` that matches `options`.
pub(super) async fn find_promotion_code(
    code: &str,
    options: Options,
) -> Result<Option<PromotionCode>> {
    let mut defaults = Options::new();
    defaults.insert("code", code);
    defaults.insert("limit", 1);
    let options = options.merged_over(defaults);
    let list: List<stripe_shared::PromotionCode> =
        Box::pin(Cashier::current()?.request(StripeMethod::Get, "/promotion_codes", &options))
            .await?;
    Ok(list.data.into_iter().next().map(PromotionCode::new))
}
