//! Async SoundCloud API client with dynamic `client_id` extraction, DataDome detection,
//! single-flight stream resolution, epoch-guarded caches, and waveform fetching.

use crate::error::{GetMeError, ScError, StreamUnavailableReason};
use crate::settings::{
    decoded_proxy_credentials, redact_credentials_in_text, validate_proxy_url,
    AppSettings,
};
use futures::{StreamExt, TryStreamExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Chrome User-Agent header presented to SoundCloud web and API endpoints.
pub const CHROME_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

/// Maximum permitted size for JSON API responses (16 MiB).
pub const MAX_API_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum permitted size for HTML and JS asset responses (8 MiB).
pub const MAX_HTML_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum permitted size for waveform JSON/PNG payloads (512 KiB).
pub const MAX_WAVEFORM_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_WAVEFORM_PNG_WIDTH: u32 = 4096;
const MAX_WAVEFORM_PNG_HEIGHT: u32 = 1024;
const MAX_WAVEFORM_PNG_ALLOC_BYTES: u64 = 16 * 1024 * 1024;
const WAVEFORM_PERCEPTUAL_EXPONENT: f32 = 0.75;

const FALLBACK_CLIENT_ID: &str = "glXhJxvYKPM87la70dG2G1bJ03AdA3hN";
const STREAM_CACHE_TTL: Duration = Duration::from_secs(600);
const STREAM_CACHE_MAX_ENTRIES: usize = 64;
const NEGATIVE_STREAM_CACHE_TTL: Duration = Duration::from_secs(60);
const NEGATIVE_STREAM_CACHE_MAX_ENTRIES: usize = 128;
const RESPONSE_CACHE_TTL: Duration = Duration::from_secs(45);
const RESPONSE_CACHE_MAX_ENTRIES: usize = 32;
const LIBRARY_MAX_PAGES: usize = 20;
const HYDRATE_CONCURRENCY: usize = 6;
const PROXY_TEST_TRACK_ID: u64 = 2_401_939_686;

/// Classified playback stream returned by [`SoundCloudClient::resolve_stream`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedStream {
    /// Progressive HTTP MP3 stream supporting range seeking.
    ProgressiveMp3 {
        /// Signed CDN URL for the progressive MP3 stream.
        url: String,
        /// Transcoding MIME type.
        mime_type: String,
        /// Optional track duration reported by SoundCloud metadata.
        duration_ms: Option<u64>,
    },
    /// HLS playlist carrying MP3 audio segments.
    HlsMp3 {
        /// Signed CDN URL for the `.m3u8` playlist.
        playlist_url: String,
        /// Transcoding MIME type.
        mime_type: String,
        /// Optional track duration reported by SoundCloud metadata.
        duration_ms: Option<u64>,
    },
    /// HLS playlist carrying fragmented MP4 (`#EXT-X-MAP` + `.m4s`) AAC audio.
    HlsAacFmp4 {
        /// Signed CDN URL for the `.m3u8` playlist.
        playlist_url: String,
        /// Transcoding MIME type.
        mime_type: String,
        /// Optional track duration reported by SoundCloud metadata.
        duration_ms: Option<u64>,
    },
    /// Stream unavailable natively (region-blocked, Go+, Widevine DRM, or missing).
    DrmProtected {
        /// Track permalink URL on soundcloud.com if present in track metadata.
        permalink_url: Option<String>,
        /// Structured reason classification.
        category: StreamUnavailableReason,
        /// Human-readable reason explaining why native playback is unavailable.
        reason: String,
        /// Optional track duration reported by SoundCloud metadata.
        duration_ms: Option<u64>,
    },
}

/// Editable fields for [`SoundCloudClient::update_profile`].
#[derive(Debug, Clone, Default)]
pub struct ProfileUpdateFields {
    /// Display username.
    pub username: Option<String>,
    /// Given name.
    pub first_name: Option<String>,
    /// Family name.
    pub last_name: Option<String>,
    /// City name.
    pub city: Option<String>,
    /// Country name.
    pub country: Option<String>,
    /// Profile bio/description.
    pub description: Option<String>,
}

/// Detailed diagnostic output from [`SoundCloudClient::test_proxy`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyTestDetails {
    /// Whether all proxy verification steps succeeded.
    pub success: bool,
    /// Optional direct (non-proxied) exit IP for comparison.
    pub direct_ip: Option<String>,
    /// Exit IP observed through the candidate proxy.
    pub exit_ip: Option<String>,
    /// Country observed through the candidate proxy.
    pub country: Option<String>,
    /// Status summary for the exit-IP check.
    pub step1_ip_status: String,
    /// Status summary for the SoundCloud API resolution check.
    pub step2_resolve_status: String,
    /// Status summary for the media byte range fetch check.
    pub step3_media_status: String,
    /// Number of bytes received during the media check.
    pub bytes_received: usize,
    /// Redacted failure message if any step failed.
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct InFlightKey {
    track_id: u64,
    epoch: u64,
    auth_hash: u64,
}

struct InFlightEntry {
    flight_id: u64,
    rx: watch::Receiver<Option<Result<ResolvedStream, ScError>>>,
}

type InFlightMap = Arc<std::sync::Mutex<HashMap<InFlightKey, InFlightEntry>>>;

struct InFlightGuard {
    map: InFlightMap,
    key: InFlightKey,
    flight_id: u64,
    tx: Option<watch::Sender<Option<Result<ResolvedStream, ScError>>>>,
    completed: bool,
}

impl InFlightGuard {
    fn complete(mut self, result: Result<ResolvedStream, ScError>) {
        self.remove_if_owner();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(result));
        }
        self.completed = true;
    }

    fn remove_if_owner(&self) {
        if let Ok(mut guard) = self.map.lock()
            && guard.get(&self.key).is_some_and(|e| e.flight_id == self.flight_id)
        {
            guard.remove(&self.key);
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.remove_if_owner();
            // Dropping `self.tx` without sending wakes all waiters with `RecvError`.
            drop(self.tx.take());
        }
    }
}

const CLIENT_ID_REFRESH_COOLDOWN: Duration = Duration::from_secs(60);

// Playlist PUT replaces the entire list. Unlike browse pagination, an edit must
// reject even one missing ID, a failed page, or a mismatched track_count.
#[derive(Default)]
struct PlaylistIds {
    ids: Vec<u64>,
    expected: Option<u64>,
}

impl PlaylistIds {
    fn append(&mut self, page: &serde_json::Value) -> Result<Option<String>, ScError> {
        let incomplete = || ScError::Parse("incomplete playlist, please reload before editing".into());
        if let Some(count) = page.get("track_count") {
            let count = count.as_u64().ok_or_else(incomplete)?;
            if self.expected.is_some_and(|expected| count != expected) {
                return Err(incomplete());
            }
            self.expected = Some(count);
        }
        let expected = self.expected.ok_or_else(incomplete)?;
        let tracks = page.get("tracks").unwrap_or(page);
        let items = tracks
            .as_array()
            .or_else(|| tracks["collection"].as_array())
            .ok_or_else(incomplete)?;
        for item in items {
            let item = item.get("track").unwrap_or(item);
            let id = item
                .get("id")
                .unwrap_or(item)
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or_else(incomplete)?;
            self.ids.push(id);
        }
        let count = self.ids.len() as u64;
        let next = tracks
            .get("next_href")
            .filter(|v| !v.is_null())
            .or_else(|| page.get("next_href"));
        match next {
            None | Some(serde_json::Value::Null) if count == expected => Ok(None),
            Some(serde_json::Value::String(url)) if count < expected && !items.is_empty() => {
                validate_api_v2_url(url).map(Some)
            }
            _ => Err(incomplete()),
        }
    }
}

#[derive(Clone, Copy)]
enum PlaylistChange {
    Add,
    RemoveAll,
    RemoveAt(usize),
}

impl PlaylistChange {
    fn apply(self, ids: &mut Vec<u64>, track_id: u64) -> Result<bool, ScError> {
        let old_len = ids.len();
        match self {
            Self::Add if !ids.contains(&track_id) => ids.push(track_id),
            Self::Add => {}
            Self::RemoveAll => ids.retain(|id| *id != track_id),
            Self::RemoveAt(index) => {
                if ids.get(index) != Some(&track_id) {
                    return Err(ScError::InvalidInput("playlist changed, reload and retry".into()));
                }
                ids.remove(index);
            }
        }
        Ok(old_len != ids.len())
    }
}

/// Thread-safe, proxy-aware SoundCloud API client.
#[derive(Clone)]
pub struct SoundCloudClient {
    settings: Arc<RwLock<AppSettings>>,
    settings_path: Option<PathBuf>,
    cookie_save: Arc<tokio::sync::Mutex<()>>,
    playlist_edit: Arc<tokio::sync::Mutex<()>>,
    client: Arc<tokio::sync::RwLock<reqwest::Client>>,
    cached_client_id: Arc<RwLock<Option<String>>>,
    last_client_id_refresh: Arc<std::sync::Mutex<Option<Instant>>>,
    cached_user_id: Arc<RwLock<Option<(String, u64)>>>,
    stream_cache: Arc<RwLock<HashMap<u64, (ResolvedStream, Instant)>>>,
    negative_stream_cache: Arc<RwLock<HashMap<u64, (ScError, Instant)>>>,
    response_cache: Arc<RwLock<HashMap<String, (serde_json::Value, Instant)>>>,
    cache_epoch: Arc<AtomicU64>,
    next_flight_id: Arc<AtomicU64>,
    in_flight: InFlightMap,
}

/// Checks whether a host belongs to SoundCloud or its media/artwork CDNs.
#[must_use]
pub fn is_allowed_media_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "sndcdn.com"
        || h.ends_with(".sndcdn.com")
        || h == "soundcloud.com"
        || h.ends_with(".soundcloud.com")
        || h == "soundcloud.cloud"
        || h.ends_with(".soundcloud.cloud")
}

/// Reads an HTTP response body while enforcing a strict upper byte limit before accumulation.
///
/// # Errors
///
/// Returns [`ScError::ResponseTooLarge`] if `Content-Length` or streamed bytes exceed
/// `max_bytes`, or [`ScError::Network`] if streaming fails.
pub async fn read_response_bytes_bounded(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, ScError> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(ScError::ResponseTooLarge { limit: max_bytes });
    }

    let initial_cap = resp
        .content_length()
        .and_then(|l| usize::try_from(l).ok())
        .map_or(0, |l| l.min(max_bytes).min(64 * 1024));
    let mut out = Vec::with_capacity(initial_cap);
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?
    {
        let new_len = out
            .len()
            .checked_add(chunk.len())
            .ok_or(ScError::ResponseTooLarge { limit: max_bytes })?;
        if new_len > max_bytes {
            return Err(ScError::ResponseTooLarge { limit: max_bytes });
        }
        out.extend_from_slice(&chunk);
    }

    Ok(out)
}

async fn read_response_text_bounded(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, ScError> {
    let bytes = read_response_bytes_bounded(resp, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn is_allowed_waveform_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "sndcdn.com" || h.ends_with(".sndcdn.com")
}

fn validate_waveform_https_url(raw: &str) -> Result<url::Url, ScError> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|e| ScError::InvalidInput(format!("invalid waveform url: {e}")))?;
    if parsed.scheme() != "https" {
        return Err(ScError::InvalidInput(
            "waveform url must use https".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ScError::InvalidInput(
            "waveform url must not contain credentials".to_string(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ScError::InvalidInput("waveform url missing host".to_string()))?;
    if !is_allowed_waveform_host(host) {
        return Err(ScError::InvalidInput(format!(
            "waveform host '{host}' is not allowed"
        )));
    }
    Ok(parsed)
}

fn resolve_waveform_urls(raw: &str) -> Result<(String, Option<String>), ScError> {
    let parsed = validate_waveform_https_url(raw)?;
    let path = parsed.path().to_string();
    let lower_path = path.to_ascii_lowercase();
    if let Some(stem_len) = lower_path.strip_suffix(".png").map(str::len) {
        let mut json_url = parsed.clone();
        let json_path = format!("{}.json", &path[..stem_len]);
        let _ = json_url.set_host(Some("wave.sndcdn.com"));
        json_url.set_path(&json_path);
        json_url.set_query(None);
        json_url.set_fragment(None);
        return Ok((json_url.to_string(), Some(parsed.to_string())));
    }
    Ok((parsed.to_string(), None))
}

/// Validates a SoundCloud waveform URL (`https://*.sndcdn.com` only, no userinfo) and normalizes
/// legacy `.png` URLs (e.g. `w1.sndcdn.com/..._m.png`) to `https://wave.sndcdn.com/..._m.json`.
///
/// # Errors
///
/// Returns [`ScError::InvalidInput`] if the URL is malformed, non-HTTPS, embeds credentials, or
/// targets a host outside `sndcdn.com`.
pub fn normalize_waveform_url(raw: &str) -> Result<String, ScError> {
    resolve_waveform_urls(raw).map(|(normalized, _)| normalized)
}

fn shape_waveform_samples(samples: Vec<f32>, hint_height: f32) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }

    let mut positives: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if positives.is_empty() {
        return vec![0.0; samples.len()];
    }

    positives.sort_by(f32::total_cmp);
    let observed_max = positives.last().copied().unwrap_or(1.0);
    // For full-length waveforms, clip extreme single-sample spikes at the 98th percentile so
    // outliers do not crush the dynamic range of the rest of the track.
    let ceiling = if positives.len() >= 20 {
        let idx = ((positives.len() - 1) * 98) / 100;
        positives.get(idx).copied().unwrap_or(observed_max)
    } else {
        observed_max
    };
    let divisor = if ceiling.is_finite() && ceiling > 0.0 {
        ceiling
    } else if hint_height.is_finite() && hint_height > 0.0 {
        hint_height
    } else {
        1.0
    };

    samples
        .into_iter()
        .map(|v| {
            if v.is_finite() && v > 0.0 {
                (v / divisor).clamp(0.0, 1.0).powf(WAVEFORM_PERCEPTUAL_EXPONENT)
            } else {
                0.0
            }
        })
        .collect()
}

/// Parses SoundCloud waveform JSON bytes into perceptually normalized peaks in `0.0..=1.0`.
///
/// # Errors
///
/// Returns [`ScError::Parse`] if the JSON is invalid or lacks a numeric `samples` array.
pub fn normalize_waveform_peaks(raw_json: &[u8]) -> Result<Vec<f32>, ScError> {
    #[derive(Deserialize)]
    struct WaveformPayload {
        samples: Vec<f32>,
        #[serde(default)]
        height: f32,
    }

    let payload: WaveformPayload = serde_json::from_slice(raw_json)
        .map_err(|e| ScError::Parse(format!("failed to parse waveform json: {e}")))?;

    Ok(shape_waveform_samples(payload.samples, payload.height))
}

/// Decodes a legacy SoundCloud `_m.png` waveform silhouette into normalized peaks in `0.0..=1.0`.
///
/// Supports both cutout silhouettes (opaque background with transparent waveform bars) and
/// opaque-bar-on-transparent PNGs.
///
/// # Errors
///
/// Returns [`ScError::Parse`] if the bytes are not a valid bounded PNG waveform image.
pub fn decode_waveform_png(raw_png: &[u8]) -> Result<Vec<f32>, ScError> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_WAVEFORM_PNG_WIDTH);
    limits.max_image_height = Some(MAX_WAVEFORM_PNG_HEIGHT);
    limits.max_alloc = Some(MAX_WAVEFORM_PNG_ALLOC_BYTES);

    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(raw_png), image::ImageFormat::Png);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|e| ScError::Parse(format!("failed to decode waveform png: {e}")))?
        .to_rgba8();

    let (width, height) = img.dimensions();
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }

    // Detect cutout mode (SoundCloud renders bars as transparent cutouts on an opaque canvas).
    let mut top_opaque = 0_u32;
    for x in 0..width {
        if img.get_pixel(x, 0)[3] >= 128 {
            top_opaque += 1;
        }
    }
    let cutout_bars = top_opaque.saturating_mul(2) > width;

    let mut samples = Vec::with_capacity(width as usize);
    for x in 0..width {
        let mut count = 0_u32;
        for y in 0..height {
            let alpha = img.get_pixel(x, y)[3];
            let is_bar = if cutout_bars {
                alpha < 128
            } else {
                alpha >= 128
            };
            if is_bar {
                count += 1;
            }
        }
        samples.push(count as f32);
    }

    Ok(shape_waveform_samples(samples, height as f32))
}

/// Applies optional proxy settings (`socks5` upgraded to `socks5h` with separate basic auth)
/// to a [`reqwest::ClientBuilder`].
///
/// # Errors
///
/// Returns [`ScError::InvalidInput`] if `proxy_url` is malformed or [`ScError::Network`]
/// if proxy configuration fails.
pub(crate) fn configure_http_proxy(
    mut builder: reqwest::ClientBuilder,
    proxy_enabled: bool,
    proxy_url: &str,
) -> Result<reqwest::ClientBuilder, ScError> {
    if proxy_enabled {
        let mut target_url = validate_proxy_url(proxy_url)?;
        if target_url.scheme().eq_ignore_ascii_case("socks5") {
            let _ = target_url.set_scheme("socks5h");
        }
        let (user, pass) = decoded_proxy_credentials(&target_url);

        let _ = target_url.set_username("");
        let _ = target_url.set_password(None);
        let clean_proxy_str = target_url.as_str().trim_end_matches('/');

        let mut proxy = reqwest::Proxy::all(clean_proxy_str)
            .map_err(|_| ScError::InvalidInput("failed to configure proxy".to_string()))?;
        if !user.is_empty() || !pass.is_empty() {
            proxy = proxy.basic_auth(&user, &pass);
        }

        builder = builder.proxy(proxy);
        tracing::info!("configured http client with proxy");
    }
    Ok(builder)
}

/// Builds a shared `reqwest::Client` configured with optional proxy settings.
///
/// # Errors
///
/// Returns [`ScError::InvalidInput`] if `proxy_url` is malformed or [`ScError::Network`]
/// if the HTTP client cannot be constructed.
pub fn build_http_client(proxy_enabled: bool, proxy_url: &str) -> Result<reqwest::Client, ScError> {
    let builder = reqwest::Client::builder()
        .user_agent(CHROME_USER_AGENT)
        .timeout(Duration::from_secs(20));
    configure_http_proxy(builder, proxy_enabled, proxy_url)?
        .build()
        .map_err(|e| {
            ScError::Network(format!(
                "failed to build http client: {}",
                redact_credentials_in_text(&e.to_string())
            ))
        })
}

fn insert_bounded_ttl_cache<K, V>(
    map: &mut HashMap<K, (V, Instant)>,
    key: K,
    value: V,
    ttl: Duration,
    max_entries: usize,
) where
    K: Eq + Hash + Clone,
{
    if max_entries == 0 {
        return;
    }
    let now = Instant::now();
    map.retain(|_, (_, ts)| now.saturating_duration_since(*ts) < ttl);
    if !map.contains_key(&key) {
        while map.len() >= max_entries {
            let oldest_key = map
                .iter()
                .min_by_key(|(_, (_, ts))| *ts)
                .map(|(k, _)| k.clone());
            match oldest_key {
                Some(k) => {
                    map.remove(&k);
                }
                None => break,
            }
        }
    }
    map.insert(key, (value, now));
}

fn hash_optional_token(token: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn is_html_body(content_type: Option<&str>, body: &str) -> bool {
    if let Some(ct) = content_type {
        let lower_ct = ct.to_ascii_lowercase();
        if lower_ct.contains("text/html") || lower_ct.contains("application/xhtml") {
            return true;
        }
    }
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    let prefix: String = trimmed
        .chars()
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    prefix.starts_with("<!doctype")
        || prefix.starts_with("<html")
        || prefix.starts_with("<head")
        || prefix.starts_with("<body")
        || prefix.starts_with("<script")
}

pub(crate) fn is_datadome_response(
    status: reqwest::StatusCode,
    content_type: Option<&str>,
    has_datadome_header: bool,
    body: &str,
) -> bool {
    let lower_body = body.to_ascii_lowercase();
    if lower_body.contains("geo.captcha-delivery.com")
        || lower_body.contains("captcha-delivery.com")
        || lower_body.contains("cf-challenge")
        || lower_body.contains("attention required")
    {
        return true;
    }
    if status.is_success() {
        // SoundCloud's normal 200 OK HTML embeds the word "datadome" in SDK config;
        // only treat 2xx responses as challenges when explicit captcha interstitials appear.
        return false;
    }
    if has_datadome_header {
        return true;
    }
    if lower_body.contains("datadome") || lower_body.contains("dd.js") {
        return true;
    }
    status == reqwest::StatusCode::FORBIDDEN && is_html_body(content_type, body)
}

fn extract_datadome_challenge_url(body: &str) -> Option<String> {
    static CHALLENGE_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re = CHALLENGE_RE
        .get_or_init(|| Regex::new(r#"https://(?:geo\.)?captcha-delivery\.com/[^\s"'<>\\]+"#).ok())
        .as_ref()?;
    re.find(body).map(|m| m.as_str().to_string())
}

fn has_datadome_headers(headers: &reqwest::header::HeaderMap) -> bool {
    headers.keys().any(|k| {
        let name = k.as_str();
        name.eq_ignore_ascii_case("x-datadome") || name.eq_ignore_ascii_case("x-dd-b")
    })
}

/// Extracts and normalizes any rotated `datadome` cookie from HTTP `Set-Cookie` headers.
///
/// Ignores empty or deletion (`Max-Age=0`) cookies and returns the last valid value if
/// multiple `datadome` `Set-Cookie` headers appear in the same response.
#[must_use]
pub fn extract_datadome_set_cookie(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let mut latest: Option<String> = None;
    for raw in headers.get_all(reqwest::header::SET_COOKIE) {
        let Ok(header_str) = raw.to_str() else {
            continue;
        };
        let mut segments = header_str.split(';');
        let Some(first) = segments.next() else {
            continue;
        };
        let Some((name, val)) = first.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("datadome") {
            continue;
        }
        let is_delete = segments.any(|attr| {
            let trimmed = attr.trim();
            trimmed
                .split_once('=')
                .is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("max-age") && v.trim().parse::<i64>().is_ok_and(|age| age <= 0))
        });
        if is_delete {
            continue;
        }
        let clean = crate::settings::normalize_datadome_cookie(val);
        if !clean.is_empty() {
            latest = Some(clean);
        }
    }
    latest
}

fn content_type_header(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn make_datadome_error(body: &str, message: String) -> ScError {
    ScError::DataDomeRequired {
        message,
        challenge_url: extract_datadome_challenge_url(body),
    }
}

/// Classifies a `/me` response while preserving `oauth_token` on every non-confirmed failure.
///
/// # Errors
///
/// Returns [`GetMeError::Unauthorized`] strictly on HTTP 401 with a non-HTML, non-DataDome body
/// **after** `client_id_fresh` is `true`. All other errors return [`GetMeError::Recoverable`].
pub fn classify_me_response(
    status: reqwest::StatusCode,
    content_type: Option<&str>,
    has_datadome_header: bool,
    body: &str,
    client_id_fresh: bool,
) -> Result<serde_json::Value, GetMeError> {
    let html = is_html_body(content_type, body);
    let datadome = is_datadome_response(status, content_type, has_datadome_header, body);

    if status.is_success() {
        if html || datadome {
            return Err(GetMeError::Recoverable(
                "soundcloud /me returned html or challenge page instead of json".to_string(),
            ));
        }
        let parsed: serde_json::Value = serde_json::from_str(body)
            .map_err(|e| GetMeError::Recoverable(format!("failed to parse /me json: {e}")))?;
        if parsed.get("id").is_none() {
            return Err(GetMeError::Recoverable(
                "soundcloud /me response missing user id".to_string(),
            ));
        }
        return Ok(parsed);
    }

    if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(GetMeError::Recoverable(
            "proxy authentication failed (http 407)".to_string(),
        ));
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        return Err(GetMeError::Recoverable(
            "soundcloud rejected /me (http 403 / datadome or geo-block)".to_string(),
        ));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(GetMeError::Recoverable(
            "soundcloud rate limited /me (http 429)".to_string(),
        ));
    }
    if status.is_server_error() {
        return Err(GetMeError::Recoverable(format!(
            "soundcloud /me returned server error http {}",
            status.as_u16()
        )));
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        if html || datadome {
            return Err(GetMeError::Recoverable(
                "soundcloud /me returned http 401 with html/datadome body; preserving token"
                    .to_string(),
            ));
        }
        if !client_id_fresh {
            return Err(GetMeError::Recoverable(
                "soundcloud /me returned http 401 before client_id refresh; preserving token"
                    .to_string(),
            ));
        }
        return Err(GetMeError::Unauthorized(
            "invalid or expired oauth_token (http 401)".to_string(),
        ));
    }

    Err(GetMeError::Recoverable(format!(
        "soundcloud /me returned http {}",
        status.as_u16()
    )))
}

/// Checks an HLS `.m3u8` manifest for DRM markers that native playback cannot decrypt.
#[must_use]
pub fn classify_m3u8_drm(playlist_text: &str) -> Option<&'static str> {
    let upper = playlist_text.to_ascii_uppercase();
    if upper.contains("SAMPLE-AES-CTR") {
        return Some("ctr-encrypted-hls (SAMPLE-AES-CTR) is not supported");
    }
    if upper.contains("SAMPLE-AES-CBC") {
        return Some("cbc-encrypted-hls (SAMPLE-AES-CBC) is not supported");
    }
    if upper.contains("SAMPLE-AES") {
        return Some("SAMPLE-AES encrypted HLS is not supported");
    }
    if upper.contains("COM.WIDEVINE") || upper.contains("EDEF8BA9-79D6-4ACE-A3C8-27DCD51D21ED") {
        return Some("Widevine DRM protected stream is not supported");
    }
    if upper.contains("COM.MICROSOFT.PLAYREADY") {
        return Some("PlayReady DRM protected stream is not supported");
    }
    None
}

fn score_transcoding(protocol: &str, mime: &str) -> i32 {
    let proto = protocol.to_ascii_lowercase();
    let mime_l = mime.to_ascii_lowercase();
    if mime_l.contains("ogg") || mime_l.contains("opus") {
        return 0;
    }
    if proto.contains("encrypted") || mime_l.contains("widevine") {
        return 0;
    }
    let is_mp3 = (mime_l.contains("mpeg") && !mime_l.contains("mpegurl")) || mime_l.contains("mp3");
    if proto == "progressive" && is_mp3 {
        100
    } else if proto == "hls" && is_mp3 {
        80
    } else if proto == "hls" && (mime_l.contains("mp4") || mime_l.contains("aac")) {
        60
    } else if proto == "hls" && mime_l.contains("mpegurl") {
        50
    } else if proto == "progressive" {
        40
    } else {
        0
    }
}

fn select_playable_transcodings<'a>(
    track_id: u64,
    transcodings: &'a [serde_json::Value],
) -> (Vec<(i32, &'a serde_json::Value)>, Option<String>) {
    let mut playable: Vec<(i32, &'a serde_json::Value)> = Vec::new();
    let mut encrypted_reason: Option<String> = None;

    for tc in transcodings {
        let protocol = tc
            .get("format")
            .and_then(|f| f.get("protocol"))
            .and_then(|p| p.as_str())
            .unwrap_or("");
        let mime = tc
            .get("format")
            .and_then(|f| f.get("mime_type"))
            .and_then(|m| m.as_str())
            .unwrap_or("");
        let preset = tc.get("preset").and_then(|p| p.as_str()).unwrap_or("");
        let quality = tc.get("quality").and_then(|q| q.as_str()).unwrap_or("");
        let snipped = tc.get("snipped").and_then(|s| s.as_bool()).unwrap_or(false);

        let encrypted = is_encrypted_transcoding(protocol, mime, preset);
        let score = if encrypted.is_some() {
            0
        } else {
            score_transcoding(protocol, mime)
        };
        tracing::info!(
            track_id,
            protocol,
            mime_type = mime,
            preset,
            quality,
            snipped,
            score,
            encrypted = encrypted.is_some(),
            "transcoding candidate"
        );

        if let Some(reason) = encrypted {
            encrypted_reason.get_or_insert(reason);
            continue;
        }
        if score > 0 {
            playable.push((score, tc));
        }
    }

    playable.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    (playable, encrypted_reason)
}

fn is_encrypted_transcoding(protocol: &str, mime: &str, preset: &str) -> Option<String> {
    let proto = protocol.to_ascii_lowercase();
    let mime_l = mime.to_ascii_lowercase();
    let preset_l = preset.to_ascii_lowercase();
    if proto.contains("ctr-encrypted") {
        Some("ctr-encrypted-hls stream requires DRM decryption".to_string())
    } else if proto.contains("cbc-encrypted") {
        Some("cbc-encrypted-hls stream requires DRM decryption".to_string())
    } else if proto.contains("encrypted")
        || mime_l.contains("widevine")
        || mime_l.contains("sample-aes")
        || preset_l.contains("widevine")
    {
        Some(format!("DRM-protected transcoding ({protocol}) is not supported"))
    } else {
        None
    }
}

/// Classifies a resolved SoundCloud transcoding URL and metadata into [`ResolvedStream`].
#[must_use]
pub fn classify_transcoding(
    protocol: &str,
    mime_type: &str,
    url: String,
    duration_ms: Option<u64>,
    permalink_url: Option<String>,
) -> ResolvedStream {
    if let Some(reason) = is_encrypted_transcoding(protocol, mime_type, "") {
        return ResolvedStream::DrmProtected {
            permalink_url,
            category: StreamUnavailableReason::WidevineDrm,
            reason,
            duration_ms,
        };
    }

    let proto = protocol.to_ascii_lowercase();
    let mime_l = mime_type.to_ascii_lowercase();
    let url_l = url.to_ascii_lowercase();

    if proto == "progressive" || (url_l.contains(".mp3") && !url_l.contains(".m3u8")) {
        ResolvedStream::ProgressiveMp3 {
            url,
            mime_type: mime_type.to_string(),
            duration_ms,
        }
    } else if mime_l.contains("mp4") || mime_l.contains("aac") || url_l.contains(".m4s") {
        ResolvedStream::HlsAacFmp4 {
            playlist_url: url,
            mime_type: mime_type.to_string(),
            duration_ms,
        }
    } else {
        ResolvedStream::HlsMp3 {
            playlist_url: url,
            mime_type: mime_type.to_string(),
            duration_ms,
        }
    }
}

fn extract_script_urls(html: &str) -> Vec<String> {
    static SCRIPT_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = SCRIPT_RE
        .get_or_init(|| Regex::new(r#"https://a-v2\.sndcdn\.com/assets/[^"'\s>]+\.js"#).ok())
        .as_ref()
    else {
        return Vec::new();
    };
    re.find_iter(html).map(|m| m.as_str().to_string()).collect()
}

fn extract_client_id_from_js(js: &str) -> Option<String> {
    static CLIENT_ID_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re = CLIENT_ID_RE
        .get_or_init(|| {
            Regex::new(r#"client_id[\"']?\s*[:=]\s*[\"']([a-zA-Z0-9]{32})[\"']"#).ok()
        })
        .as_ref()?;
    re.captures(js)
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str().to_string())
}

fn apply_playlist_artwork_fallback(pl: &mut serde_json::Value) {
    let has_artwork = pl
        .get("artwork_url")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty() && !s.contains("default_avatar"));

    if !has_artwork {
        let mut fallback: Option<String> = None;

        if let Some(art) = pl
            .get("computed_artwork_url")
            .or_else(|| pl.get("calculated_artwork_url"))
            .and_then(|a| a.as_str())
            && !art.is_empty()
            && !art.contains("default_avatar")
        {
            fallback = Some(art.to_string());
        }

        if fallback.is_none()
            && let Some(tracks) = pl.get("tracks").and_then(|t| t.as_array())
        {
            for t in tracks {
                if let Some(art) = t.get("artwork_url").and_then(|a| a.as_str())
                    && !art.is_empty()
                    && !art.contains("default_avatar")
                {
                    fallback = Some(art.to_string());
                    break;
                }
                if let Some(avatar) = t
                    .get("user")
                    .and_then(|u| u.get("avatar_url"))
                    .and_then(|a| a.as_str())
                    && !avatar.is_empty()
                    && !avatar.contains("default_avatar")
                {
                    fallback = Some(avatar.to_string());
                    break;
                }
            }
        }

        if fallback.is_none()
            && let Some(avatar) = pl
                .get("user")
                .and_then(|u| u.get("avatar_url"))
                .and_then(|a| a.as_str())
            && !avatar.is_empty()
            && !avatar.contains("default_avatar")
        {
            fallback = Some(avatar.to_string());
        }

        if let Some(art) = fallback {
            let high_res = upgrade_artwork_url(&art);
            if let Some(obj) = pl.as_object_mut() {
                obj.insert("artwork_url".to_string(), serde_json::Value::String(high_res));
            }
        }
    } else if let Some(art) = pl.get("artwork_url").and_then(|v| v.as_str())
        && (art.contains("-large.") || art.contains("-badge.") || art.contains("-small."))
    {
        let high_res = upgrade_artwork_url(art);
        if let Some(obj) = pl.as_object_mut() {
            obj.insert("artwork_url".to_string(), serde_json::Value::String(high_res));
        }
    }
}

fn upgrade_artwork_url(url: &str) -> String {
    url.replace("-large.", "-t500x500.")
        .replace("-badge.", "-t500x500.")
        .replace("-small.", "-t500x500.")
}

fn encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

fn classify_unavailable_reason(
    track_json: &serde_json::Value,
    encrypted_reason: Option<String>,
    saw_geo_http_status: bool,
) -> Option<(StreamUnavailableReason, String)> {
    let policy = track_json
        .get("policy")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    let access = track_json
        .get("access")
        .and_then(|a| a.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let monetization = track_json
        .get("monetization_model")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_ascii_uppercase();

    if policy == "BLOCK" || access == "blocked" {
        return Some((
            StreamUnavailableReason::RegionBlocked,
            StreamUnavailableReason::RegionBlocked.default_message().to_string(),
        ));
    }
    if policy == "SNIP"
        || monetization.contains("SUB_HIGH_TIER")
        || monetization.contains("SUB_MID_TIER")
        || monetization == "PREMIUM"
    {
        return Some((
            StreamUnavailableReason::GoPlusPreviewOnly,
            StreamUnavailableReason::GoPlusPreviewOnly.default_message().to_string(),
        ));
    }
    if let Some(reason) = encrypted_reason {
        return Some((StreamUnavailableReason::WidevineDrm, reason));
    }
    if saw_geo_http_status {
        return Some((
            StreamUnavailableReason::RegionBlocked,
            StreamUnavailableReason::RegionBlocked.default_message().to_string(),
        ));
    }
    None
}

fn should_retry_resolve_as_guest(err: &ScError) -> bool {
    match err {
        ScError::DrmProtected { category, .. } => category.should_retry_as_guest(),
        ScError::NotFound(_) | ScError::Unauthorized(_) => true,
        ScError::Http {
            status: 403 | 404 | 451,
            ..
        } => true,
        _ => false,
    }
}

impl SoundCloudClient {
    /// Creates a new client configured from `settings`, optionally persisting refreshed `client_id`
    /// values to `settings_path`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if the initial proxy settings are invalid or client creation fails.
    pub fn new(
        settings: Arc<RwLock<AppSettings>>,
        settings_path: Option<PathBuf>,
    ) -> Result<Self, ScError> {
        let (proxy_enabled, proxy_url, initial_client_id) = settings
            .read()
            .map(|s| {
                (
                    s.proxy_enabled,
                    s.proxy_url.clone(),
                    s.cached_client_id.clone(),
                )
            })
            .map_err(|_| ScError::Io("settings lock poisoned".to_string()))?;

        let http_client = build_http_client(proxy_enabled, &proxy_url)?;
        Ok(Self::from_client_with_id(
            settings,
            settings_path,
            http_client,
            initial_client_id,
        ))
    }

    /// Creates a client wrapping an existing [`reqwest::Client`].
    #[must_use]
    pub fn from_client(
        settings: Arc<RwLock<AppSettings>>,
        settings_path: Option<PathBuf>,
        http_client: reqwest::Client,
    ) -> Self {
        let initial_client_id = settings
            .read()
            .ok()
            .and_then(|s| s.cached_client_id.clone());
        Self::from_client_with_id(settings, settings_path, http_client, initial_client_id)
    }

    fn from_client_with_id(
        settings: Arc<RwLock<AppSettings>>,
        settings_path: Option<PathBuf>,
        http_client: reqwest::Client,
        cached_client_id: Option<String>,
    ) -> Self {
        Self {
            settings,
            settings_path,
            cookie_save: Arc::default(),
            playlist_edit: Arc::default(),
            client: Arc::new(tokio::sync::RwLock::new(http_client)),
            cached_client_id: Arc::new(RwLock::new(cached_client_id)),
            last_client_id_refresh: Arc::new(std::sync::Mutex::new(None)),
            cached_user_id: Arc::new(RwLock::new(None)),
            stream_cache: Arc::new(RwLock::new(HashMap::new())),
            negative_stream_cache: Arc::new(RwLock::new(HashMap::new())),
            response_cache: Arc::new(RwLock::new(HashMap::new())),
            cache_epoch: Arc::new(AtomicU64::new(1)),
            next_flight_id: Arc::new(AtomicU64::new(1)),
            in_flight: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    /// Returns a clone of the active [`reqwest::Client`] (including proxy configuration).
    pub async fn http_client(&self) -> reqwest::Client {
        self.client.read().await.clone()
    }

    /// Returns a snapshot of `(proxy_enabled, proxy_url)` from the shared settings lock.
    #[must_use]
    pub fn proxy_config_sync(&self) -> (bool, String) {
        self.settings
            .read()
            .map(|s| (s.proxy_enabled, s.proxy_url.clone()))
            .unwrap_or((false, String::new()))
    }

    /// Builds an HTTP/1.1-only proxy-configured [`reqwest::Client`] for media CDNs (such as
    /// `googlevideo.com`) whose HTTP/2 tunnels stall over some proxies.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if proxy configuration or client creation fails.
    pub fn build_http1_client(&self) -> Result<reqwest::Client, ScError> {
        let (proxy_enabled, proxy_url) = self
            .settings
            .read()
            .map(|s| (s.proxy_enabled, s.proxy_url.clone()))
            .unwrap_or((false, String::new()));
        let builder = reqwest::Client::builder()
            .user_agent(CHROME_USER_AGENT)
            .http1_only()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(20));
        configure_http_proxy(builder, proxy_enabled, &proxy_url)?
            .build()
            .map_err(|e| {
                ScError::Network(format!(
                    "failed to build http1 client: {}",
                    redact_credentials_in_text(&e.to_string())
                ))
            })
    }

    /// Returns the monotonic cache generation counter.
    #[must_use]
    pub fn cache_epoch(&self) -> u64 {
        self.cache_epoch.load(Ordering::Acquire)
    }

    /// Rebuilds the underlying HTTP client with updated proxy settings and bumps `cache_epoch`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if `proxy_url` is invalid or client creation fails.
    pub async fn rebuild_client(&self, proxy_enabled: bool, proxy_url: &str) -> Result<(), ScError> {
        let new_client = build_http_client(proxy_enabled, proxy_url)?;
        {
            let mut guard = self.client.write().await;
            *guard = new_client;
        }
        self.clear_all_caches();
        tracing::info!(
            proxy_enabled,
            "rebuilt soundcloud http client"
        );
        Ok(())
    }

    /// Clears all in-memory caches and advances `cache_epoch`.
    pub fn clear_all_caches(&self) {
        self.cache_epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.cached_client_id.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.cached_user_id.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.stream_cache.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.negative_stream_cache.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.response_cache.write() {
            guard.clear();
        }
    }

    /// Clears user-scoped caches and advances `cache_epoch`.
    pub fn clear_user_cache(&self) {
        self.cache_epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.cached_user_id.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.response_cache.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.stream_cache.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.negative_stream_cache.write() {
            guard.clear();
        }
    }

    /// Removes one track or all entries from the positive stream cache only.
    pub fn clear_stream_cache(&self, track_id: Option<u64>) {
        if let Ok(mut guard) = self.stream_cache.write() {
            if let Some(id) = track_id {
                guard.remove(&id);
            } else {
                guard.clear();
            }
        }
    }

    /// Clears the short-lived API response cache.
    pub fn invalidate_response_cache(&self) {
        self.cache_epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.response_cache.write() {
            guard.clear();
        }
    }

    fn apply_browser_headers(
        &self,
        req: reqwest::RequestBuilder,
        oauth_token: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let mut r = req
            .header(reqwest::header::USER_AGENT, CHROME_USER_AGENT)
            .header(reqwest::header::ORIGIN, "https://soundcloud.com")
            .header(reqwest::header::REFERER, "https://soundcloud.com/")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/javascript, */*; q=0.01",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-site");

        if let Some(token) = oauth_token
            && !token.is_empty()
        {
            r = r.header(reqwest::header::AUTHORIZATION, format!("OAuth {token}"));
        }

        if let Ok(guard) = self.settings.read()
            && let Some(ref dd) = guard.datadome_cookie
        {
            let clean = crate::settings::normalize_datadome_cookie(dd);
            if !clean.is_empty() {
                r = r.header(reqwest::header::COOKIE, format!("datadome={clean}"));
            }
        }

        r
    }

    async fn capture_rotated_datadome(&self, headers: &reqwest::header::HeaderMap) {
        let Some(fresh) = extract_datadome_set_cookie(headers) else {
            return;
        };
        let unchanged = self
            .settings
            .read()
            .ok()
            .is_some_and(|g| g.datadome_cookie.as_deref() == Some(fresh.as_str()));
        if unchanged {
            return;
        }
        // Serialize rotations so an older disk write cannot finish after a newer one.
        let _save = self.cookie_save.lock().await;
        let snapshot = self.settings.write().ok().and_then(|mut guard| {
            if guard.datadome_cookie.as_deref() == Some(fresh.as_str()) {
                return None;
            }
            guard.datadome_cookie = Some(fresh);
            Some(guard.clone())
        });
        let Some(to_save) = snapshot else {
            return;
        };
        if let Some(path) = self.settings_path.clone()
            && AppSettings::save_to_path_async(path, to_save).await.is_err()
        {
            tracing::warn!("could not persist rotated SoundCloud cookie");
        }
    }

    /// Returns the cached `client_id`, extracts a fresh one if missing, or falls back to a default.
    pub async fn get_client_id(&self) -> String {
        if let Ok(guard) = self.cached_client_id.read()
            && let Some(ref id) = *guard
            && !id.is_empty()
        {
            tracing::info!(len = id.len(), "reusing in-memory cached client_id");
            return id.clone();
        }
        if let Ok(guard) = self.settings.read()
            && let Some(ref id) = guard.cached_client_id
            && !id.is_empty()
        {
            if let Ok(mut c_guard) = self.cached_client_id.write() {
                *c_guard = Some(id.clone());
            }
            tracing::info!(len = id.len(), "reusing persisted cached client_id");
            return id.clone();
        }
        match self.extract_client_id().await {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!(error = %e, "client_id extraction failed; using fallback");
                FALLBACK_CLIENT_ID.to_string()
            }
        }
    }

    /// Scrapes `soundcloud.com` assets in reverse order to extract a live `client_id`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, DataDome, limit, or parsing failure.
    pub async fn extract_client_id(&self) -> Result<String, ScError> {
        let client = self.http_client().await;
        let epoch = self.cache_epoch();
        let mut page_req = client
            .get("https://soundcloud.com")
            .header(reqwest::header::USER_AGENT, CHROME_USER_AGENT)
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        if let Ok(guard) = self.settings.read()
            && let Some(ref dd) = guard.datadome_cookie
        {
            let clean = crate::settings::normalize_datadome_cookie(dd);
            if !clean.is_empty() {
                page_req = page_req.header(reqwest::header::COOKIE, format!("datadome={clean}"));
            }
        }
        let resp = page_req
            .send()
            .await
            .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?;

        self.capture_rotated_datadome(resp.headers()).await;
        let status = resp.status();
        let ct = content_type_header(resp.headers());
        let has_dd = has_datadome_headers(resp.headers());
        let html = read_response_text_bounded(resp, MAX_HTML_RESPONSE_BYTES).await?;
        if is_datadome_response(status, ct.as_deref(), has_dd, &html) {
            tracing::warn!(
                status = status.as_u16(),
                content_type = ct.as_deref().unwrap_or(""),
                "datadome challenge while fetching soundcloud.com"
            );
            return Err(make_datadome_error(
                &html,
                "datadome challenge while fetching soundcloud.com".to_string(),
            ));
        }

        let script_urls = extract_script_urls(&html);
        if script_urls.is_empty() {
            tracing::warn!(
                status = status.as_u16(),
                content_type = ct.as_deref().unwrap_or(""),
                body_len = html.len(),
                "no asset script tags found in soundcloud.com html"
            );
            return Err(ScError::Parse("no asset script tags found in html".to_string()));
        }

        let mut seen = HashSet::new();
        let mut unique_urls = Vec::new();
        for url in script_urls {
            if seen.insert(url.clone()) {
                unique_urls.push(url);
            }
        }
        unique_urls.reverse();

        for script_url in unique_urls {
            let Ok(resp) = client
                .get(&script_url)
                .header(reqwest::header::USER_AGENT, CHROME_USER_AGENT)
                .send()
                .await
            else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(js) = read_response_text_bounded(resp, MAX_HTML_RESPONSE_BYTES).await else {
                continue;
            };
            let js_len = js.len();
            if let Some(client_id) = extract_client_id_from_js(&js) {
                if self.cache_epoch() == epoch {
                    if let Ok(mut guard) = self.cached_client_id.write() {
                        *guard = Some(client_id.clone());
                    }
                    if let Ok(mut ts) = self.last_client_id_refresh.lock() {
                        *ts = Some(Instant::now());
                    }
                    let snapshot = self.settings.write().ok().map(|mut lock| {
                        lock.cached_client_id = Some(client_id.clone());
                        lock.clone()
                    });
                    if let (Some(path), Some(to_save)) = (self.settings_path.clone(), snapshot) {
                        let _ = AppSettings::save_to_path_async(path, to_save).await;
                    }
                }
                let asset_name = script_url.rsplit('/').next().unwrap_or("asset.js");
                tracing::info!(
                    asset = asset_name,
                    js_bytes = js_len,
                    cid_len = client_id.len(),
                    "extracted fresh soundcloud client_id"
                );
                return Ok(client_id);
            }
        }

        Err(ScError::Parse("could not find client_id in asset scripts".to_string()))
    }

    /// Force-refreshes the SoundCloud `client_id`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if extraction fails.
    pub async fn refresh_client_id(&self) -> Result<String, ScError> {
        self.extract_client_id().await
    }

    async fn execute_api_request(
        &self,
        method: reqwest::Method,
        endpoint: &str,
        query_params: &[(&str, &str)],
        body: Option<serde_json::Value>,
        oauth_token: Option<&str>,
    ) -> Result<reqwest::Response, ScError> {
        self.execute_api_request_opts(method, endpoint, query_params, body, oauth_token, false)
            .await
    }

    async fn execute_api_request_opts(
        &self,
        method: reqwest::Method,
        endpoint: &str,
        query_params: &[(&str, &str)],
        body: Option<serde_json::Value>,
        oauth_token: Option<&str>,
        allow_guest_fallback: bool,
    ) -> Result<reqwest::Response, ScError> {
        let mut client_id = self.get_client_id().await;
        let client = self.http_client().await;
        let mut current_token = oauth_token;
        let mut refreshed_client_id = false;
        let mut retried_guest = false;
        let mut retried_network = false;

        // Bounded loop: at most 1 client_id refresh, 1 guest fallback, and 1 transient network retry.
        for _ in 0..4 {
            let mut req = client.request(method.clone(), endpoint);
            if !endpoint.contains("client_id=") {
                req = req.query(&[("client_id", client_id.as_str())]);
            }
            if !query_params.is_empty() {
                req = req.query(query_params);
            }
            req = self.apply_browser_headers(req, current_token);

            if let Some(ref b) = body {
                req = req.header(reqwest::header::CONTENT_TYPE, "application/json");
                req = req.json(b);
            }

            match req.send().await {
                Ok(resp) => {
                    self.capture_rotated_datadome(resp.headers()).await;
                    let status = resp.status();
                    if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                        return Err(ScError::ProxyAuthRequired(
                            "proxy rejected request (http 407)".to_string(),
                        ));
                    }
                    if (status == reqwest::StatusCode::UNAUTHORIZED
                        || status == reqwest::StatusCode::FORBIDDEN)
                        && !refreshed_client_id
                        && !has_datadome_headers(resp.headers())
                    {
                        refreshed_client_id = true;
                        let recently_refreshed = self
                            .last_client_id_refresh
                            .lock()
                            .ok()
                            .and_then(|g| *g)
                            .is_some_and(|t| t.elapsed() < CLIENT_ID_REFRESH_COOLDOWN);
                        if !recently_refreshed {
                            tracing::info!(
                                status = status.as_u16(),
                                "soundcloud returned 401/403; refreshing client_id once"
                            );
                            if let Ok(new_id) = self.refresh_client_id().await {
                                client_id = new_id;
                                continue;
                            }
                        } else {
                            tracing::debug!(
                                status = status.as_u16(),
                                "skipping client_id refresh (fresh within cooldown)"
                            );
                        }
                    }
                    if status == reqwest::StatusCode::UNAUTHORIZED
                        && allow_guest_fallback
                        && current_token.is_some()
                        && !retried_guest
                    {
                        retried_guest = true;
                        current_token = None;
                        tracing::info!(
                            "public endpoint returned http 401 with oauth_token; retrying once as guest"
                        );
                        continue;
                    }
                    return Ok(resp);
                }
                Err(e) => {
                    if !retried_network {
                        retried_network = true;
                        continue;
                    }
                    return Err(ScError::Network(redact_credentials_in_text(&e.to_string())));
                }
            }
        }

        Err(ScError::Network("soundcloud api request failed after retry".to_string()))
    }

    async fn read_json_checked(
        resp: reqwest::Response,
        action: &str,
    ) -> Result<serde_json::Value, ScError> {
        let status = resp.status();
        let ct = content_type_header(resp.headers());
        let has_dd = has_datadome_headers(resp.headers());
        let text = read_response_text_bounded(resp, MAX_API_RESPONSE_BYTES).await?;

        if is_datadome_response(status, ct.as_deref(), has_dd, &text) {
            return Err(make_datadome_error(
                &text,
                format!("datadome challenge on {action} (http {})", status.as_u16()),
            ));
        }
        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return Err(ScError::ProxyAuthRequired(format!(
                "proxy authentication required on {action}"
            )));
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(ScError::RateLimited(format!(
                "rate limited on {action}"
            )));
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(ScError::NotFound(format!("{action} returned http 404")));
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ScError::Unauthorized(format!(
                "{action} returned http 401"
            )));
        }
        if !status.is_success() && status != reqwest::StatusCode::NO_CONTENT {
            let snippet: String = text.chars().take(300).collect();
            return Err(ScError::Http {
                status: status.as_u16(),
                message: redact_credentials_in_text(&snippet),
            });
        }
        if is_html_body(ct.as_deref(), &text) {
            return Err(ScError::Parse(format!(
                "{action} returned unexpected html instead of json"
            )));
        }
        if text.trim().is_empty() {
            return Ok(serde_json::json!({}));
        }
        serde_json::from_str(&text)
            .map_err(|e| ScError::Parse(format!("failed to parse {action} json: {e}")))
    }

    async fn fetch_exit_ip_with_client(
        client: &reqwest::Client,
    ) -> Result<(String, String, String), ScError> {
        let resp = client
            .get("http://ip-api.com/json")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| {
                if e.status() == Some(reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED) {
                    return ScError::ProxyAuthRequired("http 407".to_string());
                }
                ScError::Network(redact_credentials_in_text(&e.to_string()))
            })?;

        let status = resp.status();
        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return Err(ScError::ProxyAuthRequired("http 407".to_string()));
        }
        if !status.is_success() {
            return Err(ScError::Http {
                status: status.as_u16(),
                message: "ip check service returned error".to_string(),
            });
        }
        let body = read_response_bytes_bounded(resp, 64 * 1024).await?;
        let json: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| ScError::Parse(format!("failed to parse ip check json: {e}")))?;
        let ip = json
            .get("query")
            .and_then(|q| q.as_str())
            .unwrap_or("unknown")
            .to_string();
        let country = json
            .get("country")
            .and_then(|c| c.as_str())
            .unwrap_or("unknown")
            .to_string();
        let code = json
            .get("countryCode")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        Ok((ip, country, code))
    }

    /// Tests a candidate proxy URL (or the current client when `None`) strictly through that
    /// candidate client across exit-IP, SoundCloud API resolve, and CDN media byte fetch.
    pub async fn test_proxy(&self, proxy_url: Option<&str>) -> ProxyTestDetails {
        let direct_ip = match reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
        {
            Ok(dc) => match dc.get("https://api.ipify.org").send().await {
                Ok(resp) if resp.status().is_success() => read_response_text_bounded(resp, 1024)
                    .await
                    .ok()
                    .map(|s| s.trim().to_string()),
                _ => None,
            },
            Err(_) => None,
        };

        let candidate_client = match proxy_url {
            Some(raw) => match build_http_client(true, raw) {
                Ok(c) => c,
                Err(e) => {
                    let msg = redact_credentials_in_text(&e.to_string());
                    return ProxyTestDetails {
                        success: false,
                        direct_ip,
                        exit_ip: None,
                        country: None,
                        step1_ip_status: format!("failed to configure proxy client: {msg}"),
                        step2_resolve_status: "Skipped".to_string(),
                        step3_media_status: "Skipped".to_string(),
                        bytes_received: 0,
                        error: Some(msg),
                    };
                }
            },
            None => self.http_client().await,
        };

        let (exit_ip, country, step1_status) = match Self::fetch_exit_ip_with_client(&candidate_client).await {
            Ok((ip, c, code)) => (
                Some(ip.clone()),
                Some(format!("{c} ({code})")),
                format!("HTTP 200 OK (Exit IP: {ip}, Country: {c})"),
            ),
            Err(e) => {
                let safe_err = redact_credentials_in_text(&e.to_string());
                return ProxyTestDetails {
                    success: false,
                    direct_ip,
                    exit_ip: None,
                    country: None,
                    step1_ip_status: format!("Failed: {safe_err}"),
                    step2_resolve_status: "Skipped".to_string(),
                    step3_media_status: "Skipped".to_string(),
                    bytes_received: 0,
                    error: Some(safe_err),
                };
            }
        };

        // Run resolution on an isolated client so global caches and HTTP client are untouched.
        let isolated_settings = Arc::new(RwLock::new(AppSettings {
            proxy_enabled: false,
            cached_client_id: self
                .cached_client_id
                .read()
                .ok()
                .and_then(|g| g.clone()),
            datadome_cookie: self
                .settings
                .read()
                .ok()
                .and_then(|s| s.datadome_cookie.clone()),
            ..Default::default()
        }));
        let isolated_sc = Self::from_client(isolated_settings, None, candidate_client.clone());

        let resolved = match isolated_sc.resolve_stream(PROXY_TEST_TRACK_ID, None).await {
            Ok(r) => r,
            Err(e) => {
                let safe_err = redact_credentials_in_text(&e.to_string());
                return ProxyTestDetails {
                    success: false,
                    direct_ip,
                    exit_ip,
                    country,
                    step1_ip_status: step1_status,
                    step2_resolve_status: format!("Resolution failed: {safe_err}"),
                    step3_media_status: "Skipped".to_string(),
                    bytes_received: 0,
                    error: Some(safe_err),
                };
            }
        };

        let (media_url, proto_label) = match &resolved {
            ResolvedStream::ProgressiveMp3 { url, .. } => (url.as_str(), "progressive_mp3"),
            ResolvedStream::HlsMp3 { playlist_url, .. } => (playlist_url.as_str(), "hls_mp3"),
            ResolvedStream::HlsAacFmp4 { playlist_url, .. } => {
                (playlist_url.as_str(), "hls_aac_fmp4")
            }
            ResolvedStream::DrmProtected { reason, .. } => {
                return ProxyTestDetails {
                    success: true,
                    direct_ip,
                    exit_ip,
                    country,
                    step1_ip_status: step1_status,
                    step2_resolve_status: format!("HTTP 200 OK (drm_protected: {reason})"),
                    step3_media_status: "Skipped (DRM test track)".to_string(),
                    bytes_received: 0,
                    error: None,
                };
            }
        };
        let step2_status = format!("HTTP 200 OK (protocol: {proto_label})");

        let media_resp = candidate_client
            .get(media_url)
            .header(reqwest::header::RANGE, "bytes=0-1023")
            .header(reqwest::header::USER_AGENT, CHROME_USER_AGENT)
            .timeout(Duration::from_secs(10))
            .send()
            .await;

        match media_resp {
            Ok(resp) => {
                let status = resp.status();
                let bytes = read_response_bytes_bounded(resp, 64 * 1024)
                    .await
                    .unwrap_or_default();
                let byte_count = bytes.len();
                let ok = (status.is_success() || status == reqwest::StatusCode::PARTIAL_CONTENT)
                    && byte_count > 0;
                ProxyTestDetails {
                    success: ok,
                    direct_ip,
                    exit_ip,
                    country,
                    step1_ip_status: step1_status,
                    step2_resolve_status: step2_status,
                    step3_media_status: format!(
                        "HTTP {} ({byte_count} bytes via candidate client)",
                        status.as_u16()
                    ),
                    bytes_received: byte_count,
                    error: if ok {
                        None
                    } else {
                        Some("received 0 bytes from media fetch".to_string())
                    },
                }
            }
            Err(e) => {
                let safe_err = redact_credentials_in_text(&e.to_string());
                ProxyTestDetails {
                    success: false,
                    direct_ip,
                    exit_ip,
                    country,
                    step1_ip_status: step1_status,
                    step2_resolve_status: step2_status,
                    step3_media_status: format!("Fetch error: {safe_err}"),
                    bytes_received: 0,
                    error: Some(safe_err),
                }
            }
        }
    }

    /// Resolves and caches the numeric user ID for `oauth_token`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if `/me` fails or omits `id`.
    pub async fn get_cached_or_fetch_user_id(&self, oauth_token: &str) -> Result<u64, ScError> {
        if let Ok(guard) = self.cached_user_id.read()
            && let Some((ref tok, uid)) = *guard
            && tok == oauth_token
        {
            return Ok(uid);
        }

        let me = self.get_me(oauth_token).await?;
        let uid = me
            .get("id")
            .and_then(|i| i.as_u64())
            .ok_or_else(|| ScError::Parse("failed to extract user id from /me".to_string()))?;

        if let Ok(mut guard) = self.cached_user_id.write() {
            *guard = Some((oauth_token.to_string(), uid));
        }
        Ok(uid)
    }

    /// Fetches SoundCloud discover mixed selections, falling back to top track search.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, DataDome, limit, or JSON parsing errors.
    pub async fn get_discover(
        &self,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let epoch = self.cache_epoch();
        let cache_key = format!("discover:{epoch}:{}", hash_optional_token(oauth_token));
        if let Ok(guard) = self.response_cache.read()
            && let Some((val, ts)) = guard.get(&cache_key)
            && ts.elapsed() < RESPONSE_CACHE_TTL
        {
            return Ok(val.clone());
        }

        let resp = self
            .execute_api_request_opts(
                reqwest::Method::GET,
                "https://api-v2.soundcloud.com/mixed-selections",
                &[("limit", "10")],
                None,
                oauth_token,
                true,
            )
            .await?;

        let result_json = if resp.status().is_success() {
            let mut json = Self::read_json_checked(resp, "discover").await?;
            dedupe_discover_sections(&mut json);
            json
        } else {
            let fallback_resp = self
                .execute_api_request_opts(
                    reqwest::Method::GET,
                    "https://api-v2.soundcloud.com/search/tracks",
                    &[("q", "top"), ("limit", "20")],
                    None,
                    oauth_token,
                    true,
                )
                .await?;
            let mut fallback_json = Self::read_json_checked(fallback_resp, "discover_fallback").await?;
            if let Some(collection) = fallback_json
                .get_mut("collection")
                .and_then(|c| c.as_array_mut())
            {
                for item in collection {
                    apply_playlist_artwork_fallback(item);
                }
            }
            fallback_json
        };

        if self.cache_epoch() == epoch
            && let Ok(mut guard) = self.response_cache.write()
        {
            insert_bounded_ttl_cache(
                &mut guard,
                cache_key,
                result_json.clone(),
                RESPONSE_CACHE_TTL,
                RESPONSE_CACHE_MAX_ENTRIES,
            );
        }
        Ok(result_json)
    }

    /// Fetches a page of the authenticated user's home stream feed.
    ///
    /// When `next_href` is `Some`, its URL is validated to ensure it points strictly to
    /// `https://api-v2.soundcloud.com` without embedded userinfo before sending the `OAuth` header.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on invalid `next_href`, network, DataDome, HTTP, or JSON errors.
    pub async fn get_stream_page(
        &self,
        oauth_token: &str,
        next_href: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let epoch = self.cache_epoch();
        let (endpoint, query_params, cache_key_opt): (String, &[(&str, &str)], Option<String>) =
            match next_href.map(str::trim).filter(|s| !s.is_empty()) {
                None => (
                    "https://api-v2.soundcloud.com/stream".to_string(),
                    &[("limit", "25")],
                    Some(format!(
                        "stream:{epoch}:{}",
                        hash_optional_token(Some(oauth_token))
                    )),
                ),
                Some(raw_next) => {
                    let safe_url = validate_api_v2_url(raw_next)?;
                    (safe_url, &[], None)
                }
            };

        if let Some(ref cache_key) = cache_key_opt
            && let Ok(guard) = self.response_cache.read()
            && let Some((val, ts)) = guard.get(cache_key)
            && ts.elapsed() < RESPONSE_CACHE_TTL
        {
            return Ok(val.clone());
        }

        let resp = self
            .execute_api_request(
                reqwest::Method::GET,
                &endpoint,
                query_params,
                None,
                Some(oauth_token),
            )
            .await?;
        let json = Self::read_json_checked(resp, "stream").await?;

        if let Some(cache_key) = cache_key_opt
            && self.cache_epoch() == epoch
            && let Ok(mut guard) = self.response_cache.write()
        {
            insert_bounded_ttl_cache(
                &mut guard,
                cache_key,
                json.clone(),
                RESPONSE_CACHE_TTL,
                RESPONSE_CACHE_MAX_ENTRIES,
            );
        }
        Ok(json)
    }

    /// Searches SoundCloud for tracks, playlists, users, or all three concurrently.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on request or parsing errors for single-kind searches.
    pub async fn search(
        &self,
        query: &str,
        kind: Option<&str>,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        match kind.unwrap_or("all") {
            "tracks" => {
                let resp = self
                    .execute_api_request_opts(
                        reqwest::Method::GET,
                        "https://api-v2.soundcloud.com/search/tracks",
                        &[("q", query), ("limit", "30")],
                        None,
                        oauth_token,
                        true,
                    )
                    .await?;
                Self::read_json_checked(resp, "search_tracks").await
            }
            "playlists" => {
                let resp = self
                    .execute_api_request_opts(
                        reqwest::Method::GET,
                        "https://api-v2.soundcloud.com/search/playlists",
                        &[("q", query), ("limit", "30")],
                        None,
                        oauth_token,
                        true,
                    )
                    .await?;
                Self::read_json_checked(resp, "search_playlists").await
            }
            "users" => {
                let resp = self
                    .execute_api_request_opts(
                        reqwest::Method::GET,
                        "https://api-v2.soundcloud.com/search/users",
                        &[("q", query), ("limit", "30")],
                        None,
                        oauth_token,
                        true,
                    )
                    .await?;
                Self::read_json_checked(resp, "search_users").await
            }
            _ => {
                let tracks_params = [("q", query), ("limit", "20")];
                let playlists_params = [("q", query), ("limit", "10")];
                let users_params = [("q", query), ("limit", "10")];

                let (tracks_res, playlists_res, users_res) = tokio::join!(
                    self.execute_api_request_opts(
                        reqwest::Method::GET,
                        "https://api-v2.soundcloud.com/search/tracks",
                        &tracks_params,
                        None,
                        oauth_token,
                        true,
                    ),
                    self.execute_api_request_opts(
                        reqwest::Method::GET,
                        "https://api-v2.soundcloud.com/search/playlists",
                        &playlists_params,
                        None,
                        oauth_token,
                        true,
                    ),
                    self.execute_api_request_opts(
                        reqwest::Method::GET,
                        "https://api-v2.soundcloud.com/search/users",
                        &users_params,
                        None,
                        oauth_token,
                        true,
                    ),
                );

                let tracks_val = match tracks_res {
                    Ok(r) => Self::read_json_checked(r, "search_tracks")
                        .await
                        .unwrap_or_else(|_| serde_json::json!({ "collection": [] })),
                    Err(_) => serde_json::json!({ "collection": [] }),
                };
                let playlists_val = match playlists_res {
                    Ok(r) => Self::read_json_checked(r, "search_playlists")
                        .await
                        .unwrap_or_else(|_| serde_json::json!({ "collection": [] })),
                    Err(_) => serde_json::json!({ "collection": [] }),
                };
                let users_val = match users_res {
                    Ok(r) => Self::read_json_checked(r, "search_users")
                        .await
                        .unwrap_or_else(|_| serde_json::json!({ "collection": [] })),
                    Err(_) => serde_json::json!({ "collection": [] }),
                };

                Ok(serde_json::json!({
                    "tracks": tracks_val.get("collection").cloned().unwrap_or_else(|| serde_json::json!([])),
                    "playlists": playlists_val.get("collection").cloned().unwrap_or_else(|| serde_json::json!([])),
                    "users": users_val.get("collection").cloned().unwrap_or_else(|| serde_json::json!([])),
                }))
            }
        }
    }

    async fn fetch_paginated_collection(
        &self,
        initial_url: &str,
        max_pages: usize,
        oauth_token: Option<&str>,
    ) -> Vec<serde_json::Value> {
        self.fetch_paginated_collection_opts(initial_url, max_pages, oauth_token, false)
            .await
    }

    async fn fetch_paginated_collection_opts(
        &self,
        initial_url: &str,
        max_pages: usize,
        oauth_token: Option<&str>,
        allow_guest_fallback: bool,
    ) -> Vec<serde_json::Value> {
        let mut results = Vec::new();
        let mut next_url = Some(initial_url.to_string());
        let mut pages = 0;

        while let Some(current_url) = next_url {
            if pages >= max_pages {
                break;
            }
            pages += 1;

            let resp = match self
                .execute_api_request_opts(
                    reqwest::Method::GET,
                    &current_url,
                    &[],
                    None,
                    oauth_token,
                    allow_guest_fallback,
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(page = pages, error = %e, "paginated fetch failed");
                    break;
                }
            };

            let json = match Self::read_json_checked(resp, "paginated_collection").await {
                Ok(j) => j,
                Err(e) => {
                    tracing::warn!(page = pages, error = %e, "paginated json rejected");
                    break;
                }
            };

            let items_opt = json
                .get("collection")
                .and_then(|c| c.as_array())
                .or_else(|| json.as_array());

            if let Some(items) = items_opt {
                for item in items {
                    let obj = item
                        .get("playlist")
                        .filter(|p| p.is_object())
                        .or_else(|| item.get("track").filter(|t| t.is_object()))
                        .unwrap_or(item);
                    if obj.is_object() {
                        results.push(obj.clone());
                    }
                }
            }

            next_url = json
                .get("next_href")
                .and_then(|n| n.as_str())
                .filter(|s| !s.is_empty())
                .and_then(|s| match validate_api_v2_url(s) {
                    Ok(safe) => Some(safe),
                    Err(e) => {
                        tracing::warn!(error = %e, "ignoring untrusted next_href");
                        None
                    }
                });
        }

        results
    }

    /// Fetches tracks uploaded by `user_id`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, HTTP, DataDome, or parsing errors.
    pub async fn get_user_tracks(
        &self,
        user_id: u64,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let url = format!("https://api-v2.soundcloud.com/users/{user_id}/tracks");
        let resp = self
            .execute_api_request(
                reqwest::Method::GET,
                &url,
                &[("limit", "50"), ("linked_partitioning", "1")],
                None,
                oauth_token,
            )
            .await?;
        Self::read_json_checked(resp, "get_user_tracks").await
    }

    /// Fetches liked tracks, created playlists, and liked playlists concurrently with full
    /// `next_href` pagination.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] only if internal serialization fails (individual pagination errors
    /// truncate cleanly while returning collected entries).
    pub async fn get_library(
        &self,
        user_id: u64,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let epoch = self.cache_epoch();
        let cache_key = format!("library:{epoch}:{user_id}:{}", hash_optional_token(oauth_token));
        if let Ok(guard) = self.response_cache.read()
            && let Some((val, ts)) = guard.get(&cache_key)
            && ts.elapsed() < RESPONSE_CACHE_TTL
        {
            return Ok(val.clone());
        }

        let likes_url = format!(
            "https://api-v2.soundcloud.com/users/{user_id}/track_likes?limit=200&linked_partitioning=1"
        );
        let created_url = format!(
            "https://api-v2.soundcloud.com/users/{user_id}/playlists_without_albums?limit=200&linked_partitioning=1"
        );
        let liked_pls_url = format!(
            "https://api-v2.soundcloud.com/users/{user_id}/playlist_likes?limit=200&linked_partitioning=1"
        );

        let (likes, created_pls, liked_pls) = tokio::join!(
            self.fetch_paginated_collection(&likes_url, LIBRARY_MAX_PAGES, oauth_token),
            self.fetch_paginated_collection(&created_url, LIBRARY_MAX_PAGES, oauth_token),
            self.fetch_paginated_collection(&liked_pls_url, LIBRARY_MAX_PAGES, oauth_token),
        );

        let mut all_playlists = Vec::new();
        let mut seen_keys = HashSet::new();
        for mut pl in created_pls.into_iter().chain(liked_pls) {
            let dedup_key = pl
                .get("id")
                .and_then(|i| i.as_u64())
                .filter(|&id| id > 0)
                .map(|id| format!("id:{id}"))
                .or_else(|| {
                    pl.get("urn")
                        .and_then(|u| u.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|u| format!("urn:{u}"))
                });
            if let Some(key) = dedup_key
                && seen_keys.insert(key)
            {
                apply_playlist_artwork_fallback(&mut pl);
                all_playlists.push(pl);
            }
        }

        let res = serde_json::json!({
            "likes": likes,
            "playlists": all_playlists,
        });

        if self.cache_epoch() == epoch
            && let Ok(mut guard) = self.response_cache.write()
        {
            insert_bounded_ttl_cache(
                &mut guard,
                cache_key,
                res.clone(),
                RESPONSE_CACHE_TTL,
                RESPONSE_CACHE_MAX_ENTRIES,
            );
        }
        Ok(res)
    }

    /// Fetches a playlist or `system-playlists` URN and hydrates stub tracks in parallel 50-track batches.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if the playlist request or JSON parsing fails.
    pub async fn get_playlist(
        &self,
        id_or_urn: &str,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let trimmed = id_or_urn.trim();
        let is_system_or_urn =
            trimmed.starts_with("soundcloud:system-playlists:") || trimmed.parse::<u64>().is_err();

        let (url, rep_params): (String, &[(&str, &str)]) = if is_system_or_urn {
            let encoded = encode_path_segment(trimmed);
            (
                format!("https://api-v2.soundcloud.com/system-playlists/{encoded}"),
                &[],
            )
        } else {
            (
                format!("https://api-v2.soundcloud.com/playlists/{trimmed}"),
                &[("representation", "full")],
            )
        };

        let resp = self
            .execute_api_request_opts(
                reqwest::Method::GET,
                &url,
                rep_params,
                None,
                oauth_token,
                true,
            )
            .await?;
        let mut playlist_json = Self::read_json_checked(resp, "get_playlist").await?;

        if let Some(tracks) = playlist_json.get_mut("tracks").and_then(|t| t.as_array_mut()) {
            let stub_ids: Vec<u64> = tracks
                .iter()
                .filter_map(|item| {
                    let has_title = item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.is_empty());
                    let has_media = item
                        .get("media")
                        .and_then(|m| m.get("transcodings"))
                        .and_then(|t| t.as_array())
                        .is_some_and(|arr| !arr.is_empty());
                    let has_auth = item
                        .get("track_authorization")
                        .and_then(|a| a.as_str())
                        .is_some_and(|s| !s.is_empty());
                    if !has_title || !has_media || !has_auth {
                        item.get("id").and_then(|i| i.as_u64())
                    } else {
                        None
                    }
                })
                .collect();

            if !stub_ids.is_empty() {
                let chunks: Vec<String> = stub_ids
                    .chunks(50)
                    .map(|c| {
                        c.iter()
                            .map(u64::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .collect();

                let token_owned = oauth_token.map(str::to_owned);
                let batches: Vec<Vec<serde_json::Value>> = futures::stream::iter(chunks)
                    .map(|ids_str| {
                        let client = self.clone();
                        let tok = token_owned.clone();
                        async move {
                            let params = [("ids", ids_str.as_str())];
                            let Ok(resp) = client
                                .execute_api_request_opts(
                                    reqwest::Method::GET,
                                    "https://api-v2.soundcloud.com/tracks",
                                    &params,
                                    None,
                                    tok.as_deref(),
                                    true,
                                )
                                .await
                            else {
                                return Vec::new();
                            };
                            match Self::read_json_checked(resp, "hydrate_tracks").await {
                                Ok(serde_json::Value::Array(items)) => items,
                                _ => Vec::new(),
                            }
                        }
                    })
                    .buffer_unordered(HYDRATE_CONCURRENCY)
                    .collect()
                    .await;

                let mut hydrated_map = HashMap::new();
                for batch in batches {
                    for track in batch {
                        if let Some(id) = track.get("id").and_then(|i| i.as_u64()) {
                            hydrated_map.insert(id, track);
                        }
                    }
                }

                for slot in tracks.iter_mut() {
                    if let Some(id) = slot.get("id").and_then(|i| i.as_u64())
                        && let Some(full) = hydrated_map.get(&id)
                    {
                        *slot = full.clone();
                    }
                }
            }
        }

        apply_playlist_artwork_fallback(&mut playlist_json);
        Ok(playlist_json)
    }

    /// Fetches a single track metadata object by numeric ID.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on request, DataDome, HTTP, or JSON errors.
    pub async fn get_track(
        &self,
        track_id: u64,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let url = format!("https://api-v2.soundcloud.com/tracks/{track_id}");
        let resp = self
            .execute_api_request_opts(reqwest::Method::GET, &url, &[], None, oauth_token, true)
            .await?;
        Self::read_json_checked(resp, "get_track").await
    }

    /// Fetches paginated track comments.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] only on unexpected errors (partial pagination returns collected comments).
    pub async fn get_track_comments(
        &self,
        track_id: i64,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        if track_id <= 0 {
            return Err(ScError::InvalidInput("invalid track id".to_string()));
        }
        let initial_url = format!(
            "https://api-v2.soundcloud.com/tracks/{track_id}/comments?limit=100&threaded=1&filter_replies=0&linked_partitioning=1"
        );
        let comments = self
            .fetch_paginated_collection_opts(&initial_url, 3, oauth_token, true)
            .await;
        Ok(serde_json::json!({ "collection": comments }))
    }

    async fn send_comment_form(
        &self,
        track_id: i64,
        form_fields: &[(&str, &str)],
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        let mut client_id = self.get_client_id().await;
        let client = self.http_client().await;
        let endpoint = format!("https://api-v2.soundcloud.com/tracks/{track_id}/comments");

        for attempt in 0..2 {
            let req = client
                .post(&endpoint)
                .query(&[("client_id", client_id.as_str())]);
            let req = self.apply_browser_headers(req, Some(oauth_token));
            let resp = req
                .form(form_fields)
                .send()
                .await
                .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?;

            self.capture_rotated_datadome(resp.headers()).await;
            let status = resp.status();
            let ct = content_type_header(resp.headers());
            let has_dd = has_datadome_headers(resp.headers());
            let text = read_response_text_bounded(resp, MAX_API_RESPONSE_BYTES).await?;

            if status.is_success() {
                if text.trim().is_empty() {
                    return Ok(serde_json::json!({}));
                }
                return serde_json::from_str(&text)
                    .map_err(|e| ScError::Parse(format!("failed to parse comment json: {e}")));
            }
            if is_datadome_response(status, ct.as_deref(), has_dd, &text) {
                return Err(make_datadome_error(
                    &text,
                    format!("datadome challenge on post_track_comment (http {})", status.as_u16()),
                ));
            }
            if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                return Err(ScError::ProxyAuthRequired("http 407 on comment post".to_string()));
            }
            if (status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN)
                && attempt == 0
                && let Ok(new_id) = self.refresh_client_id().await
            {
                client_id = new_id;
                continue;
            }
            let snippet: String = text.chars().take(300).collect();
            return Err(ScError::Http {
                status: status.as_u16(),
                message: redact_credentials_in_text(&snippet),
            });
        }

        Err(ScError::Network("post_track_comment failed after retry".to_string()))
    }

    /// Posts a comment using `application/x-www-form-urlencoded`, retrying flat fields on HTTP 400.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on empty body, DataDome challenge, HTTP, or network failure.
    pub async fn post_track_comment(
        &self,
        track_id: i64,
        body: &str,
        timestamp_ms: Option<i64>,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        let clean_body = body.trim();
        if clean_body.is_empty() {
            return Err(ScError::InvalidInput("comment cannot be empty".to_string()));
        }
        let ts_str = timestamp_ms.unwrap_or(0).max(0).to_string();
        let bracketed = [
            ("comment[body]", clean_body),
            ("comment[timestamp]", ts_str.as_str()),
        ];

        match self
            .send_comment_form(track_id, &bracketed, oauth_token)
            .await
        {
            Ok(val) => Ok(val),
            Err(ScError::Http { status: 400, .. }) => {
                let flat = [("body", clean_body), ("timestamp", ts_str.as_str())];
                self.send_comment_form(track_id, &flat, oauth_token).await
            }
            Err(e) => Err(e),
        }
    }

    /// Likes or unlikes a track and invalidates response caches on success.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on DataDome challenge, HTTP, or network failure.
    pub async fn toggle_like(
        &self,
        me_id: u64,
        track_id: u64,
        liked: bool,
        oauth_token: &str,
    ) -> Result<bool, ScError> {
        let url = format!("https://api-v2.soundcloud.com/users/{me_id}/track_likes/{track_id}");
        let (method, body) = if liked {
            (reqwest::Method::PUT, Some(serde_json::json!({})))
        } else {
            (reqwest::Method::DELETE, None)
        };
        let resp = self
            .execute_api_request(method, &url, &[], body, Some(oauth_token))
            .await?;
        let _ = Self::read_json_checked(resp, "toggle_like").await?;
        self.invalidate_response_cache();
        Ok(liked)
    }

    /// Fetches the ordered track IDs, including unhydrated stubs and duplicates.
    ///
    /// # Errors
    /// Fails if the authenticated response cannot account for every track.
    pub async fn playlist_track_ids(
        &self,
        playlist_id: i64,
        oauth_token: &str,
    ) -> Result<Vec<u64>, ScError> {
        if playlist_id <= 0 || oauth_token.trim().is_empty() {
            return Err(ScError::InvalidInput("missing playlist or login".into()));
        }
        let path = format!("/playlists/{playlist_id}");
        let mut url = format!("https://api-v2.soundcloud.com{path}");
        let mut params: &[(&str, &str)] = &[("representation", "full")];
        let mut list = PlaylistIds::default();
        let mut seen = HashSet::new();
        loop {
            let resp = self
                .execute_api_request(reqwest::Method::GET, &url, params, None, Some(oauth_token))
                .await?;
            let page = Self::read_json_checked(resp, "load_playlist_tracks").await?;
            if page.get("id").is_some_and(|id| id.as_i64() != Some(playlist_id)) {
                return Err(ScError::Parse("playlist id changed during edit".into()));
            }
            let Some(next) = list.append(&page)? else {
                return Ok(list.ids);
            };
            let valid_path = url::Url::parse(&next).is_ok_and(|u| {
                u.port().is_none() && (u.path() == path || u.path() == format!("{path}/tracks"))
            });
            if !valid_path || !seen.insert(next.clone()) || seen.len() > LIBRARY_MAX_PAGES {
                return Err(ScError::Parse("invalid playlist pagination".into()));
            }
            url = next;
            params = &[];
        }
    }

    /// Adds a track once to an owned playlist.
    ///
    /// # Errors
    /// Returns an error on an incomplete read or rejected update.
    pub async fn add_track_to_playlist(
        &self,
        playlist_id: i64,
        track_id: i64,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        self.edit_playlist(playlist_id, track_id, oauth_token, PlaylistChange::Add)
            .await
    }

    /// Clears membership by removing all occurrences of a track.
    ///
    /// # Errors
    /// Returns an error on an incomplete read or rejected update.
    pub async fn remove_track_from_playlist(
        &self,
        playlist_id: i64,
        track_id: i64,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        self.edit_playlist(playlist_id, track_id, oauth_token, PlaylistChange::RemoveAll)
            .await
    }

    /// Removes only the selected row, preserving any other copies.
    ///
    /// # Errors
    /// Also fails if the selected index no longer contains the expected track.
    pub async fn remove_playlist_row(
        &self,
        playlist_id: i64,
        track_id: i64,
        index: usize,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        self.edit_playlist(
            playlist_id,
            track_id,
            oauth_token,
            PlaylistChange::RemoveAt(index),
        )
        .await
    }

    async fn edit_playlist(
        &self,
        playlist_id: i64,
        track_id: i64,
        oauth_token: &str,
        change: PlaylistChange,
    ) -> Result<serde_json::Value, ScError> {
        if track_id <= 0 {
            return Err(ScError::InvalidInput("invalid track id".into()));
        }
        // Serialize read-modify-write pairs across clones of this client.
        let _edit = self.playlist_edit.lock().await;
        let mut ids = self.playlist_track_ids(playlist_id, oauth_token).await?;
        let updated = if change.apply(&mut ids, track_id as u64)? {
            let url = format!("https://api-v2.soundcloud.com/playlists/{playlist_id}");
            let payload = serde_json::json!({ "playlist": { "tracks": ids } });
            let resp = self
                .execute_api_request(reqwest::Method::PUT, &url, &[], Some(payload), Some(oauth_token))
                .await?;
            Self::read_json_checked(resp, "edit_playlist").await?
        } else {
            serde_json::Value::Null
        };
        self.invalidate_response_cache();
        Ok(updated)
    }

    /// Creates a new playlist with an optional initial track.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if `title` is empty or the API request fails.
    pub async fn create_playlist(
        &self,
        title: &str,
        is_public: bool,
        initial_track_id: Option<i64>,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        let tracks_vec: Vec<i64> = initial_track_id.into_iter().collect();
        self.create_playlist_with_tracks(title, is_public, &tracks_vec, oauth_token)
            .await
    }

    /// Creates a new SoundCloud playlist populated with `track_ids` (deduped, capped to 500 tracks).
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on validation, network, HTTP, DataDome, or parsing failure.
    pub async fn create_playlist_with_tracks(
        &self,
        title: &str,
        is_public: bool,
        track_ids: &[i64],
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err(ScError::InvalidInput("playlist title cannot be empty".to_string()));
        }
        let mut deduped: Vec<i64> = Vec::with_capacity(track_ids.len().min(500));
        let mut seen = HashSet::new();
        for &id in track_ids {
            if id > 0 && seen.insert(id) {
                deduped.push(id);
                if deduped.len() >= 500 {
                    break;
                }
            }
        }
        let payload = serde_json::json!({
            "playlist": {
                "title": clean_title,
                "sharing": if is_public { "public" } else { "private" },
                "tracks": deduped
            }
        });
        let resp = self
            .execute_api_request(
                reqwest::Method::POST,
                "https://api-v2.soundcloud.com/playlists",
                &[],
                Some(payload),
                Some(oauth_token),
            )
            .await?;
        let created = Self::read_json_checked(resp, "create_playlist").await?;
        self.invalidate_response_cache();
        Ok(created)
    }

    /// Fetches a user's profile, tracks, playlists, likes, and follow status concurrently.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if the core user profile request fails.
    pub async fn get_user_profile(
        &self,
        user_id: i64,
        oauth_token: Option<&str>,
    ) -> Result<serde_json::Value, ScError> {
        let user_url = format!("https://api-v2.soundcloud.com/users/{user_id}");
        let tracks_url = format!(
            "https://api-v2.soundcloud.com/users/{user_id}/tracks?limit=50&linked_partitioning=1"
        );
        let playlists_url = format!(
            "https://api-v2.soundcloud.com/users/{user_id}/playlists_without_albums?limit=50&linked_partitioning=1"
        );
        let likes_url = format!(
            "https://api-v2.soundcloud.com/users/{user_id}/track_likes?limit=50&linked_partitioning=1"
        );
        let following_url = format!("https://api-v2.soundcloud.com/me/followings/{user_id}");

        let follow_fut = async {
            if let Some(tok) = oauth_token {
                match self
                    .execute_api_request(reqwest::Method::GET, &following_url, &[], None, Some(tok))
                    .await
                {
                    Ok(r) => r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT,
                    Err(_) => false,
                }
            } else {
                false
            }
        };

        let (user_res, tracks, mut playlists, likes, is_following) = tokio::join!(
            self.execute_api_request_opts(
                reqwest::Method::GET,
                &user_url,
                &[],
                None,
                oauth_token,
                true,
            ),
            self.fetch_paginated_collection_opts(&tracks_url, 2, oauth_token, true),
            self.fetch_paginated_collection_opts(&playlists_url, 2, oauth_token, true),
            self.fetch_paginated_collection_opts(&likes_url, 2, oauth_token, true),
            follow_fut,
        );

        let user_json = Self::read_json_checked(user_res?, "get_user_profile").await?;
        for pl in &mut playlists {
            apply_playlist_artwork_fallback(pl);
        }

        Ok(serde_json::json!({
            "user": user_json,
            "tracks": tracks,
            "playlists": playlists,
            "likes": likes,
            "is_following": is_following,
        }))
    }

    /// Follows or unfollows a user.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on DataDome challenge, HTTP, or network failure.
    pub async fn toggle_follow(
        &self,
        user_id: i64,
        follow: bool,
        oauth_token: &str,
    ) -> Result<bool, ScError> {
        let url = format!("https://api-v2.soundcloud.com/me/followings/{user_id}");
        let (method, body) = if follow {
            (reqwest::Method::PUT, Some(serde_json::json!({})))
        } else {
            (reqwest::Method::DELETE, None)
        };
        let resp = self
            .execute_api_request(method, &url, &[], body, Some(oauth_token))
            .await?;
        let _ = Self::read_json_checked(resp, "toggle_follow").await?;
        self.invalidate_response_cache();
        Ok(follow)
    }

    /// Updates editable profile metadata fields.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on DataDome challenge, HTTP, or network failure.
    pub async fn update_profile(
        &self,
        fields: ProfileUpdateFields,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        let mut user_map = serde_json::Map::new();
        if let Some(u) = fields.username.filter(|s| !s.trim().is_empty()) {
            user_map.insert("username".to_string(), serde_json::Value::String(u.trim().to_string()));
        }
        if let Some(f) = fields.first_name {
            user_map.insert("first_name".to_string(), serde_json::Value::String(f.trim().to_string()));
        }
        if let Some(l) = fields.last_name {
            user_map.insert("last_name".to_string(), serde_json::Value::String(l.trim().to_string()));
        }
        if let Some(c) = fields.city {
            user_map.insert("city".to_string(), serde_json::Value::String(c.trim().to_string()));
        }
        if let Some(co) = fields.country {
            user_map.insert("country".to_string(), serde_json::Value::String(co.trim().to_string()));
        }
        if let Some(d) = fields.description {
            user_map.insert("description".to_string(), serde_json::Value::String(d));
        }

        let payload = serde_json::json!({ "user": serde_json::Value::Object(user_map) });
        let resp = self
            .execute_api_request(
                reqwest::Method::PUT,
                "https://api-v2.soundcloud.com/me",
                &[],
                Some(payload),
                Some(oauth_token),
            )
            .await?;
        let res = Self::read_json_checked(resp, "update_profile").await?;
        self.invalidate_response_cache();
        Ok(res)
    }

    /// Uploads a profile `"avatar"` or `"banner"` image encoded as a data URL.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on invalid kind, empty payload, or upstream error.
    pub async fn upload_profile_image(
        &self,
        kind: &str,
        image_data_url: &str,
        oauth_token: &str,
    ) -> Result<serde_json::Value, ScError> {
        if image_data_url.trim().is_empty() {
            return Err(ScError::InvalidInput("image data cannot be empty".to_string()));
        }
        let res = match kind {
            "avatar" => {
                let payload = serde_json::json!({ "user": { "avatar_data": image_data_url } });
                let resp = self
                    .execute_api_request(
                        reqwest::Method::PUT,
                        "https://api-v2.soundcloud.com/me",
                        &[],
                        Some(payload),
                        Some(oauth_token),
                    )
                    .await?;
                Self::read_json_checked(resp, "upload_avatar").await?
            }
            "banner" => {
                let user_id = self.get_cached_or_fetch_user_id(oauth_token).await?;
                let visuals_url = format!("https://api-v2.soundcloud.com/users/{user_id}/visuals");
                let visuals_payload = serde_json::json!({
                    "visuals": [{ "visual_data": image_data_url }]
                });
                let primary_resp = self
                    .execute_api_request(
                        reqwest::Method::POST,
                        &visuals_url,
                        &[],
                        Some(visuals_payload),
                        Some(oauth_token),
                    )
                    .await?;
                match Self::read_json_checked(primary_resp, "upload_banner_visuals").await {
                    Ok(v) => v,
                    Err(e) if !e.is_transient() => {
                        let fallback_payload = serde_json::json!({
                            "user": { "visuals_data": image_data_url }
                        });
                        let fb_resp = self
                            .execute_api_request(
                                reqwest::Method::PUT,
                                "https://api-v2.soundcloud.com/me",
                                &[],
                                Some(fallback_payload),
                                Some(oauth_token),
                            )
                            .await?;
                        Self::read_json_checked(fb_resp, "upload_banner_me").await?
                    }
                    Err(e) => return Err(e),
                }
            }
            other => {
                return Err(ScError::InvalidInput(format!(
                    "unsupported profile image kind '{other}'"
                )));
            }
        };
        self.invalidate_response_cache();
        Ok(res)
    }

    /// Fetches a SoundCloud waveform JSON URL and normalizes peaks into `0.0..=1.0`.
    ///
    /// Fetches and normalizes a SoundCloud waveform (`https://*.sndcdn.com` only), upgrading
    /// legacy `.png` URLs to `wave.sndcdn.com/*.json` with PNG silhouette decoding as fallback.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if the URL is invalid/disallowed, exceeds [`MAX_WAVEFORM_RESPONSE_BYTES`],
    /// fails to download, or cannot be parsed as JSON/PNG.
    pub async fn fetch_waveform(&self, waveform_url: &str) -> Result<Vec<f32>, ScError> {
        let (json_url, png_fallback) = resolve_waveform_urls(waveform_url)?;
        let client = self.http_client().await;

        let fetch_bytes = |target: String| {
            let http = client.clone();
            async move {
                let parsed = validate_waveform_https_url(&target)?;
                let resp = http
                    .get(parsed)
                    .header(reqwest::header::USER_AGENT, CHROME_USER_AGENT)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await
                    .map_err(|e| ScError::Network(redact_credentials_in_text(&e.to_string())))?;

                let status = resp.status();
                if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                    return Err(ScError::ProxyAuthRequired(
                        "http 407 on waveform fetch".to_string(),
                    ));
                }
                if !status.is_success() {
                    return Err(ScError::Http {
                        status: status.as_u16(),
                        message: "waveform fetch failed".to_string(),
                    });
                }
                read_response_bytes_bounded(resp, MAX_WAVEFORM_RESPONSE_BYTES).await
            }
        };

        let json_res = match fetch_bytes(json_url.clone()).await {
            Ok(bytes) => normalize_waveform_peaks(&bytes),
            Err(e) => Err(e),
        };

        match json_res {
            Ok(peaks) => {
                tracing::debug!(
                    source = "json",
                    peaks = peaks.len(),
                    "fetched real waveform"
                );
                Ok(peaks)
            }
            Err(ScError::ProxyAuthRequired(msg)) => Err(ScError::ProxyAuthRequired(msg)),
            Err(json_err) => {
                let Some(png_url) = png_fallback else {
                    tracing::warn!(error = %json_err, "waveform json fetch failed");
                    return Err(json_err);
                };
                tracing::warn!(
                    error = %json_err,
                    "waveform json unavailable; falling back to png silhouette"
                );
                let png_bytes = fetch_bytes(png_url).await?;
                let peaks = decode_waveform_png(&png_bytes)?;
                tracing::debug!(
                    source = "png_fallback",
                    peaks = peaks.len(),
                    "decoded legacy waveform png"
                );
                Ok(peaks)
            }
        }
    }

    async fn send_me_once(
        &self,
        client_id: &str,
        oauth_token: &str,
    ) -> Result<(reqwest::StatusCode, Option<String>, bool, String), GetMeError> {
        let client = self.http_client().await;
        let req = client
            .get("https://api-v2.soundcloud.com/me")
            .query(&[("client_id", client_id)]);
        let req = self.apply_browser_headers(req, Some(oauth_token));

        let resp = req.send().await.map_err(|e| {
            GetMeError::Recoverable(format!(
                "soundcloud /me network/proxy error: {}",
                redact_credentials_in_text(&e.to_string())
            ))
        })?;
        self.capture_rotated_datadome(resp.headers()).await;
        let status = resp.status();
        let ct = content_type_header(resp.headers());
        let has_dd = has_datadome_headers(resp.headers());
        let body = read_response_text_bounded(resp, MAX_API_RESPONSE_BYTES)
            .await
            .map_err(|e| GetMeError::Recoverable(e.to_string()))?;
        Ok((status, ct, has_dd, body))
    }

    /// Validates `oauth_token` against `/me` and distinguishes confirmed HTTP 401 from
    /// transient/proxy/DataDome errors.
    ///
    /// # Errors
    ///
    /// Returns [`GetMeError::Unauthorized`] only after a fresh `client_id` retry still yields
    /// an explicit non-HTML, non-DataDome HTTP 401.
    pub async fn get_me_checked(&self, oauth_token: &str) -> Result<serde_json::Value, GetMeError> {
        let client_id = self.get_client_id().await;
        let (status, ct, has_dd, body) = self.send_me_once(&client_id, oauth_token).await?;

        if status.is_success() {
            return classify_me_response(status, ct.as_deref(), has_dd, &body, false);
        }

        if status == reqwest::StatusCode::UNAUTHORIZED {
            let fresh_client_id = self.refresh_client_id().await.map_err(|e| {
                GetMeError::Recoverable(format!(
                    "could not refresh client_id to verify http 401: {}",
                    redact_credentials_in_text(&e.to_string())
                ))
            })?;
            let (retry_status, retry_ct, retry_dd, retry_body) =
                self.send_me_once(&fresh_client_id, oauth_token).await?;
            return classify_me_response(
                retry_status,
                retry_ct.as_deref(),
                retry_dd,
                &retry_body,
                true,
            );
        }

        if status == reqwest::StatusCode::FORBIDDEN
            && !is_datadome_response(status, ct.as_deref(), has_dd, &body)
            && let Ok(fresh_client_id) = self.refresh_client_id().await
        {
            let (retry_status, retry_ct, retry_dd, retry_body) =
                self.send_me_once(&fresh_client_id, oauth_token).await?;
            return classify_me_response(
                retry_status,
                retry_ct.as_deref(),
                retry_dd,
                &retry_body,
                true,
            );
        }

        classify_me_response(status, ct.as_deref(), has_dd, &body, false)
    }

    /// Convenience wrapper over [`Self::get_me_checked`].
    ///
    /// # Errors
    ///
    /// Returns [`ScError::Unauthorized`] on confirmed 401 or [`ScError::Network`] on recoverable failures.
    pub async fn get_me(&self, oauth_token: &str) -> Result<serde_json::Value, ScError> {
        self.get_me_checked(oauth_token).await.map_err(|err| match err {
            GetMeError::Unauthorized(msg) => ScError::Unauthorized(msg),
            GetMeError::Recoverable(msg) => ScError::Network(msg),
        })
    }

    /// Verifies the stored session token and clears it **only** on confirmed HTTP 401.
    ///
    /// # Errors
    ///
    /// Returns [`GetMeError::Recoverable`] on proxy/network/403/407/429/5xx errors without
    /// modifying settings.
    pub async fn verify_stored_session(&self) -> Result<Option<serde_json::Value>, GetMeError> {
        let token = self
            .settings
            .read()
            .ok()
            .and_then(|s| s.oauth_token.clone());
        let Some(tok) = token else {
            return Ok(None);
        };

        match self.get_me_checked(&tok).await {
            Ok(user) => Ok(Some(user)),
            Err(err) if err.should_clear_token() => {
                let updated = self.settings.write().ok().and_then(|mut lock| {
                    if lock.oauth_token.as_deref() == Some(tok.as_str()) {
                        lock.oauth_token = None;
                        Some(lock.clone())
                    } else {
                        None
                    }
                });
                if let (Some(path), Some(to_save)) = (self.settings_path.clone(), updated) {
                    let _ = AppSettings::save_to_path_async(path, to_save).await;
                }
                self.clear_user_cache();
                Ok(None)
            }
            Err(recoverable) => Err(recoverable),
        }
    }

    /// Resolves a playable stream for `track_id`, bypassing the positive cache when `force_refresh` is `true`.
    ///
    /// Uses single-flight deduplication guarded by [`InFlightGuard`] and checks `cache_epoch`
    /// before populating either cache.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, proxy, DataDome, or unplayable-track errors.
    pub async fn resolve_stream_opts(
        &self,
        track_id: u64,
        oauth_token: Option<&str>,
        force_refresh: bool,
    ) -> Result<ResolvedStream, ScError> {
        if force_refresh {
            self.clear_stream_cache(Some(track_id));
        } else if let Ok(guard) = self.stream_cache.read()
            && let Some((res, ts)) = guard.get(&track_id)
            && ts.elapsed() < STREAM_CACHE_TTL
        {
            return Ok(res.clone());
        }

        if !force_refresh
            && let Ok(guard) = self.negative_stream_cache.read()
            && let Some((err, ts)) = guard.get(&track_id)
            && ts.elapsed() < NEGATIVE_STREAM_CACHE_TTL
        {
            return Err(err.clone());
        }

        let epoch = self.cache_epoch();
        let key = InFlightKey {
            track_id,
            epoch,
            auth_hash: hash_optional_token(oauth_token),
        };

        let (mut rx, guard_opt) = {
            let mut map = self
                .in_flight
                .lock()
                .map_err(|_| ScError::Io("in-flight lock poisoned".to_string()))?;
            if !force_refresh
                && let Some(existing) = map.get(&key)
            {
                (existing.rx.clone(), None)
            } else {
                let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = watch::channel(None);
                map.insert(
                    key,
                    InFlightEntry {
                        flight_id,
                        rx: rx.clone(),
                    },
                );
                let guard = InFlightGuard {
                    map: Arc::clone(&self.in_flight),
                    key,
                    flight_id,
                    tx: Some(tx),
                    completed: false,
                };
                (rx, Some(guard))
            }
        };

        let Some(guard) = guard_opt else {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    return Err(ScError::Cancelled);
                }
            }
            let result = rx.borrow().clone();
            return result.unwrap_or(Err(ScError::Cancelled));
        };

        let result = self
            .execute_resolve_stream(track_id, oauth_token, epoch)
            .await;
        guard.complete(result.clone());
        result
    }

    /// Resolves a track stream using caches and single-flight deduplication.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] on network, proxy, DataDome, or unplayable-track errors.
    pub async fn resolve_stream(
        &self,
        track_id: u64,
        oauth_token: Option<&str>,
    ) -> Result<ResolvedStream, ScError> {
        self.resolve_stream_opts(track_id, oauth_token, false).await
    }

    fn store_negative_stream_cache(&self, track_id: u64, epoch: u64, err: ScError) {
        if self.cache_epoch() == epoch
            && let Ok(mut guard) = self.negative_stream_cache.write()
        {
            insert_bounded_ttl_cache(
                &mut guard,
                track_id,
                err,
                NEGATIVE_STREAM_CACHE_TTL,
                NEGATIVE_STREAM_CACHE_MAX_ENTRIES,
            );
        }
    }

    async fn execute_resolve_stream(
        &self,
        track_id: u64,
        oauth_token: Option<&str>,
        epoch: u64,
    ) -> Result<ResolvedStream, ScError> {
        let primary = self.resolve_stream_inner(track_id, oauth_token).await;

        let should_retry_guest = oauth_token.is_some()
            && match &primary {
                Ok(ResolvedStream::DrmProtected { category, .. }) => {
                    category.should_retry_as_guest()
                }
                Ok(_) => false,
                Err(err) => should_retry_resolve_as_guest(err),
            };

        if should_retry_guest {
            tracing::info!(
                track_id,
                "authenticated stream resolve blocked/unavailable; retrying guest via proxy"
            );
            if let Ok(guest_res) = self.resolve_stream_inner(track_id, None).await {
                match &guest_res {
                    ResolvedStream::DrmProtected {
                        permalink_url,
                        category,
                        reason,
                        ..
                    } => {
                        self.store_negative_stream_cache(
                            track_id,
                            epoch,
                            ScError::DrmProtected {
                                track_id,
                                permalink_url: permalink_url.clone(),
                                category: *category,
                                reason: reason.clone(),
                            },
                        );
                    }
                    _ => {
                        if self.cache_epoch() == epoch
                            && let Ok(mut guard) = self.stream_cache.write()
                        {
                            insert_bounded_ttl_cache(
                                &mut guard,
                                track_id,
                                guest_res.clone(),
                                STREAM_CACHE_TTL,
                                STREAM_CACHE_MAX_ENTRIES,
                            );
                        }
                    }
                }
                return Ok(guest_res);
            }
        }

        match &primary {
            Ok(ResolvedStream::DrmProtected {
                permalink_url,
                category,
                reason,
                ..
            }) => {
                self.store_negative_stream_cache(
                    track_id,
                    epoch,
                    ScError::DrmProtected {
                        track_id,
                        permalink_url: permalink_url.clone(),
                        category: *category,
                        reason: reason.clone(),
                    },
                );
            }
            Ok(res) => {
                if self.cache_epoch() == epoch
                    && let Ok(mut guard) = self.stream_cache.write()
                {
                    insert_bounded_ttl_cache(
                        &mut guard,
                        track_id,
                        res.clone(),
                        STREAM_CACHE_TTL,
                        STREAM_CACHE_MAX_ENTRIES,
                    );
                }
            }
            Err(err) if !err.is_transient() => {
                self.store_negative_stream_cache(track_id, epoch, err.clone());
            }
            _ => {}
        }
        primary
    }

    async fn resolve_stream_inner(
        &self,
        track_id: u64,
        oauth_token: Option<&str>,
    ) -> Result<ResolvedStream, ScError> {
        let track_json = self.get_track(track_id, oauth_token).await?;
        let permalink_url = track_json
            .get("permalink_url")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let duration_ms = track_json.get("duration").and_then(|d| d.as_u64());

        let transcodings = match track_json
            .get("media")
            .and_then(|m| m.get("transcodings"))
            .and_then(|t| t.as_array())
        {
            Some(arr) if !arr.is_empty() => arr,
            _ => {
                let (category, reason) = classify_unavailable_reason(&track_json, None, false)
                    .unwrap_or((
                        StreamUnavailableReason::Unavailable,
                        StreamUnavailableReason::Unavailable.default_message().to_string(),
                    ));
                return Ok(ResolvedStream::DrmProtected {
                    permalink_url,
                    category,
                    reason,
                    duration_ms,
                });
            }
        };

        let track_auth = track_json
            .get("track_authorization")
            .and_then(|a| a.as_str())
            .unwrap_or("");

        let monetization = track_json
            .get("monetization_model")
            .and_then(|m| m.as_str())
            .unwrap_or("");
        let policy = track_json
            .get("policy")
            .and_then(|p| p.as_str())
            .unwrap_or("");
        tracing::info!(
            track_id,
            count = transcodings.len(),
            monetization,
            policy,
            "inspecting track transcodings"
        );

        let (playable, encrypted_reason) = select_playable_transcodings(track_id, transcodings);

        if playable.is_empty() {
            if let Some((category, reason)) =
                classify_unavailable_reason(&track_json, encrypted_reason, false)
            {
                return Ok(ResolvedStream::DrmProtected {
                    permalink_url,
                    category,
                    reason,
                    duration_ms,
                });
            }
            return Ok(ResolvedStream::DrmProtected {
                permalink_url,
                category: StreamUnavailableReason::Unavailable,
                reason: StreamUnavailableReason::Unavailable.default_message().to_string(),
                duration_ms,
            });
        }

        let mut client_id = self.get_client_id().await;
        let mut client_id_refreshed = false;
        let client = self.http_client().await;
        let mut last_transient_err: Option<ScError> = None;
        let mut saw_geo_http_status = false;

        for (score, tc) in playable {
            let Some(tc_url) = tc.get("url").and_then(|u| u.as_str()) else {
                continue;
            };
            let protocol_str = tc
                .get("format")
                .and_then(|f| f.get("protocol"))
                .and_then(|p| p.as_str())
                .unwrap_or("unknown");
            let mime_str = tc
                .get("format")
                .and_then(|f| f.get("mime_type"))
                .and_then(|m| m.as_str())
                .unwrap_or("audio/mpeg");

            let mut req = client.get(tc_url).query(&[("client_id", client_id.as_str())]);
            if !track_auth.is_empty() {
                req = req.query(&[("track_authorization", track_auth)]);
            }
            req = self.apply_browser_headers(req, oauth_token);

            let mut resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    last_transient_err = Some(ScError::Network(redact_credentials_in_text(&e.to_string())));
                    continue;
                }
            };
            self.capture_rotated_datadome(resp.headers()).await;

            if resp.status() == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                return Err(ScError::ProxyAuthRequired(
                    "proxy authentication failed (http 407)".to_string(),
                ));
            }
            if (resp.status() == reqwest::StatusCode::UNAUTHORIZED
                || resp.status() == reqwest::StatusCode::FORBIDDEN)
                && !client_id_refreshed
                && let Ok(new_id) = self.refresh_client_id().await
            {
                client_id = new_id;
                client_id_refreshed = true;
                let mut retry_req = client.get(tc_url).query(&[("client_id", client_id.as_str())]);
                if !track_auth.is_empty() {
                    retry_req = retry_req.query(&[("track_authorization", track_auth)]);
                }
                retry_req = self.apply_browser_headers(retry_req, oauth_token);
                match retry_req.send().await {
                    Ok(r) => {
                        self.capture_rotated_datadome(r.headers()).await;
                        resp = r;
                    }
                    Err(e) => {
                        last_transient_err =
                            Some(ScError::Network(redact_credentials_in_text(&e.to_string())));
                        continue;
                    }
                }
            }

            let status = resp.status();
            if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                return Err(ScError::ProxyAuthRequired(
                    "proxy authentication failed (http 407)".to_string(),
                ));
            }
            let ct = content_type_header(resp.headers());
            let has_dd = has_datadome_headers(resp.headers());
            let body = read_response_text_bounded(resp, MAX_API_RESPONSE_BYTES).await?;
            if is_datadome_response(status, ct.as_deref(), has_dd, &body) {
                return Err(make_datadome_error(
                    &body,
                    format!("datadome challenge resolving transcoding (http {})", status.as_u16()),
                ));
            }
            if status.is_success()
                && let Ok(stream_obj) = serde_json::from_str::<serde_json::Value>(&body)
                && let Some(stream_url) = stream_obj.get("url").and_then(|u| u.as_str())
                && !stream_url.is_empty()
            {
                let resolved = classify_transcoding(
                    protocol_str,
                    mime_str,
                    stream_url.to_string(),
                    duration_ms,
                    permalink_url,
                );
                tracing::info!(track_id, score, protocol = protocol_str, mime = mime_str, "resolved stream");
                return Ok(resolved);
            }
            if status == reqwest::StatusCode::FORBIDDEN
                || status == reqwest::StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS
            {
                saw_geo_http_status = true;
            }
            if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                last_transient_err = Some(ScError::Http {
                    status: status.as_u16(),
                    message: "transcoding lookup failed".to_string(),
                });
            }
        }

        if let Some((category, reason)) =
            classify_unavailable_reason(&track_json, encrypted_reason, saw_geo_http_status)
        {
            return Ok(ResolvedStream::DrmProtected {
                permalink_url,
                category,
                reason,
                duration_ms,
            });
        }
        if let Some(err) = last_transient_err {
            return Err(err);
        }
        Ok(ResolvedStream::DrmProtected {
            permalink_url,
            category: StreamUnavailableReason::Unavailable,
            reason: StreamUnavailableReason::Unavailable.default_message().to_string(),
            duration_ms,
        })
    }
}

fn dedupe_discover_sections(json: &mut serde_json::Value) {
    let Some(collection) = json.get_mut("collection").and_then(|c| c.as_array_mut()) else {
        return;
    };
    for section in collection {
        let items_opt = if let Some(items) = section
            .get_mut("items")
            .and_then(|i| i.get_mut("collection"))
            .and_then(|c| c.as_array_mut())
        {
            Some(items)
        } else {
            section.get_mut("items").and_then(|i| i.as_array_mut())
        };

        let Some(items) = items_opt else {
            continue;
        };
        for item in items.iter_mut() {
            apply_playlist_artwork_fallback(item);
        }

        let mut seen_keys = HashSet::new();
        let mut deduped = Vec::with_capacity(items.len());
        for item in items.drain(..) {
            let kind = item
                .get("kind")
                .and_then(|k| k.as_str())
                .unwrap_or(if item.get("tracks").is_some() {
                    "playlist"
                } else {
                    "track"
                });
            let id_key = item
                .get("urn")
                .and_then(|u| u.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    item.get("id")
                        .and_then(|i| i.as_u64())
                        .filter(|&n| n > 0)
                        .map(|id| format!("{kind}:{id}"))
                })
                .unwrap_or_default();

            let title = item
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let username = item
                .get("user")
                .and_then(|u| u.get("username"))
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let meta_key = if !title.is_empty() {
                format!("meta:{title}:{username}")
            } else {
                String::new()
            };

            let is_dup = (!id_key.is_empty() && seen_keys.contains(&id_key))
                || (!meta_key.is_empty() && seen_keys.contains(&meta_key));
            if !is_dup {
                if !id_key.is_empty() {
                    seen_keys.insert(id_key);
                }
                if !meta_key.is_empty() {
                    seen_keys.insert(meta_key);
                }
                deduped.push(item);
            }
        }
        *items = deduped;
    }
}

fn validate_api_v2_url(raw: &str) -> Result<String, ScError> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|e| ScError::InvalidInput(format!("invalid pagination url: {e}")))?;
    if parsed.scheme() != "https" {
        return Err(ScError::InvalidInput(
            "pagination url must use https".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ScError::InvalidInput(
            "pagination url must not contain credentials".to_string(),
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Err(ScError::InvalidInput(
            "pagination url missing host".to_string(),
        ));
    };
    if !host.eq_ignore_ascii_case("api-v2.soundcloud.com") {
        return Err(ScError::InvalidInput(format!(
            "untrusted pagination host '{host}'"
        )));
    }
    Ok(parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_client_id_and_scripts() {
        let html = r#"
            <script src="https://a-v2.sndcdn.com/assets/0-abc.js"></script>
            <script src="https://a-v2.sndcdn.com/assets/49-def.js"></script>
            <script src="https://other.example.com/x.js"></script>
        "#;
        let urls = extract_script_urls(html);
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[1], "https://a-v2.sndcdn.com/assets/49-def.js");

        let js = r#",client_id:"bY234567890123456789012345678901","#;
        assert_eq!(
            extract_client_id_from_js(js),
            Some("bY234567890123456789012345678901".to_string())
        );
        assert_eq!(extract_client_id_from_js(r#"client_id:"short""#), None);
    }

    #[test]
    fn classify_transcoding_and_drm_variants() {
        let prog = classify_transcoding(
            "progressive",
            "audio/mpeg",
            "https://cf-media.sndcdn.com/a.mp3".to_string(),
            Some(180_000),
            None,
        );
        assert!(matches!(prog, ResolvedStream::ProgressiveMp3 { .. }));

        let hls_mp3 = classify_transcoding(
            "hls",
            "audio/mpeg",
            "https://cf-hls-media.sndcdn.com/playlist.m3u8".to_string(),
            Some(180_000),
            None,
        );
        assert!(matches!(hls_mp3, ResolvedStream::HlsMp3 { .. }));

        let hls_aac = classify_transcoding(
            "hls",
            "audio/mp4; codecs=\"mp4a.40.2\"",
            "https://cf-hls-opus-media.sndcdn.com/playlist.m3u8".to_string(),
            Some(210_000),
            None,
        );
        assert!(matches!(hls_aac, ResolvedStream::HlsAacFmp4 { .. }));

        for proto in ["ctr-encrypted-hls", "cbc-encrypted-hls"] {
            let drm = classify_transcoding(
                proto,
                "audio/mp4; codecs=\"mp4a.40.2\"",
                "https://cf-hls-media.sndcdn.com/enc.m3u8".to_string(),
                Some(200_000),
                Some("https://soundcloud.com/artist/track".to_string()),
            );
            assert!(matches!(
                drm,
                ResolvedStream::DrmProtected {
                    permalink_url: Some(_),
                    ..
                }
            ));
        }

        assert_eq!(score_transcoding("progressive", "audio/mpeg"), 100);
        assert_eq!(score_transcoding("hls", "audio/mpeg"), 80);
        assert_eq!(score_transcoding("hls", "audio/mp4; codecs=\"mp4a.40.2\""), 60);
        assert_eq!(score_transcoding("ctr-encrypted-hls", "audio/mpeg"), 0);
        assert_eq!(score_transcoding("hls", "audio/ogg; codecs=\"opus\""), 0);

        assert!(classify_m3u8_drm("#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"").is_some());
        assert!(classify_m3u8_drm("#EXT-X-KEY:METHOD=NONE").is_none());
    }

    #[test]
    fn select_playable_transcodings_skips_leading_encrypted_and_prefers_aac_over_mpegurl() {
        let transcodings = vec![
            serde_json::json!({
                "url": "https://api-v2.soundcloud.com/media/enc-ctr",
                "preset": "aac_160k",
                "quality": "sq",
                "snipped": false,
                "format": { "protocol": "ctr-encrypted-hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" }
            }),
            serde_json::json!({
                "url": "https://api-v2.soundcloud.com/media/enc-cbc",
                "preset": "aac_160k",
                "quality": "sq",
                "snipped": false,
                "format": { "protocol": "cbc-encrypted-hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" }
            }),
            serde_json::json!({
                "url": "https://api-v2.soundcloud.com/media/abr",
                "preset": "abr_sq",
                "quality": "sq",
                "snipped": false,
                "format": { "protocol": "hls", "mime_type": "audio/mpegurl" }
            }),
            serde_json::json!({
                "url": "https://api-v2.soundcloud.com/media/aac160",
                "preset": "aac_160k",
                "quality": "sq",
                "snipped": false,
                "format": { "protocol": "hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" }
            }),
        ];

        let (playable, enc_reason) = select_playable_transcodings(42, &transcodings);
        assert!(enc_reason.is_some());
        assert_eq!(playable.len(), 2);
        assert_eq!(playable[0].0, 60);
        assert_eq!(
            playable[0].1.get("url").and_then(|v| v.as_str()),
            Some("https://api-v2.soundcloud.com/media/aac160")
        );
        assert_eq!(playable[1].0, 50);
    }

    #[test]
    fn classify_unavailable_reason_distinguishes_region_go_plus_and_widevine() {
        // policy: "BLOCK" with empty transcodings -> RegionBlocked (NOT WidevineDrm).
        let blocked = serde_json::json!({
            "policy": "BLOCK",
            "media": { "transcodings": [] }
        });
        assert_eq!(
            classify_unavailable_reason(&blocked, None, false).map(|(c, _)| c),
            Some(StreamUnavailableReason::RegionBlocked)
        );

        let access_blocked = serde_json::json!({
            "access": "blocked",
            "media": { "transcodings": [] }
        });
        assert_eq!(
            classify_unavailable_reason(&access_blocked, None, false).map(|(c, _)| c),
            Some(StreamUnavailableReason::RegionBlocked)
        );

        // SUB_HIGH_TIER / SNIP -> GoPlusPreviewOnly.
        let snip = serde_json::json!({
            "policy": "SNIP",
            "monetization_model": "SUB_HIGH_TIER"
        });
        assert_eq!(
            classify_unavailable_reason(&snip, None, false).map(|(c, _)| c),
            Some(StreamUnavailableReason::GoPlusPreviewOnly)
        );

        // Encrypted cbc/ctr transcodings on AD_SUPPORTED MONETIZE -> WidevineDrm.
        let drm = serde_json::json!({
            "policy": "MONETIZE",
            "monetization_model": "AD_SUPPORTED"
        });
        assert_eq!(
            classify_unavailable_reason(&drm, Some("cbc-encrypted-hls".to_string()), false)
                .map(|(c, _)| c),
            Some(StreamUnavailableReason::WidevineDrm)
        );

        // Geo HTTP status (403/451) with no other markers -> RegionBlocked.
        assert_eq!(
            classify_unavailable_reason(&drm, None, true).map(|(c, _)| c),
            Some(StreamUnavailableReason::RegionBlocked)
        );

        // Guest retry policy: RegionBlocked/GoPlus/Unavailable retry via guest proxy; WidevineDrm does not.
        assert!(StreamUnavailableReason::RegionBlocked.should_retry_as_guest());
        assert!(StreamUnavailableReason::GoPlusPreviewOnly.should_retry_as_guest());
        assert!(StreamUnavailableReason::Unavailable.should_retry_as_guest());
        assert!(!StreamUnavailableReason::WidevineDrm.should_retry_as_guest());
        assert!(should_retry_resolve_as_guest(&ScError::Http {
            status: 404,
            message: "not found".to_string(),
        }));
        assert!(should_retry_resolve_as_guest(&ScError::Http {
            status: 403,
            message: "forbidden".to_string(),
        }));
        assert!(!should_retry_resolve_as_guest(&ScError::DrmProtected {
            track_id: 1,
            permalink_url: None,
            category: StreamUnavailableReason::WidevineDrm,
            reason: "drm".to_string(),
        }));
    }

    #[test]
    fn negative_stream_cache_retains_confirmed_terminal_entries_for_ttl() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let Ok(client) = SoundCloudClient::new(settings, None) else {
            panic!("failed to construct test client");
        };
        let epoch = client.cache_epoch();
        let err = ScError::DrmProtected {
            track_id: 999,
            permalink_url: None,
            category: StreamUnavailableReason::RegionBlocked,
            reason: StreamUnavailableReason::RegionBlocked.default_message().to_string(),
        };
        client.store_negative_stream_cache(999, epoch, err.clone());
        let cached = client
            .negative_stream_cache
            .read()
            .ok()
            .and_then(|g| g.get(&999).map(|(e, ts)| (e.clone(), ts.elapsed())));
        assert!(matches!(
            cached,
            Some((ref e, elapsed)) if e == &err && elapsed < NEGATIVE_STREAM_CACHE_TTL
        ));
    }

    #[test]
    fn datadome_and_me_classification_preserve_token() {
        assert!(is_datadome_response(
            reqwest::StatusCode::FORBIDDEN,
            Some("text/html"),
            false,
            "<script src=\"https://geo.captcha-delivery.com/captcha/?initialCid=abc\"></script>"
        ));
        assert_eq!(
            extract_datadome_challenge_url(
                "<iframe src=\"https://geo.captcha-delivery.com/captcha/?t=fe\"></iframe>"
            ),
            Some("https://geo.captcha-delivery.com/captcha/?t=fe".to_string())
        );

        for status in [
            reqwest::StatusCode::FORBIDDEN,
            reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::BAD_GATEWAY,
        ] {
            let err = classify_me_response(status, Some("application/json"), false, "{}", true);
            assert!(matches!(err, Err(GetMeError::Recoverable(_))));
            assert!(err.err().is_some_and(|e| !e.should_clear_token()));
        }

        let unverified_401 = classify_me_response(
            reqwest::StatusCode::UNAUTHORIZED,
            Some("application/json"),
            false,
            "{}",
            false,
        );
        assert!(matches!(unverified_401, Err(GetMeError::Recoverable(_))));

        let confirmed_401 = classify_me_response(
            reqwest::StatusCode::UNAUTHORIZED,
            Some("application/json"),
            false,
            "{\"error\":\"unauthorized\"}",
            true,
        );
        assert!(matches!(confirmed_401, Err(GetMeError::Unauthorized(_))));
        assert!(confirmed_401.err().is_some_and(|e| e.should_clear_token()));
    }

    #[test]
    fn waveform_normalization_handles_standard_and_edge_inputs() {
        let json = br#"{"width":1800,"height":140,"samples":[0,35,70,140,200]}"#;
        let peaks = normalize_waveform_peaks(json);
        assert!(peaks.is_ok());
        if let Ok(p) = peaks {
            assert_eq!(p.len(), 5);
            assert!((p[0] - 0.0).abs() < 1e-4);
            assert!((p[4] - 1.0).abs() < 1e-4);
            // Perceptual curve lifts quiet/mid values above raw linear ratios (35/200 = 0.175).
            assert!(p[1] > 0.175);
            assert!(p[1] < p[2] && p[2] < p[3] && p[3] < p[4]);
            assert!(p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        }

        let empty = normalize_waveform_peaks(br#"{"samples":[]}"#);
        assert_eq!(empty.ok(), Some(Vec::new()));

        let silence = normalize_waveform_peaks(br#"{"height":140,"samples":[0,0,0,-5]}"#);
        assert_eq!(silence.ok(), Some(vec![0.0, 0.0, 0.0, 0.0]));

        let brick: Vec<u32> = vec![140; 64];
        let brick_json = format!(r#"{{"height":140,"samples":{brick:?}}}"#);
        let brick_peaks = normalize_waveform_peaks(brick_json.as_bytes());
        assert!(brick_peaks.is_ok());
        if let Ok(p) = brick_peaks {
            assert_eq!(p.len(), 64);
            assert!(p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        }

        // Single huge outlier must not crush the remaining samples down near zero.
        let mut with_outlier = vec![50.0_f32; 99];
        with_outlier.push(5000.0);
        let outlier_json = format!(r#"{{"height":140,"samples":{with_outlier:?}}}"#);
        let outlier_peaks = normalize_waveform_peaks(outlier_json.as_bytes());
        assert!(outlier_peaks.is_ok());
        if let Ok(p) = outlier_peaks {
            assert_eq!(p.len(), 100);
            assert!(p[0] > 0.8);
            assert!((p[99] - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn normalize_waveform_url_upgrades_png_and_enforces_sndcdn_https() {
        assert_eq!(
            normalize_waveform_url("https://w1.sndcdn.com/JPJmR2vARhcw_m.png").ok(),
            Some("https://wave.sndcdn.com/JPJmR2vARhcw_m.json".to_string())
        );
        assert_eq!(
            normalize_waveform_url("https://wave.sndcdn.com/JPJmR2vARhcw_m.json").ok(),
            Some("https://wave.sndcdn.com/JPJmR2vARhcw_m.json".to_string())
        );
        assert!(normalize_waveform_url("http://w1.sndcdn.com/abc_m.png").is_err());
        assert!(normalize_waveform_url("https://soundcloud.com/abc_m.json").is_err());
        assert!(normalize_waveform_url("https://sndcdn.com.evil.example/abc_m.json").is_err());
        assert!(normalize_waveform_url("https://user:pass@wave.sndcdn.com/abc_m.json").is_err());
        assert!(normalize_waveform_url("file:///C:/secret.json").is_err());
    }

    #[test]
    fn decode_waveform_png_handles_cutout_and_opaque_silhouettes() {
        use image::{ImageBuffer, ImageFormat, Rgba};
        use std::io::Cursor;

        // Cutout mode: opaque canvas with transparent bar cutouts in column heights 2, 4, 8.
        let mut cutout = ImageBuffer::from_pixel(3, 8, Rgba([180_u8, 180, 180, 255]));
        for (x, h) in [2_u32, 4, 8].into_iter().enumerate() {
            for y in (8 - h)..8 {
                cutout.put_pixel(x as u32, y, Rgba([0, 0, 0, 0]));
            }
        }
        let mut buf = Vec::new();
        assert!(cutout.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png).is_ok());
        let peaks = decode_waveform_png(&buf);
        assert!(peaks.is_ok());
        if let Ok(p) = peaks {
            assert_eq!(p.len(), 3);
            assert!(p[0] < p[1] && p[1] < p[2]);
            assert!((p[2] - 1.0).abs() < 1e-4);
        }

        // Opaque-bar mode: transparent background with opaque bar pixels.
        let mut opaque = ImageBuffer::from_pixel(3, 8, Rgba([0_u8, 0, 0, 0]));
        for (x, h) in [1_u32, 5, 6].into_iter().enumerate() {
            for y in (8 - h)..8 {
                opaque.put_pixel(x as u32, y, Rgba([255, 255, 255, 255]));
            }
        }
        let mut buf2 = Vec::new();
        assert!(opaque.write_to(&mut Cursor::new(&mut buf2), ImageFormat::Png).is_ok());
        let peaks2 = decode_waveform_png(&buf2);
        assert!(peaks2.is_ok());
        if let Ok(p) = peaks2 {
            assert_eq!(p.len(), 3);
            assert!(p[0] < p[1] && p[1] < p[2]);
            assert!((p[2] - 1.0).abs() < 1e-4);
        }
    }

    #[tokio::test]
    async fn in_flight_guard_cleans_up_on_drop_and_wakes_waiter() {
        let map: InFlightMap = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let key = InFlightKey {
            track_id: 42,
            epoch: 1,
            auth_hash: 0,
        };
        let (tx, mut rx) = watch::channel(None);
        if let Ok(mut m) = map.lock() {
            m.insert(
                key,
                InFlightEntry {
                    flight_id: 7,
                    rx: rx.clone(),
                },
            );
        }

        let guard = InFlightGuard {
            map: Arc::clone(&map),
            key,
            flight_id: 7,
            tx: Some(tx),
            completed: false,
        };

        let waiter = tokio::spawn(async move { rx.changed().await });
        drop(guard);

        let waiter_res = tokio::time::timeout(Duration::from_secs(1), waiter).await;
        assert!(waiter_res.is_ok());
        if let Ok(Ok(changed)) = waiter_res {
            assert!(changed.is_err());
        }
        assert!(map.lock().ok().is_some_and(|m| !m.contains_key(&key)));
    }

    #[test]
    fn transient_errors_do_not_poison_negative_cache() {
        assert!(ScError::Network("timeout".to_string()).is_transient());
        assert!(ScError::ProxyAuthRequired("407".to_string()).is_transient());
        assert!(ScError::RateLimited("429".to_string()).is_transient());
        assert!(ScError::Cancelled.is_transient());
        assert!(ScError::DataDomeRequired {
            message: "blocked".to_string(),
            challenge_url: None,
        }
        .is_transient());
        assert!(!ScError::NotFound("404".to_string()).is_transient());
    }

    #[test]
    fn validate_api_v2_url_rejects_untrusted_hosts_and_userinfo() {
        assert!(validate_api_v2_url("https://api-v2.soundcloud.com/stream?offset=25&limit=25").is_ok());
        assert!(validate_api_v2_url("http://api-v2.soundcloud.com/stream?offset=25").is_err());
        assert!(validate_api_v2_url("https://evil.example/stream").is_err());
        assert!(validate_api_v2_url("https://api-v2.soundcloud.com.evil.example/stream").is_err());
        assert!(validate_api_v2_url("https://user:pass@api-v2.soundcloud.com/stream").is_err());
    }

    #[test]
    fn datadome_detection_ignores_bare_word_on_200_html() {
        let normal_sc_html = "<!doctype html><html><script>var cfg={datadome:true}</script></html>";
        assert!(!is_datadome_response(
            reqwest::StatusCode::OK,
            Some("text/html"),
            false,
            normal_sc_html,
        ));
        assert!(is_datadome_response(
            reqwest::StatusCode::OK,
            Some("text/html"),
            false,
            "<html><iframe src=\"https://geo.captcha-delivery.com/captcha/\"></iframe></html>",
        ));
        assert!(is_datadome_response(
            reqwest::StatusCode::FORBIDDEN,
            Some("application/json"),
            false,
            "{\"datadome\":\"blocked\"}",
        ));
    }

    #[tokio::test]
    async fn api_request_401_falls_back_to_guest_once_with_bounded_requests() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(_) => return,
        };
        let addr = match listener.local_addr() {
            Ok(a) => a,
            Err(_) => return,
        };
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let srv = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut sock, _)) = tokio::time::timeout(
                    Duration::from_secs(2),
                    listener.accept(),
                )
                .await
                .unwrap_or(Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))) else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    continue;
                }
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let req_str = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let resp = if req_str.contains("authorization: oauth") {
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"id\":123}"
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let settings = Arc::new(RwLock::new(AppSettings {
            proxy_enabled: false,
            cached_client_id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
            ..Default::default()
        }));
        let sc = SoundCloudClient::from_client(settings, None, reqwest::Client::new());
        // Mark client_id recently refreshed so the unit test stays strictly offline.
        if let Ok(mut ts) = sc.last_client_id_refresh.lock() {
            *ts = Some(Instant::now());
        }
        let url = format!("http://{addr}/tracks/123?client_id=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");

        // Public request with stale OAuth token falls back to guest cleanly.
        let res = sc
            .execute_api_request_opts(
                reqwest::Method::GET,
                &url,
                &[],
                None,
                Some("stale-token"),
                true,
            )
            .await;
        assert!(res.is_ok_and(|r| r.status().is_success()));
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        // Private request (allow_guest_fallback=false) returns 401 without guest retry.
        let priv_res = sc
            .execute_api_request_opts(
                reqwest::Method::GET,
                &url,
                &[],
                None,
                Some("stale-token"),
                false,
            )
            .await;
        assert!(priv_res.is_ok_and(|r| r.status() == reqwest::StatusCode::UNAUTHORIZED));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        srv.abort();
    }

    #[test]
    fn remove_track_from_playlist_preserves_all_pages_and_duplicates() -> Result<(), ScError> {
        let mut list = PlaylistIds::default();
        let first = (1..=500)
            .map(|id| serde_json::json!({"id": id}))
            .collect::<Vec<_>>();
        let next = "https://api-v2.soundcloud.com/playlists/42/tracks?offset=500";
        assert_eq!(
            list.append(&serde_json::json!({
                "track_count": 504, "tracks": {"collection": first, "next_href": next}
            }))?
            .as_deref(),
            Some(next)
        );
        assert_eq!(
            list.append(&serde_json::json!({
                "collection": [501, 2, 501, {"id": 502}], "next_href": null
            }))?,
            None
        );
        let mut ids = list.ids;
        assert!(!PlaylistChange::RemoveAll.apply(&mut ids, 900)?);
        assert!(PlaylistChange::RemoveAt(0).apply(&mut ids, 2).is_err());
        assert!(PlaylistChange::RemoveAt(501).apply(&mut ids, 2)?);
        assert_eq!(ids[1], 2);
        assert!(PlaylistChange::RemoveAll.apply(&mut ids, 501)?);
        assert_eq!(ids, (1..=500).chain([502]).collect::<Vec<_>>());
        Ok(())
    }

    #[test]
    fn incomplete_playlist_never_produces_a_replaceable_list() {
        for page in [
            serde_json::json!({"track_count": 3, "tracks": [1, 2]}),
            serde_json::json!({"tracks": [1]}),
            serde_json::json!({"track_count": 2, "tracks": [1, {}]}),
            serde_json::json!({"track_count": 1, "tracks": [0]}),
            serde_json::json!({"track_count": 1, "tracks": [1], "next_href": "https://example.org"}),
        ] {
            assert!(PlaylistIds::default().append(&page).is_err());
        }
    }

    #[test]
    fn rotated_cookie_respects_quoted_values_and_negative_max_age() {
        let mut headers = reqwest::header::HeaderMap::new();
        for value in [r#"DataDome="sample=a"; HttpOnly"#, "datadome=deleted; Max-Age=-1"] {
            headers.append(
                reqwest::header::SET_COOKIE,
                reqwest::header::HeaderValue::from_static(value),
            );
        }
        assert_eq!(extract_datadome_set_cookie(&headers).as_deref(), Some("sample=a"));
    }

    #[test]
    fn extract_datadome_set_cookie_normalizes_and_ignores_deletions() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.append(
            reqwest::header::SET_COOKIE,
            reqwest::header::HeaderValue::from_static("other=123; Path=/"),
        );
        assert_eq!(extract_datadome_set_cookie(&headers), None);

        headers.append(
            reqwest::header::SET_COOKIE,
            reqwest::header::HeaderValue::from_static(
                "DataDome=\"rotated_tok_1\"; Max-Age=31536000; Domain=.soundcloud.com; Path=/; Secure",
            ),
        );
        assert_eq!(
            extract_datadome_set_cookie(&headers),
            Some("rotated_tok_1".to_string())
        );

        // Deletion cookie with Max-Age=0 must not erase a valid rotated value.
        headers.append(
            reqwest::header::SET_COOKIE,
            reqwest::header::HeaderValue::from_static("datadome=; Max-Age=0; Path=/"),
        );
        assert_eq!(
            extract_datadome_set_cookie(&headers),
            Some("rotated_tok_1".to_string())
        );

        // Later valid Set-Cookie wins.
        headers.append(
            reqwest::header::SET_COOKIE,
            reqwest::header::HeaderValue::from_static("datadome=rotated_tok_2; Path=/; HttpOnly"),
        );
        assert_eq!(
            extract_datadome_set_cookie(&headers),
            Some("rotated_tok_2".to_string())
        );
    }

    #[tokio::test]
    async fn datadome_set_cookie_rotates_memory_disk_and_subsequent_read_write_headers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(_) => return,
        };
        let addr = match listener.local_addr() {
            Ok(a) => a,
            Err(_) => return,
        };

        let captured = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let captured_srv = Arc::clone(&captured);

        let srv = tokio::spawn(async move {
            for idx in 0..2 {
                let Ok((mut sock, _)) = tokio::time::timeout(
                    Duration::from_secs(2),
                    listener.accept(),
                )
                .await
                .unwrap_or(Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timeout",
                ))) else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req_str = String::from_utf8_lossy(&buf[..n]).into_owned();
                if let Ok(mut g) = captured_srv.lock() {
                    g.push(req_str);
                }
                let resp = if idx == 0 {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: datadome=fresh_dd_999; Path=/; Secure\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"id\":100}"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let tmp_dir = std::env::temp_dir().join(format!(
            "sc_core_dd_rotate_{}",
            std::process::id()
        ));
        let settings_path = tmp_dir.join("settings.json");

        let settings = Arc::new(RwLock::new(AppSettings {
            proxy_enabled: false,
            cached_client_id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
            datadome_cookie: Some("old_dd_111".to_string()),
            ..Default::default()
        }));
        let sc = SoundCloudClient::from_client(
            Arc::clone(&settings),
            Some(settings_path.clone()),
            reqwest::Client::new(),
        );

        let get_url = format!("http://{addr}/playlists/100?client_id=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let get_res = sc
            .execute_api_request(reqwest::Method::GET, &get_url, &[], None, Some("tok-1"))
            .await;
        assert!(get_res.is_ok());

        // In-memory and persisted settings must now carry the rotated datadome value.
        assert_eq!(
            settings.read().ok().and_then(|s| s.datadome_cookie.clone()),
            Some("fresh_dd_999".to_string())
        );
        let disk = AppSettings::load_from_path(&settings_path);
        assert_eq!(
            disk.ok().and_then(|s| s.datadome_cookie),
            Some("fresh_dd_999".to_string())
        );

        // Subsequent write (PUT) must transmit rotated Cookie and consistent browser headers.
        let put_url = format!("http://{addr}/playlists/100?client_id=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let put_res = sc
            .execute_api_request(
                reqwest::Method::PUT,
                &put_url,
                &[],
                Some(serde_json::json!({"playlist": {"tracks": [1]}})),
                Some("tok-1"),
            )
            .await;
        assert!(put_res.is_ok());

        if let Ok(reqs) = captured.lock() {
            assert_eq!(reqs.len(), 2);
            let req0_lc = reqs[0].to_ascii_lowercase();
            let req1_lc = reqs[1].to_ascii_lowercase();
            assert!(req0_lc.contains("cookie: datadome=old_dd_111"));
            assert!(req0_lc.contains("origin: https://soundcloud.com"));
            assert!(req0_lc.contains("sec-fetch-mode: cors"));
            assert!(req1_lc.contains("cookie: datadome=fresh_dd_999"));
            assert!(req1_lc.contains("origin: https://soundcloud.com"));
            assert!(req1_lc.contains("sec-fetch-mode: cors"));
        }

        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
