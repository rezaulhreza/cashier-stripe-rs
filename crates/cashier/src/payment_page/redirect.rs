//! The check of the `redirect` value of the payment page.

use url::Url;

/// Why a `redirect` value was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RedirectError {
    /// The URL has a scheme other than `http` or `https`.
    #[error("redirect scheme {0:?} is not allowed")]
    Scheme(String),
    /// The URL leads to a host other than the host of the request.
    #[error("redirect host {0:?} does not match the request host")]
    Host(String),
    /// The value is not a URL, or the request host is not a host.
    #[error("redirect URL {0:?} is not valid")]
    Invalid(String),
}

/// Checks that `redirect` is a safe target for the "Go back" link of a page
/// served on `request_host`.
///
/// A relative URL such as `/billing` passes. An absolute URL passes when its
/// scheme is `http` or `https` and its host is the host of `request_host`;
/// ports are not compared. A value such as `//other.example/` resolves to
/// another host and is refused.
///
/// # Errors
///
/// Returns [`RedirectError`] with the reason the value is refused.
///
/// ```
/// use cashier::payment_page::verify_redirect_url;
///
/// assert!(verify_redirect_url("/billing", "example.com").is_ok());
/// assert!(verify_redirect_url("https://example.com/billing", "example.com").is_ok());
/// assert!(verify_redirect_url("https://other.example/", "example.com").is_err());
/// assert!(verify_redirect_url("javascript:alert(1)", "example.com").is_err());
/// ```
pub fn verify_redirect_url(redirect: &str, request_host: &str) -> Result<(), RedirectError> {
    let base = Url::parse(&format!("http://{request_host}/"))
        .map_err(|_| RedirectError::Invalid(request_host.to_owned()))?;
    let expected = base
        .host_str()
        .ok_or_else(|| RedirectError::Invalid(request_host.to_owned()))?;

    let target = base
        .join(redirect)
        .map_err(|_| RedirectError::Invalid(redirect.to_owned()))?;
    if !matches!(target.scheme(), "http" | "https") {
        return Err(RedirectError::Scheme(target.scheme().to_owned()));
    }
    match target.host_str() {
        Some(host) if host == expected => Ok(()),
        other => Err(RedirectError::Host(other.unwrap_or_default().to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_host_passes() {
        assert_eq!(
            verify_redirect_url("http://example.com/billing?tab=1", "example.com"),
            Ok(())
        );
    }

    #[test]
    fn host_is_compared_without_port_and_case() {
        assert_eq!(
            verify_redirect_url("https://EXAMPLE.com:8443/billing", "example.com:8080"),
            Ok(())
        );
    }

    #[test]
    fn other_host_fails() {
        assert_eq!(
            verify_redirect_url("https://other.example/", "example.com"),
            Err(RedirectError::Host("other.example".to_owned()))
        );
    }

    #[test]
    fn subdomain_of_the_request_host_fails() {
        assert!(verify_redirect_url("https://example.com.other.example/", "example.com").is_err());
    }

    #[test]
    fn non_http_scheme_fails() {
        assert_eq!(
            verify_redirect_url("javascript:alert(1)", "example.com"),
            Err(RedirectError::Scheme("javascript".to_owned()))
        );
        assert_eq!(
            verify_redirect_url("ftp://example.com/file", "example.com"),
            Err(RedirectError::Scheme("ftp".to_owned()))
        );
    }

    #[test]
    fn relative_urls_pass() {
        for redirect in ["/", "/billing", "billing", "?tab=invoices", "../account"] {
            assert_eq!(
                verify_redirect_url(redirect, "example.com"),
                Ok(()),
                "{redirect}"
            );
        }
    }

    #[test]
    fn protocol_relative_url_to_another_host_fails() {
        assert!(verify_redirect_url("//other.example/path", "example.com").is_err());
        assert!(verify_redirect_url("/\\other.example/path", "example.com").is_err());
    }

    #[test]
    fn invalid_request_host_fails() {
        assert!(matches!(
            verify_redirect_url("/billing", "exa mple.com"),
            Err(RedirectError::Invalid(_))
        ));
    }
}
