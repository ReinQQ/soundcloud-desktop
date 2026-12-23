//! Application settings persistence, validation, and secret redaction.

use crate::error::ScError;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Hardcoded Discord Application ID used for Rich Presence.
pub const DISCORD_APP_ID: &str = "1572112482062045194";

/// Application directory identifier matching the existing Tauri client.
pub const APP_IDENTIFIER: &str = "io.github.reinqq.soundcloud";

/// Default proxy URL stored in freshly initialized settings.
pub const DEFAULT_PROXY_URL: &str = "socks5://127.0.0.1:10808";

const USERINFO_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b':')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Visual theme preference for the native client UI.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Neutral dark-gray palette (default).
    #[default]
    DarkGray,
    /// Pure black AMOLED palette.
    Amoled,
}

/// Unified 2-color accent gradient preset or dynamic cover-driven mode.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreset {
    /// Signature SoundCloud Desktop coral-red gradient (`#FF375F` -> `#E01E37`).
    #[default]
    CoralRed,
    /// Official SoundCloud Media Kit: Orange (`#FF5500`) -> Red (`#EC2E10`).
    SoundCloudFlame,
    /// Official SoundCloud Media Kit: Yellow (`#FFB200`) -> Orange (`#FF5500`).
    SolarPulse,
    /// Official SoundCloud Media Kit: Lime (`#DCF400`) -> Yellow (`#FFB200`).
    AcidLime,
    /// Official SoundCloud Media Kit: Pink (`#FFA4F3`) -> Lavender (`#B3A2F2`).
    NeonBloom,
    /// Official SoundCloud Media Kit: Lavender (`#B3A2F2`) -> Blue (`#4E83DB`).
    ElectricIris,
    /// Official SoundCloud Media Kit: Orange (`#FF5500`) -> Beige (`#98826D`).
    StudioWarmth,
    /// Dynamic 2-color gradient extracted from the currently playing track's cover artwork.
    AdaptiveCoverGlow,
}

impl AccentPreset {
    /// Ordered list of all selectable accent presets for Settings UI display.
    pub const ALL: [Self; 8] = [
        Self::CoralRed,
        Self::SoundCloudFlame,
        Self::SolarPulse,
        Self::AcidLime,
        Self::NeonBloom,
        Self::ElectricIris,
        Self::StudioWarmth,
        Self::AdaptiveCoverGlow,
    ];

    /// Returns a concise user-facing display name for this preset.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CoralRed => "Coral Red",
            Self::SoundCloudFlame => "SoundCloud Flame",
            Self::SolarPulse => "Solar Pulse",
            Self::AcidLime => "Acid Lime",
            Self::NeonBloom => "Neon Bloom",
            Self::ElectricIris => "Electric Iris",
            Self::StudioWarmth => "Studio Warmth",
            Self::AdaptiveCoverGlow => "Adaptive Cover Glow",
        }
    }
}

/// Animation refresh cap. Off leaves playback events independent of UI motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AnimationFps {
    /// Off mode.
    #[serde(rename = "off")]
    Off,
    /// 30 mode.
    #[serde(rename = "30")]
    Fps30,
    /// 60 mode.
    #[default]
    #[serde(rename = "60")]
    Fps60,
    /// 120 mode.
    #[serde(rename = "120")]
    Fps120,
    /// 144 mode.
    #[serde(rename = "144")]
    Fps144,
    /// 240 mode.
    #[serde(rename = "240")]
    Fps240,
}

impl AnimationFps {
    /// Available choices in display order.
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Fps30,
        Self::Fps60,
        Self::Fps120,
        Self::Fps144,
        Self::Fps240,
    ];

    /// Maximum number of updates per second.
    pub const fn target_fps(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::Fps30 => Some(30),
            Self::Fps60 => Some(60),
            Self::Fps120 => Some(120),
            Self::Fps144 => Some(144),
            Self::Fps240 => Some(240),
        }
    }

    /// Compact settings label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fps30 => "30",
            Self::Fps60 => "60",
            Self::Fps120 => "120",
            Self::Fps144 => "144",
            Self::Fps240 => "240",
        }
    }
}

/// Graphics API used when starting the native client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RenderBackend {
    /// Vulkan graphics.
    #[default]
    #[serde(rename = "vulkan")]
    Vulkan,
    /// Direct3D 12 graphics.
    #[serde(rename = "dx12")]
    Dx12,
}

impl RenderBackend {
    /// WGPU_BACKEND selection.
    pub const fn as_wgpu_env(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::Dx12 => "dx12",
        }
    }

    /// Display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan",
            Self::Dx12 => "DX12",
        }
    }
}

/// Falling snow overlay density preset.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SnowMode {
    /// Disabled (`0 Hz`, zero overlay layers).
    Off,
    /// Subtle light snowfall (enabled by default).
    #[default]
    Light,
    /// Dense layered snowfall.
    Heavy,
}

impl SnowMode {
    /// Ordered list of selectable snow presets.
    pub const ALL: [Self; 3] = [Self::Off, Self::Light, Self::Heavy];

    /// Concise display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Light => "Light",
            Self::Heavy => "Heavy",
        }
    }
}

/// Live PCM audio visualizer rendering style.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VisualizerMode {
    /// Visualizer disabled (`0 Hz` when no other animation is active).
    Off,
    /// Reactive accent glow behind the player dock and active track cover art.
    PlayerGlow,
    /// Minimalist 20-band gradient spectrum bars inside the bottom player dock.
    #[default]
    MinimalBars,
}

impl VisualizerMode {
    /// Ordered list of selectable visualizer modes.
    pub const ALL: [Self; 3] = [Self::Off, Self::PlayerGlow, Self::MinimalBars];

    /// Concise display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::PlayerGlow => "Player Glow",
            Self::MinimalBars => "Minimal Bars",
        }
    }
}

/// Built-in 5-band equalizer presets (`60 Hz`, `230 Hz`, `910 Hz`, `3.6 kHz`, `14 kHz`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum EqPreset {
    /// Neutral flat response (`0 dB` across all bands).
    #[default]
    Flat,
    /// Warm low-end lift.
    BassBoost,
    /// Clear midrange vocal focus.
    Vocal,
    /// Punchy sub-bass and crisp highs.
    Electronic,
    /// Gentle bass reduction and midrange presence for quiet listening.
    LateNight,
    /// User-adjusted custom 5-band curve.
    Custom,
}

impl EqPreset {
    /// Built-in selectable presets displayed in the Settings EQ bar.
    pub const BUILTIN: [Self; 5] = [
        Self::Flat,
        Self::BassBoost,
        Self::Vocal,
        Self::Electronic,
        Self::LateNight,
    ];

    /// Concise display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::BassBoost => "Bass Boost",
            Self::Vocal => "Vocal",
            Self::Electronic => "Electronic",
            Self::LateNight => "Late Night",
            Self::Custom => "Custom",
        }
    }

    /// Returns the 5-band gain curve in dB (`-12.0..=12.0`) for built-in presets.
    #[must_use]
    pub const fn gains_db(self) -> [f32; 5] {
        match self {
            Self::Flat | Self::Custom => [0.0, 0.0, 0.0, 0.0, 0.0],
            Self::BassBoost => [6.0, 3.5, 0.0, 1.0, 2.0],
            Self::Vocal => [-2.0, 1.0, 4.5, 3.5, 1.0],
            Self::Electronic => [5.0, 2.0, -1.0, 3.0, 4.5],
            Self::LateNight => [-3.0, 2.0, 3.0, 1.5, -2.5],
        }
    }
}

/// Persisted application configuration stored as UTF-8 JSON without BOM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    /// Whether outbound HTTP and media traffic routes through [`Self::proxy_url`].
    pub proxy_enabled: bool,
    /// Proxy endpoint URL (`http`, `https`, `socks4`, `socks4a`, `socks5`, `socks5h`).
    pub proxy_url: String,
    /// Whether Discord Rich Presence updates are emitted.
    pub discord_rpc_enabled: bool,
    /// Fixed Discord application ID (always forced to [`DISCORD_APP_ID`]).
    pub discord_app_id: String,
    /// Legacy ad-block flag preserved for compatibility with existing Tauri settings.
    pub adblock_enabled: bool,
    /// Legacy dark-theme flag preserved for compatibility with existing Tauri settings.
    pub dark_theme_enabled: bool,
    /// Selected native UI theme (`"dark_gray"` or `"amoled"`).
    pub theme: ThemeMode,
    /// Selected 2-color accent gradient preset or `"adaptive_cover_glow"`.
    #[serde(default)]
    pub accent_preset: AccentPreset,
    /// Optional path to a user-selected custom background image or animated GIF/WebP stored in `themes/`.
    #[serde(default)]
    pub custom_bg_path: Option<String>,
    /// Dark readability scrim over custom background (`0.0..=0.90`, default `0.55`).
    #[serde(default = "default_bg_dim")]
    pub bg_dim: f32,
    /// One-shot Gaussian/box blur radius in pixels for custom background (`0..=24`, default `0`).
    #[serde(default)]
    pub bg_blur: u8,
    /// Translucent panel opacity over custom backgrounds (`0.35..=1.0`, default `0.86`).
    #[serde(default = "default_panel_opacity")]
    pub panel_opacity: f32,
    /// Auto-match the active 2-color accent gradient from the custom background image.
    #[serde(default)]
    pub bg_auto_accent: bool,
    /// Subtle radial canvas ambient glow intensity (`0.0..=1.0`, default `0.25`; `0.0` = Off / pure AMOLED).
    #[serde(default = "default_ambient_glow_intensity")]
    pub ambient_glow_intensity: f32,
    /// Falling snow overlay mode (`off`, `light`, `heavy`).
    #[serde(default)]
    pub snow_mode: SnowMode,
    /// Preferred UI refresh cap.
    #[serde(default)]
    pub animation_fps: AnimationFps,
    /// Preferred graphics API.
    #[serde(default)]
    pub render_backend: RenderBackend,
    /// Live PCM audio visualizer mode (`off`, `player_glow`, `minimal_bars`).
    #[serde(default)]
    pub visualizer_mode: VisualizerMode,
    /// Whether the real-time 5-band biquad EQ is active (`false` = bypassed).
    #[serde(default)]
    pub eq_enabled: bool,
    /// Active 5-band equalizer preset name.
    #[serde(default)]
    pub eq_preset: EqPreset,
    /// 5-band equalizer gains in dB (`60 Hz`, `230 Hz`, `910 Hz`, `3.6 kHz`, `14 kHz`, `-12..=12`).
    #[serde(default)]
    pub eq_bands_db: [f32; 5],
    /// Whether smooth RMS/peak volume normalization is enabled.
    #[serde(default)]
    pub volume_normalization: bool,
    /// Whether OS-level Windows global hotkeys are registered for playback/like while unfocused.
    #[serde(default)]
    pub global_hotkeys_enabled: bool,
    /// Optional preferred audio output device name; `None` uses the system default.
    pub audio_device: Option<String>,
    /// Output volume normalized to `0.0..=1.0`.
    pub volume: f32,
    /// Whether closing the main window minimizes to the system tray instead of exiting.
    pub minimize_to_tray: bool,
    /// Opt-in fallback via local `yt-dlp` for confirmed `WidevineDrm` tracks only.
    #[serde(default = "default_true")]
    pub ytdlp_fallback_enabled: bool,
    /// Runtime indicator showing whether the configured proxy is active.
    pub proxy_active: bool,
    /// Server-managed SoundCloud OAuth token.
    pub oauth_token: Option<String>,
    /// Server-managed cached SoundCloud web `client_id`.
    pub cached_client_id: Option<String>,
    /// Server-managed DataDome session cookie value.
    pub datadome_cookie: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            proxy_enabled: false,
            proxy_url: DEFAULT_PROXY_URL.to_string(),
            discord_rpc_enabled: true,
            discord_app_id: DISCORD_APP_ID.to_string(),
            adblock_enabled: true,
            dark_theme_enabled: true,
            theme: ThemeMode::DarkGray,
            accent_preset: AccentPreset::CoralRed,
            custom_bg_path: None,
            bg_dim: default_bg_dim(),
            bg_blur: 0,
            panel_opacity: default_panel_opacity(),
            bg_auto_accent: false,
            ambient_glow_intensity: default_ambient_glow_intensity(),
            snow_mode: SnowMode::Light,
            animation_fps: AnimationFps::Fps60,
            render_backend: RenderBackend::Vulkan,
            visualizer_mode: VisualizerMode::MinimalBars,
            eq_enabled: false,
            eq_preset: EqPreset::Flat,
            eq_bands_db: [0.0; 5],
            volume_normalization: false,
            global_hotkeys_enabled: false,
            audio_device: None,
            volume: 1.0,
            minimize_to_tray: true,
            ytdlp_fallback_enabled: true,
            proxy_active: false,
            oauth_token: None,
            cached_client_id: None,
            datadome_cookie: None,
        }
    }
}

const fn default_true() -> bool {
    true
}

const fn default_bg_dim() -> f32 {
    0.55
}

const fn default_panel_opacity() -> f32 {
    0.86
}

const fn default_ambient_glow_intensity() -> f32 {
    0.25
}

/// Returns the default configuration directory matching the existing Tauri app.
#[must_use]
pub fn default_config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(APP_IDENTIFIER))
}

/// Returns the default local data directory matching the existing Tauri app.
#[must_use]
pub fn default_local_data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(APP_IDENTIFIER))
}

/// Returns the user-uploaded custom theme backgrounds directory (`%LOCALAPPDATA%\io.github.reinqq.soundcloud\themes`).
#[must_use]
pub fn default_themes_dir() -> Option<PathBuf> {
    default_local_data_dir().map(|d| d.join("themes"))
}

/// Returns the default path to `settings.json`.
#[must_use]
pub fn default_settings_path() -> Option<PathBuf> {
    default_config_dir().map(|d| d.join("settings.json"))
}

/// Checks whether `url` begins with a supported proxy scheme.
#[must_use]
pub fn is_valid_proxy_scheme(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks4://")
        || lower.starts_with("socks4a://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
}

/// Normalizes a pasted `oauth_token` cookie, header, or raw token value.
#[must_use]
pub fn normalize_oauth_token(raw: &str) -> String {
    let mut s = raw.trim();
    s = s.trim_matches(|c| c == '"' || c == '\'').trim();

    let lower = s.to_ascii_lowercase();
    if lower.starts_with("oauth_token=") {
        s = &s["oauth_token=".len()..];
    } else if lower.starts_with("oauth ") {
        s = &s["oauth ".len()..];
    } else if lower.starts_with("bearer ") {
        s = &s["bearer ".len()..];
    }

    if let Some((before_semi, _)) = s.split_once(';') {
        s = before_semi;
    }

    s.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim()
        .to_string()
}

/// Copies server-managed authentication and anti-bot fields from `current` into `target`.
pub fn preserve_server_managed_fields(target: &mut AppSettings, current: &AppSettings) {
    target.oauth_token = current.oauth_token.clone();
    target.cached_client_id = current.cached_client_id.clone();
    target.datadome_cookie = current.datadome_cookie.clone();
}

/// Redacts any password embedded in a proxy URL while keeping scheme, username, and host.
#[must_use]
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Ok(mut parsed) = validate_proxy_url(trimmed) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some("***"));
        }
        return parsed.to_string();
    }

    if let Ok(mut parsed) = url::Url::parse(trimmed) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some("***"));
        }
        return parsed.to_string();
    }

    if let Some((prefix, rest)) = split_scheme(trimmed)
        && let Some((creds, host)) = rest.rsplit_once('@')
        && let Some((user, _pass)) = creds.split_once(':')
    {
        return format!("{prefix}{user}:***@{host}");
    }

    if let Some((creds, host)) = trimmed.rsplit_once('@')
        && let Some((user, _pass)) = creds.split_once(':')
    {
        return format!("{user}:***@{host}");
    }

    trimmed.to_string()
}

/// Redacts credentials inside any proxy URLs appearing in diagnostic or error text.
#[must_use]
pub fn redact_credentials_in_text(text: &str) -> String {
    static CRED_URL_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re = CRED_URL_RE
        .get_or_init(|| {
            // Greedy up to the last '@' before whitespace or '/' so passwords containing '@'
            // are redacted without spanning across a second URL later in the message.
            Regex::new(r"(?i)\b((?:https?|socks(?:4a?|5h?))://[^/\s:@]+):([^/\s]+)@").ok()
        })
        .as_ref();

    match re {
        Some(regex) => regex.replace_all(text, "$1:***@").into_owned(),
        None => text.to_string(),
    }
}

/// Returns decoded `(username, password)` credentials from a parsed proxy URL.
#[must_use]
pub fn decoded_proxy_credentials(parsed: &url::Url) -> (String, String) {
    let user = percent_decode_str(parsed.username())
        .decode_utf8_lossy()
        .into_owned();
    let pass = parsed
        .password()
        .map(|p| percent_decode_str(p).decode_utf8_lossy().into_owned())
        .unwrap_or_default();
    (user, pass)
}

fn split_scheme(raw: &str) -> Option<(&str, &str)> {
    raw.find("://").map(|idx| (&raw[..idx + 3], &raw[idx + 3..]))
}

fn has_explicit_port(host_port: &str) -> bool {
    if let Some(rest) = host_port.strip_prefix('[') {
        if let Some((_, after_bracket)) = rest.split_once(']') {
            return after_bracket
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok());
        }
        return false;
    }
    host_port
        .rsplit_once(':')
        .is_some_and(|(_, p)| !p.is_empty() && p.parse::<u16>().is_ok())
}

/// Validates and normalizes a proxy URL, supporting `@` and special characters in passwords.
///
/// Missing schemes default to `socks5://`. Userinfo credentials are percent-decoded first
/// and re-encoded before parsing so passwords containing `@`, `:`, `/`, `?`, `#`, or `%`
/// round-trip accurately through [`url::Url`] and [`decoded_proxy_credentials`].
///
/// # Errors
///
/// Returns [`ScError::InvalidInput`] if the URL is empty, uses an unsupported scheme, has
/// malformed credentials, or omits a host or port.
pub fn validate_proxy_url(raw: &str) -> Result<url::Url, ScError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ScError::InvalidInput("proxy url cannot be empty".to_string()));
    }

    let (scheme, rest) = if let Some((prefix, after)) = split_scheme(trimmed) {
        let scheme_name = prefix.trim_end_matches("://").to_ascii_lowercase();
        if !matches!(
            scheme_name.as_str(),
            "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
        ) {
            return Err(ScError::InvalidInput(format!(
                "unsupported proxy scheme '{scheme_name}'"
            )));
        }
        (scheme_name, after)
    } else {
        ("socks5".to_string(), trimmed)
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let suffix = &rest[authority_end..];

    let (encoded_userinfo, host_port) = if let Some((creds, hp)) = authority.rsplit_once('@') {
        let Some((raw_user, raw_pass)) = creds.split_once(':') else {
            return Err(ScError::InvalidInput(
                "proxy credentials missing ':' between username and password".to_string(),
            ));
        };
        let user = percent_decode_str(raw_user)
            .decode_utf8_lossy()
            .into_owned();
        if user.is_empty() {
            return Err(ScError::InvalidInput(
                "proxy username cannot be empty".to_string(),
            ));
        }
        let pass = percent_decode_str(raw_pass)
            .decode_utf8_lossy()
            .into_owned();
        let enc_user = utf8_percent_encode(&user, USERINFO_ENCODE_SET);
        let enc_pass = utf8_percent_encode(&pass, USERINFO_ENCODE_SET);
        (Some(format!("{enc_user}:{enc_pass}@")), hp)
    } else {
        (None, authority)
    };

    if host_port.is_empty() {
        return Err(ScError::InvalidInput(
            "proxy url must specify a host".to_string(),
        ));
    }
    if !has_explicit_port(host_port) {
        return Err(ScError::InvalidInput(
            "proxy url must specify a port".to_string(),
        ));
    }

    let full_url = match encoded_userinfo {
        Some(userinfo) => format!("{scheme}://{userinfo}{host_port}{suffix}"),
        None => format!("{scheme}://{host_port}{suffix}"),
    };

    let parsed = url::Url::parse(&full_url).map_err(|e| {
        ScError::InvalidInput(format!(
            "invalid proxy url format: {}",
            redact_credentials_in_text(&e.to_string())
        ))
    })?;

    if parsed.host().is_none() {
        return Err(ScError::InvalidInput(
            "proxy url must specify a host".to_string(),
        ));
    }
    Ok(parsed)
}

/// Normalizes a pasted `datadome` cookie value so it is safe to emit as `Cookie: datadome=<val>`.
///
/// Strips surrounding whitespace/quotes, optional leading `Cookie:` and repeated `datadome=`
/// prefixes (case-insensitive), truncates at the first `;` attribute delimiter, and removes
/// ASCII control characters.
#[must_use]
pub fn normalize_datadome_cookie(raw: &str) -> String {
    let mut s = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    s = s.trim().trim_matches('"').trim_matches('\'').trim().to_string();
    if let Some((head, _)) = s.split_once(';') {
        s = head.trim().to_string();
    }
    loop {
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("cookie:") {
            s = s[7..].trim_start().to_string();
            continue;
        }
        if lower.starts_with("datadome=") {
            s = s[9..].trim_start().to_string();
            continue;
        }
        break;
    }
    s = s.trim().trim_matches('"').trim_matches('\'').trim().to_string();
    s.split(';').next().unwrap_or("").trim().to_string()
}

fn trim_non_empty(value: &mut Option<String>) {
    if let Some(s) = value.as_ref() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            *value = None;
        } else if trimmed.len() != s.len() {
            *value = Some(trimmed.to_string());
        }
    }
}

fn normalize_optional_datadome(value: &mut Option<String>) {
    if let Some(s) = value.as_ref() {
        let clean = normalize_datadome_cookie(s);
        if clean.is_empty() {
            *value = None;
        } else if clean != *s {
            *value = Some(clean);
        }
    }
}

impl AppSettings {
    /// Loads settings from `path`, returning defaults **only** on [`std::io::ErrorKind::NotFound`].
    ///
    /// Corrupt JSON or other I/O failures return an error without modifying or overwriting the file.
    ///
    /// # Errors
    ///
    /// Returns [`ScError::Parse`] on malformed JSON or [`ScError::Io`] on non-`NotFound` read errors.
    pub fn load_from_path(path: &Path) -> Result<Self, ScError> {
        let mut last_err: Option<std::io::Error> = None;

        for attempt in 0..3 {
            match fs::read_to_string(path) {
                Ok(content) => {
                    let clean_content = content.trim_start_matches('\u{feff}');
                    let mut settings = serde_json::from_str::<Self>(clean_content).map_err(|e| {
                        ScError::Parse(format!("failed to parse settings file: {e}"))
                    })?;
                    settings.discord_app_id = DISCORD_APP_ID.to_string();
                    settings.volume = sanitize_volume(settings.volume);
                    settings.sanitize_visual_fields();
                    normalize_optional_datadome(&mut settings.datadome_cookie);
                    return Ok(settings);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Self::default());
                }
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                }
            }
        }

        let err_msg = last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown read error".to_string());
        Err(ScError::Io(format!(
            "failed to read settings from {}: {err_msg}",
            path.display()
        )))
    }

    /// Atomically persists settings as UTF-8 JSON without BOM using a sibling temp file,
    /// `sync_all()`, and rename.
    ///
    /// # Errors
    ///
    /// Returns [`ScError::Parse`] on serialization failure or [`ScError::Io`] on filesystem failure.
    pub fn save_to_path(path: &Path, settings: &Self) -> Result<(), ScError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|e| ScError::Io(format!("failed to create config dir: {e}")))?;

        let mut to_save = settings.clone();
        to_save.discord_app_id = DISCORD_APP_ID.to_string();
        to_save.volume = sanitize_volume(to_save.volume);
        to_save.sanitize_visual_fields();

        let json = serde_json::to_string_pretty(&to_save)
            .map_err(|e| ScError::Parse(format!("failed to serialize settings: {e}")))?;

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.json");
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!("{file_name}.{}.{seq}.tmp", std::process::id()));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ScError::Io(format!(
                "failed to write temporary settings file: {e}"
            )));
        }

        let mut rename_err: Option<std::io::Error> = None;
        for attempt in 0..3 {
            match fs::rename(&tmp_path, path) {
                Ok(()) => return Ok(()),
                Err(err)
                    if attempt < 2
                        && matches!(
                            err.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::WouldBlock
                        ) =>
                {
                    rename_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => {
                    rename_err = Some(err);
                    break;
                }
            }
        }

        let _ = fs::remove_file(&tmp_path);
        let err_msg = rename_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown rename error".to_string());
        Err(ScError::Io(format!(
            "failed to atomically persist settings to {}: {err_msg}",
            path.display()
        )))
    }

    /// Asynchronously persists settings to `path` on a blocking worker thread.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if serialization, disk write, rename, or task join fails.
    pub async fn save_to_path_async(path: PathBuf, settings: Self) -> Result<(), ScError> {
        tokio::task::spawn_blocking(move || Self::save_to_path(&path, &settings))
            .await
            .map_err(|e| ScError::Io(format!("settings save task failed: {e}")))?
    }

    /// Normalizes editable settings fields and clamps numeric bounds.
    pub fn validate_and_sanitize(&mut self) {
        self.proxy_url = self.proxy_url.trim().to_string();
        if self.proxy_url.is_empty() {
            self.proxy_url = DEFAULT_PROXY_URL.to_string();
        } else if !is_valid_proxy_scheme(&self.proxy_url) {
            self.proxy_url = format!("socks5://{}", self.proxy_url);
        }
        self.discord_app_id = DISCORD_APP_ID.to_string();
        self.volume = sanitize_volume(self.volume);
        self.sanitize_visual_fields();
        trim_non_empty(&mut self.audio_device);
        trim_non_empty(&mut self.oauth_token);
        trim_non_empty(&mut self.cached_client_id);
        normalize_optional_datadome(&mut self.datadome_cookie);
    }

    fn sanitize_visual_fields(&mut self) {
        trim_non_empty(&mut self.custom_bg_path);
        self.bg_dim = sanitize_unit_range(self.bg_dim, 0.0, 0.90, default_bg_dim());
        self.bg_blur = self.bg_blur.min(24);
        self.panel_opacity =
            sanitize_unit_range(self.panel_opacity, 0.35, 1.0, default_panel_opacity());
        self.ambient_glow_intensity = sanitize_unit_range(
            self.ambient_glow_intensity,
            0.0,
            1.0,
            default_ambient_glow_intensity(),
        );
        for gain in &mut self.eq_bands_db {
            *gain = sanitize_unit_range(*gain, -12.0, 12.0, 0.0);
        }
    }
}

fn sanitize_unit_range(val: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if val.is_finite() {
        val.clamp(min, max)
    } else {
        fallback
    }
}

fn sanitize_volume(vol: f32) -> f32 {
    if vol.is_finite() {
        vol.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("{prefix}_{}_{seq}", std::process::id()))
    }

    #[test]
    fn motion_preferences_migrate_and_roundtrip() -> Result<(), serde_json::Error> {
        let legacy: AppSettings = serde_json::from_str(r#"{"snow_mode":"off"}"#)?;
        assert_eq!(legacy.snow_mode, SnowMode::Off);
        for settings in [legacy, AppSettings::default()] {
            assert_eq!(settings.animation_fps, AnimationFps::Fps60);
            assert_eq!(settings.render_backend, RenderBackend::Vulkan);
        }
        for fps in AnimationFps::ALL {
            let value = serde_json::to_value(fps)?;
            assert_eq!(value, fps.label().to_lowercase());
            assert_eq!(serde_json::from_value::<AnimationFps>(value)?, fps);
        }
        for api in [RenderBackend::Vulkan, RenderBackend::Dx12] {
            let value = serde_json::to_value(api)?;
            assert_eq!(value, api.as_wgpu_env());
            assert_eq!(serde_json::from_value::<RenderBackend>(value)?, api);
        }
        Ok(())
    }

    #[test]
    fn default_settings_values() {
        let s = AppSettings::default();
        assert!(!s.proxy_enabled);
        assert_eq!(s.proxy_url, "socks5://127.0.0.1:10808");
        assert!(s.discord_rpc_enabled);
        assert_eq!(s.discord_app_id, DISCORD_APP_ID);
        assert!(s.adblock_enabled);
        assert!(s.dark_theme_enabled);
        assert_eq!(s.theme, ThemeMode::DarkGray);
        assert_eq!(s.audio_device, None);
        assert!((s.volume - 1.0).abs() < f32::EPSILON);
        assert!(s.minimize_to_tray);
        assert_eq!(s.oauth_token, None);
        assert_eq!(s.cached_client_id, None);
        assert_eq!(s.datadome_cookie, None);
    }

    #[test]
    fn theme_mode_serde_values() {
        let gray = serde_json::to_string(&ThemeMode::DarkGray);
        assert_eq!(gray.ok().as_deref(), Some("\"dark_gray\""));
        let amoled = serde_json::to_string(&ThemeMode::Amoled);
        assert_eq!(amoled.ok().as_deref(), Some("\"amoled\""));
        let adaptive = serde_json::to_string(&AccentPreset::AdaptiveCoverGlow);
        assert_eq!(adaptive.ok().as_deref(), Some("\"adaptive_cover_glow\""));
        let flame = serde_json::to_string(&AccentPreset::SoundCloudFlame);
        assert_eq!(flame.ok().as_deref(), Some("\"sound_cloud_flame\""));
        // Missing Stage 1 & 2 visual fields deserialize cleanly to defaults.
        let legacy: Result<AppSettings, _> = serde_json::from_str(r#"{"theme":"amoled"}"#);
        let parsed = legacy.ok();
        assert_eq!(parsed.as_ref().map(|s| s.accent_preset), Some(AccentPreset::CoralRed));
        assert_eq!(parsed.as_ref().map(|s| s.snow_mode), Some(SnowMode::Light));
        // Explicitly saved `"snow_mode": "off"` must still be respected.
        let explicit_off: Result<AppSettings, _> = serde_json::from_str(r#"{"snow_mode":"off"}"#);
        assert_eq!(
            explicit_off.ok().map(|s| s.snow_mode),
            Some(SnowMode::Off)
        );
        assert_eq!(AppSettings::default().snow_mode, SnowMode::Light);
        assert_eq!(
            parsed.as_ref().map(|s| s.visualizer_mode),
            Some(VisualizerMode::MinimalBars)
        );
        assert_eq!(parsed.as_ref().and_then(|s| s.custom_bg_path.as_deref()), None);
        if let Some(mut s) = parsed {
            assert!((s.bg_dim - 0.55).abs() < 1e-4);
            assert!((s.ambient_glow_intensity - 0.25).abs() < 1e-4);
            s.bg_dim = 4.0;
            s.bg_blur = 99;
            s.panel_opacity = 0.05;
            s.ambient_glow_intensity = f32::NAN;
            s.validate_and_sanitize();
            assert!((s.bg_dim - 0.90).abs() < 1e-4);
            assert_eq!(s.bg_blur, 24);
            assert!((s.panel_opacity - 0.35).abs() < 1e-4);
            assert!((s.ambient_glow_intensity - 0.25).abs() < 1e-4);
        }
    }

    #[test]
    fn proxy_url_validation_and_special_chars() {
        assert!(validate_proxy_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_proxy_url("https://proxy.example.com:8443").is_ok());
        assert!(validate_proxy_url("http://proxy.example.com:80").is_ok());
        assert!(validate_proxy_url("https://proxy.example.com:443").is_ok());
        assert!(validate_proxy_url("socks4://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("socks4a://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("socks5://127.0.0.1:10808").is_ok());
        assert!(validate_proxy_url("socks5h://user:pass@127.0.0.1:8080").is_ok());
        assert!(validate_proxy_url("http://[::1]:8080").is_ok());

        let auto_prefixed = validate_proxy_url("user:pass@127.0.0.1:8080");
        assert!(auto_prefixed.is_ok());
        assert_eq!(
            auto_prefixed.as_ref().ok().map(|u| u.scheme()),
            Some("socks5")
        );

        let at_in_pass = validate_proxy_url("http://user:p@ss:word@127.0.0.1:8080");
        assert!(at_in_pass.is_ok());
        if let Ok(parsed) = at_in_pass {
            assert_eq!(parsed.host_str(), Some("127.0.0.1"));
            assert_eq!(parsed.port(), Some(8080));
            assert_eq!(
                decoded_proxy_credentials(&parsed),
                ("user".to_string(), "p@ss:word".to_string())
            );
        }

        let pct_encoded = validate_proxy_url("socks5h://user:p%40ss%21word@127.0.0.1:8080");
        assert!(pct_encoded.is_ok());
        if let Ok(parsed) = pct_encoded {
            assert_eq!(
                decoded_proxy_credentials(&parsed),
                ("user".to_string(), "p@ss!word".to_string())
            );
        }

        assert!(validate_proxy_url("").is_err());
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
        assert!(validate_proxy_url("useronly@127.0.0.1:8080").is_err());
        assert!(validate_proxy_url("http://useronly@127.0.0.1:8080").is_err());
        assert!(validate_proxy_url("http://:pass@127.0.0.1:8080").is_err());
        assert!(validate_proxy_url("http://127.0.0.1").is_err());
    }

    #[test]
    fn redaction_hides_simple_and_special_passwords() {
        assert_eq!(
            redact_proxy_url("http://user:pass@127.0.0.1:8080"),
            "http://user:***@127.0.0.1:8080/"
        );
        let redacted_at = redact_proxy_url("http://user:p@ss:word@127.0.0.1:8080");
        assert!(!redacted_at.contains("p@ss"));
        assert!(!redacted_at.contains("p%40ss"));
        assert!(redacted_at.contains("user:***@127.0.0.1:8080"));

        let raw = "failed via socks5h://alice:s3cr3t@10.0.0.1:1080 and http://bob:p@ss:2@127.0.0.1:8080/";
        let sanitized = redact_credentials_in_text(raw);
        assert!(!sanitized.contains("s3cr3t"));
        assert!(!sanitized.contains("p@ss:2"));
        assert!(sanitized.contains("socks5h://alice:***@10.0.0.1:1080"));
        assert!(sanitized.contains("http://bob:***@127.0.0.1:8080/"));
    }

    #[test]
    fn atomic_save_and_load_settings_without_bom() {
        let dir = unique_temp_dir("sc_core_settings_atomic");
        let path = dir.join("settings.json");
        let s = AppSettings {
            oauth_token: Some("2-test-token-123".to_string()),
            theme: ThemeMode::Amoled,
            audio_device: Some("Speakers".to_string()),
            volume: 0.75,
            minimize_to_tray: false,
            ..Default::default()
        };

        assert!(AppSettings::save_to_path(&path, &s).is_ok());
        let saved_bytes = fs::read(&path);
        assert!(saved_bytes.is_ok());
        if let Ok(bytes) = saved_bytes {
            assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        }

        let loaded = AppSettings::load_from_path(&path);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            assert_eq!(loaded.oauth_token.as_deref(), Some("2-test-token-123"));
            assert_eq!(loaded.theme, ThemeMode::Amoled);
            assert_eq!(loaded.audio_device.as_deref(), Some("Speakers"));
            assert!((loaded.volume - 0.75).abs() < f32::EPSILON);
            assert!(!loaded.minimize_to_tray);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_path_returns_default_only_on_not_found() {
        let dir = unique_temp_dir("sc_core_settings_errors");
        let missing = dir.join("missing.json");
        let loaded_missing = AppSettings::load_from_path(&missing);
        assert_eq!(loaded_missing.ok(), Some(AppSettings::default()));
        assert!(!missing.exists());

        assert!(fs::create_dir_all(&dir).is_ok());
        let corrupt = dir.join("corrupt.json");
        let raw_corrupt = "{not valid json, oauth_token: 2-keep-me";
        assert!(fs::write(&corrupt, raw_corrupt).is_ok());

        let loaded_corrupt = AppSettings::load_from_path(&corrupt);
        assert!(matches!(loaded_corrupt, Err(ScError::Parse(_))));
        assert_eq!(fs::read_to_string(&corrupt).ok().as_deref(), Some(raw_corrupt));

        let with_bom = dir.join("bom.json");
        assert!(fs::write(&with_bom, "\u{feff}{\"oauth_token\":\"2-bom-token\"}").is_ok());
        let loaded_bom = AppSettings::load_from_path(&with_bom);
        assert_eq!(
            loaded_bom.ok().and_then(|s| s.oauth_token),
            Some("2-bom-token".to_string())
        );

        // Passing a directory path yields a non-NotFound I/O error instead of defaults.
        let loaded_dir = AppSettings::load_from_path(&dir);
        assert!(matches!(loaded_dir, Err(ScError::Io(_))));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_and_preserve_credentials() {
        assert_eq!(normalize_oauth_token("  2-test-abc  "), "2-test-abc");
        assert_eq!(normalize_oauth_token("\"2-test-abc\""), "2-test-abc");
        assert_eq!(
            normalize_oauth_token("OAUTH_TOKEN=\"2-test-abc\"; Path=/; HttpOnly"),
            "2-test-abc"
        );
        assert_eq!(normalize_oauth_token("OAuth 2-test-abc"), "2-test-abc");
        assert_eq!(normalize_oauth_token("Bearer 2-test-abc"), "2-test-abc");
        assert_eq!(normalize_oauth_token("   \"\"  "), "");

        let current = AppSettings {
            oauth_token: Some("2-persisted".to_string()),
            cached_client_id: Some("cached_id".to_string()),
            datadome_cookie: Some("dd_val".to_string()),
            ..Default::default()
        };
        let mut incoming = AppSettings {
            proxy_enabled: true,
            oauth_token: None,
            cached_client_id: None,
            datadome_cookie: None,
            ..Default::default()
        };
        incoming.animation_fps = AnimationFps::Fps144;
        incoming.render_backend = RenderBackend::Dx12;
        preserve_server_managed_fields(&mut incoming, &current);
        assert_eq!(incoming.animation_fps, AnimationFps::Fps144);
        assert_eq!(incoming.render_backend, RenderBackend::Dx12);
        assert!(incoming.proxy_enabled);
        assert_eq!(incoming.oauth_token.as_deref(), Some("2-persisted"));
        assert_eq!(incoming.cached_client_id.as_deref(), Some("cached_id"));
        assert_eq!(incoming.datadome_cookie.as_deref(), Some("dd_val"));
    }

    #[test]
    fn normalize_datadome_cookie_handles_prefixes_quotes_and_semicolons() {
        assert_eq!(normalize_datadome_cookie("abc_123"), "abc_123");
        assert_eq!(normalize_datadome_cookie("  datadome=abc_123  "), "abc_123");
        assert_eq!(
            normalize_datadome_cookie("Cookie: datadome=datadome=\"abc_123\"; Path=/; Secure"),
            "abc_123"
        );
        assert_eq!(
            normalize_datadome_cookie("\"datadome=abc_123; Path=/\""),
            "abc_123"
        );
        assert_eq!(normalize_datadome_cookie("  abc\r\n_123\t "), "abc_123");
        assert_eq!(normalize_datadome_cookie("   \"\"  "), "");
        assert_eq!(normalize_datadome_cookie("datadome="), "");
    }
}
