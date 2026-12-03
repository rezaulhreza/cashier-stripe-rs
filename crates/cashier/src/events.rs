//! Hooks that let the application react to what Cashier does.

use serde_json::Value;

use crate::payment::Payment;
use crate::store::BillableRecord;

/// Receives the events that Cashier fires while it handles a Stripe webhook.
///
/// Every method has a default body that does nothing, so implement only the
/// hooks you need. Register the listener with
/// [`CashierConfigBuilder::events`](crate::CashierConfigBuilder::events).
/// Cashier awaits each hook before it goes on, and a hook cannot fail the
/// webhook: send slow work, such as an email, to your own queue.
///
/// Cashier holds the listener as `Arc<dyn CashierEvents>`, so the trait uses
/// [`async_trait`](crate::async_trait).
///
/// ```
/// use cashier::{CashierEvents, Payment, async_trait, store::BillableRecord};
///
/// #[derive(Debug)]
/// struct Mailer;
///
/// #[async_trait]
/// impl CashierEvents for Mailer {
///     async fn payment_action_required(&self, billable: &BillableRecord, payment: &Payment) {
///         println!("ask billable {} to confirm payment {}", billable.id, payment.id());
///     }
/// }
/// ```
#[async_trait::async_trait]
pub trait CashierEvents: Send + Sync + 'static {
    /// Runs for every webhook event whose signature is valid, before its
    /// handler. `payload` is the whole Stripe event.
    async fn webhook_received(&self, payload: &Value) {
        let _ = payload;
    }

    /// Runs after the handler of a webhook event succeeds. Events with no
    /// handler do not fire it.
    async fn webhook_handled(&self, payload: &Value) {
        let _ = payload;
    }

    /// Runs when an `invoice.payment_action_required` event arrives for a
    /// known billable, outside an on-session checkout. The customer must
    /// confirm `payment`, for example with 3D Secure: send them a link to do
    /// so.
    async fn payment_action_required(&self, billable: &BillableRecord, payment: &Payment) {
        let _ = (billable, payment);
    }
}
