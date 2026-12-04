//! The billable: the model in your application that pays through Stripe.

mod charges;
mod customer;
mod discounts;
mod invoices;
mod payment_methods;
mod subscriptions;
mod tax_ids;
pub(crate) mod usage;

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};

pub use charges::PerformsCharges;
pub use customer::ManagesCustomer;
pub(crate) use customer::customer_id;
pub use invoices::ManagesInvoices;
pub use payment_methods::ManagesPaymentMethods;
pub(crate) use payment_methods::sync_default_payment_method;
pub use subscriptions::ManagesSubscriptions;
pub use usage::ManagesUsageBilling;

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
/// The trait tells Cashier how to read the Stripe customer data from the
/// model. Every `Billable` also implements [`ManagesCustomer`], which holds
/// the methods that talk to Stripe.
///
/// # Deriving
///
/// `#[derive(Billable)]` implements the trait from the field names of a
/// struct:
///
/// - `id`, or the field marked `#[billable(id)]`: the billable key. Its type
///   must convert into [`BillableId`], for example `i64`, `i32`, `u32`,
///   `uuid::Uuid` or `String`. Required.
/// - `stripe_id: Option<String>`: the Stripe customer ID. Required.
/// - `pm_type: Option<String>`, `pm_last_four: Option<String>` and
///   `trial_ends_at: Option<DateTime<Utc>>`: read and written when present.
/// - `name`, `email` and `phone`, of type `String` or `Option<String>`: sent
///   to Stripe as the name, email and phone. Mark another field with
///   `#[billable(name)]`, `#[billable(email)]` or `#[billable(phone)]` to send
///   that field instead.
///
/// When the `cashier` dependency has another name, set its path with
/// `#[billable(crate = "path")]` on the struct. For any other mapping,
/// implement the trait by hand.
///
/// ```
/// use cashier::prelude::*;
///
/// #[derive(Billable)]
/// struct User {
///     id: i64,
///     name: Option<String>,
///     #[billable(email)]
///     contact_email: String,
///     stripe_id: Option<String>,
///     trial_ends_at: Option<chrono::DateTime<chrono::Utc>>,
/// }
///
/// let user = User {
///     id: 1,
///     name: None,
///     contact_email: "ada@example.com".to_owned(),
///     stripe_id: None,
///     trial_ends_at: None,
/// };
/// assert_eq!(user.billable_id(), BillableId::Int(1));
/// assert_eq!(user.stripe_email().as_deref(), Some("ada@example.com"));
/// ```
///
/// # Implementing by hand
///
/// Only [`billable_id`](Billable::billable_id), [`stripe_id`](Billable::stripe_id)
/// and [`set_stripe_id`](Billable::set_stripe_id) are required. The other
/// methods return what Cashier sends to Stripe, or the payment method and
/// trial columns. They return nothing by default, and the setters do nothing
/// by default.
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

    /// The brand or type of the default payment method, for example
    /// `"visa"`, as stored in the `pm_type` column.
    fn pm_type(&self) -> Option<&str> {
        None
    }

    /// Stores the brand or type of the default payment method on the struct.
    ///
    /// Implement it as a plain field assignment. Cashier calls it after it
    /// has written the value to the store. The default does nothing.
    fn set_pm_type(&mut self, pm_type: Option<String>) {
        let _ = pm_type;
    }

    /// The last four digits of the default payment method, as stored in the
    /// `pm_last_four` column.
    fn pm_last_four(&self) -> Option<&str> {
        None
    }

    /// Stores the last four digits of the default payment method on the
    /// struct.
    ///
    /// Implement it as a plain field assignment. Cashier calls it after it
    /// has written the value to the store. The default does nothing.
    fn set_pm_last_four(&mut self, pm_last_four: Option<String>) {
        let _ = pm_last_four;
    }

    /// The end of the generic trial: a trial on the billable that needs no
    /// subscription, as stored in the `trial_ends_at` column.
    fn trial_ends_at(&self) -> Option<DateTime<Utc>> {
        None
    }

    /// Stores the end of the generic trial on the struct.
    ///
    /// Implement it as a plain field assignment. The default does nothing.
    fn set_trial_ends_at(&mut self, trial_ends_at: Option<DateTime<Utc>>) {
        let _ = trial_ends_at;
    }

    /// The IDs of the Stripe tax rates that apply to every new subscription
    /// of this billable, for example `["txr_123"]`.
    ///
    /// The subscription builder sends them as the default tax rates of the
    /// Stripe subscription.
    fn tax_rates(&self) -> Vec<String> {
        Vec::new()
    }

    /// The IDs of the Stripe tax rates for single prices, keyed by price ID.
    ///
    /// The subscription builder sends the rates of a price as the tax rates
    /// of its subscription item.
    fn price_tax_rates(&self) -> HashMap<String, Vec<String>> {
        HashMap::new()
    }
}
