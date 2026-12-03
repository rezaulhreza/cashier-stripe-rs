//! Framework-agnostic Stripe billing for Rust.

mod config;
mod error;

pub use config::{CashierConfig, CashierConfigBuilder};
pub use error::{Error, Result};
