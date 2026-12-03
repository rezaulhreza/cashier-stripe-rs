//! Checks `Cashier::current` before anything sets up the global instance.
//! This binary never calls `Cashier::init`.

use cashier::{Cashier, Error};

#[tokio::test]
async fn current_fails_cleanly_before_init() {
    assert!(matches!(Cashier::current(), Err(Error::NotInitialised)));
}
