//! Bounded LRU decoded artwork cache keeping GPU texture and RAM usage tight (48 MiB cap).

use crate::models::{extract_cover_gradient, extract_muted_accent_rgb};
use iced::widget::image::Handle;
use image::imageops::FilterType;
use lru::LruCache;
use sc_core::{MediaCache, SoundCloudClient};
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Arc;

/// Maximum decoded artwork thumbnails kept live as `iced::widget::image::Handle`s.
pub const MAX_TEXTURE_ENTRIES: usize = 160;
/// Maximum combined RGBA bytes across decoded artwork textures (48 MiB).
pub const MAX_TEXTURE_BYTES: usize = 48 * 1024 * 1024;
/// Compact thumbnail dimension for track rows, queue items, and comment avatars (crisp at 200% DPI).
pub const DIM_ROW: u32 = 128;
/// Standard cover dimension for discover/playlist/artist cards (2.0x sharp for 152px cards).
pub const DIM_CARD: u32 = 304;
/// High-resolution cover dimension reserved for active Now Playing and Track Detail heroes.
pub const DIM_HERO: u32 = 500;

/// Decoded thumbnail payload returned from the background worker.
#[derive(Debug, Clone)]
pub struct DecodedArtwork {
    /// Original URL key.
    pub url: String,
    /// Resized GPU-ready RGBA image handle.
    pub handle: Handle,
    /// Maximum dimension tier this texture was decoded for.
    pub max_dim: u32,
    /// Byte weight of the RGBA buffer.
    pub byte_len: usize,
    /// Muted dominant RGB accent extracted from the artwork.
    pub accent_rgb: [f32; 3],
    /// Contrast-safe 2-color `(start, end)` gradient extracted for `Adaptive Cover Glow`.
    pub accent_gradient: ([f32; 3], [f32; 3]),
}

struct TextureEntry {
    handle: Handle,
    max_dim: u32,
    accent_rgb: [f32; 3],
    accent_gradient: ([f32; 3], [f32; 3]),
    byte_len: usize,
}

/// Bounded in-memory LRU cache of decoded `image::Handle`s with tier upgrades and deduplication.
pub struct ArtworkStore {
    entries: LruCache<String, TextureEntry>,
    in_flight: HashMap<String, u32>,
    total_bytes: usize,
    max_bytes: usize,
}

impl Default for ArtworkStore {
    fn default() -> Self {
        Self::new(MAX_TEXTURE_ENTRIES, MAX_TEXTURE_BYTES)
    }
}

/// Read-only cache and the current frame's first-decode transitions.
#[derive(Clone, Copy)]
pub struct ArtworkView<'a> {
    store: &'a ArtworkStore,
    motion: &'a crate::motion::MotionState,
}

impl ArtworkView<'_> {
    /// Visibility of an image already present in the cache.
    pub fn alpha(self, url: &str) -> f32 {
        self.motion.artwork_alpha(url)
    }

    /// Share a URL's fade across all cover, avatar and banner instances.
    pub fn image(self, url: &str, opacity: f32) -> Option<iced::widget::Image> {
        self.store
            .peek(url)
            .map(|handle| iced::widget::Image::new(handle).opacity(opacity * self.alpha(url)))
    }
}

impl ArtworkStore {
    /// Borrows the cache and animation state without changing LRU order.
    pub fn view<'a>(&'a self, motion: &'a crate::motion::MotionState) -> ArtworkView<'a> {
        ArtworkView { store: self, motion }
    }

    /// Creates an artwork store capped by both entry count and total decoded RGBA bytes.
    #[must_use]
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        let cap = NonZeroUsize::new(max_entries.max(1)).unwrap_or(NonZeroUsize::MIN);
        Self {
            entries: LruCache::new(cap),
            in_flight: HashMap::new(),
            total_bytes: 0,
            max_bytes,
        }
    }

    /// Returns a cached image handle without triggering network work.
    #[cfg(test)]
    #[must_use]
    pub fn get(&mut self, url: &str) -> Option<Handle> {
        self.entries.get(url).map(|e| e.handle.clone())
    }

    /// Returns a cached handle without mutating LRU order (safe for pure `view(&self)`).
    #[must_use]
    pub fn peek(&self, url: &str) -> Option<Handle> {
        self.entries.peek(url).map(|e| e.handle.clone())
    }

    /// Returns the extracted muted dominant accent color for `url`, if cached.
    #[must_use]
    pub fn peek_accent(&self, url: &str) -> Option<[f32; 3]> {
        self.entries.peek(url).map(|e| e.accent_rgb)
    }

    /// Returns the extracted 2-color `(start, end)` gradient for `url`, if cached.
    #[must_use]
    pub fn peek_gradient(&self, url: &str) -> Option<([f32; 3], [f32; 3])> {
        self.entries.peek(url).map(|e| e.accent_gradient)
    }

    /// Claims a fetch for `url` at `max_dim`, skipping if already cached or in flight at >= `max_dim`.
    pub fn claim_fetch_dim(&mut self, url: &str, max_dim: u32) -> bool {
        if url.is_empty() {
            return false;
        }
        if let Some(entry) = self.entries.peek(url)
            && entry.max_dim >= max_dim
        {
            return false;
        }
        if let Some(&pending_dim) = self.in_flight.get(url)
            && pending_dim >= max_dim
        {
            return false;
        }
        self.in_flight.insert(url.to_string(), max_dim);
        true
    }

    /// Clears the in-flight marker after a failed fetch so future retries remain possible.
    pub fn finish_failed(&mut self, url: &str) {
        self.in_flight.remove(url);
    }

    /// Stores a decoded texture, keeping higher-resolution textures and evicting LRU over budget.
    pub fn insert(&mut self, art: DecodedArtwork) {
        if self
            .in_flight
            .get(&art.url)
            .is_some_and(|&d| d <= art.max_dim)
        {
            self.in_flight.remove(&art.url);
        }
        if self.max_bytes == 0 || art.byte_len > self.max_bytes {
            return;
        }
        // Never downgrade a higher-resolution cached cover with a late low-res worker result.
        if let Some(existing) = self.entries.peek(&art.url)
            && existing.max_dim > art.max_dim
        {
            return;
        }
        if let Some(old) = self.entries.pop(&art.url) {
            self.total_bytes = self.total_bytes.saturating_sub(old.byte_len);
        }
        while self.total_bytes.saturating_add(art.byte_len) > self.max_bytes {
            match self.entries.pop_lru() {
                Some((_, evicted)) => {
                    self.total_bytes = self.total_bytes.saturating_sub(evicted.byte_len);
                }
                None => break,
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(art.byte_len);
        if let Some((_, displaced)) = self.entries.push(
            art.url,
            TextureEntry {
                handle: art.handle,
                max_dim: art.max_dim,
                accent_rgb: art.accent_rgb,
                accent_gradient: art.accent_gradient,
                byte_len: art.byte_len,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(displaced.byte_len);
        }
    }

    /// Returns total decoded RGBA bytes currently retained.
    #[cfg(test)]
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

/// Fetches artwork via `sc_core::MediaCache` (proxy-aware) and decodes/resizes off the UI thread.
pub async fn fetch_and_decode_artwork(
    media_cache: Arc<MediaCache>,
    sc_client: SoundCloudClient,
    url: String,
    max_dim: u32,
) -> Option<DecodedArtwork> {
    let bytes = media_cache.get_or_fetch_image(&sc_client, &url).await.ok()?;
    let decoded =
        tokio::task::spawn_blocking(move || decode_and_resize(&bytes, max_dim)).await.ok()??;
    Some(DecodedArtwork {
        url,
        handle: Handle::from_rgba(decoded.width, decoded.height, decoded.rgba),
        max_dim,
        byte_len: decoded.byte_len,
        accent_rgb: decoded.accent_rgb,
        accent_gradient: decoded.accent_gradient,
    })
}

struct ResizedRgba {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    byte_len: usize,
    accent_rgb: [f32; 3],
    accent_gradient: ([f32; 3], [f32; 3]),
}

fn decode_and_resize(bytes: &[u8], max_dim: u32) -> Option<ResizedRgba> {
    let img = image::load_from_memory(bytes).ok()?;
    let thumb = if img.width() > max_dim || img.height() > max_dim {
        img.resize(max_dim, max_dim, FilterType::Lanczos3)
    } else {
        img
    };
    let rgba_img = thumb.to_rgba8();
    let width = rgba_img.width();
    let height = rgba_img.height();
    let rgba = rgba_img.into_raw();
    let byte_len = rgba.len();
    let accent_rgb = extract_muted_accent_rgb(&rgba);
    let accent_gradient = extract_cover_gradient(&rgba);
    Some(ResizedRgba {
        width,
        height,
        rgba,
        byte_len,
        accent_rgb,
        accent_gradient,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_store_enforces_byte_budget_and_lru_eviction() {
        let mut store = ArtworkStore::new(10, 200);
        let mk = |url: &str, bytes: usize, max_dim: u32| DecodedArtwork {
            url: url.to_string(),
            handle: Handle::from_rgba(1, 1, vec![0; 4]),
            max_dim,
            byte_len: bytes,
            accent_rgb: [0.5, 0.2, 0.2],
            accent_gradient: ([1.0, 0.2, 0.3], [0.85, 0.1, 0.2]),
        };

        assert!(store.claim_fetch_dim("a", DIM_ROW));
        assert!(!store.claim_fetch_dim("a", DIM_ROW));
        assert!(store.claim_fetch_dim("a", DIM_CARD)); // higher tier allowed
        store.insert(mk("a", 80, DIM_CARD));
        store.insert(mk("a", 40, DIM_ROW)); // late downgrade ignored
        assert_eq!(store.total_bytes(), 80);

        store.insert(mk("b", 80, DIM_ROW));
        assert!(store.get("a").is_some()); // touch "a" so "b" is LRU
        store.insert(mk("c", 80, DIM_ROW));

        assert!(store.peek("a").is_some());
        assert!(store.peek("b").is_none());
        assert!(store.peek("c").is_some());
        assert_eq!(store.total_bytes(), 160);
    }
}
