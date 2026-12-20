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

impl SoundCloudClient {
    /// Checks GitHub Releases for a newer stable version through the configured HTTP client/proxy.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, HTTP, size-limit, or JSON validation failures.
    pub async fn check_for_update(&self) -> Result<Option<UpdateInfo>, ScError> {
        let client = self.http_client().await;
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
            .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?;

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(ScError::Http {
                status: status.as_u16(),
                message: "github release check failed".to_string(),
            });
        }
        let body = read_response_bytes_bounded(resp, MAX_RELEASE_JSON_BYTES).await?;
        parse_latest_release(&body, CURRENT_VERSION)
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
}
