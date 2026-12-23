//! Root `iced 0.14` application state, navigation history, monotonic request guards,
//! async `sc-core` / `sc-audio` orchestration, Discord RPC, SMTC, and system tray.

use crate::artwork::{fetch_and_decode_artwork, ArtworkStore, DecodedArtwork, DIM_CARD, DIM_HERO, DIM_ROW};
use crate::background::{self, BackgroundFrame, DecodedBackground};
use crate::canvas_widgets;
use crate::effects::{self, SnowField, VisualizerState};
use crate::models::{
    encode_image_data_url, hydrate_shelf_playlist_artwork, parse_comment, parse_discover_shelves,
    parse_playlist, parse_search_results, parse_stream_page, parse_track, parse_track_detail,
    parse_user_profile, parse_user_profile_detail, rewrite_proxy_scheme, DiscoverShelf,
    SearchResults, UiComment, UiPlaylist, UiTrack, UiTrackDetail, UiUserProfileDetail, UserProfile,
    MAX_PROFILE_IMAGE_BYTES,
};
use sc_core::{AnimationFps, RenderBackend};
use crate::motion::{MotionState, Easing, ACCENT_TRANSITION_DURATION, TOGGLE_SLIDE_DURATION};
use crate::native::{self, NativeEvent, NativeIntegration, SmtcState, SmtcUpdate};
use crate::theme::{self, AccentGradient, AppPalette, FONT_UI};
use crate::views::{
    home, library, mini_player, modals, player_dock, profile, queue_drawer, search, sidebar,
    titlebar, track_detail,
};
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, StreamExt, stream};
use iced::keyboard::{self, key, Key};
use iced::mouse;
use iced::widget::image::{FilterMethod, Handle as ImageHandle, Image};
use iced::widget::operation;
use iced::{event, window, ContentFit, Element, Event, Length, Size, Subscription, Task, Theme};
use sc_audio::{
    list_output_devices, AudioEngine, PlayerCommand, PlayerEvent, PlayerSnapshot, PlayerState,
    RepeatMode, TrackInfo,
};
use sc_core::{
    cleanup_legacy_artifacts, default_config_dir, default_local_data_dir, default_settings_path,
    default_themes_dir, download_or_update_ytdlp, format_update_error, is_allowed_release_url,
    launch_staged_update_and_relaunch, normalize_datadome_cookie, normalize_oauth_token,
    preserve_server_managed_fields, probe_ytdlp, redact_credentials_in_text, validate_proxy_url,
    AccentPreset, AppSettings, CacheUsage, DiscordRpcHandle, EqPreset, GetMeError, MediaCache,
    MediaCacheConfig, ProfileUpdateFields, ProxyTestDetails, SnowMode, SoundCloudClient,
    StagedUpdate, StreamUnavailableReason, ThemeMode, TrackPayload, UpdateInfo, VisualizerMode,
    YtdlpStatus,
};

fn is_datadome_error(msg: &str) -> bool {
    msg.to_ascii_lowercase().contains("datadome")
}
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

fn proxy_scheme_index(proxy_url: &str) -> f32 {
    let scheme = proxy_url
        .trim()
        .split_once("://")
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();
    match scheme.as_str() {
        "http" => 0.0,
        "https" => 1.0,
        "socks4" | "socks4a" => 2.0,
        _ => 3.0,
    }
}

const DEFAULT_AMBIENT_RGB: [f32; 3] = [0.55, 0.14, 0.19];
const SEARCH_DEBOUNCE_MS: u64 = 260;
const TOAST_TTL_SECS: u64 = 6;
const DRM_SKIP_TOAST_MS: u64 = 2500;
const MAX_DRM_AUTO_SKIPS: u32 = 5;
const MAX_ARTWORK_BATCH: usize = 64;
const MAX_HISTORY_LEN: usize = 64;

fn reset_track_progress(
    snapshot: &mut PlayerSnapshot,
    waveform_track_id: &mut Option<u64>,
    waveform_peaks: &mut Vec<f32>,
) {
    snapshot.position = Duration::ZERO;
    snapshot.duration = Duration::ZERO;
    snapshot.is_alt_source = false;
    snapshot.alt_label = None;
    *waveform_track_id = None;
    waveform_peaks.clear();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrmSkipDecision {
    SkipNext { new_streak: u32 },
    StopBlocked,
}

fn is_stale_track_event(
    event_track_id: u64,
    pending_play_track_id: Option<u64>,
    auth_track_id: Option<u64>,
) -> bool {
    if let Some(expected_id) = pending_play_track_id {
        return event_track_id != expected_id;
    }
    matches!(auth_track_id, Some(active_id) if active_id != event_track_id)
}

fn decide_drm_skip(
    current_streak: u32,
    queue_len: usize,
    current_index: Option<usize>,
    shuffle: bool,
    repeat: RepeatMode,
) -> DrmSkipDecision {
    let has_next = match (queue_len, current_index) {
        (0 | 1, _) => false,
        (len, Some(idx)) => {
            shuffle || idx + 1 < len || matches!(repeat, RepeatMode::All | RepeatMode::One)
        }
        _ => false,
    };
    if has_next && current_streak < MAX_DRM_AUTO_SKIPS {
        DrmSkipDecision::SkipNext {
            new_streak: current_streak.saturating_add(1),
        }
    } else {
        DrmSkipDecision::StopBlocked
    }
}

/// Primary navigation routes inside the floating main stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavRoute {
    /// Discover algorithmic/editorial shelves.
    Home,
    /// Authenticated user's chronological feed.
    Feed,
    /// Library overview (`Liked Tracks` / `Playlists`).
    Library,
    /// Shortcut into Library -> Likes.
    Likes,
    /// Shortcut into Library -> Playlists.
    Playlists,
    /// Search results view.
    Search,
    /// Opened playlist or system-playlist detail.
    PlaylistDetail(String),
    /// Opened track detail view with interactive waveform comment pins.
    TrackDetail(u64),
    /// Opened user/artist profile view.
    Profile(u64),
}

/// Active tab inside [`NavRoute::Search`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    /// Matching tracks.
    Tracks,
    /// Matching playlists.
    Playlists,
    /// Matching artists.
    Artists,
}

/// Active tab inside Library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTab {
    /// Liked tracks list.
    Likes,
    /// User and liked playlists grid.
    Playlists,
}

/// Active tab inside [`NavRoute::Profile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileTab {
    /// Uploaded tracks.
    Tracks,
    /// Created playlists.
    Playlists,
    /// Liked tracks.
    Likes,
}

/// Active tab inside the right-hand Queue & History drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueTab {
    /// Active track and reorderable upcoming queue.
    #[default]
    UpNext,
    /// Recently played tracks in reverse chronological order.
    History,
}

/// Modal dialog currently displayed over the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveModal {
    /// `oauth_token` sign-in and account card.
    SignIn,
    /// Theme, proxy, Discord RPC, audio device, tray, and DataDome settings.
    Settings,
    /// Pick or create a playlist to add a track to.
    AddToPlaylist(u64),
    /// Edit own SoundCloud profile metadata, avatar, and banner.
    EditProfile,
    /// Keyboard shortcuts and Windows global hotkeys cheatsheet (`?`).
    Hotkeys,
}

/// Non-blocking floating toast notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastNotice {
    /// Human-readable message.
    pub message: String,
    /// Optional external HTTPS SoundCloud URL opened on click.
    pub action_url: Option<String>,
    /// Amber lock styling for DRM notices.
    pub is_drm: bool,
    /// Red accent styling for errors.
    pub is_error: bool,
    /// When `true`, renders a compact `Settings` button jumping directly to `Settings -> Advanced`.
    pub open_settings_advanced: bool,
}

/// Picked local image awaiting profile upload.
#[derive(Clone)]
pub struct PickedImage {
    /// Base64 data URL payload for SoundCloud API upload.
    pub data_url: String,
    /// Live decoded preview image handle (bounded to 256px max dimension).
    pub preview: ImageHandle,
}

impl std::fmt::Debug for PickedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickedImage")
            .field("data_url_len", &self.data_url.len())
            .finish()
    }
}

/// Cloneable application messages processed by [`ScApp::update`].
#[derive(Debug, Clone)]
pub enum Message {
    /// No-op completion sentinel for fire-and-forget async tasks.
    Noop,
    // Window & native lifecycle
    /// First window finished opening; initialize tray and fetch HWND for SMTC.
    WindowOpened(window::Id),
    /// Window resized so responsive multi-row card grids reflow cleanly.
    WindowResized(Size),
    /// Win32 `HWND` extracted for SMTC and `minimize_to_tray` hide/restore.
    WindowHandleReady(Option<isize>),
    /// Starts dragging the frameless window.
    DragWindow,
    /// Minimizes the window to taskbar.
    MinimizeWindow,
    /// Toggles maximize/restore.
    ToggleMaximize,
    /// Intercepts close button / `Alt+F4` (`minimize_to_tray` aware).
    CloseWindow,
    /// Explicit application quit with audio/Discord/SMTC/tray teardown.
    QuitApp,
    /// Event received from system tray or hardware SMTC media keys.
    NativeEvent(NativeEvent),
    /// Global UI event captured for hotkeys and mouse Back/Forward buttons.
    GlobalEvent(Event),

    // Navigation & overlays
    /// Switches the main stage route and records Back history.
    Navigate(NavRoute),
    /// Navigates backward in history (`Alt+Left` / `XButton1`).
    NavigateBack,
    /// Navigates forward in history (`Alt+Right` / `XButton2`).
    NavigateForward,
    /// Tracks hovered discover card key.
    CardHovered(Option<String>),
    /// Cursor left this specific card.
    CardLeft(String),
    /// Manual input takes precedence over chevron scrolling.
    CancelShelfScroll,
    /// Hover changed for a stable settings switch index.
    SwitchHover(usize, bool),
    /// Open or close the audio output picker.
    DeviceMenu(bool),
    /// Waveform click (glide) or completed drag (immediate).
    Scrub {
        position: Duration,
        detail: bool,
        dragged: bool,
        hovered: bool,
    },
    /// Toggles the right-hand Queue Drawer.
    ToggleQueueDrawer,
    /// Toggles the main-screen Equalizer popover anchored above the dock's EQ button (`E`).
    ToggleEqPopover,
    /// Closes the main-screen Equalizer popover.
    CloseEqPopover,
    /// Closes the Settings modal and opens the main-screen Equalizer popover.
    OpenEqFromSettings,
    /// Toggles the top-right account popover menu.
    ToggleAccountMenu,
    /// Closes the top-right account popover menu.
    CloseAccountMenu,
    /// Opens the Sign-In modal.
    OpenSignIn,
    /// Opens the Settings modal (`Ctrl+,` or gear icon).
    OpenSettings,
    /// Opens the Settings modal with the Advanced DataDome section expanded.
    OpenSettingsAdvanced,
    /// Opens the Add-to-Playlist modal for a track.
    OpenAddToPlaylist(u64),
    /// Opens the Edit Profile modal for the signed-in user.
    OpenEditProfile,
    /// Closes any active modal.
    CloseModal,

    // Discover, feed, library, playlist
    /// Reloads Discover shelves.
    RefreshDiscover,
    /// Scrolls a Discover horizontal shelf strip left or right.
    ScrollShelf {
        /// Shelf index in `discover_shelves`.
        index: usize,
        /// Horizontal pixel delta (`negative` = left, `positive` = right).
        delta_x: f32,
    },
    /// Discover response arrived.
    DiscoverLoaded {
        /// Auth epoch guarding against stale cross-account responses.
        auth_epoch: u64,
        /// Parsed shelves or error message.
        result: Result<Vec<DiscoverShelf>, String>,
    },
    /// Reloads Feed from page 1.
    RefreshFeed,
    /// Loads the next Feed page using `feed_next_href`.
    LoadMoreFeed,
    /// Feed page response arrived.
    FeedPageLoaded {
        /// Auth epoch guarding against stale cross-account responses.
        auth_epoch: u64,
        /// Monotonic feed sequence guarding against overlapping refresh/pagination.
        seq: u64,
        /// Whether to append instead of replace existing feed tracks.
        append: bool,
        /// Parsed tracks + optional `next_href` or error message.
        result: Result<(Vec<UiTrack>, Option<String>), String>,
    },
    /// Reloads Library likes and playlists.
    RefreshLibrary,
    /// Library response arrived.
    LibraryLoaded {
        /// Discard older refreshes after a playlist edit.
        seq: u64,
        /// Auth epoch guarding against stale cross-account responses.
        auth_epoch: u64,
        /// Parsed likes and playlists or error message.
        result: Result<(Vec<UiTrack>, Vec<UiPlaylist>), String>,
    },
    /// Selects active Library tab.
    SelectLibraryTab(LibraryTab),
    /// Opens a playlist or system-playlist by ID/URN.
    OpenPlaylist(String),
    /// Playlist detail arrived.
    PlaylistLoaded {
        /// Monotonic playlist load sequence.
        seq: u64,
        /// Requested playlist ID or URN.
        id_or_urn: String,
        /// Parsed playlist metadata and hydrated tracks.
        result: Result<(UiPlaylist, Vec<UiTrack>), String>,
    },

    // Track detail & comments
    /// Opens `TrackDetailView` for `track_id`.
    OpenTrackDetail(u64),
    /// Track detail + comments arrived.
    TrackDetailLoaded {
        /// Monotonic track detail sequence.
        seq: u64,
        /// Track detail DTO or error message.
        result: Result<UiTrackDetail, String>,
    },
    /// Fetched waveform peaks for `TrackDetailView`.
    TrackDetailWaveformLoaded {
        /// Monotonic track detail sequence.
        seq: u64,
        /// Track ID matching detail view.
        track_id: u64,
        /// Normalized peaks (`0.0..=1.0`).
        peaks: Vec<f32>,
    },
    /// Seeks active track or starts playback of `TrackDetailView`'s track at `Duration`.
    SeekTrackDetail(Duration),
    /// Seeks immediately if `track` is active, otherwise starts playing it and seeks once ready.
    SeekOrPlayTrackAt {
        /// Target track.
        track: UiTrack,
        /// Desired seek position.
        position: Duration,
    },
    /// Comment composer text changed.
    CommentDraftChanged(String),
    /// Toggles attaching the active track timestamp to posted comments.
    ToggleCommentAttachTime,
    /// Posts the drafted comment to SoundCloud.
    SubmitComment,
    /// Comment post completed.
    CommentPosted {
        /// Monotonic track detail sequence.
        seq: u64,
        /// Posted track ID.
        track_id: u64,
        /// Newly posted comment or error message.
        result: Result<UiComment, String>,
    },
    /// Clicking a tag pill navigates to Search for that tag.
    SearchTag(String),

    // Profile & Edit Profile
    /// Opens `ProfileView` for `user_id`.
    OpenProfile(u64),
    /// Profile detail arrived.
    ProfileLoaded {
        /// Monotonic profile sequence.
        seq: u64,
        /// Parsed profile detail or error message.
        result: Result<UiUserProfileDetail, String>,
    },
    /// Selects active tab inside `ProfileView`.
    SelectProfileTab(ProfileTab),
    /// Toggles follow state on the opened profile.
    ToggleFollow(u64),
    /// Follow toggle finished.
    FollowToggled {
        /// Target user ID.
        user_id: u64,
        /// Target state requested.
        target_following: bool,
        /// Server result.
        result: Result<(), String>,
    },
    /// Draft profile username changed.
    DraftProfileUsernameChanged(String),
    /// Draft profile city changed.
    DraftProfileCityChanged(String),
    /// Draft profile country changed.
    DraftProfileCountryChanged(String),
    /// Draft profile bio changed.
    DraftProfileBioChanged(String),
    /// Opens native file dialog to pick a profile avatar.
    PickProfileAvatar,
    /// Opens native file dialog to pick a profile banner.
    PickProfileBanner,
    /// Native file picker returned a decoded preview + base64 payload.
    ProfileImagePicked {
        /// `"avatar"` or `"banner"`.
        kind: &'static str,
        /// Picked image payload or error string (`Ok(None)` when user cancelled).
        result: Result<Option<PickedImage>, String>,
    },
    /// Saves profile metadata and any picked avatar/banner images.
    SubmitEditProfile,
    /// Profile save/upload completed.
    EditProfileSaved(Result<(), String>),

    // Search
    /// Titlebar search input changed.
    SearchQueryChanged(String),
    /// Debounce timer fired for `search_seq`.
    SearchDebounceFired(u64),
    /// Immediate search submission on Enter.
    SearchSubmit,
    /// Search API response arrived.
    SearchLoaded {
        /// Monotonic query sequence guarding against stale overwrites.
        seq: u64,
        /// Categorized results or error message.
        result: Result<SearchResults, String>,
    },
    /// Switches active Search tab.
    SelectSearchTab(SearchTab),

    // Playback & queue
    /// Replaces queue and starts playing `start_index`.
    PlayTracks {
        /// Track context list.
        tracks: Vec<UiTrack>,
        /// Starting track index.
        start_index: usize,
    },
    /// Plays `tracks` with shuffle enabled starting from a random-ish index.
    ShufflePlayTracks(Vec<UiTrack>),
    /// Plays an existing queue slot.
    PlayQueueIndex(usize),
    /// Removes a track from the queue.
    RemoveQueueIndex(usize),
    /// Reorders an upcoming track inside the queue (`delta: -1` up, `+1` down).
    MoveQueueItem {
        /// Current index in `queue_tracks`.
        index: usize,
        /// Direction step (`-1` or `+1`).
        delta: isize,
    },
    /// Clears all upcoming tracks while keeping the active track playing.
    ClearUpcomingQueue,
    /// Switches between `Up Next` and `History` tabs in the Queue drawer.
    QueueTabSelected(QueueTab),
    /// Replays a track from session Play History.
    PlayHistoryIndex(usize),
    /// Clears session Play History.
    ClearPlayHistory,
    /// Saves the current queue as a private SoundCloud playlist.
    SaveQueueAsPlaylist,
    /// Save-queue-as-playlist request finished.
    QueuePlaylistSaved(Result<String, String>),
    /// Clears the entire queue and stops playback.
    ClearQueue,
    /// Toggles play/pause.
    TogglePlayPause,
    /// Skips to next track.
    NextTrack,
    /// Restarts current track or moves to previous.
    PrevTrack,
    /// Toggles shuffle mode.
    ToggleShuffle,
    /// Cycles repeat mode (`Off -> All -> One -> Off`).
    CycleRepeat,
    /// Seeks to `Duration` requested from `WaveformScrubber` or keyboard.
    SeekRequested(Duration),
    /// Adjusts volume (`0.0..=1.0`).
    VolumeChanged(f32),
    /// Toggles mute without forgetting the previous volume level.
    ToggleMute,
    /// Event received from `sc_audio::AudioEngine`.
    AudioEvent(PlayerEvent),
    /// Broadcast audio event stream lagged by `u64` messages; resync from authoritative snapshot.
    AudioLagged(u64),
    /// Fetched waveform JSON peaks for `track_id`, guarded by monotonic `play_seq`.
    WaveformLoaded {
        /// Monotonic waveform sequence matching the active playback attempt.
        play_seq: u64,
        /// Track ID matching the active track.
        track_id: u64,
        /// Normalized `0.0..=1.0` waveform peaks.
        peaks: Vec<f32>,
    },

    // Artwork
    /// Decoded thumbnail and muted accent returned from worker.
    ArtworkLoaded {
        /// Original artwork URL.
        url: String,
        /// Decoded payload (`None` on fetch/decode error).
        artwork: Option<DecodedArtwork>,
    },

    // Likes & playlists mutations
    /// Optimistically toggles like state for `track_id`.
    ToggleLike(u64),
    /// Server like toggle finished.
    LikeToggled {
        /// Track ID.
        track_id: u64,
        /// Requested target state.
        target_liked: bool,
        /// Server result.
        result: Result<(), String>,
    },
    /// Filter input inside `AddToPlaylistModal`.
    AddPlaylistFilterChanged(String),
    /// Toggles inline `+ New Playlist` form.
    ToggleNewPlaylistCreator,
    /// Draft title for inline playlist creation.
    NewPlaylistTitleChanged(String),
    /// Draft public/private toggle for inline playlist creation.
    NewPlaylistPublicChanged(bool),
    /// Creates a new playlist seeded with `track_id`.
    SubmitNewPlaylist(u64),
    /// Playlist creation finished.
    PlaylistCreated(Result<String, String>),
    /// Membership fetched for an owned playlist with a partial library response.
    PlaylistMembershipLoaded {
        /// Generation of the modal's membership requests.
        seq: u64,
        /// Owned playlist ID.
        playlist_id: i64,
        /// All IDs in order, or a safe error message.
        result: Result<Vec<u64>, String>,
    },
    /// Toggle membership in the open picker.
    TogglePlaylistTrack {
        /// Numeric target playlist ID.
        playlist_id: i64,
        /// Target track.
        track_id: u64,
    },
    /// Remove one occurrence from the current playlist.
    RemovePlaylistRow {
        /// Numeric target playlist ID.
        playlist_id: i64,
        /// Selected track.
        track_id: u64,
        /// Position in the displayed playlist.
        index: usize,
    },
    /// Completion of the sole in-flight playlist edit.
    PlaylistEdited(Result<(), String>),

    // Auth
    /// Updates the pasted `oauth_token` input field.
    TokenInputChanged(String),
    /// Toggles visibility of the masked `oauth_token` input field.
    ToggleTokenReveal,
    /// Verifies and persists the pasted `oauth_token`.
    SubmitToken,
    /// Token verification completed.
    TokenVerified {
        /// Verified normalized token.
        token: String,
        /// Verification result.
        result: Result<UserProfile, GetMeError>,
    },
    /// Startup session verification completed.
    SessionChecked(Result<Option<UserProfile>, GetMeError>),
    /// Signs out and clears user-scoped state.
    SignOut,

    // Settings
    /// Updates the compact search/filter input inside the Settings modal.
    SettingsSearchChanged(String),
    /// Updates draft theme mode.
    DraftThemeChanged(ThemeMode),
    /// Updates draft 2-color accent gradient preset (live preview).
    DraftAccentPresetChanged(AccentPreset),
    /// Opens native file picker for custom background (PNG/JPG/WebP/GIF).
    PickCustomBackground,
    /// Native file picker + copy into `themes/` completed.
    CustomBackgroundPicked(Option<Result<PathBuf, String>>),
    /// Removes the draft custom background (restores solid Dark Gray/AMOLED surface).
    RemoveCustomBackground,
    /// Off-thread custom background decode & one-shot blur finished.
    CustomBackgroundLoaded {
        /// Monotonic background load sequence to drop stale results.
        seq: u64,
        /// Blur radius baked into the decoded frames.
        blur_px: u8,
        /// Decode result.
        result: Result<DecodedBackground, String>,
    },
    /// Updates draft background dim scrim opacity (`0.0..=0.90`).
    DraftBgDimChanged(f32),
    /// Updates draft background blur slider value (`0..=24` px) without running per-frame blur.
    DraftBgBlurChanged(u8),
    /// Recomputes one-shot off-thread blur once the user releases the blur slider.
    CommitDraftBgBlur,
    /// Updates draft panel translucency opacity (`0.35..=1.0`).
    DraftPanelOpacityChanged(f32),
    /// Toggles auto-matching accent gradient from the custom background.
    DraftBgAutoAccentChanged(bool),
    /// Updates draft ambient background glow intensity (`0.0..=1.0`; `0.0` = Off).
    DraftAmbientGlowChanged(f32),
    /// Updates draft falling snow overlay mode (`Off` / `Light` / `Heavy`).
    DraftSnowModeChanged(SnowMode),
    /// Preview a new refresh cap.
    DraftRate(AnimationFps),
    /// Select the graphics API for the next launch.
    DraftBackend(RenderBackend),
    /// Save the complete draft and restart after successful persistence.
    SaveAndRestart,
    /// Updates draft live PCM audio visualizer mode (`Off` / `PlayerGlow` / `MinimalBars`).
    DraftVisualizerModeChanged(VisualizerMode),
    /// Toggles the 5-band equalizer from the main-screen EQ popover and persists immediately.
    EqEnabledChanged(bool),
    /// Applies a built-in EQ preset from the main-screen EQ popover and persists immediately.
    EqPresetSelected(EqPreset),
    /// Adjusts one EQ band gain (`-12..=+12 dB`) from the main-screen EQ popover in real time.
    EqBandChanged {
        /// Band index `0..5`.
        band: usize,
        /// Gain in dB.
        gain_db: f32,
    },
    /// Resets all 5 EQ bands to Flat (`0 dB`) and persists immediately.
    EqResetFlat,
    /// Persists live EQ slider changes when the user releases a slider handle.
    CommitEqSettings,
    /// Toggles smooth volume normalization from the main-screen EQ popover and persists immediately.
    VolumeNormChanged(bool),
    /// Toggles OS-level Windows global hotkeys draft.
    DraftGlobalHotkeysChanged(bool),
    /// Toggles Compact Always-on-Top Mini-Player mode (`Ctrl+M`).
    ToggleMiniPlayer,
    /// Opens the Keyboard Shortcuts cheatsheet modal (`?`).
    OpenHotkeysModal,
    /// Starts 1-click SHA-256-verified self-update download and staging.
    StartSelfUpdate,
    /// 1-click self-update download and SHA-256 verification finished.
    SelfUpdateReady(Result<StagedUpdate, String>),
    /// Window regained OS focus (clears minimized pause flag).
    WindowFocused,
    /// Low-frequency (`<= 30 Hz`) tick advancing animated GIF/WebP background when no 60 Hz tick runs.
    BgFrameTick(Instant),
    /// Background disk cache usage scan completed.
    CacheUsageLoaded(CacheUsage),
    /// Clears cached artwork, waveforms, and theme assets (preserving `settings.json` and `yt-dlp.exe`).
    ClearMediaCache,
    /// Disk/memory cache clear finished.
    MediaCacheCleared(Result<CacheUsage, String>),
    /// Updates draft proxy toggle.
    DraftProxyEnabledChanged(bool),
    /// Protocol pill clicked (`http`, `https`, `socks4`, `socks5`).
    DraftProxySchemeSelected(&'static str),
    /// Updates draft proxy URL string.
    DraftProxyUrlChanged(String),
    /// Toggles visibility of the masked proxy URL input field.
    ToggleProxyReveal,
    /// Updates draft Discord RPC toggle.
    DraftDiscordEnabledChanged(bool),
    /// Updates draft minimize-to-tray toggle.
    DraftMinimizeToTrayChanged(bool),
    /// Updates draft opt-in `yt-dlp` fallback toggle for `WidevineDrm` tracks.
    DraftYtdlpFallbackChanged(bool),
    /// Background `yt-dlp` availability probe completed.
    YtdlpProbed {
        /// Generation before the most recent installation.
        seq: u64,
        /// Discovered binary, if any.
        status: YtdlpStatus,
    },
    /// Starts SHA-256-verified in-app download or update of official `yt-dlp.exe`.
    DownloadYtdlp,
    /// In-app `yt-dlp` download/update finished.
    YtdlpDownloadFinished(Result<YtdlpStatus, String>),
    /// Updates draft audio output device.
    DraftAudioDeviceChanged(Option<String>),
    /// Expands/collapses Advanced DataDome cookie section.
    ToggleAdvancedSettings,
    /// Updates draft DataDome cookie input.
    DraftDatadomeChanged(String),
    /// Runs `sc_core::SoundCloudClient::test_proxy` against the draft URL.
    TestProxy,
    /// Proxy test finished.
    ProxyTested {
        /// Sequence guard preventing stale test results overwriting newer ones.
        seq: u64,
        /// Diagnostic details.
        details: ProxyTestDetails,
    },
    /// Validates, hot-rebuilds clients, and atomically persists settings.
    SaveSettings,
    /// Settings save completed.
    SettingsSaved {
        /// Monotonic save sequence preventing stale completions from clobbering newer state.
        seq: u64,
        /// Persisted settings or redacted error string.
        result: Result<AppSettings, String>,
    },

    // Toast & external links
    /// Dismisses the active toast.
    DismissToast,
    /// Auto-dismiss timer fired for `toast_seq`.
    ToastTimerFired(u64),
    /// Opens a validated HTTPS SoundCloud URL in the system browser.
    OpenExternalUrl(String),
    /// Periodic 60 fps animation tick emitted strictly while playing or transitioning and visible.
    AnimTick(Instant),
    /// Transition-only waveform hover enter/exit notification (never emitted per pixel).
    WaveformHoverChanged {
        /// `true` for TrackDetail scrubber, `false` for bottom PlayerDock scrubber.
        is_detail: bool,
        /// Whether the cursor entered (`true`) or left (`false`) the scrubber bounds.
        hovered: bool,
    },
    /// Triggers a manual GitHub Releases update check.
    CheckForUpdates,
    /// GitHub Releases update check completed.
    UpdateChecked(Result<Option<UpdateInfo>, String>),
}

#[derive(Clone)]
struct AudioSubKey {
    id: u64,
    engine: Option<AudioEngine>,
}

impl Hash for AudioSubKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

#[derive(Clone, Copy)]
struct NativeSubKey(u64);

impl Hash for NativeSubKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

#[derive(Debug, Clone)]
enum AudioStreamItem {
    Event(PlayerEvent),
    Lagged(u64),
}

fn audio_event_stream(
    key: &AudioSubKey,
) -> impl iced::futures::Stream<Item = AudioStreamItem> + use<> {
    let engine = key.engine.clone();
    iced::stream::channel(64, move |mut output: Sender<AudioStreamItem>| async move {
        let Some(engine) = engine else {
            std::future::pending::<()>().await;
            return;
        };
        let mut rx = engine.subscribe_events();
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if output.send(AudioStreamItem::Event(event)).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "audio event stream lagged; requesting resync");
                    if output.send(AudioStreamItem::Lagged(skipped)).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn native_event_stream(_key: &NativeSubKey) -> impl iced::futures::Stream<Item = NativeEvent> + use<> {
    iced::stream::channel(64, move |mut output: Sender<NativeEvent>| async move {
        let mut rx = native::subscribe_native_events();
        #[cfg(windows)]
        let mut listener = std::pin::pin!(native::listen_for_activation());
        loop {
            #[cfg(windows)]
            let received = tokio::select! {
                () = &mut listener => break,
                received = rx.recv() => received,
            };
            #[cfg(not(windows))]
            let received = rx.recv().await;
            match received {
                Ok(event) => {
                    if output.send(event).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "native event stream lagged; continuing");
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

struct PendingPlaylistEdit {
    auth_epoch: u64,
    playlist_id: i64,
    remove: bool,
    // Row removal owns just the deleted row until completion. The modal
    // projects its pending state without changing the source library.
    removed_row: Option<(u64, usize, UiTrack)>,
}

/// Root `iced 0.14` application state.
pub struct ScApp {
    settings: Arc<RwLock<AppSettings>>,
    settings_path: Option<PathBuf>,
    sc_client: SoundCloudClient,
    media_cache: Arc<MediaCache>,
    discord: DiscordRpcHandle,
    audio: Option<AudioEngine>,
    native: NativeIntegration,
    window_hidden: bool,
    window_minimized: bool,
    window_width: f32,
    window_height: f32,
    mini_player_mode: bool,
    minimize_to_tray: bool,
    global_hotkeys_enabled: bool,

    // Navigation & overlays
    route: NavRoute,
    history_back: Vec<NavRoute>,
    history_forward: Vec<NavRoute>,
    theme_mode: ThemeMode,
    accent_preset: AccentPreset,
    queue_open: bool,
    eq_popover_open: bool,
    account_menu_open: bool,
    modal: Option<ActiveModal>,
    exiting_modal: Option<ActiveModal>,
    mini_bounds_anim: Option<(native::WindowRect, native::WindowRect, bool)>,
    toast: Option<ToastNotice>,
    toast_seq: u64,
    motion: MotionState,

    // Auth
    auth_epoch: u64,
    user: Option<UserProfile>,
    token_input: String,
    token_revealed: bool,
    auth_busy: bool,
    auth_error: Option<String>,

    // Discover & Feed
    shelves: Vec<DiscoverShelf>,
    discover_loading: bool,
    discover_error: Option<String>,
    feed_seq: u64,
    feed_tracks: Vec<UiTrack>,
    feed_next_href: Option<String>,
    feed_loading: bool,
    feed_loading_more: bool,
    feed_error: Option<String>,

    // Library & Playlist detail
    library_tab: LibraryTab,
    likes: Vec<UiTrack>,
    liked_ids: HashSet<u64>,
    playlists: Vec<UiPlaylist>,
    library_loading: bool,
    library_seq: u64,
    membership_seq: u64,
    membership_task: Option<iced::task::Handle>,
    membership_failed: HashSet<i64>,
    pending_edit: Option<PendingPlaylistEdit>,
    library_error: Option<String>,
    playlist_seq: u64,
    active_playlist: Option<UiPlaylist>,
    active_playlist_tracks: Vec<UiTrack>,
    playlist_loading: bool,
    playlist_error: Option<String>,

    // Track detail & comments
    track_detail_seq: u64,
    active_track_detail: Option<UiTrackDetail>,
    track_detail_waveform: (Option<u64>, Vec<f32>),
    track_detail_loading: bool,
    track_detail_error: Option<String>,
    comment_draft: String,
    comment_attach_time: bool,
    comment_posting: bool,
    comment_error: Option<String>,

    // Profile & Edit Profile
    profile_seq: u64,
    active_profile: Option<UiUserProfileDetail>,
    profile_tab: ProfileTab,
    profile_loading: bool,
    profile_error: Option<String>,
    follow_busy: bool,
    draft_profile_username: String,
    draft_profile_city: String,
    draft_profile_country: String,
    draft_profile_bio: String,
    draft_profile_avatar: Option<PickedImage>,
    draft_profile_banner: Option<PickedImage>,
    edit_profile_saving: bool,
    edit_profile_error: Option<String>,

    // Add to playlist modal state
    add_playlist_filter: String,
    new_playlist_open: bool,
    new_playlist_title: String,
    new_playlist_public: bool,
    add_playlist_busy: bool,
    add_playlist_error: Option<String>,

    // Search
    search_query: String,
    search_tab: SearchTab,
    search_results: SearchResults,
    search_loading: bool,
    search_error: Option<String>,
    search_seq: u64,

    // Playback
    player_snapshot: PlayerSnapshot,
    queue_tracks: Vec<UiTrack>,
    queue_current_index: Option<usize>,
    queue_tab: QueueTab,
    play_history: Vec<UiTrack>,
    saving_queue_playlist: bool,
    pending_seek_after_play: Option<(u64, Duration)>,
    pending_play_track_id: Option<u64>,
    unavailable_tracks: HashMap<u64, StreamUnavailableReason>,
    consecutive_drm_skips: u32,
    waveform_track_id: Option<u64>,
    waveform_peaks: Vec<f32>,
    waveform_play_seq: u64,
    audio_level: f32,
    visual_level: f32,
    volume: f32,
    last_nonzero_volume: f32,
    muted: bool,

    // Visual caches
    artwork: ArtworkStore,
    ambient_color: [f32; 3],
    cover_gradient: Option<([f32; 3], [f32; 3])>,
    glow_handle: ImageHandle,
    previous_glow: Option<ImageHandle>,
    previous_canvas_glow: Option<ImageHandle>,
    canvas_glow_handle: Option<ImageHandle>,
    custom_bg_path: Option<String>,
    bg_dim: f32,
    bg_blur: u8,
    panel_opacity: f32,
    bg_auto_accent: bool,
    ambient_glow_intensity: f32,
    snow_mode: SnowMode,
    animation_fps: AnimationFps,
    draft_fps: AnimationFps,
    draft_backend: RenderBackend,
    active_render_backend: RenderBackend,
    backend_source: crate::BackendSource,
    restart_pending: bool,
    gate: crate::motion::FrameGate,
    visualizer_mode: VisualizerMode,
    eq_enabled: bool,
    eq_preset: EqPreset,
    eq_bands_db: [f32; 5],
    volume_normalization: bool,
    bg_frames: Vec<BackgroundFrame>,
    bg_frame_idx: usize,
    bg_next_frame_at: Instant,
    bg_accent_gradient: Option<([f32; 3], [f32; 3])>,
    bg_load_seq: u64,
    bg_loading: bool,
    bg_status_note: Option<String>,
    bg_loaded_blur: u8,
    snow: SnowField,
    visualizer: VisualizerState,
    last_anim_tick: Option<Instant>,

    // Settings draft
    settings_search: String,
    cache_usage: Option<CacheUsage>,
    cache_clearing: bool,
    proxy_enabled: bool,
    proxy_url: String,
    discord_enabled: bool,
    applied_audio_device: Option<String>,
    draft_theme: ThemeMode,
    draft_accent_preset: AccentPreset,
    draft_custom_bg_path: Option<String>,
    draft_imported_bg_paths: Vec<PathBuf>,
    draft_bg_dim: f32,
    draft_bg_blur: u8,
    draft_panel_opacity: f32,
    draft_bg_auto_accent: bool,
    draft_ambient_glow_intensity: f32,
    draft_snow_mode: SnowMode,
    draft_visualizer_mode: VisualizerMode,
    draft_global_hotkeys: bool,
    draft_proxy_enabled: bool,
    draft_proxy_url: String,
    draft_proxy_revealed: bool,
    draft_discord_enabled: bool,
    draft_minimize_to_tray: bool,
    draft_ytdlp_fallback: bool,
    ytdlp_status: YtdlpStatus,
    ytdlp_probe_seq: u64,
    ytdlp_downloading: bool,
    ytdlp_error: Option<String>,
    ytdlp_bot_check_seen: bool,
    draft_audio_device: Option<String>,
    draft_advanced_open: bool,
    draft_datadome_input: String,
    draft_datadome_dirty: bool,
    audio_devices: Vec<String>,
    proxy_test_seq: u64,
    proxy_testing: bool,
    proxy_test_result: Option<ProxyTestDetails>,
    settings_error: Option<String>,
    settings_saving: bool,
    settings_save_seq: u64,
    available_update: Option<UpdateInfo>,
    update_checking: bool,
    update_installing: bool,
    update_status_msg: Option<String>,
    update_error: Option<String>,
}

impl Drop for ScApp {
    fn drop(&mut self) {
        self.discord.clear();
        self.native.shutdown();
    }
}

struct BootContext {
    active_render_backend: RenderBackend,
    backend_source: crate::BackendSource,
    settings: Arc<RwLock<AppSettings>>,
    settings_path: Option<PathBuf>,
    sc_client: SoundCloudClient,
    startup_toast: Option<ToastNotice>,
    startup_proxy_fallback: bool,
}

impl ScApp {
    fn boot(ctx: BootContext) -> (Self, Task<Message>) {
        let BootContext {
            active_render_backend,
            backend_source,
            settings: settings_arc,
            settings_path,
            sc_client,
            mut startup_toast,
            startup_proxy_fallback,
        } = ctx;
        let initial_settings = settings_arc
            .read()
            .map(|s| s.clone())
            .unwrap_or_default();
        let theme_mode = initial_settings.theme;
        let accent_preset = initial_settings.accent_preset;
        let custom_bg_path = initial_settings.custom_bg_path.clone();
        let bg_dim = initial_settings.bg_dim;
        let bg_blur = initial_settings.bg_blur;
        let panel_opacity = initial_settings.panel_opacity;
        let bg_auto_accent = initial_settings.bg_auto_accent;
        let ambient_glow_intensity = initial_settings.ambient_glow_intensity;
        let snow_mode = initial_settings.snow_mode;
        let visualizer_mode = initial_settings.visualizer_mode;
        let eq_enabled = initial_settings.eq_enabled;
        let eq_preset = initial_settings.eq_preset;
        let eq_bands_db = initial_settings.eq_bands_db;
        let volume_normalization = initial_settings.volume_normalization;
        let global_hotkeys_enabled = initial_settings.global_hotkeys_enabled;
        let initial_volume = initial_settings.volume.clamp(0.0, 1.0);
        let discord_enabled = initial_settings.discord_rpc_enabled;
        let draft_proxy_enabled = initial_settings.proxy_enabled;
        let draft_proxy_url = initial_settings.proxy_url.clone();
        let minimize_to_tray = initial_settings.minimize_to_tray;
        let draft_ytdlp_fallback = initial_settings.ytdlp_fallback_enabled;
        let draft_audio_device = initial_settings.audio_device.clone();
        let has_token = initial_settings.oauth_token.is_some();

        let cache_root = default_local_data_dir()
            .unwrap_or_else(|| std::env::temp_dir().join("soundcloud-desktop-cache"));
        let media_cache = Arc::new(MediaCache::new(MediaCacheConfig::with_root(cache_root)));
        let discord = DiscordRpcHandle::new(discord_enabled);

        let audio = match AudioEngine::start(sc_client.clone(), Arc::clone(&settings_arc)) {
            Ok(engine) => Some(engine),
            Err(e) => {
                startup_toast.get_or_insert(ToastNotice {
                    message: format!("Audio output unavailable: {e}"),
                    action_url: None,
                    is_drm: false,
                    is_error: true,
                    open_settings_advanced: false,
                });
                None
            }
        };

        let audio_devices = list_output_devices();

        let initial_gradient = AccentGradient::from_preset(accent_preset);
        let initial_ambient = if accent_preset == AccentPreset::CoralRed {
            DEFAULT_AMBIENT_RGB
        } else {
            initial_gradient.ambient_rgb()
        };
        let initial_glow = canvas_widgets::build_ambient_glow_texture(
            initial_ambient,
            AppPalette::for_mode_and_gradient(theme_mode, initial_gradient).glow_alpha,
        );
        let mut motion = MotionState::new();
        let (init_s, init_e) = initial_gradient.to_rgb_pair();
        motion.snap_accent(init_s, init_e);
        motion.dark_mix.snap(f32::from(theme_mode == ThemeMode::Amoled));
        motion
            .theme_seg_pos
            .snap(if theme_mode == ThemeMode::Amoled {
                1.0
            } else {
                0.0
            });
        motion
            .proxy_seg_pos
            .snap(proxy_scheme_index(&draft_proxy_url));
        motion
            .eq_toggle_pos
            .snap(if eq_enabled { 1.0 } else { 0.0 });
        motion
            .norm_toggle_pos
            .snap(if volume_normalization { 1.0 } else { 0.0 });
        if startup_toast.is_some() {
            motion.start_toast_enter(Instant::now());
        }

        let initial_canvas_glow = (ambient_glow_intensity > 0.001).then(|| {
            canvas_widgets::build_canvas_ambient_glow_texture(
                init_s,
                init_e,
                ambient_glow_intensity,
            )
        });
        let mut initial_snow = SnowField::new();
        initial_snow.set_mode(snow_mode, 1280.0, 780.0);

        let mut app = Self {
            active_render_backend,
            backend_source,
            animation_fps: initial_settings.animation_fps,
            draft_fps: initial_settings.animation_fps,
            draft_backend: initial_settings.render_backend,
            gate: Default::default(),
            restart_pending: false,
            settings: settings_arc,
            settings_path,
            sc_client,
            media_cache,
            discord,
            audio,
            native: NativeIntegration::new(),
            window_hidden: false,
            window_minimized: false,
            window_width: 1280.0,
            window_height: 780.0,
            mini_player_mode: false,
            minimize_to_tray,
            global_hotkeys_enabled,
            route: NavRoute::Home,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            theme_mode,
            accent_preset,
            queue_open: false,
            eq_popover_open: false,
            account_menu_open: false,
            modal: None,
            exiting_modal: None,
            mini_bounds_anim: None,
            toast: startup_toast,
            toast_seq: 0,
            motion,
            auth_epoch: 1,
            user: None,
            token_input: String::new(),
            token_revealed: false,
            auth_busy: false,
            auth_error: None,
            shelves: Vec::new(),
            discover_loading: true,
            discover_error: None,
            feed_seq: 0,
            feed_tracks: Vec::new(),
            feed_next_href: None,
            feed_loading: false,
            feed_loading_more: false,
            feed_error: None,
            library_tab: LibraryTab::Likes,
            likes: Vec::new(),
            liked_ids: HashSet::new(),
            playlists: Vec::new(),
            library_loading: false,
            library_seq: 0,
            membership_seq: 0,
            membership_task: None,
            membership_failed: HashSet::new(),
            pending_edit: None,
            library_error: None,
            playlist_seq: 0,
            active_playlist: None,
            active_playlist_tracks: Vec::new(),
            playlist_loading: false,
            playlist_error: None,
            track_detail_seq: 0,
            active_track_detail: None,
            track_detail_waveform: (None, Vec::new()),
            track_detail_loading: false,
            track_detail_error: None,
            comment_draft: String::new(),
            comment_attach_time: true,
            comment_posting: false,
            comment_error: None,
            profile_seq: 0,
            active_profile: None,
            profile_tab: ProfileTab::Tracks,
            profile_loading: false,
            profile_error: None,
            follow_busy: false,
            draft_profile_username: String::new(),
            draft_profile_city: String::new(),
            draft_profile_country: String::new(),
            draft_profile_bio: String::new(),
            draft_profile_avatar: None,
            draft_profile_banner: None,
            edit_profile_saving: false,
            edit_profile_error: None,
            add_playlist_filter: String::new(),
            new_playlist_open: false,
            new_playlist_title: String::new(),
            new_playlist_public: true,
            add_playlist_busy: false,
            add_playlist_error: None,
            search_query: String::new(),
            search_tab: SearchTab::Tracks,
            search_results: SearchResults::default(),
            search_loading: false,
            search_error: None,
            search_seq: 0,
            player_snapshot: PlayerSnapshot {
                volume: initial_volume,
                ..Default::default()
            },
            queue_tracks: Vec::new(),
            queue_current_index: None,
            queue_tab: QueueTab::UpNext,
            play_history: Vec::new(),
            saving_queue_playlist: false,
            pending_seek_after_play: None,
            pending_play_track_id: None,
            unavailable_tracks: HashMap::new(),
            consecutive_drm_skips: 0,
            waveform_track_id: None,
            waveform_peaks: Vec::new(),
            waveform_play_seq: 0,
            audio_level: 0.0,
            visual_level: 0.0,
            volume: initial_volume,
            last_nonzero_volume: if initial_volume > 0.05 {
                initial_volume
            } else {
                0.8
            },
            muted: initial_volume <= 0.001,
            artwork: ArtworkStore::default(),
            ambient_color: initial_ambient,
            cover_gradient: None,
            glow_handle: initial_glow,
            previous_glow: None,
            previous_canvas_glow: None,
            canvas_glow_handle: initial_canvas_glow,
            custom_bg_path: custom_bg_path.clone(),
            bg_dim,
            bg_blur,
            panel_opacity,
            bg_auto_accent,
            ambient_glow_intensity,
            snow_mode,
            visualizer_mode,
            eq_enabled,
            eq_preset,
            eq_bands_db,
            volume_normalization,
            bg_frames: Vec::new(),
            bg_frame_idx: 0,
            bg_next_frame_at: Instant::now(),
            bg_accent_gradient: None,
            bg_load_seq: 0,
            bg_loading: false,
            bg_status_note: None,
            bg_loaded_blur: bg_blur,
            snow: initial_snow,
            visualizer: VisualizerState::new(),
            last_anim_tick: None,
            settings_search: String::new(),
            cache_usage: None,
            cache_clearing: false,
            proxy_enabled: !startup_proxy_fallback && draft_proxy_enabled,
            proxy_url: draft_proxy_url.clone(),
            discord_enabled,
            applied_audio_device: draft_audio_device.clone(),
            draft_theme: theme_mode,
            draft_accent_preset: accent_preset,
            draft_custom_bg_path: custom_bg_path.clone(),
            draft_imported_bg_paths: Vec::new(),
            draft_bg_dim: bg_dim,
            draft_bg_blur: bg_blur,
            draft_panel_opacity: panel_opacity,
            draft_bg_auto_accent: bg_auto_accent,
            draft_ambient_glow_intensity: ambient_glow_intensity,
            draft_snow_mode: snow_mode,
            draft_visualizer_mode: visualizer_mode,
            draft_global_hotkeys: global_hotkeys_enabled,
            draft_proxy_enabled,
            draft_proxy_url,
            draft_proxy_revealed: false,
            draft_discord_enabled: discord_enabled,
            draft_minimize_to_tray: minimize_to_tray,
            draft_ytdlp_fallback,
            ytdlp_status: YtdlpStatus {
                available: false,
                path: None,
                version: None,
                source: None,
            },
            ytdlp_probe_seq: 0,
            ytdlp_downloading: false,
            ytdlp_error: None,
            ytdlp_bot_check_seen: false,
            draft_audio_device,
            draft_advanced_open: false,
            draft_datadome_input: String::new(),
            draft_datadome_dirty: false,
            audio_devices,
            proxy_test_seq: 0,
            proxy_testing: false,
            proxy_test_result: None,
            settings_error: None,
            settings_saving: false,
            settings_save_seq: 0,
            available_update: None,
            update_checking: true,
            update_installing: false,
            update_status_msg: None,
            update_error: None,
        };

        let update_client = app.sc_client.clone();
        let mut tasks = vec![
            app.fetch_discover_task(),
            Task::perform(
                async move {
                    update_client
                        .check_for_update()
                        .await
                        .map_err(|e| format_update_error(&e))
                },
                Message::UpdateChecked,
            ),
            app.probe_ytdlp_task(),
            Task::perform(
                async move {
                    let _ = tokio::task::spawn_blocking(|| {
                        let exe_dir = std::env::current_exe()
                            .ok()
                            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
                        let local_dir = default_local_data_dir();
                        let config_dir = default_config_dir();
                        let report = cleanup_legacy_artifacts(
                            exe_dir.as_deref(),
                            local_dir.as_deref(),
                            config_dir.as_deref(),
                        );
                        if report.removed_any() || report.skipped_locked > 0 {
                            tracing::info!("{}", report.log_summary());
                        }
                    })
                    .await;
                },
                |()| Message::Noop,
            ),
        ];
        if let Some(bg_path) = custom_bg_path {
            tasks.push(app.spawn_load_background(Some(bg_path), bg_blur));
        }

        if has_token {
            let client = app.sc_client.clone();
            tasks.push(Task::perform(
                async move {
                    client
                        .verify_stored_session()
                        .await
                        .map(|opt| opt.as_ref().and_then(parse_user_profile))
                },
                Message::SessionChecked,
            ));
        }

        app.motion.apply_rate(app.animation_fps);
        (app, Task::batch(tasks))
    }

    fn theme(&self) -> Theme {
        let mode = self.effective_theme_mode();
        self.active_palette().to_iced_theme(mode)
    }

    fn title(&self) -> String {
        match &self.player_snapshot.track {
            Some(t) if self.player_snapshot.state == PlayerState::Playing => {
                format!("{} — {} · SoundCloud", t.title, t.artist)
            }
            _ => "SoundCloud".to_string(),
        }
    }

    fn rate(&self) -> AnimationFps {
        if self.modal == Some(ActiveModal::Settings) {
            self.draft_fps
        } else {
            self.animation_fps
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let audio_sub = Subscription::run_with(
            AudioSubKey {
                id: 1,
                engine: self.audio.clone(),
            },
            audio_event_stream,
        )
        .map(|item| match item {
            AudioStreamItem::Event(ev) => Message::AudioEvent(ev),
            AudioStreamItem::Lagged(skipped) => Message::AudioLagged(skipped),
        });

        let native_sub =
            Subscription::run_with(NativeSubKey(1), native_event_stream).map(Message::NativeEvent);

        let open_sub = window::open_events().map(Message::WindowOpened);
        let resize_sub = window::resize_events().map(|(_id, size)| Message::WindowResized(size));
        let close_sub = window::close_requests().map(|_| Message::CloseWindow);
        let focus_sub = event::listen_with(|ev, _, _| match ev {
            Event::Window(window::Event::Focused) => Some(Message::WindowFocused),
            _ => None,
        });

        let events_sub = event::listen_with(|ev, status, _| match (&ev, status) {
            (Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }), _)
                if modifiers.command()
                    && matches!(
                        key,
                        Key::Character(c)
                            if c.eq_ignore_ascii_case("k")
                                || c.eq_ignore_ascii_case("m")
                                || c.as_str() == ","
                    ) =>
            {
                Some(Message::GlobalEvent(ev))
            }
            (
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Named(key::Named::Escape),
                    ..
                }),
                _,
            ) => Some(Message::GlobalEvent(ev)),
            (
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Named(key::Named::ArrowLeft | key::Named::ArrowRight),
                    modifiers,
                    ..
                }),
                _,
            ) if modifiers.alt() => Some(Message::GlobalEvent(ev)),
            (
                Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }),
                event::Status::Ignored,
            ) if !modifiers.command()
                && !modifiers.alt()
                && matches!(
                    key,
                    Key::Character(c)
                        if c.as_str() == "?"
                            || (c.as_str() == "/" && modifiers.shift())
                            || (c.eq_ignore_ascii_case("q") && modifiers.is_empty())
                            || (c.eq_ignore_ascii_case("e") && modifiers.is_empty())
                ) =>
            {
                Some(Message::GlobalEvent(ev))
            }
            (
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key:
                        Key::Named(
                            key::Named::Space
                            | key::Named::ArrowLeft
                            | key::Named::ArrowRight
                            | key::Named::ArrowUp
                            | key::Named::ArrowDown,
                        ),
                    modifiers,
                    ..
                }),
                event::Status::Ignored,
            ) if modifiers.is_empty() => Some(Message::GlobalEvent(ev)),
            (
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Back | mouse::Button::Forward)),
                _,
            ) => Some(Message::GlobalEvent(ev)),
            _ => None,
        });

        // Suspend all periodic timers when hidden in tray or minimized (`0 Hz` idle CPU).
        // The selected clock runs strictly while visible AND (playing, finishing a bounded
        // UI transition, or rendering active falling snow outside Mini-Player); animated GIF/WebP
        // alone runs <= 30 Hz.
        if self.window_hidden || self.window_minimized {
            Subscription::batch([audio_sub, native_sub, open_sub, resize_sub, close_sub, focus_sub])
        } else {
            let mut subs = vec![
                audio_sub, native_sub, open_sub, resize_sub, close_sub, focus_sub, events_sub,
            ];
            if self.motion.scrolling() {
                subs.push(event::listen_with(|event, _, _| match event {
                    Event::Mouse(
                        mouse::Event::WheelScrolled { .. } | mouse::Event::ButtonPressed(_),
                    )
                    | Event::Touch(_) => Some(Message::CancelShelfScroll),
                    _ => None,
                }));
            }
            let is_playing = self.player_snapshot.state == PlayerState::Playing;
            let snow_active = self.snow_enabled_and_visible();
            if let Some(fps) = self.rate().target_fps()
                && (is_playing || self.motion.has_active() || snow_active)
            {
                let ticks = if fps > 60 {
                    window::frames()
                } else {
                    iced::time::every(Duration::from_millis(1000 / u64::from(fps)))
                };
                subs.push(ticks.map(Message::AnimTick));
            } else if self.rate() != AnimationFps::Off && self.bg_frames.len() > 1 {
                subs.push(iced::time::every(Duration::from_millis(33)).map(Message::BgFrameTick));
            }
            Subscription::batch(subs)
        }
    }

    fn switch_values(&self) -> [bool; 7] {
        [
            self.draft_bg_auto_accent,
            self.draft_proxy_enabled,
            self.draft_ytdlp_fallback,
            self.draft_discord_enabled,
            self.draft_minimize_to_tray,
            self.draft_global_hotkeys,
            self.new_playlist_public,
        ]
    }

    // Reconcile transitions after every path, including async successes and early
    // returns. Snapshot identities only, never the playlist or image data.
    fn update(&mut self, msg: Message) -> Task<Message> {
        let old_rate = self.rate();
        let before = self.modal.clone();
        let track = self.player_snapshot.track.as_ref().map(|t| t.id);
        let switches = self.switch_values();
        let theme = self.effective_theme_mode();
        let task = self.handle_message(msg);
        let now = Instant::now();
        if self.modal != before {
            self.motion.device_menu = crate::motion::OverlayMotion::hidden();
            for hover in &mut self.motion.switch_hover {
                hover.snap(0.0);
            }
            if self.modal.is_some() {
                self.exiting_modal = None;
                self.motion.start_modal_enter(now);
                let values = self.switch_values();
                for (thumb, value) in self.motion.switches.iter_mut().zip(values) {
                    thumb.snap(f32::from(value));
                }
            } else if self.mini_player_mode {
                self.motion.modal_enter = crate::motion::OverlayMotion::hidden();
            } else {
                self.exiting_modal = before;
                self.motion.start_modal_exit(now);
            }
        } else if self.modal.is_some() {
            let values = self.switch_values();
            for ((thumb, old), value) in self.motion.switches.iter_mut().zip(switches).zip(values) {
                if old != value {
                    thumb.go_eased(f32::from(value), TOGGLE_SLIDE_DURATION, Easing::OutQuart, now);
                }
            }
        }
        if theme != self.effective_theme_mode() {
            self.motion.dark_mix.go_eased(
                f32::from(self.effective_theme_mode() == ThemeMode::Amoled),
                ACCENT_TRANSITION_DURATION,
                Easing::InOutSine,
                now,
            );
        }
        self.motion.set_eq_popover_open(self.eq_popover_open, now);
        self.motion.set_account_menu_open(self.account_menu_open, now);
        if track != self.player_snapshot.track.as_ref().map(|t| t.id) {
            self.motion.track_changed(track, now);
        }
        if self.window_hidden || self.window_minimized {
            self.motion.settle_all();
        }
        let rate = self.rate();
        self.motion.apply_rate(rate);
        if rate == AnimationFps::Off && old_rate != rate {
            self.visualizer.reset();
            self.visual_level = 0.0;
        }
        if rate != old_rate
            || self.window_hidden
            || self.window_minimized
            || !(self.motion.has_active()
                || self.snow_enabled_and_visible()
                || self.player_snapshot.state == PlayerState::Playing)
        {
            self.gate = Default::default();
            self.last_anim_tick = None;
        }
        self.finish_transitions();
        task
    }

    fn finish_transitions(&mut self) {
        if let Some((from, to, entering)) = self.mini_bounds_anim {
            let t = self.motion.mini_transition.value().clamp(0.0, 1.0);
            if self.motion.mini_transition.is_active() {
                let rect = native::interpolate_window_rect(from, to, t);
                self.native.set_window_rect_no_activate(rect, entering);
            } else {
                self.mini_bounds_anim = None;
                if entering {
                    self.native.set_window_rect_no_activate(to, true);
                    self.native.set_always_on_top(true);
                } else {
                    let _ = self.native.restore_saved_window_bounds();
                    self.native.set_always_on_top(false);
                }
            }
        }

        self.motion
            .modal_enter
            .opacity
            .clear_if_closed(&mut self.exiting_modal);
        self.motion.toast_enter.clear_if_closed(&mut self.toast);
        if !matches!(
            self.modal.as_ref().or(self.exiting_modal.as_ref()),
            Some(ActiveModal::EditProfile)
        ) {
            self.draft_profile_avatar = None;
            self.draft_profile_banner = None;
        }
        if !self.motion.hero_glow.is_active() {
            self.previous_glow = None;
        }
        if !self.motion.canvas_glow.is_active() {
            self.previous_canvas_glow = None;
        }
    }

    fn handle_message(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Noop => Task::none(),
            Message::WindowOpened(id) => {
                let (s, e) = self.target_accent_gradient().to_rgb_u8();
                self.native.init_tray(s, e);
                window::run(id, native::extract_hwnd).map(Message::WindowHandleReady)
            }
            Message::WindowResized(size) => {
                let minimized = size.width <= 1.0
                    || size.height <= 1.0
                    || self.native.is_window_minimized();
                self.window_minimized = minimized;
                if minimized {
                    self.visualizer.reset();
                    self.last_anim_tick = None;
                } else {
                    if size.width.is_finite() && size.width > 1.0 {
                        self.window_width = size.width;
                    }
                    if size.height.is_finite() && size.height > 1.0 {
                        self.window_height = size.height;
                    }
                }
                self.native.sync_window_corners();
                Task::none()
            }
            Message::WindowFocused => {
                let minimized = self.native.is_window_minimized();
                if self.window_minimized != minimized {
                    self.window_minimized = minimized;
                    self.last_anim_tick = None;
                }
                Task::none()
            }
            Message::WindowHandleReady(hwnd_opt) => {
                if let Some(hwnd) = hwnd_opt {
                    self.native.init_smtc(hwnd);
                    self.native.init_window_chrome(self.theme_mode);
                    let (s, e) = self.target_accent_gradient().to_rgb_u8();
                    self.native.update_app_icon(s, e);
                    if self.global_hotkeys_enabled {
                        let conflicts = self.native.set_global_hotkeys_enabled(true);
                        if !conflicts.is_empty() {
                            return self.show_toast(
                                format!(
                                    "Global hotkeys unavailable (in use): {}",
                                    conflicts.join(", ")
                                ),
                                None,
                                false,
                                true,
                            );
                        }
                    }
                }
                Task::none()
            }
            Message::DragWindow => window::latest().and_then(window::drag),
            Message::MinimizeWindow => {
                self.window_minimized = true;
                self.visualizer.reset();
                self.last_anim_tick = None;
                window::latest().and_then(|id| window::minimize(id, true))
            }
            Message::ToggleMaximize => window::latest().and_then(window::toggle_maximize),
            Message::CloseWindow => {
                if self.minimize_to_tray {
                    self.window_hidden = true;
                    self.exiting_modal = None;
                    self.audio_level = 0.0;
                    self.visual_level = 0.0;
                    self.visualizer.reset();
                    self.last_anim_tick = None;
                    self.motion.settle_all();
                    self.native.set_window_visible(false);
                    Task::none()
                } else {
                    self.update(Message::QuitApp)
                }
            }
            Message::QuitApp => {
                self.discord.clear();
                self.native.shutdown();
                if let Some(ref engine) = self.audio {
                    let eng = engine.clone();
                    return Task::perform(
                        async move {
                            let _ = tokio::time::timeout(
                                Duration::from_millis(250),
                                eng.send(PlayerCommand::Stop),
                            )
                            .await;
                        },
                        |()| Message::Noop,
                    )
                    .chain(iced::exit());
                }
                iced::exit()
            }
            Message::NativeEvent(ev) => self.handle_native_event(ev),
            Message::GlobalEvent(ev) => self.handle_hotkey(ev),

            Message::Navigate(route) => {
                self.account_menu_open = false;
                self.eq_popover_open = false;
                self.navigate_to(route, true)
            }
            Message::NavigateBack => {
                self.account_menu_open = false;
                self.eq_popover_open = false;
                if let Some(prev) = pop_history(&mut self.history_back, &mut self.history_forward, &self.route) {
                    self.navigate_to(prev, false)
                } else {
                    Task::none()
                }
            }
            Message::NavigateForward => {
                self.account_menu_open = false;
                self.eq_popover_open = false;
                if let Some(next) = pop_history(&mut self.history_forward, &mut self.history_back, &self.route) {
                    self.navigate_to(next, false)
                } else {
                    Task::none()
                }
            }
            Message::CardLeft(key) => {
                self.motion.leave_card(&key, Instant::now());
                Task::none()
            }
            Message::SwitchHover(index, hovered) => {
                if let Some(tween) = self.motion.switch_hover.get_mut(index) {
                    tween.go(f32::from(hovered), Duration::from_millis(150), Instant::now());
                }
                Task::none()
            }
            Message::DeviceMenu(open) => {
                self.motion.set_device_menu(open, Instant::now());
                Task::none()
            }
            Message::CardHovered(key) => {
                self.motion.set_hovered_card(key, Instant::now());
                Task::none()
            }
            Message::ToggleQueueDrawer => {
                let now = Instant::now();
                self.queue_open = !self.queue_open;
                if self.queue_open && self.eq_popover_open {
                    self.eq_popover_open = false;
                }
                self.motion.set_queue_open(self.queue_open, now);
                Task::none()
            }
            Message::ToggleEqPopover => {
                if self.mini_player_mode {
                    return Task::none();
                }
                self.eq_popover_open = !self.eq_popover_open;
                if self.eq_popover_open {
                    self.account_menu_open = false;
                }
                Task::none()
            }
            Message::CloseEqPopover => {
                self.eq_popover_open = false;
                Task::none()
            }
            Message::OpenEqFromSettings => {
                let close_task = if matches!(self.modal, Some(ActiveModal::Settings)) {
                    self.update(Message::CloseModal)
                } else {
                    Task::none()
                };
                if !self.mini_player_mode {
                    self.eq_popover_open = true;
                }
                close_task
            }
            Message::ToggleAccountMenu => {
                self.account_menu_open = !self.account_menu_open;
                if self.account_menu_open {
                    self.eq_popover_open = false;
                }
                Task::none()
            }
            Message::CloseAccountMenu => {
                self.account_menu_open = false;
                Task::none()
            }
            Message::OpenSignIn => {
                self.account_menu_open = false;
                self.eq_popover_open = false;
                self.auth_error = None;
                self.token_revealed = false;
                self.modal = Some(ActiveModal::SignIn);
                Task::none()
            }
            Message::OpenSettings => self.open_settings_modal(false),
            Message::OpenSettingsAdvanced => {
                self.motion.close_toast(Instant::now());
                self.open_settings_modal(true)
            }
            Message::OpenAddToPlaylist(track_id) => {
                if self.pending_edit.is_some() || self.add_playlist_busy {
                    return Task::none();
                }
                self.account_menu_open = false;
                self.eq_popover_open = false;
                if self.user.is_none() {
                    self.modal = Some(ActiveModal::SignIn);
                } else {
                    self.add_playlist_filter.clear();
                    self.new_playlist_open = false;
                    self.new_playlist_title.clear();
                    self.new_playlist_public = true;
                    self.add_playlist_busy = false;
                    self.add_playlist_error = None;
                    self.modal = Some(ActiveModal::AddToPlaylist(track_id));
                }
                self.load_playlist_memberships()
            }
            Message::OpenEditProfile => {
                let Some(profile) = self.active_profile.clone() else {
                    return Task::none();
                };
                self.account_menu_open = false;
                self.eq_popover_open = false;
                self.draft_profile_username = profile.username;
                self.draft_profile_city = profile.city;
                self.draft_profile_country = profile.country;
                self.draft_profile_bio = profile.description;
                self.draft_profile_avatar = None;
                self.draft_profile_banner = None;
                self.edit_profile_saving = false;
                self.edit_profile_error = None;
                self.modal = Some(ActiveModal::EditProfile);
                Task::none()
            }
            Message::CloseModal => {
                let busy = match self.modal {
                    Some(ActiveModal::Settings) => self.settings_saving || self.update_installing,
                    Some(ActiveModal::SignIn) => self.auth_busy,
                    Some(ActiveModal::EditProfile) => self.edit_profile_saving,
                    Some(ActiveModal::AddToPlaylist(_)) => self.add_playlist_busy,
                    Some(ActiveModal::Hotkeys) | None => false,
                };
                if busy {
                    return Task::none();
                }
                if matches!(self.modal, Some(ActiveModal::SignIn)) {
                    self.token_input.clear();
                    self.token_revealed = false;
                }
                let mut close_task = Task::none();
                if matches!(self.modal, Some(ActiveModal::Settings)) {
                    let bg_reverted = self.draft_custom_bg_path != self.custom_bg_path
                        || self.bg_loaded_blur != self.bg_blur;
                    let abandoned = std::mem::take(&mut self.draft_imported_bg_paths);
                    if !abandoned.is_empty()
                        && let Some(themes_dir) = default_themes_dir()
                    {
                        for p in abandoned {
                            background::remove_managed_background_file(&p, &themes_dir);
                        }
                    }
                    self.draft_proxy_revealed = false;
                    self.draft_datadome_input.clear();
                    self.draft_datadome_dirty = false;
                    self.proxy_test_seq = self.proxy_test_seq.wrapping_add(1);
                    self.proxy_testing = false;
                    self.draft_theme = self.theme_mode;
                    self.draft_accent_preset = self.accent_preset;
                    self.draft_custom_bg_path = self.custom_bg_path.clone();
                    self.draft_bg_dim = self.bg_dim;
                    self.draft_bg_blur = self.bg_blur;
                    self.draft_panel_opacity = self.panel_opacity;
                    self.draft_bg_auto_accent = self.bg_auto_accent;
                    self.draft_ambient_glow_intensity = self.ambient_glow_intensity;
                    self.draft_snow_mode = self.snow_mode;
                    self.draft_visualizer_mode = self.visualizer_mode;
                    self.draft_global_hotkeys = self.global_hotkeys_enabled;
                    self.snow
                        .set_mode(self.snow_mode, self.window_width, self.window_height);
                    if self.visualizer_mode == VisualizerMode::Off {
                        self.visualizer.reset();
                    }
                    self.native
                        .apply_window_border(Some(native::border_rgb_for_theme(self.theme_mode)));
                    self.rebuild_glow_texture();
                    self.sync_accent_and_icons(true);
                    if bg_reverted {
                        close_task =
                            self.spawn_load_background(self.custom_bg_path.clone(), self.bg_blur);
                    }
                }
                self.membership_task = None;
                self.modal = None;
                self.auth_error = None;
                self.settings_error = None;
                self.edit_profile_error = None;
                self.add_playlist_error = None;
                close_task
            }

            Message::RefreshDiscover => self.fetch_discover_task(),
            Message::ScrollShelf { index, delta_x } => {
                if self.rate() == AnimationFps::Off {
                    return operation::scroll_by(home::shelf_scroll_id(index),
                        iced::widget::scrollable::AbsoluteOffset { x: delta_x, y: 0.0 });
                }
                self.motion.scroll_shelf(index, delta_x, Instant::now());
                Task::none()
            }
            Message::CancelShelfScroll => {
                self.motion.cancel_scroll();
                Task::none()
            }
            Message::DiscoverLoaded { auth_epoch, result } => {
                if auth_epoch != self.auth_epoch {
                    return Task::none();
                }
                self.discover_loading = false;
                match result {
                    Ok(mut shelves) => {
                        if self.route == NavRoute::Home && self.shelves.is_empty() && !shelves.is_empty()
                        {
                            self.motion.reveal_content(Instant::now());
                        }
                        self.discover_error = None;
                        let _ = hydrate_shelf_playlist_artwork(&mut shelves, &self.playlists);
                        let urls: Vec<String> = shelves
                            .iter()
                            .flat_map(|s| {
                                s.items
                                    .iter()
                                    .filter_map(|i| i.artwork_url().map(str::to_owned))
                            })
                            .collect();
                        self.shelves = shelves;
                        self.queue_artwork_fetches_dim(urls, DIM_CARD)
                    }
                    Err(err) => {
                        self.discover_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::RefreshFeed => self.fetch_feed_page_task(None, false),
            Message::LoadMoreFeed => {
                if self.feed_loading_more {
                    return Task::none();
                }
                let Some(next) = self.feed_next_href.clone() else {
                    return Task::none();
                };
                self.fetch_feed_page_task(Some(next), true)
            }
            Message::FeedPageLoaded {
                auth_epoch,
                seq,
                append,
                result,
            } => {
                if auth_epoch != self.auth_epoch || seq != self.feed_seq {
                    return Task::none();
                }
                self.feed_loading = false;
                self.feed_loading_more = false;
                match result {
                    Ok((tracks, next_href)) => {
                        if self.route == NavRoute::Feed
                            && self.feed_tracks.is_empty()
                            && !tracks.is_empty()
                        {
                            self.motion.reveal_content(Instant::now());
                        }
                        self.feed_error = None;
                        self.feed_next_href = next_href;
                        let urls: Vec<String> = tracks
                            .iter()
                            .filter_map(|t| t.artwork_url.clone())
                            .collect();
                        if append {
                            let existing: HashSet<u64> =
                                self.feed_tracks.iter().map(|t| t.id).collect();
                            for tr in tracks {
                                if !existing.contains(&tr.id) {
                                    self.feed_tracks.push(tr);
                                }
                            }
                        } else {
                            self.feed_tracks = tracks;
                        }
                        self.queue_artwork_fetches_dim(urls, DIM_ROW)
                    }
                    Err(err) => {
                        self.feed_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::RefreshLibrary => self.fetch_library_task(),
            Message::LibraryLoaded {
                seq,
                auth_epoch,
                result,
            } => {
                if seq != self.library_seq || auth_epoch != self.auth_epoch {
                    return Task::none();
                }
                self.library_loading = false;
                match result {
                    Ok((likes, playlists)) => {
                        if matches!(
                            self.route,
                            NavRoute::Likes | NavRoute::Library | NavRoute::Playlists
                        ) && self.likes.is_empty()
                            && self.playlists.is_empty()
                        {
                            self.motion.reveal_content(Instant::now());
                        }
                        self.library_error = None;
                        self.liked_ids = likes.iter().map(|t| t.id).collect();
                        let like_urls: Vec<String> = likes
                            .iter()
                            .filter_map(|t| t.artwork_url.clone())
                            .collect();
                        let playlist_urls: Vec<String> = playlists
                            .iter()
                            .filter_map(|p| p.artwork_url.clone())
                            .collect();
                        self.likes = likes;
                        let hydrated_shelf_urls =
                            hydrate_shelf_playlist_artwork(&mut self.shelves, &playlists);
                        self.playlists = playlists;
                        self.sync_sidebar_pill(Instant::now());
                        Task::batch([
                            self.load_playlist_memberships(),
                            self.queue_artwork_fetches_dim(like_urls, DIM_ROW),
                            self.queue_artwork_fetches_dim(playlist_urls, DIM_CARD),
                            self.queue_artwork_fetches_dim(hydrated_shelf_urls, DIM_CARD),
                        ])
                    }
                    Err(err) => {
                        self.library_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::SelectLibraryTab(tab) => {
                self.library_tab = tab;
                let pos = if tab == LibraryTab::Playlists {
                    1.0
                } else {
                    0.0
                };
                self.motion
                    .library_tab_pos
                    .set_target(pos);
                match tab {
                    LibraryTab::Playlists => {
                        let urls: Vec<String> = self
                            .playlists
                            .iter()
                            .filter_map(|p| p.artwork_url.clone())
                            .collect();
                        self.queue_artwork_fetches_dim(urls, DIM_CARD)
                    }
                    LibraryTab::Likes => {
                        let urls: Vec<String> = self
                            .likes
                            .iter()
                            .filter_map(|t| t.artwork_url.clone())
                            .collect();
                        self.queue_artwork_fetches_dim(urls, DIM_ROW)
                    }
                }
            }
            Message::OpenPlaylist(id_or_urn) => {
                self.account_menu_open = false;
                self.navigate_to(NavRoute::PlaylistDetail(id_or_urn), true)
            }
            Message::PlaylistLoaded {
                seq,
                id_or_urn,
                result,
            } => {
                if seq != self.playlist_seq || self.route != NavRoute::PlaylistDetail(id_or_urn) {
                    return Task::none();
                }
                self.playlist_loading = false;
                match result {
                    Ok((pl, tracks)) => {
                        if self.active_playlist.is_none() {
                            self.motion.reveal_content(Instant::now());
                        }
                        self.playlist_error = None;
                        let mut urls = Vec::new();
                        if let Some(ref u) = pl.artwork_url {
                            urls.push(u.clone());
                        }
                        urls.extend(tracks.iter().filter_map(|t| t.artwork_url.clone()));
                        let hydrated =
                            hydrate_shelf_playlist_artwork(&mut self.shelves, std::slice::from_ref(&pl));
                        urls.extend(hydrated);
                        self.active_playlist = Some(pl);
                        self.active_playlist_tracks = tracks;
                        self.queue_artwork_fetches(urls)
                    }
                    Err(err) => {
                        self.playlist_error = Some(err);
                        Task::none()
                    }
                }
            }

            // Track detail & comments
            Message::OpenTrackDetail(track_id) => {
                self.account_menu_open = false;
                self.navigate_to(NavRoute::TrackDetail(track_id), true)
            }
            Message::TrackDetailLoaded { seq, result } => {
                if seq != self.track_detail_seq {
                    return Task::none();
                }
                self.track_detail_loading = false;
                match result {
                    Ok(detail) => {
                        self.track_detail_error = None;
                        let mut urls = Vec::new();
                        if let Some(ref u) = detail.track.artwork_url {
                            urls.push(u.clone());
                        }
                        if let Some(ref u) = detail.author_avatar_url {
                            urls.push(u.clone());
                        }
                        urls.extend(
                            detail
                                .comments
                                .iter()
                                .filter_map(|c| c.author_avatar_url.clone()),
                        );
                        let tid = detail.track.id;
                        let wf_url_opt = detail.track.waveform_url.clone();
                        self.active_track_detail = Some(detail);

                        let mut tasks = vec![self.queue_artwork_fetches_dim(urls, DIM_HERO)];
                        if self.waveform_track_id != Some(tid)
                            && self.track_detail_waveform.0 != Some(tid)
                            && let Some(wf_url) = wf_url_opt
                        {
                            let cache = Arc::clone(&self.media_cache);
                            let client = self.sc_client.clone();
                            tasks.push(Task::perform(
                                async move {
                                    cache
                                        .get_or_fetch_waveform(&client, &wf_url)
                                        .await
                                        .unwrap_or_default()
                                },
                                move |peaks| Message::TrackDetailWaveformLoaded {
                                    seq,
                                    track_id: tid,
                                    peaks,
                                },
                            ));
                        }
                        Task::batch(tasks)
                    }
                    Err(err) => {
                        self.track_detail_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::TrackDetailWaveformLoaded {
                seq,
                track_id,
                peaks,
            } => {
                if seq == self.track_detail_seq {
                    let has_peaks = !peaks.is_empty();
                    self.track_detail_waveform = (Some(track_id), peaks);
                    if has_peaks {
                        self.motion.start_waveform_reveal(true, Instant::now());
                    }
                }
                Task::none()
            }
            Message::SeekTrackDetail(pos) => {
                let Some(ref detail) = self.active_track_detail else {
                    return Task::none();
                };
                let track = detail.track.clone();
                self.update(Message::SeekOrPlayTrackAt {
                    track,
                    position: pos,
                })
            }
            Message::SeekOrPlayTrackAt { track, position } => {
                if self.player_snapshot.track.as_ref().map(|t| t.id) == Some(track.id) {
                    self.pending_seek_after_play = None;
                    self.update(Message::SeekRequested(position))
                } else {
                    self.pending_seek_after_play = Some((track.id, position));
                    self.update(Message::PlayTracks {
                        tracks: vec![track],
                        start_index: 0,
                    })
                }
            }
            Message::CommentDraftChanged(val) => {
                self.comment_draft = val;
                Task::none()
            }
            Message::ToggleCommentAttachTime => {
                self.comment_attach_time = !self.comment_attach_time;
                Task::none()
            }
            Message::SubmitComment => {
                let Some(ref detail) = self.active_track_detail else {
                    return Task::none();
                };
                let Some(token) = self.current_token() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                let text_body = self.comment_draft.trim().to_string();
                if text_body.is_empty() {
                    self.comment_error = Some("Write a comment before posting.".to_string());
                    return Task::none();
                }
                let track_id = detail.track.id;
                let is_active = self.player_snapshot.track.as_ref().map(|t| t.id) == Some(track_id);
                let ts_ms = if self.comment_attach_time && is_active {
                    Some(self.player_snapshot.position.as_millis() as i64)
                } else if self.comment_attach_time {
                    Some(0)
                } else {
                    None
                };
                let me_profile = self.user.clone();
                let seq = self.track_detail_seq;
                self.comment_posting = true;
                self.comment_error = None;
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        let json = client
                            .post_track_comment(track_id as i64, &text_body, ts_ms, &token)
                            .await
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                        let comment = parse_comment(&json).unwrap_or_else(|| UiComment {
                            id: json.get("id").and_then(|v| v.as_u64()).unwrap_or(0),
                            body: text_body,
                            timestamp_ms: ts_ms.map(|v| v.max(0) as u64),
                            created_at: Some("Just now".to_string()),
                            author_id: me_profile.as_ref().map(|u| u.id),
                            author_username: me_profile
                                .as_ref()
                                .map(|u| u.username.clone())
                                .unwrap_or_else(|| "You".to_string()),
                            author_avatar_url: me_profile.and_then(|u| u.avatar_url),
                        });
                        Ok(comment)
                    },
                    move |result| Message::CommentPosted {
                        seq,
                        track_id,
                        result,
                    },
                )
            }
            Message::CommentPosted {
                seq,
                track_id,
                result,
            } => {
                if seq != self.track_detail_seq {
                    return Task::none();
                }
                self.comment_posting = false;
                match result {
                    Ok(comment) => {
                        self.comment_draft.clear();
                        self.comment_error = None;
                        if let Some(ref mut detail) = self.active_track_detail
                            && detail.track.id == track_id
                        {
                            detail.comments.insert(0, comment);
                            detail.comment_count = detail.comment_count.saturating_add(1);
                        }
                        self.show_toast("Comment posted.".to_string(), None, false, false)
                    }
                    Err(err) => {
                        self.comment_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::SearchTag(tag) => {
                self.search_query = tag;
                self.search_tab = SearchTab::Tracks;
                self.update(Message::SearchSubmit)
            }

            // Profile & Edit Profile
            Message::OpenProfile(user_id) => {
                self.account_menu_open = false;
                self.modal = None;
                self.navigate_to(NavRoute::Profile(user_id), true)
            }
            Message::ProfileLoaded { seq, result } => {
                if seq != self.profile_seq {
                    return Task::none();
                }
                self.profile_loading = false;
                match result {
                    Ok(profile) => {
                        self.profile_error = None;
                        let mut urls = Vec::new();
                        if let Some(ref u) = profile.avatar_url {
                            urls.push(u.clone());
                        }
                        if let Some(ref u) = profile.banner_url {
                            urls.push(u.clone());
                        }
                        urls.extend(profile.tracks.iter().filter_map(|t| t.artwork_url.clone()));
                        urls.extend(
                            profile
                                .playlists
                                .iter()
                                .filter_map(|p| p.artwork_url.clone()),
                        );
                        urls.extend(profile.likes.iter().filter_map(|t| t.artwork_url.clone()));
                        self.active_profile = Some(profile);
                        self.queue_artwork_fetches(urls)
                    }
                    Err(err) => {
                        self.profile_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::SelectProfileTab(tab) => {
                self.profile_tab = tab;
                let pos = match tab {
                    ProfileTab::Tracks => 0.0,
                    ProfileTab::Playlists => 1.0,
                    ProfileTab::Likes => 2.0,
                };
                self.motion
                    .profile_tab_pos
                    .set_target(pos);
                if let Some(ref p) = self.active_profile {
                    return match tab {
                        ProfileTab::Playlists => {
                            let urls: Vec<String> = p
                                .playlists
                                .iter()
                                .filter_map(|pl| pl.artwork_url.clone())
                                .collect();
                            self.queue_artwork_fetches_dim(urls, DIM_CARD)
                        }
                        ProfileTab::Tracks => {
                            let urls: Vec<String> = p
                                .tracks
                                .iter()
                                .filter_map(|t| t.artwork_url.clone())
                                .collect();
                            self.queue_artwork_fetches_dim(urls, DIM_ROW)
                        }
                        ProfileTab::Likes => {
                            let urls: Vec<String> = p
                                .likes
                                .iter()
                                .filter_map(|t| t.artwork_url.clone())
                                .collect();
                            self.queue_artwork_fetches_dim(urls, DIM_ROW)
                        }
                    };
                }
                Task::none()
            }
            Message::ToggleFollow(user_id) => {
                if self.follow_busy {
                    return Task::none();
                }
                let Some(token) = self.current_token() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                let Some(ref mut profile) = self.active_profile else {
                    return Task::none();
                };
                if profile.id != user_id {
                    return Task::none();
                }
                let target_following = !profile.is_following;
                profile.is_following = target_following;
                if target_following {
                    profile.followers_count = profile.followers_count.saturating_add(1);
                } else {
                    profile.followers_count = profile.followers_count.saturating_sub(1);
                }
                self.follow_busy = true;
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .toggle_follow(user_id as i64, target_following, &token)
                            .await
                            .map(|_| ())
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))
                    },
                    move |result| Message::FollowToggled {
                        user_id,
                        target_following,
                        result,
                    },
                )
            }
            Message::FollowToggled {
                user_id,
                target_following,
                result,
            } => {
                self.follow_busy = false;
                if let Err(err) = result {
                    if let Some(ref mut profile) = self.active_profile
                        && profile.id == user_id
                    {
                        profile.is_following = !target_following;
                        if target_following {
                            profile.followers_count = profile.followers_count.saturating_sub(1);
                        } else {
                            profile.followers_count = profile.followers_count.saturating_add(1);
                        }
                    }
                    return self.show_toast(
                        format!("Could not update follow: {err}"),
                        None,
                        false,
                        true,
                    );
                }
                Task::none()
            }
            Message::DraftProfileUsernameChanged(v) => {
                self.draft_profile_username = v;
                Task::none()
            }
            Message::DraftProfileCityChanged(v) => {
                self.draft_profile_city = v;
                Task::none()
            }
            Message::DraftProfileCountryChanged(v) => {
                self.draft_profile_country = v;
                Task::none()
            }
            Message::DraftProfileBioChanged(v) => {
                self.draft_profile_bio = v;
                Task::none()
            }
            Message::PickProfileAvatar => pick_profile_image_task("avatar"),
            Message::PickProfileBanner => pick_profile_image_task("banner"),
            Message::ProfileImagePicked { kind, result } => match result {
                Ok(Some(picked)) => {
                    self.edit_profile_error = None;
                    if kind == "avatar" {
                        self.draft_profile_avatar = Some(picked);
                    } else {
                        self.draft_profile_banner = Some(picked);
                    }
                    Task::none()
                }
                Ok(None) => Task::none(),
                Err(err) => {
                    self.edit_profile_error = Some(err);
                    Task::none()
                }
            },
            Message::SubmitEditProfile => {
                let Some(token) = self.current_token() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                self.edit_profile_saving = true;
                self.edit_profile_error = None;
                let fields = ProfileUpdateFields {
                    username: Some(self.draft_profile_username.clone()),
                    first_name: None,
                    last_name: None,
                    city: Some(self.draft_profile_city.clone()),
                    country: Some(self.draft_profile_country.clone()),
                    description: Some(self.draft_profile_bio.clone()),
                };
                let avatar_data = self.draft_profile_avatar.as_ref().map(|p| p.data_url.clone());
                let banner_data = self.draft_profile_banner.as_ref().map(|p| p.data_url.clone());
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .update_profile(fields, &token)
                            .await
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                        if let Some(av) = avatar_data {
                            client
                                .upload_profile_image("avatar", &av, &token)
                                .await
                                .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                        }
                        if let Some(bn) = banner_data {
                            client
                                .upload_profile_image("banner", &bn, &token)
                                .await
                                .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                        }
                        Ok(())
                    },
                    Message::EditProfileSaved,
                )
            }
            Message::EditProfileSaved(res) => {
                self.edit_profile_saving = false;
                match res {
                    Ok(()) => {
                        self.modal = None;
                        let mut tasks = vec![self.show_toast(
                            "Profile updated.".to_string(),
                            None,
                            false,
                            false,
                        )];
                        if let Some(ref me) = self.user
                            && self.route == NavRoute::Profile(me.id)
                        {
                            tasks.push(self.fetch_profile_task(me.id));
                        }
                        Task::batch(tasks)
                    }
                    Err(err) => {
                        self.edit_profile_error = Some(err);
                        Task::none()
                    }
                }
            }

            // Search
            Message::SearchQueryChanged(q) => {
                self.search_query = q;
                self.search_seq = self.search_seq.wrapping_add(1);
                let seq = self.search_seq;
                if !self.search_query.trim().is_empty() {
                    if self.route != NavRoute::Search {
                        push_history(&mut self.history_back, &mut self.history_forward, self.route.clone());
                        self.route = NavRoute::Search;
                    }
                    self.search_loading = true;
                    Task::perform(
                        async move {
                            tokio::time::sleep(Duration::from_millis(SEARCH_DEBOUNCE_MS)).await;
                            seq
                        },
                        Message::SearchDebounceFired,
                    )
                } else {
                    self.search_loading = false;
                    self.search_results = SearchResults::default();
                    self.search_error = None;
                    Task::none()
                }
            }
            Message::SearchDebounceFired(seq) => {
                if seq != self.search_seq {
                    return Task::none();
                }
                self.run_search_task(seq)
            }
            Message::SearchSubmit => {
                self.search_seq = self.search_seq.wrapping_add(1);
                let seq = self.search_seq;
                if self.search_query.trim().is_empty() {
                    return Task::none();
                }
                if self.route != NavRoute::Search {
                    push_history(&mut self.history_back, &mut self.history_forward, self.route.clone());
                    self.route = NavRoute::Search;
                }
                self.run_search_task(seq)
            }
            Message::SearchLoaded { seq, result } => {
                if seq != self.search_seq {
                    return Task::none();
                }
                self.search_loading = false;
                match result {
                    Ok(res) => {
                        self.search_error = None;
                        let mut urls: Vec<String> = res
                            .tracks
                            .iter()
                            .filter_map(|t| t.artwork_url.clone())
                            .collect();
                        urls.extend(res.playlists.iter().filter_map(|p| p.artwork_url.clone()));
                        urls.extend(res.artists.iter().filter_map(|a| a.avatar_url.clone()));
                        self.search_results = res;
                        self.queue_artwork_fetches(urls)
                    }
                    Err(err) => {
                        self.search_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::SelectSearchTab(tab) => {
                self.search_tab = tab;
                let pos = match tab {
                    SearchTab::Tracks => 0.0,
                    SearchTab::Playlists => 1.0,
                    SearchTab::Artists => 2.0,
                };
                self.motion
                    .search_tab_pos
                    .set_target(pos);
                match tab {
                    SearchTab::Playlists => {
                        let urls: Vec<String> = self
                            .search_results
                            .playlists
                            .iter()
                            .filter_map(|pl| pl.artwork_url.clone())
                            .collect();
                        self.queue_artwork_fetches_dim(urls, DIM_CARD)
                    }
                    SearchTab::Artists => {
                        let urls: Vec<String> = self
                            .search_results
                            .artists
                            .iter()
                            .filter_map(|a| a.avatar_url.clone())
                            .collect();
                        self.queue_artwork_fetches_dim(urls, DIM_CARD)
                    }
                    SearchTab::Tracks => {
                        let urls: Vec<String> = self
                            .search_results
                            .tracks
                            .iter()
                            .filter_map(|t| t.artwork_url.clone())
                            .collect();
                        self.queue_artwork_fetches_dim(urls, DIM_ROW)
                    }
                }
            }

            // Playback & queue
            Message::PlayTracks {
                tracks,
                start_index,
            } => {
                if tracks.is_empty() {
                    return Task::none();
                }
                let start_index = start_index.min(tracks.len() - 1);
                let infos: Vec<TrackInfo> = tracks.iter().map(UiTrack::to_track_info).collect();
                let target_track = tracks.get(start_index).cloned();
                tracing::info!(
                    track_id = target_track.as_ref().map(|t| t.id),
                    title = target_track.as_ref().map(|t| t.title.as_str()).unwrap_or(""),
                    queue_len = tracks.len(),
                    start_index,
                    "ui PlayTracks"
                );
                self.queue_tracks = tracks;
                self.queue_current_index = Some(start_index);
                self.pending_play_track_id = target_track.as_ref().map(|t| t.id);
                self.pending_seek_after_play = None;
                self.consecutive_drm_skips = 0;
                self.waveform_play_seq = self.waveform_play_seq.wrapping_add(1);
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                reset_track_progress(
                    &mut self.player_snapshot,
                    &mut self.waveform_track_id,
                    &mut self.waveform_peaks,
                );
                if let Some(ref tr) = target_track {
                    self.player_snapshot.track = Some(tr.to_track_info());
                    self.player_snapshot.duration = Duration::from_millis(tr.duration_ms);
                    self.player_snapshot.position = Duration::ZERO;
                    self.player_snapshot.state = PlayerState::Buffering;
                }
                let mut tasks = Vec::new();
                if let Some(ref engine) = self.audio {
                    let eng = engine.clone();
                    tasks.push(Task::perform(
                        async move {
                            let _ = eng.play_queue(infos, start_index).await;
                        },
                        |()| Message::Noop,
                    ));
                }
                if let Some(tr) = target_track {
                    tasks.push(self.prepare_active_track_visuals(&tr));
                }
                Task::batch(tasks)
            }
            Message::ShufflePlayTracks(mut tracks) => {
                if tracks.is_empty() {
                    return Task::none();
                }
                // Simple deterministic-free Fisher-Yates shuffle seeded from current instant.
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0x9e37_79b9_7f4a_7c15);
                let mut state = seed;
                for i in (1..tracks.len()).rev() {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    let j = (state as usize) % (i + 1);
                    tracks.swap(i, j);
                }
                self.player_snapshot.shuffle = true;
                self.motion.set_shuffle(true, Instant::now());
                let set_shuffle = self.send_audio(PlayerCommand::SetShuffle(true));
                let play = self.update(Message::PlayTracks {
                    tracks,
                    start_index: 0,
                });
                Task::batch([set_shuffle, play])
            }
            Message::PlayQueueIndex(index) => {
                let tracks = self.queue_tracks.clone();
                if index < tracks.len() {
                    return self.update(Message::PlayTracks {
                        tracks,
                        start_index: index,
                    });
                }
                Task::none()
            }
            Message::RemoveQueueIndex(index) => {
                if index >= self.queue_tracks.len() {
                    return Task::none();
                }
                let was_current = self.queue_current_index == Some(index);
                self.queue_tracks.remove(index);
                if self.queue_tracks.is_empty() {
                    self.queue_current_index = None;
                    return self.send_audio(PlayerCommand::Stop);
                }
                let next_idx = if was_current {
                    index.min(self.queue_tracks.len() - 1)
                } else {
                    self.queue_current_index
                        .map(|c| if index < c { c - 1 } else { c })
                        .unwrap_or(0)
                };
                self.queue_current_index = Some(next_idx);
                if was_current {
                    let tracks = self.queue_tracks.clone();
                    return self.update(Message::PlayTracks {
                        tracks,
                        start_index: next_idx,
                    });
                }
                let synced: Vec<TrackInfo> =
                    self.queue_tracks.iter().map(UiTrack::to_track_info).collect();
                self.send_audio(PlayerCommand::SyncQueue {
                    tracks: synced,
                    current_index: next_idx,
                })
            }
            Message::MoveQueueItem { index, delta } => {
                if index >= self.queue_tracks.len() || Some(index) == self.queue_current_index {
                    return Task::none();
                }
                let upcoming: Vec<usize> = (0..self.queue_tracks.len())
                    .filter(|&i| Some(i) != self.queue_current_index)
                    .collect();
                let Some(pos) = upcoming.iter().position(|&i| i == index) else {
                    return Task::none();
                };
                let target_pos = (pos as isize + delta)
                    .clamp(0, upcoming.len().saturating_sub(1) as isize) as usize;
                let target_idx = upcoming[target_pos];
                if target_idx == index {
                    return Task::none();
                }
                let item = self.queue_tracks.remove(index);
                let insert_at = if target_idx > index {
                    target_idx.min(self.queue_tracks.len())
                } else {
                    target_idx
                };
                self.queue_tracks.insert(insert_at, item);
                if let Some(cur) = self.queue_current_index {
                    let next_cur = if index < cur && insert_at >= cur {
                        cur - 1
                    } else if index > cur && insert_at <= cur {
                        cur + 1
                    } else {
                        cur
                    };
                    self.queue_current_index = Some(next_cur);
                    let synced: Vec<TrackInfo> =
                        self.queue_tracks.iter().map(UiTrack::to_track_info).collect();
                    return self.send_audio(PlayerCommand::SyncQueue {
                        tracks: synced,
                        current_index: next_cur,
                    });
                }
                Task::none()
            }
            Message::ClearUpcomingQueue => {
                let Some(cur_idx) = self.queue_current_index else {
                    return self.update(Message::ClearQueue);
                };
                let Some(active) = self.queue_tracks.get(cur_idx).cloned() else {
                    return Task::none();
                };
                if self.queue_tracks.len() <= 1 {
                    return Task::none();
                }
                self.queue_tracks = vec![active.clone()];
                self.queue_current_index = Some(0);
                self.send_audio(PlayerCommand::SyncQueue {
                    tracks: vec![active.to_track_info()],
                    current_index: 0,
                })
            }
            Message::QueueTabSelected(tab) => {
                self.queue_tab = tab;
                Task::none()
            }
            Message::PlayHistoryIndex(idx) => {
                let Some(track) = self.play_history.get(idx).cloned() else {
                    return Task::none();
                };
                self.update(Message::PlayTracks {
                    tracks: vec![track],
                    start_index: 0,
                })
            }
            Message::ClearPlayHistory => {
                self.play_history.clear();
                Task::none()
            }
            Message::SaveQueueAsPlaylist => {
                if self.saving_queue_playlist || self.queue_tracks.is_empty() {
                    return Task::none();
                }
                let Some(token) = self.current_token() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                let track_ids: Vec<i64> = self
                    .queue_tracks
                    .iter()
                    .filter_map(|t| i64::try_from(t.id).ok())
                    .collect();
                if track_ids.is_empty() {
                    return Task::none();
                }
                let title = self
                    .queue_current_index
                    .and_then(|i| self.queue_tracks.get(i))
                    .map(|t| format!("Queue — {}", t.title.chars().take(36).collect::<String>()))
                    .unwrap_or_else(|| "Saved Queue".to_string());
                self.saving_queue_playlist = true;
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .create_playlist_with_tracks(&title, false, &track_ids, &token)
                            .await
                            .map(|_| format!("Saved {} tracks to playlist \"{title}\".", track_ids.len()))
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))
                    },
                    Message::QueuePlaylistSaved,
                )
            }
            Message::QueuePlaylistSaved(res) => {
                self.saving_queue_playlist = false;
                match res {
                    Ok(msg) => Task::batch([
                        self.show_toast(msg, None, false, false),
                        self.fetch_library_task(),
                    ]),
                    Err(err) => {
                        if is_datadome_error(&err) {
                            self.show_datadome_toast(
                                "DataDome blocked playlist creation — paste datadome cookie in Settings -> Advanced",
                            )
                        } else {
                            self.show_toast(err, None, false, true)
                        }
                    }
                }
            }
            Message::ClearQueue => {
                self.queue_tracks.clear();
                self.queue_current_index = None;
                self.pending_play_track_id = None;
                self.pending_seek_after_play = None;
                self.consecutive_drm_skips = 0;
                self.waveform_play_seq = self.waveform_play_seq.wrapping_add(1);
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.motion.set_playing(false, false, Instant::now());
                reset_track_progress(
                    &mut self.player_snapshot,
                    &mut self.waveform_track_id,
                    &mut self.waveform_peaks,
                );
                self.send_audio(PlayerCommand::Stop)
            }
            Message::TogglePlayPause => match self.player_snapshot.state {
                PlayerState::Playing => {
                    self.motion.set_playing(false, true, Instant::now());
                    self.send_audio(PlayerCommand::Pause)
                }
                PlayerState::Paused => {
                    self.motion.set_playing(true, true, Instant::now());
                    self.send_audio(PlayerCommand::Resume)
                }
                _ => {
                    if let Some(idx) = self.queue_current_index {
                        self.motion.set_playing(true, true, Instant::now());
                        self.update(Message::PlayQueueIndex(idx))
                    } else {
                        Task::none()
                    }
                }
            },
            Message::NextTrack => {
                self.pending_play_track_id = None;
                self.consecutive_drm_skips = 0;
                self.send_audio(PlayerCommand::Next)
            }
            Message::PrevTrack => {
                self.pending_play_track_id = None;
                self.consecutive_drm_skips = 0;
                self.send_audio(PlayerCommand::Prev)
            }
            Message::ToggleShuffle => {
                let next = !self.player_snapshot.shuffle;
                self.player_snapshot.shuffle = next;
                self.motion.set_shuffle(next, Instant::now());
                self.send_audio(PlayerCommand::SetShuffle(next))
            }
            Message::CycleRepeat => {
                let next = match self.player_snapshot.repeat {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                self.player_snapshot.repeat = next;
                self.motion
                    .set_repeat(next != RepeatMode::Off, Instant::now());
                self.send_audio(PlayerCommand::SetRepeat(next))
            }
            Message::Scrub {
                position,
                detail,
                dragged,
                hovered,
            } => {
                self.motion.set_waveform_hovered(detail, hovered, Instant::now());
                let duration = self.player_snapshot.duration.as_secs_f32();
                let active = !detail
                    || self.active_track_detail.as_ref().is_some_and(|d| {
                        self.player_snapshot
                            .track
                            .as_ref()
                            .is_some_and(|t| t.id == d.track.id)
                    });
                if !dragged && active && duration > 0.0 {
                    self.motion.seek_to(
                        self.player_snapshot.position.as_secs_f32() / duration,
                        position.as_secs_f32() / duration,
                        Instant::now(),
                    );
                } else {
                    self.motion.end_seek();
                }
                self.update(if detail {
                    Message::SeekTrackDetail(position)
                } else {
                    Message::SeekRequested(position)
                })
            }
            Message::SeekRequested(pos) => {
                let clamped = if self.player_snapshot.duration.is_zero() {
                    pos
                } else {
                    pos.min(self.player_snapshot.duration)
                };
                self.player_snapshot.position = clamped;
                if let Some(ref track) = self.player_snapshot.track {
                    let playing = self.player_snapshot.state == PlayerState::Playing;
                    if playing {
                        self.push_discord_update(track, true, clamped, self.player_snapshot.duration);
                    }
                    self.native.update_media(SmtcUpdate {
                        track_id: track.id,
                        title: &track.title,
                        artist: &track.artist,
                        cover_url: track.artwork_url.as_deref(),
                        duration: self.player_snapshot.duration,
                        position: clamped,
                        state: if playing {
                            SmtcState::Playing
                        } else {
                            SmtcState::Paused
                        },
                    });
                }
                self.send_audio(PlayerCommand::Seek(clamped))
            }
            Message::VolumeChanged(v) => {
                let clamped = v.clamp(0.0, 1.0);
                self.volume = clamped;
                self.muted = clamped <= 0.001;
                if clamped > 0.05 {
                    self.last_nonzero_volume = clamped;
                }
                self.send_audio(PlayerCommand::SetVolume(clamped))
            }
            Message::ToggleMute => {
                self.muted = !self.muted;
                let target = if self.muted {
                    0.0
                } else {
                    self.last_nonzero_volume.max(0.2)
                };
                self.volume = target;
                self.send_audio(PlayerCommand::SetVolume(target))
            }
            Message::AudioEvent(ev) => self.handle_audio_event(ev),
            Message::AudioLagged(skipped) => {
                tracing::warn!(skipped, "handling audio broadcast lag via engine resync");
                self.resync_from_engine()
            }
            Message::WaveformLoaded {
                play_seq,
                track_id,
                peaks,
            } => {
                let applied = play_seq == self.waveform_play_seq
                    && self.player_snapshot.state != PlayerState::DrmBlocked
                    && (self.waveform_track_id == Some(track_id)
                        || self.player_snapshot.track.as_ref().map(|t| t.id) == Some(track_id));
                tracing::info!(
                    track_id,
                    play_seq,
                    expected_seq = self.waveform_play_seq,
                    peaks_len = peaks.len(),
                    applied,
                    "ui WaveformLoaded"
                );
                if applied {
                    let has_peaks = !peaks.is_empty();
                    self.waveform_track_id = Some(track_id);
                    self.waveform_peaks = peaks;
                    if has_peaks {
                        let now = Instant::now();
                        self.motion.start_waveform_reveal(false, now);
                        if self.route == NavRoute::TrackDetail(track_id) {
                            self.motion.start_waveform_reveal(true, now);
                        }
                    }
                }
                Task::none()
            }
            Message::WaveformHoverChanged { is_detail, hovered } => {
                self.motion
                    .set_waveform_hovered(is_detail, hovered, Instant::now());
                Task::none()
            }

            Message::ArtworkLoaded { url, artwork } => {
                match artwork {
                    Some(decoded) => {
                        let accent = decoded.accent_rgb;
                        let grad = decoded.accent_gradient;
                        let is_active_cover = self
                            .player_snapshot
                            .track
                            .as_ref()
                            .and_then(|t| t.artwork_url.as_deref())
                            == Some(url.as_str());
                        if self.artwork.peek(&url).is_none() {
                            self.motion.artwork_arrived(url, Instant::now());
                        }
                        self.artwork.insert(decoded);
                        if is_active_cover {
                            self.cover_gradient = Some(grad);
                            self.set_ambient_color(accent);
                            if self.effective_accent_preset() == AccentPreset::AdaptiveCoverGlow {
                                self.sync_accent_and_icons(true);
                            }
                        }
                    }
                    None => self.artwork.finish_failed(&url),
                }
                Task::none()
            }

            // Likes & playlists mutations
            Message::ToggleLike(track_id) => {
                let Some(profile) = self.user.clone() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                let Some(token) = self.current_token() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                let target_liked = !self.liked_ids.contains(&track_id);
                if target_liked {
                    self.liked_ids.insert(track_id);
                } else {
                    self.liked_ids.remove(&track_id);
                }
                self.motion
                    .trigger_like_pop(track_id, target_liked, Instant::now());
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .toggle_like(profile.id, track_id, target_liked, &token)
                            .await
                            .map(|_| ())
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))
                    },
                    move |result| Message::LikeToggled {
                        track_id,
                        target_liked,
                        result,
                    },
                )
            }
            Message::LikeToggled {
                track_id,
                target_liked,
                result,
            } => {
                if let Err(err) = result {
                    if target_liked {
                        self.liked_ids.remove(&track_id);
                    } else {
                        self.liked_ids.insert(track_id);
                    }
                    if is_datadome_error(&err) {
                        return self.show_datadome_toast(
                            "DataDome blocked like — paste datadome cookie in Settings -> Advanced",
                        );
                    }
                    return self.show_toast(
                        format!("Could not update like: {err}"),
                        None,
                        false,
                        true,
                    );
                }
                Task::none()
            }
            Message::AddPlaylistFilterChanged(f) => {
                self.add_playlist_filter = f;
                Task::none()
            }
            Message::ToggleNewPlaylistCreator => {
                self.new_playlist_open = !self.new_playlist_open;
                self.add_playlist_error = None;
                Task::none()
            }
            Message::NewPlaylistTitleChanged(t) => {
                self.new_playlist_title = t;
                Task::none()
            }
            Message::NewPlaylistPublicChanged(p) => {
                self.new_playlist_public = p;
                Task::none()
            }
            Message::SubmitNewPlaylist(track_id) => {
                if self.add_playlist_busy || self.pending_edit.is_some() {
                    return Task::none();
                }
                let Some(token) = self.current_token() else {
                    self.modal = Some(ActiveModal::SignIn);
                    return Task::none();
                };
                let title = self.new_playlist_title.trim().to_string();
                if title.is_empty() {
                    self.add_playlist_error = Some("Enter a playlist title.".to_string());
                    return Task::none();
                }
                let is_public = self.new_playlist_public;
                self.add_playlist_busy = true;
                self.add_playlist_error = None;
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .create_playlist(&title, is_public, Some(track_id as i64), &token)
                            .await
                            .map(|_| format!("Created playlist \"{title}\" and added track."))
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))
                    },
                    Message::PlaylistCreated,
                )
            }
            Message::PlaylistCreated(res) => {
                self.add_playlist_busy = false;
                match res {
                    Ok(msg) => {
                        self.modal = None;
                        self.membership_task = None;
                        self.new_playlist_open = false;
                        self.new_playlist_title.clear();
                        Task::batch([
                            self.show_toast(msg, None, false, false),
                            self.fetch_library_task(),
                        ])
                    }
                    Err(err) => {
                        if is_datadome_error(&err) {
                            self.add_playlist_error = Some(
                                "DataDome blocked playlist edit — paste datadome cookie in Settings -> Advanced."
                                    .to_string(),
                            );
                            return self.show_datadome_toast(
                                "DataDome blocked playlist edit — paste datadome cookie in Settings -> Advanced",
                            );
                        }
                        self.add_playlist_error = Some(err);
                        Task::none()
                    }
                }
            }
            Message::PlaylistMembershipLoaded {
                seq,
                playlist_id,
                result,
            } => {
                if seq != self.membership_seq
                    || !matches!(self.modal, Some(ActiveModal::AddToPlaylist(_)))
                {
                    return Task::none();
                }
                match result {
                    Ok(ids) => {
                        if let Some(pl) = self
                            .playlists
                            .iter_mut()
                            .find(|p| p.numeric_id == Some(playlist_id))
                        {
                            pl.track_count = ids.len();
                            pl.track_ids = ids;
                            pl.track_ids_complete = true;
                        }
                    }
                    Err(err) => {
                        self.membership_failed.insert(playlist_id);
                        self.add_playlist_error =
                            Some("Could not check some playlists. Reopen to retry.".into());
                        if is_datadome_error(&err) {
                            return self.playlist_edit_error(err);
                        }
                    }
                }
                Task::none()
            }
            Message::TogglePlaylistTrack {
                playlist_id,
                track_id,
            } => self.edit_playlist(playlist_id, track_id, None),
            Message::RemovePlaylistRow {
                playlist_id,
                track_id,
                index,
            } => self.edit_playlist(playlist_id, track_id, Some(index)),
            Message::PlaylistEdited(result) => self.finish_playlist_edit(result),

            // Auth
            Message::TokenInputChanged(val) => {
                self.token_input = val;
                Task::none()
            }
            Message::ToggleTokenReveal => {
                self.token_revealed = !self.token_revealed;
                Task::none()
            }
            Message::SubmitToken => {
                let clean = normalize_oauth_token(&self.token_input);
                if clean.is_empty() || clean.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    self.auth_error =
                        Some("Paste a valid oauth_token cookie value without spaces.".to_string());
                    return Task::none();
                }
                self.auth_busy = true;
                self.auth_error = None;
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        let result = client
                            .get_me_checked(&clean)
                            .await
                            .and_then(|json| {
                                parse_user_profile(&json).ok_or_else(|| {
                                    GetMeError::Recoverable(
                                        "profile response missing user id".to_string(),
                                    )
                                })
                            });
                        (clean, result)
                    },
                    |(token, result)| Message::TokenVerified { token, result },
                )
            }
            Message::TokenVerified { token, result } => {
                self.auth_busy = false;
                match result {
                    Ok(profile) => {
                        self.auth_epoch = self.auth_epoch.wrapping_add(1);
                        let avatar_opt = profile.avatar_url.clone();
                        self.user = Some(profile);
                        self.token_input.clear();
                        self.token_revealed = false;
                        self.auth_error = None;
                        self.modal = None;

                        let to_save = self.settings.write().ok().map(|mut s| {
                            s.oauth_token = Some(token);
                            s.clone()
                        });
                        self.sc_client.clear_user_cache();

                        let mut tasks = vec![
                            self.fetch_discover_task(),
                            self.fetch_library_task(),
                            self.fetch_feed_page_task(None, false),
                            self.show_toast("Signed in to SoundCloud.".to_string(), None, false, false),
                        ];
                        if let (Some(path), Some(cfg)) = (self.settings_path.clone(), to_save) {
                            tasks.push(Task::perform(
                                async move { AppSettings::save_to_path_async(path, cfg).await },
                                |_| Message::Noop,
                            ));
                        }
                        if let Some(av) = avatar_opt {
                            tasks.push(self.queue_artwork_fetches_dim(vec![av], DIM_ROW));
                        }
                        Task::batch(tasks)
                    }
                    Err(err) => {
                        self.auth_error = Some(redact_credentials_in_text(&err.to_string()));
                        Task::none()
                    }
                }
            }
            Message::SessionChecked(res) => match res {
                Ok(Some(profile)) => {
                    let av = profile.avatar_url.clone();
                    self.user = Some(profile);
                    let mut tasks = vec![
                        self.fetch_library_task(),
                        self.fetch_feed_page_task(None, false),
                    ];
                    if let Some(url) = av {
                        tasks.push(self.queue_artwork_fetches_dim(vec![url], DIM_ROW));
                    }
                    Task::batch(tasks)
                }
                Ok(None) => {
                    // Explicit confirmed HTTP 401 cleared token in sc-core.
                    self.user = None;
                    self.show_toast(
                        "Session expired — sign in again with oauth_token".to_string(),
                        None,
                        false,
                        true,
                    )
                }
                Err(err) => self.show_toast(
                    format!(
                        "Could not verify saved session (token kept): {}",
                        redact_credentials_in_text(&err.to_string())
                    ),
                    None,
                    false,
                    true,
                ),
            },
            Message::SignOut => {
                self.auth_epoch = self.auth_epoch.wrapping_add(1);
                self.feed_seq = self.feed_seq.wrapping_add(1);
                self.user = None;
                self.account_menu_open = false;
                self.token_input.clear();
                self.likes.clear();
                self.liked_ids.clear();
                self.membership_task = None;
                self.playlists.clear();
                self.sync_sidebar_pill(Instant::now());
                self.feed_tracks.clear();
                self.feed_next_href = None;
                self.modal = None;
                self.sc_client.clear_user_cache();

                let to_save = self.settings.write().ok().map(|mut s| {
                    s.oauth_token = None;
                    s.clone()
                });
                let mut tasks = vec![
                    self.fetch_discover_task(),
                    self.show_toast("Signed out.".to_string(), None, false, false),
                ];
                if let (Some(path), Some(cfg)) = (self.settings_path.clone(), to_save) {
                    tasks.push(Task::perform(
                        async move { AppSettings::save_to_path_async(path, cfg).await },
                        |_| Message::Noop,
                    ));
                }
                Task::batch(tasks)
            }

            // Settings
            Message::SettingsSearchChanged(q) => {
                self.settings_search = q;
                Task::none()
            }
            Message::DraftThemeChanged(t) => {
                self.draft_theme = t;
                self.motion
                    .theme_seg_pos
                    .set_target(if t == ThemeMode::Amoled { 1.0 } else { 0.0 });
                self.native
                    .apply_window_border(Some(native::border_rgb_for_theme(t)));
                self.rebuild_glow_texture();
                Task::none()
            }
            Message::DraftAccentPresetChanged(preset) => {
                self.draft_accent_preset = preset;
                self.sync_accent_and_icons(true);
                Task::none()
            }
            Message::PickCustomBackground => {
                if self.bg_loading {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        let picked = rfd::AsyncFileDialog::new()
                            .set_title("Choose Background Image or Animated GIF / WebP")
                            .add_filter(
                                "Images & Animated GIF/WebP",
                                &["png", "jpg", "jpeg", "webp", "gif"],
                            )
                            .pick_file()
                            .await?;
                        let src = picked.path().to_path_buf();
                        let Some(themes_dir) = default_themes_dir() else {
                            return Some(Err("Could not locate local app themes directory.".to_string()));
                        };
                        let res = tokio::task::spawn_blocking(move || {
                            background::import_background_to_themes_dir(&src, &themes_dir)
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("Background import task failed: {e}")));
                        Some(res)
                    },
                    Message::CustomBackgroundPicked,
                )
            }
            Message::CustomBackgroundPicked(None) => Task::none(),
            Message::CustomBackgroundPicked(Some(Ok(dest_path))) => {
                self.settings_error = None;
                self.draft_imported_bg_paths.push(dest_path.clone());
                let path_str = dest_path.to_string_lossy().into_owned();
                self.draft_custom_bg_path = Some(path_str.clone());
                self.spawn_load_background(Some(path_str), self.draft_bg_blur)
            }
            Message::CustomBackgroundPicked(Some(Err(err))) => {
                self.settings_error = Some(err);
                Task::none()
            }
            Message::RemoveCustomBackground => {
                self.draft_custom_bg_path = None;
                self.bg_status_note = None;
                self.spawn_load_background(None, 0)
            }
            Message::CustomBackgroundLoaded {
                seq,
                blur_px,
                result,
            } => {
                if seq != self.bg_load_seq {
                    return Task::none();
                }
                self.bg_loading = false;
                match result {
                    Ok(decoded) => {
                        tracing::info!(
                            width = decoded.width,
                            height = decoded.height,
                            frames = decoded.frames.len(),
                            total_bytes = decoded.total_bytes,
                            blur_px,
                            "custom background ready"
                        );
                        let first_delay = decoded
                            .frames
                            .first()
                            .map(|f| f.delay)
                            .unwrap_or(Duration::from_millis(100));
                        self.bg_frames = decoded.frames;
                        self.bg_frame_idx = 0;
                        self.bg_next_frame_at = Instant::now() + first_delay;
                        self.bg_accent_gradient = Some(decoded.accent_gradient);
                        self.bg_status_note = decoded.truncated_notice;
                        self.bg_loaded_blur = blur_px;
                        if self.effective_bg_auto_accent() {
                            self.sync_accent_and_icons(true);
                        }
                    }
                    Err(err) => {
                        self.bg_frames.clear();
                        self.bg_frame_idx = 0;
                        self.bg_accent_gradient = None;
                        self.bg_status_note = Some(err);
                    }
                }
                Task::none()
            }
            Message::DraftBgDimChanged(v) => {
                self.draft_bg_dim = v.clamp(0.0, 0.90);
                Task::none()
            }
            Message::DraftBgBlurChanged(px) => {
                self.draft_bg_blur = px.min(24);
                Task::none()
            }
            Message::CommitDraftBgBlur => {
                if self.draft_custom_bg_path.is_some() && self.draft_bg_blur != self.bg_loaded_blur
                {
                    return self.spawn_load_background(
                        self.draft_custom_bg_path.clone(),
                        self.draft_bg_blur,
                    );
                }
                Task::none()
            }
            Message::DraftPanelOpacityChanged(v) => {
                self.draft_panel_opacity = v.clamp(0.35, 1.0);
                Task::none()
            }
            Message::DraftBgAutoAccentChanged(b) => {
                self.draft_bg_auto_accent = b;
                self.sync_accent_and_icons(true);
                Task::none()
            }
            Message::DraftAmbientGlowChanged(v) => {
                self.draft_ambient_glow_intensity = v.clamp(0.0, 1.0);
                self.rebuild_canvas_glow_texture();
                Task::none()
            }
            Message::DraftRate(rate) => {
                self.draft_fps = rate;
                Task::none()
            }
            Message::DraftBackend(api) => {
                self.draft_backend = api;
                Task::none()
            }
            Message::DraftSnowModeChanged(mode) => {
                self.draft_snow_mode = mode;
                self.snow
                    .set_mode(mode, self.window_width, self.window_height);
                self.last_anim_tick = None;
                Task::none()
            }
            Message::DraftVisualizerModeChanged(mode) => {
                self.draft_visualizer_mode = mode;
                if mode == VisualizerMode::Off {
                    self.visualizer.reset();
                }
                Task::none()
            }
            Message::EqEnabledChanged(enabled) => {
                let now = Instant::now();
                self.eq_enabled = enabled;
                self.motion.set_eq_toggle(enabled, now);
                if let Some(ref engine) = self.audio {
                    engine.set_eq(enabled, self.eq_bands_db);
                }
                self.persist_dsp_settings()
            }
            Message::EqPresetSelected(preset) => {
                let now = Instant::now();
                apply_eq_preset(
                    preset,
                    &mut self.eq_enabled,
                    &mut self.eq_preset,
                    &mut self.eq_bands_db,
                );
                self.motion.set_eq_toggle(self.eq_enabled, now);
                if let Some(ref engine) = self.audio {
                    engine.set_eq(self.eq_enabled, self.eq_bands_db);
                }
                self.persist_dsp_settings()
            }
            Message::EqBandChanged { band, gain_db } => {
                if band < 5 {
                    let now = Instant::now();
                    self.eq_bands_db[band] = gain_db.clamp(-12.0, 12.0);
                    self.eq_preset = EqPreset::Custom;
                    self.eq_enabled = true;
                    self.motion.set_eq_toggle(true, now);
                    if let Some(ref engine) = self.audio {
                        engine.set_eq(true, self.eq_bands_db);
                    }
                }
                Task::none()
            }
            Message::EqResetFlat => {
                let now = Instant::now();
                apply_eq_preset(
                    EqPreset::Flat,
                    &mut self.eq_enabled,
                    &mut self.eq_preset,
                    &mut self.eq_bands_db,
                );
                self.motion.set_eq_toggle(self.eq_enabled, now);
                if let Some(ref engine) = self.audio {
                    engine.set_eq(self.eq_enabled, self.eq_bands_db);
                }
                self.persist_dsp_settings()
            }
            Message::CommitEqSettings => self.persist_dsp_settings(),
            Message::VolumeNormChanged(enabled) => {
                let now = Instant::now();
                self.volume_normalization = enabled;
                self.motion.set_norm_toggle(enabled, now);
                if let Some(ref engine) = self.audio {
                    engine.set_volume_normalization(enabled);
                }
                self.persist_dsp_settings()
            }
            Message::DraftGlobalHotkeysChanged(enabled) => {
                self.draft_global_hotkeys = enabled;
                Task::none()
            }
            Message::OpenHotkeysModal => {
                self.account_menu_open = false;
                self.eq_popover_open = false;
                self.modal = Some(ActiveModal::Hotkeys);
                Task::none()
            }
            Message::ToggleMiniPlayer => {
                let now = Instant::now();
                let entering = !self.mini_player_mode;
                self.mini_player_mode = entering;
                self.account_menu_open = false;
                self.eq_popover_open = false;
                if entering {
                    self.modal = None;
                    self.exiting_modal = None;
                    self.queue_open = false;
                    self.motion.set_queue_open(false, now);
                    if self.native.saved_window_bounds().is_none() {
                        self.native.capture_window_bounds();
                    }
                    let scale = self.native.dpi_scale().clamp(1.0, 3.0);
                    let mini_w_px = (mini_player::MINI_PLAYER_WIDTH * scale).round() as i32;
                    let mini_h_px = (mini_player::MINI_PLAYER_HEIGHT * scale).round() as i32;
                    let from_rect = self.native.get_current_window_rect().or_else(|| {
                        self.native.saved_window_bounds().map(|b| b.as_rect())
                    });
                    if let Some(from) = from_rect {
                        let work = self.native.get_monitor_work_area(from);
                        let anchor = self
                            .native
                            .saved_window_bounds()
                            .map_or(from, |b| b.as_rect());
                        let to = native::compute_mini_target_rect(
                            anchor,
                            mini_w_px,
                            mini_h_px,
                            work,
                        );
                        self.mini_bounds_anim = Some((from, to, true));
                    } else {
                        self.mini_bounds_anim = None;
                    }
                    self.native.set_always_on_top(true);
                    self.motion.start_mini_transition(now);
                    let target = Size::new(
                        mini_player::MINI_PLAYER_WIDTH,
                        mini_player::MINI_PLAYER_HEIGHT,
                    );
                    let has_native_anim = self.mini_bounds_anim.is_some();
                    window::latest().and_then(move |id| {
                        let t = window::set_min_size(id, Some(Size::new(360.0, 108.0)))
                            .chain(window::set_level(id, window::Level::AlwaysOnTop));
                        if has_native_anim {
                            t
                        } else {
                            t.chain(window::resize(id, target))
                        }
                    })
                } else {
                    let from_rect = self.native.get_current_window_rect();
                    let saved = self.native.saved_window_bounds();
                    if let (Some(from), Some(b)) = (from_rect, saved) {
                        self.mini_bounds_anim = Some((from, b.as_rect(), false));
                        self.native.set_always_on_top(false);
                        self.motion.start_mini_transition(now);
                        window::latest().and_then(|id| {
                            window::set_level(id, window::Level::Normal)
                                .chain(window::set_min_size(id, Some(Size::new(860.0, 540.0))))
                        })
                    } else {
                        self.mini_bounds_anim = None;
                        self.native.set_always_on_top(false);
                        let restored = self.native.restore_saved_window_bounds();
                        self.motion.start_mini_transition(now);
                        window::latest().and_then(move |id| {
                            let mut batch = vec![
                                window::set_level(id, window::Level::Normal),
                                window::set_min_size(id, Some(Size::new(860.0, 540.0))),
                            ];
                            if restored.is_none() {
                                batch.push(window::resize(id, Size::new(1280.0, 780.0)));
                            }
                            Task::batch(batch)
                        })
                    }
                }
            }
            Message::StartSelfUpdate => {
                if self.update_installing {
                    return Task::none();
                }
                let Some(info) = self.available_update.clone() else {
                    return Task::none();
                };
                if !info.supports_one_click_update() {
                    return self.show_toast(
                        "Release is missing SHA256SUMS.txt — click Open to download manually.".to_string(),
                        Some(info.html_url),
                        false,
                        true,
                    );
                }
                self.update_installing = true;
                self.update_error = None;
                self.update_status_msg =
                    Some(format!("Downloading & verifying v{}…", info.version));
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .download_and_verify_update(&info)
                            .await
                            .map_err(|e| format_update_error(&e))
                    },
                    Message::SelfUpdateReady,
                )
            }
            Message::SelfUpdateReady(res) => {
                self.update_installing = false;
                self.update_status_msg = None;
                match res {
                    Ok(staged) => match launch_staged_update_and_relaunch(&staged) {
                        Ok(()) => {
                            tracing::info!(
                                version = %staged.version,
                                sha256 = %staged.sha256_hex,
                                "launching atomic swap-and-relaunch helper; exiting current process"
                            );
                            self.update(Message::QuitApp)
                        }
                        Err(err) => {
                            let msg = format_update_error(&err);
                            self.update_error = Some(msg.clone());
                            self.show_toast(msg, None, false, true)
                        }
                    },
                    Err(err) => {
                        tracing::warn!(error = %err, "self-update failed");
                        self.update_error = Some(err.clone());
                        self.show_toast(format!("Update failed: {err}"), None, false, true)
                    }
                }
            }
            Message::BgFrameTick(now) => {
                if !self.window_hidden && !self.window_minimized {
                    self.advance_bg_frame_if_due(now);
                }
                Task::none()
            }
            Message::CacheUsageLoaded(usage) => {
                self.cache_usage = Some(usage);
                Task::none()
            }
            Message::ClearMediaCache => {
                if self.cache_clearing {
                    return Task::none();
                }
                self.cache_clearing = true;
                let cache = Arc::clone(&self.media_cache);
                Task::perform(
                    async move {
                        cache
                            .clear_all()
                            .await
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))
                    },
                    Message::MediaCacheCleared,
                )
            }
            Message::MediaCacheCleared(res) => {
                self.cache_clearing = false;
                match res {
                    Ok(usage) => {
                        self.cache_usage = Some(usage);
                        self.show_toast("Cache cleared.".to_string(), None, false, false)
                    }
                    Err(err) => {
                        self.settings_error = Some(format!("Could not clear cache: {err}"));
                        Task::none()
                    }
                }
            }
            Message::DraftProxyEnabledChanged(b) => {
                self.draft_proxy_enabled = b;
                Task::none()
            }
            Message::DraftProxySchemeSelected(scheme) => {
                self.draft_proxy_url = rewrite_proxy_scheme(&self.draft_proxy_url, scheme);
                self.motion
                    .proxy_seg_pos
                    .set_target(proxy_scheme_index(&self.draft_proxy_url));
                Task::none()
            }
            Message::DraftProxyUrlChanged(u) => {
                self.draft_proxy_url = u;
                self.motion
                    .proxy_seg_pos
                    .set_target(proxy_scheme_index(&self.draft_proxy_url));
                Task::none()
            }
            Message::ToggleProxyReveal => {
                self.draft_proxy_revealed = !self.draft_proxy_revealed;
                if self.draft_proxy_revealed {
                    operation::focus("proxy-url").chain(operation::move_cursor_to_end("proxy-url"))
                } else {
                    Task::none()
                }
            }
            Message::DraftDiscordEnabledChanged(b) => {
                self.draft_discord_enabled = b;
                Task::none()
            }
            Message::DraftMinimizeToTrayChanged(b) => {
                self.draft_minimize_to_tray = b;
                Task::none()
            }
            Message::DraftYtdlpFallbackChanged(b) => {
                self.draft_ytdlp_fallback = b;
                Task::none()
            }
            Message::YtdlpProbed { seq, status } => {
                if seq != self.ytdlp_probe_seq || self.ytdlp_downloading {
                    return Task::none();
                }
                tracing::info!(
                    available = status.available,
                    version = ?status.version,
                    source = ?status.source.map(|s| s.label()),
                    "yt-dlp probed"
                );
                self.ytdlp_status = status;
                Task::none()
            }
            Message::DownloadYtdlp => {
                if self.ytdlp_downloading {
                    return Task::none();
                }
                self.ytdlp_probe_seq = self.ytdlp_probe_seq.wrapping_add(1);
                self.ytdlp_downloading = true;
                self.ytdlp_error = None;
                let proxy_enabled = self.proxy_enabled;
                let proxy_url = self.proxy_url.clone();
                Task::perform(
                    async move {
                        download_or_update_ytdlp(proxy_enabled, &proxy_url)
                            .await
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))
                    },
                    Message::YtdlpDownloadFinished,
                )
            }
            Message::YtdlpDownloadFinished(res) => {
                self.ytdlp_downloading = false;
                match res {
                    Ok(status) => {
                        let ver = status.version.clone().unwrap_or_else(|| "latest".to_string());
                        tracing::info!(
                            version = %ver,
                            source = ?status.source.map(|s| s.label()),
                            "yt-dlp downloaded and verified"
                        );
                        self.ytdlp_status = status;
                        self.ytdlp_bot_check_seen = false;
                        self.show_toast(
                            format!("yt-dlp {ver} installed and verified."),
                            None,
                            false,
                            false,
                        )
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "yt-dlp download failed");
                        self.ytdlp_error = Some(crate::models::truncate_ellipsis(&err, 120));
                        self.show_toast(
                            format!("yt-dlp download failed: {err}"),
                            None,
                            false,
                            true,
                        )
                    }
                }
            }
            Message::DraftAudioDeviceChanged(d) => {
                self.motion.set_device_menu(false, Instant::now());
                self.draft_audio_device = d;
                Task::none()
            }
            Message::ToggleAdvancedSettings => {
                self.draft_advanced_open = !self.draft_advanced_open;
                Task::none()
            }
            Message::DraftDatadomeChanged(val) => {
                self.draft_datadome_input = val;
                self.draft_datadome_dirty = true;
                Task::none()
            }
            Message::TestProxy => {
                self.proxy_test_seq = self.proxy_test_seq.wrapping_add(1);
                let seq = self.proxy_test_seq;
                self.proxy_testing = true;
                self.proxy_test_result = None;
                let client = self.sc_client.clone();
                let url = self.draft_proxy_url.trim().to_string();
                Task::perform(
                    async move {
                        let details = client.test_proxy(Some(url.as_str())).await;
                        (seq, details)
                    },
                    |(seq, details)| Message::ProxyTested { seq, details },
                )
            }
            Message::ProxyTested { seq, details } => {
                if seq != self.proxy_test_seq {
                    return Task::none();
                }
                self.proxy_testing = false;
                self.proxy_test_result = Some(details);
                Task::none()
            }
            Message::SaveSettings | Message::SaveAndRestart => {
                if self.settings_saving {
                    return Task::none();
                }
                if self.draft_proxy_enabled
                    && let Err(err) = validate_proxy_url(&self.draft_proxy_url)
                {
                    self.settings_error = Some(redact_credentials_in_text(&err.to_string()));
                    return Task::none();
                }

                let draft_theme = self.draft_theme;
                let draft_accent_preset = self.draft_accent_preset;
                let draft_custom_bg_path = self.draft_custom_bg_path.clone();
                let draft_bg_dim = self.draft_bg_dim;
                let draft_bg_blur = self.draft_bg_blur;
                let draft_panel_opacity = self.draft_panel_opacity;
                let draft_bg_auto_accent = self.draft_bg_auto_accent;
                let draft_ambient_glow_intensity = self.draft_ambient_glow_intensity;
                let draft_snow_mode = self.draft_snow_mode;
                let draft_visualizer_mode = self.draft_visualizer_mode;
                let draft_global_hotkeys = self.draft_global_hotkeys;
                let draft_proxy_enabled = self.draft_proxy_enabled;
                let draft_proxy_url = self.draft_proxy_url.clone();
                let draft_discord_enabled = self.draft_discord_enabled;
                let draft_minimize_to_tray = self.draft_minimize_to_tray;
                let draft_ytdlp_fallback = self.draft_ytdlp_fallback;
                let draft_audio_device = self.draft_audio_device.clone();
                let current_volume = self.volume;
                let dd_dirty = self.draft_datadome_dirty;
                let dd_input = self.draft_datadome_input.clone();

                if matches!(msg, Message::SaveAndRestart) && self.settings_path.is_none() {
                    self.settings_error = Some("Cannot restart without a settings file.".to_owned());
                    return Task::none();
                }
                self.restart_pending = matches!(msg, Message::SaveAndRestart);
                let fps = self.draft_fps;
                let backend = self.draft_backend;
                self.settings_saving = true;
                self.settings_error = None;
                self.settings_save_seq = self.settings_save_seq.wrapping_add(1);
                let seq = self.settings_save_seq;

                let client = self.sc_client.clone();
                let settings_arc = Arc::clone(&self.settings);
                let path_opt = self.settings_path.clone();
                Task::perform(
                    async move {
                        // Validate proxy client construction before writing disk or mutating live state.
                        let _validated =
                            sc_core::build_http_client(draft_proxy_enabled, &draft_proxy_url)
                                .map_err(|e| redact_credentials_in_text(&e.to_string()))?;

                        // Re-read latest settings so concurrent oauth_token / client_id updates survive.
                        let latest = settings_arc
                            .read()
                            .map(|s| s.clone())
                            .unwrap_or_default();
                        let mut next = latest.clone();
                        next.theme = draft_theme;
                        next.accent_preset = draft_accent_preset;
                        next.custom_bg_path = draft_custom_bg_path;
                        next.bg_dim = draft_bg_dim;
                        next.bg_blur = draft_bg_blur;
                        next.panel_opacity = draft_panel_opacity;
                        next.bg_auto_accent = draft_bg_auto_accent;
                        next.ambient_glow_intensity = draft_ambient_glow_intensity;
                        next.animation_fps = fps;
                        next.render_backend = backend;
                        next.snow_mode = draft_snow_mode;
                        next.visualizer_mode = draft_visualizer_mode;
                        // EQ & volume normalization persist immediately from the main-screen EQ
                        // popover; keep latest committed values so Settings saves never clobber them.
                        next.eq_enabled = latest.eq_enabled;
                        next.eq_preset = latest.eq_preset;
                        next.eq_bands_db = latest.eq_bands_db;
                        next.volume_normalization = latest.volume_normalization;
                        next.global_hotkeys_enabled = draft_global_hotkeys;
                        next.proxy_enabled = draft_proxy_enabled;
                        next.proxy_url = draft_proxy_url;
                        next.discord_rpc_enabled = draft_discord_enabled;
                        next.minimize_to_tray = draft_minimize_to_tray;
                        next.ytdlp_fallback_enabled = draft_ytdlp_fallback;
                        next.audio_device = draft_audio_device;
                        next.volume = current_volume;
                        next.validate_and_sanitize();
                        preserve_server_managed_fields(&mut next, &latest);

                        if dd_dirty {
                            let clean = normalize_datadome_cookie(&dd_input);
                            next.datadome_cookie = (!clean.is_empty()).then_some(clean);
                        }

                        if let Some(path) = path_opt {
                            AppSettings::save_to_path_async(path, next.clone())
                                .await
                                .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                        }

                        // Persist committed state before swapping the live client so failures never diverge.
                        client
                            .rebuild_client(next.proxy_enabled, &next.proxy_url)
                            .await
                            .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                        if let Ok(mut guard) = settings_arc.write() {
                            let current = guard.clone();
                            preserve_server_managed_fields(&mut next, &current);
                            if dd_dirty {
                                let clean = normalize_datadome_cookie(&dd_input);
                                next.datadome_cookie = (!clean.is_empty()).then_some(clean);
                            }
                            *guard = next.clone();
                        }
                        Ok(next)
                    },
                    move |result| Message::SettingsSaved { seq, result },
                )
            }
            Message::SettingsSaved { seq, result } => {
                if seq != self.settings_save_seq {
                    return Task::none();
                }
                self.settings_saving = false;
                let restart = std::mem::take(&mut self.restart_pending);
                match result {
                    Ok(saved) => {
                        let prev_bg_path = self.custom_bg_path.clone();
                        let bg_blur_mismatch = saved.custom_bg_path.is_some()
                            && self.bg_loaded_blur != saved.bg_blur;
                        let imported_in_draft = std::mem::take(&mut self.draft_imported_bg_paths);
                        if let Some(themes_dir) = default_themes_dir() {
                            // Remove superseded temporary imports from this modal session.
                            for p in imported_in_draft {
                                if saved.custom_bg_path.as_deref() != p.to_str() {
                                    background::remove_managed_background_file(&p, &themes_dir);
                                }
                            }
                            // Remove previous committed custom background if replaced or removed.
                            if let Some(old) = prev_bg_path
                                && saved.custom_bg_path.as_deref() != Some(old.as_str())
                            {
                                background::remove_managed_background_file(
                                    std::path::Path::new(&old),
                                    &themes_dir,
                                );
                            }
                        }

                        let device_changed = self.applied_audio_device != saved.audio_device;
                        self.applied_audio_device.clone_from(&saved.audio_device);
                        let theme_changed = self.theme_mode != saved.theme;
                        self.theme_mode = saved.theme;
                        self.accent_preset = saved.accent_preset;
                        self.draft_accent_preset = saved.accent_preset;
                        self.custom_bg_path = saved.custom_bg_path.clone();
                        self.draft_custom_bg_path = saved.custom_bg_path.clone();
                        self.bg_dim = saved.bg_dim;
                        self.draft_bg_dim = saved.bg_dim;
                        self.bg_blur = saved.bg_blur;
                        self.draft_bg_blur = saved.bg_blur;
                        self.panel_opacity = saved.panel_opacity;
                        self.draft_panel_opacity = saved.panel_opacity;
                        self.bg_auto_accent = saved.bg_auto_accent;
                        self.draft_bg_auto_accent = saved.bg_auto_accent;
                        self.ambient_glow_intensity = saved.ambient_glow_intensity;
                        self.draft_ambient_glow_intensity = saved.ambient_glow_intensity;
                        self.animation_fps = saved.animation_fps;
                        self.snow_mode = saved.snow_mode;
                        self.draft_snow_mode = saved.snow_mode;
                        self.visualizer_mode = saved.visualizer_mode;
                        self.draft_visualizer_mode = saved.visualizer_mode;
                        self.eq_enabled = saved.eq_enabled;
                        self.eq_preset = saved.eq_preset;
                        self.eq_bands_db = saved.eq_bands_db;
                        self.volume_normalization = saved.volume_normalization;
                        self.global_hotkeys_enabled = saved.global_hotkeys_enabled;
                        self.draft_global_hotkeys = saved.global_hotkeys_enabled;
                        if let Some(ref engine) = self.audio {
                            engine.set_eq(saved.eq_enabled, saved.eq_bands_db);
                            engine.set_volume_normalization(saved.volume_normalization);
                        }
                        let hotkey_conflicts = self
                            .native
                            .set_global_hotkeys_enabled(saved.global_hotkeys_enabled);
                        self.snow
                            .set_mode(saved.snow_mode, self.window_width, self.window_height);
                        if saved.visualizer_mode == VisualizerMode::Off {
                            self.visualizer.reset();
                        }
                        if theme_changed {
                            self.rebuild_glow_texture();
                        }
                        self.sync_accent_and_icons(true);
                        let proxy_changed = self.proxy_enabled != saved.proxy_enabled
                            || self.proxy_url != saved.proxy_url;
                        self.proxy_enabled = saved.proxy_enabled;
                        self.proxy_url = saved.proxy_url;
                        self.discord_enabled = saved.discord_rpc_enabled;
                        self.minimize_to_tray = saved.minimize_to_tray;
                        self.draft_ytdlp_fallback = saved.ytdlp_fallback_enabled;
                        self.ytdlp_bot_check_seen = false;
                        self.native
                            .apply_window_border(Some(native::border_rgb_for_theme(saved.theme)));
                        self.discord.set_enabled(saved.discord_rpc_enabled);
                        if !saved.discord_rpc_enabled {
                            self.discord.clear();
                        }
                        self.draft_proxy_revealed = false;
                        self.draft_datadome_input.clear();
                        self.draft_datadome_dirty = false;
                        self.modal = None;
                        self.settings_error = None;
                        if restart {
                            crate::RESTART.store(true, std::sync::atomic::Ordering::Release);
                            return self.update(Message::QuitApp);
                        }
                        // Avoid tearing down and recreating the active cpal stream when only
                        // proxy/theme/behavior settings changed; only reset yt-dlp / stall cache
                        // when proxy config changed or fallback was turned off.
                        let clear_alt_task = if proxy_changed || !saved.ytdlp_fallback_enabled {
                            self.send_audio(PlayerCommand::ClearFallbackCache)
                        } else {
                            Task::none()
                        };
                        let dev_task = if device_changed {
                            self.send_audio(PlayerCommand::SetOutputDevice(saved.audio_device))
                        } else {
                            Task::none()
                        };
                        let bg_blur_task = if bg_blur_mismatch {
                            self.spawn_load_background(saved.custom_bg_path, saved.bg_blur)
                        } else {
                            Task::none()
                        };
                        let toast_text = if !hotkey_conflicts.is_empty() {
                            format!(
                                "Settings saved (hotkeys in use: {}).",
                                hotkey_conflicts.join(", ")
                            )
                        } else if proxy_changed {
                            "Settings saved (proxy reloaded).".to_string()
                        } else {
                            "Settings saved.".to_string()
                        };
                        Task::batch([
                            clear_alt_task,
                            dev_task,
                            bg_blur_task,
                            self.show_toast(toast_text, None, false, !hotkey_conflicts.is_empty()),
                        ])
                    }
                    Err(err) => {
                        self.settings_error = Some(err);
                        Task::none()
                    }
                }
            }

            Message::DismissToast => {
                self.motion.close_toast(Instant::now());
                Task::none()
            }
            Message::ToastTimerFired(seq) => {
                if seq == self.toast_seq {
                    self.motion.close_toast(Instant::now());
                }
                Task::none()
            }
            Message::OpenExternalUrl(url) => {
                if is_allowed_external_url(&url)
                    && let Err(e) = open::that(&url)
                {
                    return self.show_toast(
                        format!("Could not open browser: {e}"),
                        None,
                        false,
                        true,
                    );
                }
                Task::none()
            }
            Message::AnimTick(now) => {
                let Some(fps) = self.rate().target_fps() else {
                    return Task::none();
                };
                if fps > 60 && !self.gate.ready(now, fps) {
                    return Task::none();
                }
                let suspended = self.window_hidden || self.window_minimized;
                let dt_secs = self
                    .last_anim_tick
                    .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
                    .unwrap_or(0.016)
                    .clamp(0.0, 0.05);
                self.last_anim_tick = Some(now);

                let is_playing =
                    self.player_snapshot.state == PlayerState::Playing && !suspended;
                if is_playing {
                    self.visual_level =
                        canvas_widgets::smooth_energy_level(self.visual_level, self.audio_level);
                    if self.effective_visualizer_mode() != VisualizerMode::Off {
                        let raw_bands = self
                            .audio
                            .as_ref()
                            .map(AudioEngine::visualizer_bands)
                            .unwrap_or([0.0; sc_audio::VISUALIZER_BANDS]);
                        self.visualizer.update_from_raw(raw_bands, true);
                    } else {
                        self.visualizer.reset();
                    }
                } else {
                    self.audio_level = 0.0;
                    self.visual_level = 0.0;
                    self.visualizer.reset();
                }

                if !suspended {
                    if self.snow_enabled_and_visible() {
                        self.snow
                            .step(dt_secs, self.window_width, self.window_height);
                    }
                    self.advance_bg_frame_if_due(now);
                }

                let scroll = self.motion.step(now, is_playing, self.visual_level);

                if let Some((index, x)) = scroll {
                    return operation::scroll_by(
                        home::shelf_scroll_id(index),
                        iced::widget::scrollable::AbsoluteOffset { x, y: 0.0 },
                    );
                }
                Task::none()
            }
            Message::CheckForUpdates => {
                if self.update_checking {
                    return Task::none();
                }
                self.update_checking = true;
                self.update_error = None;
                let client = self.sc_client.clone();
                Task::perform(
                    async move {
                        client
                            .check_for_update()
                            .await
                            .map_err(|e| format_update_error(&e))
                    },
                    Message::UpdateChecked,
                )
            }
            Message::UpdateChecked(res) => {
                self.update_checking = false;
                match res {
                    Ok(opt) => {
                        self.available_update = opt;
                        self.update_error = None;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "update check failed");
                        self.available_update = None;
                        self.update_error = Some(err);
                    }
                }
                Task::none()
            }
        }
    }

    fn navigate_to(&mut self, route: NavRoute, record_history: bool) -> Task<Message> {
        let route = if route == NavRoute::Library {
            NavRoute::Likes
        } else {
            route
        };
        let route_changed = route != self.route;
        if record_history && route_changed {
            push_history(
                &mut self.history_back,
                &mut self.history_forward,
                self.route.clone(),
            );
        }
        let now = Instant::now();
        let mut tasks = Vec::new();
        match &route {
            NavRoute::Likes => {
                self.library_tab = LibraryTab::Likes;
                self.motion
                    .library_tab_pos
                    .set_target(0.0);
            }
            NavRoute::Playlists => {
                self.library_tab = LibraryTab::Playlists;
                self.motion
                    .library_tab_pos
                    .set_target(1.0);
                let urls: Vec<String> = self
                    .playlists
                    .iter()
                    .filter_map(|p| p.artwork_url.clone())
                    .collect();
                tasks.push(self.queue_artwork_fetches_dim(urls, DIM_CARD));
            }
            NavRoute::Feed if self.user.is_some() && self.feed_tracks.is_empty() => {
                tasks.push(self.fetch_feed_page_task(None, false));
            }
            NavRoute::Library if self.user.is_some() && self.likes.is_empty() => {
                tasks.push(self.fetch_library_task());
            }
            NavRoute::Home if self.shelves.is_empty() && !self.discover_loading => {
                tasks.push(self.fetch_discover_task());
            }
            NavRoute::PlaylistDetail(id) => {
                if self
                    .active_playlist
                    .as_ref()
                    .map(|p| p.id_or_urn.as_str())
                    != Some(id.as_str())
                {
                    tasks.push(self.fetch_playlist_task(id.clone()));
                }
            }
            NavRoute::TrackDetail(tid) => {
                if self.active_track_detail.as_ref().map(|d| d.track.id) != Some(*tid) {
                    tasks.push(self.fetch_track_detail_task(*tid));
                }
            }
            NavRoute::Profile(uid)
                if self.active_profile.as_ref().map(|p| p.id) != Some(*uid) =>
            {
                tasks.push(self.fetch_profile_task(*uid));
            }
            _ => {}
        }
        if route_changed {
            self.motion.cancel_scroll();
            self.motion.content.snap(1.0);
            self.motion.start_route_enter(now);
            self.motion.set_hovered_card(None, now);
            if matches!(self.route, NavRoute::TrackDetail(_)) {
                self.motion.detail_waveform_hover.snap(0.0);
            }
        }
        self.route = route;
        self.sync_sidebar_pill(now);
        Task::batch(tasks)
    }

    fn sync_sidebar_pill(&mut self, now: Instant) {
        let target = sidebar::pill_target_for_route(&self.route, &self.playlists);
        self.motion.set_sidebar_target(
            target,
            sidebar::top_nav_pill_y,
            sidebar::playlist_pill_y,
            now,
        );
    }

    fn handle_native_event(&mut self, ev: NativeEvent) -> Task<Message> {
        match ev {
            #[cfg(windows)]
            NativeEvent::Activate => {
                self.window_hidden = false;
                self.window_minimized = false;
                self.last_anim_tick = None;
                self.native.set_window_visible(true);
                Task::none()
            }
            NativeEvent::TrayToggleWindow => {
                let show = self.window_hidden || !self.native.is_window_shown();
                self.window_hidden = !show;
                if !show {
                    self.audio_level = 0.0;
                    self.visual_level = 0.0;
                    self.visualizer.reset();
                    self.last_anim_tick = None;
                    self.motion.settle_all();
                } else {
                    self.window_minimized = false;
                    self.last_anim_tick = None;
                }
                self.native.set_window_visible(show);
                Task::none()
            }
            NativeEvent::TrayTogglePlayPause | NativeEvent::MediaToggle => {
                self.update(Message::TogglePlayPause)
            }
            NativeEvent::TrayNextTrack | NativeEvent::MediaNext => {
                self.update(Message::NextTrack)
            }
            NativeEvent::MediaPrevious => self.update(Message::PrevTrack),
            NativeEvent::MediaPlay => self.send_audio(PlayerCommand::Resume),
            NativeEvent::MediaPause => self.send_audio(PlayerCommand::Pause),
            NativeEvent::MediaStop => self.send_audio(PlayerCommand::Stop),
            NativeEvent::MediaSeek(pos) => self.update(Message::SeekRequested(pos)),
            NativeEvent::GlobalLikeTrack => {
                if let Some(tid) = self.player_snapshot.track.as_ref().map(|t| t.id) {
                    self.update(Message::ToggleLike(tid))
                } else {
                    Task::none()
                }
            }
            NativeEvent::TrayQuit => self.update(Message::QuitApp),
        }
    }

    fn handle_hotkey(&mut self, ev: Event) -> Task<Message> {
        match ev {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Back)) => {
                self.update(Message::NavigateBack)
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Forward)) => {
                self.update(Message::NavigateForward)
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key {
                Key::Character(c) if c.eq_ignore_ascii_case("k") && modifiers.command() => {
                    operation::focus(titlebar::search_input_id())
                }
                Key::Character(c) if c.eq_ignore_ascii_case("m") && modifiers.command() => {
                    self.update(Message::ToggleMiniPlayer)
                }
                Key::Character(c) if c.as_str() == "," && modifiers.command() => {
                    self.update(Message::OpenSettings)
                }
                Key::Character(c)
                    if (c.as_str() == "?" || (c.as_str() == "/" && modifiers.shift()))
                        && !modifiers.command()
                        && !modifiers.alt()
                        && !self.mini_player_mode =>
                {
                    if matches!(self.modal, Some(ActiveModal::Hotkeys)) {
                        self.update(Message::CloseModal)
                    } else if self.modal.is_none() {
                        self.update(Message::OpenHotkeysModal)
                    } else {
                        Task::none()
                    }
                }
                Key::Character(c)
                    if c.eq_ignore_ascii_case("q")
                        && modifiers.is_empty()
                        && self.modal.is_none()
                        && !self.mini_player_mode =>
                {
                    self.update(Message::ToggleQueueDrawer)
                }
                Key::Character(c)
                    if c.eq_ignore_ascii_case("e")
                        && modifiers.is_empty()
                        && self.modal.is_none()
                        && !self.mini_player_mode =>
                {
                    self.update(Message::ToggleEqPopover)
                }
                Key::Named(key::Named::Escape) => {
                    if self.motion.device_menu.opacity.target() > 0.0 {
                        self.update(Message::DeviceMenu(false))
                    } else if self.modal.is_some() {
                        self.update(Message::CloseModal)
                    } else if self.eq_popover_open {
                        self.update(Message::CloseEqPopover)
                    } else if self.account_menu_open {
                        self.update(Message::CloseAccountMenu)
                    } else if self.queue_open {
                        self.queue_open = false;
                        self.motion.set_queue_open(false, Instant::now());
                        Task::none()
                    } else {
                        Task::none()
                    }
                }
                Key::Named(key::Named::ArrowLeft) if modifiers.alt() => {
                    self.update(Message::NavigateBack)
                }
                Key::Named(key::Named::ArrowRight) if modifiers.alt() => {
                    self.update(Message::NavigateForward)
                }
                Key::Named(key::Named::Space) if self.modal.is_none() => {
                    self.update(Message::TogglePlayPause)
                }
                Key::Named(key::Named::ArrowLeft) if self.modal.is_none() => {
                    let next = self.player_snapshot.position.saturating_sub(Duration::from_secs(5));
                    self.update(Message::SeekRequested(next))
                }
                Key::Named(key::Named::ArrowRight) if self.modal.is_none() => {
                    let next = self.player_snapshot.position.saturating_add(Duration::from_secs(5));
                    self.update(Message::SeekRequested(next))
                }
                Key::Named(key::Named::ArrowUp) if self.modal.is_none() => {
                    self.update(Message::VolumeChanged((self.volume + 0.05).clamp(0.0, 1.0)))
                }
                Key::Named(key::Named::ArrowDown) if self.modal.is_none() => {
                    self.update(Message::VolumeChanged((self.volume - 0.05).clamp(0.0, 1.0)))
                }
                _ => Task::none(),
            },
            _ => Task::none(),
        }
    }

    fn auth_track_id(&self) -> Option<u64> {
        self.audio
            .as_ref()
            .and_then(|e| e.snapshot().track.map(|t| t.id))
    }

    fn resync_from_engine(&mut self) -> Task<Message> {
        let Some(ref engine) = self.audio else {
            return Task::none();
        };
        let auth = engine.snapshot();
        tracing::info!(
            state = ?auth.state,
            track_id = auth.track.as_ref().map(|t| t.id),
            pos_ms = auth.position.as_millis() as u64,
            dur_ms = auth.duration.as_millis() as u64,
            "resyncing ui playback state from authoritative engine snapshot"
        );
        self.player_snapshot.shuffle = auth.shuffle;
        self.player_snapshot.repeat = auth.repeat;
        self.player_snapshot.is_alt_source = auth.is_alt_source;
        self.player_snapshot.alt_label = auth.alt_label;
        let now = Instant::now();
        self.motion.set_shuffle(auth.shuffle, now);
        self.motion.set_repeat(auth.repeat != RepeatMode::Off, now);

        match auth.state {
            PlayerState::Playing => {
                self.pending_play_track_id = None;
                self.consecutive_drm_skips = 0;
                self.player_snapshot.state = PlayerState::Playing;
                self.motion.set_playing(true, false, now);
                self.player_snapshot.position = auth.position;
                if !auth.duration.is_zero() {
                    self.player_snapshot.duration = auth.duration;
                }
                let track_opt = auth.track.clone();
                if let Some(ref tr) = track_opt {
                    self.player_snapshot.track = Some(tr.clone());
                    self.push_discord_update(tr, true, auth.position, self.player_snapshot.duration);
                    self.native.update_media(SmtcUpdate {
                        track_id: tr.id,
                        title: &tr.title,
                        artist: &tr.artist,
                        cover_url: tr.artwork_url.as_deref(),
                        duration: self.player_snapshot.duration,
                        position: auth.position,
                        state: SmtcState::Playing,
                    });
                    if self.waveform_track_id != Some(tr.id) {
                        return self.prepare_active_track_visuals(&UiTrack::from_track_info(tr));
                    }
                }
                Task::none()
            }
            PlayerState::DrmBlocked => {
                if self.player_snapshot.state == PlayerState::DrmBlocked {
                    return Task::none();
                }
                if let Some(track) = auth.track {
                    if is_stale_track_event(track.id, self.pending_play_track_id, None) {
                        tracing::info!(
                            track_id = track.id,
                            expected = ?self.pending_play_track_id,
                            "ignoring stale engine DrmBlocked during resync"
                        );
                        return Task::none();
                    }
                    self.pending_play_track_id = None;
                    let category = self
                        .unavailable_tracks
                        .get(&track.id)
                        .copied()
                        .unwrap_or(StreamUnavailableReason::WidevineDrm);
                    let reason = auth
                        .message
                        .unwrap_or_else(|| "Track unavailable for native playback".to_string());
                    return self.handle_drm_blocked(track, category, reason);
                }
                Task::none()
            }
            PlayerState::Paused => {
                self.pending_play_track_id = None;
                self.player_snapshot.state = PlayerState::Paused;
                self.motion.set_playing(false, false, now);
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.player_snapshot.position = auth.position;
                if !auth.duration.is_zero() {
                    self.player_snapshot.duration = auth.duration;
                }
                if let Some(tr) = auth.track {
                    self.player_snapshot.track = Some(tr);
                }
                Task::none()
            }
            PlayerState::Stopped => {
                self.pending_play_track_id = None;
                self.player_snapshot.state = PlayerState::Stopped;
                self.motion.set_playing(false, false, now);
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.player_snapshot.position = Duration::ZERO;
                Task::none()
            }
            PlayerState::Buffering => {
                if let Some(ref tr) = auth.track
                    && !is_stale_track_event(tr.id, self.pending_play_track_id, None)
                {
                    self.player_snapshot.state = PlayerState::Buffering;
                    self.player_snapshot.track = Some(tr.clone());
                    if !auth.duration.is_zero() {
                        self.player_snapshot.duration = auth.duration;
                    }
                    if self.waveform_track_id != Some(tr.id) {
                        return self.prepare_active_track_visuals(&UiTrack::from_track_info(tr));
                    }
                }
                Task::none()
            }
            PlayerState::Error => {
                self.player_snapshot.state = PlayerState::Error;
                self.motion.set_playing(false, false, now);
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                Task::none()
            }
        }
    }

    fn handle_drm_blocked(
        &mut self,
        track: TrackInfo,
        category: StreamUnavailableReason,
        reason: String,
    ) -> Task<Message> {
        tracing::info!(
            track_id = track.id,
            ?category,
            reason = %reason,
            "track unavailable for native playback"
        );
        self.unavailable_tracks.insert(track.id, category);
        self.pending_seek_after_play = None;
        self.waveform_play_seq = self.waveform_play_seq.wrapping_add(1);
        self.audio_level = 0.0;
        self.visual_level = 0.0;
        self.visualizer.reset();
        self.player_snapshot.track = Some(track.clone());
        reset_track_progress(
            &mut self.player_snapshot,
            &mut self.waveform_track_id,
            &mut self.waveform_peaks,
        );
        self.discord.clear();
        self.native.clear_media();

        let bot_check = reason.to_ascii_lowercase().contains("bot check");
        if bot_check {
            self.ytdlp_bot_check_seen = true;
        }
        match decide_drm_skip(
            self.consecutive_drm_skips,
            self.queue_tracks.len(),
            self.queue_current_index,
            self.player_snapshot.shuffle,
            self.player_snapshot.repeat,
        ) {
            DrmSkipDecision::SkipNext { new_streak } => {
                let next_idx = self.queue_current_index.map(|i| i + 1);
                tracing::info!(
                    from_id = track.id,
                    ?category,
                    streak = new_streak,
                    next_index = ?next_idx,
                    "auto-skipping unavailable track"
                );
                self.consecutive_drm_skips = new_streak;
                self.player_snapshot.state = PlayerState::Buffering;
                let notice = if new_streak == 1 {
                    match category {
                        StreamUnavailableReason::RegionBlocked => {
                            format!("Unavailable in your region — skipped {}", track.title)
                        }
                        StreamUnavailableReason::GoPlusPreviewOnly => {
                            format!("Go+ track — skipped {}", track.title)
                        }
                        StreamUnavailableReason::WidevineDrm if bot_check => {
                            format!(
                                "Widevine DRM — skipped {} (yt-dlp blocked by YouTube bot check)",
                                track.title
                            )
                        }
                        StreamUnavailableReason::WidevineDrm => {
                            format!("Widevine DRM — skipped {}", track.title)
                        }
                        StreamUnavailableReason::Unavailable => {
                            format!("Unavailable — skipped {}", track.title)
                        }
                    }
                } else {
                    match category {
                        StreamUnavailableReason::RegionBlocked => {
                            format!("Skipped {new_streak} tracks unavailable in your region")
                        }
                        StreamUnavailableReason::GoPlusPreviewOnly => {
                            format!("Skipped {new_streak} Go+ tracks")
                        }
                        StreamUnavailableReason::WidevineDrm if bot_check => {
                            format!(
                                "Skipped {new_streak} Widevine DRM tracks (yt-dlp blocked by YouTube bot check)"
                            )
                        }
                        StreamUnavailableReason::WidevineDrm => {
                            format!("Skipped {new_streak} Widevine DRM tracks")
                        }
                        StreamUnavailableReason::Unavailable => {
                            format!("Skipped {new_streak} unavailable tracks")
                        }
                    }
                };
                Task::batch([
                    self.show_toast_ttl(
                        notice,
                        None,
                        true,
                        false,
                        Duration::from_millis(DRM_SKIP_TOAST_MS),
                    ),
                    self.send_audio(PlayerCommand::Next),
                ])
            }
            DrmSkipDecision::StopBlocked => {
                self.player_snapshot.state = PlayerState::DrmBlocked;
                self.motion.set_playing(false, false, Instant::now());
                let notice = match category {
                    StreamUnavailableReason::RegionBlocked => {
                        if self.proxy_enabled {
                            "Not available in your region — try another proxy region"
                        } else {
                            "Not available in your region — enable proxy in Settings"
                        }
                    }
                    StreamUnavailableReason::GoPlusPreviewOnly => "Requires SoundCloud Go+",
                    StreamUnavailableReason::WidevineDrm => {
                        if bot_check {
                            "Protected by Widevine DRM (yt-dlp blocked by YouTube bot check)"
                        } else {
                            "Protected by Widevine DRM (not supported in native client)"
                        }
                    }
                    StreamUnavailableReason::Unavailable => "Track stream unavailable",
                };
                self.show_toast_ttl(
                    notice.to_string(),
                    None,
                    true,
                    false,
                    Duration::from_secs(4),
                )
            }
        }
    }

    fn handle_audio_event(&mut self, ev: PlayerEvent) -> Task<Message> {
        let auth_id = self.auth_track_id();
        match ev {
            PlayerEvent::Buffering { track } => {
                if is_stale_track_event(track.id, self.pending_play_track_id, auth_id) {
                    tracing::info!(
                        track_id = track.id,
                        pending = ?self.pending_play_track_id,
                        auth = ?auth_id,
                        "ignoring stale PlayerEvent::Buffering"
                    );
                    return Task::none();
                }
                if self.pending_play_track_id == Some(track.id) {
                    self.pending_play_track_id = None;
                }
                self.player_snapshot.state = PlayerState::Buffering;
                let changed = self.player_snapshot.track.as_ref().map(|t| t.id) != Some(track.id);
                let seeded_dur = track.duration.unwrap_or(Duration::ZERO);
                self.player_snapshot.track = Some(track.clone());
                if changed {
                    self.audio_level = 0.0;
                    self.visual_level = 0.0;
                    self.visualizer.reset();
                    self.player_snapshot.position = Duration::ZERO;
                    self.player_snapshot.duration = seeded_dur;
                    // Only bump waveform_play_seq / re-fetch if PlayTracks didn't already initiate
                    // the fetch for this exact track ID.
                    if self.waveform_track_id != Some(track.id) {
                        self.waveform_play_seq = self.waveform_play_seq.wrapping_add(1);
                        reset_track_progress(
                            &mut self.player_snapshot,
                            &mut self.waveform_track_id,
                            &mut self.waveform_peaks,
                        );
                        self.player_snapshot.duration = seeded_dur;
                        return self.prepare_active_track_visuals(&UiTrack::from_track_info(&track));
                    }
                } else if self.player_snapshot.duration.is_zero() && !seeded_dur.is_zero() {
                    self.player_snapshot.duration = seeded_dur;
                }
                Task::none()
            }
            PlayerEvent::Playing {
                track,
                position,
                duration,
                is_alt_source,
                alt_label,
            } => {
                if is_stale_track_event(track.id, self.pending_play_track_id, auth_id) {
                    tracing::info!(
                        track_id = track.id,
                        pending = ?self.pending_play_track_id,
                        auth = ?auth_id,
                        "ignoring stale PlayerEvent::Playing"
                    );
                    return Task::none();
                }
                if self.pending_play_track_id == Some(track.id) {
                    self.pending_play_track_id = None;
                }
                tracing::info!(
                    track_id = track.id,
                    pos_ms = position.as_millis() as u64,
                    dur_ms = duration.as_millis() as u64,
                    is_alt_source,
                    "ui received PlayerEvent::Playing"
                );
                self.consecutive_drm_skips = 0;
                self.player_snapshot.state = PlayerState::Playing;
                self.player_snapshot.is_alt_source = is_alt_source;
                self.player_snapshot.alt_label = alt_label;
                self.motion.set_playing(true, false, Instant::now());
                self.player_snapshot.track = Some(track.clone());
                self.player_snapshot.position = position;
                self.player_snapshot.duration = duration;
                queue_drawer::record_play_history(
                    &mut self.play_history,
                    UiTrack::from_track_info(&track),
                );
                self.push_discord_update(&track, true, position, duration);
                self.native.update_media(SmtcUpdate {
                    track_id: track.id,
                    title: &track.title,
                    artist: &track.artist,
                    cover_url: track.artwork_url.as_deref(),
                    duration,
                    position,
                    state: SmtcState::Playing,
                });
                let mut tasks = Vec::new();
                if self.waveform_track_id != Some(track.id) {
                    tasks.push(self.prepare_active_track_visuals(&UiTrack::from_track_info(&track)));
                }
                if let Some((target_id, seek_pos)) = self.pending_seek_after_play.take()
                    && target_id == track.id
                {
                    tasks.push(self.update(Message::SeekRequested(seek_pos)));
                }
                Task::batch(tasks)
            }
            PlayerEvent::Paused {
                track,
                position,
                duration,
            } => {
                if is_stale_track_event(track.id, self.pending_play_track_id, auth_id) {
                    return Task::none();
                }
                self.player_snapshot.state = PlayerState::Paused;
                self.motion.set_playing(false, false, Instant::now());
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.player_snapshot.track = Some(track.clone());
                self.player_snapshot.position = position;
                self.player_snapshot.duration = duration;
                queue_drawer::record_play_history(
                    &mut self.play_history,
                    UiTrack::from_track_info(&track),
                );
                self.discord.clear();
                self.native.update_media(SmtcUpdate {
                    track_id: track.id,
                    title: &track.title,
                    artist: &track.artist,
                    cover_url: track.artwork_url.as_deref(),
                    duration,
                    position,
                    state: SmtcState::Paused,
                });
                Task::none()
            }
            PlayerEvent::Stopped => {
                if self.pending_play_track_id.is_some() {
                    return Task::none();
                }
                self.player_snapshot.state = PlayerState::Stopped;
                self.player_snapshot.is_alt_source = false;
                self.player_snapshot.alt_label = None;
                self.motion.set_playing(false, false, Instant::now());
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.player_snapshot.position = Duration::ZERO;
                self.discord.clear();
                self.native.clear_media();
                Task::none()
            }
            PlayerEvent::Ended { .. } => {
                self.player_snapshot.is_alt_source = false;
                self.player_snapshot.alt_label = None;
                self.motion.set_playing(false, false, Instant::now());
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.discord.clear();
                self.native.clear_media();
                Task::none()
            }
            PlayerEvent::PositionTick {
                position,
                duration,
                audio_level,
            } => {
                if self.player_snapshot.state != PlayerState::Playing {
                    // Recover cleanly if a broadcast Lagged event dropped PlayerEvent::Playing.
                    if let Some(ref engine) = self.audio {
                        let auth = engine.snapshot();
                        if auth.state == PlayerState::Playing {
                            let resync_task = self.resync_from_engine();
                            self.player_snapshot.position = position;
                            self.audio_level = if audio_level.is_finite() {
                                audio_level.clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            if !duration.is_zero() {
                                self.player_snapshot.duration = duration;
                            }
                            return resync_task;
                        }
                    }
                    return Task::none();
                }
                self.player_snapshot.position = position;
                self.audio_level = if audio_level.is_finite() {
                    audio_level.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if !duration.is_zero() {
                    self.player_snapshot.duration = duration;
                }
                if let Some(ref track) = self.player_snapshot.track {
                    self.push_discord_update(track, true, position, self.player_snapshot.duration);
                    self.native.update_media(SmtcUpdate {
                        track_id: track.id,
                        title: &track.title,
                        artist: &track.artist,
                        cover_url: track.artwork_url.as_deref(),
                        duration: self.player_snapshot.duration,
                        position,
                        state: SmtcState::Playing,
                    });
                }
                Task::none()
            }
            PlayerEvent::DrmBlocked {
                track,
                permalink_url: _,
                category,
                reason,
            } => {
                if is_stale_track_event(track.id, self.pending_play_track_id, auth_id) {
                    tracing::info!(
                        track_id = track.id,
                        pending = ?self.pending_play_track_id,
                        auth = ?auth_id,
                        ?category,
                        "ignoring stale PlayerEvent::DrmBlocked"
                    );
                    return Task::none();
                }
                if self.pending_play_track_id == Some(track.id) {
                    self.pending_play_track_id = None;
                }
                self.handle_drm_blocked(track, category, reason)
            }
            PlayerEvent::Error { track, message } => {
                if let Some(ref tr) = track
                    && is_stale_track_event(tr.id, self.pending_play_track_id, auth_id)
                {
                    tracing::info!(
                        track_id = tr.id,
                        pending = ?self.pending_play_track_id,
                        auth = ?auth_id,
                        "ignoring stale PlayerEvent::Error"
                    );
                    return Task::none();
                }
                if let Some(ref tr) = track
                    && self.pending_play_track_id == Some(tr.id)
                {
                    self.pending_play_track_id = None;
                }
                tracing::warn!(
                    track_id = track.as_ref().map(|t| t.id),
                    error = %redact_credentials_in_text(&message),
                    "ui received PlayerEvent::Error"
                );
                self.player_snapshot.state = PlayerState::Error;
                self.player_snapshot.is_alt_source = false;
                self.player_snapshot.alt_label = None;
                self.motion.set_playing(false, false, Instant::now());
                self.audio_level = 0.0;
                self.visual_level = 0.0;
                self.visualizer.reset();
                self.discord.clear();
                self.native.clear_media();
                self.show_toast(redact_credentials_in_text(&message), None, false, true)
            }
            PlayerEvent::QueueChanged {
                tracks,
                current_index,
                shuffle,
                repeat,
            } => {
                self.queue_tracks = tracks.iter().map(UiTrack::from_track_info).collect();
                self.queue_current_index = current_index;
                self.player_snapshot.shuffle = shuffle;
                self.player_snapshot.repeat = repeat;
                let now = Instant::now();
                self.motion.set_shuffle(shuffle, now);
                self.motion.set_repeat(repeat != RepeatMode::Off, now);
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let pal = self.active_palette();
        let artwork = self.artwork.view(&self.motion);
        let bar = titlebar::view(
            &self.search_query,
            !self.history_back.is_empty(),
            !self.history_forward.is_empty(),
            self.proxy_enabled,
            &self.proxy_url,
            self.discord_enabled,
            &self.discord.status(),
            self.available_update.as_ref(),
            self.user.as_ref(),
            artwork,
            pal,
        );

        let nav = sidebar::view(
            &self.route,
            self.user.is_some(),
            self.likes.len(),
            &self.playlists,
            &self.motion,
            pal,
        );
        let active_id = self.player_snapshot.track.as_ref().map(|t| t.id);
        let is_playing = self.player_snapshot.state == PlayerState::Playing;
        let active_is_alt = self.player_snapshot.is_alt_source;

        let active_author_id = self.lookup_active_author_id(active_id);
        let stage_width =
            (self.window_width - 216.0 - 296.0 * self.motion.queue_slide.value()).max(320.0);

        let waveform_energy = if self.player_snapshot.state == PlayerState::Playing && !self.window_hidden {
            (self.visual_level * 0.65 + self.motion.playhead_spring.value().clamp(0.0, 1.0) * 0.35)
                .clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Recreate only the lightweight placeholder while the first result fades in.
        // Keeping it above the content avoids flashing an empty stage over wallpaper.
        let stage_view = |placeholder: bool, pal: AppPalette| match &self.route {
            NavRoute::Home => home::view(
                if placeholder { &[] } else { &self.shelves },
                placeholder || self.discover_loading,
                self.discover_error.as_deref(),
                artwork,
                active_id,
                is_playing,
                &self.motion,
                pal,
            ),
            NavRoute::Feed => library::view_feed(
                self.user.is_some(),
                if placeholder { &[] } else { &self.feed_tracks },
                self.feed_next_href.is_some(),
                placeholder || self.feed_loading,
                self.feed_loading_more,
                self.feed_error.as_deref(),
                artwork,
                &self.liked_ids,
                &self.unavailable_tracks,
                active_id,
                is_playing,
                active_is_alt,
                &self.motion,
                pal,
            ),
            NavRoute::Library | NavRoute::Likes | NavRoute::Playlists => library::view_library(
                self.user.is_some(),
                self.library_tab,
                if placeholder { &[] } else { &self.likes },
                if placeholder { &[] } else { &self.playlists },
                placeholder || self.library_loading,
                self.library_error.as_deref(),
                artwork,
                &self.liked_ids,
                &self.unavailable_tracks,
                active_id,
                is_playing,
                active_is_alt,
                stage_width,
                &self.motion,
                pal,
            ),
            NavRoute::Search => search::view(
                &self.search_query,
                self.search_tab,
                &self.search_results,
                self.search_loading,
                self.search_error.as_deref(),
                artwork,
                &self.liked_ids,
                &self.unavailable_tracks,
                active_id,
                is_playing,
                active_is_alt,
                stage_width,
                &self.motion,
                pal,
            ),
            NavRoute::PlaylistDetail(_) => library::view_playlist_detail(
                if placeholder {
                    None
                } else {
                    self.active_playlist.as_ref()
                },
                self.user.as_ref().map(|user| user.id),
                self.pending_edit.is_some(),
                if placeholder {
                    &[]
                } else {
                    &self.active_playlist_tracks
                },
                placeholder || self.playlist_loading,
                self.playlist_error.as_deref(),
                artwork,
                (&self.glow_handle, self.previous_glow.as_ref()),
                &self.liked_ids,
                &self.unavailable_tracks,
                active_id,
                is_playing,
                active_is_alt,
                &self.motion,
                pal,
            ),
            NavRoute::TrackDetail(tid) => {
                let wf_slice = if self.waveform_track_id == Some(*tid) {
                    self.waveform_peaks.as_slice()
                } else if self.track_detail_waveform.0 == Some(*tid) {
                    self.track_detail_waveform.1.as_slice()
                } else {
                    &[]
                };
                track_detail::view(
                    self.active_track_detail.as_ref(),
                    wf_slice,
                    waveform_energy,
                    self.track_detail_loading,
                    self.track_detail_error.as_deref(),
                    self.liked_ids.contains(tid),
                    self.unavailable_tracks.get(tid).copied(),
                    active_id == Some(*tid),
                    is_playing,
                    self.player_snapshot.position,
                    &self.comment_draft,
                    self.comment_attach_time,
                    self.comment_posting,
                    self.comment_error.as_deref(),
                    self.user.is_some(),
                    artwork,
                    (&self.glow_handle, self.previous_glow.as_ref()),
                    &self.motion,
                    pal,
                )
            }
            NavRoute::Profile(uid) => profile::view(
                self.active_profile.as_ref(),
                self.profile_tab,
                self.user.as_ref().is_some_and(|u| u.id == *uid),
                self.profile_loading,
                self.profile_error.as_deref(),
                self.follow_busy,
                artwork,
                (&self.glow_handle, self.previous_glow.as_ref()),
                &self.liked_ids,
                &self.unavailable_tracks,
                active_id,
                is_playing,
                active_is_alt,
                stage_width,
                &self.motion,
                pal,
            ),
        };

        let reveal = self.motion.content.value();
        let mut main_content = iced::widget::Stack::new().push(stage_view(false, pal.faded(reveal)));
        if self.motion.content.is_active() {
            let placeholder = stage_view(true, pal.faded(1.0 - reveal));
            main_content = main_content.push(canvas_widgets::passive_when(placeholder, true));
        }

        let route_p = self.motion.route_enter.value().clamp(0.0, 1.0);
        // Preserve the same widget tree when motion ends so scroll positions survive.
        let stage_inner: Element<'_, Message> = {
            let offset_top = 8.0 * (1.0 - route_p);
            let scrim_a = 0.56 * (1.0 - route_p);
            let shifted = iced::widget::container(main_content)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(iced::Padding {
                    top: offset_top,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                });
            let scrim = iced::widget::container(iced::widget::space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| iced::widget::container::Style {
                    background: Some(
                        iced::Color::from_rgba(pal.canvas.r, pal.canvas.g, pal.canvas.b, scrim_a)
                            .into(),
                    ),
                    ..Default::default()
                });
            iced::widget::stack![shifted, scrim].into()
        };

        // Container::clip restricts the viewport only. A second stack layer
        // also applies a renderer scissor to nested horizontal artwork strips.
        let stage_inner = iced::widget::stack![
            iced::widget::Space::new()
                .width(Length::Fill)
                .height(Length::Fill),
            stage_inner,
        ]
        .clip(true);
        let stage = if pal.has_backdrop {
            iced::widget::container(stage_inner)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
        } else {
            iced::widget::container(stage_inner)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(move |_| theme::canvas_bg(pal))
        };

        let is_liked = active_id.is_some_and(|id| self.liked_ids.contains(&id));

        if self.mini_player_mode {
            let mut mini_layers = vec![self.backdrop(pal, 0.68)];
            mini_layers.push(mini_player::view(
                &self.player_snapshot,
                &self.waveform_peaks,
                waveform_energy,
                self.effective_visualizer_mode(),
                &self.visualizer,
                artwork,
                is_liked,
                &self.motion,
                pal,
            ));
            let mini_reveal = self.motion.mini_reveal.value().clamp(0.0, 1.0);
            if mini_reveal < 0.999 {
                let fade_a = (1.0 - mini_reveal) * 0.65;
                mini_layers.push(
                    iced::widget::container(iced::widget::space::horizontal())
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(move |_| iced::widget::container::Style {
                            background: Some(
                                iced::Color::from_rgba(
                                    pal.canvas.r,
                                    pal.canvas.g,
                                    pal.canvas.b,
                                    fade_a,
                                )
                                .into(),
                            ),
                            ..Default::default()
                        })
                        .into(),
                );
            }
            return iced::widget::Stack::with_children(mini_layers)
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        let mut middle = iced::widget::row![nav, stage].height(Length::Fill);
        let q_frac = self.motion.queue_slide.value().clamp(0.0, 1.0);
        if !self.motion.queue_slide.closed() {
            let clipped_w = (296.0 * q_frac).round().max(1.0);
            let drawer = canvas_widgets::clipped_slide(
                queue_drawer::view(
                    self.queue_tab,
                    &self.queue_tracks,
                    self.queue_current_index,
                    &self.play_history,
                    self.saving_queue_playlist,
                    artwork,
                    pal.faded(self.motion.queue_alpha.value()),
                ),
                296.0,
                clipped_w,
            );
            middle = middle.push(canvas_widgets::passive_when(drawer, !self.queue_open));
        }

        let is_drm = self.player_snapshot.state == PlayerState::DrmBlocked
            || active_id.is_some_and(|id| self.unavailable_tracks.contains_key(&id));
        let dock = player_dock::view(
            &self.player_snapshot,
            &self.waveform_peaks,
            waveform_energy,
            self.effective_visualizer_mode(),
            &self.visualizer,
            artwork,
            is_liked,
            is_drm,
            self.queue_open,
            self.eq_enabled,
            self.eq_popover_open,
            active_author_id,
            self.volume,
            self.muted,
            &self.motion,
            pal,
        );

        let shell = if pal.has_backdrop {
            iced::widget::container(
                iced::widget::column![bar, middle, dock]
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
        } else {
            iced::widget::container(
                iced::widget::column![bar, middle, dock]
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| theme::canvas_bg(pal))
        };

        let mut layers = vec![self.backdrop(pal, 0.0), shell.into()];

        if (self.account_menu_open || !self.motion.account_menu.opacity.closed())
            && let Some(ref user) = self.user
        {
            layers.push(modals::view_account_menu(
                user,
                self.motion.account_menu,
                self.account_menu_open,
                pal,
            ));
        } else {
            layers.push(iced::widget::Space::new().into());
        }

        if !self.mini_player_mode && (self.eq_popover_open || !self.motion.eq_popover.opacity.closed()) {
            layers.push(modals::view_eq_popover(
                modals::EqPopoverView {
                    enabled: self.eq_enabled,
                    enabled_thumb: self.motion.eq_toggle_pos.value(),
                    preset: self.eq_preset,
                    bands_db: self.eq_bands_db,
                    volume_normalization: self.volume_normalization,
                    norm_thumb: self.motion.norm_toggle_pos.value(),
                    motion: self.motion.eq_popover,
                    interactive: self.eq_popover_open,
                },
                pal,
            ));
        } else {
            layers.push(iced::widget::Space::new().into());
        }

        let display_modal = self.modal.as_ref().or(self.exiting_modal.as_ref());
        if let Some(modal) = display_modal {
            let target_track_id = match modal {
                ActiveModal::AddToPlaylist(id) => *id,
                _ => 0,
            };
            layers.push(modals::view_modal(
                modal,
                modals::SignInModalView {
                    user: self.user.as_ref(),
                    token_input: &self.token_input,
                    token_revealed: self.token_revealed,
                    busy: self.auth_busy,
                    error: self.auth_error.as_deref(),
                },
                modals::SettingsModalView {
                    motion: &self.motion,
                    search_query: &self.settings_search,
                    theme: self.draft_theme,
                    accent_preset: self.draft_accent_preset,
                    custom_bg_path: self.draft_custom_bg_path.as_deref(),
                    bg_loading: self.bg_loading,
                    bg_status_note: self.bg_status_note.as_deref(),
                    bg_dim: self.draft_bg_dim,
                    bg_blur: self.draft_bg_blur,
                    panel_opacity: self.draft_panel_opacity,
                    bg_auto_accent: self.draft_bg_auto_accent,
                    ambient_glow_intensity: self.draft_ambient_glow_intensity,
                    fps: self.draft_fps,
                    backend: self.draft_backend,
                    active: self.active_render_backend,
                    backend_source: self.backend_source,
                    snow_mode: self.draft_snow_mode,
                    visualizer_mode: self.draft_visualizer_mode,
                    eq_enabled: self.eq_enabled,
                    eq_preset: self.eq_preset,
                    volume_normalization: self.volume_normalization,
                    global_hotkeys_enabled: self.draft_global_hotkeys,
                    cache_usage: self.cache_usage,
                    cache_clearing: self.cache_clearing,
                    proxy_enabled: self.draft_proxy_enabled,
                    proxy_url: &self.draft_proxy_url,
                    proxy_revealed: self.draft_proxy_revealed,
                    discord_enabled: self.draft_discord_enabled,
                    minimize_to_tray: self.draft_minimize_to_tray,
                    ytdlp_fallback_enabled: self.draft_ytdlp_fallback,
                    ytdlp_status: &self.ytdlp_status,
                    ytdlp_downloading: self.ytdlp_downloading,
                    ytdlp_error: self.ytdlp_error.as_deref(),
                    ytdlp_bot_check_seen: self.ytdlp_bot_check_seen,
                    audio_device: self.draft_audio_device.as_deref(),
                    audio_devices: &self.audio_devices,
                    proxy_testing: self.proxy_testing,
                    proxy_test_result: self.proxy_test_result.as_ref(),
                    advanced_open: self.draft_advanced_open,
                    datadome_input: &self.draft_datadome_input,
                    datadome_is_set: self
                        .settings
                        .read()
                        .ok()
                        .is_some_and(|s| s.datadome_cookie.as_deref().is_some_and(|d| !d.is_empty())),
                    user: self.user.as_ref(),
                    saving: self.settings_saving,
                    max_width: (self.window_width - 48.0).clamp(460.0, 620.0),
                    theme_seg_pos: self.motion.theme_seg_pos.value(),
                    proxy_seg_pos: self.motion.proxy_seg_pos.value(),
                    update_checking: self.update_checking,
                    update_installing: self.update_installing,
                    update_status_msg: self.update_status_msg.as_deref(),
                    available_update: self.available_update.as_ref(),
                    update_error: self.update_error.as_deref(),
                    error: self.settings_error.as_deref(),
                },
                modals::AddToPlaylistModalView {
                    motion: &self.motion,
                    track_id: target_track_id,
                    playlists: &self.playlists,
                    user_id: self.user.as_ref().map(|user| user.id),
                    pending: self
                        .pending_edit
                        .as_ref()
                        .map(|edit| (edit.playlist_id, edit.remove)),
                    failed: &self.membership_failed,
                    filter: &self.add_playlist_filter,
                    creating: self.new_playlist_open,
                    new_title: &self.new_playlist_title,
                    new_public: self.new_playlist_public,
                    busy: self.add_playlist_busy,
                    error: self.add_playlist_error.as_deref(),
                },
                modals::EditProfileModalView {
                    username: &self.draft_profile_username,
                    city: &self.draft_profile_city,
                    country: &self.draft_profile_country,
                    description: &self.draft_profile_bio,
                    current_avatar_url: self
                        .active_profile
                        .as_ref()
                        .and_then(|p| p.avatar_url.as_deref()),
                    current_banner_url: self
                        .active_profile
                        .as_ref()
                        .and_then(|p| p.banner_url.as_deref()),
                    avatar_preview: self.draft_profile_avatar.as_ref().map(|p| &p.preview),
                    banner_preview: self.draft_profile_banner.as_ref().map(|p| &p.preview),
                    saving: self.edit_profile_saving,
                    error: self.edit_profile_error.as_deref(),
                },
                artwork,
                self.motion.modal_enter,
                self.modal.is_some(),
                pal,
            ));
        }

        let mini_reveal = self.motion.mini_reveal.value().clamp(0.0, 1.0);
        if mini_reveal < 0.999 {
            let fade_a = (1.0 - mini_reveal) * 0.55;
            layers.push(
                iced::widget::container(iced::widget::space::horizontal())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| iced::widget::container::Style {
                        background: Some(
                            iced::Color::from_rgba(
                                pal.canvas.r,
                                pal.canvas.g,
                                pal.canvas.b,
                                fade_a,
                            )
                            .into(),
                        ),
                        ..Default::default()
                    })
                    .into(),
            );
        }

        if self.snow_enabled_and_visible() {
            layers.push(effects::snow_overlay(&self.snow));
        }

        if let Some(ref toast) = self.toast {
            let toast_p = self.motion.toast_enter.value().clamp(0.0, 1.0);
            let toast_overlay = iced::widget::container(modals::view_toast(toast, toast_p, pal))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Bottom)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 16.0,
                    bottom: 82.0 + 14.0 * toast_p,
                    left: 16.0,
                });
            layers.push(canvas_widgets::passive_when(
                toast_overlay.into(),
                self.motion.toast_enter.target() == 0.0,
            ));
        }

        iced::widget::Stack::with_children(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    // Keep the shell at the same stack index across wallpaper/glow changes.
    // Moving it would discard scroll state and keyboard focus.
    fn backdrop(&self, pal: AppPalette, min_dim: f32) -> Element<'_, Message> {
        let mut layers: Vec<Element<'_, Message>> = Vec::with_capacity(6);
        if pal.has_backdrop {
            // Solid base layer behind wallpaper/scrim/glow so transparent areas stay theme-pure.
            layers.push(
                iced::widget::container(iced::widget::space::horizontal())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| theme::canvas_bg(pal))
                    .into(),
            );
            if let Some(frame) = self.bg_frames.get(self.bg_frame_idx) {
                layers.push(
                    Image::new(frame.handle.clone())
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .content_fit(ContentFit::Cover)
                        .filter_method(FilterMethod::Linear)
                        .into(),
                );
                let dim = self.effective_bg_dim().max(min_dim);
                if dim > 0.001 {
                    let base = pal.canvas;
                    layers.push(
                        iced::widget::container(iced::widget::space::horizontal())
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .style(move |_| iced::widget::container::Style {
                                background: Some(
                                    iced::Color::from_rgba(base.r, base.g, base.b, dim).into(),
                                ),
                                ..Default::default()
                            })
                            .into(),
                    );
                }
            }
            if let Some(glow) = &self.previous_canvas_glow {
                layers.push(canvas_widgets::canvas_ambient_glow_layer(
                    glow,
                    1.0 - self.motion.canvas_glow.value(),
                ));
            }
            if let Some(glow) = &self.canvas_glow_handle {
                layers.push(canvas_widgets::canvas_ambient_glow_layer(
                    glow,
                    self.motion.canvas_glow.value(),
                ));
            }
        }
        iced::widget::Stack::with_children(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn snow_enabled_and_visible(&self) -> bool {
        self.rate() != AnimationFps::Off && self.modal.is_none()
            && self.exiting_modal.is_none()
            && !self.mini_player_mode
            && self.mini_bounds_anim.is_none()
            && !self.motion.mini_transition.is_active()
            && self.snow.is_active()
    }

    fn persist_dsp_settings(&self) -> Task<Message> {
        let eq_enabled = self.eq_enabled;
        let eq_preset = self.eq_preset;
        let eq_bands_db = self.eq_bands_db;
        let volume_normalization = self.volume_normalization;
        let next = if let Ok(mut guard) = self.settings.write() {
            guard.eq_enabled = eq_enabled;
            guard.eq_preset = eq_preset;
            guard.eq_bands_db = eq_bands_db;
            guard.volume_normalization = volume_normalization;
            guard.validate_and_sanitize();
            guard.clone()
        } else {
            return Task::none();
        };
        let Some(path) = self.settings_path.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let _ = AppSettings::save_to_path_async(path, next).await;
            },
            |()| Message::Noop,
        )
    }

    fn lookup_active_author_id(&self, active_id: Option<u64>) -> Option<u64> {
        let tid = active_id?;
        if let Some(ref d) = self.active_track_detail
            && d.track.id == tid
        {
            return d.track.author_id;
        }
        self.queue_tracks
            .iter()
            .find(|t| t.id == tid)
            .and_then(|t| t.author_id)
            .or_else(|| self.likes.iter().find(|t| t.id == tid).and_then(|t| t.author_id))
            .or_else(|| {
                self.feed_tracks
                    .iter()
                    .find(|t| t.id == tid)
                    .and_then(|t| t.author_id)
            })
    }

    fn current_token(&self) -> Option<String> {
        self.settings.read().ok().and_then(|s| s.oauth_token.clone())
    }

    fn send_audio(&self, cmd: PlayerCommand) -> Task<Message> {
        let Some(ref engine) = self.audio else {
            return Task::none();
        };
        let eng = engine.clone();
        Task::perform(
            async move {
                let _ = eng.send(cmd).await;
            },
            |()| Message::Noop,
        )
    }

    fn push_discord_update(
        &self,
        track: &TrackInfo,
        is_playing: bool,
        position: Duration,
        duration: Duration,
    ) {
        if !self.discord_enabled {
            return;
        }
        self.discord.update(TrackPayload {
            title: track.title.clone(),
            artist: track.artist.clone(),
            cover_url: track.artwork_url.clone(),
            track_url: track.permalink_url.clone(),
            is_playing,
            elapsed_sec: position.as_secs(),
            duration_sec: duration.as_secs(),
        });
    }

    fn effective_theme_mode(&self) -> ThemeMode {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_theme
        } else {
            self.theme_mode
        }
    }

    fn effective_accent_preset(&self) -> AccentPreset {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_accent_preset
        } else {
            self.accent_preset
        }
    }

    fn effective_bg_dim(&self) -> f32 {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_bg_dim
        } else {
            self.bg_dim
        }
    }

    fn effective_panel_opacity(&self) -> f32 {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_panel_opacity
        } else {
            self.panel_opacity
        }
    }

    fn effective_bg_auto_accent(&self) -> bool {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_bg_auto_accent
        } else {
            self.bg_auto_accent
        }
    }

    fn effective_ambient_glow_intensity(&self) -> f32 {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_ambient_glow_intensity
        } else {
            self.ambient_glow_intensity
        }
    }

    fn effective_visualizer_mode(&self) -> VisualizerMode {
        if matches!(self.modal, Some(ActiveModal::Settings)) {
            self.draft_visualizer_mode
        } else {
            self.visualizer_mode
        }
    }

    fn target_accent_gradient(&self) -> AccentGradient {
        if self.effective_bg_auto_accent()
            && !self.bg_frames.is_empty()
            && let Some((s, e)) = self.bg_accent_gradient
        {
            return AccentGradient::from_rgb_pair(s, e);
        }
        match self.effective_accent_preset() {
            AccentPreset::AdaptiveCoverGlow => self
                .cover_gradient
                .map(|(s, e)| AccentGradient::from_rgb_pair(s, e))
                .unwrap_or(AccentGradient::CORAL_RED),
            preset => AccentGradient::from_preset(preset),
        }
    }

    fn active_palette(&self) -> AppPalette {
        let (s, e) = self.motion.current_accent_rgb();
        let has_custom_bg = !self.bg_frames.is_empty();
        let has_backdrop =
            has_custom_bg || self.canvas_glow_handle.is_some() || self.previous_canvas_glow.is_some();
        let palette = |mode| {
            AppPalette::for_mode_and_options(
                mode,
                AccentGradient::from_rgb_pair(s, e),
                self.effective_panel_opacity(),
                has_custom_bg,
                has_backdrop,
            )
        };
        let mix = self.motion.dark_mix.value();
        if mix <= 0.0 {
            return palette(ThemeMode::DarkGray);
        }
        if mix >= 1.0 {
            return palette(ThemeMode::Amoled);
        }
        palette(ThemeMode::DarkGray).interpolate(palette(ThemeMode::Amoled), mix)
    }

    fn sync_accent_and_icons(&mut self, animate: bool) {
        let target = self.target_accent_gradient();
        let (s, e) = target.to_rgb_pair();
        if animate {
            self.motion.set_accent_target(s, e, Instant::now());
        } else {
            self.motion.snap_accent(s, e);
        }
        if self.effective_accent_preset() != AccentPreset::AdaptiveCoverGlow
            && self.player_snapshot.track.is_none()
        {
            self.set_ambient_color(target.ambient_rgb());
        }
        self.rebuild_canvas_glow_texture();
        let (su8, eu8) = target.to_rgb_u8();
        self.native.update_app_icon(su8, eu8);
    }

    fn rebuild_canvas_glow_texture(&mut self) {
        let intensity = self.effective_ambient_glow_intensity();
        if intensity <= 0.001 && self.canvas_glow_handle.is_none() {
            return;
        }
        self.previous_canvas_glow = self.canvas_glow_handle.take();
        self.motion.canvas_glow.restart_eased(
            0.0,
            1.0,
            ACCENT_TRANSITION_DURATION,
            Easing::InOutSine,
            Instant::now(),
        );
        if intensity <= 0.001 {
            self.canvas_glow_handle = None;
        } else {
            let (s, e) = self.target_accent_gradient().to_rgb_pair();
            self.canvas_glow_handle = Some(canvas_widgets::build_canvas_ambient_glow_texture(
                s, e, intensity,
            ));
        }
    }

    fn spawn_load_background(&mut self, path: Option<String>, blur_px: u8) -> Task<Message> {
        self.bg_load_seq = self.bg_load_seq.wrapping_add(1);
        let seq = self.bg_load_seq;
        let Some(p) = path else {
            self.bg_frames.clear();
            self.bg_frame_idx = 0;
            self.bg_accent_gradient = None;
            self.bg_loading = false;
            self.bg_status_note = None;
            self.bg_loaded_blur = 0;
            self.sync_accent_and_icons(true);
            return Task::none();
        };
        self.bg_loading = true;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    background::load_background_from_path(std::path::Path::new(&p), blur_px)
                })
                .await
                .unwrap_or_else(|e| Err(format!("Background decode task failed: {e}")))
            },
            move |result| Message::CustomBackgroundLoaded {
                seq,
                blur_px,
                result,
            },
        )
    }

    fn advance_bg_frame_if_due(&mut self, now: Instant) {
        if self.bg_frames.len() <= 1 || now < self.bg_next_frame_at {
            return;
        }
        self.bg_frame_idx = (self.bg_frame_idx + 1) % self.bg_frames.len();
        let delay = self
            .bg_frames
            .get(self.bg_frame_idx)
            .map(|f| f.delay)
            .unwrap_or(Duration::from_millis(100));
        self.bg_next_frame_at = now + delay;
    }

    fn set_ambient_color(&mut self, rgb: [f32; 3]) {
        let delta = (self.ambient_color[0] - rgb[0]).abs()
            + (self.ambient_color[1] - rgb[1]).abs()
            + (self.ambient_color[2] - rgb[2]).abs();
        if delta > 0.01 {
            self.ambient_color = rgb;
            self.rebuild_glow_texture();
        }
    }

    fn rebuild_glow_texture(&mut self) {
        let peak = AppPalette::for_mode(self.effective_theme_mode()).glow_alpha;
        self.previous_glow = Some(self.glow_handle.clone());
        self.motion.hero_glow.restart_eased(
            0.0,
            1.0,
            ACCENT_TRANSITION_DURATION,
            Easing::InOutSine,
            Instant::now(),
        );
        self.glow_handle = canvas_widgets::build_ambient_glow_texture(self.ambient_color, peak);
    }

    fn prepare_active_track_visuals(&mut self, track: &UiTrack) -> Task<Message> {
        let mut tasks = Vec::new();
        if let Some(ref art_url) = track.artwork_url {
            if let Some(accent) = self.artwork.peek_accent(art_url) {
                self.set_ambient_color(accent);
                if let Some(grad) = self.artwork.peek_gradient(art_url) {
                    self.cover_gradient = Some(grad);
                    if self.effective_accent_preset() == AccentPreset::AdaptiveCoverGlow {
                        self.sync_accent_and_icons(true);
                    }
                }
            } else {
                tasks.push(self.queue_artwork_fetches_dim(vec![art_url.clone()], DIM_HERO));
            }
        } else {
            self.cover_gradient = None;
            if self.effective_accent_preset() == AccentPreset::AdaptiveCoverGlow {
                self.sync_accent_and_icons(true);
            }
        }
        if self.waveform_track_id != Some(track.id) {
            self.waveform_play_seq = self.waveform_play_seq.wrapping_add(1);
            let play_seq = self.waveform_play_seq;
            self.waveform_track_id = Some(track.id);
            self.waveform_peaks.clear();
            if let Some(wf_url) = track.waveform_url.clone() {
                let cache = Arc::clone(&self.media_cache);
                let client = self.sc_client.clone();
                let tid = track.id;
                tasks.push(Task::perform(
                    async move {
                        match cache.get_or_fetch_waveform(&client, &wf_url).await {
                            Ok(peaks) => peaks,
                            Err(err) => {
                                tracing::warn!(
                                    track_id = tid,
                                    error = %redact_credentials_in_text(&err.to_string()),
                                    "waveform fetch failed"
                                );
                                Vec::new()
                            }
                        }
                    },
                    move |peaks| Message::WaveformLoaded {
                        play_seq,
                        track_id: tid,
                        peaks,
                    },
                ));
            }
        }
        Task::batch(tasks)
    }

    fn queue_artwork_fetches(&mut self, urls: Vec<String>) -> Task<Message> {
        self.queue_artwork_fetches_dim(urls, DIM_CARD)
    }

    fn queue_artwork_fetches_dim(&mut self, urls: Vec<String>, max_dim: u32) -> Task<Message> {
        let mut tasks = Vec::new();
        for url in urls.into_iter().take(MAX_ARTWORK_BATCH) {
            if !self.artwork.claim_fetch_dim(&url, max_dim) {
                continue;
            }
            let cache = Arc::clone(&self.media_cache);
            let client = self.sc_client.clone();
            let u_clone = url.clone();
            tasks.push(Task::perform(
                fetch_and_decode_artwork(cache, client, url, max_dim),
                move |artwork| Message::ArtworkLoaded {
                    url: u_clone,
                    artwork,
                },
            ));
        }
        Task::batch(tasks)
    }

    fn probe_ytdlp_task(&mut self) -> Task<Message> {
        if self.ytdlp_downloading {
            return Task::none();
        }
        self.ytdlp_probe_seq = self.ytdlp_probe_seq.wrapping_add(1);
        let seq = self.ytdlp_probe_seq;
        Task::perform(
            async {
                tokio::task::spawn_blocking(probe_ytdlp)
                    .await
                    .unwrap_or(YtdlpStatus {
                        available: false,
                        path: None,
                        version: None,
                        source: None,
                    })
            },
            move |status| Message::YtdlpProbed { seq, status },
        )
    }

    fn open_settings_modal(&mut self, open_advanced: bool) -> Task<Message> {
        self.account_menu_open = false;
        self.eq_popover_open = false;
        self.settings_search.clear();
        if let Ok(s) = self.settings.read() {
            self.draft_theme = s.theme;
            self.draft_accent_preset = s.accent_preset;
            self.draft_custom_bg_path = s.custom_bg_path.clone();
            self.draft_bg_dim = s.bg_dim;
            self.draft_bg_blur = s.bg_blur;
            self.draft_panel_opacity = s.panel_opacity;
            self.draft_bg_auto_accent = s.bg_auto_accent;
            self.draft_ambient_glow_intensity = s.ambient_glow_intensity;
            self.draft_fps = s.animation_fps;
            self.draft_backend = s.render_backend;
            self.draft_snow_mode = s.snow_mode;
            self.draft_visualizer_mode = s.visualizer_mode;
            self.draft_global_hotkeys = s.global_hotkeys_enabled;
            self.draft_proxy_enabled = s.proxy_enabled;
            self.draft_proxy_url = s.proxy_url.clone();
            self.draft_discord_enabled = s.discord_rpc_enabled;
            self.draft_minimize_to_tray = s.minimize_to_tray;
            self.draft_ytdlp_fallback = s.ytdlp_fallback_enabled;
            self.draft_audio_device = s.audio_device.clone();
        }
        self.draft_imported_bg_paths.clear();
        self.motion
            .theme_seg_pos
            .snap(if self.draft_theme == ThemeMode::Amoled {
                1.0
            } else {
                0.0
            });
        self.motion
            .proxy_seg_pos
            .snap(proxy_scheme_index(&self.draft_proxy_url));
        self.draft_proxy_revealed = false;
        self.draft_advanced_open = open_advanced;
        self.draft_datadome_input.clear();
        self.draft_datadome_dirty = false;
        self.audio_devices = list_output_devices();
        self.settings_error = None;
        self.proxy_test_result = None;
        self.cache_usage = None;
        self.modal = Some(ActiveModal::Settings);
        let cache = Arc::clone(&self.media_cache);
        Task::batch([
            self.probe_ytdlp_task(),
            Task::perform(
                async move { cache.calculate_usage().await },
                Message::CacheUsageLoaded,
            ),
        ])
    }

    fn show_datadome_toast(&mut self, message: &str) -> Task<Message> {
        self.show_toast_inner(
            message.to_string(),
            None,
            false,
            true,
            true,
            Duration::from_secs(TOAST_TTL_SECS.max(8)),
        )
    }

    fn show_toast(
        &mut self,
        message: String,
        action_url: Option<String>,
        is_drm: bool,
        is_error: bool,
    ) -> Task<Message> {
        self.show_toast_inner(
            message,
            action_url,
            is_drm,
            is_error,
            false,
            Duration::from_secs(TOAST_TTL_SECS),
        )
    }

    fn show_toast_ttl(
        &mut self,
        message: String,
        action_url: Option<String>,
        is_drm: bool,
        is_error: bool,
        ttl: Duration,
    ) -> Task<Message> {
        self.show_toast_inner(message, action_url, is_drm, is_error, false, ttl)
    }

    fn show_toast_inner(
        &mut self,
        message: String,
        action_url: Option<String>,
        is_drm: bool,
        is_error: bool,
        open_settings_advanced: bool,
        ttl: Duration,
    ) -> Task<Message> {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        self.toast = Some(ToastNotice {
            message,
            action_url,
            is_drm,
            is_error,
            open_settings_advanced,
        });
        self.motion.start_toast_enter(Instant::now());
        Task::perform(
            async move {
                tokio::time::sleep(ttl).await;
                seq
            },
            Message::ToastTimerFired,
        )
    }

    fn fetch_discover_task(&mut self) -> Task<Message> {
        self.discover_loading = true;
        self.discover_error = None;
        let client = self.sc_client.clone();
        let token = self.current_token();
        let auth_epoch = self.auth_epoch;
        Task::perform(
            async move {
                client
                    .get_discover(token.as_deref())
                    .await
                    .map(|json| parse_discover_shelves(&json))
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))
            },
            move |result| Message::DiscoverLoaded { auth_epoch, result },
        )
    }

    fn fetch_feed_page_task(&mut self, next_href: Option<String>, append: bool) -> Task<Message> {
        let Some(token) = self.current_token() else {
            return Task::none();
        };
        self.feed_seq = self.feed_seq.wrapping_add(1);
        let seq = self.feed_seq;
        if append {
            self.feed_loading_more = true;
        } else {
            self.feed_loading = true;
            self.feed_error = None;
        }
        let client = self.sc_client.clone();
        let auth_epoch = self.auth_epoch;
        Task::perform(
            async move {
                client
                    .get_stream_page(&token, next_href.as_deref())
                    .await
                    .map(|json| parse_stream_page(&json))
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))
            },
            move |result| Message::FeedPageLoaded {
                auth_epoch,
                seq,
                append,
                result,
            },
        )
    }

    fn load_playlist_memberships(&mut self) -> Task<Message> {
        if !matches!(self.modal, Some(ActiveModal::AddToPlaylist(_))) {
            return Task::none();
        }
        let Some(token) = self.current_token() else {
            return Task::none();
        };
        self.membership_seq = self.membership_seq.wrapping_add(1);
        let seq = self.membership_seq;
        self.membership_failed.clear();
        let user = self.user.as_ref().map(|u| u.id);
        let ids: Vec<_> = self
            .playlists
            .iter()
            .filter(|pl| !pl.track_ids_complete)
            .filter_map(|pl| pl.editable_id(user))
            .collect();
        let client = self.sc_client.clone();
        let requests = stream::iter(ids)
            .map(move |playlist_id| {
                let client = client.clone();
                let token = token.clone();
                async move {
                    let result = client
                        .playlist_track_ids(playlist_id, &token)
                        .await
                        .map_err(|e| redact_credentials_in_text(&e.to_string()));
                    Message::PlaylistMembershipLoaded {
                        seq,
                        playlist_id,
                        result,
                    }
                }
            })
            .buffer_unordered(3);
        let (task, handle) = Task::run(requests, std::convert::identity).abortable();
        self.membership_task = Some(handle.abort_on_drop());
        task
    }

    fn edit_playlist(&mut self, playlist_id: i64, track_id: u64, index: Option<usize>) -> Task<Message> {
        if self.pending_edit.is_some() || self.add_playlist_busy {
            return Task::none();
        }
        let (Some(user), Some(token), Ok(id)) =
            (&self.user, self.current_token(), i64::try_from(track_id))
        else {
            return Task::none();
        };
        let owns = |pl: &UiPlaylist| pl.editable_id(Some(user.id)) == Some(playlist_id);
        let (remove, removed_row) = if let Some(i) = index {
            let Some(pl) = self.active_playlist.as_mut().filter(|pl| owns(pl)) else {
                return Task::none();
            };
            if self.active_playlist_tracks.get(i).map(|t| t.id) != Some(track_id)
                || pl.track_ids.get(i) != Some(&track_id)
            {
                return Task::none();
            }
            self.motion.flash_count(Instant::now());
            pl.track_count = pl.track_count.saturating_sub(1);
            (
                true,
                Some((self.playlist_seq, i, self.active_playlist_tracks.remove(i))),
            )
        } else {
            if self.modal != Some(ActiveModal::AddToPlaylist(track_id)) {
                return Task::none();
            }
            let Some(pl) = self.playlists.iter().find(|p| owns(p) && p.track_ids_complete) else {
                return Task::none();
            };
            self.add_playlist_busy = true;
            self.add_playlist_error = None;
            (pl.track_ids.contains(&track_id), None)
        };
        self.pending_edit = Some(PendingPlaylistEdit {
            auth_epoch: self.auth_epoch,
            playlist_id,
            remove,
            removed_row,
        });
        let client = self.sc_client.clone();
        Task::perform(
            async move {
                let result = match index {
                    Some(i) => client.remove_playlist_row(playlist_id, id, i, &token).await,
                    None if remove => client.remove_track_from_playlist(playlist_id, id, &token).await,
                    None => client.add_track_to_playlist(playlist_id, id, &token).await,
                };
                result
                    .map(|_| ())
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))
            },
            Message::PlaylistEdited,
        )
    }

    fn finish_playlist_edit(&mut self, result: Result<(), String>) -> Task<Message> {
        let Some(edit) = self.pending_edit.take() else {
            return Task::none();
        };
        self.add_playlist_busy = false;
        if edit.auth_epoch != self.auth_epoch {
            return Task::none();
        }
        let same_detail = self
            .active_playlist
            .as_ref()
            .is_some_and(|p| p.numeric_id == Some(edit.playlist_id));
        if let Err(err) = result {
            if let Some((seq, i, track)) = edit.removed_row
                && seq == self.playlist_seq
                && same_detail
                && let Some(pl) = self.active_playlist.as_mut()
            {
                self.active_playlist_tracks.insert(i, track);
                pl.track_count += 1;
                self.motion.flash_count(Instant::now());
            }
            return self.playlist_edit_error(err);
        }

        // Reopening the picker before the library refresh must not offer a stale toggle.
        self.membership_task = None;
        if let Some(pl) = self
            .playlists
            .iter_mut()
            .find(|p| p.numeric_id == Some(edit.playlist_id))
        {
            pl.track_ids_complete = false;
        }
        let mut refresh = Task::none();
        if let Some((seq, i, _)) = edit.removed_row
            && seq == self.playlist_seq
            && same_detail
        {
            if let Some(pl) = self.active_playlist.as_mut()
                && i < pl.track_ids.len()
            {
                pl.track_ids.remove(i);
            }
        } else {
            if matches!(self.modal, Some(ActiveModal::AddToPlaylist(_))) {
                self.modal = None;
            }
            let id = edit.playlist_id.to_string();
            if self.route == NavRoute::PlaylistDetail(id.clone()) {
                refresh = self.fetch_playlist_task(id);
            } else if same_detail {
                self.active_playlist = None;
                self.active_playlist_tracks.clear();
            }
        }
        let text = if edit.remove {
            "Removed track from playlist."
        } else {
            "Added track to playlist."
        };
        Task::batch([
            refresh,
            self.fetch_library_task(),
            self.show_toast(text.into(), None, false, false),
        ])
    }

    fn playlist_edit_error(&mut self, err: String) -> Task<Message> {
        if is_datadome_error(&err) {
            self.show_datadome_toast(
                "DataDome blocked playlist edit — paste datadome cookie in Settings -> Advanced",
            )
        } else {
            self.show_toast(err, None, false, true)
        }
    }

    fn fetch_library_task(&mut self) -> Task<Message> {
        let Some(profile) = self.user.clone() else {
            return Task::none();
        };
        let token = self.current_token();
        self.library_loading = true;
        self.library_seq = self.library_seq.wrapping_add(1);
        let seq = self.library_seq;
        self.library_error = None;
        let client = self.sc_client.clone();
        let auth_epoch = self.auth_epoch;
        Task::perform(
            async move {
                let json = client
                    .get_library(profile.id, token.as_deref())
                    .await
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                let likes = json
                    .get("likes")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(parse_track).collect())
                    .unwrap_or_default();
                let playlists = json
                    .get("playlists")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(parse_playlist).collect())
                    .unwrap_or_default();
                Ok((likes, playlists))
            },
            move |result| Message::LibraryLoaded {
                seq,
                auth_epoch,
                result,
            },
        )
    }

    fn fetch_playlist_task(&mut self, id_or_urn: String) -> Task<Message> {
        self.playlist_seq = self.playlist_seq.wrapping_add(1);
        let seq = self.playlist_seq;
        // Refresh the current detail in place after an edit. A new playlist
        // still gets its own loading skeleton.
        if self
            .active_playlist
            .as_ref()
            .is_none_or(|pl| pl.id_or_urn != id_or_urn)
        {
            self.active_playlist = None;
            self.active_playlist_tracks.clear();
        }
        self.playlist_loading = true;
        self.playlist_error = None;
        let client = self.sc_client.clone();
        let token = self.current_token();
        let req_id = id_or_urn.clone();
        Task::perform(
            async move {
                let json = client
                    .get_playlist(&req_id, token.as_deref())
                    .await
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                let pl = parse_playlist(&json)
                    .ok_or_else(|| "playlist metadata missing id".to_string())?;
                let tracks = json
                    .get("tracks")
                    .and_then(|t| t.as_array())
                    .map(|arr| arr.iter().filter_map(parse_track).collect())
                    .unwrap_or_default();
                Ok((pl, tracks))
            },
            move |result| Message::PlaylistLoaded {
                seq,
                id_or_urn,
                result,
            },
        )
    }

    fn fetch_track_detail_task(&mut self, track_id: u64) -> Task<Message> {
        self.track_detail_seq = self.track_detail_seq.wrapping_add(1);
        let seq = self.track_detail_seq;
        self.active_track_detail = None;
        self.track_detail_waveform = (None, Vec::new());
        self.track_detail_loading = true;
        self.track_detail_error = None;
        self.comment_draft.clear();
        self.comment_error = None;
        let client = self.sc_client.clone();
        let token = self.current_token();
        Task::perform(
            async move {
                let (track_res, comments_res) = tokio::join!(
                    client.get_track(track_id, token.as_deref()),
                    client.get_track_comments(track_id as i64, token.as_deref()),
                );
                let track_json = track_res.map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                let comments_json = comments_res.ok();
                parse_track_detail(&track_json, comments_json.as_ref())
                    .ok_or_else(|| "track detail response missing id".to_string())
            },
            move |result| Message::TrackDetailLoaded { seq, result },
        )
    }

    fn fetch_profile_task(&mut self, user_id: u64) -> Task<Message> {
        self.profile_seq = self.profile_seq.wrapping_add(1);
        let seq = self.profile_seq;
        self.active_profile = None;
        self.profile_tab = ProfileTab::Tracks;
        self.profile_loading = true;
        self.profile_error = None;
        let client = self.sc_client.clone();
        let token = self.current_token();
        Task::perform(
            async move {
                let json = client
                    .get_user_profile(user_id as i64, token.as_deref())
                    .await
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))?;
                parse_user_profile_detail(&json)
                    .ok_or_else(|| "user profile response missing id".to_string())
            },
            move |result| Message::ProfileLoaded { seq, result },
        )
    }

    fn run_search_task(&mut self, seq: u64) -> Task<Message> {
        self.search_loading = true;
        self.search_error = None;
        let query = self.search_query.trim().to_string();
        let client = self.sc_client.clone();
        let token = self.current_token();
        Task::perform(
            async move {
                client
                    .search(&query, None, token.as_deref())
                    .await
                    .map(|json| parse_search_results(&json))
                    .map_err(|e| redact_credentials_in_text(&e.to_string()))
            },
            move |result| Message::SearchLoaded { seq, result },
        )
    }
}

fn push_history(back: &mut Vec<NavRoute>, forward: &mut Vec<NavRoute>, current: NavRoute) {
    if back.last() != Some(&current) {
        if back.len() >= MAX_HISTORY_LEN {
            back.remove(0);
        }
        back.push(current);
    }
    forward.clear();
}

fn pop_history(
    from: &mut Vec<NavRoute>,
    to: &mut Vec<NavRoute>,
    current: &NavRoute,
) -> Option<NavRoute> {
    let target = from.pop()?;
    if to.len() >= MAX_HISTORY_LEN {
        to.remove(0);
    }
    to.push(current.clone());
    Some(target)
}

fn pick_profile_image_task(kind: &'static str) -> Task<Message> {
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_title(if kind == "avatar" {
                    "Choose Avatar Image"
                } else {
                    "Choose Banner Image"
                })
                .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
                .pick_file()
                .await;
            let Some(handle) = file else {
                return Ok(None);
            };
            let path = handle.path().to_path_buf();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("jpg")
                .to_string();
            // Reject oversized files before reading them into RAM.
            let file_len = tokio::task::spawn_blocking(move || {
                std::fs::metadata(&path)
                    .map(|m| m.len())
                    .map_err(|e| format!("Could not inspect image file: {e}"))
            })
            .await
            .map_err(|e| format!("File inspection worker failed: {e}"))??;
            if file_len > MAX_PROFILE_IMAGE_BYTES as u64 {
                return Err("Image exceeds the 5 MB upload limit.".to_string());
            }
            let bytes = handle.read().await;
            if bytes.len() > MAX_PROFILE_IMAGE_BYTES {
                return Err("Image exceeds the 5 MB upload limit.".to_string());
            }
            let data_url = encode_image_data_url(&bytes, &ext)?;
            let preview = tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&bytes)
                    .map_err(|e| format!("Invalid image file: {e}"))?;
                let thumb = img.thumbnail(320, 320);
                let rgba = thumb.to_rgba8();
                let (w, h) = rgba.dimensions();
                Ok::<ImageHandle, String>(ImageHandle::from_rgba(w, h, rgba.into_raw()))
            })
            .await
            .map_err(|e| format!("Image decode worker failed: {e}"))??;

            Ok(Some(PickedImage { data_url, preview }))
        },
        move |result| Message::ProfileImagePicked { kind, result },
    )
}

fn is_allowed_external_url(raw: &str) -> bool {
    if is_allowed_release_url(raw) {
        return true;
    }
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    lower == "soundcloud.com" || lower.ends_with(".soundcloud.com")
}

fn load_window_icon(preset: AccentPreset) -> Option<window::Icon> {
    let (s, e) = AccentGradient::from_preset(preset).to_rgb_u8();
    let rgba = native::render_gradient_app_icon_rgba(s, e, 64)?;
    window::icon::from_rgba(rgba, 64, 64).ok()
}

/// Launches the native `iced` desktop window.
///
/// # Errors
///
/// Returns an [`iced::Error`] if window creation or GPU renderer initialization fails.
pub fn run(
    loaded: Result<Option<AppSettings>, sc_core::ScError>,
    active_render_backend: RenderBackend,
    backend_source: crate::BackendSource,
) -> iced::Result {
    let settings_path = default_settings_path();
    let mut startup_toast: Option<ToastNotice> = None;

    let loaded_settings = match loaded {
        Ok(s) => s.unwrap_or_default(),
        Err(e) => {
            startup_toast = Some(ToastNotice {
                message: format!(
                    "Could not read settings.json: {}",
                    redact_credentials_in_text(&e.to_string())
                ),
                action_url: None,
                is_drm: false,
                is_error: true,
                open_settings_advanced: false,
            });
            AppSettings::default()
        }
    };

    let initial_icon_preset = loaded_settings.accent_preset;
    let settings_arc = Arc::new(RwLock::new(loaded_settings));
    let mut startup_proxy_fallback = false;
    let sc_client = match SoundCloudClient::new(Arc::clone(&settings_arc), settings_path.clone()) {
        Ok(c) => c,
        Err(e) => {
            startup_proxy_fallback = true;
            startup_toast = Some(ToastNotice {
                message: format!(
                    "Proxy config invalid; using direct connection: {}",
                    redact_credentials_in_text(&e.to_string())
                ),
                action_url: None,
                is_drm: false,
                is_error: true,
                open_settings_advanced: false,
            });
            // Keep the original settings lock for cookie rotations and future proxy changes.
            match sc_core::build_http_client(false, "") {
                Ok(http) => {
                    SoundCloudClient::from_client(Arc::clone(&settings_arc), settings_path.clone(), http)
                }
                Err(init_err) => {
                    tracing::error!(error = %init_err, "failed to initialize http client");
                    return Ok(());
                }
            }
        }
    };

    let boot_ctx = BootContext {
        active_render_backend,
        backend_source,
        settings: settings_arc,
        settings_path,
        sc_client,
        startup_toast,
        startup_proxy_fallback,
    };

    iced::application(
        move || {
            ScApp::boot(BootContext {
                active_render_backend: boot_ctx.active_render_backend,
                backend_source: boot_ctx.backend_source,
                settings: Arc::clone(&boot_ctx.settings),
                settings_path: boot_ctx.settings_path.clone(),
                sc_client: boot_ctx.sc_client.clone(),
                startup_toast: boot_ctx.startup_toast.clone(),
                startup_proxy_fallback: boot_ctx.startup_proxy_fallback,
            })
        },
        ScApp::update,
        ScApp::view,
    )
    .title(ScApp::title)
    .theme(ScApp::theme)
    .subscription(ScApp::subscription)
    .antialiasing(true)
    .exit_on_close_request(false)
    .default_font(FONT_UI)
    .font(theme::UNBOUNDED_REGULAR_BYTES)
    .font(theme::UNBOUNDED_MEDIUM_BYTES)
    .font(theme::UNBOUNDED_SEMIBOLD_BYTES)
    .font(theme::UNBOUNDED_BOLD_BYTES)
    .font(theme::JB_MONO_REGULAR_BYTES)
    .font(theme::JB_MONO_MEDIUM_BYTES)
    .window(window::Settings {
        size: Size::new(1280.0, 800.0),
        min_size: Some(Size::new(860.0, 540.0)),
        position: window::Position::Centered,
        decorations: false,
        icon: load_window_icon(initial_icon_preset),
        ..Default::default()
    })
    .run()
}

fn apply_eq_preset(
    preset: EqPreset,
    enabled: &mut bool,
    active_preset: &mut EqPreset,
    bands_db: &mut [f32; 5],
) {
    *active_preset = preset;
    *bands_db = preset.gains_db();
    *enabled = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_history_push_back_forward_clears_forward_on_branch() {
        let mut back = Vec::new();
        let mut forward = Vec::new();
        let cur = NavRoute::Home;
        push_history(&mut back, &mut forward, cur);
        let cur = NavRoute::Library;
        push_history(&mut back, &mut forward, cur);
        let cur = NavRoute::TrackDetail(42);

        let prev = pop_history(&mut back, &mut forward, &cur);
        assert_eq!(prev, Some(NavRoute::Library));
        assert_eq!(forward, vec![NavRoute::TrackDetail(42)]);

        let next = pop_history(&mut forward, &mut back, &NavRoute::Library);
        assert_eq!(next, Some(NavRoute::TrackDetail(42)));
        assert!(forward.is_empty());

        let prev2 = pop_history(&mut back, &mut forward, &NavRoute::TrackDetail(42));
        assert_eq!(prev2, Some(NavRoute::Library));
        push_history(&mut back, &mut forward, NavRoute::Library);
        assert!(forward.is_empty());
    }

    #[test]
    fn external_url_allowlist_accepts_only_https_soundcloud() {
        assert!(is_allowed_external_url("https://soundcloud.com/artist/track"));
        assert!(is_allowed_external_url("https://m.soundcloud.com/x"));
        assert!(!is_allowed_external_url("http://soundcloud.com/x"));
        assert!(!is_allowed_external_url("https://soundcloud.com.evil.example/x"));
        assert!(!is_allowed_external_url("javascript:alert(1)"));
    }

    #[test]
    fn drm_auto_skip_stops_at_max_and_respects_queue_bounds() {
        // Single track never skips.
        assert_eq!(
            decide_drm_skip(0, 1, Some(0), false, RepeatMode::Off),
            DrmSkipDecision::StopBlocked
        );
        assert_eq!(
            decide_drm_skip(0, 1, Some(0), true, RepeatMode::All),
            DrmSkipDecision::StopBlocked
        );

        // Multi-track queue skips until streak hits MAX_DRM_AUTO_SKIPS (5).
        for streak in 0..MAX_DRM_AUTO_SKIPS {
            assert_eq!(
                decide_drm_skip(streak, 10, Some(0), false, RepeatMode::Off),
                DrmSkipDecision::SkipNext {
                    new_streak: streak + 1
                }
            );
        }
        assert_eq!(
            decide_drm_skip(MAX_DRM_AUTO_SKIPS, 10, Some(0), false, RepeatMode::Off),
            DrmSkipDecision::StopBlocked
        );

        // Even with Repeat::All, streak hard-caps at MAX_DRM_AUTO_SKIPS to prevent infinite loops.
        assert_eq!(
            decide_drm_skip(MAX_DRM_AUTO_SKIPS, 3, Some(2), false, RepeatMode::All),
            DrmSkipDecision::StopBlocked
        );

        // At last track with Repeat::Off and no shuffle, stops cleanly.
        assert_eq!(
            decide_drm_skip(0, 4, Some(3), false, RepeatMode::Off),
            DrmSkipDecision::StopBlocked
        );
        // At last track with Repeat::All, wraps up to the skip cap.
        assert_eq!(
            decide_drm_skip(0, 4, Some(3), false, RepeatMode::All),
            DrmSkipDecision::SkipNext { new_streak: 1 }
        );
    }

    #[test]
    fn drm_blocked_resets_position_duration_and_waveform() {
        let mut snap = PlayerSnapshot {
            position: Duration::from_secs(4),
            duration: Duration::from_secs(149),
            ..Default::default()
        };
        let mut wf_id = Some(42_u64);
        let mut wf_peaks = vec![0.2, 0.7, 0.9];

        reset_track_progress(&mut snap, &mut wf_id, &mut wf_peaks);
        assert_eq!(snap.position, Duration::ZERO);
        assert_eq!(snap.duration, Duration::ZERO);
        assert_eq!(wf_id, None);
        assert!(wf_peaks.is_empty());
    }

    #[test]
    fn responsive_grid_columns_and_54_playlists_chunks_across_widths() {
        use crate::views::common::{grid_columns, GRID_GAP, PLAYLIST_CARD_WIDTH};

        let stage_860 = 860.0 - 216.0 - 64.0;
        let stage_1280 = 1280.0 - 216.0 - 64.0;
        let stage_1920 = 1920.0 - 216.0 - 64.0;

        let c860 = grid_columns(stage_860, PLAYLIST_CARD_WIDTH, GRID_GAP);
        let c1280 = grid_columns(stage_1280, PLAYLIST_CARD_WIDTH, GRID_GAP);
        let c1920 = grid_columns(stage_1920, PLAYLIST_CARD_WIDTH, GRID_GAP);

        assert_eq!(c860, 3);
        assert_eq!(c1280, 5);
        assert_eq!(c1920, 9);

        // Edge cases: narrow/zero/NaN never return 0 columns.
        assert_eq!(grid_columns(0.0, PLAYLIST_CARD_WIDTH, GRID_GAP), 1);
        assert_eq!(grid_columns(f32::NAN, PLAYLIST_CARD_WIDTH, GRID_GAP), 1);
        assert_eq!(grid_columns(100.0, PLAYLIST_CARD_WIDTH, GRID_GAP), 1);

        // All 54 playlists are preserved across rows with non-empty artwork keys.
        let playlists: Vec<UiPlaylist> = (0..54)
            .map(|i| UiPlaylist {
                id_or_urn: format!("{}", 1000 + i),
                numeric_id: Some(1000 + i as i64),
                title: format!("Playlist {i}"),
                owner: "Tester".to_string(),
                owner_id: Some(1),
                track_count: 10,
                track_ids: vec![i as u64],
                track_ids_complete: false,
                artwork_url: Some(format!("https://i1.sndcdn.com/artworks-{i}-t500x500.jpg")),
            })
            .collect();
        for cols in [c860, c1280, c1920] {
            let total: usize = playlists.chunks(cols).map(|ch| ch.len()).sum();
            assert_eq!(total, 54);
        }
        assert_eq!(playlists.chunks(c1280).count(), 11);
        assert!(playlists.iter().all(|p| p.artwork_url.is_some()));
    }

    #[test]
    fn stale_drm_blocked_does_not_wipe_or_skip_new_track_and_cached_drm_skips() {
        let drm_a = 2295160046_u64;
        let drm_b = 2418017616_u64;
        let playable_c = 75687983_u64;

        // Click DRM track A -> pending = Some(A): A's event is accepted, any prior track is stale.
        assert!(!is_stale_track_event(drm_a, Some(drm_a), Some(playable_c)));
        assert!(is_stale_track_event(playable_c, Some(drm_a), Some(playable_c)));

        // Auto-skip to cached DRM track B -> pending cleared, engine auth = Some(B).
        assert!(!is_stale_track_event(drm_b, None, Some(drm_b)));
        assert!(is_stale_track_event(drm_a, None, Some(drm_b)));
        assert_eq!(
            decide_drm_skip(1, 3, Some(1), false, RepeatMode::Off),
            DrmSkipDecision::SkipNext { new_streak: 2 }
        );

        // User rapidly clicks playable track C while stale DrmBlocked(B) arrives:
        // pending_play_track_id = Some(C) protects C's duration/waveform and blocks extra Next.
        assert!(is_stale_track_event(drm_b, Some(playable_c), Some(drm_b)));
        assert!(!is_stale_track_event(playable_c, Some(playable_c), Some(drm_b)));

        // Once engine advances to C (pending cleared), stale DrmBlocked(B) is still rejected.
        assert!(is_stale_track_event(drm_b, None, Some(playable_c)));
        assert!(!is_stale_track_event(playable_c, None, Some(playable_c)));

        // Re-triggering cached DRM track B directly still passes the guard and auto-skips.
        assert!(!is_stale_track_event(drm_b, Some(drm_b), Some(playable_c)));
        assert_eq!(
            decide_drm_skip(0, 3, Some(1), false, RepeatMode::Off),
            DrmSkipDecision::SkipNext { new_streak: 1 }
        );
    }

    #[test]
    fn eq_preset_and_settings_sync_roundtrip() -> Result<(), serde_json::Error> {
        let mut settings = AppSettings::default();
        let mut eq_enabled = settings.eq_enabled;
        let mut eq_preset = settings.eq_preset;
        let mut eq_bands = settings.eq_bands_db;

        apply_eq_preset(
            EqPreset::BassBoost,
            &mut eq_enabled,
            &mut eq_preset,
            &mut eq_bands,
        );
        assert!(eq_enabled);
        assert_eq!(eq_preset, EqPreset::BassBoost);
        assert_eq!(eq_bands, EqPreset::BassBoost.gains_db());

        settings.eq_enabled = eq_enabled;
        settings.eq_preset = eq_preset;
        settings.eq_bands_db = eq_bands;
        settings.volume_normalization = true;
        settings.validate_and_sanitize();

        let json = serde_json::to_string(&settings)?;
        let parsed: AppSettings = serde_json::from_str(&json)?;
        assert!(parsed.eq_enabled);
        assert_eq!(parsed.eq_preset, EqPreset::BassBoost);
        assert_eq!(parsed.eq_bands_db, EqPreset::BassBoost.gains_db());
        assert!(parsed.volume_normalization);

        apply_eq_preset(EqPreset::Flat, &mut eq_enabled, &mut eq_preset, &mut eq_bands);
        assert_eq!(eq_preset, EqPreset::Flat);
        assert!(eq_bands.iter().all(|g| g.abs() < 1e-6));
        Ok(())
    }
}
