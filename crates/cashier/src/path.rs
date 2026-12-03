//! Building the paths of Stripe API requests.

use crate::error::{Error, Result};

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Checks an ID that names one Stripe object and percent-encodes it for a
/// request path.
///
/// A blank ID would turn the path into a list endpoint, and `.` and `..` are
/// dot-segments, so they are rejected with [`Error::InvalidId`] before any
/// request. `kind` names the object in the error, for example
/// `"subscription"`.
pub(crate) fn id(kind: &'static str, id: &str) -> Result<String> {
    if id.trim().is_empty() || id == "." || id == ".." {
        return Err(Error::InvalidId {
            kind,
            id: id.to_owned(),
        });
    }
    Ok(segment(id))
}

/// Percent-encodes `id` for use as one segment of a request path.
///
/// Stripe IDs contain only letters, digits and underscores, so they pass
/// through unchanged. Any other byte, in particular `/`, `?`, `#` and `.`,
/// becomes `%XX`, so a malformed ID cannot reach another endpoint. Callers
/// reject IDs that are blank, `.` or `..` before this point.
pub(crate) fn segment(id: &str) -> String {
    let mut encoded = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::{id, segment};

    #[test]
    fn id_rejects_blank_and_dot_segment_ids() {
        for bad in ["", " ", "\t", ".", ".."] {
            assert!(id("price", bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            id("price", "price_1/x").ok().as_deref(),
            Some("price_1%2Fx")
        );
    }

    #[test]
    fn stripe_ids_are_unchanged() {
        assert_eq!(segment("cus_Nffrf3HGS7Fxkn"), "cus_Nffrf3HGS7Fxkn");
    }

    #[test]
    fn separators_are_encoded() {
        assert_eq!(segment("cus/x?y#z"), "cus%2Fx%3Fy%23z");
        assert_eq!(segment("a b"), "a%20b");
        assert_eq!(segment("../x"), "%2E%2E%2Fx");
    }

    #[test]
    fn dot_segments_are_encoded() {
        assert_eq!(segment("."), "%2E");
        assert_eq!(segment(".."), "%2E%2E");
        assert_eq!(segment("a.b"), "a%2Eb");
    }

    #[test]
    fn non_ascii_bytes_are_encoded() {
        assert_eq!(segment("é"), "%C3%A9");
    }
}
