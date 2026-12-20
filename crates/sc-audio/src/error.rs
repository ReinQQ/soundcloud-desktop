//! Error types for `sc-audio`.

use sc_core::StreamUnavailableReason;
use thiserror::Error;

/// Errors produced by stream fetching, HLS parsing, decoding, and audio output.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AudioError {
    /// Underlying SoundCloud API or settings error.
    #[error("core error: {0}")]
    Core(String),
    /// CDN signed URL expired or was evicted (HTTP 403, 404, or 410).
    #[error("stream url expired (http {status})")]
    StreamUrlExpired {
        /// HTTP status code returned by the CDN.
        status: u16,
    },
    /// Stream or playlist cannot be played natively (region-blocked, Go+, Widevine DRM, or unavailable).
    #[error("stream unavailable ({category:?}): {reason}")]
    DrmProtected {
        /// Optional permalink URL on soundcloud.com.
        permalink_url: Option<String>,
        /// Structured reason classification.
        category: StreamUnavailableReason,
        /// Human-readable reason explaining why native playback is blocked.
        reason: String,
    },
    /// HLS manifest exceeded the total byte budget.
    #[error("hls playlist exceeded byte limit of {limit}")]
    PlaylistTooLarge {
        /// Maximum permitted playlist size in bytes.
        limit: usize,
    },
    /// A single HLS manifest line exceeded the record byte budget.
    #[error("hls playlist line exceeded byte limit of {limit}")]
    PlaylistLineTooLong {
        /// Maximum permitted payload bytes per line (excluding LF).
        limit: usize,
    },
    /// HLS manifest contains malformed syntax or exceeds segment count limits.
    #[error("invalid hls playlist: {0}")]
    InvalidPlaylist(String),
    /// A media segment exceeded its maximum permitted download size.
    #[error("hls segment exceeded byte limit of {limit}")]
    SegmentTooLarge {
        /// Maximum permitted segment size in bytes.
        limit: usize,
    },
    /// HTTP/proxy transport error (credentials redacted).
    #[error("network error: {0}")]
    Network(String),
    /// Proxy rejected credentials (HTTP 407).
    #[error("proxy authentication failed (http 407)")]
    ProxyAuthRequired,
    /// Unexpected HTTP error status from media host.
    #[error("http {status}: {message}")]
    Http {
        /// HTTP status code.
        status: u16,
        /// Redacted diagnostic detail.
        message: String,
    },
    /// Decoder could not probe or decode the audio stream.
    #[error("decode error: {0}")]
    Decode(String),
    /// Audio output device could not be opened or configured.
    #[error("audio device error: {0}")]
    Device(String),
    /// Playback task or fetch was cancelled by a newer `play_seq` or stop.
    #[error("playback cancelled")]
    Cancelled,
}

impl From<sc_core::ScError> for AudioError {
    fn from(err: sc_core::ScError) -> Self {
        match err {
            sc_core::ScError::DrmProtected {
                permalink_url,
                category,
                reason,
                ..
            } => Self::DrmProtected {
                permalink_url,
                category,
                reason,
            },
            sc_core::ScError::ProxyAuthRequired(_) => Self::ProxyAuthRequired,
            sc_core::ScError::Cancelled => Self::Cancelled,
            other => Self::Core(other.to_string()),
        }
    }
}
