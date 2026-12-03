//! Framework-agnostic Stripe billing for Rust.

mod config;
mod error;
pub mod money;
mod options;
pub mod store;
#[cfg(feature = "test-support")]
pub mod testing;

pub use config::{CashierConfig, CashierConfigBuilder};
pub use error::{Error, Result};
pub use options::Options;

/// Items used by exported macros. Not part of the public API.
#[doc(hidden)]
pub mod __private {
    pub use serde_json;
}
