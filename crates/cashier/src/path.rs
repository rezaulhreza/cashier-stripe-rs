//! Building the paths of Stripe API requests.

const HEX: &[u8; 16] = b"0123456789ABCDEF";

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
    use super::segment;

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
