//! Network policy shared by GitHub release checks and yt-dlp installation.

use crate::ScError;

/// Retry transport and HTTP failures only. Integrity, size and local errors are final.
pub(crate) async fn direct_first<T, F: Future<Output = Result<T, ScError>>>(
    operation: &'static str,
    proxy_enabled: bool,
    mut attempt: impl FnMut(bool) -> F,
) -> Result<T, ScError> {
    let direct = attempt(false).await;
    if let Err(error) = &direct {
        let retry = proxy_enabled && matches!(error, ScError::Network(_) | ScError::Http { .. });
        tracing::warn!(operation, %error, retry, "direct GitHub request failed");
        if retry {
            return attempt(true).await.inspect_err(|error| {
                tracing::warn!(operation, %error, "proxied GitHub request failed");
            });
        }
    }
    direct
}

/// Avoid printing request URLs, signed redirect parameters, or proxy credentials.
pub(crate) fn request_error(label: &str, error: reqwest::Error) -> ScError {
    if error.is_redirect() {
        return ScError::InvalidInput(format!("{label} redirect blocked"));
    }
    let cause = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "connection failed (DNS, TCP or TLS)"
    } else if error.is_builder() {
        "HTTP client setup failed"
    } else if error.is_body() || error.is_decode() {
        "response interrupted"
    } else {
        "request failed"
    };
    let mut source = std::error::Error::source(&error);
    while let Some(inner) = source {
        if let Some(io) = inner.downcast_ref::<std::io::Error>() {
            tracing::warn!(label, cause, kind = ?io.kind(), os_code = ?io.raw_os_error(),
                "GitHub transport failure");
            break;
        }
        source = inner.source();
    }
    ScError::Network(format!("{label} {cause}"))
}
