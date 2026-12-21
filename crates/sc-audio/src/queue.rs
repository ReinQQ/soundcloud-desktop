//! Playback queue state machine with shuffle and repeat modes.

use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

/// Lightweight metadata describing a queued or playing SoundCloud track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackInfo {
    /// SoundCloud numeric track ID.
    pub id: u64,
    /// Display title.
    pub title: String,
    /// Uploader or artist name.
    pub artist: String,
    /// Optional SoundCloud permalink URL (shown on DRM notices and Discord buttons).
    pub permalink_url: Option<String>,
    /// Optional artwork URL.
    pub artwork_url: Option<String>,
    /// Optional waveform JSON URL.
    pub waveform_url: Option<String>,
    /// Known track duration if reported by metadata.
    pub duration: Option<Duration>,
}

/// Queue repeat behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    /// Stop when the final track finishes.
    #[default]
    Off,
    /// Wrap back to the first track after the final track finishes.
    All,
    /// Replay the current track indefinitely.
    One,
}

/// Ordered playback queue with optional shuffle order preserving the active track.
#[derive(Debug, Clone, Default)]
pub struct PlaybackQueue {
    tracks: Vec<TrackInfo>,
    order: Vec<usize>,
    cursor: Option<usize>,
    shuffle: bool,
    repeat: RepeatMode,
    rng_state: u64,
}

impl PlaybackQueue {
    /// Creates an empty queue.
    #[must_use]
    pub fn new() -> Self {
        let mut h = RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        let seed = h.finish() | 1;
        Self {
            tracks: Vec::new(),
            order: Vec::new(),
            cursor: None,
            shuffle: false,
            repeat: RepeatMode::Off,
            rng_state: seed,
        }
    }

    /// Replaces the queue with `tracks` and selects `start_index`.
    pub fn set_tracks(&mut self, tracks: Vec<TrackInfo>, start_index: usize) -> Option<TrackInfo> {
        self.tracks = tracks;
        if self.tracks.is_empty() {
            self.order.clear();
            self.cursor = None;
            return None;
        }
        let clamped = start_index.min(self.tracks.len() - 1);
        self.rebuild_order(Some(clamped));
        self.current().cloned()
    }

    /// Replaces the queue with a single track.
    pub fn set_single(&mut self, track: TrackInfo) -> TrackInfo {
        let ret = track.clone();
        self.tracks = vec![track];
        self.order = vec![0];
        self.cursor = Some(0);
        ret
    }

    /// Returns the currently selected track, if any.
    #[must_use]
    pub fn current(&self) -> Option<&TrackInfo> {
        let cursor = self.cursor?;
        let track_idx = *self.order.get(cursor)?;
        self.tracks.get(track_idx)
    }

    /// Returns the original track index of the active track.
    #[must_use]
    pub fn current_track_index(&self) -> Option<usize> {
        self.cursor.and_then(|c| self.order.get(c).copied())
    }

    /// Returns the underlying track list.
    #[must_use]
    pub fn tracks(&self) -> &[TrackInfo] {
        &self.tracks
    }

    /// Moves the track at `from` to `to` while preserving the active track pin.
    pub fn move_track(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tracks.len() || to >= self.tracks.len() || from == to {
            return false;
        }
        let active_id = self.current().map(|t| t.id);
        let item = self.tracks.remove(from);
        self.tracks.insert(to, item);
        let new_pin = active_id
            .and_then(|id| self.tracks.iter().position(|t| t.id == id))
            .or_else(|| self.current_track_index().map(|i| i.min(self.tracks.len() - 1)));
        self.rebuild_order(new_pin);
        true
    }

    /// Removes all tracks except the currently playing track without interrupting playback.
    pub fn clear_upcoming(&mut self) -> bool {
        let Some(curr) = self.current().cloned() else {
            return false;
        };
        if self.tracks.len() <= 1 {
            return false;
        }
        self.tracks = vec![curr];
        self.order = vec![0];
        self.cursor = Some(0);
        true
    }

    /// Replaces the queue track list and active index without restarting the active stream.
    pub fn sync_preserving_current(&mut self, tracks: Vec<TrackInfo>, current_index: usize) {
        self.tracks = tracks;
        if self.tracks.is_empty() {
            self.order.clear();
            self.cursor = None;
            return;
        }
        let clamped = current_index.min(self.tracks.len() - 1);
        self.rebuild_order(Some(clamped));
    }

    /// Returns whether shuffle mode is enabled.
    #[must_use]
    pub const fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Returns the active [`RepeatMode`].
    #[must_use]
    pub const fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    /// Enables or disables shuffle while keeping the currently playing track active.
    pub fn set_shuffle(&mut self, enabled: bool) {
        if self.shuffle == enabled {
            return;
        }
        let active_idx = self.current_track_index();
        self.shuffle = enabled;
        self.rebuild_order(active_idx);
    }

    /// Updates the queue [`RepeatMode`].
    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    /// Advances to the next track; `auto_advance` respects [`RepeatMode::One`].
    pub fn next(&mut self, auto_advance: bool) -> Option<TrackInfo> {
        if self.order.is_empty() {
            return None;
        }
        if auto_advance && self.repeat == RepeatMode::One {
            return self.current().cloned();
        }
        let cursor = self.cursor.unwrap_or(0);
        if cursor + 1 < self.order.len() {
            self.cursor = Some(cursor + 1);
            return self.current().cloned();
        }
        if self.repeat == RepeatMode::All || (!auto_advance && self.repeat == RepeatMode::One) {
            self.cursor = Some(0);
            return self.current().cloned();
        }
        None
    }

    /// Moves to the previous track, wrapping only when [`RepeatMode::All`] is enabled.
    pub fn prev(&mut self) -> Option<TrackInfo> {
        if self.order.is_empty() {
            return None;
        }
        let cursor = self.cursor.unwrap_or(0);
        if cursor > 0 {
            self.cursor = Some(cursor - 1);
            self.current().cloned()
        } else if self.repeat == RepeatMode::All {
            self.cursor = Some(self.order.len() - 1);
            self.current().cloned()
        } else {
            self.current().cloned()
        }
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    fn rebuild_order(&mut self, pin_track_index: Option<usize>) {
        self.order = (0..self.tracks.len()).collect();
        if self.shuffle && self.order.len() > 1 {
            for i in (1..self.order.len()).rev() {
                let j = (self.next_rand() as usize) % (i + 1);
                self.order.swap(i, j);
            }
            if let Some(pin) = pin_track_index
                && let Some(pos) = self.order.iter().position(|&idx| idx == pin)
            {
                self.order.swap(0, pos);
                self.cursor = Some(0);
                return;
            }
        }
        self.cursor = pin_track_index.map(|pin| pin.min(self.order.len().saturating_sub(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tracks(count: u64) -> Vec<TrackInfo> {
        (0..count)
            .map(|id| TrackInfo {
                id,
                title: format!("Track {id}"),
                artist: "Artist".to_string(),
                permalink_url: None,
                artwork_url: None,
                waveform_url: None,
                duration: Some(Duration::from_secs(60)),
            })
            .collect()
    }

    #[test]
    fn queue_navigation_and_repeat_modes() {
        let mut q = PlaybackQueue::new();
        assert_eq!(q.set_tracks(sample_tracks(3), 0).map(|t| t.id), Some(0));
        assert_eq!(q.next(true).map(|t| t.id), Some(1));
        assert_eq!(q.next(true).map(|t| t.id), Some(2));
        assert_eq!(q.next(true), None);

        q.set_repeat(RepeatMode::All);
        assert_eq!(q.next(true).map(|t| t.id), Some(0));
        assert_eq!(q.prev().map(|t| t.id), Some(2));

        q.set_repeat(RepeatMode::One);
        assert_eq!(q.next(true).map(|t| t.id), Some(2));
    }

    #[test]
    fn shuffle_keeps_current_track_pinned() {
        let mut q = PlaybackQueue::new();
        let _ = q.set_tracks(sample_tracks(8), 4);
        q.set_shuffle(true);
        assert_eq!(q.current().map(|t| t.id), Some(4));
        q.set_shuffle(false);
        assert_eq!(q.current().map(|t| t.id), Some(4));
        assert_eq!(q.current_track_index(), Some(4));
    }

    #[test]
    fn queue_reorder_and_clear_upcoming_keep_active_track_pinned() {
        let mut q = PlaybackQueue::new();
        let _ = q.set_tracks(sample_tracks(4), 1); // Active: Track 1
        assert!(q.move_track(3, 1)); // Order now: [0, 3, 1, 2]
        assert_eq!(q.current().map(|t| t.id), Some(1));
        assert_eq!(q.current_track_index(), Some(2));
        assert_eq!(
            q.tracks().iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![0, 3, 1, 2]
        );

        assert!(q.clear_upcoming());
        assert_eq!(q.tracks().len(), 1);
        assert_eq!(q.current().map(|t| t.id), Some(1));
        assert_eq!(q.current_track_index(), Some(0));
        assert!(!q.clear_upcoming());
    }
}
