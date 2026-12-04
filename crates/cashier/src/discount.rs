//! Coupons, discounts and promotion codes.

use chrono::{DateTime, Utc};
use stripe_client_core::StripeMethod;
use stripe_shared::CouponDuration;
use stripe_types::Expandable;

use crate::cashier::Cashier;
use crate::error::{Error, Result};
use crate::money;
use crate::options::Options;
use crate::path;
use crate::time::from_stripe;

/// A Stripe coupon: a percentage or an amount off, for a duration.
#[derive(Debug, Clone)]
pub struct Coupon {
    coupon: Box<stripe_shared::Coupon>,
}

impl Coupon {
    /// Wraps a Stripe coupon.
    #[must_use]
    pub fn new(coupon: stripe_shared::Coupon) -> Self {
        Self {
            coupon: Box::new(coupon),
        }
    }

    /// The ID of the coupon.
    #[must_use]
    pub fn id(&self) -> &str {
        self.coupon.id.as_str()
    }

    /// The name of the coupon, or its ID when it has no name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.coupon
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.id())
    }

    /// Whether the coupon takes a percentage off.
    #[must_use]
    pub fn is_percentage(&self) -> bool {
        self.coupon.percent_off.is_some()
    }

    /// The percentage that the coupon takes off, for example `25.5`.
    #[must_use]
    pub fn percent_off(&self) -> Option<f64> {
        self.coupon.percent_off
    }

    /// The amount that the coupon takes off, formatted in the currency of the
    /// coupon, for example `"$5.00"`.
    #[must_use]
    pub fn amount_off(&self) -> Option<String> {
        let currency = self.coupon.currency.as_ref().map(ToString::to_string);
        self.raw_amount_off()
            .map(|amount| money::display(amount, currency.as_deref()))
    }

    /// The amount that the coupon takes off, in the smallest unit of the
    /// currency.
    #[must_use]
    pub fn raw_amount_off(&self) -> Option<i64> {
        self.coupon.amount_off
    }

    /// Whether the coupon takes an amount off for as long as the
    /// subscription runs.
    #[must_use]
    pub fn is_forever_amount_off(&self) -> bool {
        self.coupon.amount_off.is_some() && self.coupon.duration == CouponDuration::Forever
    }

    /// How long the coupon applies: `"once"`, `"repeating"` or `"forever"`.
    #[must_use]
    pub fn duration(&self) -> &str {
        self.coupon.duration.as_str()
    }

    /// The Stripe coupon.
    #[must_use]
    pub fn as_stripe_coupon(&self) -> &stripe_shared::Coupon {
        &self.coupon
    }
}

/// A discount that a coupon or a promotion code gives to a subscription or
/// an invoice.
#[derive(Debug, Clone)]
pub struct Discount {
    discount: Box<stripe_shared::Discount>,
}

impl Discount {
    /// Wraps a Stripe discount.
    #[must_use]
    pub fn new(discount: stripe_shared::Discount) -> Self {
        Self {
            discount: Box::new(discount),
        }
    }

    /// The ID of the discount.
    #[must_use]
    pub fn id(&self) -> &str {
        self.discount.id.as_str()
    }

    /// The coupon of the discount.
    ///
    /// Sends `GET /coupons/{id}` when the discount holds only the coupon ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoCoupon`] when the discount has no coupon,
    /// [`Error::NotInitialised`] when a request is needed and there is no
    /// [`Cashier`] for the current code, and [`Error::Stripe`] when Stripe
    /// fails.
    pub async fn coupon(&self) -> Result<Coupon> {
        match &self.discount.source.coupon {
            Some(coupon) => coupon_from(coupon).await,
            None => Err(Error::NoCoupon(self.id().to_owned())),
        }
    }

    /// The promotion code of the discount, or `None` when the discount comes
    /// from a coupon.
    ///
    /// Sends `GET /promotion_codes/{id}` when the discount holds only the
    /// promotion code ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotInitialised`] when a request is needed and there
    /// is no [`Cashier`] for the current code, and [`Error::Stripe`] when
    /// Stripe fails.
    pub async fn promotion_code(&self) -> Result<Option<PromotionCode>> {
        match &self.discount.promotion_code {
            None => Ok(None),
            Some(Expandable::Object(code)) => Ok(Some(PromotionCode::new((**code).clone()))),
            Some(Expandable::Id(id)) => {
                let path = format!(
                    "/promotion_codes/{}",
                    path::id("promotion code", id.as_str())?
                );
                let code: stripe_shared::PromotionCode = Box::pin(Cashier::current()?.request(
                    StripeMethod::Get,
                    &path,
                    &Options::new(),
                ))
                .await?;
                Ok(Some(PromotionCode::new(code)))
            }
        }
    }

    /// When the discount started.
    #[must_use]
    pub fn start(&self) -> Option<DateTime<Utc>> {
        from_stripe(self.discount.start)
    }

    /// When the discount ends, or `None` when it does not end.
    #[must_use]
    pub fn end(&self) -> Option<DateTime<Utc>> {
        self.discount.end.and_then(from_stripe)
    }

    /// The Stripe discount.
    #[must_use]
    pub fn as_stripe_discount(&self) -> &stripe_shared::Discount {
        &self.discount
    }
}

/// A customer-facing code for a coupon.
#[derive(Debug, Clone)]
pub struct PromotionCode {
    code: Box<stripe_shared::PromotionCode>,
}

impl PromotionCode {
    /// Wraps a Stripe promotion code.
    #[must_use]
    pub fn new(code: stripe_shared::PromotionCode) -> Self {
        Self {
            code: Box::new(code),
        }
    }

    /// The ID of the promotion code, for example `"promo_123"`.
    #[must_use]
    pub fn id(&self) -> &str {
        self.code.id.as_str()
    }

    /// The code that customers enter, for example `"WELCOME"`.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code.code
    }

    /// The coupon of the promotion code.
    ///
    /// Sends `GET /coupons/{id}` when the promotion code holds only the
    /// coupon ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoCoupon`] when the promotion code has no coupon,
    /// [`Error::NotInitialised`] when a request is needed and there is no
    /// [`Cashier`] for the current code, and [`Error::Stripe`] when Stripe
    /// fails.
    pub async fn coupon(&self) -> Result<Coupon> {
        match &self.code.promotion.coupon {
            Some(coupon) => coupon_from(coupon).await,
            None => Err(Error::NoCoupon(self.id().to_owned())),
        }
    }

    /// The Stripe promotion code.
    #[must_use]
    pub fn as_stripe_promotion_code(&self) -> &stripe_shared::PromotionCode {
        &self.code
    }
}

/// The coupon of an expandable field, fetched when it holds only the ID.
async fn coupon_from(coupon: &Expandable<stripe_shared::Coupon>) -> Result<Coupon> {
    match coupon {
        Expandable::Object(coupon) => Ok(Coupon::new((**coupon).clone())),
        Expandable::Id(id) => {
            let path = format!("/coupons/{}", path::id("coupon", id.as_str())?);
            let coupon: stripe_shared::Coupon =
                Box::pin(Cashier::current()?.request(StripeMethod::Get, &path, &Options::new()))
                    .await?;
            Ok(Coupon::new(coupon))
        }
    }
}
