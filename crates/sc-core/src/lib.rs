//! Pure-Rust core library for SoundCloud API access, settings, Discord RPC, and caching.

pub mod cache;
pub mod cleanup;
pub mod discord_rpc;
pub mod error;
mod github;
pub mod settings;
pub mod soundcloud;
pub mod updater;
pub mod ytdlp;

pub use cache::{calculate_cache_usage, CacheUsage, MediaCache, MediaCacheConfig};
pub use cleanup::{cleanup_legacy_artifacts, CleanupReport, STALE_TEMP_MIN_AGE};
pub use discord_rpc::{DiscordRpcHandle, TrackPayload};
pub use error::{GetMeError, ScError, StreamUnavailableReason};
pub use settings::{
    default_config_dir, default_local_data_dir, default_settings_path, default_themes_dir,
    decoded_proxy_credentials, is_valid_proxy_scheme, normalize_datadome_cookie,
    normalize_oauth_token, preserve_server_managed_fields, redact_credentials_in_text,
    redact_proxy_url, validate_proxy_url, AccentPreset, AppSettings, EqPreset, SnowMode, AnimationFps, RenderBackend,
    ThemeMode, VisualizerMode, DISCORD_APP_ID,
};
pub use soundcloud::{
    build_http_client, classify_m3u8_drm, classify_me_response, classify_transcoding,
    decode_waveform_png, extract_datadome_set_cookie, is_allowed_media_host,
    normalize_waveform_peaks, normalize_waveform_url,
    read_response_bytes_bounded, ProfileUpdateFields, ProxyTestDetails, ResolvedStream,
    SoundCloudClient, CHROME_USER_AGENT, MAX_API_RESPONSE_BYTES, MAX_HTML_RESPONSE_BYTES,
    MAX_WAVEFORM_RESPONSE_BYTES,
};
pub use updater::{
    format_update_error, is_allowed_release_url, is_allowed_update_asset_url,
    is_allowed_update_cdn_url, is_newer_version, launch_staged_update_and_relaunch,
    parse_latest_release, parse_release_sha256_for_file, verify_update_sha256, ReleaseAsset,
    StagedUpdate, UpdateInfo, CURRENT_VERSION, GITHUB_RELEASES_API,
};
pub use ytdlp::{
    download_matched_video_audio, download_or_update_ytdlp, is_allowed_ytdlp_download_url,
    is_supported_symphonia_audio, is_valid_youtube_video_id, is_ytdlp_bot_check_stderr,
    parse_candidates_output, parse_sha256sums_for_file, probe_ytdlp, read_bounded_stdout,
    sanitize_search_query, select_best_candidate, should_attempt_ytdlp_fallback, verify_sha256_hex,
    YtdlpCandidate, YtdlpResolvedAudio, YtdlpResolver, YtdlpSource, YtdlpStatus,
    MAX_YTDLP_STDOUT_BYTES,
};
