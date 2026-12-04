//! Framework-agnostic Stripe billing for Rust.
//!
//! Derive or implement [`Billable`](trait@Billable) for your own model. Then
//! call the methods of [`ManagesCustomer`] to manage its Stripe customer, and
//! the methods of [`ManagesSubscriptions`] to start and check its
//! subscriptions. [`ManagesPaymentMethods`], [`PerformsCharges`],
//! [`ManagesInvoices`] and [`ManagesUsageBilling`] hold the payment method,
//! charge, Checkout, invoice and usage methods.
//!
//! # Quick start
//!
//! ```no_run
//! use cashier::prelude::*;
//! use cashier::store::MemoryStore;
//!
//! #[derive(Billable)]
//! struct User {
//!     id: i64,
//!     email: String,
//!     stripe_id: Option<String>,
//! }
//!
//! # async fn run() -> Result<()> {
//! let store = MemoryStore::default();
//! store.insert_billable(1);
//! Cashier::init(CashierConfig::from_env()?, store)?;
//!
//! let mut user = User {
//!     id: 1,
//!     email: "ada@example.com".to_owned(),
//!     stripe_id: None,
//! };
//! let customer = user.create_as_stripe_customer(Options::new()).await?;
//! println!("Stripe customer {}", customer.id);
//! # Ok(())
//! # }
//! ```
//!
//! The derive reads the billable key from `id` and the Stripe customer ID
//! from `stripe_id`, and sends `email` to Stripe. The
//! [`Billable`](trait@Billable) documentation lists every field it reads.
//! For any other model, implement the trait by hand:
//!
//! ```
//! use cashier::prelude::*;
//!
//! struct Team {
//!     uuid: uuid::Uuid,
//!     stripe_customer: Option<String>,
//! }
//!
//! impl Billable for Team {
//!     fn billable_id(&self) -> BillableId {
//!         BillableId::Uuid(self.uuid)
//!     }
//!
//!     fn stripe_id(&self) -> Option<&str> {
//!         self.stripe_customer.as_deref()
//!     }
//!
//!     fn set_stripe_id(&mut self, stripe_id: Option<String>) {
//!         self.stripe_customer = stripe_id;
//!     }
//! }
//! ```
//!
//! [`CashierConfig::from_env`] reads `STRIPE_SECRET` and the other variables
//! that [`CashierConfig::from_lookup`] lists. [`store::MemoryStore`] keeps
//! the Stripe customer IDs in memory and loses them when the process stops.
//! For a real database, use the `cashier-stripe-rs-sqlx` crate,
//! which stores them in Postgres, MySQL or SQLite.
//!
//! [`Cashier::init`] sets one instance for the whole process. To use another
//! instance, for example in a test, run the code inside [`Cashier::scope`].
//! A task started with `tokio::spawn` does not inherit a scope, so wrap the
//! future of the task in [`Cashier::scope`] again. With the `test-support`
//! feature, `testing::fake_cashier` creates an instance that sends Stripe
//! requests to a mock server.
//!
//! The Stripe client uses `native-tls` by default. See [TLS](#tls) to use
//! Rustls.
//!
//! # Subscriptions
//!
//! [`ManagesSubscriptions::new_subscription`] returns a
//! [`SubscriptionBuilder`]. Its finishers create the Stripe subscription and
//! store it with its items. The checks, such as
//! [`subscribed`](ManagesSubscriptions::subscribed), read the store and send
//! no request. The changes on [`Subscription`], such as
//! [`swap`](Subscription::swap) and [`cancel`](Subscription::cancel), go to
//! Stripe first, then to the store, then to the struct.
//!
//! ```no_run
//! use cashier::prelude::*;
//!
//! # async fn run(user: &mut impl Billable) -> Result<()> {
//! user.new_subscription("default", "price_monthly")
//!     .trial_days(14)
//!     .create(Some("pm_123"))
//!     .await?;
//!
//! if let Some(mut subscription) = user.subscription("default").await? {
//!     subscription.swap("price_yearly").await?;
//!     subscription.cancel(Options::new()).await?;
//! }
//! # Ok(())
//! # }
//! ```
//!
//! A change that leaves a payment incomplete returns
//! [`Error::IncompletePayment`] with the [`Payment`], after the store has the
//! new state.
//!
//! # Webhooks
//!
//! [`webhook::handle`] takes the raw body and the `Stripe-Signature` header
//! of a Stripe webhook request, checks the signature with the secret from
//! [`CashierConfigBuilder::webhook_secret`], updates the store and returns
//! the status to send. [`CashierEvents`] receives hooks for the events, and
//! [`CashierConfigBuilder::webhook_handler`] adds handlers for other event
//! types. [`webhook::create_endpoint`] creates the Stripe webhook endpoint,
//! and the `cashier-stripe-webhook` command of the `cli` feature wraps it.
//!
//! # Payment confirmation page
//!
//! [`payment_page::show`] serves a page where the customer finishes a
//! payment that needs 3D Secure or another payment method. Send the customer
//! there with the ID of the [`Payment`] from [`Error::IncompletePayment`].
//!
//! # Invoice files
//!
//! [`Invoice::document`] collects what an invoice file shows, and an
//! [`InvoiceRenderer`] registered with
//! [`CashierConfigBuilder::invoice_renderer`] writes it. The crate
//! `cashier-stripe-rs-pdf` has one that writes PDF files.
//! [`ManagesInvoices::download_invoice`] returns the file with its name.
//!
//! # TLS
//!
//! The Stripe client needs a TLS backend. Enable one of these features:
//!
//! - `native-tls` (the default): the TLS library of the platform, such as
//!   OpenSSL on Linux.
//! - `rustls`: Rustls with the `ring` crypto provider and the root
//!   certificates of the `webpki-roots` crate, with no system TLS library.
//!
//! To use Rustls, turn off the default features:
//!
//! ```toml
//! cashier-stripe-rs = { version = "1", default-features = false, features = ["rustls"] }
//! ```
//!
//! When both features are on, the client uses `native-tls`. With neither,
//! the crate does not compile.

// The Stripe types nest deeply; rustdoc needs more than the default limit to
// check their auto traits. The Stripe SDK crates set the same limit.
#![recursion_limit = "256"]

#[cfg(not(any(feature = "native-tls", feature = "rustls")))]
compile_error!(
    "cashier-stripe-rs needs a TLS backend: enable the `native-tls` feature (the default) or the `rustls` feature"
);

mod balance;
mod billable;
mod cashier;
mod checkout;
mod config;
mod discount;
mod error;
mod events;
mod invoice;
pub mod money;
mod options;
mod path;
mod payment;
mod payment_method;
pub mod payment_page;
pub mod prelude;
pub mod store;
mod subscription;
#[cfg(feature = "test-support")]
pub mod testing;
mod time;
pub mod webhook;

pub use balance::CustomerBalanceTransaction;
pub use billable::{
    Address, Billable, ManagesCustomer, ManagesInvoices, ManagesPaymentMethods,
    ManagesSubscriptions, ManagesUsageBilling, PerformsCharges,
};
pub use cashier::{Cashier, RequestOptions};
/// Derives [`Billable`](trait@Billable) from the field names of a struct.
///
/// The [`Billable`](trait@Billable) trait documentation lists the fields
/// and attributes that the derive reads.
pub use cashier_macros::Billable;
pub use checkout::{Checkout, CheckoutBuilder, CheckoutItems};
pub use config::{CashierConfig, CashierConfigBuilder};
pub use discount::{Coupon, Discount, PromotionCode};
pub use error::{Error, IncompletePaymentKind, Result, SubscriptionUpdateFailureReason};
pub use events::CashierEvents;
pub use invoice::{
    Invoice, InvoiceData, InvoiceDocument, InvoiceDocumentAmount, InvoiceDocumentLine, InvoiceFile,
    InvoiceLineItem, InvoicePayment, InvoiceRenderer, RenderError, Tax, TaxNote,
};
pub use options::Options;
pub use payment::Payment;
pub use payment_method::{DefaultPaymentMethod, PaymentMethod};
pub use subscription::{
    IntoPrices, PaymentBehaviour, ProrationBehaviour, Subscription, SubscriptionBuilder,
    SubscriptionItem,
};

pub use ::stripe;
/// The attribute macro for implementing [`CashierEvents`] and
/// [`Store`](store::Store), from the `async-trait` crate.
pub use async_trait::async_trait;
/// The `miniserde` crate. The response type `T` of [`Cashier::request`] must
/// implement `miniserde::Deserialize`.
pub use miniserde;
pub use stripe_billing;
pub use stripe_client_core::StripeMethod;
pub use stripe_shared;
pub use stripe_types;

/// Items used by exported macros. Not part of the public API.
#[doc(hidden)]
pub mod __private {
    pub use chrono;
    pub use serde_json;

    /// A field that the `Billable` derive sends to Stripe as a name, email
    /// or phone.
    pub trait BillableField {
        /// The value to send, or `None` for no value.
        fn to_stripe_value(&self) -> Option<String>;
    }

    impl BillableField for String {
        fn to_stripe_value(&self) -> Option<String> {
            Some(self.clone())
        }
    }

    impl BillableField for Option<String> {
        fn to_stripe_value(&self) -> Option<String> {
            self.clone()
        }
    }
}
