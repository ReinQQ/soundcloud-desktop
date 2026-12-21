//! Safe off-thread custom theme background loader supporting static images (`PNG`/`JPG`/`WebP`)
//! and bounded animated `GIF`/`WebP` backgrounds (strictly no video/MP4 decoding).

use crate::models::extract_cover_gradient;
use iced::widget::image::Handle as ImageHandle;
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{fast_blur, resize, FilterType};
use image::{AnimationDecoder, DynamicImage, RgbaImage};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Maximum source file size accepted for custom backgrounds (`32 MiB`).
pub const MAX_BG_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum static background dimensions (`1920x1080`, preserving aspect ratio).
pub const MAX_STATIC_WIDTH: u32 = 1920;
/// Maximum static background height (`1080`, preserving aspect ratio).
pub const MAX_STATIC_HEIGHT: u32 = 1080;
/// Maximum animated GIF/WebP frame width (`1280`, preserving aspect ratio).
pub const MAX_ANIM_WIDTH: u32 = 1280;
/// Maximum animated GIF/WebP frame height (`720`, preserving aspect ratio).
pub const MAX_ANIM_HEIGHT: u32 = 720;
/// Strict cap on total decoded RGBA memory across all frames of an animated background (`96 MiB`).
pub const MAX_ANIM_MEMORY_BYTES: usize = 96 * 1024 * 1024;
/// Upper guard on decoded frames for an animated background.
pub const MAX_ANIM_FRAMES: usize = 120;
/// Minimum per-frame delay (`33 ms` => `<= 30 FPS` cap).
pub const MIN_FRAME_DELAY_MS: u64 = 33;
/// Default delay when a GIF/WebP frame reports `0 ms`.
pub const DEFAULT_FRAME_DELAY_MS: u64 = 100;
/// Maximum per-frame delay (`5 s`).
pub const MAX_FRAME_DELAY_MS: u64 = 5_000;

/// Single decoded GPU-ready background frame and its clamped display duration.
#[derive(Debug, Clone)]
pub struct BackgroundFrame {
    /// RGBA texture handle uploaded lazily by `wgpu`.
    pub handle: ImageHandle,
    /// Clamped duration before advancing to the next frame (`>= 33 ms`).
    pub delay: Duration,
}

/// Complete decoded custom background ready for `wgpu` presentation.
#[derive(Debug, Clone)]
pub struct DecodedBackground {
    /// One frame for static images, or `2..=MAX_ANIM_FRAMES` for animated GIF/WebP.
    pub frames: Vec<BackgroundFrame>,
    /// Decoded pixel width (after aspect-preserving cap).
    pub width: u32,
    /// Decoded pixel height (after aspect-preserving cap).
    pub height: u32,
    /// Cumulative decoded RGBA bytes across all retained frames.
    pub total_bytes: usize,
    /// Extracted 2-color accent gradient `(start, end)` from frame 0 for optional auto-matching.
    pub accent_gradient: ([f32; 3], [f32; 3]),
    /// Optional non-fatal notice if frame count or `96 MiB` memory cap truncated an animation.
    pub truncated_notice: Option<String>,
}

/// Returns `true` only for supported static/animated image extensions (`png`, `jpg`, `jpeg`, `webp`, `gif`).
#[must_use]
pub fn is_supported_background_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
}

/// Clamps `(width, height)` inside `(max_w, max_h)` while preserving exact aspect ratio.
#[must_use]
pub fn clamp_dimensions_preserve_aspect(
    width: u32,
    height: u32,
    max_w: u32,
    max_h: u32,
) -> (u32, u32) {
    if width == 0 || height == 0 || max_w == 0 || max_h == 0 {
        return (1, 1);
    }
    if width <= max_w && height <= max_h {
        return (width, height);
    }
    let scale = (max_w as f64 / width as f64).min(max_h as f64 / height as f64);
    let out_w = ((width as f64 * scale).round() as u32).clamp(1, max_w);
    let out_h = ((height as f64 * scale).round() as u32).clamp(1, max_h);
    (out_w, out_h)
}

/// Clamps an animated frame delay into `[MIN_FRAME_DELAY_MS, MAX_FRAME_DELAY_MS]`.
#[must_use]
pub fn clamp_frame_delay_ms(raw_ms: u64) -> Duration {
    let effective = if raw_ms == 0 {
        DEFAULT_FRAME_DELAY_MS
    } else {
        raw_ms
    };
    Duration::from_millis(effective.clamp(MIN_FRAME_DELAY_MS, MAX_FRAME_DELAY_MS))
}

fn delay_from_image_frame(numer_ms: u32, denom_ms: u32) -> Duration {
    if numer_ms == 0 {
        return Duration::from_millis(DEFAULT_FRAME_DELAY_MS);
    }
    let denom = u64::from(denom_ms.max(1));
    let ms = u64::from(numer_ms) / denom;
    clamp_frame_delay_ms(ms)
}

fn is_gif_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a")
}

fn is_webp_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

fn is_mp4_or_video_magic(bytes: &[u8]) -> bool {
    (bytes.len() >= 12 && &bytes[4..8] == b"ftyp")
        || (bytes.len() >= 4 && &bytes[..4] == b"\x1A\x45\xDF\xA3")
}

fn resize_if_needed(
    mut img: RgbaImage,
    max_w: u32,
    max_h: u32,
    filter: FilterType,
) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (tw, th) = clamp_dimensions_preserve_aspect(w, h, max_w, max_h);
    if tw != w || th != h {
        img = resize(&img, tw, th, filter);
    }
    img
}

fn apply_one_shot_blur(img: RgbaImage, blur_px: u8) -> RgbaImage {
    if blur_px == 0 {
        return img;
    }
    // `fast_blur` uses O(N) box-filter approximation of Gaussian blur, keeping load-time blur snappy.
    let sigma = (f32::from(blur_px.min(24)) * 0.65).max(0.5);
    fast_blur(&img, sigma)
}

/// Decodes static (`PNG`/`JPG`/`WebP`) or animated (`GIF`/`WebP`) bytes into bounded GPU-ready frames.
///
/// Strictly enforces resolution caps, total decoded RGBA memory (`<= max_anim_bytes`), frame count
/// (`<= max_anim_frames`), and per-frame delay clamping (`>= 33 ms`). Never accepts video formats.
///
/// # Errors
///
/// Returns a concise user-facing error message if the format is unsupported or corrupted.
pub fn decode_background_bytes(
    bytes: &[u8],
    ext_hint: Option<&str>,
    blur_px: u8,
    max_anim_bytes: usize,
    max_anim_frames: usize,
) -> Result<DecodedBackground, String> {
    if bytes.is_empty() {
        return Err("Background file is empty.".to_string());
    }
    if is_mp4_or_video_magic(bytes)
        || ext_hint.is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "webm" | "mov" | "mkv"))
    {
        return Err("Video files (MP4/WebM) are not supported; choose PNG, JPG, WebP, or GIF.".to_string());
    }

    let blur = blur_px.min(24);
    let mem_cap = max_anim_bytes.max(4);
    let frame_cap = max_anim_frames.max(1);

    if is_gif_magic(bytes) {
        let decoder = GifDecoder::new(Cursor::new(bytes))
            .map_err(|e| format!("Could not decode GIF background: {e}"))?;
        return decode_animation_frames(
            decoder.into_frames(),
            blur,
            mem_cap,
            frame_cap,
            "GIF",
        );
    }

    if is_webp_magic(bytes) {
        let decoder = WebPDecoder::new(Cursor::new(bytes))
            .map_err(|e| format!("Could not decode WebP background: {e}"))?;
        if decoder.has_animation() {
            return decode_animation_frames(
                decoder.into_frames(),
                blur,
                mem_cap,
                frame_cap,
                "WebP",
            );
        }
        let dyn_img = DynamicImage::from_decoder(decoder)
            .map_err(|e| format!("Could not decode static WebP background: {e}"))?;
        return finalize_static_image(dyn_img, blur);
    }

    let dyn_img = image::load_from_memory(bytes)
        .map_err(|e| format!("Unsupported or corrupted background image: {e}"))?;
    finalize_static_image(dyn_img, blur)
}

fn finalize_static_image(dyn_img: DynamicImage, blur_px: u8) -> Result<DecodedBackground, String> {
    let rgba = dyn_img.to_rgba8();
    let resized = resize_if_needed(
        rgba,
        MAX_STATIC_WIDTH,
        MAX_STATIC_HEIGHT,
        FilterType::Lanczos3,
    );
    let accent_gradient = extract_cover_gradient(&resized);
    let final_img = apply_one_shot_blur(resized, blur_px);
    let (width, height) = final_img.dimensions();
    let raw = final_img.into_raw();
    let total_bytes = raw.len();
    Ok(DecodedBackground {
        frames: vec![BackgroundFrame {
            handle: ImageHandle::from_rgba(width, height, raw),
            delay: Duration::from_secs(1),
        }],
        width,
        height,
        total_bytes,
        accent_gradient,
        truncated_notice: None,
    })
}

fn decode_animation_frames<'a>(
    frames_iter: image::Frames<'a>,
    blur_px: u8,
    max_anim_bytes: usize,
    max_anim_frames: usize,
    format_label: &str,
) -> Result<DecodedBackground, String> {
    let mut frames = Vec::new();
    let mut total_bytes: usize = 0;
    let mut out_w: u32 = 0;
    let mut out_h: u32 = 0;
    let mut accent_gradient = ([1.0, 0.215, 0.372], [0.878, 0.118, 0.215]);
    let mut truncated_notice: Option<String> = None;

    for frame_res in frames_iter {
        let frame = match frame_res {
            Ok(f) => f,
            Err(err) => {
                if frames.is_empty() {
                    return Err(format!("Could not decode {format_label} frames: {err}"));
                }
                truncated_notice = Some(format!(
                    "{format_label} truncated at {} frames due to a malformed frame.",
                    frames.len()
                ));
                break;
            }
        };

        if frames.len() >= max_anim_frames {
            truncated_notice = Some(format!(
                "Animated {format_label} capped at {max_anim_frames} frames to keep RAM usage low."
            ));
            break;
        }

        let (numer, denom) = frame.delay().numer_denom_ms();
        let delay = delay_from_image_frame(numer, denom);
        let rgba = frame.into_buffer();
        let resized = resize_if_needed(
            rgba,
            MAX_ANIM_WIDTH,
            MAX_ANIM_HEIGHT,
            FilterType::Triangle,
        );
        let (fw, fh) = resized.dimensions();
        let frame_bytes = (fw as usize)
            .saturating_mul(fh as usize)
            .saturating_mul(4);

        if !frames.is_empty() && total_bytes.saturating_add(frame_bytes) > max_anim_bytes {
            let cap_mib = (max_anim_bytes / (1024 * 1024)).max(1);
            truncated_notice = Some(format!(
                "Animated {format_label} capped at {} frames (<= {cap_mib} MiB buffer limit).",
                frames.len()
            ));
            break;
        }

        if frames.is_empty() {
            out_w = fw;
            out_h = fh;
            accent_gradient = extract_cover_gradient(&resized);
        }

        let final_img = apply_one_shot_blur(resized, blur_px);
        let raw = final_img.into_raw();
        total_bytes = total_bytes.saturating_add(raw.len());
        frames.push(BackgroundFrame {
            handle: ImageHandle::from_rgba(fw, fh, raw),
            delay,
        });
    }

    if frames.is_empty() {
        return Err(format!("Animated {format_label} contained no decodable frames."));
    }

    Ok(DecodedBackground {
        frames,
        width: out_w,
        height: out_h,
        total_bytes,
        accent_gradient,
        truncated_notice,
    })
}

/// Reads and decodes a custom background file from disk (intended for `spawn_blocking`).
///
/// # Errors
///
/// Returns a concise error if the file is missing, oversized (`> 32 MiB`), unsupported, or corrupt.
pub fn load_background_from_path(path: &Path, blur_px: u8) -> Result<DecodedBackground, String> {
    let meta = fs::metadata(path).map_err(|_| "Background file was not found.".to_string())?;
    if meta.len() > MAX_BG_FILE_BYTES {
        return Err("Background file exceeds the 32 MiB size limit.".to_string());
    }
    if !is_supported_background_ext(path) {
        return Err("Unsupported background format; choose PNG, JPG, WebP, or GIF.".to_string());
    }
    let bytes = fs::read(path).map_err(|e| format!("Failed to read background file: {e}"))?;
    let ext = path.extension().and_then(|e| e.to_str());
    decode_background_bytes(&bytes, ext, blur_px, MAX_ANIM_MEMORY_BYTES, MAX_ANIM_FRAMES)
}

/// Copies a user-selected background file into `%LOCALAPPDATA%\io.github.reinqq.soundcloud\themes\`.
///
/// # Errors
///
/// Returns a user-facing error if the source format is unsupported, oversized, or cannot be copied.
pub fn import_background_to_themes_dir(source: &Path, themes_dir: &Path) -> Result<PathBuf, String> {
    if !is_supported_background_ext(source) {
        return Err("Unsupported format; choose PNG, JPG, WebP, or GIF (MP4 is not supported).".to_string());
    }
    let meta = fs::metadata(source).map_err(|e| format!("Cannot read selected file: {e}"))?;
    if meta.len() == 0 {
        return Err("Selected background file is empty.".to_string());
    }
    if meta.len() > MAX_BG_FILE_BYTES {
        return Err("Selected file exceeds the 32 MiB background limit.".to_string());
    }
    fs::create_dir_all(themes_dir)
        .map_err(|e| format!("Could not create themes directory: {e}"))?;

    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "png".to_string());
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dest = themes_dir.join(format!("bg_{ts}.{ext}"));
    fs::copy(source, &dest).map_err(|e| format!("Could not save background to themes folder: {e}"))?;
    Ok(dest)
}

/// Safely removes a previously imported custom background file if it resides inside `themes_dir`.
pub fn remove_managed_background_file(path: &Path, themes_dir: &Path) {
    let Ok(canon_dir) = fs::canonicalize(themes_dir) else {
        return;
    };
    let Ok(canon_file) = fs::canonicalize(path) else {
        return;
    };
    if canon_file.starts_with(&canon_dir) && canon_file.is_file() {
        let _ = fs::remove_file(canon_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame};

    fn build_test_gif(width: u32, height: u32, frame_count: usize, delay_ms: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut out);
            for i in 0..frame_count {
                let mut img = RgbaImage::new(width, height);
                let r = ((i * 35) % 255) as u8;
                let b = (255 - ((i * 25) % 255)) as u8;
                for px in img.pixels_mut() {
                    *px = image::Rgba([r, 90, b, 255]);
                }
                let frame = Frame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay_ms, 1),
                );
                assert!(encoder.encode_frame(frame).is_ok());
            }
        }
        out
    }

    #[test]
    fn rejects_mp4_and_enforces_supported_extensions() {
        assert!(is_supported_background_ext(Path::new("wall.png")));
        assert!(is_supported_background_ext(Path::new("wall.JPG")));
        assert!(is_supported_background_ext(Path::new("anim.webp")));
        assert!(is_supported_background_ext(Path::new("loop.gif")));
        assert!(!is_supported_background_ext(Path::new("clip.mp4")));
        assert!(!is_supported_background_ext(Path::new("clip.webm")));

        let fake_mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00";
        let res = decode_background_bytes(fake_mp4, Some("mp4"), 0, MAX_ANIM_MEMORY_BYTES, MAX_ANIM_FRAMES);
        assert!(res.is_err());
    }

    #[test]
    fn clamp_dimensions_and_frame_delay_enforce_bounds() {
        assert_eq!(
            clamp_dimensions_preserve_aspect(3840, 2160, MAX_STATIC_WIDTH, MAX_STATIC_HEIGHT),
            (1920, 1080)
        );
        assert_eq!(
            clamp_dimensions_preserve_aspect(2560, 1440, MAX_ANIM_WIDTH, MAX_ANIM_HEIGHT),
            (1280, 720)
        );
        assert_eq!(
            clamp_dimensions_preserve_aspect(800, 600, MAX_ANIM_WIDTH, MAX_ANIM_HEIGHT),
            (800, 600)
        );
        // Zero delay falls back to 100ms; tiny 10ms delay clamps to >= 33ms (<= 30 FPS).
        assert_eq!(clamp_frame_delay_ms(0), Duration::from_millis(DEFAULT_FRAME_DELAY_MS));
        assert_eq!(clamp_frame_delay_ms(10), Duration::from_millis(MIN_FRAME_DELAY_MS));
        assert_eq!(clamp_frame_delay_ms(80), Duration::from_millis(80));
        assert_eq!(clamp_frame_delay_ms(99_999), Duration::from_millis(MAX_FRAME_DELAY_MS));
    }

    #[test]
    fn animated_gif_respects_memory_and_frame_caps_with_notice() {
        // 64x64 RGBA = 16,384 bytes per frame. 8 frames = 131,072 bytes.
        let gif = build_test_gif(64, 64, 8, 10);

        // Cap memory to 50,000 bytes => at most 3 frames (49,152 bytes).
        let mem_capped = decode_background_bytes(&gif, Some("gif"), 4, 50_000, MAX_ANIM_FRAMES);
        assert!(mem_capped.is_ok());
        if let Ok(bg) = mem_capped {
            assert_eq!(bg.frames.len(), 3);
            assert!(bg.total_bytes <= 50_000);
            assert!(bg.truncated_notice.is_some());
            assert!(bg.frames.iter().all(|f| f.delay >= Duration::from_millis(MIN_FRAME_DELAY_MS)));
        }

        // Cap frame count to 4 frames with ample memory.
        let frame_capped = decode_background_bytes(&gif, Some("gif"), 0, MAX_ANIM_MEMORY_BYTES, 4);
        assert!(frame_capped.is_ok());
        if let Ok(bg) = frame_capped {
            assert_eq!(bg.frames.len(), 4);
            assert!(bg.truncated_notice.is_some());
        }
    }
}
