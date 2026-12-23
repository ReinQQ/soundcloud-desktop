//! Opt-in, zero-shell `yt-dlp` audio-only fallback resolver for confirmed `WidevineDrm` tracks.
//!
//! Strictly refuses to run for `RegionBlocked`, `GoPlusPreviewOnly`, or `Unavailable` tracks,
//! never loads Widevine CDM or decrypts DRM, never invokes a shell, and passes proxy credentials
//! strictly via child-process environment variables so secrets never appear in process arguments
//! or logs.

use crate::error::{ScError, StreamUnavailableReason};
use crate::github::{direct_first, request_error};
use crate::settings::{default_local_data_dir, redact_credentials_in_text};
use crate::soundcloud::{configure_http_proxy, CHROME_USER_AGENT};
use futures::StreamExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::RwLock;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Maximum bytes read from `yt-dlp` stdout (8 MiB hard backstop; compact `--print` JSON is ~8 KiB).
pub const MAX_YTDLP_STDOUT_BYTES: usize = 8 * 1024 * 1024;
/// Compact single-line JSON `--print` template emitting only the fields needed for matching and playback.
pub const YTDLP_PRINT_JSON_TEMPLATE: &str = r#"{"id":%(id)j,"title":%(title)j,"uploader":%(uploader)j,"channel":%(channel)j,"duration":%(duration)j,"is_live":%(is_live)j,"live_status":%(live_status)j,"url":%(url)j,"ext":%(ext)j,"acodec":%(acodec)j,"http_headers":%(http_headers)j}"#;
/// Maximum bytes buffered from `yt-dlp -o -` fallback audio stdout (32 MiB).
pub const MAX_YTDLP_AUDIO_BYTES: usize = 32 * 1024 * 1024;
/// Maximum wall-clock duration allowed to download a matched video ID via `yt-dlp -o -`.
pub const YTDLP_DOWNLOAD_AUDIO_TIMEOUT: Duration = Duration::from_secs(25);
/// Maximum bytes read from `yt-dlp` stderr for error classification (32 KiB).
pub const MAX_YTDLP_STDERR_BYTES: usize = 32 * 1024;
/// Maximum size accepted for `SHA2-256SUMS` from official GitHub releases (256 KiB).
pub const MAX_YTDLP_SUMS_BYTES: usize = 256 * 1024;
/// Maximum size accepted for `yt-dlp.exe` download (48 MiB).
pub const MAX_YTDLP_EXE_BYTES: usize = 48 * 1024 * 1024;
/// Connect timeout for `yt-dlp.exe` download requests.
const YTDLP_DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Per-chunk read timeout for `yt-dlp.exe` downloads so stalled proxies fail fast.
const YTDLP_DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Overall hard deadline for `download_or_update_ytdlp` (`SHA2-256SUMS` + binary + verify + install).
pub const YTDLP_DOWNLOAD_DEADLINE: Duration = Duration::from_secs(300);
/// Official GitHub releases base URL for `yt-dlp`.
pub const YTDLP_RELEASE_BASE_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// Maximum directory entries inspected during the WinGet packages shallow scan.
const MAX_WINGET_PACKAGE_SCAN: usize = 16;
/// Maximum redirect hops followed during `yt-dlp` download.
const MAX_YTDLP_DOWNLOAD_REDIRECTS: usize = 8;
/// Maximum wall-clock duration allowed for a single `yt-dlp` lookup.
pub const YTDLP_TIMEOUT: Duration = Duration::from_secs(20);
/// Positive fallback cache TTL (15 minutes).
pub const YTDLP_POSITIVE_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// Negative fallback miss cache TTL (60 seconds).
pub const YTDLP_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
/// Format selector preferring `symphonia`-compatible `m4a`/`aac`/`mp3` streams without `ffmpeg`.
pub const YTDLP_FORMAT_SELECTOR: &str =
    "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio[ext=mp3]";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const VARIANT_KEYWORDS: &[&str] = &[
    "remix",
    "slowed",
    "sped up",
    "speed up",
    "nightcore",
    "live",
    "cover",
    "karaoke",
    "instrumental",
    "clean",
    "8d",
];

/// Discovery source of a local `yt-dlp` executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YtdlpSource {
    /// Bundled alongside the app executable (e.g. GitHub Release zip).
    Bundled,
    /// Downloaded/updated into `%LOCALAPPDATA%\io.github.reinqq.soundcloud\bin`.
    AppData,
    /// Found via process `PATH`.
    Path,
    /// Found in WinGet Links or Packages directories.
    WinGet,
    /// Found in Scoop shims.
    Scoop,
    /// Found in Chocolatey bin.
    Chocolatey,
}

impl YtdlpSource {
    /// Returns a concise human-readable label for Settings UI display.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bundled => "Bundled",
            Self::AppData => "AppData",
            Self::Path => "PATH",
            Self::WinGet => "WinGet",
            Self::Scoop => "Scoop",
            Self::Chocolatey => "Chocolatey",
        }
    }
}

/// Probe result describing whether a local `yt-dlp` executable is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtdlpStatus {
    /// Whether `yt-dlp` was found and responded to `--version`.
    pub available: bool,
    /// Full resolved path to the executable when available.
    pub path: Option<PathBuf>,
    /// Reported version string (e.g. `"2026.10.22"`).
    pub version: Option<String>,
    /// Where the executable was discovered.
    pub source: Option<YtdlpSource>,
}

/// Direct audio stream returned by [`YtdlpResolver`] compatible with `symphonia`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtdlpResolvedAudio {
    /// Matched platform video ID (`[A-Za-z0-9_-]{6,20}`) for fallback `yt-dlp -o -` streaming.
    pub video_id: String,
    /// Direct HTTPS media URL (never log — contains expiring query tokens).
    pub url: String,
    /// Container/codec extension hint (`"m4a"`, `"mp4"`, `"aac"`, or `"mp3"`).
    pub ext: String,
    /// Sanitized request headers (`User-Agent`, `Referer`, `Origin`, etc.) to preserve for CDN fetches.
    pub http_headers: Vec<(String, String)>,
    /// Matched candidate title.
    pub matched_title: String,
    /// Matched candidate duration in milliseconds.
    pub matched_duration_ms: u64,
}

/// Parsed search candidate entry extracted from `yt-dlp --dump-single-json`.
#[derive(Debug, Clone, PartialEq)]
pub struct YtdlpCandidate {
    /// Platform video/track ID.
    pub id: String,
    /// Candidate title.
    pub title: String,
    /// Uploader/channel name.
    pub uploader: String,
    /// Duration in seconds (`0.0` if missing).
    pub duration_secs: f64,
    /// Whether the candidate is a live broadcast.
    pub is_live: bool,
    /// Direct HTTPS stream URL.
    pub url: String,
    /// File extension (`m4a`, `mp3`, `webm`, etc.).
    pub ext: String,
    /// Audio codec string (`mp4a.40.2`, `mp3`, `opus`, etc.).
    pub acodec: String,
    /// HTTP headers reported by `yt-dlp`.
    pub http_headers: Vec<(String, String)>,
}

/// Strictly returns `true` only when fallback is enabled AND the failure is `WidevineDrm`.
#[must_use]
pub const fn should_attempt_ytdlp_fallback(
    category: StreamUnavailableReason,
    enabled: bool,
) -> bool {
    enabled && matches!(category, StreamUnavailableReason::WidevineDrm)
}

/// Builds a sanitized, length-capped `ytsearch3:<artist> - <title>` query safe for `.arg(...)`.
#[must_use]
pub fn sanitize_search_query(artist: &str, title: &str) -> String {
    let clean = |raw: &str| -> String {
        raw.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let a = clean(artist);
    let t = clean(title);
    let combined = match (a.is_empty(), t.is_empty()) {
        (true, true) => String::new(),
        (true, false) => t,
        (false, true) => a,
        (false, false) => format!("{a} - {t}"),
    };
    let trimmed = combined.trim_start_matches('-').trim();
    let capped: String = trimmed.chars().take(160).collect();
    if capped.is_empty() {
        String::new()
    } else {
        format!("ytsearch3:{capped}")
    }
}

/// Returns `true` when `(ext, acodec)` can be decoded directly by `sc-audio`'s `symphonia` build
/// (`mp3`, `aac`, `isomp4` — rejecting `opus`, `vorbis`, `webm`, and video-only streams).
#[must_use]
pub fn is_supported_symphonia_audio(ext: &str, acodec: &str) -> bool {
    let ext_l = ext.trim().to_ascii_lowercase();
    let codec_l = acodec.trim().to_ascii_lowercase();
    if codec_l == "none"
        || codec_l.starts_with("opus")
        || codec_l.starts_with("vorbis")
        || ext_l == "webm"
        || ext_l == "opus"
        || ext_l == "ogg"
    {
        return false;
    }
    matches!(ext_l.as_str(), "m4a" | "mp4" | "aac" | "mp3")
        || codec_l.starts_with("mp4a")
        || codec_l.starts_with("mp3")
}

fn normalized_tokens(raw: &str) -> HashSet<String> {
    raw.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| tok.chars().count() >= 2)
        .map(str::to_owned)
        .collect()
}

fn contains_phrase(haystack_lower: &str, phrase: &str) -> bool {
    if phrase.contains(' ') {
        return haystack_lower.contains(phrase);
    }
    haystack_lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| tok == phrase)
}

/// Scores candidates against the SoundCloud track metadata and duration, rejecting live streams,
/// unsupported codecs, missing URLs, and mismatches exceeding `±10s`.
#[must_use]
pub fn select_best_candidate(
    candidates: &[YtdlpCandidate],
    sc_artist: &str,
    sc_title: &str,
    sc_duration_ms: Option<u64>,
) -> Option<YtdlpCandidate> {
    let sc_dur_secs = sc_duration_ms
        .filter(|&ms| ms > 0)
        .map(|ms| ms as f64 / 1000.0);
    let sc_title_lower = sc_title.to_lowercase();
    let sc_query_tokens = normalized_tokens(&format!("{sc_artist} {sc_title}"));

    let mut best: Option<(f64, &YtdlpCandidate)> = None;

    for cand in candidates {
        if cand.is_live {
            continue;
        }
        if !cand.url.starts_with("https://") || !is_supported_symphonia_audio(&cand.ext, &cand.acodec)
        {
            continue;
        }

        let mut score = 0.0_f64;
        if let Some(target_secs) = sc_dur_secs {
            if !cand.duration_secs.is_finite() || cand.duration_secs <= 0.0 {
                continue;
            }
            let diff = (cand.duration_secs - target_secs).abs();
            if diff > 10.0 {
                continue;
            }
            if diff <= 5.0 {
                score += 40.0 - diff * 3.0;
            } else {
                score += 20.0 - (diff - 5.0) * 3.0;
            }
        } else if !cand.duration_secs.is_finite() || cand.duration_secs <= 0.0 {
            continue;
        }

        let cand_text_lower = format!("{} {}", cand.title, cand.uploader).to_lowercase();
        let cand_title_lower = cand.title.to_lowercase();
        let cand_tokens = normalized_tokens(&cand_text_lower);
        if !sc_query_tokens.is_empty() {
            let overlap = sc_query_tokens.intersection(&cand_tokens).count() as f64;
            let ratio = overlap / sc_query_tokens.len() as f64;
            score += ratio * 45.0;
        }

        for kw in VARIANT_KEYWORDS {
            let in_sc = contains_phrase(&sc_title_lower, kw);
            let in_cand = contains_phrase(&cand_title_lower, kw);
            if in_cand && !in_sc {
                score -= 35.0;
            } else if in_cand && in_sc {
                score += 12.0;
            }
        }

        if cand_title_lower.contains("official audio") {
            score += 6.0;
        }

        if score < 10.0 {
            continue;
        }
        match best {
            Some((best_score, _)) if score <= best_score => {}
            _ => best = Some((score, cand)),
        }
    }

    best.map(|(_, c)| c.clone())
}

/// Reads up to `max_bytes` from `reader`, returning [`ScError::Io`] if exceeded.
///
/// # Errors
///
/// Returns [`ScError::Io`] on stream read error or when output exceeds `max_bytes`.
pub async fn read_bounded_stdout<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> Result<Vec<u8>, ScError> {
    let mut out = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut buf = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| ScError::Io(format!("yt-dlp stdout read failed: {e}")))?;
        if n == 0 {
            return Ok(out);
        }
        let next_len = out
            .len()
            .checked_add(n)
            .ok_or_else(|| ScError::Io("yt-dlp stdout overflow".to_string()))?;
        if next_len > max_bytes {
            return Err(ScError::Io(format!(
                "yt-dlp stdout exceeded limit ({max_bytes} bytes)"
            )));
        }
        out.extend_from_slice(&buf[..n]);
    }
}

fn sanitize_http_headers(map: Option<&serde_json::Map<String, Value>>) -> Vec<(String, String)> {
    let Some(map) = map else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (k, v) in map {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "range" | "content-length" | "connection" | "transfer-encoding"
        ) {
            continue;
        }
        if let Some(s) = v.as_str()
            && !s.chars().any(char::is_control)
            && s.len() <= 2048
        {
            out.push((k.clone(), s.to_string()));
        }
    }
    out
}

fn parse_candidates_json(json: &Value) -> Vec<YtdlpCandidate> {
    let entries: Vec<&Value> = if let Some(arr) = json.get("entries").and_then(Value::as_array) {
        arr.iter().collect()
    } else {
        vec![json]
    };

    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let title = entry
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let uploader = entry
            .get("uploader")
            .or_else(|| entry.get("channel"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let duration_secs = entry
            .get("duration")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let is_live = entry
            .get("is_live")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || matches!(
                entry.get("live_status").and_then(Value::as_str),
                Some("is_live" | "is_upcoming")
            );

        let top_headers = entry.get("http_headers").and_then(Value::as_object);
        let url_ext_acodec_hdrs = entry
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with("https://"))
            .map(|u| {
                (
                    u.to_string(),
                    entry
                        .get("ext")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    entry
                        .get("acodec")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    sanitize_http_headers(top_headers),
                )
            })
            .or_else(|| {
                let req_fmts = entry.get("requested_formats")?.as_array()?;
                req_fmts.iter().find_map(|f| {
                    let u = f.get("url")?.as_str()?;
                    let ext = f.get("ext").and_then(Value::as_str).unwrap_or("");
                    let acodec = f.get("acodec").and_then(Value::as_str).unwrap_or("");
                    if u.starts_with("https://") && is_supported_symphonia_audio(ext, acodec) {
                        let hdrs = f
                            .get("http_headers")
                            .and_then(Value::as_object)
                            .or(top_headers);
                        Some((
                            u.to_string(),
                            ext.to_string(),
                            acodec.to_string(),
                            sanitize_http_headers(hdrs),
                        ))
                    } else {
                        None
                    }
                })
            });

        let Some((url, ext, acodec, http_headers)) = url_ext_acodec_hdrs else {
            continue;
        };

        out.push(YtdlpCandidate {
            id,
            title,
            uploader,
            duration_secs,
            is_live,
            url,
            ext,
            acodec,
            http_headers,
        });
    }
    out
}

/// Parses candidates from either compact `--print` newline-delimited JSON objects or a single
/// `--dump-single-json` document.
///
/// # Errors
///
/// Returns [`ScError::Io`] if no valid JSON document could be parsed from `bytes`.
pub fn parse_candidates_output(bytes: &[u8]) -> Result<Vec<YtdlpCandidate>, ScError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ScError::Io("yt-dlp stdout was not valid utf-8".to_string()))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let mut ndjson_candidates = Vec::new();
    let mut parsed_any_line = false;
    for line in trimmed.lines() {
        let l = line.trim();
        if !l.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(l) {
            parsed_any_line = true;
            ndjson_candidates.extend(parse_candidates_json(&val));
        }
    }
    if parsed_any_line {
        return Ok(ndjson_candidates);
    }

    let json: Value = serde_json::from_slice(bytes).map_err(|e| {
        ScError::Io(redact_credentials_in_text(&format!(
            "invalid yt-dlp json: {e}"
        )))
    })?;
    Ok(parse_candidates_json(&json))
}

fn candidate_binary_sources_from_env(
    exe_dir: Option<&Path>,
    local_data_dir: Option<&Path>,
    path_var: Option<&OsStr>,
    local_app_data: Option<&Path>,
    user_profile: Option<&Path>,
    is_windows: bool,
) -> Vec<(PathBuf, YtdlpSource)> {
    let mut out = Vec::new();
    let bin_name = if is_windows { "yt-dlp.exe" } else { "yt-dlp" };

    // An explicit in-app update must supersede the copy bundled in a portable ZIP.
    if let Some(data_dir) = local_data_dir {
        out.push((data_dir.join("bin").join(bin_name), YtdlpSource::AppData));
    }
    if let Some(dir) = exe_dir {
        out.push((dir.join(bin_name), YtdlpSource::Bundled));
    }
    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            out.push((dir.join(bin_name), YtdlpSource::Path));
            if is_windows {
                out.push((dir.join("yt-dlp"), YtdlpSource::Path));
            }
        }
    }
    if is_windows {
        if let Some(lad) = local_app_data {
            out.push((
                lad.join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join(bin_name),
                YtdlpSource::WinGet,
            ));
            let pkgs_dir = lad.join("Microsoft").join("WinGet").join("Packages");
            if let Ok(entries) = std::fs::read_dir(&pkgs_dir) {
                let mut matched = 0usize;
                for entry in entries.take(256).flatten() {
                    let name = entry.file_name();
                    let name_s = name.to_string_lossy().to_ascii_lowercase();
                    if name_s.starts_with("yt-dlp.yt-dlp") {
                        out.push((entry.path().join(bin_name), YtdlpSource::WinGet));
                        matched += 1;
                        if matched >= MAX_WINGET_PACKAGE_SCAN {
                            break;
                        }
                    }
                }
            }
        }
        if let Some(home) = user_profile {
            out.push((
                home.join("scoop").join("shims").join(bin_name),
                YtdlpSource::Scoop,
            ));
        }
        out.push((
            PathBuf::from(r"C:\ProgramData\chocolatey\bin").join(bin_name),
            YtdlpSource::Chocolatey,
        ));
    }
    out
}

fn candidate_binary_sources() -> Vec<(PathBuf, YtdlpSource)> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let local_data_dir = default_local_data_dir();
    let path_var = std::env::var_os("PATH");
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let user_profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    candidate_binary_sources_from_env(
        exe_dir.as_deref(),
        local_data_dir.as_deref(),
        path_var.as_deref(),
        local_app_data.as_deref(),
        user_profile.as_deref(),
        cfg!(target_os = "windows"),
    )
}

fn find_ytdlp_binary() -> Option<PathBuf> {
    candidate_binary_sources()
        .into_iter()
        .find(|(p, _)| p.is_file())
        .map(|(p, _)| p)
}

fn run_version_check(path: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if ver.is_empty() || ver.len() > 64 {
        None
    } else {
        Some(ver)
    }
}

/// Synchronously probes for a local `yt-dlp` binary across AppData, bundled, `PATH`, WinGet,
/// Scoop, and Chocolatey locations.
#[must_use]
pub fn probe_ytdlp() -> YtdlpStatus {
    let mut seen = HashSet::new();
    for (path, source) in candidate_binary_sources() {
        if !seen.insert(path.clone()) || !path.is_file() {
            continue;
        }
        if let Some(version) = run_version_check(&path) {
            return YtdlpStatus {
                available: true,
                path: Some(path),
                version: Some(version),
                source: Some(source),
            };
        }
    }
    YtdlpStatus {
        available: false,
        path: None,
        version: None,
        source: None,
    }
}

/// Validates that a `yt-dlp` download or redirect URL is HTTPS, has no embedded credentials,
/// and targets only official GitHub release hosts.
#[must_use]
pub fn is_allowed_ytdlp_download_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

/// Extracts the expected 64-character SHA-256 hex digest for `filename` from a `SHA2-256SUMS` file.
#[must_use]
pub fn parse_sha256sums_for_file(sums: &str, filename: &str) -> Option<String> {
    let target_lower = filename.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return None;
    }
    for line in sums.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*');
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let base = rest
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(rest)
            .to_ascii_lowercase();
        if base == target_lower {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Returns `true` iff the SHA-256 digest of `bytes` equals `expected_hex` (case-insensitive, 64 hex chars).
#[must_use]
pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> bool {
    let exp = expected_hex.trim();
    if exp.len() != 64 || !exp.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let digest = Sha256::digest(bytes);
    let mut actual = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut actual, "{byte:02x}");
    }
    actual.eq_ignore_ascii_case(exp)
}

async fn download_bytes_bounded(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, ScError> {
    if !is_allowed_ytdlp_download_url(url) {
        return Err(ScError::InvalidInput(format!(
            "blocked disallowed {label} url"
        )));
    }
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| request_error(label, e))?;
    if !resp.status().is_success() {
        return Err(ScError::Http {
            status: resp.status().as_u16(),
            message: format!("{label} download failed"),
        });
    }
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(ScError::Io(format!(
            "{label} exceeds size limit ({max_bytes} bytes)"
        )));
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| request_error(label, e))?;
        let next_len = out
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| ScError::Io(format!("{label} size overflow")))?;
        if next_len > max_bytes {
            return Err(ScError::Io(format!(
                "{label} exceeds size limit ({max_bytes} bytes)"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn fetch_verified_binary(use_proxy: bool, proxy_url: &str) -> Result<Vec<u8>, ScError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_YTDLP_DOWNLOAD_REDIRECTS {
            return attempt.error("too many redirects");
        }
        if !is_allowed_ytdlp_download_url(attempt.url().as_str()) {
            return attempt.error("redirect to disallowed host blocked");
        }
        attempt.follow()
    });
    let builder = reqwest::Client::builder()
        .user_agent(CHROME_USER_AGENT)
        .https_only(true)
        .redirect(policy)
        .connect_timeout(YTDLP_DOWNLOAD_CONNECT_TIMEOUT)
        .read_timeout(YTDLP_DOWNLOAD_READ_TIMEOUT)
        .timeout(YTDLP_DOWNLOAD_DEADLINE);
    let builder = if use_proxy {
        configure_http_proxy(builder, true, proxy_url)
            .map_err(|_| ScError::InvalidInput("check the active proxy settings".to_string()))?
    } else {
        builder.no_proxy()
    };
    let client = builder.build().map_err(|e| request_error("yt-dlp", e))?;

    let sums_url = format!("{YTDLP_RELEASE_BASE_URL}/SHA2-256SUMS");
    let exe_url = format!("{YTDLP_RELEASE_BASE_URL}/yt-dlp.exe");

    let sums_bytes =
        download_bytes_bounded(&client, &sums_url, MAX_YTDLP_SUMS_BYTES, "SHA2-256SUMS").await?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| ScError::Parse("SHA2-256SUMS is not valid UTF-8".to_string()))?;
    let expected_hash = parse_sha256sums_for_file(&sums_text, "yt-dlp.exe")
        .ok_or_else(|| ScError::Parse("yt-dlp.exe entry missing from SHA2-256SUMS".to_string()))?;

    let exe_bytes = download_bytes_bounded(&client, &exe_url, MAX_YTDLP_EXE_BYTES, "yt-dlp.exe").await?;
    if !verify_sha256_hex(&exe_bytes, &expected_hash) {
        return Err(ScError::Io(
            "yt-dlp.exe SHA-256 verification failed; aborting install".to_string(),
        ));
    }
    Ok(exe_bytes)
}

/// Downloads or updates official `yt-dlp.exe` from GitHub Releases into
/// `%LOCALAPPDATA%\io.github.reinqq.soundcloud\bin\yt-dlp.exe` directly with optional proxy fallback,
/// enforcing HTTPS host allowlisting, bounded sizes, SHA-256 verification before write, and atomic
/// temp-file rename.
///
/// # Errors
///
/// Returns [`ScError`] on unsupported OS, proxy misconfiguration, redirect/host block, download
/// failure, SHA-256 mismatch, or atomic write error.
pub async fn download_or_update_ytdlp(
    proxy_enabled: bool,
    proxy_url: &str,
) -> Result<YtdlpStatus, ScError> {
    if !cfg!(target_os = "windows") {
        return Err(ScError::InvalidInput(
            "in-app yt-dlp download is currently supported on Windows only".to_string(),
        ));
    }
    let Some(local_data_dir) = default_local_data_dir() else {
        return Err(ScError::Io("LOCALAPPDATA directory unavailable".to_string()));
    };

    let bin_dir = local_data_dir.join("bin");
    let tmp_path = bin_dir.join("yt-dlp.exe.tmp");
    let final_path = bin_dir.join("yt-dlp.exe");

    let workflow = async {
        let exe_bytes = direct_first("yt-dlp", proxy_enabled, |use_proxy| {
            fetch_verified_binary(use_proxy, proxy_url)
        })
        .await?;

        tokio::fs::create_dir_all(&bin_dir)
            .await
            .map_err(|e| ScError::Io(format!("failed to create bin dir: {e}")))?;

        let write_res: Result<(), ScError> = async {
            let mut f = tokio::fs::File::create(&tmp_path)
                .await
                .map_err(|e| ScError::Io(format!("failed to create temp yt-dlp file: {e}")))?;
            f.write_all(&exe_bytes)
                .await
                .map_err(|e| ScError::Io(format!("failed to write temp yt-dlp file: {e}")))?;
            f.sync_all()
                .await
                .map_err(|e| ScError::Io(format!("failed to sync temp yt-dlp file: {e}")))?;
            Ok(())
        }
        .await;
        if let Err(err) = write_res {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(err);
        }

        let mut last_rename_err = None;
        for attempt in 0..3 {
            match tokio::fs::rename(&tmp_path, &final_path).await {
                Ok(()) => {
                    last_rename_err = None;
                    break;
                }
                Err(e) => {
                    last_rename_err = Some(e);
                    if attempt < 2 {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                }
            }
        }
        if let Some(e) = last_rename_err {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(ScError::Io(format!(
                "failed to replace yt-dlp.exe: {e}"
            )));
        }

        let installed = final_path.clone();
        let version = tokio::task::spawn_blocking(move || run_version_check(&installed))
            .await
            .map_err(|_| ScError::Io("yt-dlp re-probe failed".into()))?
            .ok_or_else(|| ScError::Io("downloaded yt-dlp.exe failed version check".into()))?;
        Ok(YtdlpStatus {
            available: true,
            path: Some(final_path),
            version: Some(version),
            source: Some(YtdlpSource::AppData),
        })
    };

    match tokio::time::timeout(YTDLP_DOWNLOAD_DEADLINE, workflow).await {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(e)) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            Err(e)
        }
        Err(_) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            Err(ScError::Network(format!(
                "yt-dlp download timed out after {}s",
                YTDLP_DOWNLOAD_DEADLINE.as_secs()
            )))
        }
    }
}

/// Returns `true` when `yt-dlp` stderr indicates YouTube's bot-check / sign-in gate.
#[must_use]
pub fn is_ytdlp_bot_check_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("sign in to confirm")
        || lower.contains("not a bot")
        || lower.contains("confirm you're not a bot")
        || lower.contains("confirm you’re not a bot")
}

async fn read_stderr_lossy_capped<R: AsyncRead + Unpin>(mut reader: R, max_bytes: usize) -> String {
    let mut out = Vec::with_capacity(max_bytes.min(4096));
    let mut buf = [0u8; 2048];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() < max_bytes {
                    let take = n.min(max_bytes - out.len());
                    out.extend_from_slice(&buf[..take]);
                }
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

type CacheKey = (u64, u64);

fn proxy_session_fingerprint(proxy_enabled: bool, proxy_url: &str) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(if proxy_enabled { b"1:" } else { b"0:" });
    if proxy_enabled {
        hasher.update(proxy_url.trim().as_bytes());
    }
    let digest = hasher.finalize();
    u64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

/// Cached, cancellable, zero-shell `yt-dlp` audio-only fallback resolver.
#[derive(Default)]
pub struct YtdlpResolver {
    positive_cache: RwLock<HashMap<CacheKey, (YtdlpResolvedAudio, Instant)>>,
    negative_cache: RwLock<HashMap<CacheKey, (String, Instant)>>,
    direct_stalled_session: RwLock<Option<u64>>,
}

impl YtdlpResolver {
    /// Creates a new empty resolver cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when direct `googlevideo.com` HTTP fetches already stalled under the
    /// current `(proxy_enabled, proxy_url)` session so callers can jump straight to `yt-dlp -o -`.
    #[must_use]
    pub fn should_prefer_pipe(&self, proxy_enabled: bool, proxy_url: &str) -> bool {
        let fp = proxy_session_fingerprint(proxy_enabled, proxy_url);
        self.direct_stalled_session
            .read()
            .ok()
            .is_some_and(|g| *g == Some(fp))
    }

    /// Marks the active `(proxy_enabled, proxy_url)` session as stalling on direct CDN fetches
    /// so subsequent `ALT` tracks start immediately via `yt-dlp -o -`.
    pub fn mark_direct_stalled(&self, proxy_enabled: bool, proxy_url: &str) {
        let fp = proxy_session_fingerprint(proxy_enabled, proxy_url);
        if let Ok(mut g) = self.direct_stalled_session.write() {
            *g = Some(fp);
        }
    }

    /// Clears the direct-stall session marker (e.g. when proxy configuration changes).
    pub fn reset_direct_stall_cache(&self) {
        if let Ok(mut g) = self.direct_stalled_session.write() {
            *g = None;
        }
    }

    /// Clears all cached positive, negative, and direct-stall entries (called on hot proxy rebuild).
    pub fn clear_cache(&self) {
        if let Ok(mut pos) = self.positive_cache.write() {
            pos.clear();
        }
        if let Ok(mut neg) = self.negative_cache.write() {
            neg.clear();
        }
        self.reset_direct_stall_cache();
    }

    /// Resolves a matched `symphonia`-compatible audio stream for a confirmed `WidevineDrm` track.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] when `yt-dlp` is missing, times out, is cancelled, exceeds stdout bounds,
    /// or finds no matching candidate within duration tolerance.
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_for_track(
        &self,
        track_id: u64,
        cache_epoch: u64,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        proxy_enabled: bool,
        proxy_url: &str,
        cancel: &CancellationToken,
    ) -> Result<YtdlpResolvedAudio, ScError> {
        let key = (track_id, cache_epoch);
        if let Ok(guard) = self.positive_cache.read()
            && let Some((cached, ts)) = guard.get(&key)
            && ts.elapsed() < YTDLP_POSITIVE_CACHE_TTL
        {
            return Ok(cached.clone());
        }
        if let Ok(guard) = self.negative_cache.read()
            && let Some((reason, ts)) = guard.get(&key)
            && ts.elapsed() < YTDLP_NEGATIVE_CACHE_TTL
        {
            return Err(ScError::Io(reason.clone()));
        }

        let Some(exe_path) = find_ytdlp_binary() else {
            return Err(ScError::Io("yt-dlp executable not found".to_string()));
        };
        let query = sanitize_search_query(artist, title);
        if query.is_empty() {
            return Err(ScError::Io("empty metadata for yt-dlp fallback".to_string()));
        }

        let mut cmd = Command::new(&exe_path);
        cmd.args([
            "--no-playlist",
            "--no-warnings",
            "--no-progress",
            "--skip-download",
            "--ignore-errors",
            "-f",
            YTDLP_FORMAT_SELECTOR,
            "--print",
            YTDLP_PRINT_JSON_TEMPLATE,
            "--",
            &query,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        cmd.env_remove("NO_PROXY").env_remove("no_proxy");
        if proxy_enabled && !proxy_url.trim().is_empty() {
            let trimmed = proxy_url.trim();
            cmd.env("HTTP_PROXY", trimmed)
                .env("HTTPS_PROXY", trimmed)
                .env("ALL_PROXY", trimmed)
                .env("http_proxy", trimmed)
                .env("https_proxy", trimmed)
                .env("all_proxy", trimmed);
        } else {
            cmd.env_remove("HTTP_PROXY")
                .env_remove("HTTPS_PROXY")
                .env_remove("ALL_PROXY")
                .env_remove("http_proxy")
                .env_remove("https_proxy")
                .env_remove("all_proxy");
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| ScError::Io(format!("failed to spawn yt-dlp: {e}")))?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(ScError::Io("yt-dlp stdout pipe unavailable".to_string()));
        };
        let stderr_opt = child.stderr.take();

        let read_both = async {
            let stdout_fut = read_bounded_stdout(stdout, MAX_YTDLP_STDOUT_BYTES);
            let stderr_fut = async {
                if let Some(err_pipe) = stderr_opt {
                    read_stderr_lossy_capped(err_pipe, MAX_YTDLP_STDERR_BYTES).await
                } else {
                    String::new()
                }
            };
            tokio::join!(stdout_fut, stderr_fut)
        };

        let read_res = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(ScError::Io("yt-dlp fallback cancelled".to_string()));
            }
            r = tokio::time::timeout(YTDLP_TIMEOUT, read_both) => r,
        };

        let (bytes, stderr_text) = match read_res {
            Ok((Ok(b), err_s)) => (b, err_s),
            Ok((Err(e), _)) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(e);
            }
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(ScError::Io("yt-dlp fallback timed out".to_string()));
            }
        };

        let status = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(ScError::Io("yt-dlp fallback cancelled".to_string()));
            }
            s = tokio::time::timeout(Duration::from_secs(2), child.wait()) => {
                s.map_err(|_| ScError::Io("yt-dlp exit timed out".to_string()))?
                    .map_err(|e| ScError::Io(format!("yt-dlp wait failed: {e}")))?
            }
        };

        let candidates = parse_candidates_output(&bytes).unwrap_or_default();
        if candidates.is_empty() {
            if !status.success() {
                let msg = if is_ytdlp_bot_check_stderr(&stderr_text) {
                    tracing::warn!(
                        track_id,
                        status = status.code().unwrap_or(-1),
                        "yt-dlp blocked by YouTube bot check on active proxy IP"
                    );
                    "yt-dlp blocked by YouTube bot check".to_string()
                } else {
                    format!("yt-dlp exited with status {}", status.code().unwrap_or(-1))
                };
                self.record_negative(key, msg.clone());
                return Err(ScError::Io(msg));
            }
            let _ = parse_candidates_output(&bytes)?;
        }
        let Some(matched) = select_best_candidate(&candidates, artist, title, duration_ms) else {
            let msg = "no matching audio candidate within duration tolerance".to_string();
            self.record_negative(key, msg.clone());
            return Err(ScError::Io(msg));
        };

        let ext = if matched.ext.is_empty() {
            "m4a".to_string()
        } else {
            matched.ext
        };
        let resolved = YtdlpResolvedAudio {
            video_id: matched.id,
            url: matched.url,
            ext,
            http_headers: matched.http_headers,
            matched_title: matched.title,
            matched_duration_ms: (matched.duration_secs.max(0.0) * 1000.0).round() as u64,
        };
        if let Ok(mut guard) = self.positive_cache.write() {
            guard.insert(key, (resolved.clone(), Instant::now()));
        }
        Ok(resolved)
    }

    fn record_negative(&self, key: CacheKey, reason: String) {
        if let Ok(mut guard) = self.negative_cache.write() {
            guard.insert(key, (reason, Instant::now()));
        }
    }
}

/// Validates a YouTube video ID strictly (`6..=20` chars, ASCII `[A-Za-z0-9_-]`).
#[must_use]
pub fn is_valid_youtube_video_id(id: &str) -> bool {
    let len = id.len();
    (6..=20).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Downloads the matched audio-only `m4a`/`mp3` stream directly from `yt-dlp -o -` into a bounded
/// in-memory buffer using the active proxy environment variables (zero shell, zero temp files).
///
/// # Errors
///
/// Returns [`ScError`] on invalid video ID, missing binary, cancellation, timeout, size overflow,
/// or non-zero `yt-dlp` exit.
pub async fn download_matched_video_audio(
    video_id: &str,
    proxy_enabled: bool,
    proxy_url: &str,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, ScError> {
    if !is_valid_youtube_video_id(video_id) {
        return Err(ScError::InvalidInput("invalid youtube video id".to_string()));
    }
    let Some(exe_path) = find_ytdlp_binary() else {
        return Err(ScError::Io("yt-dlp executable not found".to_string()));
    };
    let watch_url = format!("https://www.youtube.com/watch?v={video_id}");

    let mut cmd = Command::new(&exe_path);
    cmd.args([
        "--no-playlist",
        "--no-warnings",
        "--no-progress",
        "--socket-timeout",
        "10",
        "-f",
        YTDLP_FORMAT_SELECTOR,
        "-o",
        "-",
        "--",
        &watch_url,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.env_remove("NO_PROXY").env_remove("no_proxy");
    if proxy_enabled && !proxy_url.trim().is_empty() {
        let trimmed = proxy_url.trim();
        cmd.env("HTTP_PROXY", trimmed)
            .env("HTTPS_PROXY", trimmed)
            .env("ALL_PROXY", trimmed)
            .env("http_proxy", trimmed)
            .env("https_proxy", trimmed)
            .env("all_proxy", trimmed);
    } else {
        cmd.env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .env_remove("ALL_PROXY")
            .env_remove("http_proxy")
            .env_remove("https_proxy")
            .env_remove("all_proxy");
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| ScError::Io(format!("failed to spawn yt-dlp audio stream: {e}")))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(ScError::Io("yt-dlp stdout pipe unavailable".to_string()));
    };
    let stderr_opt = child.stderr.take();

    let read_both = async {
        let stdout_fut = read_bounded_stdout(stdout, MAX_YTDLP_AUDIO_BYTES);
        let stderr_fut = async {
            if let Some(err_pipe) = stderr_opt {
                read_stderr_lossy_capped(err_pipe, MAX_YTDLP_STDERR_BYTES).await
            } else {
                String::new()
            }
        };
        tokio::join!(stdout_fut, stderr_fut)
    };

    let read_res = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(ScError::Io("yt-dlp audio download cancelled".to_string()));
        }
        r = tokio::time::timeout(YTDLP_DOWNLOAD_AUDIO_TIMEOUT, read_both) => r,
    };

    let (bytes, stderr_text) = match read_res {
        Ok((Ok(b), err_s)) => (b, err_s),
        Ok((Err(e), _)) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(e);
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(ScError::Io("yt-dlp audio download timed out".to_string()));
        }
    };

    let status = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(ScError::Io("yt-dlp audio download cancelled".to_string()));
        }
        s = tokio::time::timeout(Duration::from_secs(2), child.wait()) => {
            s.map_err(|_| ScError::Io("yt-dlp exit timed out".to_string()))?
                .map_err(|e| ScError::Io(format!("yt-dlp wait failed: {e}")))?
        }
    };

    if !status.success() || bytes.is_empty() {
        let msg = if is_ytdlp_bot_check_stderr(&stderr_text) {
            tracing::warn!(
                video_id,
                status = status.code().unwrap_or(-1),
                "yt-dlp audio download blocked by YouTube bot check"
            );
            "yt-dlp blocked by YouTube bot check".to_string()
        } else {
            format!("yt-dlp audio download exited with status {}", status.code().unwrap_or(-1))
        };
        return Err(ScError::Io(msg));
    }

    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_cand(title: &str, dur_s: f64, ext: &str, acodec: &str, is_live: bool) -> YtdlpCandidate {
        YtdlpCandidate {
            id: "abc123".to_string(),
            title: title.to_string(),
            uploader: "Daft Punk".to_string(),
            duration_secs: dur_s,
            is_live,
            url: "https://example.invalid/audio.m4a".to_string(),
            ext: ext.to_string(),
            acodec: acodec.to_string(),
            http_headers: vec![("User-Agent".to_string(), "test-ua".to_string())],
        }
    }

    #[test]
    fn fallback_runs_strictly_for_enabled_widevine_drm_only() {
        assert!(should_attempt_ytdlp_fallback(
            StreamUnavailableReason::WidevineDrm,
            true
        ));
        assert!(!should_attempt_ytdlp_fallback(
            StreamUnavailableReason::WidevineDrm,
            false
        ));
        assert!(!should_attempt_ytdlp_fallback(
            StreamUnavailableReason::RegionBlocked,
            true
        ));
        assert!(!should_attempt_ytdlp_fallback(
            StreamUnavailableReason::GoPlusPreviewOnly,
            true
        ));
        assert!(!should_attempt_ytdlp_fallback(
            StreamUnavailableReason::Unavailable,
            true
        ));
    }

    #[test]
    fn candidate_scoring_enforces_duration_live_codec_and_variants() {
        let cands = vec![
            mk_cand("Daft Punk - One More Time (Official Video)", 320.0, "m4a", "mp4a.40.2", false),
            mk_cand("Daft Punk - One More Time (1 Hour Mix)", 3600.0, "m4a", "mp4a.40.2", false),
            mk_cand("Daft Punk - One More Time (Live)", 321.0, "m4a", "mp4a.40.2", true),
            mk_cand("Daft Punk - One More Time", 320.0, "webm", "opus", false),
            mk_cand("Daft Punk - One More Time (Slowed + Reverb)", 321.0, "m4a", "mp4a.40.2", false),
            mk_cand("Daft Punk - One More Time (Remix)", 321.0, "m4a", "mp4a.40.2", false),
        ];

        // Exact ±5s match wins and rejects live, opus/webm, 1h mix, and unwanted remix/slowed.
        let picked = select_best_candidate(&cands, "Daft Punk", "One More Time", Some(322_000));
        assert!(picked.is_some());
        assert_eq!(
            picked.as_ref().map(|c| c.title.as_str()),
            Some("Daft Punk - One More Time (Official Video)")
        );

        // If original title explicitly asks for Slowed, Slowed candidate wins cleanly.
        let slowed_picked = select_best_candidate(
            &cands,
            "Daft Punk",
            "One More Time (Slowed)",
            Some(321_000),
        );
        assert_eq!(
            slowed_picked.as_ref().map(|c| c.title.as_str()),
            Some("Daft Punk - One More Time (Slowed + Reverb)")
        );

        // Rejects candidates > 10s away from target duration.
        let mismatch = select_best_candidate(
            &[mk_cand("Daft Punk - One More Time", 335.0, "m4a", "mp4a.40.2", false)],
            "Daft Punk",
            "One More Time",
            Some(320_000),
        );
        assert!(mismatch.is_none());

        // Rejects unsupported opus/webm formats.
        assert!(!is_supported_symphonia_audio("webm", "opus"));
        assert!(!is_supported_symphonia_audio("m4a", "opus"));
        assert!(is_supported_symphonia_audio("m4a", "mp4a.40.2"));
        assert!(is_supported_symphonia_audio("mp3", "mp3"));
    }

    #[test]
    fn sanitize_search_query_strips_control_chars_and_leading_dashes() {
        assert_eq!(
            sanitize_search_query("--exec=bad\nArtist", "Title\tName"),
            "ytsearch3:exec=bad Artist - Title Name"
        );
        let long = "a".repeat(300);
        let q = sanitize_search_query("", &long);
        assert!(q.starts_with("ytsearch3:"));
        assert!(q.len() <= "ytsearch3:".len() + 160);
    }

    #[tokio::test]
    async fn read_bounded_stdout_enforces_exact_cap() {
        let ok_data = vec![b'x'; 1024];
        let res = read_bounded_stdout(std::io::Cursor::new(ok_data), 1024).await;
        assert!(res.is_ok_and(|b| b.len() == 1024));

        let too_big = vec![b'x'; 1025];
        let err = read_bounded_stdout(std::io::Cursor::new(too_big), 1024).await;
        assert!(err.is_err());
    }

    #[test]
    fn candidate_binary_sources_order_and_windows_locations() {
        let exe_dir = Path::new(r"C:\app");
        let app_data = Path::new(r"C:\local\sc");
        let lad = Path::new(r"C:\Users\demo\AppData\Local");
        let home = Path::new(r"C:\Users\demo");
        let path_var = OsStr::new(r"C:\bin");

        let sources = candidate_binary_sources_from_env(
            Some(exe_dir),
            Some(app_data),
            Some(path_var),
            Some(lad),
            Some(home),
            true,
        );
        assert_eq!(
            sources[0],
            (PathBuf::from(r"C:\local\sc\bin\yt-dlp.exe"), YtdlpSource::AppData)
        );
        assert_eq!(
            sources[1],
            (PathBuf::from(r"C:\app\yt-dlp.exe"), YtdlpSource::Bundled)
        );
        assert_eq!(
            sources[2],
            (PathBuf::from(r"C:\bin\yt-dlp.exe"), YtdlpSource::Path)
        );
        assert!(sources.iter().any(|(p, s)| *s == YtdlpSource::WinGet
            && p.ends_with(r"Microsoft\WinGet\Links\yt-dlp.exe")));
        assert!(sources.iter().any(|(p, s)| *s == YtdlpSource::Scoop
            && p.ends_with(r"scoop\shims\yt-dlp.exe")));
        assert!(sources.iter().any(|(p, s)| *s == YtdlpSource::Chocolatey
            && p.ends_with(r"chocolatey\bin\yt-dlp.exe")));
    }

    #[tokio::test]
    async fn download_prefers_direct_and_propagates_only_applicable_failures() {
        for (enabled, fail_direct, expected) in [
            (true, false, vec![false]),
            (false, true, vec![false]),
            (true, true, vec![false, true]),
        ] {
            let mut attempts = Vec::new();
            let result = direct_first("yt-dlp", enabled, |proxy| {
                attempts.push(proxy);
                async move {
                    if fail_direct && !proxy {
                        Err(ScError::Network("timed out".into()))
                    } else {
                        Ok(proxy)
                    }
                }
            })
            .await;
            assert_eq!(attempts, expected);
            assert_eq!(result.ok(), (!fail_direct || enabled).then_some(fail_direct));
        }
        let failed = direct_first("yt-dlp", true, |proxy| async move {
            Err::<(), _>(ScError::Http {
                status: if proxy { 407 } else { 503 },
                message: "download failed".into(),
            })
        })
        .await;
        assert!(matches!(failed, Err(ScError::Http { status: 407, .. })));
        let unsafe_binary = direct_first("yt-dlp", true, |proxy| async move {
            assert!(!proxy);
            Err::<(), _>(ScError::Io("checksum mismatch".into()))
        })
        .await;
        assert!(matches!(unsafe_binary, Err(ScError::Io(_))));
    }

    #[test]
    fn download_url_allowlist_and_sha256sums_parser() {
        assert!(is_allowed_ytdlp_download_url(
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
        ));
        assert!(is_allowed_ytdlp_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(is_allowed_ytdlp_download_url(
            "https://release-assets.githubusercontent.com/asset/123"
        ));
        assert!(!is_allowed_ytdlp_download_url(
            "http://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
        ));
        assert!(!is_allowed_ytdlp_download_url(
            "https://user:pass@github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
        ));
        assert!(!is_allowed_ytdlp_download_url("https://evil.example/yt-dlp.exe"));

        let good_hex = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let sums = format!(
            "# comment\n{good_hex}  yt-dlp.exe\n\
             deadbeef  yt-dlp_x86.exe\n\
             0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *yt-dlp\n"
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "yt-dlp.exe").as_deref(),
            Some(good_hex)
        );
        assert!(parse_sha256sums_for_file(&sums, "missing.exe").is_none());
        assert!(verify_sha256_hex(b"", good_hex));
        assert!(!verify_sha256_hex(b"tampered", good_hex));
        assert!(!verify_sha256_hex(b"", "not-a-hash"));
    }

    #[test]
    fn bot_check_stderr_classifier_detects_youtube_gate_without_leaking_urls() {
        assert!(is_ytdlp_bot_check_stderr(
            "ERROR: [youtube] abc: Sign in to confirm you're not a bot. Use --cookies"
        ));
        assert!(is_ytdlp_bot_check_stderr(
            "ERROR: Sign in to confirm you\u{2019}re not a bot. https://example.invalid/?token=secret"
        ));
        assert!(!is_ytdlp_bot_check_stderr("ERROR: Video unavailable"));
        assert!(!is_ytdlp_bot_check_stderr(""));
    }

    #[test]
    fn parse_candidates_output_handles_ndjson_and_single_json() {
        let ndjson = concat!(
            r#"{"id":"a1","title":"Daft Punk - One More Time","uploader":"Daft Punk","duration":320,"is_live":false,"live_status":"not_live","url":"https://example.invalid/1.m4a","ext":"m4a","acodec":"mp4a.40.2","http_headers":{"User-Agent":"ua"}}"#,
            "\n",
            r#"{"id":"a2","title":"Other","uploader":"X","duration":200,"is_live":false,"live_status":null,"url":"https://example.invalid/2.mp3","ext":"mp3","acodec":"mp3","http_headers":{}}"#,
            "\n"
        );
        let parsed = parse_candidates_output(ndjson.as_bytes());
        assert!(matches!(parsed, Ok(ref v) if v.len() == 2 && v[0].id == "a1" && v[1].ext == "mp3"));

        let single = r#"{"entries":[{"id":"s1","title":"Track","uploader":"Artist","duration":180,"is_live":false,"url":"https://example.invalid/s.m4a","ext":"m4a","acodec":"mp4a.40.2"}]}"#;
        let parsed_single = parse_candidates_output(single.as_bytes());
        assert!(matches!(parsed_single, Ok(ref v) if v.len() == 1 && v[0].id == "s1"));

        assert!(is_valid_youtube_video_id("A2VpR8HahKc"));
        assert!(is_valid_youtube_video_id("Szu8fRyLmJM"));
        assert!(!is_valid_youtube_video_id("bad id"));
        assert!(!is_valid_youtube_video_id("../../etc"));
        assert!(!is_valid_youtube_video_id("short"));
    }

    #[test]
    fn direct_stall_cache_is_scoped_per_proxy_session_and_resets_on_clear() {
        let resolver = YtdlpResolver::new();
        assert!(!resolver.should_prefer_pipe(true, "socks5://127.0.0.1:10808"));

        resolver.mark_direct_stalled(true, "socks5://127.0.0.1:10808");
        assert!(resolver.should_prefer_pipe(true, "socks5://127.0.0.1:10808"));
        // Changing proxy URL or disabling proxy automatically invalidates the stall cache.
        assert!(!resolver.should_prefer_pipe(true, "socks5://127.0.0.1:10809"));
        assert!(!resolver.should_prefer_pipe(false, "socks5://127.0.0.1:10808"));

        resolver.clear_cache();
        assert!(!resolver.should_prefer_pipe(true, "socks5://127.0.0.1:10808"));
    }
}
