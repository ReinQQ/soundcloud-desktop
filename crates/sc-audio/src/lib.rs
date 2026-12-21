//! Pure-Rust low-latency SoundCloud audio engine built on `symphonia`, `cpal`, and `ringbuf`.

pub mod dsp;
pub mod engine;
pub mod error;
pub mod http_source;
pub mod m3u8;
pub mod output;
pub mod queue;
pub mod resample;

pub use dsp::{
    soft_limit, AtomicDspParams, AudioDspProcessor, EQ_BAND_FREQS_HZ, EQ_BAND_LABELS, EQ_MAX_DB,
    EQ_MIN_DB,
};
pub use engine::{AudioEngine, PlayerCommand, PlayerEvent, PlayerSnapshot, PlayerState};
pub use error::AudioError;
pub use m3u8::{
    parse_playlist_bytes, parse_playlist_reader, ByteRange, HlsMediaPlaylist, HlsPlaylist,
    HlsSeekTarget, HlsSegment, HlsVariant, InitSegment, MAX_LINE_BYTES, MAX_PLAYLIST_BYTES,
    MAX_SEGMENTS,
};
pub use output::{
    compute_pcm_rms_level, compute_spectrum_bands, list_output_devices, VISUALIZER_BANDS,
};
pub use queue::{PlaybackQueue, RepeatMode, TrackInfo};
