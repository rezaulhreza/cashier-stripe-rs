//! Helpers for the tax ID methods of [`ManagesCustomer`](super::ManagesCustomer).

use stripe::StripeError;
use stripe_shared::ApiErrorsType;

use crate::error::{Error, Result};
use crate::path;

/// The request path of one tax ID of the Stripe customer at `customer_path`.
///
/// The ID comes from the caller. A blank ID would make the path the tax ID
/// list, and `.` and `..` are dot-segments, so they are rejected before any
/// request.
pub(super) fn tax_id_path(customer_path: &str, id: &str) -> Result<String> {
    if id.trim().is_empty() || id == "." || id == ".." {
        return Err(Error::InvalidTaxId(id.to_owned()));
    }
    Ok(format!("{customer_path}/tax_ids/{}", path::segment(id)))
}

/// Whether Stripe answered that the requested object does not exist.
///
/// Stripe also uses `invalid_request_error` for rate limits and for key and
/// permission failures, so the type alone is not enough. Only status 404 with
/// that type means the object is missing.
pub(super) fn is_not_found(error: &Error) -> bool {
    matches!(
        error,
        Error::Stripe(StripeError::Stripe(api_errors, 404))
            if api_errors.type_ == ApiErrorsType::InvalidRequestError
    )
}

#[cfg(test)]
mod tests {
    use super::tax_id_path;

    #[test]
    fn path_nests_the_tax_id_under_the_customer() {
        assert_eq!(
            tax_id_path("/customers/cus_1", "txi_1").ok().as_deref(),
            Some("/customers/cus_1/tax_ids/txi_1")
        );
    }

    #[test]
    fn path_encodes_separators() {
        assert_eq!(
            tax_id_path("/customers/cus_1", "a/b").ok().as_deref(),
            Some("/customers/cus_1/tax_ids/a%2Fb")
        );
    }

    #[test]
    fn path_rejects_blank_and_dot_segment_ids() {
        for id in ["", " ", "\t\n", ".", ".."] {
            assert!(tax_id_path("/customers/cus_1", id).is_err(), "{id:?}");
        }
    }
}
