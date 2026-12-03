//! How Stripe prorates changes and handles failed payments.

/// How Stripe prorates a change to a subscription: the
/// `proration_behavior` parameter.
///
/// The enum is `#[non_exhaustive]`: later releases can add values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProrationBehaviour {
    /// Prorate the change on the next invoice: `create_prorations`. This is
    /// the default.
    #[default]
    CreateProrations,
    /// Do not prorate: `none`.
    None,
    /// Prorate the change and invoice it at once: `always_invoice`.
    AlwaysInvoice,
}

impl ProrationBehaviour {
    /// The value Stripe reads, for example `"create_prorations"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreateProrations => "create_prorations",
            Self::None => "none",
            Self::AlwaysInvoice => "always_invoice",
        }
    }
}

/// What Stripe does when the payment for a subscription change fails: the
/// `payment_behavior` parameter.
///
/// The enum is `#[non_exhaustive]`: later releases can add values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PaymentBehaviour {
    /// Make the change and leave the payment incomplete for the customer to
    /// complete: `default_incomplete`. This is the default.
    #[default]
    DefaultIncomplete,
    /// Make the change and mark the subscription past due or incomplete when
    /// the payment fails: `allow_incomplete`.
    AllowIncomplete,
    /// Keep the change pending until the payment succeeds:
    /// `pending_if_incomplete`.
    PendingIfIncomplete,
    /// Reject the change when the payment fails: `error_if_incomplete`.
    ErrorIfIncomplete,
}

impl PaymentBehaviour {
    /// The value Stripe reads, for example `"default_incomplete"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DefaultIncomplete => "default_incomplete",
            Self::AllowIncomplete => "allow_incomplete",
            Self::PendingIfIncomplete => "pending_if_incomplete",
            Self::ErrorIfIncomplete => "error_if_incomplete",
        }
    }
}
