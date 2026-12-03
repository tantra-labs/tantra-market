//! Shared REST snapshot HTTP helpers (status/transport error classification).
//!
//! Messages carry only caller-supplied context plus the status code or error kind; never
//! headers, tokens, or URLs with query strings.

use std::time::Duration;

use crate::MdError;

/// Default per-request timeout for REST snapshot calls.
pub const DEFAULT_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);

/// Classify a non-success snapshot HTTP status.
///
/// 401/403 map to [`MdError::Auth`], 429 to [`MdError::RateLimited`] (parsing integer-seconds
/// `Retry-After`), everything else (408, 5xx, other 4xx) to [`MdError::Transport`].
pub fn snapshot_status_error(
    status: reqwest::StatusCode,
    retry_after: Option<&str>,
    context: &str,
) -> MdError {
    match status.as_u16() {
        401 | 403 => MdError::Auth(format!("{context} failed with HTTP {status}")),
        429 => MdError::RateLimited {
            retry_after: retry_after
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs),
        },
        _ => MdError::Transport(format!("{context} failed with HTTP {status}")),
    }
}

/// Classify a snapshot request/decoding error, stripping any URL from the message.
pub fn snapshot_transport_error(err: reqwest::Error, context: &str) -> MdError {
    if err.is_timeout() {
        return MdError::Timeout;
    }
    let err = err.without_url();
    MdError::Transport(format!("{context}: {err}"))
}
