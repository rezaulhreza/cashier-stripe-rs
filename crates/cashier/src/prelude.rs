//! The items that most code using Cashier needs.
//!
//! ```
//! use cashier::prelude::*;
//! ```

pub use crate::store::BillableId;
pub use crate::{
    Address, Billable, Cashier, CashierConfig, ManagesCustomer, ManagesPaymentMethods,
    ManagesSubscriptions, Options, Payment, Result, Subscription, SubscriptionItem, opts,
};
pub use stripe_shared::{Customer, PaymentMethod, TaxId};
