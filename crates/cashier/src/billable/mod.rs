//! The billable: the model in your application that pays through Stripe.

mod customer;
mod tax_ids;

use std::collections::BTreeMap;

pub use customer::ManagesCustomer;

use crate::store::BillableId;

/// A postal address, as Stripe reads it on a customer.
///
/// A field that is `None` is not sent to Stripe.
///
/// ```
/// use cashier::Address;
///
/// let address = Address {
///     city: Some("Little Rock".to_owned()),
///     country: Some("US".to_owned()),
///     ..Address::default()
/// };
/// assert_eq!(address.line1, None);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Address {
    /// The city, district, suburb, town or village.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    /// The two-letter country code, for example `"US"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// The first line of the street address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line1: Option<String>,
    /// The second line of the street address, for example an apartment number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line2: Option<String>,
    /// The postal or ZIP code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    /// The state, county, province or region.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// A model that can be a Stripe customer, such as a user or a team.
///
/// Implement this trait for your own type. It tells Cashier how to read the
/// Stripe customer data from the model. Every `Billable` also implements
/// [`ManagesCustomer`], which holds the methods that talk to Stripe.
///
/// Only [`billable_id`](Billable::billable_id), [`stripe_id`](Billable::stripe_id)
/// and [`set_stripe_id`](Billable::set_stripe_id) are required. The other
/// methods return what Cashier sends to Stripe when it creates or updates the
/// Stripe customer. They return nothing by default.
///
/// [`ManagesCustomer::create_as_stripe_customer`] writes the new Stripe
/// customer ID to the [`Store`](crate::store::Store) and then calls
/// [`set_stripe_id`](Billable::set_stripe_id). Load the ID into the struct
/// from the same storage that the store writes to.
///
/// ```no_run
/// use cashier::prelude::*;
///
/// struct User {
///     id: i64,
///     name: String,
///     email: String,
///     stripe_id: Option<String>,
/// }
///
/// impl Billable for User {
///     fn billable_id(&self) -> BillableId {
///         BillableId::Int(self.id)
///     }
///
///     fn stripe_id(&self) -> Option<&str> {
///         self.stripe_id.as_deref()
///     }
///
///     fn set_stripe_id(&mut self, stripe_id: Option<String>) {
///         self.stripe_id = stripe_id;
///     }
///
///     fn stripe_name(&self) -> Option<String> {
///         Some(self.name.clone())
///     }
///
///     fn stripe_email(&self) -> Option<String> {
///         Some(self.email.clone())
///     }
/// }
/// ```
pub trait Billable: Send + Sync {
    /// The primary key of this billable in the store.
    fn billable_id(&self) -> BillableId;

    /// The Stripe customer ID, or `None` before the Stripe customer exists.
    fn stripe_id(&self) -> Option<&str>;

    /// Stores the Stripe customer ID on the struct.
    ///
    /// Implement it as a plain field assignment and nothing more. Cashier
    /// calls it after it has written the ID to the store, so this method must
    /// not write to the store.
    fn set_stripe_id(&mut self, stripe_id: Option<String>);

    /// Whether this billable has a Stripe customer ID.
    fn has_stripe_id(&self) -> bool {
        self.stripe_id().is_some()
    }

    /// The name to send to Stripe.
    fn stripe_name(&self) -> Option<String> {
        None
    }

    /// The email address to send to Stripe.
    fn stripe_email(&self) -> Option<String> {
        None
    }

    /// The phone number to send to Stripe.
    fn stripe_phone(&self) -> Option<String> {
        None
    }

    /// The address to send to Stripe.
    fn stripe_address(&self) -> Option<Address> {
        None
    }

    /// The locales to send to Stripe, for example `["en"]`.
    fn stripe_preferred_locales(&self) -> Vec<String> {
        Vec::new()
    }

    /// The metadata to send to Stripe.
    fn stripe_metadata(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    /// The currency of this billable, as a lowercase ISO 4217 code such as
    /// `"usd"`. `None` means the currency from the configuration.
    fn preferred_currency(&self) -> Option<String> {
        None
    }
}
