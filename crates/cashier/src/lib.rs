//! Framework-agnostic Stripe billing for Rust.
//!
//! Implement [`Billable`] for your own model. Then call the methods of
//! [`ManagesCustomer`] to manage its Stripe customer.
//!
//! # Quick start
//!
//! ```no_run
//! use cashier::prelude::*;
//! use cashier::store::MemoryStore;
//!
//! struct User {
//!     id: i64,
//!     email: String,
//!     stripe_id: Option<String>,
//! }
//!
//! impl Billable for User {
//!     fn billable_id(&self) -> BillableId {
//!         BillableId::Int(self.id)
//!     }
//!
//!     fn stripe_id(&self) -> Option<&str> {
//!         self.stripe_id.as_deref()
//!     }
//!
//!     fn set_stripe_id(&mut self, stripe_id: Option<String>) {
//!         self.stripe_id = stripe_id;
//!     }
//!
//!     fn stripe_email(&self) -> Option<String> {
//!         Some(self.email.clone())
//!     }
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
//! cashier-stripe-rs = { version = "0.1", default-features = false, features = ["rustls"] }
//! ```
//!
//! When both features are on, the client uses `native-tls`. With neither,
//! the crate does not compile.

#[cfg(not(any(feature = "native-tls", feature = "rustls")))]
compile_error!(
    "cashier-stripe-rs needs a TLS backend: enable the `native-tls` feature (the default) or the `rustls` feature"
);

mod billable;
mod cashier;
mod config;
mod error;
pub mod money;
mod options;
mod path;
pub mod prelude;
pub mod store;
#[cfg(feature = "test-support")]
pub mod testing;

pub use billable::{Address, Billable, ManagesCustomer};
pub use cashier::{Cashier, RequestOptions};
pub use config::{CashierConfig, CashierConfigBuilder};
pub use error::{Error, Result};
pub use options::Options;

pub use ::stripe;
/// The `miniserde` crate. The response type `T` of [`Cashier::request`] must
/// implement `miniserde::Deserialize`.
pub use miniserde;
pub use stripe_client_core::StripeMethod;
pub use stripe_shared;
pub use stripe_types;

/// Items used by exported macros. Not part of the public API.
#[doc(hidden)]
pub mod __private {
    pub use serde_json;
}
