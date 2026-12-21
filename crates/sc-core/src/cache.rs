//! Bounded in-memory LRU and auto-pruning disk cache for artwork images and waveforms.

use crate::error::ScError;
use crate::settings::redact_credentials_in_text;
use crate::soundcloud::{
    is_allowed_media_host, normalize_waveform_url, read_response_bytes_bounded, SoundCloudClient,
    MAX_WAVEFORM_RESPONSE_BYTES,
};
use bytes::Bytes;
use lru::LruCache;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// Default maximum total size for the disk cache (150 MiB).
pub const DEFAULT_MAX_DISK_BYTES: u64 = 150 * 1024 * 1024;
/// Default maximum in-memory image cache size (32 MiB).
pub const DEFAULT_MAX_MEM_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Default maximum in-memory waveform cache size (4 MiB).
pub const DEFAULT_MAX_MEM_WAVEFORM_BYTES: usize = 4 * 1024 * 1024;
/// Maximum permitted size for a single downloaded artwork image (10 MiB).
pub const MAX_IMAGE_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

const PRUNE_TARGET_RATIO_NUM: u64 = 85;
const PRUNE_TARGET_RATIO_DEN: u64 = 100;
const IMAGE_FETCH_TIMEOUT: Duration = Duration::from_secs(15);

static CACHE_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct WeightedLru<V> {
    lru: LruCache<String, (V, usize)>,
    total_bytes: usize,
    max_bytes: usize,
}

impl<V: Clone> WeightedLru<V> {
    fn new(max_bytes: usize, max_entries: usize) -> Self {
        let cap = NonZeroUsize::new(max_entries.max(1)).unwrap_or(NonZeroUsize::MIN);
        Self {
            lru: LruCache::new(cap),
            total_bytes: 0,
            max_bytes,
        }
    }

    fn get(&mut self, key: &str) -> Option<V> {
        self.lru.get(key).map(|(v, _)| v.clone())
    }

    fn insert(&mut self, key: String, value: V, weight: usize) {
        if self.max_bytes == 0 || weight > self.max_bytes {
            return;
        }
        if let Some((_, old_weight)) = self.lru.pop(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old_weight);
        }
        while self.total_bytes.saturating_add(weight) > self.max_bytes {
            match self.lru.pop_lru() {
                Some((_, (_, evicted_weight))) => {
                    self.total_bytes = self.total_bytes.saturating_sub(evicted_weight);
                }
                None => break,
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(weight);
        if let Some((_, (_, displaced_weight))) = self.lru.push(key, (value, weight)) {
            self.total_bytes = self.total_bytes.saturating_sub(displaced_weight);
        }
    }

    fn clear(&mut self) {
        self.lru.clear();
        self.total_bytes = 0;
    }
}

/// Disk space breakdown across cached artwork, waveforms, and custom theme assets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheUsage {
    /// Bytes used by cached artwork images (`cache/images`).
    pub images_bytes: u64,
    /// Bytes used by cached waveform peaks (`cache/waveforms`).
    pub waveforms_bytes: u64,
    /// Bytes used by cached or custom theme assets (`cache/themes` and sibling `themes/`).
    pub theme_assets_bytes: u64,
    /// Total number of cached files across all categories.
    pub file_count: usize,
}

impl CacheUsage {
    /// Returns the combined disk usage across artwork, waveforms, and theme assets.
    #[must_use]
    pub const fn total_bytes(&self) -> u64 {
        self.images_bytes
            .saturating_add(self.waveforms_bytes)
            .saturating_add(self.theme_assets_bytes)
    }
}

/// Calculates disk usage across `cache_dir/images`, `cache_dir/waveforms`, `cache_dir/themes`,
/// and an optional sibling `custom_themes_dir` without touching `settings.json` or `yt-dlp.exe`.
#[must_use]
pub fn calculate_cache_usage(cache_dir: &Path, custom_themes_dir: Option<&Path>) -> CacheUsage {
    let (images_bytes, images_files) = dir_bytes_and_count(&cache_dir.join("images"));
    let (waveforms_bytes, waveforms_files) = dir_bytes_and_count(&cache_dir.join("waveforms"));
    let (cache_themes_bytes, cache_themes_files) = dir_bytes_and_count(&cache_dir.join("themes"));
    let (custom_themes_bytes, custom_themes_files) = custom_themes_dir
        .filter(|d| *d != cache_dir.join("themes"))
        .map(dir_bytes_and_count)
        .unwrap_or((0, 0));

    CacheUsage {
        images_bytes,
        waveforms_bytes,
        theme_assets_bytes: cache_themes_bytes.saturating_add(custom_themes_bytes),
        file_count: images_files
            .saturating_add(waveforms_files)
            .saturating_add(cache_themes_files)
            .saturating_add(custom_themes_files),
    }
}

fn dir_bytes_and_count(dir: &Path) -> (u64, usize) {
    let mut files = Vec::new();
    if collect_cache_files(dir, &mut files).is_err() {
        return (0, 0);
    }
    let bytes = files.iter().fold(0_u64, |acc, (_, len, _)| acc.saturating_add(*len));
    (bytes, files.len())
}

fn remove_files_in_dir(dir: &Path) {
    let mut files = Vec::new();
    if collect_cache_files(dir, &mut files).is_err() {
        return;
    }
    for (path, _, _) in files {
        let _ = fs::remove_file(path);
    }
}

/// Configuration for [`MediaCache`].
#[derive(Debug, Clone)]
pub struct MediaCacheConfig {
    /// Root directory where `images/` and `waveforms/` subdirectories are stored.
    pub disk_dir: PathBuf,
    /// Maximum combined size on disk in bytes before oldest entries are pruned.
    pub max_disk_bytes: u64,
    /// Maximum in-memory image bytes.
    pub max_mem_image_bytes: usize,
    /// Maximum in-memory waveform bytes.
    pub max_mem_waveform_bytes: usize,
}

impl MediaCacheConfig {
    /// Builds a configuration rooted at `app_local_data_dir/cache` with default limits.
    #[must_use]
    pub fn with_root(app_local_data_dir: PathBuf) -> Self {
        Self {
            disk_dir: app_local_data_dir.join("cache"),
            max_disk_bytes: DEFAULT_MAX_DISK_BYTES,
            max_mem_image_bytes: DEFAULT_MAX_MEM_IMAGE_BYTES,
            max_mem_waveform_bytes: DEFAULT_MAX_MEM_WAVEFORM_BYTES,
        }
    }
}

/// Bounded async cache for artwork images and normalized waveform peaks.
pub struct MediaCache {
    images_dir: PathBuf,
    waveforms_dir: PathBuf,
    disk_dir: PathBuf,
    max_disk_bytes: u64,
    image_mem: Mutex<WeightedLru<Bytes>>,
    waveform_mem: Mutex<WeightedLru<Vec<f32>>>,
}

impl MediaCache {
    /// Creates a new [`MediaCache`] backed by the provided [`MediaCacheConfig`].
    #[must_use]
    pub fn new(config: MediaCacheConfig) -> Self {
        let images_dir = config.disk_dir.join("images");
        let waveforms_dir = config.disk_dir.join("waveforms");
        Self {
            images_dir,
            waveforms_dir,
            disk_dir: config.disk_dir,
            max_disk_bytes: config.max_disk_bytes,
            image_mem: Mutex::new(WeightedLru::new(config.max_mem_image_bytes, 512)),
            waveform_mem: Mutex::new(WeightedLru::new(config.max_mem_waveform_bytes, 512)),
        }
    }

    /// Returns the root cache directory on disk.
    #[must_use]
    pub fn disk_dir(&self) -> &Path {
        &self.disk_dir
    }

    /// Computes disk usage across clearable caches (`cache/images`, `cache/waveforms`, and
    /// `cache/themes` blur/thumbnail caches) asynchronously without counting user-uploaded
    /// custom backgrounds in sibling `themes/`.
    pub async fn calculate_usage(&self) -> CacheUsage {
        let disk_dir = self.disk_dir.clone();
        tokio::task::spawn_blocking(move || calculate_cache_usage(&disk_dir, None))
            .await
            .unwrap_or_default()
    }

    /// Clears in-memory and on-disk artwork, waveform, and regenerated theme blur/thumbnail
    /// caches (`cache/themes/`) while strictly preserving `settings.json`, `bin/yt-dlp.exe`,
    /// log files, and user-uploaded custom theme backgrounds in `%LOCALAPPDATA%\...\themes\`.
    ///
    /// # Errors
    ///
    /// Returns [`ScError::Io`] if the blocking cleanup task fails to join.
    pub async fn clear_all(&self) -> Result<CacheUsage, ScError> {
        if let Ok(mut guard) = self.image_mem.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.waveform_mem.lock() {
            guard.clear();
        }

        let images_dir = self.images_dir.clone();
        let waveforms_dir = self.waveforms_dir.clone();
        let cache_themes_dir = self.disk_dir.join("themes");
        let disk_dir = self.disk_dir.clone();

        tokio::task::spawn_blocking(move || {
            remove_files_in_dir(&images_dir);
            remove_files_in_dir(&waveforms_dir);
            remove_files_in_dir(&cache_themes_dir);
            calculate_cache_usage(&disk_dir, None)
        })
        .await
        .map_err(|e| ScError::Io(format!("cache clear task failed: {e}")))
    }

    /// Fetches artwork image bytes using memory cache, disk cache, and `sc_client`'s HTTP client.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if the URL is invalid or disallowed, the download fails, or the
    /// payload exceeds [`MAX_IMAGE_RESPONSE_BYTES`].
    pub async fn get_or_fetch_image(
        &self,
        sc_client: &SoundCloudClient,
        url: &str,
    ) -> Result<Bytes, ScError> {
        let trimmed = url.trim();
        let parsed = validate_fetch_url(trimmed)?;
        let key = hash_url(parsed.as_str());

        if let Ok(mut guard) = self.image_mem.lock()
            && let Some(bytes) = guard.get(&key)
        {
            return Ok(bytes);
        }

        let disk_path = self.images_dir.join(format!("{key}.bin"));
        if let Some(bytes) = read_disk_file(disk_path.clone()).await {
            let b = Bytes::from(bytes);
            if let Ok(mut guard) = self.image_mem.lock() {
                guard.insert(key, b.clone(), b.len());
            }
            return Ok(b);
        }

        let http = sc_client.http_client().await;
        let resp = http
            .get(parsed)
            .timeout(IMAGE_FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                ScError::Network(redact_credentials_in_text(&e.to_string()))
            })?;
        let status = resp.status();
        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return Err(ScError::ProxyAuthRequired(
                "image fetch rejected by proxy (http 407)".to_string(),
            ));
        }
        if !status.is_success() {
            return Err(ScError::Http {
                status: status.as_u16(),
                message: "image fetch failed".to_string(),
            });
        }

        let raw = read_response_bytes_bounded(resp, MAX_IMAGE_RESPONSE_BYTES).await?;
        let bytes = Bytes::from(raw);
        if let Ok(mut guard) = self.image_mem.lock() {
            guard.insert(key, bytes.clone(), bytes.len());
        }

        let root = self.disk_dir.clone();
        let max_disk = self.max_disk_bytes;
        let payload = bytes.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(e) = write_disk_atomic(&disk_path, &payload) {
                tracing::debug!(error = %e, "failed to persist cached image");
                return;
            }
            if let Err(e) = prune_dir_to_budget(&root, max_disk) {
                tracing::debug!(error = %e, "failed to prune disk cache");
            }
        })
        .await;

        Ok(bytes)
    }

    /// Fetches and normalizes a SoundCloud waveform JSON (`0.0..=1.0` peaks) via cache and proxy.
    ///
    /// # Errors
    ///
    /// Returns [`ScError`] if the URL is invalid, the fetch fails, or the waveform JSON is malformed.
    pub async fn get_or_fetch_waveform(
        &self,
        sc_client: &SoundCloudClient,
        waveform_url: &str,
    ) -> Result<Vec<f32>, ScError> {
        let trimmed = waveform_url.trim();
        let normalized_url = normalize_waveform_url(trimmed)?;
        let key = hash_url(&normalized_url);

        if let Ok(mut guard) = self.waveform_mem.lock()
            && let Some(peaks) = guard.get(&key)
        {
            return Ok(peaks);
        }

        let disk_path = self.waveforms_dir.join(format!("{key}.v2.json"));
        if let Some(bytes) = read_disk_file(disk_path.clone()).await
            && let Ok(peaks) = serde_json::from_slice::<Vec<f32>>(&bytes)
        {
            let weight = peaks.len().saturating_mul(std::mem::size_of::<f32>());
            if let Ok(mut guard) = self.waveform_mem.lock() {
                guard.insert(key, peaks.clone(), weight);
            }
            return Ok(peaks);
        }

        let peaks = sc_client.fetch_waveform(trimmed).await?;
        let weight = peaks.len().saturating_mul(std::mem::size_of::<f32>());
        if let Ok(mut guard) = self.waveform_mem.lock() {
            guard.insert(key, peaks.clone(), weight);
        }

        if let Ok(encoded) = serde_json::to_vec(&peaks)
            && encoded.len() <= MAX_WAVEFORM_RESPONSE_BYTES
        {
            let root = self.disk_dir.clone();
            let max_disk = self.max_disk_bytes;
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(e) = write_disk_atomic(&disk_path, &encoded) {
                    tracing::debug!(error = %e, "failed to persist cached waveform");
                    return;
                }
                if let Err(e) = prune_dir_to_budget(&root, max_disk) {
                    tracing::debug!(error = %e, "failed to prune disk cache");
                }
            })
            .await;
        }

        Ok(peaks)
    }
}

fn validate_fetch_url(raw: &str) -> Result<url::Url, ScError> {
    let parsed = url::Url::parse(raw)
        .map_err(|e| ScError::InvalidInput(format!("invalid media url: {e}")))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(ScError::InvalidInput(
            "media cache only permits http/https urls".to_string(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ScError::InvalidInput("media url missing host".to_string()))?;
    if !is_allowed_media_host(host) {
        return Err(ScError::InvalidInput(format!(
            "media url host '{host}' is not allowed"
        )));
    }
    Ok(parsed)
}

fn hash_url(url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

async fn read_disk_file(path: PathBuf) -> Option<Vec<u8>> {
    tokio::task::spawn_blocking(move || fs::read(path).ok())
        .await
        .ok()
        .flatten()
}

fn write_disk_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let seq = CACHE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cache.bin");
    let tmp = parent.join(format!("{file_name}.{}.{seq}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn collect_cache_files(dir: &Path, out: &mut Vec<(PathBuf, u64, SystemTime)>) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let path = entry.path();
        if meta.is_dir() {
            collect_cache_files(&path, out)?;
        } else if meta.is_file() {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((path, meta.len(), modified));
        }
    }
    Ok(())
}

fn prune_dir_to_budget(root: &Path, max_bytes: u64) -> Result<u64, ScError> {
    if !root.exists() {
        return Ok(0);
    }
    let mut files = Vec::new();
    collect_cache_files(root, &mut files)
        .map_err(|e| ScError::Io(format!("failed to scan cache dir: {e}")))?;

    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= max_bytes {
        return Ok(total);
    }

    let target = max_bytes
        .saturating_mul(PRUNE_TARGET_RATIO_NUM)
        .checked_div(PRUNE_TARGET_RATIO_DEN)
        .unwrap_or(0);

    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, len, _) in files {
        if total <= target {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_cache_dir(prefix: &str) -> PathBuf {
        let seq = CACHE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("{prefix}_{}_{seq}", std::process::id()))
    }

    #[test]
    fn weighted_lru_evicts_least_recently_used() {
        let mut lru: WeightedLru<u8> = WeightedLru::new(10, 10);
        lru.insert("a".to_string(), 1, 4);
        lru.insert("b".to_string(), 2, 4);
        assert_eq!(lru.get("a"), Some(1));
        lru.insert("c".to_string(), 3, 4);
        assert_eq!(lru.get("a"), Some(1));
        assert_eq!(lru.get("b"), None);
        assert_eq!(lru.get("c"), Some(3));
        assert_eq!(lru.total_bytes, 8);
    }

    #[test]
    fn prune_dir_removes_oldest_files_below_budget() {
        let dir = unique_cache_dir("sc_core_cache_prune");
        let sub = dir.join("images");
        assert!(fs::create_dir_all(&sub).is_ok());

        for idx in 0..5 {
            let p = sub.join(format!("item_{idx}.bin"));
            assert!(fs::write(&p, vec![idx as u8; 100]).is_ok());
            std::thread::sleep(Duration::from_millis(15));
        }

        let remaining = prune_dir_to_budget(&dir, 300);
        assert!(remaining.is_ok());
        if let Ok(bytes) = remaining {
            assert!(bytes <= 255);
        }
        assert!(!sub.join("item_0.bin").exists());
        assert!(sub.join("item_4.bin").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_fetch_url_checks_scheme_and_host() {
        assert!(validate_fetch_url("https://i1.sndcdn.com/artworks-123-t500x500.jpg").is_ok());
        assert!(validate_fetch_url("https://wave.sndcdn.com/abc_m.json").is_ok());
        assert!(validate_fetch_url("file:///etc/passwd").is_err());
        assert!(validate_fetch_url("https://evil.example.com/image.png").is_err());
    }

    #[tokio::test]
    async fn cache_usage_and_clear_preserve_settings_and_ytdlp() {
        let app_root = unique_cache_dir("sc_core_cache_usage");
        let cache_dir = app_root.join("cache");
        let images_dir = cache_dir.join("images");
        let waveforms_dir = cache_dir.join("waveforms");
        let cache_themes_dir = cache_dir.join("themes");
        let user_themes_dir = app_root.join("themes");
        let bin_dir = app_root.join("bin");
        let settings_file = app_root.join("settings.json");
        let ytdlp_file = bin_dir.join("yt-dlp.exe");
        let user_bg_file = user_themes_dir.join("custom_wallpaper.webp");

        assert!(fs::create_dir_all(&images_dir).is_ok());
        assert!(fs::create_dir_all(&waveforms_dir).is_ok());
        assert!(fs::create_dir_all(&cache_themes_dir).is_ok());
        assert!(fs::create_dir_all(&user_themes_dir).is_ok());
        assert!(fs::create_dir_all(&bin_dir).is_ok());

        assert!(fs::write(images_dir.join("cover1.bin"), vec![1u8; 400]).is_ok());
        assert!(fs::write(waveforms_dir.join("wf1.v2.json"), vec![2u8; 150]).is_ok());
        assert!(fs::write(cache_themes_dir.join("blur_thumb.bin"), vec![3u8; 250]).is_ok());
        assert!(fs::write(&user_bg_file, vec![9u8; 512]).is_ok());
        assert!(fs::write(&settings_file, b"{}").is_ok());
        assert!(fs::write(&ytdlp_file, b"binary").is_ok());

        let cache = MediaCache::new(MediaCacheConfig::with_root(app_root.clone()));
        let usage = cache.calculate_usage().await;
        assert_eq!(usage.images_bytes, 400);
        assert_eq!(usage.waveforms_bytes, 150);
        assert_eq!(usage.theme_assets_bytes, 250);
        assert_eq!(usage.total_bytes(), 800);
        assert_eq!(usage.file_count, 3);

        let after = cache.clear_all().await;
        assert!(after.is_ok());
        if let Ok(rem) = after {
            assert_eq!(rem.total_bytes(), 0);
            assert_eq!(rem.file_count, 0);
        }
        // User-uploaded backgrounds, settings.json, and yt-dlp.exe MUST survive clear_all().
        assert!(user_bg_file.exists());
        assert!(settings_file.exists());
        assert!(ytdlp_file.exists());
        assert!(!cache_themes_dir.join("blur_thumb.bin").exists());

        let _ = fs::remove_dir_all(&app_root);
    }
}
