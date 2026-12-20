//! Bounded, sans-IO HLS `.m3u8` parser supporting `#EXT-X-MAP`, `#EXT-X-BYTERANGE`,
//! `#EXT-X-KEY` DRM checks, master playlist variants, and segment seek math.

use crate::error::AudioError;
use sc_core::{classify_m3u8_drm, StreamUnavailableReason};
use std::io::{BufRead, Cursor, Read};
use std::time::Duration;
use url::Url;

/// Maximum permitted total size for an HLS `.m3u8` manifest (512 KiB).
pub const MAX_PLAYLIST_BYTES: usize = 512 * 1024;
/// Maximum permitted payload bytes per `.m3u8` line, including `\r` and excluding `\n` (8 KiB).
pub const MAX_LINE_BYTES: usize = 8 * 1024;
/// Maximum permitted number of media segments in a single playlist.
pub const MAX_SEGMENTS: usize = 10_000;

/// Optional HTTP byte range (`length@offset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Number of bytes to request.
    pub length: u64,
    /// Starting byte offset in the resource.
    pub offset: u64,
}

/// Initialization segment specified by `#EXT-X-MAP` (used by fMP4/AAC streams).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitSegment {
    /// Resolved absolute HTTP(S) URL.
    pub url: String,
    /// Optional byte range within the initialization resource.
    pub byte_range: Option<ByteRange>,
}

/// Single media segment parsed from an HLS playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsSegment {
    /// Zero-based index inside [`HlsMediaPlaylist::segments`].
    pub index: usize,
    /// Resolved absolute HTTP(S) URL.
    pub url: String,
    /// Segment duration from `#EXTINF`.
    pub duration: Duration,
    /// Cumulative start offset from the beginning of the playlist.
    pub start: Duration,
    /// Optional byte range from `#EXT-X-BYTERANGE`.
    pub byte_range: Option<ByteRange>,
}

/// Variant stream entry inside an HLS master playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsVariant {
    /// Resolved absolute HTTP(S) URL of the media playlist.
    pub url: String,
    /// Declared `BANDWIDTH` in bits per second.
    pub bandwidth: u64,
    /// Optional `CODECS` attribute value.
    pub codecs: Option<String>,
}

/// Parsed HLS media playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsMediaPlaylist {
    /// Optional `#EXT-X-MAP` init segment (present for fMP4/AAC HLS).
    pub init_segment: Option<InitSegment>,
    /// Ordered media segments with cumulative timestamps.
    pub segments: Vec<HlsSegment>,
    /// Total duration summed across all segments.
    pub total_duration: Duration,
}

/// Target segment and intra-segment offset computed for a seek timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlsSeekTarget {
    /// Index into [`HlsMediaPlaylist::segments`].
    pub segment_index: usize,
    /// Start timestamp of the selected segment.
    pub segment_start: Duration,
    /// Offset inside the selected segment to skip after decoding starts.
    pub segment_offset: Duration,
}

/// Result of parsing an HLS `.m3u8` document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlsPlaylist {
    /// Playable media playlist containing segments.
    Media(HlsMediaPlaylist),
    /// Master playlist pointing to one or more variant media playlists.
    Master {
        /// Parsed variant entries ordered as encountered.
        variants: Vec<HlsVariant>,
    },
}

impl HlsMediaPlaylist {
    /// Maps an arbitrary playback timestamp to the covering segment and intra-segment offset.
    ///
    /// Timestamps beyond [`Self::total_duration`] clamp cleanly to the end of the final segment.
    #[must_use]
    pub fn seek_target(&self, position: Duration) -> Option<HlsSeekTarget> {
        if self.segments.is_empty() {
            return None;
        }
        if position.is_zero() {
            return Some(HlsSeekTarget {
                segment_index: 0,
                segment_start: Duration::ZERO,
                segment_offset: Duration::ZERO,
            });
        }
        let idx = self
            .segments
            .partition_point(|seg| seg.start <= position)
            .saturating_sub(1)
            .min(self.segments.len() - 1);
        let seg = &self.segments[idx];
        let raw_offset = position.saturating_sub(seg.start);
        let clamped_offset = if seg.duration.is_zero() {
            Duration::ZERO
        } else {
            raw_offset.min(seg.duration)
        };
        Some(HlsSeekTarget {
            segment_index: idx,
            segment_start: seg.start,
            segment_offset: clamped_offset,
        })
    }
}

impl HlsPlaylist {
    /// Selects the best variant URL from a master playlist, preferring AAC/MP3 audio codecs and
    /// highest declared bandwidth.
    #[must_use]
    pub fn select_best_variant(variants: &[HlsVariant]) -> Option<&HlsVariant> {
        variants.iter().max_by_key(|v| {
            let codec_rank: u8 = match v.codecs.as_deref() {
                Some(c) if c.contains("mp4a") || c.contains("mp3") => 2,
                Some(c) if c.contains("opus") || c.contains("vorbis") => 0,
                _ => 1,
            };
            (codec_rank, v.bandwidth)
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LineRead {
    Eof,
    Line { bytes_consumed: usize },
}

/// Reads a single LF-delimited record using `Read::take(max_payload_bytes + 1)` so oversized
/// records fail before full accumulation.
///
/// Policy: `max_payload_bytes` bounds every byte before `\n` (including any `\r`).
/// On [`AudioError::PlaylistLineTooLong`], the reader may still contain unread tail bytes and
/// callers must abandon it immediately.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_payload_bytes: usize,
) -> Result<LineRead, AudioError> {
    buf.clear();
    let take_limit = max_payload_bytes
        .checked_add(1)
        .ok_or(AudioError::PlaylistLineTooLong {
            limit: max_payload_bytes,
        })?;
    let mut limited = reader.by_ref().take(take_limit as u64);
    let bytes_read = limited
        .read_until(b'\n', buf)
        .map_err(|e| AudioError::InvalidPlaylist(format!("failed reading playlist line: {e}")))?;

    if bytes_read == 0 {
        return Ok(LineRead::Eof);
    }

    if buf.ends_with(b"\n") {
        buf.pop();
        if buf.len() > max_payload_bytes {
            return Err(AudioError::PlaylistLineTooLong {
                limit: max_payload_bytes,
            });
        }
        if buf.ends_with(b"\r") {
            buf.pop();
        }
        return Ok(LineRead::Line {
            bytes_consumed: bytes_read,
        });
    }

    if buf.len() > max_payload_bytes {
        return Err(AudioError::PlaylistLineTooLong {
            limit: max_payload_bytes,
        });
    }

    if buf.ends_with(b"\r") {
        buf.pop();
    }
    Ok(LineRead::Line {
        bytes_consumed: bytes_read,
    })
}

/// Parses an HLS `.m3u8` document from any [`BufRead`] source with explicit byte limits.
///
/// # Errors
///
/// Returns [`AudioError::PlaylistTooLarge`], [`AudioError::PlaylistLineTooLong`],
/// [`AudioError::DrmProtected`], or [`AudioError::InvalidPlaylist`] on hostile, DRM-encrypted,
/// or malformed playlists.
pub fn parse_playlist_reader<R: BufRead>(
    reader: &mut R,
    base_url: &Url,
    max_playlist_bytes: usize,
    max_line_bytes: usize,
) -> Result<HlsPlaylist, AudioError> {
    let mut buf = Vec::with_capacity(max_line_bytes.min(1024));
    let mut total_bytes: usize = 0;
    let mut saw_header = false;

    let mut init_segment: Option<InitSegment> = None;
    let mut segments: Vec<HlsSegment> = Vec::new();
    let mut variants: Vec<HlsVariant> = Vec::new();
    let mut cumulative = Duration::ZERO;

    let mut pending_duration: Option<Duration> = None;
    let mut pending_byte_range: Option<ByteRange> = None;
    let mut last_range_end: u64 = 0;
    let mut pending_variant: Option<(u64, Option<String>)> = None;

    loop {
        let state = read_bounded_line(reader, &mut buf, max_line_bytes)?;
        let bytes_consumed = match state {
            LineRead::Eof => break,
            LineRead::Line { bytes_consumed } => bytes_consumed,
        };

        total_bytes = total_bytes
            .checked_add(bytes_consumed)
            .ok_or(AudioError::PlaylistTooLarge {
                limit: max_playlist_bytes,
            })?;
        if total_bytes > max_playlist_bytes {
            return Err(AudioError::PlaylistTooLarge {
                limit: max_playlist_bytes,
            });
        }

        let line = std::str::from_utf8(&buf)
            .map_err(|_| AudioError::InvalidPlaylist("playlist contains invalid utf-8".to_string()))?
            .trim();
        if line.is_empty() {
            continue;
        }

        if !saw_header {
            if line != "#EXTM3U" {
                return Err(AudioError::InvalidPlaylist(
                    "missing #EXTM3U header".to_string(),
                ));
            }
            saw_header = true;
            continue;
        }

        if let Some(reason) = classify_m3u8_drm(line) {
            tracing::info!(reason, "m3u8 playlist rejected due to DRM tag");
            return Err(AudioError::DrmProtected {
                permalink_url: None,
                category: StreamUnavailableReason::WidevineDrm,
                reason: reason.to_string(),
            });
        }

        if let Some(attrs) = line.strip_prefix("#EXT-X-KEY:") {
            let method = extract_attr_value(attrs, "METHOD").unwrap_or("");
            if method.eq_ignore_ascii_case("AES-128") {
                tracing::info!(method, "m3u8 playlist uses standard AES-128 encryption (not Widevine)");
                return Err(AudioError::DrmProtected {
                    permalink_url: None,
                    category: StreamUnavailableReason::WidevineDrm,
                    reason: "AES-128 encrypted HLS is not supported".to_string(),
                });
            }
            if !method.is_empty() && !method.eq_ignore_ascii_case("NONE") {
                tracing::info!(method, "m3u8 playlist uses unsupported encryption method");
                return Err(AudioError::DrmProtected {
                    permalink_url: None,
                    category: StreamUnavailableReason::WidevineDrm,
                    reason: format!("unsupported HLS encryption method '{method}'"),
                });
            }
            continue;
        }

        if let Some(attrs) = line.strip_prefix("#EXT-X-MAP:") {
            let raw_uri = extract_quoted_attr(attrs, "URI")
                .ok_or_else(|| AudioError::InvalidPlaylist("#EXT-X-MAP missing URI".to_string()))?;
            let resolved = resolve_segment_url(base_url, raw_uri)?;
            let byte_range = extract_quoted_attr(attrs, "BYTERANGE")
                .map(|r| parse_byte_range(r, 0))
                .transpose()?;
            init_segment = Some(InitSegment {
                url: resolved,
                byte_range,
            });
            continue;
        }

        if let Some(spec) = line.strip_prefix("#EXTINF:") {
            let dur_str = spec.split(',').next().unwrap_or("").trim();
            let secs: f64 = dur_str.parse().map_err(|_| {
                AudioError::InvalidPlaylist(format!("invalid #EXTINF duration '{dur_str}'"))
            })?;
            if !secs.is_finite() || secs < 0.0 {
                return Err(AudioError::InvalidPlaylist(format!(
                    "out-of-range #EXTINF duration '{dur_str}'"
                )));
            }
            pending_duration = Some(Duration::from_secs_f64(secs.min(3600.0)));
            continue;
        }

        if let Some(spec) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            let range = parse_byte_range(spec.trim(), last_range_end)?;
            last_range_end = range.offset.saturating_add(range.length);
            pending_byte_range = Some(range);
            continue;
        }

        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let bandwidth = extract_attr_value(attrs, "BANDWIDTH")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let codecs = extract_quoted_attr(attrs, "CODECS").map(str::to_owned);
            pending_variant = Some((bandwidth, codecs));
            continue;
        }

        if line.starts_with('#') {
            continue;
        }

        let resolved_url = resolve_segment_url(base_url, line)?;
        if let Some((bandwidth, codecs)) = pending_variant.take() {
            variants.push(HlsVariant {
                url: resolved_url,
                bandwidth,
                codecs,
            });
            continue;
        }

        if let Some(dur) = pending_duration.take() {
            if segments.len() >= MAX_SEGMENTS {
                return Err(AudioError::InvalidPlaylist(format!(
                    "playlist exceeded max segment count of {MAX_SEGMENTS}"
                )));
            }
            let index = segments.len();
            segments.push(HlsSegment {
                index,
                url: resolved_url,
                duration: dur,
                start: cumulative,
                byte_range: pending_byte_range.take(),
            });
            cumulative = cumulative.saturating_add(dur);
        }
    }

    if !saw_header {
        return Err(AudioError::InvalidPlaylist(
            "empty playlist missing #EXTM3U header".to_string(),
        ));
    }

    if !variants.is_empty() && segments.is_empty() {
        return Ok(HlsPlaylist::Master { variants });
    }

    if segments.is_empty() {
        return Err(AudioError::InvalidPlaylist(
            "playlist contains no media segments".to_string(),
        ));
    }

    Ok(HlsPlaylist::Media(HlsMediaPlaylist {
        init_segment,
        segments,
        total_duration: cumulative,
    }))
}

/// Convenience helper for parsing an in-memory `.m3u8` byte slice with default bounds.
///
/// # Errors
///
/// Returns [`AudioError`] on oversized, DRM-protected, or malformed playlists.
pub fn parse_playlist_bytes(bytes: &[u8], base_url: &Url) -> Result<HlsPlaylist, AudioError> {
    let mut cursor = Cursor::new(bytes);
    parse_playlist_reader(&mut cursor, base_url, MAX_PLAYLIST_BYTES, MAX_LINE_BYTES)
}

fn parse_byte_range(raw: &str, default_offset: u64) -> Result<ByteRange, AudioError> {
    let (len_str, offset_str) = match raw.split_once('@') {
        Some((l, o)) => (l.trim(), Some(o.trim())),
        None => (raw.trim(), None),
    };
    let length = len_str
        .parse::<u64>()
        .map_err(|_| AudioError::InvalidPlaylist(format!("invalid byte range length '{len_str}'")))?;
    let offset = match offset_str {
        Some(o) => o
            .parse::<u64>()
            .map_err(|_| AudioError::InvalidPlaylist(format!("invalid byte range offset '{o}'")))?,
        None => default_offset,
    };
    Ok(ByteRange { length, offset })
}

fn resolve_segment_url(base_url: &Url, raw: &str) -> Result<String, AudioError> {
    let joined = if raw.starts_with("http://") || raw.starts_with("https://") {
        Url::parse(raw)
    } else {
        base_url.join(raw)
    }
    .map_err(|e| AudioError::InvalidPlaylist(format!("invalid segment url '{raw}': {e}")))?;

    if !matches!(joined.scheme(), "http" | "https") {
        return Err(AudioError::InvalidPlaylist(format!(
            "disallowed segment url scheme '{}'",
            joined.scheme()
        )));
    }
    Ok(joined.to_string())
}

fn extract_quoted_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let pos = find_attr_key(attrs, &needle)?;
    let start = pos + needle.len();
    let rest = &attrs[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn extract_attr_value<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=");
    let pos = find_attr_key(attrs, &needle)?;
    let start = pos + needle.len();
    let rest = &attrs[start..];
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        return Some(&stripped[..end]);
    }
    let end = rest.find(',').unwrap_or(rest.len());
    Some(rest[..end].trim())
}

fn find_attr_key(attrs: &str, needle: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = attrs[offset..].find(needle) {
        let idx = offset + rel;
        let boundary_ok = idx == 0
            || attrs.as_bytes()[idx - 1] == b','
            || attrs.as_bytes()[idx - 1].is_ascii_whitespace();
        if boundary_ok {
            return Some(idx);
        }
        offset = idx + needle.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_base_url() -> Result<Url, url::ParseError> {
        Url::parse("https://cf-hls-media.sndcdn.com/playlist/track.m3u8")
    }

    #[test]
    fn bounded_line_enforces_exact_limit_before_accumulating() {
        // Exact limit with LF passes.
        let mut exact = Cursor::new(b"12345678\n".as_slice());
        let mut buf = Vec::new();
        let res = read_bounded_line(&mut exact, &mut buf, 8);
        assert_eq!(res, Ok(LineRead::Line { bytes_consumed: 9 }));
        assert_eq!(buf, b"12345678");

        // Exact limit without trailing newline (final EOF record) passes.
        let mut exact_eof = Cursor::new(b"12345678".as_slice());
        assert_eq!(
            read_bounded_line(&mut exact_eof, &mut buf, 8),
            Ok(LineRead::Line { bytes_consumed: 8 })
        );
        assert_eq!(read_bounded_line(&mut exact_eof, &mut buf, 8), Ok(LineRead::Eof));

        // One byte over limit fails and only reads limit + 1 bytes.
        let mut over = Cursor::new(b"123456789\n".as_slice());
        assert_eq!(
            read_bounded_line(&mut over, &mut buf, 8),
            Err(AudioError::PlaylistLineTooLong { limit: 8 })
        );
        assert_eq!(over.position(), 9);
        assert_eq!(buf.len(), 9);

        // Huge record (32 KiB) stops at 9 bytes instead of accumulating 32 KiB.
        let huge_payload = vec![b'x'; 32 * 1024];
        let mut huge = Cursor::new(huge_payload.as_slice());
        assert_eq!(
            read_bounded_line(&mut huge, &mut buf, 8),
            Err(AudioError::PlaylistLineTooLong { limit: 8 })
        );
        assert_eq!(huge.position(), 9);
        assert_eq!(buf.len(), 9);

        // Adjacent and empty records with CRLF.
        let mut adj = Cursor::new(b"abc\r\n\r\ndef\n".as_slice());
        assert!(read_bounded_line(&mut adj, &mut buf, 8).is_ok());
        assert_eq!(buf, b"abc");
        assert!(read_bounded_line(&mut adj, &mut buf, 8).is_ok());
        assert_eq!(buf, b"");
        assert!(read_bounded_line(&mut adj, &mut buf, 8).is_ok());
        assert_eq!(buf, b"def");
        assert_eq!(read_bounded_line(&mut adj, &mut buf, 8), Ok(LineRead::Eof));
    }

    #[test]
    fn parses_fmp4_ext_x_map_and_computes_seek_math() {
        let manifest = "\
#EXTM3U\r\n\
#EXT-X-VERSION:7\r\n\
#EXT-X-TARGETDURATION:10\r\n\
#EXT-X-MAP:URI=\"init/0.mp4\",BYTERANGE=\"720@0\"\r\n\
#EXTINF:10.0,\r\n\
#EXT-X-BYTERANGE:1000@720\r\n\
seg0.m4s\r\n\
#EXTINF:10.5,\r\n\
#EXT-X-BYTERANGE:1200\r\n\
seg1.m4s\r\n\
#EXTINF:4.5,\r\n\
https://cf-hls-media.sndcdn.com/abs/seg2.m4s\r\n\
#EXT-X-ENDLIST";

        let base = test_base_url();
        assert!(base.is_ok());
        let Ok(base) = base else { return };

        let parsed = parse_playlist_bytes(manifest.as_bytes(), &base);
        assert!(matches!(parsed, Ok(HlsPlaylist::Media(_))));
        let Ok(HlsPlaylist::Media(pl)) = parsed else { return };

        assert_eq!(
            pl.init_segment,
            Some(InitSegment {
                url: "https://cf-hls-media.sndcdn.com/playlist/init/0.mp4".to_string(),
                byte_range: Some(ByteRange {
                    length: 720,
                    offset: 0
                }),
            })
        );
        assert_eq!(pl.segments.len(), 3);
        assert_eq!(
            pl.segments[0].byte_range,
            Some(ByteRange {
                length: 1000,
                offset: 720
            })
        );
        assert_eq!(
            pl.segments[1].byte_range,
            Some(ByteRange {
                length: 1200,
                offset: 1720
            })
        );
        assert_eq!(
            pl.segments[2].url,
            "https://cf-hls-media.sndcdn.com/abs/seg2.m4s"
        );
        assert_eq!(pl.total_duration, Duration::from_secs(25));

        assert_eq!(
            pl.seek_target(Duration::ZERO),
            Some(HlsSeekTarget {
                segment_index: 0,
                segment_start: Duration::ZERO,
                segment_offset: Duration::ZERO,
            })
        );
        assert_eq!(
            pl.seek_target(Duration::from_secs(10)),
            Some(HlsSeekTarget {
                segment_index: 1,
                segment_start: Duration::from_secs(10),
                segment_offset: Duration::ZERO,
            })
        );
        assert_eq!(
            pl.seek_target(Duration::from_millis(14_250)),
            Some(HlsSeekTarget {
                segment_index: 1,
                segment_start: Duration::from_secs(10),
                segment_offset: Duration::from_millis(4_250),
            })
        );
        assert_eq!(
            pl.seek_target(Duration::from_secs(999)),
            Some(HlsSeekTarget {
                segment_index: 2,
                segment_start: Duration::from_millis(20_500),
                segment_offset: Duration::from_millis(4_500),
            })
        );
    }

    #[test]
    fn rejects_drm_and_oversized_playlists() {
        let Ok(base) = test_base_url() else { return };

        let method_none = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:5.0,\nseg0.mp3\n";
        assert!(matches!(
            parse_playlist_bytes(method_none.as_bytes(), &base),
            Ok(HlsPlaylist::Media(ref pl)) if pl.segments.len() == 1
        ));

        let widevine = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"\n#EXTINF:5,\na.m4s\n";
        assert!(matches!(
            parse_playlist_bytes(widevine.as_bytes(), &base),
            Err(AudioError::DrmProtected { .. })
        ));

        let sample_aes = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://key\"\n#EXTINF:5,\na.m4s\n";
        assert!(matches!(
            parse_playlist_bytes(sample_aes.as_bytes(), &base),
            Err(AudioError::DrmProtected { .. })
        ));

        let aes_128 = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://cdn.example.com/k\"\n#EXTINF:5,\na.mp3\n";
        assert!(matches!(
            parse_playlist_bytes(aes_128.as_bytes(), &base),
            Err(AudioError::DrmProtected { .. })
        ));

        let small_doc = b"#EXTM3U\n#EXTINF:5.0,\nseg0.mp3\n#EXTINF:5.0,\nseg1.mp3\n";
        let mut cursor = Cursor::new(small_doc.as_slice());
        assert!(matches!(
            parse_playlist_reader(&mut cursor, &base, 30, 64),
            Err(AudioError::PlaylistTooLarge { limit: 30 })
        ));
    }

    #[test]
    fn parses_master_playlist_and_selects_aac_highest_bandwidth() {
        let master = "\
#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.2\"\n\
low.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"opus\"\n\
opus.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS=\"mp4a.40.2\"\n\
high.m3u8\n";
        let Ok(base) = test_base_url() else { return };
        let parsed = parse_playlist_bytes(master.as_bytes(), &base);
        assert!(matches!(parsed, Ok(HlsPlaylist::Master { .. })));
        if let Ok(HlsPlaylist::Master { variants }) = parsed {
            let best = HlsPlaylist::select_best_variant(&variants);
            assert_eq!(
                best.map(|v| v.url.as_str()),
                Some("https://cf-hls-media.sndcdn.com/playlist/high.m3u8")
            );
        }
    }
}
