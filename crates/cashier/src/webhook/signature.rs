//! The `Stripe-Signature` header check.

use std::time::Duration;

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// Why a webhook signature check failed.
///
/// The enum is `#[non_exhaustive]`: later releases can add reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WebhookSignatureError {
    /// No webhook secret is configured, so no request can be trusted.
    #[error("no webhook secret is configured")]
    MissingSecret,
    /// The request has no `Stripe-Signature` header.
    #[error("the request has no Stripe-Signature header")]
    MissingHeader,
    /// The `Stripe-Signature` header has no numeric timestamp or no `v1`
    /// signature.
    #[error("the Stripe-Signature header has no timestamp or no v1 signature")]
    InvalidHeader,
    /// No `v1` signature in the header matches the body and the secret.
    #[error("no v1 signature in the Stripe-Signature header matches the payload")]
    NoMatchingSignature,
    /// The signed timestamp is further from the current time than the
    /// tolerance allows.
    #[error("the Stripe-Signature timestamp is outside the tolerance")]
    TimestampOutsideTolerance,
}

/// Checks the `Stripe-Signature` header of a webhook request.
///
/// `payload` is the raw request body, exactly as received. The header holds a
/// timestamp `t` and one or more `v1` signatures. One of them must be the
/// HMAC-SHA256 of `"{t}.{payload}"` with `secret`, and `t` must be no more
/// than `tolerance` away from the current time, in the past or the future. A
/// zero `tolerance` turns the time check off. The API version of the event
/// is not checked.
///
/// [`handle`](crate::webhook::handle) runs this check with the secret and the
/// tolerance from the configuration.
///
/// # Errors
///
/// Returns the [`WebhookSignatureError`] of the first check that fails.
pub fn verify_signature(
    payload: &[u8],
    header: &str,
    secret: &str,
    tolerance: Duration,
) -> Result<(), WebhookSignatureError> {
    verify_at(payload, header, secret, tolerance, Utc::now())
}

/// [`verify_signature`] against the given current time.
fn verify_at(
    payload: &[u8],
    header: &str,
    secret: &str,
    tolerance: Duration,
    now: DateTime<Utc>,
) -> Result<(), WebhookSignatureError> {
    if secret.is_empty() {
        return Err(WebhookSignatureError::MissingSecret);
    }
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", value)) => timestamp = value.parse::<i64>().ok(),
            Some(("v1", value)) => signatures.push(value),
            _ => {}
        }
    }
    let Some(timestamp) = timestamp.filter(|_| !signatures.is_empty()) else {
        return Err(WebhookSignatureError::InvalidHeader);
    };

    let Some(expected) = signer(secret, timestamp, payload) else {
        return Err(WebhookSignatureError::NoMatchingSignature);
    };
    let matches = signatures.iter().any(|signature| {
        hex::decode(signature).is_ok_and(|bytes| expected.clone().verify_slice(&bytes).is_ok())
    });
    if !matches {
        return Err(WebhookSignatureError::NoMatchingSignature);
    }

    if !tolerance.is_zero() && now.timestamp().abs_diff(timestamp) > tolerance.as_secs() {
        return Err(WebhookSignatureError::TimestampOutsideTolerance);
    }
    Ok(())
}

/// The HMAC-SHA256 state after `"{timestamp}.{payload}"`, keyed with
/// `secret`. HMAC accepts a key of any length, so this is `None` only if the
/// HMAC crate changes that rule.
pub(crate) fn signer(secret: &str, timestamp: i64, payload: &[u8]) -> Option<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(payload);
    Some(mac)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "whsec_test";
    const BODY: &[u8] = b"Signed Body";
    const NOW: i64 = 1_800_000_000;
    const TOLERANCE: Duration = Duration::from_secs(300);

    fn sign(timestamp: i64, secret: &str) -> String {
        signer(secret, timestamp, BODY)
            .map(|mac| hex::encode(mac.finalize().into_bytes()))
            .unwrap_or_default()
    }

    fn header(timestamp: i64) -> String {
        format!("t={timestamp},v1={}", sign(timestamp, SECRET))
    }

    fn check(header: &str, tolerance: Duration) -> Result<(), WebhookSignatureError> {
        let now = DateTime::from_timestamp(NOW, 0).unwrap_or_default();
        verify_at(BODY, header, SECRET, tolerance, now)
    }

    #[test]
    fn matching_signature_passes() {
        assert_eq!(check(&header(NOW), TOLERANCE), Ok(()));
    }

    #[test]
    fn timestamp_at_the_tolerance_passes() {
        assert_eq!(check(&header(NOW - 300), TOLERANCE), Ok(()));
    }

    #[test]
    fn timestamp_one_second_past_the_tolerance_fails() {
        assert_eq!(
            check(&header(NOW - 301), TOLERANCE),
            Err(WebhookSignatureError::TimestampOutsideTolerance)
        );
    }

    #[test]
    fn future_timestamp_outside_tolerance_fails() {
        assert_eq!(
            check(&header(NOW + 301), TOLERANCE),
            Err(WebhookSignatureError::TimestampOutsideTolerance)
        );
    }

    #[test]
    fn custom_tolerance_widens_the_window() {
        assert_eq!(check(&header(NOW - 600), Duration::from_secs(600)), Ok(()));
    }

    #[test]
    fn zero_tolerance_skips_the_time_check() {
        assert_eq!(check(&header(NOW - 86_400), Duration::ZERO), Ok(()));
    }

    #[test]
    fn signature_from_another_secret_fails() {
        let header = format!("t={NOW},v1={}", sign(NOW, "whsec_other"));
        assert_eq!(
            check(&header, TOLERANCE),
            Err(WebhookSignatureError::NoMatchingSignature)
        );
    }

    #[test]
    fn signature_that_is_not_hex_fails() {
        assert_eq!(
            check(&format!("t={NOW},v1=fail"), TOLERANCE),
            Err(WebhookSignatureError::NoMatchingSignature)
        );
    }

    #[test]
    fn signature_over_another_timestamp_fails() {
        let header = format!("t={NOW},v1={}", sign(NOW - 1, SECRET));
        assert_eq!(
            check(&header, TOLERANCE),
            Err(WebhookSignatureError::NoMatchingSignature)
        );
    }

    #[test]
    fn any_matching_v1_signature_passes() {
        let header = format!(
            "t={NOW},v1={},v0=ignored,v1={}",
            sign(NOW, "whsec_old"),
            sign(NOW, SECRET)
        );
        assert_eq!(check(&header, TOLERANCE), Ok(()));
    }

    #[test]
    fn non_numeric_timestamp_is_an_invalid_header() {
        let header = format!("t=invalid,v1={}", sign(NOW, SECRET));
        assert_eq!(
            check(&header, TOLERANCE),
            Err(WebhookSignatureError::InvalidHeader)
        );
    }

    #[test]
    fn header_without_timestamp_or_signature_is_invalid() {
        assert_eq!(
            check(&format!("v1={}", sign(NOW, SECRET)), TOLERANCE),
            Err(WebhookSignatureError::InvalidHeader)
        );
        assert_eq!(
            check(&format!("t={NOW}"), TOLERANCE),
            Err(WebhookSignatureError::InvalidHeader)
        );
        assert_eq!(
            check("", TOLERANCE),
            Err(WebhookSignatureError::InvalidHeader)
        );
    }

    #[test]
    fn empty_secret_fails_before_the_header_is_read() {
        let now = DateTime::from_timestamp(NOW, 0).unwrap_or_default();
        assert_eq!(
            verify_at(BODY, &header(NOW), "", TOLERANCE, now),
            Err(WebhookSignatureError::MissingSecret)
        );
    }
}
