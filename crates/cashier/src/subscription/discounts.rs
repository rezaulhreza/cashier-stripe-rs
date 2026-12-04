//! Discounts on a subscription.

use stripe_types::Expandable;

use super::{Subscription, remote};
use crate::cashier::Cashier;
use crate::discount::Discount;
use crate::error::Result;
use crate::options::Options;

/// # Discounts
///
/// These methods read and change the discounts of the Stripe subscription.
/// The local row does not change. They return
/// [`Error::NotInitialised`](crate::Error::NotInitialised) when there is no
/// [`Cashier`], [`Error::InvalidId`](crate::Error::InvalidId) when the Stripe
/// subscription ID is blank, `.` or `..`, and
/// [`Error::Stripe`](crate::Error::Stripe) when Stripe fails.
impl Subscription {
    /// The first discount of the Stripe subscription, or `None`.
    ///
    /// # Errors
    ///
    /// See the errors of the discount methods.
    pub async fn discount(&self) -> Result<Option<Discount>> {
        Ok(self.discounts().await?.into_iter().next())
    }

    /// The discounts of the Stripe subscription.
    ///
    /// Fetches the subscription with its discounts and their promotion codes
    /// expanded.
    ///
    /// # Errors
    ///
    /// See the errors of the discount methods.
    pub async fn discounts(&self) -> Result<Vec<Discount>> {
        let cashier = Cashier::current()?;
        let stripe =
            remote::retrieve(&cashier, &self.stripe_id, &["discounts.promotion_code"]).await?;
        Ok(stripe
            .discounts
            .into_iter()
            .filter_map(Expandable::into_object)
            .map(Discount::new)
            .collect())
    }

    /// Replaces the discounts of the Stripe subscription with a coupon.
    ///
    /// Sends `POST /subscriptions/{id}` with `discounts[0][coupon]`.
    ///
    /// # Errors
    ///
    /// See the errors of the discount methods.
    pub async fn apply_coupon(&self, coupon: &str) -> Result<()> {
        self.apply_discount("coupon", coupon).await
    }

    /// Replaces the discounts of the Stripe subscription with a promotion
    /// code, by its ID.
    ///
    /// Sends `POST /subscriptions/{id}` with `discounts[0][promotion_code]`.
    ///
    /// # Errors
    ///
    /// See the errors of the discount methods.
    pub async fn apply_promotion_code(&self, promotion_code: &str) -> Result<()> {
        self.apply_discount("promotion_code", promotion_code).await
    }

    /// Replaces the discounts with one discount whose `kind` is the
    /// parameter name, `"coupon"` or `"promotion_code"`.
    pub(crate) async fn apply_discount(&self, kind: &str, id: &str) -> Result<()> {
        let cashier = Cashier::current()?;
        let mut options = Options::new();
        options.insert("discounts", serde_json::json!([{ kind: id }]));
        remote::update(&cashier, &self.stripe_id, &options).await?;
        Ok(())
    }
}
