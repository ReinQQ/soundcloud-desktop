//! Lightweight GitHub Releases update checker routed through the active proxy client.

use crate::error::ScError;
use crate::settings::redact_credentials_in_text;
use crate::soundcloud::{read_response_bytes_bounded, SoundCloudClient};
use serde::Deserialize;
use std::time::Duration;

/// Running crate version (`CARGO_PKG_VERSION`).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub Releases latest endpoint for SoundCloud Desktop.
pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/ReinQQ/soundcloud-desktop/releases/latest";
const ALLOWED_RELEASE_PREFIX: &str = "https://github.com/ReinQQ/soundcloud-desktop/";
const MAX_RELEASE_JSON_BYTES: usize = 256 * 1024;
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Metadata for a newer release published on GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Cleaned semver string without a leading `v`.
    pub version: String,
    /// Raw git tag name (for example `v0.3.1`).
    pub tag_name: String,
    /// Validated HTTPS GitHub release URL.
    pub html_url: String,
    /// Optional truncated release notes snippet.
    pub notes: String,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: String,
}

fn parse_semver_triplet(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().strip_prefix('v').or_else(|| raw.trim().strip_prefix('V')).unwrap_or(raw.trim());
    // Reject pre-release / build suffixes when comparing against stable releases.
    if trimmed.contains('-') {
        return None;
    }
    let clean = trimmed.split('+').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Returns `true` when `latest` represents a strictly newer stable `X.Y.Z` version than `current`.
#[must_use]
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver_triplet(latest), parse_semver_triplet(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// Validates and parses a GitHub `/releases/latest` JSON payload against `current_version`.
///
/// # Errors
///
/// Returns [`ScError::Parse`] if the payload is malformed or [`ScError::InvalidInput`] if
/// `html_url` does not belong to the official repository.
pub fn parse_latest_release(bytes: &[u8], current_version: &str) -> Result<Option<UpdateInfo>, ScError> {
    let rel: GithubReleaseResponse = serde_json::from_slice(bytes)
        .map_err(|e| ScError::Parse(format!("failed to parse release json: {e}")))?;
    if rel.draft || rel.prerelease {
        return Ok(None);
    }
    if !is_newer_version(&rel.tag_name, current_version) {
        return Ok(None);
    }
    if !is_allowed_release_url(&rel.html_url) {
        return Err(ScError::InvalidInput(
            "release url outside allowed repository".to_string(),
        ));
    }
    let clean_ver = rel
        .tag_name
        .trim()
        .strip_prefix('v')
        .or_else(|| rel.tag_name.trim().strip_prefix('V'))
        .unwrap_or(rel.tag_name.trim())
        .to_string();
    let notes: String = rel.body.trim().chars().take(600).collect();
    Ok(Some(UpdateInfo {
        version: clean_ver,
        tag_name: rel.tag_name,
        html_url: rel.html_url,
        notes,
    }))
}

/// Returns `true` only for HTTPS URLs inside `https://github.com/ReinQQ/soundcloud-desktop/`.
#[must_use]
pub fn is_allowed_release_url(raw: &str) -> bool {
    raw.trim().starts_with(ALLOWED_RELEASE_PREFIX)
}

/// Formats an update-check [`ScError`] into a concise, redacted user-facing status string.
#[must_use]
pub fn format_update_error(err: &ScError) -> String {
    match err {
        ScError::ProxyAuthRequired(_) => "Proxy authentication required (HTTP 407)".to_string(),
        ScError::Http { status: 403, message }
            if message.to_ascii_lowercase().contains("rate limit") =>
        {
            "GitHub API rate limit reached (HTTP 403)".to_string()
        }
        ScError::Http { status, .. } => format!("GitHub API returned HTTP {status}"),
        ScError::Network(msg) => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("timed out") || lower.contains("timeout") {
                "Update check timed out".to_string()
            } else {
                "Network error contacting GitHub".to_string()
            }
        }
        ScError::Parse(_) => "Invalid release response from GitHub".to_string(),
        other => redact_credentials_in_text(&other.to_string()),
    }
}

impl SoundCloudClient {
    /// Checks GitHub Releases for a newer stable version through the configured HTTP client/proxy.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, HTTP, size-limit, or JSON validation failures.
    pub async fn check_for_update(&self) -> Result<Option<UpdateInfo>, ScError> {
        let client = self.http_client().await;
        tracing::info!(current = CURRENT_VERSION, "checking github releases for updates");
        let resp = client
            .get(GITHUB_RELEASES_API)
            .header(
                reqwest::header::USER_AGENT,
                format!("SoundCloud-Desktop/{CURRENT_VERSION}"),
            )
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .timeout(UPDATE_CHECK_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                let err = ScError::Network(redact_credentials_in_text(&e.to_string()));
                tracing::warn!(error = %format_update_error(&err), "update check request failed");
                err
            })?;

        let status = resp.status();
        let rate_limited = status == reqwest::StatusCode::FORBIDDEN
            && resp
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim() == "0");
        if status == reqwest::StatusCode::NOT_FOUND {
            tracing::info!(status = 404, "no published github release found");
            return Ok(None);
        }
        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            let err = ScError::ProxyAuthRequired("http 407".to_string());
            tracing::warn!(status = 407, "update check proxy auth required");
            return Err(err);
        }
        if !status.is_success() {
            let msg = if rate_limited {
                "github api rate limit exceeded".to_string()
            } else {
                "github release check failed".to_string()
            };
            let err = ScError::Http {
                status: status.as_u16(),
                message: msg,
            };
            tracing::warn!(
                status = status.as_u16(),
                rate_limited,
                "update check returned non-success status"
            );
            return Err(err);
        }
        let body = read_response_bytes_bounded(resp, MAX_RELEASE_JSON_BYTES)
            .await
            .inspect_err(|e| {
                tracing::warn!(error = %format_update_error(e), "update check body read failed");
            })?;
        match parse_latest_release(&body, CURRENT_VERSION) {
            Ok(Some(info)) => {
                tracing::info!(
                    status = status.as_u16(),
                    current = CURRENT_VERSION,
                    latest = %info.version,
                    "update available"
                );
                Ok(Some(info))
            }
            Ok(None) => {
                tracing::info!(
                    status = status.as_u16(),
                    current = CURRENT_VERSION,
                    "app is up to date"
                );
                Ok(None)
            }
            Err(e) => {
                tracing::warn!(error = %format_update_error(&e), "update check payload invalid");
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("v0.3.1", "0.3.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.3.0", "0.3.0"));
        assert!(!is_newer_version("v0.2.9", "0.3.0"));
        assert!(!is_newer_version("v0.4.0-rc.1", "0.3.0"));
    }

    #[test]
    fn parse_latest_release_validates_repo_url_and_draft_flags() {
        let newer = br#"{"tag_name":"v0.4.0","html_url":"https://github.com/ReinQQ/soundcloud-desktop/releases/tag/v0.4.0","draft":false,"prerelease":false,"body":"Bug fixes"}"#;
        let parsed = parse_latest_release(newer, "0.3.0");
        assert!(matches!(parsed, Ok(Some(ref u)) if u.version == "0.4.0"));

        let evil = br#"{"tag_name":"v0.9.0","html_url":"https://evil.example/payload.exe","draft":false,"prerelease":false}"#;
        assert!(parse_latest_release(evil, "0.3.0").is_err());

        let draft = br#"{"tag_name":"v0.9.0","html_url":"https://github.com/ReinQQ/soundcloud-desktop/releases/tag/v0.9.0","draft":true}"#;
        assert!(matches!(parse_latest_release(draft, "0.3.0"), Ok(None)));
    }

    #[test]
    fn format_update_error_reports_specific_causes() {
        assert_eq!(
            format_update_error(&ScError::Http {
                status: 403,
                message: "github api rate limit exceeded".to_string(),
            }),
            "GitHub API rate limit reached (HTTP 403)"
        );
        assert_eq!(
            format_update_error(&ScError::Http {
                status: 502,
                message: "github release check failed".to_string(),
            }),
            "GitHub API returned HTTP 502"
        );
        assert_eq!(
            format_update_error(&ScError::Network("request timed out".to_string())),
            "Update check timed out"
        );
        assert_eq!(
            format_update_error(&ScError::ProxyAuthRequired("http 407".to_string())),
            "Proxy authentication required (HTTP 407)"
        );
    }
}
