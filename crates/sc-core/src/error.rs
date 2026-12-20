//! Error types for `sc-core`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Structured reason why a SoundCloud track cannot be played natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StreamUnavailableReason {
    /// Geo-restricted / blocked in the active region or account country.
    RegionBlocked,
    /// Requires SoundCloud Go+ subscription (`SNIP` / `SUB_HIGH_TIER`).
    GoPlusPreviewOnly,
    /// Encrypted with Widevine, PlayReady, or FairPlay DRM.
    #[default]
    WidevineDrm,
    /// Generic 404, deleted, or missing playable transcoding.
    Unavailable,
}

impl StreamUnavailableReason {
    /// Returns `true` when retrying unauthenticated through the same proxy may unlock playback.
    #[must_use]
    pub const fn should_retry_as_guest(self) -> bool {
        !matches!(self, Self::WidevineDrm)
    }

    /// Returns a concise user-facing explanation.
    #[must_use]
    pub const fn default_message(self) -> &'static str {
        match self {
            Self::RegionBlocked => "Not available in your region",
            Self::GoPlusPreviewOnly => "Requires SoundCloud Go+",
            Self::WidevineDrm => "Protected by Widevine DRM (not supported in native Rust player)",
            Self::Unavailable => "Track stream unavailable",
        }
    }

    /// Returns a short uppercase badge label for track rows and detail views.
    #[must_use]
    pub const fn badge_label(self) -> Option<&'static str> {
        match self {
            Self::RegionBlocked => Some("REGION"),
            Self::GoPlusPreviewOnly => Some("GO+"),
            Self::WidevineDrm => Some("DRM"),
            Self::Unavailable => None,
        }
    }
}

/// Unified error type returned by SoundCloud API, settings, and cache operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScError {
    /// SoundCloud or DataDome challenged the request and requires verification.
    #[error("datadome verification required: {message}")]
    DataDomeRequired {
        /// Human-readable explanation of the challenge.
        message: String,
        /// Optional challenge URL extracted from the response body.
        challenge_url: Option<String>,
    },
    /// Explicit authentication failure (HTTP 401 after fresh `client_id` verification).
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    /// Proxy rejected credentials (HTTP 407).
    #[error("proxy authentication failed: {0}")]
    ProxyAuthRequired(String),
    /// Rate limit reached (HTTP 429).
    #[error("rate limited: {0}")]
    RateLimited(String),
    /// Unexpected HTTP error status from an upstream endpoint.
    #[error("http {status}: {message}")]
    Http {
        /// HTTP status code returned by upstream.
        status: u16,
        /// Redacted message or truncated body snippet.
        message: String,
    },
    /// Network, DNS, TLS, or proxy transport error (credentials redacted).
    #[error("network error: {0}")]
    Network(String),
    /// Caller supplied invalid input.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// Response or file payload could not be parsed.
    #[error("parse error: {0}")]
    Parse(String),
    /// Response payload exceeded its configured safety byte limit.
    #[error("response exceeded byte limit of {limit}")]
    ResponseTooLarge {
        /// Maximum permitted payload size in bytes.
        limit: usize,
    },
    /// Filesystem read/write failure.
    #[error("io error: {0}")]
    Io(String),
    /// Requested resource was not found.
    #[error("not found: {0}")]
    NotFound(String),
    /// Track has no unencrypted playable transcoding (region-blocked, Go+, Widevine DRM, or unavailable).
    #[error("stream unavailable for track {track_id} ({category:?}): {reason}")]
    DrmProtected {
        /// SoundCloud numeric track ID.
        track_id: u64,
        /// Track permalink URL on soundcloud.com if available.
        permalink_url: Option<String>,
        /// Structured reason classification.
        category: StreamUnavailableReason,
        /// Reason the stream cannot be played natively.
        reason: String,
    },
    /// In-flight operation was cancelled before completion.
    #[error("operation cancelled")]
    Cancelled,
}

impl ScError {
    /// Returns `true` for errors that must never poison negative caches.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::DataDomeRequired { .. }
                | Self::ProxyAuthRequired(_)
                | Self::RateLimited(_)
                | Self::Network(_)
                | Self::Cancelled
                | Self::Http {
                    status: 403 | 407 | 408 | 429 | 500..=599,
                    ..
                }
        )
    }

    /// Returns `true` for proxy or transport failures.
    #[must_use]
    pub fn is_proxy_or_network(&self) -> bool {
        matches!(self, Self::ProxyAuthRequired(_) | Self::Network(_))
    }
}

/// Error returned by [`crate::SoundCloudClient::get_me_checked`].
///
/// Only [`GetMeError::Unauthorized`] authorizes clearing a persisted `oauth_token`.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GetMeError {
    /// Confirmed HTTP 401 on a non-HTML, non-DataDome body after refreshing `client_id`.
    #[error("{0}")]
    Unauthorized(String),
    /// Transient, proxy, rate-limit, 403/DataDome, or unverified 401 error; keep the token.
    #[error("{0}")]
    Recoverable(String),
}

impl GetMeError {
    /// Returns `true` only when the persisted `oauth_token` may be cleared.
    #[must_use]
    pub const fn should_clear_token(&self) -> bool {
        matches!(self, Self::Unauthorized(_))
    }
}
