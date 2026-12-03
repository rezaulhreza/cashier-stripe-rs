//! Framework-agnostic Stripe billing for Rust.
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

mod cashier;
mod config;
mod error;
pub mod money;
mod options;
pub mod store;
#[cfg(feature = "test-support")]
pub mod testing;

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
