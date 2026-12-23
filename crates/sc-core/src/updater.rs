//! GitHub Releases update checker and SHA-256-verified 1-click self-updater
//! with direct-first release checks and optional proxy fallback.

use crate::error::ScError;
use crate::github::{direct_first, request_error};
use crate::settings::{default_local_data_dir, redact_credentials_in_text};
use crate::soundcloud::{read_response_bytes_bounded, SoundCloudClient};
use futures::TryStreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

/// Running crate version (`CARGO_PKG_VERSION`).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub Releases latest endpoint for SoundCloud Desktop.
pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/ReinQQ/soundcloud-desktop/releases/latest";
const ALLOWED_RELEASE_PREFIX: &str = "https://github.com/ReinQQ/soundcloud-desktop/";
const ALLOWED_ASSET_PREFIX: &str =
    "https://github.com/ReinQQ/soundcloud-desktop/releases/download/";
const MAX_RELEASE_JSON_BYTES: usize = 256 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;
const MAX_UPDATE_ASSET_BYTES: usize = 128 * 1024 * 1024;
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const UPDATE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

/// Validated downloadable asset attached to a GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    /// Exact asset filename (e.g. `soundcloud-desktop.exe` or `SHA256SUMS.txt`).
    pub name: String,
    /// Validated HTTPS GitHub Release download URL.
    pub download_url: String,
    /// Asset byte size reported by GitHub.
    pub size: u64,
}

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
    /// Direct portable Windows binary asset (`soundcloud-desktop.exe`), if present.
    pub exe_asset: Option<ReleaseAsset>,
    /// Portable Windows `.zip` archive asset, if present.
    pub zip_asset: Option<ReleaseAsset>,
    /// Release `SHA256SUMS.txt` checksum manifest, if present.
    pub checksums_asset: Option<ReleaseAsset>,
}

impl UpdateInfo {
    /// Returns `true` when both an installable Windows asset and a SHA-256 checksum asset exist.
    #[must_use]
    pub const fn supports_one_click_update(&self) -> bool {
        self.exe_asset.is_some() && self.checksums_asset.is_some()
    }
}

/// Staged, cryptographically verified update ready for atomic swap-and-relaunch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    /// Target release version (without `v` prefix).
    pub version: String,
    /// Verified path to the staged `soundcloud-desktop.exe`.
    pub staged_exe_path: PathBuf,
    /// Optional verified path to a bundled `yt-dlp.exe` extracted from a `.zip` archive.
    pub staged_ytdlp_path: Option<PathBuf>,
    /// Temporary staging directory containing the staged artifacts.
    pub staging_dir: PathBuf,
    /// Verified lowercase hex SHA-256 digest of the downloaded release asset.
    pub sha256_hex: String,
}

#[derive(Debug, Deserialize)]
struct GithubAssetResponse {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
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
    #[serde(default)]
    assets: Vec<GithubAssetResponse>,
}

fn parse_semver_triplet(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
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

/// Returns `true` only for HTTPS URLs inside `https://github.com/ReinQQ/soundcloud-desktop/`.
#[must_use]
pub fn is_allowed_release_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with(ALLOWED_RELEASE_PREFIX)
        && Url::parse(trimmed)
            .ok()
            .is_some_and(|u| u.scheme() == "https" && u.host_str() == Some("github.com"))
}

/// Returns `true` only for HTTPS GitHub Release asset download URLs belonging to this repository.
#[must_use]
pub fn is_allowed_update_asset_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with(ALLOWED_ASSET_PREFIX)
        && Url::parse(trimmed)
            .ok()
            .is_some_and(|u| u.scheme() == "https" && u.host_str() == Some("github.com"))
}

/// Returns `true` only for official HTTPS GitHub/CDN hosts allowed as final download targets.
#[must_use]
pub fn is_allowed_update_cdn_url(raw: &str) -> bool {
    let Ok(u) = Url::parse(raw.trim()) else {
        return false;
    };
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    matches!(
        u.host_str(),
        Some(
            "github.com"
                | "objects.githubusercontent.com"
                | "release-assets.githubusercontent.com"
                | "github-releases.githubusercontent.com"
        )
    )
}

/// Parses a `SHA256SUMS.txt` manifest and returns the 64-char lowercase hex digest for `filename`.
#[must_use]
pub fn parse_release_sha256_for_file(manifest: &str, filename: &str) -> Option<String> {
    let target = filename.trim();
    if target.is_empty() {
        return None;
    }
    for line in manifest.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let rest = parts.next()?;
        let name = rest.trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && (name.eq_ignore_ascii_case(target)
                || Path::new(name)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(target)))
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Computes the lowercase hex SHA-256 digest of `bytes` and verifies it matches `expected_hex`.
#[must_use]
pub fn verify_update_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    let expected = expected_hex.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let digest = Sha256::digest(bytes);
    let actual = format!("{digest:x}");
    actual.eq_ignore_ascii_case(expected)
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

    let mut exe_asset = None;
    let mut zip_asset = None;
    let mut checksums_asset = None;
    let archive_name = format!("soundcloud-desktop-{}-windows-x64.zip", rel.tag_name);
    for asset in rel.assets {
        if !is_allowed_update_asset_url(&asset.browser_download_url) {
            continue;
        }
        let parsed = ReleaseAsset {
            name: asset.name,
            download_url: asset.browser_download_url,
            size: asset.size,
        };
        if parsed.name == "soundcloud-desktop.exe" {
            exe_asset = Some(parsed);
        } else if parsed.name == archive_name {
            zip_asset = Some(parsed);
        } else if parsed.name == "SHA256SUMS.txt" {
            checksums_asset = Some(parsed);
        }
    }

    Ok(Some(UpdateInfo {
        version: clean_ver,
        tag_name: rel.tag_name,
        html_url: rel.html_url,
        notes,
        exe_asset,
        zip_asset,
        checksums_asset,
    }))
}

/// Formats an update-check or self-update [`ScError`] into a concise, redacted status string.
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

/// Escapes a path cleanly for inclusion inside a Windows `.cmd` batch script double-quoted string.
#[cfg(target_os = "windows")]
fn sanitize_cmd_path(path: &Path) -> Result<String, ScError> {
    let s = path
        .to_str()
        .ok_or_else(|| ScError::InvalidInput("update path contains non-UTF-8 characters".to_string()))?;
    if s.chars()
        .any(|c| matches!(c, '\r' | '\n' | '"' | '&' | '|' | '<' | '>' | '^' | '%'))
    {
        return Err(ScError::InvalidInput(
            "install path contains unsupported shell metacharacters; update manually via Open".to_string(),
        ));
    }
    Ok(s.to_string())
}

/// Launches a minimal detached atomic swap-and-relaunch helper on Windows for a verified [`StagedUpdate`].
///
/// Preserves `settings.json`, user-uploaded `themes/` backgrounds, and caches untouched.
/// Callers should immediately exit the running app once this returns `Ok(())`.
///
/// # Errors
///
/// Returns [`ScError`] if the current executable path cannot be resolved or the swap helper cannot spawn.
#[cfg(target_os = "windows")]
pub fn launch_staged_update_and_relaunch(staged: &StagedUpdate) -> Result<(), ScError> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let current_exe = std::env::current_exe()
        .map_err(|e| ScError::Io(format!("could not resolve running executable path: {e}")))?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| ScError::Io("running executable has no parent directory".to_string()))?;

    let target_exe = sanitize_cmd_path(&current_exe)?;
    let backup_exe = sanitize_cmd_path(&install_dir.join("soundcloud-desktop.exe.old"))?;
    let staged_exe = sanitize_cmd_path(&staged.staged_exe_path)?;
    let staging_dir = sanitize_cmd_path(&staged.staging_dir)?;
    let pid = std::process::id();

    let mut script = format!(
        "@echo off\r\n\
         setlocal\r\n\
         set \"PID={pid}\"\r\n\
         set \"TARGET={target_exe}\"\r\n\
         set \"BACKUP={backup_exe}\"\r\n\
         set \"STAGED={staged_exe}\"\r\n\
         for /L %%i in (1,1,40) do (\r\n\
           tasklist /FI \"PID eq %PID%\" 2>NUL | find \"%PID%\" >NUL\r\n\
           if errorlevel 1 goto :swap\r\n\
           ping -n 1 -w 350 127.0.0.1 >NUL\r\n\
         )\r\n\
         :swap\r\n\
         if exist \"%BACKUP%\" del /F /Q \"%BACKUP%\" >NUL 2>&1\r\n\
         move /Y \"%TARGET%\" \"%BACKUP%\" >NUL 2>&1\r\n\
         move /Y \"%STAGED%\" \"%TARGET%\" >NUL 2>&1\r\n\
         if errorlevel 1 (\r\n\
           if exist \"%BACKUP%\" move /Y \"%BACKUP%\" \"%TARGET%\" >NUL 2>&1\r\n\
           exit /b 1\r\n\
         )\r\n"
    );

    if let Some(ref ytdlp_staged) = staged.staged_ytdlp_path {
        let yt_src = sanitize_cmd_path(ytdlp_staged)?;
        let yt_dst = sanitize_cmd_path(&install_dir.join("yt-dlp.exe"))?;
        script.push_str(&format!(
            "if exist \"{yt_src}\" move /Y \"{yt_src}\" \"{yt_dst}\" >NUL 2>&1\r\n"
        ));
    }

    script.push_str(&format!(
        "start \"\" \"%TARGET%\"\r\n\
         ping -n 2 -w 500 127.0.0.1 >NUL\r\n\
         if exist \"%BACKUP%\" del /F /Q \"%BACKUP%\" >NUL 2>&1\r\n\
         rmdir /S /Q \"{staging_dir}\" >NUL 2>&1\r\n"
    ));

    let script_path = staged.staging_dir.join("apply_update.cmd");
    fs::write(&script_path, script.as_bytes())
        .map_err(|e| ScError::Io(format!("failed to write update swap helper: {e}")))?;

    std::process::Command::new("cmd.exe")
        .args(["/C", &script_path.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| ScError::Io(format!("failed to spawn update swap helper: {e}")))?;

    Ok(())
}

/// Non-Windows stub returning an explicit message.
///
/// # Errors
///
/// Always returns [`ScError::InvalidInput`] on non-Windows platforms.
#[cfg(not(target_os = "windows"))]
pub fn launch_staged_update_and_relaunch(_staged: &StagedUpdate) -> Result<(), ScError> {
    Err(ScError::InvalidInput(
        "1-click self-update is currently supported on Windows only; use Open to download manually.".to_string(),
    ))
}

impl SoundCloudClient {
    /// Checks GitHub Releases for a newer stable version directly, then via the active proxy.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, HTTP, size-limit, or JSON validation failures.
    pub async fn check_for_update(&self) -> Result<Option<UpdateInfo>, ScError> {
        tracing::info!(current = CURRENT_VERSION, "checking github releases for updates");
        let (proxy_enabled, _) = self.proxy_config_sync();
        direct_first("update check", proxy_enabled, |use_proxy| async move {
            let client = if use_proxy {
                self.http_client().await
            } else {
                reqwest::Client::builder()
                    .no_proxy()
                    .https_only(true)
                    .build()
                    .map_err(|e| request_error("GitHub API", e))?
            };
            Self::check_release(&client).await
        })
        .await
    }

    async fn check_release(client: &reqwest::Client) -> Result<Option<UpdateInfo>, ScError> {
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
            .map_err(|e| request_error("GitHub API", e))?;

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
            .map_err(|error| match error {
                ScError::Network(_) => ScError::Network("GitHub release body read failed".into()),
                other => other,
            })?;
        match parse_latest_release(&body, CURRENT_VERSION) {
            Ok(Some(info)) => {
                tracing::info!(
                    status = status.as_u16(),
                    current = CURRENT_VERSION,
                    latest = %info.version,
                    one_click = info.supports_one_click_update(),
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

    /// Downloads, SHA-256-verifies, and stages a release update into a temporary folder under
    /// `%LOCALAPPDATA%\io.github.reinqq.soundcloud\update-staging\`.
    ///
    /// Strictly aborts if `SHA256SUMS.txt` is missing, if any URL redirects outside official
    /// GitHub hosts, or if the computed SHA-256 hash does not match the manifest.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on missing checksums, host policy violation, network error, or hash mismatch.
    pub async fn download_and_verify_update(
        &self,
        info: &UpdateInfo,
    ) -> Result<StagedUpdate, ScError> {
        let checksums_asset = info.checksums_asset.as_ref().ok_or_else(|| {
            ScError::InvalidInput(
                "Release is missing SHA256SUMS.txt; refusing unverified update (use Open to download manually).".to_string(),
            )
        })?;
        let target_asset = info.exe_asset.as_ref().ok_or_else(|| {
            ScError::InvalidInput(
                "Release does not include soundcloud-desktop.exe asset; use Open to download manually.".to_string(),
            )
        })?;

        if !is_allowed_update_asset_url(&checksums_asset.download_url)
            || !is_allowed_update_asset_url(&target_asset.download_url)
        {
            return Err(ScError::InvalidInput(
                "Update download URL outside official GitHub Releases repository.".to_string(),
            ));
        }

        let client = self.http_client().await;
        tracing::info!(version = %info.version, asset = %checksums_asset.name, "downloading release SHA256SUMS");
        let sums_resp = client
            .get(&checksums_asset.download_url)
            .header(
                reqwest::header::USER_AGENT,
                format!("SoundCloud-Desktop/{CURRENT_VERSION}"),
            )
            .timeout(UPDATE_CHECK_TIMEOUT)
            .send()
            .await
            .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?;

        if !is_allowed_update_cdn_url(sums_resp.url().as_str()) {
            return Err(ScError::InvalidInput(
                "Checksum download redirected to an untrusted host.".to_string(),
            ));
        }
        if !sums_resp.status().is_success() {
            return Err(ScError::Http {
                status: sums_resp.status().as_u16(),
                message: "failed to download SHA256SUMS.txt".to_string(),
            });
        }
        let sums_bytes = read_response_bytes_bounded(sums_resp, MAX_CHECKSUMS_BYTES).await?;
        let sums_text = String::from_utf8_lossy(&sums_bytes);
        let expected_hash =
            parse_release_sha256_for_file(&sums_text, &target_asset.name).ok_or_else(|| {
                ScError::InvalidInput(format!(
                    "SHA256SUMS.txt is missing an entry for {}; refusing unverified update.",
                    target_asset.name
                ))
            })?;

        tracing::info!(version = %info.version, asset = %target_asset.name, "downloading release binary");
        let bin_resp = client
            .get(&target_asset.download_url)
            .header(
                reqwest::header::USER_AGENT,
                format!("SoundCloud-Desktop/{CURRENT_VERSION}"),
            )
            .timeout(UPDATE_DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?;

        if !is_allowed_update_cdn_url(bin_resp.url().as_str()) {
            return Err(ScError::InvalidInput(
                "Release binary download redirected to an untrusted host.".to_string(),
            ));
        }
        if !bin_resp.status().is_success() {
            return Err(ScError::Http {
                status: bin_resp.status().as_u16(),
                message: "failed to download release binary".to_string(),
            });
        }

        let staging_root = default_local_data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("update-staging");
        let staging_dir = staging_root.join(format!("v{}_{}", info.version, std::process::id()));
        fs::create_dir_all(&staging_dir)
            .map_err(|e| ScError::Io(format!("failed to create update staging folder: {e}")))?;
        let staged_exe_path = staging_dir.join("soundcloud-desktop.exe");

        let mut file = fs::File::create(&staged_exe_path)
            .map_err(|e| ScError::Io(format!("failed to create staged update binary: {e}")))?;
        let mut hasher = Sha256::new();
        let mut total_bytes: usize = 0;
        let mut magic = [0u8; 2];
        let mut magic_filled = 0usize;

        let mut stream = bin_resp.bytes_stream();
        while let Some(chunk) = stream
            .try_next()
            .await
            .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?
        {
            total_bytes = total_bytes.saturating_add(chunk.len());
            if total_bytes > MAX_UPDATE_ASSET_BYTES {
                drop(file);
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(ScError::InvalidInput(
                    "Release binary exceeded 128 MiB safety limit.".to_string(),
                ));
            }
            if magic_filled < 2 {
                let take = (2 - magic_filled).min(chunk.len());
                magic[magic_filled..magic_filled + take].copy_from_slice(&chunk[..take]);
                magic_filled += take;
            }
            hasher.update(&chunk);
            if let Err(e) = file.write_all(&chunk) {
                drop(file);
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(ScError::Io(format!("failed writing staged update: {e}")));
            }
        }
        if let Err(e) = file.sync_all() {
            drop(file);
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(ScError::Io(format!("failed syncing staged update: {e}")));
        }
        drop(file);

        let actual_hash = format!("{:x}", hasher.finalize());
        if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(ScError::InvalidInput(
                "SHA-256 checksum mismatch; aborted update to protect your installation.".to_string(),
            ));
        }
        if magic != *b"MZ" {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(ScError::InvalidInput(
                "Downloaded file is not a valid Windows PE executable; aborted update.".to_string(),
            ));
        }

        tracing::info!(
            version = %info.version,
            bytes = total_bytes,
            sha256 = %actual_hash,
            "verified update binary SHA-256"
        );

        Ok(StagedUpdate {
            version: info.version.clone(),
            staged_exe_path,
            staged_ytdlp_path: None,
            staging_dir,
            sha256_hex: actual_hash,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_033_matches_workflow_assets_and_manifest() -> Result<(), ScError> {
        let archive = "soundcloud-desktop-v0.3.3-windows-x64.zip";
        let names = [
            "soundcloud-desktop.exe",
            archive,
            "other-windows.zip",
            "SHA256SUMS.txt",
        ];
        let assets = names.map(|name| {
            serde_json::json!({
                "name": name, "size": 42,
                "browser_download_url": format!("{ALLOWED_ASSET_PREFIX}v0.3.3/{name}")
            })
        });
        let release = serde_json::json!({
            "tag_name": "v0.3.3", "html_url": format!("{ALLOWED_RELEASE_PREFIX}releases/tag/v0.3.3"),
            "assets": assets
        });
        let info = parse_latest_release(release.to_string().as_bytes(), "0.3.2")?
            .ok_or_else(|| ScError::Parse("expected patch upgrade".into()))?;
        assert!(info.supports_one_click_update());
        assert_eq!(info.zip_asset.as_ref().map(|a| a.name.as_str()), Some(archive));
        let hash = format!("{:x}", Sha256::digest(b"zip"));
        let sums = format!("{}  soundcloud-desktop.exe\n{hash}  {archive}\n", "a".repeat(64));
        assert_eq!(parse_release_sha256_for_file(&sums, archive), Some(hash));
        assert!(!is_newer_version("v0.3.3", "0.3.3"));
        Ok(())
    }

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("v0.3.1", "0.3.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.3.0", "0.3.0"));
        assert!(!is_newer_version("v0.2.9", "0.3.0"));
        assert!(!is_newer_version("v0.4.0-rc.1", "0.3.0"));
    }

    #[test]
    fn parse_latest_release_validates_repo_url_assets_and_draft_flags() {
        let newer = br#"{
            "tag_name":"v0.4.0",
            "html_url":"https://github.com/ReinQQ/soundcloud-desktop/releases/tag/v0.4.0",
            "draft":false,
            "prerelease":false,
            "body":"Bug fixes",
            "assets":[
                {"name":"soundcloud-desktop.exe","browser_download_url":"https://github.com/ReinQQ/soundcloud-desktop/releases/download/v0.4.0/soundcloud-desktop.exe","size":12345},
                {"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/ReinQQ/soundcloud-desktop/releases/download/v0.4.0/SHA256SUMS.txt","size":256},
                {"name":"evil.exe","browser_download_url":"https://evil.example/soundcloud-desktop.exe","size":999}
            ]
        }"#;
        let parsed = parse_latest_release(newer, "0.3.0");
        assert!(matches!(parsed, Ok(Some(ref u)) if u.version == "0.4.0" && u.supports_one_click_update()));

        let evil = br#"{"tag_name":"v0.9.0","html_url":"https://evil.example/payload.exe","draft":false,"prerelease":false}"#;
        assert!(parse_latest_release(evil, "0.3.0").is_err());

        let draft = br#"{"tag_name":"v0.9.0","html_url":"https://github.com/ReinQQ/soundcloud-desktop/releases/tag/v0.9.0","draft":true}"#;
        assert!(matches!(parse_latest_release(draft, "0.3.0"), Ok(None)));
    }

    #[test]
    fn updater_sha256_parsing_verification_and_host_allowlist() {
        let payload = b"MZ-verified-release-binary";
        let digest = format!("{:x}", Sha256::digest(payload));
        let manifest = format!(
            "\u{feff}0000000000000000000000000000000000000000000000000000000000000000  other.zip\n\
             {digest}  *soundcloud-desktop.exe\n"
        );
        let parsed = parse_release_sha256_for_file(&manifest, "soundcloud-desktop.exe");
        assert_eq!(parsed.as_deref(), Some(digest.as_str()));
        assert!(verify_update_sha256(payload, &digest));
        assert!(!verify_update_sha256(b"tampered", &digest));
        assert!(!verify_update_sha256(payload, "not-a-hash"));

        assert!(is_allowed_update_asset_url(
            "https://github.com/ReinQQ/soundcloud-desktop/releases/download/v0.4.0/soundcloud-desktop.exe"
        ));
        assert!(!is_allowed_update_asset_url(
            "http://github.com/ReinQQ/soundcloud-desktop/releases/download/v0.4.0/soundcloud-desktop.exe"
        ));
        assert!(!is_allowed_update_asset_url(
            "https://github.com/OtherUser/soundcloud-desktop/releases/download/v0.4.0/soundcloud-desktop.exe"
        ));
        assert!(is_allowed_update_cdn_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/file"
        ));
        assert!(is_allowed_update_cdn_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset-123/file"
        ));
        assert!(!is_allowed_update_cdn_url("https://evil.example/file.exe"));
        assert!(!is_allowed_update_cdn_url("http://objects.githubusercontent.com/file"));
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
