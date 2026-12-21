//! Playback state machine, `play_seq` race protection, decoder worker, and 10 Hz event ticks.

use crate::error::AudioError;
use crate::http_source::{
    fetch_hls_init_segment, fetch_hls_media_playlist, AltBufferedSource, FetchLatch,
    HlsSegmentStream, ProgressiveSource,
};
use crate::output::{AudioSink, OutputHandle, OutputMetrics, VISUALIZER_BANDS};
use crate::queue::{PlaybackQueue, RepeatMode, TrackInfo};
use crate::resample::PcmResampler;
use bytes::Bytes;
use sc_core::{
    download_matched_video_audio, should_attempt_ytdlp_fallback, AppSettings, ResolvedStream,
    SoundCloudClient, StreamUnavailableReason, YtdlpResolvedAudio, YtdlpResolver,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, Timestamp};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;

const CMD_CHANNEL_CAP: usize = 64;
const EVENT_CHANNEL_CAP: usize = 128;
const POSITION_TICK_INTERVAL: Duration = Duration::from_millis(100);
const DRAIN_GRACE_MS: u64 = 320;
const BUFFERING_TIMEOUT: Duration = Duration::from_secs(14);
const YTDLP_BUFFERING_TIMEOUT: Duration = Duration::from_secs(28);

#[derive(Clone)]
enum ActiveStream {
    SoundCloud(ResolvedStream),
    Alt {
        audio: YtdlpResolvedAudio,
        cached_bytes: Arc<RwLock<Option<Bytes>>>,
    },
}

fn active_stream_variant_label(stream: &ActiveStream) -> &'static str {
    match stream {
        ActiveStream::SoundCloud(s) => stream_variant_label(s),
        ActiveStream::Alt { audio, .. } => match audio.ext.as_str() {
            "mp3" => "AltMp3",
            _ => "AltM4a",
        },
    }
}

fn stream_variant_label(stream: &ResolvedStream) -> &'static str {
    match stream {
        ResolvedStream::ProgressiveMp3 { .. } => "ProgressiveMp3",
        ResolvedStream::HlsMp3 { .. } => "HlsMp3",
        ResolvedStream::HlsAacFmp4 { .. } => "HlsAacFmp4",
        ResolvedStream::DrmProtected { .. } => "DrmProtected",
    }
}

fn buffering_timeout_expired(
    deadline: Option<(u64, tokio::time::Instant)>,
    current_seq: u64,
    state: PlayerState,
    now: tokio::time::Instant,
) -> bool {
    state == PlayerState::Buffering
        && deadline.is_some_and(|(seq, at)| seq == current_seq && now >= at)
}

/// Coarse playback lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    /// No track loaded or playback stopped.
    Stopped,
    /// Resolving stream URL, fetching playlist/init segment, or buffering after seek.
    Buffering,
    /// Hardware audio output is actively playing.
    Playing,
    /// Playback paused with hardware stream suspended (`0%` CPU).
    Paused,
    /// Active track is protected by DRM or Go+.
    DrmBlocked,
    /// Playback halted due to an error.
    Error,
}

/// Latest playback state exposed via [`AudioEngine::subscribe_snapshots`].
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    /// Current lifecycle state.
    pub state: PlayerState,
    /// Currently loaded track, if any.
    pub track: Option<TrackInfo>,
    /// Current playback position.
    pub position: Duration,
    /// Known track duration.
    pub duration: Duration,
    /// Output volume (`0.0..=1.0`).
    pub volume: f32,
    /// Smoothed live PCM RMS audio energy level (`0.0..=1.0`) while playing; `0.0` otherwise.
    pub audio_level: f32,
    /// Whether shuffle is enabled.
    pub shuffle: bool,
    /// Active repeat mode.
    pub repeat: RepeatMode,
    /// Last DRM notice or error message when in `DrmBlocked` or `Error` state.
    pub message: Option<String>,
    /// Whether the active stream is playing via matched `yt-dlp` audio fallback.
    pub is_alt_source: bool,
    /// Optional compact source badge label (e.g. `"ALT"`).
    pub alt_label: Option<String>,
    /// Monotonic playback generation sequence number.
    pub play_seq: u64,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            state: PlayerState::Stopped,
            track: None,
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: 1.0,
            audio_level: 0.0,
            shuffle: false,
            repeat: RepeatMode::Off,
            message: None,
            is_alt_source: false,
            alt_label: None,
            play_seq: 0,
        }
    }
}

/// Discrete player events emitted on [`AudioEngine::subscribe_events`].
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    /// Buffering a track or seek destination.
    Buffering {
        /// Active track metadata.
        track: TrackInfo,
    },
    /// Playback started or resumed.
    Playing {
        /// Active track metadata.
        track: TrackInfo,
        /// Current position.
        position: Duration,
        /// Known duration.
        duration: Duration,
        /// Whether audio is coming from the opt-in `yt-dlp` fallback source.
        is_alt_source: bool,
        /// Optional compact badge label (e.g. `"ALT"`).
        alt_label: Option<String>,
    },
    /// Playback paused.
    Paused {
        /// Active track metadata.
        track: TrackInfo,
        /// Current position.
        position: Duration,
        /// Known duration.
        duration: Duration,
    },
    /// Playback stopped.
    Stopped,
    /// Active track reached natural end of stream.
    Ended {
        /// Track that finished playing.
        track: TrackInfo,
    },
    /// Active track cannot be played natively (region-blocked, Go+, Widevine DRM, or unavailable).
    DrmBlocked {
        /// Blocked track metadata.
        track: TrackInfo,
        /// Optional SoundCloud permalink for opening externally.
        permalink_url: Option<String>,
        /// Structured reason classification.
        category: StreamUnavailableReason,
        /// Human-readable reason.
        reason: String,
    },
    /// Recoverable or fatal playback error.
    Error {
        /// Track involved, if any.
        track: Option<TrackInfo>,
        /// Human-readable redacted error message.
        message: String,
    },
    /// Periodic position update emitted at ~10 Hz **only** while playing.
    PositionTick {
        /// Current playback position.
        position: Duration,
        /// Known duration.
        duration: Duration,
        /// Live PCM RMS audio energy level (`0.0..=1.0`).
        audio_level: f32,
    },
    /// Queue membership, cursor, shuffle, or repeat mode changed.
    QueueChanged {
        /// Ordered queue tracks.
        tracks: Vec<TrackInfo>,
        /// Active track index in `tracks`.
        current_index: Option<usize>,
        /// Whether shuffle mode is enabled.
        shuffle: bool,
        /// Active repeat mode.
        repeat: RepeatMode,
    },
}

/// Commands accepted by [`AudioEngine`].
#[derive(Debug, Clone)]
pub enum PlayerCommand {
    /// Replaces the queue with a single track and begins playback immediately.
    Play(TrackInfo),
    /// Replaces the queue and begins playback at `start_index`.
    PlayQueue {
        /// Queue tracks.
        tracks: Vec<TrackInfo>,
        /// Starting track index.
        start_index: usize,
    },
    /// Synchronizes a reordered or trimmed queue without restarting the currently playing track.
    SyncQueue {
        /// Updated queue tracks.
        tracks: Vec<TrackInfo>,
        /// Updated active track index.
        current_index: usize,
    },
    /// Advances to the next track in the queue.
    Next,
    /// Restarts the current track (if past 3s) or moves to the previous track.
    Prev,
    /// Enables or disables shuffle mode.
    SetShuffle(bool),
    /// Updates repeat mode.
    SetRepeat(RepeatMode),
    /// Pauses active playback.
    Pause,
    /// Resumes paused playback.
    Resume,
    /// Seeks to `position` within the active track.
    Seek(Duration),
    /// Sets output volume clamped to `0.0..=1.0`.
    SetVolume(f32),
    /// Selects an audio output device by name, or system default when `None`.
    SetOutputDevice(Option<String>),
    /// Clears cached `yt-dlp` fallback results (e.g., after hot proxy rebuild).
    ClearFallbackCache,
    /// Stops playback and clears the active decode pipeline.
    Stop,
    /// Shuts down the engine task and output thread.
    Shutdown,
}

enum InternalMsg {
    Resolved {
        seq: u64,
        track: TrackInfo,
        stream: ResolvedStream,
        start_pos: Duration,
        auto_resume: bool,
    },
    ResolveError {
        seq: u64,
        track: TrackInfo,
        error: AudioError,
    },
    AltResolved {
        seq: u64,
        track: TrackInfo,
        audio: YtdlpResolvedAudio,
        start_pos: Duration,
        auto_resume: bool,
    },
    AltFailed {
        seq: u64,
        track: TrackInfo,
        permalink_url: Option<String>,
        category: StreamUnavailableReason,
        reason: String,
    },
    DecoderReady {
        seq: u64,
        dec_gen: u64,
        duration: Duration,
        start_pos: Duration,
        auto_resume: bool,
    },
    DecoderExpired {
        seq: u64,
        dec_gen: u64,
        status: u16,
        start_pos: Duration,
    },
    DecoderDrm {
        seq: u64,
        dec_gen: u64,
        permalink_url: Option<String>,
        category: StreamUnavailableReason,
        reason: String,
    },
    DecoderError {
        seq: u64,
        dec_gen: u64,
        message: String,
    },
    DecoderEnded {
        seq: u64,
        dec_gen: u64,
    },
}

struct AudioEngineInner {
    cmd_tx: mpsc::Sender<PlayerCommand>,
    event_tx: broadcast::Sender<PlayerEvent>,
    snapshot_rx: watch::Receiver<PlayerSnapshot>,
    output_metrics: Arc<OutputMetrics>,
    play_seq: Arc<AtomicU64>,
    decoder_gen: Arc<AtomicU64>,
    root_cancel: CancellationToken,
}

impl Drop for AudioEngineInner {
    fn drop(&mut self) {
        self.decoder_gen.fetch_add(1, Ordering::AcqRel);
        self.root_cancel.cancel();
        let _ = self.cmd_tx.try_send(PlayerCommand::Shutdown);
    }
}

/// Cloneable handle to the native pure-Rust audio engine.
#[derive(Clone)]
pub struct AudioEngine {
    inner: Arc<AudioEngineInner>,
}

impl AudioEngine {
    /// Starts the audio engine on the current Tokio runtime and opens the configured output device.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Device`] if no audio output device can be opened.
    pub fn start(
        sc_client: SoundCloudClient,
        settings: Arc<RwLock<AppSettings>>,
    ) -> Result<Self, AudioError> {
        let (initial_device, initial_volume, eq_enabled, eq_bands_db, norm_enabled) = settings
            .read()
            .map(|s| {
                (
                    s.audio_device.clone(),
                    s.volume.clamp(0.0, 1.0),
                    s.eq_enabled,
                    s.eq_bands_db,
                    s.volume_normalization,
                )
            })
            .unwrap_or((None, 1.0, false, [0.0; 5], false));

        let output = OutputHandle::open(
            initial_device,
            initial_volume,
            eq_enabled,
            eq_bands_db,
            norm_enabled,
        )?;
        let output_metrics = output.metrics();
        let (cmd_tx, cmd_rx) = mpsc::channel(CMD_CHANNEL_CAP);
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAP);
        let initial_snapshot = PlayerSnapshot {
            volume: initial_volume,
            ..Default::default()
        };
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot);
        let play_seq = Arc::new(AtomicU64::new(0));
        let decoder_gen = Arc::new(AtomicU64::new(0));
        let root_cancel = CancellationToken::new();

        let rt = Handle::current();
        let (internal_tx, internal_rx) = mpsc::channel(32);
        let mut runner = EngineRunner {
            rt,
            sc_client,
            settings,
            output,
            queue: PlaybackQueue::new(),
            cmd_rx,
            internal_tx,
            internal_rx,
            event_tx: event_tx.clone(),
            snapshot_tx,
            play_seq: Arc::clone(&play_seq),
            decoder_gen: Arc::clone(&decoder_gen),
            root_cancel: root_cancel.clone(),
            state: PlayerState::Stopped,
            ytdlp: Arc::new(YtdlpResolver::new()),
            current_stream: None,
            is_alt_source: false,
            alt_label: None,
            active_cancel: None,
            active_decoder: None,
            active_duration: Duration::ZERO,
            base_position: Duration::ZERO,
            volume: initial_volume,
            expired_retried: false,
            buffering_deadline: None,
            last_message: None,
        };

        tokio::spawn(async move {
            runner.run().await;
        });

        Ok(Self {
            inner: Arc::new(AudioEngineInner {
                cmd_tx,
                event_tx,
                snapshot_rx,
                output_metrics,
                play_seq,
                decoder_gen,
                root_cancel,
            }),
        })
    }

    /// Sends a command to the engine.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Cancelled`] if the engine task has shut down.
    pub async fn send(&self, cmd: PlayerCommand) -> Result<(), AudioError> {
        self.inner
            .cmd_tx
            .send(cmd)
            .await
            .map_err(|_| AudioError::Cancelled)
    }

    /// Plays a single track immediately, cancelling any in-flight stream load or playback.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Cancelled`] if the engine has shut down.
    pub async fn play(&self, track: TrackInfo) -> Result<(), AudioError> {
        self.send(PlayerCommand::Play(track)).await
    }

    /// Starts playing `tracks` from `start_index`.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Cancelled`] if the engine has shut down.
    pub async fn play_queue(
        &self,
        tracks: Vec<TrackInfo>,
        start_index: usize,
    ) -> Result<(), AudioError> {
        self.send(PlayerCommand::PlayQueue {
            tracks,
            start_index,
        })
        .await
    }

    /// Subscribes to discrete [`PlayerEvent`] notifications (including 10 Hz position ticks).
    #[must_use]
    pub fn subscribe_events(&self) -> broadcast::Receiver<PlayerEvent> {
        self.inner.event_tx.subscribe()
    }

    /// Subscribes to latest [`PlayerSnapshot`] updates.
    #[must_use]
    pub fn subscribe_snapshots(&self) -> watch::Receiver<PlayerSnapshot> {
        self.inner.snapshot_rx.clone()
    }

    /// Returns the current [`PlayerSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> PlayerSnapshot {
        self.inner.snapshot_rx.borrow().clone()
    }

    /// Updates the lock-free 5-band biquad EQ atomically without restarting playback.
    pub fn set_eq(&self, enabled: bool, bands_db: [f32; 5]) {
        self.inner.output_metrics.set_eq(enabled, bands_db);
    }

    /// Updates lock-free volume normalization atomically without restarting playback.
    pub fn set_volume_normalization(&self, enabled: bool) {
        self.inner
            .output_metrics
            .set_volume_normalization(enabled);
    }

    /// Returns the latest lock-free `VISUALIZER_BANDS` logarithmic PCM frequency band energies
    /// (`0.0..=1.0`) directly from the active audio output tap (`[0.0; _]` when paused).
    #[must_use]
    pub fn visualizer_bands(&self) -> [f32; VISUALIZER_BANDS] {
        self.inner.output_metrics.sample_visualizer_bands()
    }

    /// Returns the current monotonic `play_seq`.
    #[must_use]
    pub fn current_play_seq(&self) -> u64 {
        self.inner.play_seq.load(Ordering::Acquire)
    }
}

struct EngineRunner {
    rt: Handle,
    sc_client: SoundCloudClient,
    settings: Arc<RwLock<AppSettings>>,
    output: OutputHandle,
    queue: PlaybackQueue,
    cmd_rx: mpsc::Receiver<PlayerCommand>,
    internal_tx: mpsc::Sender<InternalMsg>,
    internal_rx: mpsc::Receiver<InternalMsg>,
    event_tx: broadcast::Sender<PlayerEvent>,
    snapshot_tx: watch::Sender<PlayerSnapshot>,
    play_seq: Arc<AtomicU64>,
    decoder_gen: Arc<AtomicU64>,
    root_cancel: CancellationToken,
    state: PlayerState,
    ytdlp: Arc<YtdlpResolver>,
    current_stream: Option<ActiveStream>,
    is_alt_source: bool,
    alt_label: Option<String>,
    active_cancel: Option<CancellationToken>,
    active_decoder: Option<std::thread::JoinHandle<()>>,
    active_duration: Duration,
    base_position: Duration,
    volume: f32,
    expired_retried: bool,
    buffering_deadline: Option<(u64, tokio::time::Instant)>,
    last_message: Option<String>,
}

impl EngineRunner {
    async fn run(&mut self) {
        let mut tick = tokio::time::interval(POSITION_TICK_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            let is_playing = self.state == PlayerState::Playing;
            let buf_target = if self.state == PlayerState::Buffering {
                self.buffering_deadline
            } else {
                None
            };
            tokio::select! {
                _ = self.root_cancel.cancelled() => {
                    self.cancel_active_pipeline().await;
                    self.output.pause();
                    break;
                }
                cmd_opt = self.cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        self.cancel_active_pipeline().await;
                        self.output.pause();
                        break;
                    };
                    if matches!(cmd, PlayerCommand::Shutdown) {
                        self.cancel_active_pipeline().await;
                        self.output.pause();
                        self.buffering_deadline = None;
                        self.state = PlayerState::Stopped;
                        self.emit(PlayerEvent::Stopped);
                        self.publish_snapshot();
                        break;
                    }
                    self.handle_command(cmd).await;
                }
                msg_opt = self.internal_rx.recv() => {
                    if let Some(msg) = msg_opt {
                        self.handle_internal(msg).await;
                    }
                }
                _ = tick.tick(), if is_playing => {
                    let pos = self.computed_position();
                    let dur = self.active_duration;
                    let audio_level = self.output.metrics().audio_level();
                    self.publish_snapshot();
                    let _ = self.event_tx.send(PlayerEvent::PositionTick {
                        position: pos,
                        duration: dur,
                        audio_level,
                    });
                }
                _ = async {
                    if let Some((_, at)) = buf_target {
                        tokio::time::sleep_until(at).await;
                    }
                }, if buf_target.is_some() => {
                    if buffering_timeout_expired(
                        self.buffering_deadline,
                        self.current_seq(),
                        self.state,
                        tokio::time::Instant::now(),
                    ) {
                        let track = self.queue.current().cloned();
                        tracing::warn!(
                            track_id = track.as_ref().map(|t| t.id),
                            play_seq = self.current_seq(),
                            dec_gen = self.current_gen(),
                            timeout_secs = BUFFERING_TIMEOUT.as_secs(),
                            "buffering timed out; aborting stalled stream"
                        );
                        self.buffering_deadline = None;
                        self.play_seq.fetch_add(1, Ordering::AcqRel);
                        self.output.pause();
                        self.output.metrics().set_audio_level(0.0);
                        self.cancel_active_pipeline().await;
                        let msg = "Playback timed out while buffering — please try again".to_string();
                        self.state = PlayerState::Error;
                        self.last_message = Some(msg.clone());
                        self.emit(PlayerEvent::Error {
                            track,
                            message: msg,
                        });
                        self.publish_snapshot();
                    }
                }
            }
        }
    }

    fn current_seq(&self) -> u64 {
        self.play_seq.load(Ordering::Acquire)
    }

    fn oauth_token(&self) -> Option<String> {
        self.settings.read().ok().and_then(|s| s.oauth_token.clone())
    }

    fn ytdlp_fallback_enabled(&self) -> bool {
        self.settings
            .read()
            .ok()
            .is_some_and(|s| s.ytdlp_fallback_enabled)
    }

    fn proxy_config(&self) -> (bool, String) {
        self.settings
            .read()
            .ok()
            .map(|s| (s.proxy_enabled, s.proxy_url.clone()))
            .unwrap_or((false, String::new()))
    }

    fn computed_position(&self) -> Duration {
        let metrics = self.output.metrics();
        let sr = u64::from(metrics.sample_rate().max(1));
        let ch = metrics.channels().max(1) as u64;
        let frames = metrics.samples_consumed() / ch;
        let elapsed = Duration::from_secs_f64(frames as f64 / sr as f64);
        let pos = self.base_position.saturating_add(elapsed);
        if !self.active_duration.is_zero() {
            pos.min(self.active_duration)
        } else {
            pos
        }
    }

    fn current_gen(&self) -> u64 {
        self.decoder_gen.load(Ordering::Acquire)
    }

    fn emit(&self, event: PlayerEvent) {
        let _ = self.event_tx.send(event);
    }

    fn emit_queue_changed(&self) {
        self.emit(PlayerEvent::QueueChanged {
            tracks: self.queue.tracks().to_vec(),
            current_index: self.queue.current_track_index(),
            shuffle: self.queue.shuffle(),
            repeat: self.queue.repeat(),
        });
    }

    fn publish_snapshot(&self) {
        let pos = self.computed_position();
        let snap = PlayerSnapshot {
            state: self.state,
            track: self.queue.current().cloned(),
            position: pos,
            duration: self.active_duration,
            volume: self.volume,
            audio_level: if self.state == PlayerState::Playing {
                self.output.metrics().audio_level()
            } else {
                0.0
            },
            shuffle: self.queue.shuffle(),
            repeat: self.queue.repeat(),
            message: self.last_message.clone(),
            is_alt_source: self.is_alt_source,
            alt_label: self.alt_label.clone(),
            play_seq: self.current_seq(),
        };
        let _ = self.snapshot_tx.send(snap);
    }

    async fn cancel_active_pipeline(&mut self) {
        self.decoder_gen.fetch_add(1, Ordering::AcqRel);
        if let Some(cancel) = self.active_cancel.take() {
            cancel.cancel();
        }
        self.output.metrics().wake_decoder();
        if let Some(handle) = self.active_decoder.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = handle.join();
            })
            .await;
        }
        self.output.flush();
    }

    async fn handle_command(&mut self, cmd: PlayerCommand) {
        match cmd {
            PlayerCommand::Play(track) => {
                let active = self.queue.set_single(track);
                self.emit_queue_changed();
                self.start_track(active, Duration::ZERO, true, false).await;
            }
            PlayerCommand::PlayQueue {
                tracks,
                start_index,
            } => {
                let selected = self.queue.set_tracks(tracks, start_index);
                self.emit_queue_changed();
                if let Some(track) = selected {
                    self.start_track(track, Duration::ZERO, true, false).await;
                } else {
                    self.stop_internal().await;
                }
            }
            PlayerCommand::SyncQueue {
                tracks,
                current_index,
            } => {
                self.queue.sync_preserving_current(tracks, current_index);
                self.emit_queue_changed();
                self.publish_snapshot();
            }
            PlayerCommand::Next => {
                let from_id = self.queue.current().map(|t| t.id);
                if let Some(next) = self.queue.next(false) {
                    tracing::info!(
                        from_id = ?from_id,
                        to_id = next.id,
                        prev_seq = self.current_seq(),
                        "advancing queue to next track"
                    );
                    self.emit_queue_changed();
                    self.start_track(next, Duration::ZERO, true, false).await;
                } else {
                    tracing::info!(from_id = ?from_id, "queue exhausted on Next; stopping");
                    self.stop_internal().await;
                }
            }
            PlayerCommand::Prev => {
                if self.computed_position() > Duration::from_secs(3)
                    && let Some(curr) = self.queue.current().cloned()
                {
                    self.seek_to(Duration::ZERO).await;
                    if self.state == PlayerState::Stopped {
                        self.start_track(curr, Duration::ZERO, true, false).await;
                    }
                    return;
                }
                if let Some(prev) = self.queue.prev() {
                    self.emit_queue_changed();
                    self.start_track(prev, Duration::ZERO, true, false).await;
                }
            }
            PlayerCommand::SetShuffle(enabled) => {
                self.queue.set_shuffle(enabled);
                self.emit_queue_changed();
                self.publish_snapshot();
            }
            PlayerCommand::SetRepeat(mode) => {
                self.queue.set_repeat(mode);
                self.emit_queue_changed();
                self.publish_snapshot();
            }
            PlayerCommand::Pause => {
                if self.state == PlayerState::Playing {
                    let pos = self.computed_position();
                    self.base_position = pos;
                    self.output.pause();
                    self.state = PlayerState::Paused;
                    if let Some(track) = self.queue.current().cloned() {
                        self.emit(PlayerEvent::Paused {
                            track,
                            position: pos,
                            duration: self.active_duration,
                        });
                    }
                    self.publish_snapshot();
                }
            }
            PlayerCommand::Resume => {
                if self.state == PlayerState::Paused {
                    self.output.resume();
                    self.state = PlayerState::Playing;
                    if let Some(track) = self.queue.current().cloned() {
                        self.emit(PlayerEvent::Playing {
                            track,
                            position: self.computed_position(),
                            duration: self.active_duration,
                            is_alt_source: self.is_alt_source,
                            alt_label: self.alt_label.clone(),
                        });
                    }
                    self.publish_snapshot();
                }
            }
            PlayerCommand::Seek(position) => {
                self.seek_to(position).await;
            }
            PlayerCommand::SetVolume(vol) => {
                let clamped = if vol.is_finite() {
                    vol.clamp(0.0, 1.0)
                } else {
                    1.0
                };
                self.volume = clamped;
                self.output.set_volume(clamped);
                self.publish_snapshot();
            }
            PlayerCommand::SetOutputDevice(name) => {
                let saved_pos = self.computed_position();
                match self.output.set_device(name) {
                    Ok(()) => {
                        self.base_position = saved_pos;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        self.last_message = Some(msg.clone());
                        self.emit(PlayerEvent::Error {
                            track: self.queue.current().cloned(),
                            message: msg,
                        });
                        self.publish_snapshot();
                    }
                }
            }
            PlayerCommand::ClearFallbackCache => {
                self.ytdlp.clear_cache();
            }
            PlayerCommand::Stop => {
                self.stop_internal().await;
            }
            PlayerCommand::Shutdown => {}
        }
    }

    async fn stop_internal(&mut self) {
        self.play_seq.fetch_add(1, Ordering::AcqRel);
        self.output.pause();
        self.output.metrics().set_audio_level(0.0);
        self.cancel_active_pipeline().await;
        self.current_stream = None;
        self.is_alt_source = false;
        self.alt_label = None;
        self.base_position = Duration::ZERO;
        self.active_duration = Duration::ZERO;
        self.last_message = None;
        self.expired_retried = false;
        self.buffering_deadline = None;
        self.state = PlayerState::Stopped;
        self.emit(PlayerEvent::Stopped);
        self.publish_snapshot();
    }

    async fn start_track(
        &mut self,
        track: TrackInfo,
        start_pos: Duration,
        auto_resume: bool,
        force_refresh: bool,
    ) {
        let seq = if force_refresh {
            self.current_seq()
        } else {
            self.expired_retried = false;
            self.play_seq.fetch_add(1, Ordering::AcqRel) + 1
        };

        self.output.pause();
        self.cancel_active_pipeline().await;

        let cancel = self.root_cancel.child_token();
        self.active_cancel = Some(cancel.clone());
        self.current_stream = None;
        self.is_alt_source = false;
        self.alt_label = None;
        self.base_position = start_pos;
        self.active_duration = track.duration.unwrap_or(Duration::ZERO);
        self.last_message = None;
        self.state = PlayerState::Buffering;
        self.buffering_deadline = Some((seq, tokio::time::Instant::now() + BUFFERING_TIMEOUT));
        tracing::info!(
            track_id = track.id,
            play_seq = seq,
            dec_gen = self.current_gen(),
            start_ms = start_pos.as_millis() as u64,
            auto_resume,
            force_refresh,
            "starting track resolution"
        );
        self.emit(PlayerEvent::Buffering {
            track: track.clone(),
        });
        self.publish_snapshot();

        let sc_client = self.sc_client.clone();
        let token = self.oauth_token();
        let tx = self.internal_tx.clone();
        let seq_counter = Arc::clone(&self.play_seq);

        tokio::spawn(async move {
            let res = tokio::select! {
                _ = cancel.cancelled() => return,
                r = sc_client.resolve_stream_opts(track.id, token.as_deref(), force_refresh) => r,
            };
            if seq_counter.load(Ordering::Acquire) != seq || cancel.is_cancelled() {
                return;
            }
            let msg = match res {
                Ok(stream) => InternalMsg::Resolved {
                    seq,
                    track,
                    stream,
                    start_pos,
                    auto_resume,
                },
                Err(e) => InternalMsg::ResolveError {
                    seq,
                    track,
                    error: AudioError::from(e),
                },
            };
            let _ = tx.send(msg).await;
        });
    }

    async fn seek_to(&mut self, position: Duration) {
        let Some(track) = self.queue.current().cloned() else {
            return;
        };
        let clamped = if !self.active_duration.is_zero() {
            position.min(self.active_duration)
        } else {
            position
        };
        let auto_resume = self.state == PlayerState::Playing;
        let Some(stream) = self.current_stream.clone() else {
            return;
        };

        let seq = self.current_seq();
        self.output.pause();
        self.cancel_active_pipeline().await;
        let cancel = self.root_cancel.child_token();
        self.active_cancel = Some(cancel.clone());
        self.base_position = clamped;
        self.state = PlayerState::Buffering;
        self.buffering_deadline = Some((seq, tokio::time::Instant::now() + BUFFERING_TIMEOUT));
        self.emit(PlayerEvent::Buffering {
            track: track.clone(),
        });
        self.publish_snapshot();

        self.spawn_decoder(seq, track, stream, clamped, auto_resume, cancel)
            .await;
    }

    async fn spawn_decoder(
        &mut self,
        seq: u64,
        track: TrackInfo,
        stream: ActiveStream,
        start_pos: Duration,
        auto_resume: bool,
        cancel: CancellationToken,
    ) {
        let sc_client = self.sc_client.clone();
        let ytdlp = Arc::clone(&self.ytdlp);
        let sink = self.output.sink();
        let metrics = self.output.metrics();
        let rt = self.rt.clone();
        let tx = self.internal_tx.clone();
        let play_seq = Arc::clone(&self.play_seq);
        let dec_gen = self.decoder_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let gen_counter = Arc::clone(&self.decoder_gen);
        tracing::info!(
            track_id = track.id,
            play_seq = seq,
            dec_gen,
            variant = active_stream_variant_label(&stream),
            start_ms = start_pos.as_millis() as u64,
            "spawning decoder worker"
        );

        let handle = std::thread::Builder::new()
            .name(format!("sc-decoder-{seq}-{dec_gen}"))
            .spawn(move || {
                run_decode_worker(
                    rt, sc_client, ytdlp, sink, metrics, tx, play_seq, gen_counter, seq, dec_gen,
                    track, stream, start_pos, auto_resume, cancel,
                );
            });

        match handle {
            Ok(h) => self.active_decoder = Some(h),
            Err(e) => {
                let msg = format!("failed to spawn decoder thread: {e}");
                self.state = PlayerState::Error;
                self.last_message = Some(msg.clone());
                self.emit(PlayerEvent::Error {
                    track: self.queue.current().cloned(),
                    message: msg,
                });
                self.publish_snapshot();
            }
        }
    }

    fn finish_drm_blocked(
        &mut self,
        track: TrackInfo,
        permalink_url: Option<String>,
        category: StreamUnavailableReason,
        reason: String,
    ) {
        self.buffering_deadline = None;
        self.output.pause();
        self.output.metrics().set_audio_level(0.0);
        self.is_alt_source = false;
        self.alt_label = None;
        self.current_stream = None;
        self.base_position = Duration::ZERO;
        self.active_duration = Duration::ZERO;
        self.state = PlayerState::DrmBlocked;
        self.last_message = Some(reason.clone());
        self.emit(PlayerEvent::DrmBlocked {
            track,
            permalink_url,
            category,
            reason,
        });
        self.publish_snapshot();
    }

    #[allow(clippy::too_many_arguments)]
    fn try_ytdlp_fallback(
        &mut self,
        seq: u64,
        track: TrackInfo,
        permalink_url: Option<String>,
        category: StreamUnavailableReason,
        reason: String,
        start_pos: Duration,
        auto_resume: bool,
        clear_cache_first: bool,
    ) -> bool {
        if !should_attempt_ytdlp_fallback(category, self.ytdlp_fallback_enabled()) {
            return false;
        }
        if clear_cache_first {
            self.ytdlp.clear_cache();
        }
        let cancel = self
            .active_cancel
            .clone()
            .unwrap_or_else(|| self.root_cancel.child_token());
        self.active_cancel = Some(cancel.clone());
        self.buffering_deadline = Some((seq, tokio::time::Instant::now() + YTDLP_BUFFERING_TIMEOUT));
        self.state = PlayerState::Buffering;
        self.publish_snapshot();

        let (proxy_enabled, proxy_url) = self.proxy_config();
        let epoch = self.sc_client.cache_epoch();
        let ytdlp = Arc::clone(&self.ytdlp);
        let tx = self.internal_tx.clone();
        let seq_counter = Arc::clone(&self.play_seq);
        tracing::info!(
            track_id = track.id,
            play_seq = seq,
            proxy_enabled,
            "attempting opt-in yt-dlp fallback for WidevineDrm track"
        );
        tokio::spawn(async move {
            let dur_ms = track.duration.map(|d| d.as_millis() as u64);
            let res = ytdlp
                .resolve_for_track(
                    track.id,
                    epoch,
                    &track.artist,
                    &track.title,
                    dur_ms,
                    proxy_enabled,
                    &proxy_url,
                    &cancel,
                )
                .await;
            if seq_counter.load(Ordering::Acquire) != seq || cancel.is_cancelled() {
                return;
            }
            let msg = match res {
                Ok(audio) => InternalMsg::AltResolved {
                    seq,
                    track,
                    audio,
                    start_pos,
                    auto_resume,
                },
                Err(e) => {
                    let err_s = e.to_string();
                    let next_reason = if err_s.to_ascii_lowercase().contains("bot check") {
                        format!("{reason} (yt-dlp blocked by YouTube bot check)")
                    } else {
                        reason
                    };
                    tracing::info!(
                        track_id = track.id,
                        play_seq = seq,
                        error = %err_s,
                        "yt-dlp fallback unavailable or unmatched; falling through to skip"
                    );
                    InternalMsg::AltFailed {
                        seq,
                        track,
                        permalink_url,
                        category,
                        reason: next_reason,
                    }
                }
            };
            let _ = tx.send(msg).await;
        });
        true
    }

    async fn handle_internal(&mut self, msg: InternalMsg) {
        let cur_seq = self.current_seq();
        let cur_gen = self.current_gen();
        match msg {
            InternalMsg::Resolved {
                seq,
                track,
                stream,
                start_pos,
                auto_resume,
            } if seq == cur_seq => {
                if let ResolvedStream::DrmProtected {
                    permalink_url,
                    category,
                    reason,
                    ..
                } = stream
                {
                    tracing::info!(
                        track_id = track.id,
                        play_seq = seq,
                        ?category,
                        "resolved stream blocked for native playback"
                    );
                    if self.try_ytdlp_fallback(
                        seq,
                        track.clone(),
                        permalink_url.clone(),
                        category,
                        reason.clone(),
                        start_pos,
                        auto_resume,
                        false,
                    ) {
                        return;
                    }
                    self.finish_drm_blocked(track, permalink_url, category, reason);
                    return;
                }

                tracing::info!(
                    track_id = track.id,
                    play_seq = seq,
                    variant = stream_variant_label(&stream),
                    "stream resolved; starting decode"
                );
                let cancel = self
                    .active_cancel
                    .clone()
                    .unwrap_or_else(|| self.root_cancel.child_token());
                self.active_cancel = Some(cancel.clone());
                self.is_alt_source = false;
                self.alt_label = None;
                let active = ActiveStream::SoundCloud(stream);
                self.current_stream = Some(active.clone());
                self.spawn_decoder(seq, track, active, start_pos, auto_resume, cancel)
                    .await;
            }
            InternalMsg::ResolveError { seq, track, error } if seq == cur_seq => {
                self.buffering_deadline = None;
                self.output.pause();
                match error {
                    AudioError::Cancelled => {}
                    AudioError::DrmProtected {
                        permalink_url,
                        category,
                        reason,
                    } => {
                        tracing::info!(
                            track_id = track.id,
                            play_seq = seq,
                            ?category,
                            reason = %reason,
                            "cached stream blocked for native playback"
                        );
                        if self.try_ytdlp_fallback(
                            seq,
                            track.clone(),
                            permalink_url.clone(),
                            category,
                            reason.clone(),
                            Duration::ZERO,
                            true,
                            false,
                        ) {
                            return;
                        }
                        self.finish_drm_blocked(track, permalink_url, category, reason);
                    }
                    other => {
                        let msg = other.to_string();
                        tracing::warn!(
                            track_id = track.id,
                            play_seq = seq,
                            error = %msg,
                            "stream resolve failed"
                        );
                        self.state = PlayerState::Error;
                        self.last_message = Some(msg.clone());
                        self.emit(PlayerEvent::Error {
                            track: Some(track),
                            message: msg,
                        });
                        self.publish_snapshot();
                    }
                }
            }
            InternalMsg::AltResolved {
                seq,
                track,
                audio,
                start_pos,
                auto_resume,
            } if seq == cur_seq => {
                tracing::info!(
                    track_id = track.id,
                    play_seq = seq,
                    ext = %audio.ext,
                    matched_duration_ms = audio.matched_duration_ms,
                    "yt-dlp fallback matched; starting decode"
                );
                let cancel = self
                    .active_cancel
                    .clone()
                    .unwrap_or_else(|| self.root_cancel.child_token());
                self.active_cancel = Some(cancel.clone());
                self.buffering_deadline =
                    Some((seq, tokio::time::Instant::now() + Duration::from_secs(30)));
                self.is_alt_source = true;
                self.alt_label = Some("ALT".to_string());
                let active = ActiveStream::Alt {
                    audio,
                    cached_bytes: Arc::new(RwLock::new(None)),
                };
                self.current_stream = Some(active.clone());
                self.spawn_decoder(seq, track, active, start_pos, auto_resume, cancel)
                    .await;
            }
            InternalMsg::AltFailed {
                seq,
                track,
                permalink_url,
                category,
                reason,
            } if seq == cur_seq => {
                self.finish_drm_blocked(track, permalink_url, category, reason);
            }
            InternalMsg::DecoderReady {
                seq,
                dec_gen,
                duration,
                start_pos,
                auto_resume,
            } if seq == cur_seq && dec_gen == cur_gen => {
                self.buffering_deadline = None;
                if !duration.is_zero() {
                    self.active_duration = duration;
                }
                self.base_position = start_pos;
                tracing::info!(
                    track_id = self.queue.current().map(|t| t.id),
                    play_seq = seq,
                    dec_gen,
                    is_alt_source = self.is_alt_source,
                    duration_ms = self.active_duration.as_millis() as u64,
                    start_ms = start_pos.as_millis() as u64,
                    auto_resume,
                    "decoder ready"
                );
                if auto_resume {
                    self.output.resume();
                    self.state = PlayerState::Playing;
                    if let Some(track) = self.queue.current().cloned() {
                        self.emit(PlayerEvent::Playing {
                            track,
                            position: start_pos,
                            duration: self.active_duration,
                            is_alt_source: self.is_alt_source,
                            alt_label: self.alt_label.clone(),
                        });
                    }
                } else {
                    self.output.pause();
                    self.state = PlayerState::Paused;
                    if let Some(track) = self.queue.current().cloned() {
                        self.emit(PlayerEvent::Paused {
                            track,
                            position: start_pos,
                            duration: self.active_duration,
                        });
                    }
                }
                self.publish_snapshot();
            }
            InternalMsg::DecoderExpired {
                seq,
                dec_gen,
                status,
                start_pos,
            } if seq == cur_seq && dec_gen == cur_gen => {
                if !self.expired_retried
                    && let Some(track) = self.queue.current().cloned()
                {
                    let resume_at = self.computed_position().max(start_pos);
                    self.expired_retried = true;
                    let auto_resume = self.state == PlayerState::Playing
                        || self.state == PlayerState::Buffering;
                    if self.is_alt_source {
                        tracing::info!(
                            track_id = track.id,
                            status,
                            resume_ms = resume_at.as_millis() as u64,
                            "alt cdn url expired; re-resolving once via yt-dlp"
                        );
                        self.output.pause();
                        self.cancel_active_pipeline().await;
                        let perm = track.permalink_url.clone();
                        if !self.try_ytdlp_fallback(
                            seq,
                            track.clone(),
                            perm.clone(),
                            StreamUnavailableReason::WidevineDrm,
                            "Protected by Widevine DRM (not supported in native client)".to_string(),
                            resume_at,
                            auto_resume,
                            true,
                        ) {
                            self.finish_drm_blocked(
                                track,
                                perm,
                                StreamUnavailableReason::WidevineDrm,
                                "Protected by Widevine DRM (not supported in native client)".to_string(),
                            );
                        }
                    } else {
                        tracing::info!(
                            track_id = track.id,
                            status,
                            resume_ms = resume_at.as_millis() as u64,
                            "cdn url expired; re-resolving once for current play_seq"
                        );
                        self.start_track(track, resume_at, auto_resume, true).await;
                    }
                } else {
                    let msg = format!("stream url expired again after re-resolve (http {status})");
                    self.output.pause();
                    self.state = PlayerState::Error;
                    self.last_message = Some(msg.clone());
                    self.emit(PlayerEvent::Error {
                        track: self.queue.current().cloned(),
                        message: msg,
                    });
                    self.publish_snapshot();
                }
            }
            InternalMsg::DecoderDrm {
                seq,
                dec_gen,
                permalink_url,
                category,
                reason,
            } if seq == cur_seq && dec_gen == cur_gen => {
                self.buffering_deadline = None;
                self.output.pause();
                self.output.metrics().set_audio_level(0.0);
                self.is_alt_source = false;
                self.alt_label = None;
                self.current_stream = None;
                self.base_position = Duration::ZERO;
                self.active_duration = Duration::ZERO;
                self.state = PlayerState::DrmBlocked;
                self.last_message = Some(reason.clone());
                tracing::info!(
                    track_id = self.queue.current().map(|t| t.id),
                    play_seq = seq,
                    dec_gen,
                    ?category,
                    reason = %reason,
                    "decoder detected unavailable/drm stream"
                );
                if let Some(track) = self.queue.current().cloned() {
                    self.emit(PlayerEvent::DrmBlocked {
                        track,
                        permalink_url,
                        category,
                        reason,
                    });
                }
                self.publish_snapshot();
            }
            InternalMsg::DecoderError {
                seq,
                dec_gen,
                message,
            } if seq == cur_seq && dec_gen == cur_gen => {
                self.buffering_deadline = None;
                self.output.pause();
                self.output.metrics().set_audio_level(0.0);
                tracing::warn!(
                    track_id = self.queue.current().map(|t| t.id),
                    play_seq = seq,
                    dec_gen,
                    error = %message,
                    "decoder error"
                );
                self.state = PlayerState::Error;
                self.is_alt_source = false;
                self.alt_label = None;
                self.last_message = Some(message.clone());
                self.emit(PlayerEvent::Error {
                    track: self.queue.current().cloned(),
                    message,
                });
                self.publish_snapshot();
            }
            InternalMsg::DecoderEnded { seq, dec_gen } if seq == cur_seq && dec_gen == cur_gen => {
                self.buffering_deadline = None;
                self.output.pause();
                self.output.metrics().set_audio_level(0.0);
                if let Some(track) = self.queue.current().cloned() {
                    self.emit(PlayerEvent::Ended { track });
                }
                if let Some(next) = self.queue.next(true) {
                    self.emit_queue_changed();
                    self.start_track(next, Duration::ZERO, true, false).await;
                } else {
                    self.current_stream = None;
                    self.is_alt_source = false;
                    self.alt_label = None;
                    self.base_position = Duration::ZERO;
                    self.state = PlayerState::Stopped;
                    self.publish_snapshot();
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_decode_worker(
    rt: Handle,
    sc_client: SoundCloudClient,
    ytdlp: Arc<YtdlpResolver>,
    sink: AudioSink,
    metrics: Arc<OutputMetrics>,
    tx: mpsc::Sender<InternalMsg>,
    play_seq: Arc<AtomicU64>,
    decoder_gen: Arc<AtomicU64>,
    seq: u64,
    dec_gen: u64,
    track: TrackInfo,
    stream: ActiveStream,
    start_pos: Duration,
    auto_resume: bool,
    cancel: CancellationToken,
) {
    let is_stale = || {
        cancel.is_cancelled()
            || play_seq.load(Ordering::Acquire) != seq
            || decoder_gen.load(Ordering::Acquire) != dec_gen
    };
    let latch = FetchLatch::new();

    let result = match stream {
        ActiveStream::Alt {
            audio: alt,
            cached_bytes,
        } => {
            let cached = cached_bytes.read().ok().and_then(|g| g.clone());
            let source = if let Some(b) = cached {
                tracing::debug!(
                    track_id = track.id,
                    bytes = b.len(),
                    start_ms = start_pos.as_millis() as u64,
                    "reusing cached alt audio bytes for instant seek"
                );
                AltBufferedSource::from_bytes(b)
            } else {
                let (proxy_enabled, proxy_url) = sc_client.proxy_config_sync();
                let prefer_pipe =
                    !alt.video_id.is_empty() && ytdlp.should_prefer_pipe(proxy_enabled, &proxy_url);
                let fetched = if prefer_pipe {
                    tracing::info!(
                        track_id = track.id,
                        video_id = %alt.video_id,
                        "skipping stalled direct alt fetch; starting via yt-dlp pipe"
                    );
                    match rt.block_on(download_matched_video_audio(
                        &alt.video_id,
                        proxy_enabled,
                        &proxy_url,
                        &cancel,
                    )) {
                        Ok(bytes) => {
                            tracing::info!(
                                track_id = track.id,
                                bytes = bytes.len(),
                                "yt-dlp piped audio ready for decode (fast path)"
                            );
                            AltBufferedSource::from_bytes(Bytes::from(bytes))
                        }
                        Err(e) => {
                            let ae = if cancel.is_cancelled() {
                                AudioError::Cancelled
                            } else {
                                AudioError::Network(e.to_string())
                            };
                            send_worker_err(&tx, seq, dec_gen, ae, start_pos, &track, &is_stale);
                            return;
                        }
                    }
                } else {
                    let direct = rt.block_on(AltBufferedSource::fetch(
                        &sc_client,
                        &alt.url,
                        &alt.http_headers,
                        cancel.clone(),
                        latch.clone(),
                    ));
                    match direct {
                        Ok(s) => s,
                        Err(AudioError::Cancelled) => {
                            send_worker_err(
                                &tx,
                                seq,
                                dec_gen,
                                AudioError::Cancelled,
                                start_pos,
                                &track,
                                &is_stale,
                            );
                            return;
                        }
                        Err(direct_err) if !alt.video_id.is_empty() => {
                            tracing::info!(
                                track_id = track.id,
                                video_id = %alt.video_id,
                                error = %direct_err,
                                "direct alt audio fetch failed; retrying via yt-dlp pipe"
                            );
                            match rt.block_on(download_matched_video_audio(
                                &alt.video_id,
                                proxy_enabled,
                                &proxy_url,
                                &cancel,
                            )) {
                                Ok(bytes) => {
                                    ytdlp.mark_direct_stalled(proxy_enabled, &proxy_url);
                                    tracing::info!(
                                        track_id = track.id,
                                        bytes = bytes.len(),
                                        "yt-dlp piped audio ready for decode; cached pipe fast-path for active proxy"
                                    );
                                    AltBufferedSource::from_bytes(Bytes::from(bytes))
                                }
                                Err(e) => {
                                    let ae = if cancel.is_cancelled() {
                                        AudioError::Cancelled
                                    } else {
                                        AudioError::Network(e.to_string())
                                    };
                                    send_worker_err(
                                        &tx, seq, dec_gen, ae, start_pos, &track, &is_stale,
                                    );
                                    return;
                                }
                            }
                        }
                        Err(e) => {
                            send_worker_err(&tx, seq, dec_gen, e, start_pos, &track, &is_stale);
                            return;
                        }
                    }
                };
                if !is_stale()
                    && let Ok(mut g) = cached_bytes.write()
                {
                    *g = Some(fetched.shared_bytes());
                }
                fetched
            };
            let mut hint = Hint::new();
            hint.with_extension(&alt.ext);
            let meta_dur = if alt.matched_duration_ms > 0 {
                Some(Duration::from_millis(alt.matched_duration_ms))
            } else {
                track.duration
            };
            decode_loop(
                Box::new(source),
                hint,
                true,
                meta_dur,
                start_pos,
                Duration::ZERO,
                auto_resume,
                &sink,
                &metrics,
                &tx,
                seq,
                dec_gen,
                &latch,
                &cancel,
                &play_seq,
                &decoder_gen,
            )
        }
        ActiveStream::SoundCloud(ResolvedStream::ProgressiveMp3 {
            url, duration_ms, ..
        }) => {
            let source = match rt.block_on(ProgressiveSource::open(
                rt.clone(),
                sc_client,
                url,
                cancel.clone(),
                latch.clone(),
            )) {
                Ok(s) => s,
                Err(e) => {
                    send_worker_err(&tx, seq, dec_gen, e, start_pos, &track, &is_stale);
                    return;
                }
            };
            let mut hint = Hint::new();
            hint.with_extension("mp3");
            let meta_dur = duration_ms.map(Duration::from_millis).or(track.duration);
            decode_loop(
                Box::new(source),
                hint,
                true,
                meta_dur,
                start_pos,
                Duration::ZERO,
                auto_resume,
                &sink,
                &metrics,
                &tx,
                seq,
                dec_gen,
                &latch,
                &cancel,
                &play_seq,
                &decoder_gen,
            )
        }
        ActiveStream::SoundCloud(ResolvedStream::HlsMp3 {
            playlist_url,
            duration_ms,
            ..
        }) => decode_hls(
            rt,
            sc_client,
            &playlist_url,
            "mp3",
            duration_ms.map(Duration::from_millis).or(track.duration),
            start_pos,
            auto_resume,
            &sink,
            &metrics,
            &tx,
            seq,
            dec_gen,
            &latch,
            &cancel,
            &play_seq,
            &decoder_gen,
        ),
        ActiveStream::SoundCloud(ResolvedStream::HlsAacFmp4 {
            playlist_url,
            duration_ms,
            ..
        }) => decode_hls(
            rt,
            sc_client,
            &playlist_url,
            "mp4",
            duration_ms.map(Duration::from_millis).or(track.duration),
            start_pos,
            auto_resume,
            &sink,
            &metrics,
            &tx,
            seq,
            dec_gen,
            &latch,
            &cancel,
            &play_seq,
            &decoder_gen,
        ),
        ActiveStream::SoundCloud(ResolvedStream::DrmProtected {
            permalink_url,
            category,
            reason,
            ..
        }) => Err(AudioError::DrmProtected {
            permalink_url,
            category,
            reason,
        }),
    };

    if is_stale() {
        return;
    }

    match result {
        Ok(()) => {
            // Allow hardware ring buffer to finish playing trailing frames before emitting Ended.
            let mut waited = 0u64;
            while waited < DRAIN_GRACE_MS && !is_stale() {
                std::thread::sleep(Duration::from_millis(20));
                waited += 20;
            }
            if !is_stale() {
                let _ = tx.blocking_send(InternalMsg::DecoderEnded { seq, dec_gen });
            }
        }
        Err(err) => {
            send_worker_err(&tx, seq, dec_gen, err, start_pos, &track, &is_stale);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_hls(
    rt: Handle,
    sc_client: SoundCloudClient,
    playlist_url: &str,
    hint_ext: &str,
    fallback_dur: Option<Duration>,
    start_pos: Duration,
    auto_resume: bool,
    sink: &AudioSink,
    metrics: &OutputMetrics,
    tx: &mpsc::Sender<InternalMsg>,
    seq: u64,
    dec_gen: u64,
    latch: &FetchLatch,
    cancel: &CancellationToken,
    play_seq: &AtomicU64,
    decoder_gen: &AtomicU64,
) -> Result<(), AudioError> {
    let http = rt.block_on(sc_client.http_client());
    let playlist = rt.block_on(fetch_hls_media_playlist(&http, playlist_url, cancel))?;
    let init_http = rt.block_on(sc_client.http_client());
    let init_bytes: Option<Bytes> =
        rt.block_on(fetch_hls_init_segment(&init_http, &playlist, cancel))?;

    let target = playlist
        .seek_target(start_pos)
        .ok_or_else(|| AudioError::InvalidPlaylist("hls playlist has no segments".to_string()))?;
    let total_dur = if !playlist.total_duration.is_zero() {
        Some(playlist.total_duration)
    } else {
        fallback_dur
    };

    let source = HlsSegmentStream::start(
        rt,
        sc_client,
        playlist,
        init_bytes,
        target.segment_index,
        cancel.clone(),
        latch.clone(),
    );
    let mut hint = Hint::new();
    hint.with_extension(hint_ext);

    decode_loop(
        Box::new(source),
        hint,
        false,
        total_dur,
        start_pos,
        target.segment_offset,
        auto_resume,
        sink,
        metrics,
        tx,
        seq,
        dec_gen,
        latch,
        cancel,
        play_seq,
        decoder_gen,
    )
}

#[allow(clippy::too_many_arguments)]
fn decode_loop(
    source: Box<dyn MediaSource>,
    hint: Hint,
    can_seek_format: bool,
    metadata_duration: Option<Duration>,
    requested_start: Duration,
    skip_offset: Duration,
    auto_resume: bool,
    sink: &AudioSink,
    metrics: &OutputMetrics,
    tx: &mpsc::Sender<InternalMsg>,
    seq: u64,
    dec_gen: u64,
    latch: &FetchLatch,
    cancel: &CancellationToken,
    play_seq: &AtomicU64,
    decoder_gen: &AtomicU64,
) -> Result<(), AudioError> {
    let is_stale = || {
        cancel.is_cancelled()
            || play_seq.load(Ordering::Acquire) != seq
            || decoder_gen.load(Ordering::Acquire) != dec_gen
    };

    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
    let mut format = match symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) {
        Ok(f) => f,
        Err(e) => {
            if let Some(latched) = latch.take_error() {
                return Err(latched);
            }
            return Err(AudioError::Decode(format!("failed to probe stream: {e}")));
        }
    };

    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| AudioError::Decode("no audio track found in stream".to_string()))?;
    let track_id = track.id;
    let audio_params = track
        .codec_params
        .as_ref()
        .and_then(|c| c.audio())
        .ok_or_else(|| AudioError::Decode("track missing audio codec parameters".to_string()))?
        .clone();

    let total_duration = metadata_duration
        .or_else(|| {
            let n_frames = track.num_frames?;
            let tb = track.time_base?;
            let ts = Timestamp::new(n_frames.min(i64::MAX as u64) as i64);
            let t = tb.calc_time(ts)?;
            let nanos = t.as_nanos().clamp(0, i128::from(u64::MAX)) as u64;
            Some(Duration::from_nanos(nanos))
        })
        .unwrap_or(Duration::ZERO);

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
        .map_err(|e| AudioError::Decode(format!("failed to create audio decoder: {e}")))?;

    if can_seek_format
        && !requested_start.is_zero()
        && let Some(seek_time) = Time::try_from_secs_f64(requested_start.as_secs_f64())
    {
        if let Err(e) = format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: seek_time,
                track_id: Some(track_id),
            },
        ) {
            tracing::debug!(error = %e, "accurate seek failed on progressive source");
        } else {
            decoder.reset();
        }
    }

    let mut resampler = PcmResampler::new(
        audio_params.sample_rate.unwrap_or(44_100),
        audio_params
            .channels
            .as_ref()
            .map_or(2, |c| c.count())
            .max(1),
        sink.sample_rate(),
        sink.channels(),
    );

    let mut interleaved = Vec::<f32>::new();
    let mut resampled = Vec::<f32>::new();
    let mut skip_frames_remaining: Option<u64> = if !skip_offset.is_zero() {
        Some(
            (skip_offset.as_secs_f64() * f64::from(audio_params.sample_rate.unwrap_or(44_100)))
                .round() as u64,
        )
    } else {
        None
    };
    let mut ready_sent = false;

    loop {
        if is_stale() {
            return Err(AudioError::Cancelled);
        }

        let packet_opt = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(ref io_err))
                if io_err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => {
                if let Some(latched) = latch.take_error() {
                    return Err(latched);
                }
                return Err(AudioError::Decode(format!("packet read failed: {e}")));
            }
        };

        let Some(packet) = packet_opt else {
            if let Some(latched) = latch.take_error() {
                return Err(latched);
            }
            break;
        };

        if packet.track_id != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(msg)) => {
                tracing::debug!(error = msg, "skipping corrupt audio frame");
                continue;
            }
            Err(e) => {
                if let Some(latched) = latch.take_error() {
                    return Err(latched);
                }
                return Err(AudioError::Decode(format!("decode failed: {e}")));
            }
        };

        let spec = decoded.spec();
        let src_rate = spec.rate();
        let src_channels = spec.channels().count().max(1);
        let decoded_frames = decoded.frames() as u64;
        if decoded_frames == 0 {
            continue;
        }

        let slice_start_frame: usize = if let Some(rem) = skip_frames_remaining.as_mut() {
            if *rem >= decoded_frames {
                *rem -= decoded_frames;
                continue;
            }
            let drop_frames = *rem as usize;
            skip_frames_remaining = None;
            drop_frames
        } else {
            0
        };

        if !ready_sent {
            ready_sent = true;
            if !is_stale() {
                tracing::info!(
                    play_seq = seq,
                    dec_gen,
                    duration_ms = total_duration.as_millis() as u64,
                    start_ms = requested_start.as_millis() as u64,
                    "first pcm frame decoded"
                );
                let _ = tx.blocking_send(InternalMsg::DecoderReady {
                    seq,
                    dec_gen,
                    duration: total_duration,
                    start_pos: requested_start,
                    auto_resume,
                });
            }
        }

        interleaved.clear();
        decoded.copy_to_vec_interleaved::<f32>(&mut interleaved);
        let start_sample = slice_start_frame.saturating_mul(src_channels);
        if start_sample >= interleaved.len() {
            continue;
        }

        resampler.ensure_format(src_rate, src_channels);
        resampler.process(&interleaved[start_sample..], &mut resampled);

        let mut written = 0usize;
        while written < resampled.len() {
            if is_stale() {
                return Err(AudioError::Cancelled);
            }
            let pushed = sink.push_slice(&resampled[written..]);
            if pushed == 0 {
                if metrics.is_paused() {
                    metrics.wait_while_paused(Duration::from_millis(250));
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            } else {
                written += pushed;
            }
        }
    }

    if !ready_sent && !is_stale() {
        let _ = tx.blocking_send(InternalMsg::DecoderReady {
            seq,
            dec_gen,
            duration: total_duration,
            start_pos: requested_start,
            auto_resume,
        });
    }
    Ok(())
}

fn send_worker_err(
    tx: &mpsc::Sender<InternalMsg>,
    seq: u64,
    dec_gen: u64,
    err: AudioError,
    start_pos: Duration,
    track: &TrackInfo,
    is_stale: &dyn Fn() -> bool,
) {
    if is_stale() {
        return;
    }
    match err {
        AudioError::Cancelled => {}
        AudioError::StreamUrlExpired { status } => {
            let _ = tx.blocking_send(InternalMsg::DecoderExpired {
                seq,
                dec_gen,
                status,
                start_pos,
            });
        }
        AudioError::DrmProtected {
            permalink_url,
            category,
            reason,
        } => {
            let _ = tx.blocking_send(InternalMsg::DecoderDrm {
                seq,
                dec_gen,
                permalink_url: permalink_url.or_else(|| track.permalink_url.clone()),
                category,
                reason,
            });
        }
        other => {
            let _ = tx.blocking_send(InternalMsg::DecoderError {
                seq,
                dec_gen,
                message: other.to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_and_stale_decoder_generation_check() {
        let play_seq = AtomicU64::new(5);
        let dec_gen = AtomicU64::new(11);
        let is_current = |seq: u64, dg: u64| {
            play_seq.load(Ordering::Acquire) == seq && dec_gen.load(Ordering::Acquire) == dg
        };
        // Same track play_seq, older pre-seek decoder generation must be rejected.
        assert!(!is_current(5, 10));
        // Older track play_seq must be rejected even with matching generation.
        assert!(!is_current(4, 11));
        assert!(is_current(5, 11));
    }

    #[tokio::test]
    async fn buffering_timeout_matches_only_active_buffering_seq() {
        let past = tokio::time::Instant::now() - Duration::from_secs(1);
        let future = tokio::time::Instant::now() + Duration::from_secs(10);
        assert!(buffering_timeout_expired(
            Some((7, past)),
            7,
            PlayerState::Buffering,
            tokio::time::Instant::now(),
        ));
        assert!(!buffering_timeout_expired(
            Some((6, past)),
            7,
            PlayerState::Buffering,
            tokio::time::Instant::now(),
        ));
        assert!(!buffering_timeout_expired(
            Some((7, past)),
            7,
            PlayerState::Playing,
            tokio::time::Instant::now(),
        ));
        assert!(!buffering_timeout_expired(
            Some((7, future)),
            7,
            PlayerState::Buffering,
            tokio::time::Instant::now(),
        ));
    }

    #[test]
    fn drm_skip_advances_seq_gen_and_wakes_pause_gate_without_deadlock() {
        use std::sync::mpsc;

        // Simulate track 1 hitting DrmBlocked, then advancing to track 2 while a decoder thread
        // sleeps on OutputMetrics::wait_while_paused.
        let play_seq = AtomicU64::new(1);
        let dec_gen = AtomicU64::new(1);
        let metrics = Arc::new(OutputMetrics::new_for_test(48_000, 2));
        metrics.set_paused_for_test(true);

        let metrics_waiter = Arc::clone(&metrics);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _ = entered_tx.send(());
            metrics_waiter.wait_while_paused(Duration::from_secs(5));
            let _ = done_tx.send(());
        });

        assert!(entered_rx.recv_timeout(Duration::from_millis(500)).is_ok());
        std::thread::sleep(Duration::from_millis(25));

        // Advance sequence/generation and wake pause gate as start_track -> cancel_active_pipeline does.
        let next_seq = play_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let next_gen = dec_gen.fetch_add(1, Ordering::AcqRel) + 1;
        metrics.wake_decoder();

        assert_eq!(next_seq, 2);
        assert_eq!(next_gen, 2);
        assert!(done_rx.recv_timeout(Duration::from_millis(500)).is_ok());
        assert!(waiter.join().is_ok());

        // Also confirm resuming clears paused so subsequent wait_while_paused returns immediately.
        metrics.set_paused_for_test(false);
        let t0 = std::time::Instant::now();
        metrics.wait_while_paused(Duration::from_secs(5));
        assert!(t0.elapsed() < Duration::from_millis(50));
    }
}
