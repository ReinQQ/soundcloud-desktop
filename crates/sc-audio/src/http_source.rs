//! Proxy-aware progressive HTTP and HLS segment readers for `symphonia`.

use crate::error::AudioError;
use crate::m3u8::{
    parse_playlist_bytes, ByteRange, HlsMediaPlaylist, HlsPlaylist, MAX_PLAYLIST_BYTES,
};
use bytes::Bytes;
use futures::TryStreamExt;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE, USER_AGENT};
use reqwest::{Client, StatusCode};
use sc_core::{redact_credentials_in_text, SoundCloudClient, CHROME_USER_AGENT};
use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;
use symphonia::core::io::MediaSource;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

const MAX_SEGMENT_BYTES: usize = 16 * 1024 * 1024;
const PREFETCH_LOOKAHEAD: usize = 3;
const PROGRESSIVE_CHANNEL_CAP: usize = 16;
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const ALT_DIRECT_STALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_MASTER_HOPS: usize = 2;

/// Shared failure latch written by async fetchers and inspected by the decoder thread.
#[derive(Clone, Default)]
pub struct FetchLatch {
    expired_status: Arc<AtomicU16>,
    cancelled: Arc<AtomicBool>,
}

impl FetchLatch {
    /// Creates a cleared latch.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a CDN expiration status (`403`, `404`, `410`).
    pub fn set_expired(&self, status: u16) {
        self.expired_status.store(status, Ordering::Release);
    }

    /// Marks the fetch as cancelled.
    pub fn set_cancelled(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Converts a latched failure into an [`AudioError`], if any was recorded.
    #[must_use]
    pub fn take_error(&self) -> Option<AudioError> {
        let code = self.expired_status.load(Ordering::Acquire);
        if code != 0 {
            return Some(AudioError::StreamUrlExpired { status: code });
        }
        if self.cancelled.load(Ordering::Acquire) {
            return Some(AudioError::Cancelled);
        }
        None
    }
}

fn is_expired_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::GONE
    )
}

async fn read_bounded_http_body(
    resp: reqwest::Response,
    max_bytes: usize,
    is_playlist: bool,
) -> Result<Bytes, AudioError> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(if is_playlist {
            AudioError::PlaylistTooLarge { limit: max_bytes }
        } else {
            AudioError::SegmentTooLarge { limit: max_bytes }
        });
    }
    let cap = resp
        .content_length()
        .and_then(|l| usize::try_from(l).ok())
        .map_or(0, |l| l.min(max_bytes).min(64 * 1024));
    let mut out = Vec::with_capacity(cap);
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|e| AudioError::Network(redact_credentials_in_text(&e.to_string())))?
    {
        let next_len = out.len().checked_add(chunk.len()).ok_or(if is_playlist {
            AudioError::PlaylistTooLarge { limit: max_bytes }
        } else {
            AudioError::SegmentTooLarge { limit: max_bytes }
        })?;
        if next_len > max_bytes {
            return Err(if is_playlist {
                AudioError::PlaylistTooLarge { limit: max_bytes }
            } else {
                AudioError::SegmentTooLarge { limit: max_bytes }
            });
        }
        out.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(out))
}

fn apply_byte_range(req: reqwest::RequestBuilder, range: Option<ByteRange>) -> reqwest::RequestBuilder {
    match range {
        Some(r) if r.length > 0 => {
            let end = r.offset.saturating_add(r.length - 1);
            req.header(RANGE, format!("bytes={}-{}", r.offset, end))
        }
        _ => req,
    }
}

async fn fetch_bytes_checked(
    client: &Client,
    url: &str,
    range: Option<ByteRange>,
    max_bytes: usize,
    is_playlist: bool,
    cancel: &CancellationToken,
) -> Result<Bytes, AudioError> {
    let req = apply_byte_range(
        client
            .get(url)
            .header(USER_AGENT, CHROME_USER_AGENT)
            .timeout(HTTP_TIMEOUT),
        range,
    );

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(AudioError::Cancelled),
        res = req.send() => res.map_err(|e| AudioError::Network(redact_credentials_in_text(&e.to_string())))?,
    };

    let status = resp.status();
    if status == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(AudioError::ProxyAuthRequired);
    }
    if is_expired_status(status) {
        return Err(AudioError::StreamUrlExpired {
            status: status.as_u16(),
        });
    }
    if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
        return Err(AudioError::Http {
            status: status.as_u16(),
            message: "media fetch failed".to_string(),
        });
    }

    tokio::select! {
        _ = cancel.cancelled() => Err(AudioError::Cancelled),
        body = read_bounded_http_body(resp, max_bytes, is_playlist) => body,
    }
}

/// Fetches and parses an HLS playlist (resolving up to two master-playlist hops).
///
/// # Errors
///
/// Returns [`AudioError`] on cancellation, expired CDN URL, DRM markers, oversized records,
/// or malformed playlist syntax.
pub async fn fetch_hls_media_playlist(
    client: &Client,
    playlist_url: &str,
    cancel: &CancellationToken,
) -> Result<HlsMediaPlaylist, AudioError> {
    let mut current_url = playlist_url.to_string();

    for _ in 0..=MAX_MASTER_HOPS {
        let base_url = Url::parse(&current_url)
            .map_err(|e| AudioError::InvalidPlaylist(format!("invalid playlist url: {e}")))?;
        let bytes = fetch_bytes_checked(
            client,
            &current_url,
            None,
            MAX_PLAYLIST_BYTES,
            true,
            cancel,
        )
        .await?;

        match parse_playlist_bytes(&bytes, &base_url)? {
            HlsPlaylist::Media(media) => return Ok(media),
            HlsPlaylist::Master { variants } => {
                let best = HlsPlaylist::select_best_variant(&variants).ok_or_else(|| {
                    AudioError::InvalidPlaylist("master playlist has no variants".to_string())
                })?;
                current_url = best.url.clone();
            }
        }
    }

    Err(AudioError::InvalidPlaylist(
        "exceeded maximum master playlist redirects".to_string(),
    ))
}

/// Fetches the `#EXT-X-MAP` initialization segment when present.
///
/// # Errors
///
/// Returns [`AudioError`] on cancellation, CDN expiry, HTTP error, or segment overflow.
pub async fn fetch_hls_init_segment(
    client: &Client,
    playlist: &HlsMediaPlaylist,
    cancel: &CancellationToken,
) -> Result<Option<Bytes>, AudioError> {
    let Some(ref init) = playlist.init_segment else {
        return Ok(None);
    };
    let bytes = fetch_bytes_checked(
        client,
        &init.url,
        init.byte_range,
        MAX_SEGMENT_BYTES,
        false,
        cancel,
    )
    .await?;
    Ok(Some(bytes))
}

/// Maximum bytes buffered in memory for a matched `yt-dlp` fallback `m4a`/`mp3` track (32 MiB).
pub const MAX_ALT_AUDIO_BYTES: usize = 32 * 1024 * 1024;

/// Bounded in-memory seekable [`MediaSource`] for matched `yt-dlp` fallback audio streams.
///
/// Prevents redundant second HTTP requests (and YouTube CDN re-open throttles / `HTTP 416` on EOF
/// probes) when `symphonia`'s `isomp4` demuxer scans to the end of an `m4a` file and seeks back to 0.
pub struct AltBufferedSource {
    cursor: io::Cursor<Bytes>,
}

impl AltBufferedSource {
    /// Wraps already-downloaded bounded audio bytes (e.g. from `yt-dlp -o -`) as a seekable source.
    #[must_use]
    pub fn from_bytes(bytes: Bytes) -> Self {
        Self {
            cursor: io::Cursor::new(bytes),
        }
    }

    /// Returns a cheap `O(1)` cloned [`Bytes`] handle to the underlying buffered audio.
    #[must_use]
    pub fn shared_bytes(&self) -> Bytes {
        self.cursor.get_ref().clone()
    }

    /// Downloads an `AltM4a`/`mp3` fallback stream into memory through the active proxy client.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError`] on cancellation, proxy/HTTP error, expired CDN URL (`403`/`404`/`410`),
    /// or when the stream exceeds [`MAX_ALT_AUDIO_BYTES`].
    pub async fn fetch(
        sc_client: &SoundCloudClient,
        url: &str,
        extra_headers: &[(String, String)],
        cancel: CancellationToken,
        latch: FetchLatch,
    ) -> Result<Self, AudioError> {
        let client = sc_client
            .build_http1_client()
            .map_err(|e| AudioError::Network(redact_credentials_in_text(&e.to_string())))?;
        let mut req = client.get(url).timeout(HTTP_TIMEOUT);
        let mut has_ua = false;
        let mut hdr_names: Vec<&str> = Vec::new();
        for (k, v) in extra_headers {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(v),
            ) {
                if name == USER_AGENT {
                    has_ua = true;
                }
                hdr_names.push(k.as_str());
                req = req.header(name, val);
            }
        }
        if !has_ua {
            req = req.header(USER_AGENT, CHROME_USER_AGENT);
        }
        req = req
            .header(RANGE, "bytes=0-")
            .header(reqwest::header::CONNECTION, "close");

        let t0 = std::time::Instant::now();
        tracing::debug!(headers = ?hdr_names, "fetching buffered alt audio stream");
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(AudioError::Cancelled),
            res = tokio::time::timeout(ALT_DIRECT_STALL_TIMEOUT, req.send()) => {
                match res {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => {
                        return Err(AudioError::Network(redact_credentials_in_text(&e.to_string())));
                    }
                    Err(_) => {
                        return Err(AudioError::Network(
                            "direct alt audio response timed out".to_string(),
                        ));
                    }
                }
            }
        };
        let status = resp.status();
        tracing::debug!(
            status = status.as_u16(),
            http_version = ?resp.version(),
            content_length = ?resp.content_length(),
            elapsed_ms = t0.elapsed().as_millis() as u64,
            "alt audio response"
        );

        if status == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return Err(AudioError::ProxyAuthRequired);
        }
        if is_expired_status(status) {
            latch.set_expired(status.as_u16());
            return Err(AudioError::StreamUrlExpired {
                status: status.as_u16(),
            });
        }
        if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
            return Err(AudioError::Http {
                status: status.as_u16(),
                message: "alt audio fetch failed".to_string(),
            });
        }
        if let Some(cl) = resp.content_length()
            && cl > MAX_ALT_AUDIO_BYTES as u64
        {
            return Err(AudioError::Http {
                status: 413,
                message: "alt audio exceeds size limit".to_string(),
            });
        }

        let mut buf = Vec::new();
        let mut last_log = std::time::Instant::now();
        let mut stream = resp.bytes_stream();
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => return Err(AudioError::Cancelled),
                item = tokio::time::timeout(ALT_DIRECT_STALL_TIMEOUT, stream.try_next()) => item,
            };
            match next {
                Ok(Ok(Some(chunk))) => {
                    let next_len = buf.len().checked_add(chunk.len()).ok_or_else(|| {
                        AudioError::Http {
                            status: 413,
                            message: "alt audio size overflow".to_string(),
                        }
                    })?;
                    if next_len > MAX_ALT_AUDIO_BYTES {
                        return Err(AudioError::Http {
                            status: 413,
                            message: "alt audio exceeds size limit".to_string(),
                        });
                    }
                    buf.extend_from_slice(&chunk);
                    if last_log.elapsed() >= Duration::from_secs(1) {
                        last_log = std::time::Instant::now();
                        tracing::debug!(
                            bytes = buf.len(),
                            elapsed_ms = t0.elapsed().as_millis() as u64,
                            "alt audio download progress"
                        );
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    return Err(AudioError::Network(redact_credentials_in_text(&e.to_string())));
                }
                Err(_) => {
                    return Err(AudioError::Network(
                        "direct alt audio stream stalled".to_string(),
                    ));
                }
            }
        }
        tracing::info!(
            bytes = buf.len(),
            elapsed_ms = t0.elapsed().as_millis() as u64,
            "buffered alt audio stream ready"
        );
        Ok(Self {
            cursor: io::Cursor::new(Bytes::from(buf)),
        })
    }
}

impl Read for AltBufferedSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.cursor.read(buf)
    }
}

impl Seek for AltBufferedSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.cursor.seek(pos)
    }
}

impl MediaSource for AltBufferedSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.cursor.get_ref().len() as u64)
    }
}

/// Progressive range-capable HTTP reader implementing `symphonia`'s [`MediaSource`].
pub struct ProgressiveSource {
    rt: Handle,
    sc_client: SoundCloudClient,
    url: String,
    extra_headers: Vec<(String, String)>,
    cancel: CancellationToken,
    latch: FetchLatch,
    active_range_cancel: CancellationToken,
    rx: mpsc::Receiver<Result<Bytes, AudioError>>,
    current_chunk: Bytes,
    chunk_cursor: usize,
    pos: u64,
    total_len: Option<u64>,
    seekable: bool,
}

impl ProgressiveSource {
    /// Opens a progressive MP3 HTTP stream beginning at byte offset 0.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError`] if the initial HTTP connection fails, expires, or is cancelled.
    pub async fn open(
        rt: Handle,
        sc_client: SoundCloudClient,
        url: String,
        cancel: CancellationToken,
        latch: FetchLatch,
    ) -> Result<Self, AudioError> {
        Self::open_with_headers(rt, sc_client, url, Vec::new(), cancel, latch).await
    }

    /// Opens a progressive HTTP stream with optional extra headers (e.g., from `yt-dlp`).
    ///
    /// # Errors
    ///
    /// Returns [`AudioError`] if the initial HTTP connection fails, expires, or is cancelled.
    pub async fn open_with_headers(
        rt: Handle,
        sc_client: SoundCloudClient,
        url: String,
        extra_headers: Vec<(String, String)>,
        cancel: CancellationToken,
        latch: FetchLatch,
    ) -> Result<Self, AudioError> {
        let client = sc_client.http_client().await;
        let range_cancel = cancel.child_token();
        let (rx, total_len, seekable) = spawn_range_stream(
            &client,
            &url,
            &extra_headers,
            0,
            range_cancel.clone(),
            latch.clone(),
        )
        .await?;
        tracing::debug!(total_len = ?total_len, seekable, extra_hdrs = extra_headers.len(), "progressive stream opened");
        Ok(Self {
            rt,
            sc_client,
            url,
            extra_headers,
            cancel,
            latch,
            active_range_cancel: range_cancel,
            rx,
            current_chunk: Bytes::new(),
            chunk_cursor: 0,
            pos: 0,
            total_len,
            seekable,
        })
    }

    fn restart_at(&mut self, offset: u64) -> io::Result<()> {
        tracing::debug!(from = self.pos, to = offset, total_len = ?self.total_len, "progressive stream seek restart");
        self.active_range_cancel.cancel();
        let next_cancel = self.cancel.child_token();
        let sc_client = self.sc_client.clone();
        let res = self.rt.block_on(async {
            let client = sc_client.http_client().await;
            spawn_range_stream(
                &client,
                &self.url,
                &self.extra_headers,
                offset,
                next_cancel.clone(),
                self.latch.clone(),
            )
            .await
        });
        match res {
            Ok((rx, total_len, seekable)) => {
                self.active_range_cancel = next_cancel;
                self.rx = rx;
                self.current_chunk = Bytes::new();
                self.chunk_cursor = 0;
                self.pos = offset;
                if total_len.is_some() {
                    self.total_len = total_len;
                }
                self.seekable = seekable;
                Ok(())
            }
            Err(AudioError::Cancelled) => {
                self.latch.set_cancelled();
                Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
            }
            Err(AudioError::StreamUrlExpired { status }) => {
                self.latch.set_expired(status);
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("stream url expired (http {status})"),
                ))
            }
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    }
}

impl Drop for ProgressiveSource {
    fn drop(&mut self) {
        self.active_range_cancel.cancel();
    }
}

async fn spawn_range_stream(
    client: &Client,
    url: &str,
    extra_headers: &[(String, String)],
    offset: u64,
    cancel: CancellationToken,
    latch: FetchLatch,
) -> Result<(mpsc::Receiver<Result<Bytes, AudioError>>, Option<u64>, bool), AudioError> {
    let mut req = client.get(url).timeout(HTTP_TIMEOUT);
    let mut has_ua = false;
    let mut hdr_names: Vec<&str> = Vec::new();
    for (k, v) in extra_headers {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            if name == USER_AGENT {
                has_ua = true;
            }
            hdr_names.push(k.as_str());
            req = req.header(name, val);
        }
    }
    if !has_ua {
        req = req.header(USER_AGENT, CHROME_USER_AGENT);
    }
    if offset > 0 {
        req = req.header(RANGE, format!("bytes={offset}-"));
    }
    let t0 = std::time::Instant::now();
    tracing::debug!(offset, headers = ?hdr_names, "sending progressive range request");

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(AudioError::Cancelled),
        res = req.send() => res.map_err(|e| AudioError::Network(redact_credentials_in_text(&e.to_string())))?,
    };

    let status = resp.status();
    tracing::debug!(offset, status = status.as_u16(), elapsed_ms = t0.elapsed().as_millis() as u64, "progressive range response");
    if status == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(AudioError::ProxyAuthRequired);
    }
    if is_expired_status(status) {
        latch.set_expired(status.as_u16());
        return Err(AudioError::StreamUrlExpired {
            status: status.as_u16(),
        });
    }
    if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
        return Err(AudioError::Http {
            status: status.as_u16(),
            message: "progressive stream request failed".to_string(),
        });
    }

    let accept_ranges = status == StatusCode::PARTIAL_CONTENT
        || resp
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));

    let total_len = if status == StatusCode::PARTIAL_CONTENT {
        resp.headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total)
    } else {
        resp.headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .map(|len| len.saturating_add(offset))
    };

    let mut skip_bytes = if offset > 0 && status == StatusCode::OK {
        offset
    } else {
        0
    };

    let (tx, rx) = mpsc::channel(PROGRESSIVE_CHANNEL_CAP);
    let mut stream = resp.bytes_stream();
    tokio::spawn(async move {
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => break,
                chunk = stream.try_next() => chunk,
            };
            match next {
                Ok(Some(mut chunk)) => {
                    if skip_bytes > 0 {
                        if skip_bytes >= chunk.len() as u64 {
                            skip_bytes -= chunk.len() as u64;
                            continue;
                        }
                        let drop_n = skip_bytes as usize;
                        skip_bytes = 0;
                        chunk = chunk.slice(drop_n..);
                    }
                    if !chunk.is_empty() && tx.send(Ok(chunk)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let msg = redact_credentials_in_text(&e.to_string());
                    let _ = tx.send(Err(AudioError::Network(msg))).await;
                    break;
                }
            }
        }
    });

    Ok((rx, total_len, accept_ranges || total_len.is_some()))
}

fn parse_content_range_total(header: &str) -> Option<u64> {
    let (_, total) = header.split_once('/')?;
    if total.trim() == "*" {
        return None;
    }
    total.trim().parse::<u64>().ok()
}

impl Read for ProgressiveSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            self.latch.set_cancelled();
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }

        while self.chunk_cursor >= self.current_chunk.len() {
            match self.rt.block_on(async {
                tokio::select! {
                    _ = self.cancel.cancelled() => None,
                    item = self.rx.recv() => Some(item),
                }
            }) {
                None => {
                    self.latch.set_cancelled();
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                Some(Some(Ok(chunk))) => {
                    self.current_chunk = chunk;
                    self.chunk_cursor = 0;
                }
                Some(Some(Err(AudioError::StreamUrlExpired { status }))) => {
                    self.latch.set_expired(status);
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("stream url expired (http {status})"),
                    ));
                }
                Some(Some(Err(e))) => {
                    return Err(io::Error::other(e.to_string()));
                }
                Some(None) => return Ok(0),
            }
        }

        let remaining = &self.current_chunk[self.chunk_cursor..];
        let to_copy = remaining.len().min(buf.len());
        buf[..to_copy].copy_from_slice(&remaining[..to_copy]);
        self.chunk_cursor += to_copy;
        self.pos = self.pos.saturating_add(to_copy as u64);
        Ok(to_copy)
    }
}

impl Seek for ProgressiveSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(delta) => {
                if delta >= 0 {
                    self.pos.saturating_add(delta as u64)
                } else {
                    self.pos.saturating_sub(delta.unsigned_abs())
                }
            }
            SeekFrom::End(delta) => {
                let total = self.total_len.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "unknown stream length")
                })?;
                if delta >= 0 {
                    total.saturating_add(delta as u64)
                } else {
                    total.saturating_sub(delta.unsigned_abs())
                }
            }
        };

        if let Some(total) = self.total_len
            && target >= total
        {
            // Seeking to or past EOF must not emit `Range: bytes=<total>-` (RFC 9110 -> HTTP 416).
            self.active_range_cancel.cancel();
            let (_, eof_rx) = mpsc::channel(1);
            self.rx = eof_rx;
            self.current_chunk = Bytes::new();
            self.chunk_cursor = 0;
            self.pos = total;
            return Ok(total);
        }

        let chunk_start = self.pos.saturating_sub(self.chunk_cursor as u64);
        let chunk_end = chunk_start.saturating_add(self.current_chunk.len() as u64);
        if target >= chunk_start && target <= chunk_end && !self.current_chunk.is_empty() {
            self.chunk_cursor = (target - chunk_start) as usize;
            self.pos = target;
            return Ok(self.pos);
        }

        if target == self.pos {
            return Ok(self.pos);
        }

        self.restart_at(target)?;
        Ok(self.pos)
    }
}

impl MediaSource for ProgressiveSource {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len
    }
}

/// Non-seekable streaming HLS source with bounded 3-segment lookahead prefetch.
pub struct HlsSegmentStream {
    rt: Handle,
    cancel: CancellationToken,
    task_cancel: CancellationToken,
    latch: FetchLatch,
    rx: mpsc::Receiver<Result<Bytes, AudioError>>,
    current: Bytes,
    cursor: usize,
    prefetch_task: Option<JoinHandle<()>>,
}

impl HlsSegmentStream {
    /// Starts streaming `playlist` from `start_segment_index`, prepending `init_segment` bytes
    /// (for fMP4/AAC) before the first media segment.
    ///
    /// Fetches the active `reqwest::Client` handle from `sc_client` before each segment so
    /// hot proxy rebuilds take effect immediately without stale pre-save clients.
    #[must_use]
    pub fn start(
        rt: Handle,
        sc_client: SoundCloudClient,
        playlist: HlsMediaPlaylist,
        init_segment: Option<Bytes>,
        start_segment_index: usize,
        cancel: CancellationToken,
        latch: FetchLatch,
    ) -> Self {
        let (tx, rx) = mpsc::channel(PREFETCH_LOOKAHEAD);
        let task_cancel = cancel.child_token();
        let worker_cancel = task_cancel.clone();
        let task_latch = latch.clone();

        let prefetch_task = rt.spawn(async move {
            let task_cancel = worker_cancel;
            if let Some(init) = init_segment
                && !init.is_empty()
                && tx.send(Ok(init)).await.is_err()
            {
                return;
            }

            let mut inflight: VecDeque<JoinHandle<Result<Bytes, AudioError>>> =
                VecDeque::with_capacity(PREFETCH_LOOKAHEAD);
            let mut next_idx = start_segment_index;

            loop {
                while inflight.len() < PREFETCH_LOOKAHEAD && next_idx < playlist.segments.len() {
                    if task_cancel.is_cancelled() {
                        for h in inflight.drain(..) {
                            h.abort();
                        }
                        return;
                    }
                    let seg = playlist.segments[next_idx].clone();
                    let seg_client = sc_client.http_client().await;
                    let seg_cancel = task_cancel.child_token();
                    inflight.push_back(tokio::spawn(async move {
                        fetch_bytes_checked(
                            &seg_client,
                            &seg.url,
                            seg.byte_range,
                            MAX_SEGMENT_BYTES,
                            false,
                            &seg_cancel,
                        )
                        .await
                    }));
                    next_idx += 1;
                }

                let Some(mut front) = inflight.pop_front() else {
                    break;
                };
                let seg_res = tokio::select! {
                    _ = task_cancel.cancelled() => {
                        front.abort();
                        for h in inflight.drain(..) {
                            h.abort();
                        }
                        return;
                    }
                    joined = &mut front => match joined {
                        Ok(r) => r,
                        Err(_) => Err(AudioError::Cancelled),
                    },
                };

                match seg_res {
                    Ok(bytes) => {
                        if tx.send(Ok(bytes)).await.is_err() {
                            for h in inflight.drain(..) {
                                h.abort();
                            }
                            return;
                        }
                    }
                    Err(AudioError::StreamUrlExpired { status }) => {
                        task_latch.set_expired(status);
                        let _ = tx.send(Err(AudioError::StreamUrlExpired { status })).await;
                        for h in inflight.drain(..) {
                            h.abort();
                        }
                        return;
                    }
                    Err(AudioError::Cancelled) => {
                        task_latch.set_cancelled();
                        for h in inflight.drain(..) {
                            h.abort();
                        }
                        return;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        for h in inflight.drain(..) {
                            h.abort();
                        }
                        return;
                    }
                }
            }
        });

        Self {
            rt,
            cancel,
            task_cancel,
            latch,
            rx,
            current: Bytes::new(),
            cursor: 0,
            prefetch_task: Some(prefetch_task),
        }
    }
}

impl Drop for HlsSegmentStream {
    fn drop(&mut self) {
        self.task_cancel.cancel();
        if let Some(task) = self.prefetch_task.take() {
            task.abort();
        }
    }
}

impl Read for HlsSegmentStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            self.latch.set_cancelled();
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }

        while self.cursor >= self.current.len() {
            match self.rt.block_on(async {
                tokio::select! {
                    _ = self.cancel.cancelled() => None,
                    item = self.rx.recv() => Some(item),
                }
            }) {
                None => {
                    self.latch.set_cancelled();
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                Some(Some(Ok(bytes))) => {
                    self.current = bytes;
                    self.cursor = 0;
                }
                Some(Some(Err(AudioError::StreamUrlExpired { status }))) => {
                    self.latch.set_expired(status);
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("hls segment expired (http {status})"),
                    ));
                }
                Some(Some(Err(AudioError::Cancelled))) => {
                    self.latch.set_cancelled();
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                Some(Some(Err(e))) => {
                    return Err(io::Error::other(e.to_string()));
                }
                Some(None) => return Ok(0),
            }
        }

        let rem = &self.current[self.cursor..];
        let to_copy = rem.len().min(buf.len());
        buf[..to_copy].copy_from_slice(&rem[..to_copy]);
        self.cursor += to_copy;
        Ok(to_copy)
    }
}

impl Seek for HlsSegmentStream {
    fn seek(&mut self, _pos: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "hls segment stream is not directly seekable",
        ))
    }
}

impl MediaSource for HlsSegmentStream {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_range_totals() {
        assert_eq!(parse_content_range_total("bytes 0-1023/4096"), Some(4096));
        assert_eq!(parse_content_range_total("bytes 0-1023/*"), None);
        assert_eq!(parse_content_range_total("invalid"), None);
    }

    #[test]
    fn fetch_latch_prioritizes_expiry_over_cancel() {
        let latch = FetchLatch::new();
        latch.set_cancelled();
        latch.set_expired(403);
        assert_eq!(
            latch.take_error(),
            Some(AudioError::StreamUrlExpired { status: 403 })
        );
    }
}
