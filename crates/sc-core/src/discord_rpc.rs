//! Non-blocking Discord Rich Presence background worker with command coalescing.

use crate::settings::DISCORD_APP_ID;
use discord_rich_presence::activity::{Activity, ActivityType, Assets, Button, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Track metadata sent to Discord Rich Presence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrackPayload {
    /// Track title.
    pub title: String,
    /// Artist or uploader name.
    pub artist: String,
    /// Optional HTTPS artwork URL (`<= 256` bytes).
    pub cover_url: Option<String>,
    /// Optional HTTPS SoundCloud track URL (`<= 512` bytes).
    pub track_url: Option<String>,
    /// `true` when actively playing; `false` clears presence immediately.
    pub is_playing: bool,
    /// Current playback elapsed time in seconds.
    pub elapsed_sec: u64,
    /// Total track duration in seconds.
    pub duration_sec: u64,
}

/// Snapshot of the last activity successfully pushed to Discord IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivitySnapshot {
    /// Sanitized title.
    pub title: String,
    /// Sanitized artist.
    pub artist: String,
    /// Validated cover URL.
    pub cover_url: Option<String>,
    /// Validated track URL.
    pub track_url: Option<String>,
    /// Playback state.
    pub is_playing: bool,
    /// Computed epoch start timestamp in seconds.
    pub start_ts: Option<i64>,
}

#[derive(Debug)]
enum DiscordRpcCommand {
    Update(TrackPayload),
    Clear,
    SetEnabled(bool),
    Shutdown,
}

struct DiscordRpcInner {
    sender: Sender<DiscordRpcCommand>,
    status: Arc<RwLock<String>>,
}

impl Drop for DiscordRpcInner {
    fn drop(&mut self) {
        let _ = self.sender.send(DiscordRpcCommand::Shutdown);
    }
}

/// Cloneable handle to the background Discord Rich Presence worker.
///
/// Dropping the final handle immediately sends a shutdown command that clears the
/// active Discord presence and closes the IPC socket.
#[derive(Clone)]
pub struct DiscordRpcHandle {
    inner: Arc<DiscordRpcInner>,
}

impl DiscordRpcHandle {
    /// Spawns the background Discord IPC worker using the hardcoded [`DISCORD_APP_ID`].
    #[must_use]
    pub fn new(initial_enabled: bool) -> Self {
        let (sender, receiver) = mpsc::channel();
        let initial_status = if initial_enabled {
            "waiting_for_discord".to_string()
        } else {
            "disabled".to_string()
        };
        let status = Arc::new(RwLock::new(initial_status));
        let status_for_worker = Arc::clone(&status);

        if let Err(e) = thread::Builder::new()
            .name("discord-rpc-worker".to_string())
            .spawn(move || {
                run_discord_worker(receiver, status_for_worker, initial_enabled);
            })
        {
            tracing::error!(error = %e, "failed to spawn discord-rpc worker thread");
        }

        Self {
            inner: Arc::new(DiscordRpcInner { sender, status }),
        }
    }

    /// Queues a presence update (coalesced with subsequent updates).
    pub fn update(&self, payload: TrackPayload) {
        let _ = self.inner.sender.send(DiscordRpcCommand::Update(payload));
    }

    /// Immediately clears the active Discord presence.
    pub fn clear(&self) {
        let _ = self.inner.sender.send(DiscordRpcCommand::Clear);
    }

    /// Enables or disables Discord Rich Presence updates.
    pub fn set_enabled(&self, enabled: bool) {
        let _ = self
            .inner
            .sender
            .send(DiscordRpcCommand::SetEnabled(enabled));
    }

    /// Returns the current connection status string.
    #[must_use]
    pub fn status(&self) -> String {
        self.inner
            .status
            .read()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "waiting_for_discord".to_string())
    }
}

/// Sanitizes strings for Discord IPC payloads.
///
/// Discord ignores `SET_ACTIVITY` packets when a text field is 1 char long or exceeds
/// 128 chars; single-character strings receive a trailing `\u{200B}`.
#[must_use]
pub fn sanitize_text(s: &str, max_len: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() && c != ' ' { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let char_count = trimmed.chars().count();
    if char_count == 1 {
        let mut result = trimmed.to_string();
        result.push('\u{200B}');
        return result;
    }
    if char_count > max_len {
        trimmed.chars().take(max_len).collect()
    } else {
        trimmed.to_string()
    }
}

/// Validates a cover URL (`https://`, `<= 256` bytes).
#[must_use]
pub fn validate_cover_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://")
        && trimmed.len() <= 256
        && let Ok(parsed) = url::Url::parse(trimmed)
        && parsed.scheme() == "https"
        && parsed.host().is_some()
    {
        return Some(trimmed.to_string());
    }
    None
}

/// Validates a track button URL (`https://`, `<= 512` bytes).
#[must_use]
pub fn validate_track_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://")
        && trimmed.len() <= 512
        && let Ok(parsed) = url::Url::parse(trimmed)
        && parsed.scheme() == "https"
        && parsed.host().is_some()
    {
        return Some(trimmed.to_string());
    }
    None
}

#[cfg(windows)]
fn check_ipc_permission_denied() -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    for i in 0..10 {
        let path = format!(r"\\?\pipe\discord-ipc-{i}");
        // access_mode 0x3 matches GENERIC_READ | GENERIC_WRITE used by discord-rich-presence.
        if let Err(e) = std::fs::OpenOptions::new().access_mode(0x3).open(&path)
            && (e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(5))
        {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn check_ipc_permission_denied() -> bool {
    const ENV_KEYS: [&str; 4] = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"];
    const APP_SUBPATHS: [&str; 7] = [
        "",
        "app/com.discordapp.Discord/",
        "app/dev.vencord.Vesktop/",
        ".flatpak/com.discordapp.Discord/xdg-run/",
        ".flatpak/dev.vencord.Vesktop/xdg-run/",
        "snap.discord-canary/",
        "snap.discord/",
    ];
    for key in ENV_KEYS {
        if let Ok(val) = std::env::var(key) {
            let base_path = std::path::PathBuf::from(val);
            if !base_path.is_dir() {
                continue;
            }
            for i in 0..10 {
                let pipe_name = format!("discord-ipc-{i}");
                for subpath in APP_SUBPATHS {
                    let pipe_path = base_path.join(subpath).join(&pipe_name);
                    if pipe_path.exists()
                        && let Err(e) = std::os::unix::net::UnixStream::connect(&pipe_path)
                        && (e.kind() == std::io::ErrorKind::PermissionDenied
                            || e.raw_os_error() == Some(13))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Checks whether a Discord IPC error indicates insufficient OS permissions.
#[must_use]
pub fn is_permission_denied<E: std::fmt::Debug>(err: &E) -> bool {
    #[cfg(any(windows, unix))]
    if check_ipc_permission_denied() {
        return true;
    }
    let err_str = format!("{err:?}");
    err_str.contains("PermissionDenied")
        || err_str.contains("os error 5")
        || err_str.contains("os error 13")
}

fn should_dedup_snapshot(
    last: &ActivitySnapshot,
    title: &str,
    artist: &str,
    cover_url: &Option<String>,
    track_url: &Option<String>,
    is_playing: bool,
    start_ts: Option<i64>,
) -> bool {
    let fields_match = last.title == title
        && last.artist == artist
        && last.cover_url == *cover_url
        && last.track_url == *track_url
        && last.is_playing == is_playing;

    let time_drift_small = match (last.start_ts, start_ts) {
        (Some(last_s), Some(curr_s)) => (curr_s - last_s).abs() < 3,
        (None, None) => true,
        _ => false,
    };

    fields_match && time_drift_small
}

fn send_activity_packet(
    client: &mut DiscordIpcClient,
    payload: &TrackPayload,
    last_snapshot: &mut Option<ActivitySnapshot>,
) -> Result<(), Box<dyn std::error::Error>> {
    if !payload.is_playing {
        *last_snapshot = None;
        client.clear_activity()?;
        return Ok(());
    }

    let raw_title = if payload.title.trim().is_empty() {
        "Unknown Track"
    } else {
        payload.title.as_str()
    };
    let title = sanitize_text(raw_title, 128);

    let raw_artist = if payload.artist.trim().is_empty() {
        "SoundCloud"
    } else {
        payload.artist.as_str()
    };
    let artist = sanitize_text(raw_artist, 128);

    let cover_url = payload.cover_url.as_deref().and_then(validate_cover_url);
    let track_url = payload.track_url.as_deref().and_then(validate_track_url);

    let (start_ts, end_ts) =
        if payload.duration_sec > 0 && payload.elapsed_sec <= payload.duration_sec {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .min(i64::MAX as u64) as i64;
            let elapsed = payload.elapsed_sec.min(i64::MAX as u64) as i64;
            let dur = payload.duration_sec.min(i64::MAX as u64) as i64;
            let s = now.saturating_sub(elapsed);
            let e = s.saturating_add(dur);
            if e > s && s > 0 {
                (Some(s), Some(e))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

    if let Some(last) = last_snapshot.as_ref()
        && should_dedup_snapshot(
            last,
            &title,
            &artist,
            &cover_url,
            &track_url,
            payload.is_playing,
            start_ts,
        )
    {
        return Ok(());
    }

    let large_image_key = cover_url.as_deref().unwrap_or("soundcloud");
    let large_text = sanitize_text(&title, 128);
    let assets = Assets::new()
        .large_image(large_image_key)
        .large_text(&large_text)
        .small_image("play")
        .small_text("Playing");

    let mut activity = Activity::new()
        .activity_type(ActivityType::Listening)
        .details(&title)
        .state(&artist)
        .assets(assets);

    if let (Some(s), Some(e)) = (start_ts, end_ts) {
        activity = activity.timestamps(Timestamps::new().start(s).end(e));
    }

    if let Some(ref url) = track_url {
        activity = activity.buttons(vec![Button::new("Listen on SoundCloud", url)]);
    }

    client.set_activity(activity)?;
    *last_snapshot = Some(ActivitySnapshot {
        title,
        artist,
        cover_url,
        track_url,
        is_playing: payload.is_playing,
        start_ts,
    });
    Ok(())
}

fn set_status(status_lock: &Arc<RwLock<String>>, new_status: &str) {
    if let Ok(mut lock) = status_lock.write()
        && *lock != new_status
    {
        *lock = new_status.to_string();
    }
}

fn try_connect_and_replay(
    cached_track: &Option<TrackPayload>,
    last_snapshot: &mut Option<ActivitySnapshot>,
    status: &Arc<RwLock<String>>,
) -> Option<DiscordIpcClient> {
    let mut c = DiscordIpcClient::new(DISCORD_APP_ID);
    match c.connect() {
        Ok(()) => {
            tracing::info!(app_id = DISCORD_APP_ID, "connected to discord ipc");
            set_status(status, "connected");
            *last_snapshot = None;
            if let Some(ref payload) = *cached_track
                && let Err(e) = send_activity_packet(&mut c, payload, last_snapshot)
            {
                tracing::warn!(error = %e, "failed to replay cached discord activity");
                let _ = c.close();
                set_status(status, "waiting_for_discord");
                *last_snapshot = None;
                return None;
            }
            Some(c)
        }
        Err(e) => {
            tracing::debug!(error = ?e, "discord ipc connection attempt failed");
            if is_permission_denied(&e) {
                set_status(status, "permission_denied");
            } else {
                set_status(status, "waiting_for_discord");
            }
            None
        }
    }
}

fn clear_and_close(client: &mut Option<DiscordIpcClient>) {
    if let Some(mut c) = client.take() {
        let _ = c.clear_activity();
        let _ = c.close();
    }
}

fn run_discord_worker(
    receiver: Receiver<DiscordRpcCommand>,
    status: Arc<RwLock<String>>,
    mut enabled: bool,
) {
    let mut client: Option<DiscordIpcClient> = None;
    let mut cached_track: Option<TrackPayload> = None;
    let mut last_snapshot: Option<ActivitySnapshot> = None;
    let mut last_connect_attempt = Instant::now()
        .checked_sub(Duration::from_secs(10))
        .unwrap_or_else(Instant::now);

    loop {
        if enabled && client.is_none() && last_connect_attempt.elapsed() >= Duration::from_secs(3) {
            last_connect_attempt = Instant::now();
            client = try_connect_and_replay(&cached_track, &mut last_snapshot, &status);
        }

        let mut cmd = match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(cmd) => cmd,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                clear_and_close(&mut client);
                break;
            }
        };

        let mut should_exit = false;
        while let Ok(next_cmd) = receiver.try_recv() {
            match (&cmd, &next_cmd) {
                (_, DiscordRpcCommand::Shutdown) => {
                    cmd = next_cmd;
                    should_exit = true;
                    break;
                }
                (DiscordRpcCommand::Update(_), DiscordRpcCommand::Update(_)) => {
                    cmd = next_cmd;
                }
                (DiscordRpcCommand::Update(_) | DiscordRpcCommand::Clear, DiscordRpcCommand::Clear) => {
                    cmd = next_cmd;
                }
                _ => {
                    if !handle_command(
                        &mut client,
                        &mut cached_track,
                        &mut last_snapshot,
                        &status,
                        &mut enabled,
                        &mut last_connect_attempt,
                        cmd,
                    ) {
                        should_exit = true;
                        cmd = next_cmd;
                        break;
                    }
                    cmd = next_cmd;
                }
            }
        }

        if should_exit {
            clear_and_close(&mut client);
            break;
        }

        if !handle_command(
            &mut client,
            &mut cached_track,
            &mut last_snapshot,
            &status,
            &mut enabled,
            &mut last_connect_attempt,
            cmd,
        ) {
            break;
        }
    }
}

fn handle_command(
    client: &mut Option<DiscordIpcClient>,
    cached_track: &mut Option<TrackPayload>,
    last_snapshot: &mut Option<ActivitySnapshot>,
    status: &Arc<RwLock<String>>,
    enabled: &mut bool,
    last_connect_attempt: &mut Instant,
    cmd: DiscordRpcCommand,
) -> bool {
    match cmd {
        DiscordRpcCommand::Shutdown => {
            *cached_track = None;
            *last_snapshot = None;
            clear_and_close(client);
            false
        }
        DiscordRpcCommand::SetEnabled(new_enabled) => {
            *enabled = new_enabled;
            if !*enabled {
                clear_and_close(client);
                *last_snapshot = None;
                set_status(status, "disabled");
            } else {
                set_status(status, "waiting_for_discord");
                *last_connect_attempt = Instant::now()
                    .checked_sub(Duration::from_secs(3))
                    .unwrap_or_else(Instant::now);
            }
            true
        }
        DiscordRpcCommand::Clear => {
            *cached_track = None;
            *last_snapshot = None;
            if *enabled
                && let Some(c) = client.as_mut()
                && let Err(e) = c.clear_activity()
            {
                tracing::warn!(error = %e, "failed to clear discord activity");
                let _ = c.close();
                *client = None;
                set_status(status, "waiting_for_discord");
            }
            true
        }
        DiscordRpcCommand::Update(payload) => {
            if !payload.is_playing {
                *cached_track = None;
                *last_snapshot = None;
                if *enabled
                    && let Some(c) = client.as_mut()
                    && let Err(e) = c.clear_activity()
                {
                    tracing::warn!(error = %e, "failed to clear discord activity on pause");
                    let _ = c.close();
                    *client = None;
                    set_status(status, "waiting_for_discord");
                }
                return true;
            }

            *cached_track = Some(payload.clone());
            if *enabled {
                if let Some(c) = client.as_mut() {
                    if let Err(e) = send_activity_packet(c, &payload, last_snapshot) {
                        tracing::warn!(error = %e, "failed to update discord presence");
                        let _ = c.close();
                        *client = None;
                        *last_snapshot = None;
                        set_status(status, "waiting_for_discord");
                    } else {
                        set_status(status, "connected");
                    }
                } else if last_connect_attempt.elapsed() >= Duration::from_secs(3) {
                    *last_connect_attempt = Instant::now();
                    *client = try_connect_and_replay(cached_track, last_snapshot, status);
                }
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_text_rules() {
        assert_eq!(
            sanitize_text("  Artist with\nnewlines\tand \0controls  ", 50),
            "Artist with newlines and  controls"
        );
        assert_eq!(sanitize_text(&"a".repeat(200), 128).len(), 128);
        assert_eq!(sanitize_text("X", 128), "X\u{200B}");
        assert_eq!(sanitize_text("🎵", 128), "🎵\u{200B}");
        assert_eq!(sanitize_text("", 128), "");
        assert_eq!(sanitize_text("   \n\t  ", 128), "");
    }

    #[test]
    fn validate_urls() {
        assert_eq!(
            validate_cover_url("https://i1.sndcdn.com/artworks-12345-t500x500.jpg"),
            Some("https://i1.sndcdn.com/artworks-12345-t500x500.jpg".to_string())
        );
        assert_eq!(validate_cover_url("http://i1.sndcdn.com/art.jpg"), None);
        assert_eq!(
            validate_cover_url(&format!("https://i1.sndcdn.com/{}", "a".repeat(250))),
            None
        );

        assert_eq!(
            validate_track_url("https://soundcloud.com/artist/song"),
            Some("https://soundcloud.com/artist/song".to_string())
        );
        assert_eq!(validate_track_url("http://soundcloud.com/song"), None);
        assert_eq!(
            validate_track_url(&format!("https://soundcloud.com/{}", "a".repeat(510))),
            None
        );
    }

    #[test]
    fn snapshot_dedup_checks_drift_and_fields() {
        let snap = ActivitySnapshot {
            title: "Track".to_string(),
            artist: "Artist".to_string(),
            cover_url: Some("https://i1.sndcdn.com/c.jpg".to_string()),
            track_url: Some("https://soundcloud.com/a/t".to_string()),
            is_playing: true,
            start_ts: Some(1000),
        };
        assert!(should_dedup_snapshot(
            &snap,
            "Track",
            "Artist",
            &snap.cover_url,
            &snap.track_url,
            true,
            Some(1001)
        ));
        assert!(!should_dedup_snapshot(
            &snap,
            "Track",
            "Artist",
            &snap.cover_url,
            &snap.track_url,
            true,
            Some(1005)
        ));
        assert!(!should_dedup_snapshot(
            &snap,
            "Other",
            "Artist",
            &snap.cover_url,
            &snap.track_url,
            true,
            Some(1000)
        ));
    }

    #[test]
    fn status_initial_values() {
        let enabled = DiscordRpcHandle::new(true);
        assert_eq!(enabled.status(), "waiting_for_discord");
        let disabled = DiscordRpcHandle::new(false);
        assert_eq!(disabled.status(), "disabled");
    }
}
