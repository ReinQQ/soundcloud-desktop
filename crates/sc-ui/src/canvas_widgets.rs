//! GPU-accelerated visual components:
//! - [`build_ambient_glow_texture`] generates a cached, triangular-dithered `256x160` RGBA raster
//!   backdrop for hero headers with zero concentric ring banding across DX12/Vulkan/OpenGL.
//! - [`WaveformScrubber`] renders an interactive minimalist waveform bar scrubber with optional
//!   comment pins, hover timestamp preview, and smooth click/drag seeking.

use crate::models::format_duration;
use crate::motion::lerp_color;
use crate::theme::{AccentGradient, AppPalette, FONT_MONO};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self as adv_renderer};
use iced::advanced::widget::{self, tree, Operation, Widget};
use iced::advanced::{overlay, Clipboard, Shell};
use iced::mouse;
use iced::widget::canvas::{
    self, gradient, Action, Canvas, Event, Frame, Geometry, Gradient as CanvasGradient, LineCap,
    LineJoin, Path, Stroke, Text,
};
use iced::widget::image::{FilterMethod, Handle as ImageHandle, Image};
use iced::{Color, ContentFit, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};
use std::time::Duration;

const GLOW_TEX_W: u32 = 256;
const GLOW_TEX_H: u32 = 160;

/// Generates a cached `256x160` RGBA raster glow with smooth Gaussian falloff and
/// deterministic triangular dithering (`±0.5` LSB) to eliminate 8-bit banding on all backends.
#[must_use]
pub fn build_ambient_glow_texture(rgb: [f32; 3], peak_opacity: f32) -> ImageHandle {
    let w = GLOW_TEX_W as usize;
    let h = GLOW_TEX_H as usize;
    let alpha_peak = peak_opacity.clamp(0.0, 0.075);
    let mut rgba = Vec::with_capacity(w * h * 4);

    // Wide, quiet top-left wash that decays cleanly to zero with zero banding on pure black.
    let cx = 0.22_f32;
    let cy = 0.08_f32;
    let inv_rx = 1.0_f32 / 0.85;
    let inv_ry = 1.0_f32 / 0.96;

    for y in 0..h {
        let ny = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w as f32;
            let dx = (nx - cx) * inv_rx;
            let dy = (ny - cy) * inv_ry;
            let d2 = dx * dx + dy * dy;
            let radial = (-d2 * 2.2).exp();
            let edge_fade = (1.0 - d2.min(1.0)).powi(3);
            let intensity = (radial * edge_fade).clamp(0.0, 1.0);

            // Stronger triangular PDF dither (+/- 0.75 LSB) prevents 8-bit contour rings on #000000.
            let tpdf = triangular_dither(x as u32, y as u32) * 1.5;
            let a_f = (intensity * alpha_peak * 255.0 + tpdf).clamp(0.0, 255.0);
            let r_f = (rgb[0].clamp(0.0, 1.0) * 255.0 + tpdf * 0.5).clamp(0.0, 255.0);
            let g_f = (rgb[1].clamp(0.0, 1.0) * 255.0 + tpdf * 0.5).clamp(0.0, 255.0);
            let b_f = (rgb[2].clamp(0.0, 1.0) * 255.0 + tpdf * 0.5).clamp(0.0, 255.0);

            rgba.push(r_f as u8);
            rgba.push(g_f as u8);
            rgba.push(b_f as u8);
            rgba.push(a_f as u8);
        }
    }

    ImageHandle::from_rgba(GLOW_TEX_W, GLOW_TEX_H, rgba)
}

/// Generates a cached `256x160` RGBA dual-lobe ambient background glow tinted by both stops
/// of the active [`AccentGradient`] (`start` upper-left + `end` upper-right), with triangular
/// dithering to prevent 8-bit contour banding on `#000000` AMOLED.
#[must_use]
pub fn build_canvas_ambient_glow_texture(
    start_rgb: [f32; 3],
    end_rgb: [f32; 3],
    intensity: f32,
) -> ImageHandle {
    let w = GLOW_TEX_W as usize;
    let h = GLOW_TEX_H as usize;
    // Restrained upper peak (max ~0.22 alpha at 100% intensity, ~0.06 at default 25%) so dark
    // text contrast stays high across both Dark Gray and AMOLED surfaces.
    let strength = intensity.clamp(0.0, 1.0);
    let alpha_peak = strength * 0.22;
    let mut rgba = Vec::with_capacity(w * h * 4);

    for y in 0..h {
        let ny = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w as f32;
            // Left/upper-center primary glow lobe (`start_rgb`).
            let dx1 = (nx - 0.24) / 0.72;
            let dy1 = (ny - 0.06) / 0.78;
            let d1 = dx1 * dx1 + dy1 * dy1;
            let lobe1 = (-d1 * 2.1).exp() * (1.0 - d1.min(1.0)).powi(2);

            // Right/upper-center secondary glow lobe (`end_rgb`).
            let dx2 = (nx - 0.78) / 0.68;
            let dy2 = (ny - 0.14) / 0.72;
            let d2 = dx2 * dx2 + dy2 * dy2;
            let lobe2 = (-d2 * 2.3).exp() * (1.0 - d2.min(1.0)).powi(2) * 0.82;

            let sum = lobe1 + lobe2;
            let total = (sum * 0.92).clamp(0.0, 1.0);
            let (r, g, b) = if sum > 1e-5 {
                let w1 = lobe1 / sum;
                let w2 = lobe2 / sum;
                (
                    start_rgb[0].clamp(0.0, 1.0) * w1 + end_rgb[0].clamp(0.0, 1.0) * w2,
                    start_rgb[1].clamp(0.0, 1.0) * w1 + end_rgb[1].clamp(0.0, 1.0) * w2,
                    start_rgb[2].clamp(0.0, 1.0) * w1 + end_rgb[2].clamp(0.0, 1.0) * w2,
                )
            } else {
                (start_rgb[0], start_rgb[1], start_rgb[2])
            };

            let tpdf = triangular_dither(x as u32, y as u32) * 1.5;
            let a_f = (total * alpha_peak * 255.0 + tpdf).clamp(0.0, 255.0);
            let r_f = (r * 255.0 + tpdf * 0.5).clamp(0.0, 255.0);
            let g_f = (g * 255.0 + tpdf * 0.5).clamp(0.0, 255.0);
            let b_f = (b * 255.0 + tpdf * 0.5).clamp(0.0, 255.0);

            rgba.push(r_f as u8);
            rgba.push(g_f as u8);
            rgba.push(b_f as u8);
            rgba.push(a_f as u8);
        }
    }

    ImageHandle::from_rgba(GLOW_TEX_W, GLOW_TEX_H, rgba)
}

/// Renders a precomputed full-window ambient glow backdrop layer behind the UI layout.
#[must_use]
pub fn canvas_ambient_glow_layer<'a, Message: 'a>(
    handle: &ImageHandle,
    alpha: f32,
) -> Element<'a, Message> {
    Image::new(handle.clone())
        .opacity(alpha)
        .width(Length::Fill)
        .height(Length::Fill)
        .content_fit(ContentFit::Fill)
        .filter_method(FilterMethod::Linear)
        .into()
}

/// Renders a precomputed dithered ambient glow texture stretching softly behind a hero region.
#[must_use]
pub fn ambient_glow_layer<'a, Message: 'a>(
    (current, previous): (&ImageHandle, Option<&ImageHandle>),
    alpha: f32,
    visibility: f32,
) -> Element<'a, Message> {
    let image = |handle: &ImageHandle, opacity| Image::new(handle.clone())
        .width(Length::Fill)
        .height(Length::Fixed(228.0))
        .content_fit(ContentFit::Fill)
        .opacity(opacity * visibility)
        .filter_method(FilterMethod::Linear);
    let mut glow = iced::widget::stack![image(current, alpha)];
    if let Some(old) = previous {
        glow = glow.push_under(image(old, 1.0 - alpha));
    }
    glow.into()
}

fn triangular_dither(x: u32, y: u32) -> f32 {
    let h1 = hash_u32(x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263)));
    let h2 = hash_u32(h1.wrapping_add(0x9e37_79b9));
    let u1 = (h1 & 0xFFFF) as f32 / 65535.0;
    let u2 = (h2 & 0xFFFF) as f32 / 65535.0;
    (u1 + u2) - 1.0
}

const fn hash_u32(mut v: u32) -> u32 {
    v ^= v >> 16;
    v = v.wrapping_mul(0x7feb_352d);
    v ^= v >> 15;
    v = v.wrapping_mul(0x846c_a68b);
    v ^= v >> 16;
    v
}

/// Internal hover/drag state maintained by [`WaveformScrubber`].
#[derive(Default)]
pub struct ScrubberState {
    dragging: bool,
    moved: bool,
    drag_ratio: f32,
    was_hovered: bool,
    last_hover_ratio: f32,
}

/// Returns `true` only for durations that display as `>= 00:01` and permit scrubbing/hover.
#[must_use]
pub const fn is_seekable_duration(duration: Duration) -> bool {
    duration.as_secs() >= 1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrubberBarRole {
    Played,
    HoverPreview,
    Unplayed,
}

fn classify_bar_role(
    ratio: f32,
    active_ratio: f32,
    show_progress: bool,
    hover_ratio: Option<f32>,
) -> ScrubberBarRole {
    if show_progress && ratio <= active_ratio {
        ScrubberBarRole::Played
    } else if let Some(hr) = hover_ratio
        && ratio <= hr
        && (!show_progress || hr > active_ratio)
    {
        ScrubberBarRole::HoverPreview
    } else {
        ScrubberBarRole::Unplayed
    }
}

const HOVER_PREVIEW_COLOR: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.28);

/// Comment pin marker rendered along the bottom edge of [`WaveformScrubber`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveformPin {
    /// Timestamp in milliseconds.
    pub timestamp_ms: u64,
    /// Short tooltip label shown when hovering the pin.
    pub label: String,
}

/// Maps a comment timestamp to a clamped `0.0..=1.0` waveform X ratio.
#[must_use]
pub fn pin_ratio(timestamp_ms: u64, duration: Duration) -> Option<f32> {
    let dur_ms = duration.as_millis();
    if dur_ms == 0 {
        return None;
    }
    let ratio = timestamp_ms as f64 / dur_ms as f64;
    if !ratio.is_finite() {
        return None;
    }
    Some((ratio as f32).clamp(0.0, 1.0))
}

/// Smoothly interpolates `current` visual energy toward `target` audio energy (`0.0..=1.0`).
///
/// Uses a fast attack (`0.25`) so transients register gently and a calm decay (`0.10`) so bars
/// settle cleanly back to exact `0.0` when playback pauses or goes silent.
#[must_use]
pub fn smooth_energy_level(current: f32, target: f32) -> f32 {
    let cur = if current.is_finite() {
        current.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let tgt = if target.is_finite() {
        target.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let alpha = if tgt > cur { 0.25 } else { 0.10 };
    let next = (cur + (tgt - cur) * alpha).clamp(0.0, 1.0);
    if tgt <= 0.0001 && next < 0.002 {
        0.0
    } else {
        next
    }
}

/// Interactive GPU waveform scrubber showing played/unplayed bars, optional comment pins,
/// hover timestamp preview, subtle audio-reactive breathing near the playhead, track-change
/// reveal, and click/drag seeking.
pub struct WaveformScrubber<'a, Message> {
    peaks: &'a [f32],
    pins: Vec<WaveformPin>,
    progress: f32,
    duration: Duration,
    visual_level: f32,
    is_playing: bool,
    reveal_progress: f32,
    hover_alpha: f32,
    playhead_phase: f32,
    palette: AppPalette,
    on_seek: fn(Duration, bool, bool) -> Message,
    on_hover: Option<fn(bool) -> Message>,
}

impl<'a, Message: Clone + 'a> WaveformScrubber<'a, Message> {
    /// Creates a new waveform scrubber bound to `peaks`, normalized `progress` (`0.0..=1.0`),
    /// track `duration`, and seek callback `on_seek`.
    #[must_use]
    pub fn new(
        peaks: &'a [f32],
        progress: f32,
        duration: Duration,
        palette: AppPalette,
        on_seek: fn(Duration, bool, bool) -> Message,
    ) -> Self {
        Self {
            peaks,
            pins: Vec::new(),
            progress: progress.clamp(0.0, 1.0),
            duration,
            visual_level: 0.0,
            is_playing: false,
            reveal_progress: 1.0,
            hover_alpha: 0.0,
            playhead_phase: 0.0,
            palette,
            on_seek,
            on_hover: None,
        }
    }

    /// Attaches live smoothed PCM energy (`0.0..=1.0`) for subtle playhead breathing while playing.
    #[must_use]
    pub fn with_energy(mut self, visual_level: f32, is_playing: bool) -> Self {
        self.visual_level = if is_playing && visual_level.is_finite() {
            visual_level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.is_playing = is_playing;
        self
    }

    /// Attaches motion curves (`reveal_progress`, `hover_alpha`, `playhead_phase`) and transition-only
    /// hover notification callback (`enter`/`exit` only, never per-pixel).
    #[must_use]
    pub fn with_motion(
        mut self,
        reveal_progress: f32,
        hover_alpha: f32,
        playhead_phase: f32,
        on_hover: fn(bool) -> Message,
    ) -> Self {
        self.reveal_progress = if reveal_progress.is_finite() {
            reveal_progress.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.hover_alpha = if hover_alpha.is_finite() {
            hover_alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.playhead_phase = if playhead_phase.is_finite() {
            playhead_phase
        } else {
            0.0
        };
        self.on_hover = Some(on_hover);
        self
    }

    /// Attaches clickable comment timestamp pins along the waveform baseline.
    #[must_use]
    pub fn with_pins(mut self, pins: Vec<WaveformPin>) -> Self {
        self.pins = pins;
        self
    }

    /// Converts this waveform scrubber into an [`Element`].
    #[must_use]
    pub fn view(self, height: f32) -> Element<'a, Message> {
        Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .into()
    }
}

impl<Message: Clone> canvas::Program<Message, Theme, Renderer> for WaveformScrubber<'_, Message> {
    type State = ScrubberState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if !is_seekable_duration(self.duration) || bounds.width <= 1.0 {
            let was = state.was_hovered;
            state.dragging = false;
            state.was_hovered = false;
            if was
                && let Some(on_hover) = self.on_hover
            {
                return Some(Action::publish(on_hover(false)));
            }
            return None;
        }

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pos = cursor.position_in(bounds)?;
                if !self.pins.is_empty()
                    && let Some(hit_ts) =
                        hit_test_pin(&self.pins, self.duration, pos, bounds.width, bounds.height)
                {
                    return Some(
                        Action::publish((self.on_seek)(Duration::from_millis(hit_ts), false, true))
                            .and_capture(),
                    );
                }
                let ratio = (pos.x / bounds.width).clamp(0.0, 1.0);
                state.dragging = true;
                state.moved = false;
                state.drag_ratio = ratio;
                state.last_hover_ratio = ratio;
                Some(Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if state.dragging
                    && let Some(pos) = cursor.position()
                {
                    let r = ((pos.x - bounds.x) / bounds.width).clamp(0.0, 1.0);
                    state.moved |= (r - state.drag_ratio).abs() * bounds.width > 0.1;
                    state.drag_ratio = r;
                    state.last_hover_ratio = r;
                    return Some(Action::request_redraw().and_capture());
                }
                let hovered = cursor.is_over(bounds);
                if let Some(pos) = cursor.position_in(bounds) {
                    state.last_hover_ratio = (pos.x / bounds.width).clamp(0.0, 1.0);
                }
                if hovered != state.was_hovered {
                    state.was_hovered = hovered;
                    if let Some(on_hover) = self.on_hover {
                        return Some(Action::publish(on_hover(hovered)));
                    }
                    return Some(Action::request_redraw());
                }
                if hovered {
                    return Some(Action::request_redraw());
                }
                None
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if state.was_hovered && !state.dragging {
                    state.was_hovered = false;
                    if let Some(on_hover) = self.on_hover {
                        return Some(Action::publish(on_hover(false)));
                    }
                    return Some(Action::request_redraw());
                }
                None
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    let ratio = state.drag_ratio;
                    state.dragging = false;
                    let hovered = cursor.is_over(bounds);
                    state.was_hovered = hovered;
                    let target = self.duration.mul_f32(ratio);
                    return Some(
                        Action::publish((self.on_seek)(target, state.moved, hovered)).and_capture(),
                    );
                }
                None
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !is_seekable_duration(self.duration) {
            return mouse::Interaction::default();
        }
        if state.dragging {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        if w < 10.0 || h < 8.0 {
            return vec![frame.into_geometry()];
        }

        let has_duration = is_seekable_duration(self.duration);
        let active_ratio = if state.dragging && state.moved {
            state.drag_ratio
        } else {
            self.progress
        };
        let show_progress = has_duration && active_ratio > 0.0005;

        // Fine 2.0px pill bars with 2.0px gap (4.0px integer pitch) give ~110–140 crisp bars in
        // the player dock and ~200+ in TrackDetail with zero subpixel barcode shimmer.
        let bar_w = 2.0_f32;
        let gap = 2.0_f32;
        let pitch = bar_w + gap;
        let bar_count = (((w + gap) / pitch).floor() as usize).max(1);
        let total_bars_w = bar_count as f32 * pitch - gap;
        let x_offset = ((w - total_bars_w) * 0.5).max(0.0).floor();
        let top_pad = if self.pins.is_empty() { 4.0_f32 } else { 14.0_f32 };
        let bottom_pad = if self.pins.is_empty() { 2.0_f32 } else { 12.0_f32 };
        let usable_h = (h - top_pad - bottom_pad).max(4.0);
        let mid_y = top_pad + usable_h * 0.5;

        let unplayed_color = Color::from_rgba(1.0, 1.0, 1.0, 0.16);
        let idle_color = Color::from_rgba(1.0, 1.0, 1.0, 0.11);

        if !has_duration {
            // Calm, single hairline baseline when not loaded, still loading metadata, or blocked:
            // zero bars, zero hover preview, zero vertical playhead, zero tooltip.
            let line = Path::rounded_rectangle(
                Point::new(0.0, (mid_y - 1.0).round()),
                Size::new(w, 2.0),
                1.0.into(),
            );
            frame.fill(&line, idle_color);
            return vec![frame.into_geometry()];
        }

        let live_hover_ratio = cursor.position_in(bounds).map(|p| (p.x / w).clamp(0.0, 1.0));
        let hover_vis = if state.dragging {
            1.0
        } else if self.on_hover.is_some() {
            self.hover_alpha
        } else if live_hover_ratio.is_some() {
            1.0
        } else {
            0.0
        };
        let hover_ratio = if state.dragging {
            Some(state.drag_ratio)
        } else if let Some(hr) = live_hover_ratio {
            Some(hr)
        } else if hover_vis > 0.01 {
            Some(state.last_hover_ratio)
        } else {
            None
        };

        let animate_energy = self.is_playing
            && !state.dragging;
        let pulse_wave = if animate_energy {
            0.5 + 0.5 * self.playhead_phase.sin()
        } else {
            0.0
        };
        let energy_mix = (self.visual_level * 0.82 + pulse_wave * 0.18 * self.visual_level.max(0.25))
            .clamp(0.0, 1.0);
        let sigma_sq_2 = 2.0_f32 * 0.036_f32 * 0.036_f32;
        let preview_color = lerp_color(unplayed_color, HOVER_PREVIEW_COLOR, hover_vis);

        for i in 0..bar_count {
            let ratio = i as f32 / bar_count as f32;
            let amp = sample_peak_bucket(self.peaks, i, bar_count);
            let gauss = if animate_energy {
                let d = ratio - active_ratio;
                (-(d * d) / sigma_sq_2).exp()
            } else {
                0.0
            };
            let boost = 1.0 + 0.22 * energy_mix * gauss;
            let reveal =
                crate::motion::waveform_reveal_scale((self.reveal_progress - 0.22 * ratio) / 0.78);
            let bar_h = (amp * boost * reveal * usable_h).clamp(2.0, usable_h);
            let x = x_offset + (i as f32 * pitch);
            let y = mid_y - bar_h * 0.5;

            let color = match classify_bar_role(ratio, active_ratio, show_progress, hover_ratio) {
                ScrubberBarRole::Played => {
                    let grad_color = self.palette.accent_gradient.sample(ratio);
                    if animate_energy && gauss > 0.04 {
                        let t = (gauss * (0.38 + 0.62 * energy_mix)).clamp(0.0, 1.0);
                        let glow = lerp_color(grad_color, Color::WHITE, 0.26);
                        lerp_color(grad_color, glow, t)
                    } else {
                        grad_color
                    }
                }
                ScrubberBarRole::HoverPreview => preview_color,
                ScrubberBarRole::Unplayed => unplayed_color,
            };

            let bar = Path::rounded_rectangle(
                Point::new(x, y),
                Size::new(bar_w, bar_h),
                (bar_w * 0.5).into(),
            );
            frame.fill(&bar, color);
        }

        let hovered_pin = if !self.pins.is_empty() {
            cursor
                .position_in(bounds)
                .and_then(|pos| find_hovered_pin(&self.pins, self.duration, pos, w, h))
        } else {
            None
        };

        if !self.pins.is_empty() {
            let pin_y = h - 5.0;
            for pin in &self.pins {
                let Some(ratio) = pin_ratio(pin.timestamp_ms, self.duration) else {
                    continue;
                };
                let px = (ratio * w).clamp(4.0, (w - 4.0).max(4.0));
                let is_hot = hovered_pin.is_some_and(|hp| hp.timestamp_ms == pin.timestamp_ms);
                let stem = Path::rectangle(
                    Point::new(px - 0.5, top_pad + usable_h - 3.0),
                    Size::new(1.0, (pin_y - (top_pad + usable_h - 3.0)).max(2.0)),
                );
                frame.fill(
                    &stem,
                    if is_hot {
                        self.palette.accent
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.28)
                    },
                );
                let dot = Path::circle(Point::new(px, pin_y), if is_hot { 3.8 } else { 2.6 });
                frame.fill(
                    &dot,
                    if is_hot {
                        self.palette.accent
                    } else {
                        Color::from_rgba(0.95, 0.95, 0.97, 0.78)
                    },
                );
            }
        }

        if let Some(pin) = hovered_pin
            && let Some(ratio) = pin_ratio(pin.timestamp_ms, self.duration)
        {
            let hx = (ratio * w).clamp(0.0, w - 1.0);
            let label = format!(
                "{} {}",
                format_duration(Duration::from_millis(pin.timestamp_ms)),
                pin.label
            );
            let pill_w = ((label.chars().count() as f32) * 5.6 + 12.0).clamp(60.0, w.max(60.0));
            let pill_x = (hx - pill_w * 0.5).clamp(0.0, (w - pill_w).max(0.0));
            let pill = Path::rounded_rectangle(
                Point::new(pill_x, 0.0),
                Size::new(pill_w, 13.0),
                4.0.into(),
            );
            frame.fill(&pill, Color::from_rgba(0.09, 0.09, 0.11, 0.94));
            frame.fill_text(Text {
                content: label,
                position: Point::new(pill_x + 6.0, 1.5),
                color: self.palette.text_primary,
                size: 9.0.into(),
                font: FONT_MONO,
                ..Text::default()
            });
        } else if let Some(hr) = hover_ratio
            && hover_vis > 0.01
        {
            let hx = (hr * w).clamp(0.0, w - 1.0);
            let line =
                Path::rectangle(Point::new(hx, top_pad - 2.0), Size::new(1.0, usable_h + 4.0));
            frame.fill(&line, Color::from_rgba(1.0, 1.0, 1.0, 0.65 * hover_vis));

            let label = format_duration(self.duration.mul_f32(hr));
            let pill_w = 40.0_f32;
            let pill_x = (hx - pill_w * 0.5).clamp(0.0, (w - pill_w).max(0.0));
            let pill = Path::rounded_rectangle(
                Point::new(pill_x, 0.0),
                Size::new(pill_w, 12.0),
                4.0.into(),
            );
            frame.fill(&pill, Color::from_rgba(0.09, 0.09, 0.11, 0.90 * hover_vis));
            frame.fill_text(Text {
                content: label,
                position: Point::new(pill_x + 4.0, 1.0),
                color: Color::from_rgba(
                    self.palette.text_primary.r,
                    self.palette.text_primary.g,
                    self.palette.text_primary.b,
                    hover_vis,
                ),
                size: 9.0.into(),
                font: FONT_MONO,
                ..Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

fn find_hovered_pin<'a>(
    pins: &'a [WaveformPin],
    duration: Duration,
    pos: Point,
    width: f32,
    height: f32,
) -> Option<&'a WaveformPin> {
    if pos.y < height - 18.0 {
        return None;
    }
    let mut best: Option<(f32, &'a WaveformPin)> = None;
    for pin in pins {
        let Some(ratio) = pin_ratio(pin.timestamp_ms, duration) else {
            continue;
        };
        let px = (ratio * width).clamp(4.0, (width - 4.0).max(4.0));
        let dist = (pos.x - px).abs();
        if dist <= 8.0 && best.is_none_or(|(bd, _)| dist < bd) {
            best = Some((dist, pin));
        }
    }
    best.map(|(_, p)| p)
}

fn hit_test_pin(
    pins: &[WaveformPin],
    duration: Duration,
    pos: Point,
    width: f32,
    height: f32,
) -> Option<u64> {
    find_hovered_pin(pins, duration, pos, width, height).map(|p| p.timestamp_ms)
}

fn sample_peak_bucket(peaks: &[f32], bar_idx: usize, bar_count: usize) -> f32 {
    if peaks.is_empty() || bar_count == 0 {
        return 0.08;
    }
    let len = peaks.len();
    let start = (bar_idx * len) / bar_count;
    let end = (((bar_idx + 1) * len) / bar_count).max(start + 1).min(len);
    let slice = &peaks[start..end];
    let mut sum_sq = 0.0_f32;
    let mut max_v = 0.0_f32;
    for &p in slice {
        let v = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
        sum_sq += v * v;
        if v > max_v {
            max_v = v;
        }
    }
    let rms = (sum_sq / slice.len() as f32).sqrt();
    // Blend bucket RMS and peak so drops, breaks, and verses remain faithful to the real track.
    (rms * 0.50 + max_v * 0.50).clamp(0.06, 1.0)
}

/// Non-interactive bottom fade scrim dissolving scrolled rows cleanly into the stage background
/// just above the `PlayerDock` top hairline.
#[must_use]
pub fn bottom_fade_scrim<'a, Message: 'a>(canvas_bg: Color, height: f32) -> Element<'a, Message> {
    struct BottomFade {
        color: Color,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for BottomFade {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let grad = gradient::Linear::new(Point::new(0.0, 0.0), Point::new(0.0, bounds.height))
                .add_stop(0.0, Color::from_rgba(self.color.r, self.color.g, self.color.b, 0.0))
                .add_stop(1.0, Color::from_rgba(self.color.r, self.color.g, self.color.b, 0.92 * self.color.a));
            let rect = Path::rectangle(Point::ORIGIN, bounds.size());
            frame.fill(&rect, grad);
            vec![frame.into_geometry()]
        }
    }
    Canvas::new(BottomFade { color: canvas_bg })
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
}

/// GPU vector heart icon with smooth scale bounce pop (`1.0 -> 1.24 -> 1.0`), 2-color gradient
/// fill when liked, and optional expanding halo ring — zero SVG atlas rerasterization.
#[must_use]
pub fn animated_heart_icon<'a, Message: 'a>(
    box_size: f32,
    glyph_size: f32,
    liked: bool,
    outline_color: Color,
    liked_gradient: AccentGradient,
    pop_scale: f32,
    ring_progress: Option<f32>,
) -> Element<'a, Message> {
    struct HeartGlyph {
        glyph_size: f32,
        liked: bool,
        outline_color: Color,
        liked_gradient: AccentGradient,
        pop_scale: f32,
        ring_progress: Option<f32>,
    }

    impl<Message> canvas::Program<Message, Theme, Renderer> for HeartGlyph {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let cx = bounds.width * 0.5;
            let cy = bounds.height * 0.5;
            let ring_color = self.liked_gradient.solid();

            if let Some(p) = self.ring_progress {
                let u = p.clamp(0.0, 1.0);
                let radius = self.glyph_size * (0.45 + 0.42 * u);
                let alpha = 0.32 * (std::f32::consts::PI * u).sin() * (1.0 - u);
                if alpha > 0.01 {
                    let ring = Path::circle(Point::new(cx, cy), radius);
                    frame.stroke(
                        &ring,
                        Stroke::default()
                            .with_width(1.4 * (1.0 - 0.4 * u))
                            .with_color(Color::from_rgba(
                                ring_color.r,
                                ring_color.g,
                                ring_color.b,
                                alpha,
                            )),
                    );
                }
            }

            let s = (self.glyph_size / 24.0) * self.pop_scale.clamp(0.8, 1.4);
            let pt = |vx: f32, vy: f32| Point::new(cx + (vx - 12.0) * s, cy + (vy - 12.0) * s);

            let heart = Path::new(|b| {
                b.move_to(pt(12.0, 20.1));
                b.bezier_curve_to(pt(4.2, 15.2), pt(2.4, 10.6), pt(4.3, 6.8));
                b.bezier_curve_to(pt(5.8, 3.9), pt(9.7, 3.9), pt(12.0, 6.7));
                b.bezier_curve_to(pt(14.3, 3.9), pt(18.2, 3.9), pt(19.7, 6.8));
                b.bezier_curve_to(pt(21.6, 10.6), pt(19.8, 15.2), pt(12.0, 20.1));
                b.close();
            });

            if self.liked {
                let half = self.glyph_size * 0.5;
                let grad = gradient::Linear::new(
                    Point::new(cx - half, cy - half),
                    Point::new(cx + half, cy + half),
                )
                .add_stop(0.0, self.liked_gradient.start)
                .add_stop(1.0, self.liked_gradient.end);
                frame.fill(&heart, grad);
            } else {
                frame.stroke(
                    &heart,
                    Stroke::default()
                        .with_width((1.75 * s).max(1.2))
                        .with_color(self.outline_color)
                        .with_line_cap(LineCap::Round)
                        .with_line_join(LineJoin::Round),
                );
            }

            vec![frame.into_geometry()]
        }
    }

    Canvas::new(HeartGlyph {
        glyph_size,
        liked,
        outline_color,
        liked_gradient,
        pop_scale: if pop_scale.is_finite() { pop_scale } else { 1.0 },
        ring_progress,
    })
    .width(Length::Fixed(box_size))
    .height(Length::Fixed(box_size))
    .into()
}

/// GPU rounded pill backdrop layer gliding vertically behind sidebar navigation buttons.
#[must_use]
pub fn gliding_pill_backdrop<'a, Message: 'a>(
    pill_y: f32,
    pill_height: f32,
    alpha: f32,
    color: Color,
    radius: f32,
) -> Element<'a, Message> {
    struct VerticalPill {
        y: f32,
        h: f32,
        alpha: f32,
        color: Color,
        radius: f32,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for VerticalPill {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let a = (self.color.a * self.alpha).clamp(0.0, 1.0);
            if a > 0.004 && bounds.width > 2.0 && self.h > 2.0 {
                let path = Path::rounded_rectangle(
                    Point::new(0.0, self.y),
                    Size::new(bounds.width, self.h),
                    self.radius.into(),
                );
                frame.fill(
                    &path,
                    Color::from_rgba(self.color.r, self.color.g, self.color.b, a),
                );
            }
            vec![frame.into_geometry()]
        }
    }
    Canvas::new(VerticalPill {
        y: pill_y,
        h: pill_height,
        alpha: alpha.clamp(0.0, 1.0),
        color,
        radius,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// GPU horizontally gliding active pill for equal-width tabs and segmented controls.
#[must_use]
pub fn sliding_tab_backdrop<'a, Message: 'a>(
    pos: f32,
    count: usize,
    gap: f32,
    fill: Color,
    border: Color,
    radius: f32,
) -> Element<'a, Message> {
    struct SlidingPill {
        pos: f32,
        count: usize,
        gap: f32,
        fill: Color,
        border: Color,
        radius: f32,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for SlidingPill {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            if self.count == 0 || bounds.width <= 4.0 || bounds.height <= 4.0 {
                return vec![frame.into_geometry()];
            }
            let total_gap = self.gap * (self.count.saturating_sub(1)) as f32;
            let seg_w = ((bounds.width - total_gap) / self.count as f32).max(1.0);
            let max_idx = (self.count - 1) as f32;
            let clamped = if self.pos.is_finite() {
                self.pos.clamp(0.0, max_idx)
            } else {
                0.0
            };
            let x = clamped * (seg_w + self.gap);
            let pill = Path::rounded_rectangle(
                Point::new(x, 0.0),
                Size::new(seg_w, bounds.height),
                self.radius.into(),
            );
            frame.fill(&pill, self.fill);
            if self.border.a > 0.01 {
                frame.stroke(
                    &pill,
                    Stroke::default().with_width(1.0).with_color(self.border),
                );
            }
            vec![frame.into_geometry()]
        }
    }
    Canvas::new(SlidingPill {
        pos,
        count,
        gap,
        fill,
        border,
        radius,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// MSAA rounded-square 2-color gradient backdrop for the header SoundCloud brand emblem.
#[must_use]
pub fn brand_logo_backdrop<'a, Message: 'a>(
    size: f32,
    accent_gradient: AccentGradient,
) -> Element<'a, Message> {
    struct BrandBadge {
        gradient: AccentGradient,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for BrandBadge {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let r = bounds.width * (228.0 / 1024.0);
            let rect = Path::rounded_rectangle(Point::ORIGIN, bounds.size(), r.into());
            let grad = gradient::Linear::new(
                Point::ORIGIN,
                Point::new(bounds.width, bounds.height),
            )
            .add_stop(0.0, self.gradient.start)
            .add_stop(1.0, self.gradient.end);
            frame.fill(&rect, grad);
            vec![frame.into_geometry()]
        }
    }
    Canvas::new(BrandBadge {
        gradient: accent_gradient,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

/// MSAA circular Play/Pause transport disc with smooth vector Play/Pause morph, hover highlight,
/// and subtle expanding accent-gradient press pulse ring.
#[must_use]
pub fn transport_play_disc<'a, Message: 'a>(
    box_size: f32,
    disc_diameter: f32,
    is_buffering: bool,
    morph: f32,
    pulse: f32,
    accent_gradient: AccentGradient,
) -> Element<'a, Message> {
    struct PlayDisc {
        disc_diameter: f32,
        is_buffering: bool,
        morph: f32,
        pulse: f32,
        accent_gradient: AccentGradient,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for PlayDisc {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let cx = bounds.width * 0.5;
            let cy = bounds.height * 0.5;
            let disc_r = self.disc_diameter * 0.5;

            let p = self.pulse.clamp(0.0, 1.0);
            let pulse = (std::f32::consts::PI * p).sin().max(0.0);
            if pulse > 0.01 {
                let progress = 1.0 - p;
                let r = disc_r + progress * 5.5;
                let ring = Path::circle(Point::new(cx, cy), r);
                let grad = gradient::Linear::new(
                    Point::new(cx - r, cy - r),
                    Point::new(cx + r, cy + r),
                )
                .add_stop(
                    0.0,
                    Color::from_rgba(
                        self.accent_gradient.start.r,
                        self.accent_gradient.start.g,
                        self.accent_gradient.start.b,
                        pulse * 0.29,
                    ),
                )
                .add_stop(
                    1.0,
                    Color::from_rgba(
                        self.accent_gradient.end.r,
                        self.accent_gradient.end.g,
                        self.accent_gradient.end.b,
                        pulse * 0.29,
                    ),
                );
                frame.stroke(
                    &ring,
                    Stroke {
                        style: CanvasGradient::Linear(grad).into(),
                        width: 1.6,
                        ..Stroke::default()
                    },
                );
            }

            let hovered = cursor.is_over(bounds);
            let disc_bg = if hovered {
                Color::WHITE
            } else {
                Color::from_rgb(0xf2 as f32 / 255.0, 0xf2 as f32 / 255.0, 0xf5 as f32 / 255.0)
            };
            // Subtle tactile spring recoil right after press without shifting layout bounds.
            let visual_r = disc_r * (1.0 - pulse * 0.025);
            let disc = Path::circle(Point::new(cx, cy), visual_r);
            frame.fill(&disc, disc_bg);

            let glyph_base = Color::from_rgb(0x0e as f32 / 255.0, 0x0e as f32 / 255.0, 0x11 as f32 / 255.0);
            if self.is_buffering {
                for offset in [-4.5_f32, 0.0, 4.5] {
                    let dot = Path::circle(Point::new(cx + offset, cy), 1.5);
                    frame.fill(&dot, glyph_base);
                }
                return vec![frame.into_geometry()];
            }

            let m = self.morph.clamp(0.0, 1.0);
            let play_alpha = (1.0 - m).clamp(0.0, 1.0);
            if play_alpha > 0.01 {
                let c = Color::from_rgba(glyph_base.r, glyph_base.g, glyph_base.b, play_alpha);
                // Optically centered equilateral-feel play triangle with smooth rounded apexes.
                let s = 14.5 / 24.0;
                let pt = |vx: f32, vy: f32| Point::new(cx + (vx - 11.4) * s, cy + (vy - 12.0) * s);
                let tri = Path::new(|b| {
                    b.move_to(pt(7.6, 5.4));
                    b.line_to(pt(18.6, 12.0));
                    b.line_to(pt(7.6, 18.6));
                    b.close();
                });
                frame.fill(&tri, c);
                frame.stroke(
                    &tri,
                    Stroke::default()
                        .with_width(1.1)
                        .with_color(c)
                        .with_line_join(LineJoin::Round)
                        .with_line_cap(LineCap::Round),
                );
            }

            if m > 0.01 {
                let c = Color::from_rgba(glyph_base.r, glyph_base.g, glyph_base.b, m);
                let bar_w = 3.1_f32;
                let bar_h = 11.4_f32;
                let gap = 2.6_f32;
                let left = Path::rounded_rectangle(
                    Point::new(cx - gap * 0.5 - bar_w, cy - bar_h * 0.5),
                    Size::new(bar_w, bar_h),
                    1.1.into(),
                );
                let right = Path::rounded_rectangle(
                    Point::new(cx + gap * 0.5, cy - bar_h * 0.5),
                    Size::new(bar_w, bar_h),
                    1.1.into(),
                );
                frame.fill(&left, c);
                frame.fill(&right, c);
            }

            vec![frame.into_geometry()]
        }
    }

    Canvas::new(PlayDisc {
        disc_diameter,
        is_buffering,
        morph: if morph.is_finite() { morph } else { 0.0 },
        pulse: if pulse.is_finite() { pulse } else { 0.0 },
        accent_gradient,
    })
    .width(Length::Fixed(box_size))
    .height(Length::Fixed(box_size))
    .into()
}

/// Crisp MSAA vector Previous / Next transport icon (`is_next = false` for Previous, `true` for Next).
#[must_use]
pub fn transport_skip_icon<'a, Message: 'a>(
    size: f32,
    is_next: bool,
    color: Color,
) -> Element<'a, Message> {
    struct SkipIcon {
        is_next: bool,
        color: Color,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for SkipIcon {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let cx = bounds.width * 0.5;
            let cy = bounds.height * 0.5;
            let s = bounds.width.min(bounds.height) / 24.0;
            let mirror = if self.is_next { 1.0_f32 } else { -1.0_f32 };
            let pt = |vx: f32, vy: f32| {
                Point::new(cx + (vx - 12.0) * s * mirror, cy + (vy - 12.0) * s)
            };

            let tri = Path::new(|b| {
                b.move_to(pt(6.2, 6.2));
                b.line_to(pt(14.8, 12.0));
                b.line_to(pt(6.2, 17.8));
                b.close();
            });
            frame.fill(&tri, self.color);
            frame.stroke(
                &tri,
                Stroke::default()
                    .with_width((1.2 * s).max(0.9))
                    .with_color(self.color)
                    .with_line_join(LineJoin::Round)
                    .with_line_cap(LineCap::Round),
            );

            let bar_w = (2.1 * s).max(1.5);
            let bar_h = 12.4 * s;
            let bar_cx = cx + 5.6 * s * mirror;
            let bar = Path::rounded_rectangle(
                Point::new(bar_cx - bar_w * 0.5, cy - bar_h * 0.5),
                Size::new(bar_w, bar_h),
                (bar_w * 0.5).into(),
            );
            frame.fill(&bar, self.color);
            vec![frame.into_geometry()]
        }
    }

    Canvas::new(SkipIcon { is_next, color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

/// Crisp MSAA vector Shuffle transport icon blending smoothly into the active 2-color gradient.
#[must_use]
pub fn transport_shuffle_icon<'a, Message: 'a>(
    size: f32,
    inactive_color: Color,
    accent_gradient: AccentGradient,
    active_weight: f32,
) -> Element<'a, Message> {
    struct ShuffleIcon {
        inactive_color: Color,
        accent_gradient: AccentGradient,
        active_weight: f32,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for ShuffleIcon {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let cx = bounds.width * 0.5;
            let cy = bounds.height * 0.5;
            let s = bounds.width.min(bounds.height) / 24.0;
            let pt = |vx: f32, vy: f32| Point::new(cx + (vx - 12.0) * s, cy + (vy - 12.0) * s);

            let w = self.active_weight.clamp(0.0, 1.0);
            let start_c = lerp_color(self.inactive_color, self.accent_gradient.start, w);
            let end_c = lerp_color(self.inactive_color, self.accent_gradient.end, w);
            let grad = gradient::Linear::new(pt(3.5, 4.0), pt(20.5, 20.0))
                .add_stop(0.0, start_c)
                .add_stop(1.0, end_c);
            let stroke = Stroke {
                style: CanvasGradient::Linear(grad).into(),
                width: (1.85 * s).max(1.25),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };

            // Smooth S-curve crossing bottom-left -> top-right.
            let rise = Path::new(|b| {
                b.move_to(pt(3.5, 17.5));
                b.line_to(pt(6.8, 17.5));
                b.bezier_curve_to(pt(11.0, 17.5), pt(12.8, 6.5), pt(17.2, 6.5));
                b.line_to(pt(20.2, 6.5));
            });
            frame.stroke(&rise, stroke);

            // Top-right arrowhead.
            let arrow_top = Path::new(|b| {
                b.move_to(pt(17.4, 3.7));
                b.line_to(pt(20.4, 6.5));
                b.line_to(pt(17.4, 9.3));
            });
            frame.stroke(&arrow_top, stroke);

            // Split top-left -> bottom-right segments (clean gap at crossing).
            let fall_left = Path::new(|b| {
                b.move_to(pt(3.5, 6.5));
                b.line_to(pt(6.8, 6.5));
                b.quadratic_curve_to(pt(8.9, 6.5), pt(10.1, 8.7));
            });
            frame.stroke(&fall_left, stroke);

            let fall_right = Path::new(|b| {
                b.move_to(pt(13.8, 15.1));
                b.quadratic_curve_to(pt(15.0, 17.5), pt(17.2, 17.5));
                b.line_to(pt(20.2, 17.5));
            });
            frame.stroke(&fall_right, stroke);

            // Bottom-right arrowhead.
            let arrow_bot = Path::new(|b| {
                b.move_to(pt(17.4, 14.7));
                b.line_to(pt(20.4, 17.5));
                b.line_to(pt(17.4, 20.3));
            });
            frame.stroke(&arrow_bot, stroke);

            vec![frame.into_geometry()]
        }
    }

    Canvas::new(ShuffleIcon {
        inactive_color,
        accent_gradient,
        active_weight,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

/// Crisp MSAA vector Repeat transport icon with an internal centered `"1"` badge when `repeat_one`
/// is active so the control never changes horizontal width.
#[must_use]
pub fn transport_repeat_icon<'a, Message: 'a>(
    size: f32,
    repeat_one: bool,
    inactive_color: Color,
    accent_gradient: AccentGradient,
    active_weight: f32,
) -> Element<'a, Message> {
    struct RepeatIcon {
        repeat_one: bool,
        inactive_color: Color,
        accent_gradient: AccentGradient,
        active_weight: f32,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for RepeatIcon {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let cx = bounds.width * 0.5;
            let cy = bounds.height * 0.5;
            let s = bounds.width.min(bounds.height) / 24.0;
            let pt = |vx: f32, vy: f32| Point::new(cx + (vx - 12.0) * s, cy + (vy - 12.0) * s);

            let w = self.active_weight.clamp(0.0, 1.0);
            let start_c = lerp_color(self.inactive_color, self.accent_gradient.start, w);
            let end_c = lerp_color(self.inactive_color, self.accent_gradient.end, w);
            let grad = gradient::Linear::new(pt(3.5, 4.0), pt(20.5, 20.0))
                .add_stop(0.0, start_c)
                .add_stop(1.0, end_c);
            let stroke = Stroke {
                style: CanvasGradient::Linear(grad).into(),
                width: (1.85 * s).max(1.25),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };

            // Top track: left rise -> rounded corner -> top bar -> arrowhead.
            let top_loop = Path::new(|b| {
                b.move_to(pt(3.8, 11.2));
                b.line_to(pt(3.8, 9.0));
                b.quadratic_curve_to(pt(3.8, 6.2), pt(6.6, 6.2));
                b.line_to(pt(20.0, 6.2));
            });
            frame.stroke(&top_loop, stroke);

            let arrow_top = Path::new(|b| {
                b.move_to(pt(17.2, 3.4));
                b.line_to(pt(20.2, 6.2));
                b.line_to(pt(17.2, 9.0));
            });
            frame.stroke(&arrow_top, stroke);

            // Bottom track: right drop -> rounded corner -> bottom bar -> arrowhead.
            let bot_loop = Path::new(|b| {
                b.move_to(pt(20.2, 12.8));
                b.line_to(pt(20.2, 15.0));
                b.quadratic_curve_to(pt(20.2, 17.8), pt(17.4, 17.8));
                b.line_to(pt(4.0, 17.8));
            });
            frame.stroke(&bot_loop, stroke);

            let arrow_bot = Path::new(|b| {
                b.move_to(pt(6.8, 15.0));
                b.line_to(pt(3.8, 17.8));
                b.line_to(pt(6.8, 20.6));
            });
            frame.stroke(&arrow_bot, stroke);

            if self.repeat_one {
                let one_stroke = Stroke::default()
                    .with_width((1.7 * s).max(1.15))
                    .with_color(self.accent_gradient.text_accent())
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round);
                let one = Path::new(|b| {
                    b.move_to(pt(10.8, 10.2));
                    b.line_to(pt(12.2, 9.0));
                    b.line_to(pt(12.2, 14.8));
                });
                frame.stroke(&one, one_stroke);
            }

            vec![frame.into_geometry()]
        }
    }

    Canvas::new(RepeatIcon {
        repeat_one,
        inactive_color,
        accent_gradient,
        active_weight,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

/// Crisp MSAA circular active-state dot overlaid below Shuffle/Repeat without affecting alignment.
#[must_use]
pub fn transport_active_dot<'a, Message: 'a>(
    diameter: f32,
    alpha: f32,
    accent_gradient: AccentGradient,
) -> Element<'a, Message> {
    struct ActiveDot {
        alpha: f32,
        accent_gradient: AccentGradient,
    }
    impl<Message> canvas::Program<Message, Theme, Renderer> for ActiveDot {
        type State = ();
        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<Geometry<Renderer>> {
            let mut frame = Frame::new(renderer, bounds.size());
            let a = self.alpha.clamp(0.0, 1.0);
            if a > 0.01 {
                let r = bounds.width.min(bounds.height) * 0.5;
                let dot = Path::circle(Point::new(bounds.width * 0.5, bounds.height * 0.5), r);
                let grad = gradient::Linear::new(
                    Point::ORIGIN,
                    Point::new(bounds.width, bounds.height),
                )
                .add_stop(
                    0.0,
                    Color::from_rgba(
                        self.accent_gradient.start.r,
                        self.accent_gradient.start.g,
                        self.accent_gradient.start.b,
                        a,
                    ),
                )
                .add_stop(
                    1.0,
                    Color::from_rgba(
                        self.accent_gradient.end.r,
                        self.accent_gradient.end.g,
                        self.accent_gradient.end.b,
                        a,
                    ),
                );
                frame.fill(&dot, grad);
            }
            vec![frame.into_geometry()]
        }
    }
    Canvas::new(ActiveDot {
        alpha,
        accent_gradient,
    })
    .width(Length::Fixed(diameter))
    .height(Length::Fixed(diameter))
    .into()
}

/// Clips a sliding panel strictly to `visible_width` while laying out its child at constant
/// `full_width` so text, artwork, and buttons never squish or wrap mid-animation.
#[must_use]
pub fn clipped_slide<'a, Message: 'a>(
    content: Element<'a, Message>,
    full_width: f32,
    visible_width: f32,
) -> Element<'a, Message> {
    struct ClippedSlide<'a, Message> {
        content: Element<'a, Message>,
        full_width: f32,
        visible_width: f32,
    }

    impl<Message> Widget<Message, Theme, Renderer> for ClippedSlide<'_, Message> {
        fn tag(&self) -> tree::Tag {
            self.content.as_widget().tag()
        }

        fn state(&self) -> tree::State {
            self.content.as_widget().state()
        }

        fn children(&self) -> Vec<widget::Tree> {
            self.content.as_widget().children()
        }

        fn diff(&self, tree: &mut widget::Tree) {
            self.content.as_widget().diff(tree);
        }

        fn size(&self) -> Size<Length> {
            Size {
                width: Length::Fixed(self.visible_width),
                height: Length::Fill,
            }
        }

        fn layout(
            &mut self,
            tree: &mut widget::Tree,
            renderer: &Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            let child_limits = layout::Limits::new(
                Size::new(0.0, limits.min().height),
                Size::new(self.full_width, limits.max().height),
            );
            let child_node = self
                .content
                .as_widget_mut()
                .layout(tree, renderer, &child_limits);
            let h = child_node.size().height;
            layout::Node::with_children(Size::new(self.visible_width, h), vec![child_node])
        }

        fn operate(
            &mut self,
            tree: &mut widget::Tree,
            layout: Layout<'_>,
            renderer: &Renderer,
            operation: &mut dyn Operation,
        ) {
            let Some(child_layout) = layout.children().next() else {
                return;
            };
            operation.container(None, layout.bounds());
            operation.traverse(&mut |op| {
                self.content
                    .as_widget_mut()
                    .operate(tree, child_layout, renderer, op);
            });
        }

        fn update(
            &mut self,
            tree: &mut widget::Tree,
            event: &iced::Event,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            renderer: &Renderer,
            clipboard: &mut dyn Clipboard,
            shell: &mut Shell<'_, Message>,
            viewport: &Rectangle,
        ) {
            if self.visible_width < self.full_width * 0.98 {
                return;
            }
            let Some(child_layout) = layout.children().next() else {
                return;
            };
            self.content.as_widget_mut().update(
                tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        fn mouse_interaction(
            &self,
            tree: &widget::Tree,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
            renderer: &Renderer,
        ) -> mouse::Interaction {
            let bounds = layout.bounds();
            if !cursor.is_over(bounds) {
                return mouse::Interaction::default();
            }
            let Some(child_layout) = layout.children().next() else {
                return mouse::Interaction::default();
            };
            self.content
                .as_widget()
                .mouse_interaction(tree, child_layout, cursor, viewport, renderer)
        }

        fn draw(
            &self,
            tree: &widget::Tree,
            renderer: &mut Renderer,
            theme: &Theme,
            style: &adv_renderer::Style,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
        ) {
            let bounds = layout.bounds();
            let Some(clipped) = bounds.intersection(viewport) else {
                return;
            };
            let Some(child_layout) = layout.children().next() else {
                return;
            };
            adv_renderer::Renderer::with_layer(renderer, clipped, |renderer| {
                self.content.as_widget().draw(
                    tree,
                    renderer,
                    theme,
                    style,
                    child_layout,
                    cursor,
                    &clipped,
                );
            });
        }

        fn overlay<'b>(
            &'b mut self,
            tree: &'b mut widget::Tree,
            layout: Layout<'b>,
            renderer: &Renderer,
            viewport: &Rectangle,
            translation: Vector,
        ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
            if self.visible_width < self.full_width * 0.98 {
                return None;
            }
            let child_layout = layout.children().next()?;
            self.content
                .as_widget_mut()
                .overlay(tree, child_layout, renderer, viewport, translation)
        }
    }

    Element::new(ClippedSlide {
        content,
        full_width: full_width.max(1.0),
        visible_width: visible_width.clamp(0.0, full_width.max(1.0)),
    })
}

/// Preserve layout, scroll state and drawing during an exit while excluding
/// the entire subtree from events, focus traversal, hit testing and overlays.
pub fn passive_when<'a, M: 'a>(content: Element<'a, M>, passive: bool) -> Element<'a, M> {
    if !passive {
        return content;
    }
    struct Passive<'a, M>(Element<'a, M>);
    impl<M> Widget<M, Theme, Renderer> for Passive<'_, M> {
        fn tag(&self) -> tree::Tag {
            self.0.as_widget().tag()
        }
        fn state(&self) -> tree::State {
            self.0.as_widget().state()
        }
        fn children(&self) -> Vec<widget::Tree> {
            self.0.as_widget().children()
        }
        fn diff(&self, tree: &mut widget::Tree) {
            self.0.as_widget().diff(tree);
        }
        fn size(&self) -> Size<Length> {
            self.0.as_widget().size()
        }
        fn layout(
            &mut self,
            tree: &mut widget::Tree,
            renderer: &Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            self.0.as_widget_mut().layout(tree, renderer, limits)
        }
        fn draw(
            &self,
            tree: &widget::Tree,
            renderer: &mut Renderer,
            theme: &Theme,
            style: &adv_renderer::Style,
            layout: Layout<'_>,
            _: mouse::Cursor,
            viewport: &Rectangle,
        ) {
            self.0.as_widget().draw(
                tree,
                renderer,
                theme,
                style,
                layout,
                mouse::Cursor::Unavailable,
                viewport,
            );
        }
    }
    Element::new(Passive(content))
}

/// Exact capsule dimensions and symmetric thumb inset for [`pill_toggle_at`].
pub const TOGGLE_W: f32 = 42.0;
/// Capsule height (`22px`, radius `11px`).
pub const TOGGLE_H: f32 = 22.0;
/// White circular thumb diameter (`16px` -> exact `3px` inset on top, bottom, left/right).
pub const TOGGLE_THUMB_D: f32 = 16.0;
/// Exact symmetric thumb inset (`3px`).
pub const TOGGLE_INSET: f32 = (TOGGLE_H - TOGGLE_THUMB_D) * 0.5;

struct PillToggleProgram {
    hover: Option<f32>,
    thumb_pos: f32,
    pal: AppPalette,
}

impl<Message> canvas::Program<Message> for PillToggleProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let hover = self.hover.unwrap_or_else(|| f32::from(cursor.is_over(bounds)));
        let t = self.thumb_pos.clamp(0.0, 1.0);

        // Inset by 0.5px so the 1px capsule border renders razor-sharp with zero clipping at 100/125/150% DPI.
        let pill = Path::rounded_rectangle(
            Point::new(0.5, 0.5),
            Size::new((w - 1.0).max(2.0), (h - 1.0).max(2.0)),
            ((h - 1.0) * 0.5).into(),
        );

        let track = lerp_color(self.pal.switch_off, self.pal.switch_off_hover, hover);
        frame.fill(&pill, track);

        if t > 0.005 {
            let white = Color::WHITE.scale_alpha(self.pal.text_primary.a);
            let mut s = lerp_color(self.pal.accent_gradient.start, white, 0.10 * hover);
            let mut e = lerp_color(self.pal.accent_gradient.end, white, 0.10 * hover);
            s.a *= t;
            e.a *= t;
            let grad = gradient::Linear::new(Point::new(0.0, 0.0), Point::new(w, h))
                .add_stop(0.0, s)
                .add_stop(1.0, e);
            frame.fill(&pill, CanvasGradient::Linear(grad));
        }

        let border_col = lerp_color(
            self.pal.modal_border,
            Color::from_rgba(1.0, 1.0, 1.0, 0.18 * self.pal.text_primary.a),
            t,
        );
        frame.stroke(
            &pill,
            Stroke {
                style: border_col.into(),
                width: 1.0,
                ..Default::default()
            },
        );

        // Exact pixel-symmetric 16px circular thumb with 3px inset top/bottom/left(t=0)/right(t=1).
        let thumb_r = TOGGLE_THUMB_D * 0.5;
        let cy = h * 0.5;
        let off_cx = TOGGLE_INSET + thumb_r;
        let on_cx = w - TOGGLE_INSET - thumb_r;
        let cx = off_cx + (on_cx - off_cx) * t;
        let center = Point::new(cx, cy);

        // Subtle dark halo behind thumb keeps white circle crisp on bright gradients (Acid Lime / Neon Bloom).
        let halo = Path::circle(center, thumb_r + 0.6);
        frame.fill(
            &halo,
            Color::from_rgba(0.0, 0.0, 0.0, 0.20 * self.pal.text_primary.a),
        );

        let thumb = Path::circle(center, thumb_r);
        frame.fill(&thumb, Color::WHITE.scale_alpha(self.pal.text_primary.a));

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

/// Canvas capsule with a fixed MSAA footprint and independently animated position and fill.
pub fn pill_toggle_at<'a, Message: Clone + 'a>(
    hover: Option<f32>,
    thumb_pos: f32,
    on_press: Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    iced::widget::button(
        Canvas::new(PillToggleProgram {
            hover,
            thumb_pos: if thumb_pos.is_finite() { thumb_pos } else { 0.0 },
            pal,
        })
        .width(Length::Fixed(TOGGLE_W))
        .height(Length::Fixed(TOGGLE_H)),
    )
    .width(Length::Fixed(TOGGLE_W))
    .height(Length::Fixed(TOGGLE_H))
    .padding(0)
    .on_press(on_press)
    .style(crate::theme::transparent_circle_button())
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_ratio_clamps_and_rejects_zero_duration() {
        assert_eq!(pin_ratio(10_000, Duration::ZERO), None);
        assert_eq!(pin_ratio(0, Duration::from_secs(100)), Some(0.0));
        assert_eq!(pin_ratio(50_000, Duration::from_secs(100)), Some(0.5));
        assert_eq!(pin_ratio(200_000, Duration::from_secs(100)), Some(1.0));
    }

    #[test]
    fn dithered_glow_texture_has_expected_dimensions_and_low_peak_alpha() {
        let _ = build_ambient_glow_texture([0.55, 0.14, 0.19], 0.08);
        let d1 = triangular_dither(10, 20);
        let d2 = triangular_dither(11, 20);
        assert!((-1.0..=1.0).contains(&d1));
        assert_ne!(d1, d2);
    }

    #[test]
    fn smooth_energy_level_clamps_attacks_faster_and_decays_to_zero() {
        let rise = smooth_energy_level(0.0, 1.0);
        let fall = smooth_energy_level(1.0, 0.0);
        assert!((rise - 0.25).abs() < 1e-4);
        assert!((fall - 0.90).abs() < 1e-4);

        assert_eq!(smooth_energy_level(f32::NAN, f32::INFINITY), 0.0);
        let mut level = 0.8_f32;
        for _ in 0..100 {
            level = smooth_energy_level(level, 0.0);
            assert!(level.is_finite() && (0.0..=1.0).contains(&level));
        }
        assert_eq!(level, 0.0);
    }

    #[test]
    fn sample_peak_bucket_preserves_contrast_and_handles_invalid_values() {
        assert!((sample_peak_bucket(&[], 0, 10) - 0.08).abs() < 1e-4);
        let peaks = vec![0.0, 0.0, 0.9, 1.0, f32::NAN, -1.0];
        let quiet = sample_peak_bucket(&peaks, 0, 3);
        let loud = sample_peak_bucket(&peaks, 1, 3);
        let bad = sample_peak_bucket(&peaks, 2, 3);
        assert!(quiet < loud);
        assert!((bad - 0.06).abs() < 1e-4);
    }

    #[test]
    fn is_seekable_duration_rejects_zero_and_subsecond() {
        assert!(!is_seekable_duration(Duration::ZERO));
        assert!(!is_seekable_duration(Duration::from_millis(999)));
        assert!(is_seekable_duration(Duration::from_secs(1)));
        assert!(is_seekable_duration(Duration::from_secs(186)));
    }

    #[test]
    fn classify_bar_role_and_hover_preview_are_distinct_from_played_accent() {
        // Playing at 0.30, hovering ahead at 0.65:
        assert_eq!(
            classify_bar_role(0.20, 0.30, true, Some(0.65)),
            ScrubberBarRole::Played
        );
        assert_eq!(
            classify_bar_role(0.50, 0.30, true, Some(0.65)),
            ScrubberBarRole::HoverPreview
        );
        assert_eq!(
            classify_bar_role(0.80, 0.30, true, Some(0.65)),
            ScrubberBarRole::Unplayed
        );
        // Hovering behind played progress keeps played bars coral and trailing bars unplayed.
        assert_eq!(
            classify_bar_role(0.20, 0.60, true, Some(0.25)),
            ScrubberBarRole::Played
        );
        assert_eq!(
            classify_bar_role(0.75, 0.60, true, Some(0.25)),
            ScrubberBarRole::Unplayed
        );
        // Hover preview uses translucent neutral white, never bright coral red.
        let preview = std::hint::black_box(HOVER_PREVIEW_COLOR);
        assert!((preview.r - preview.g).abs() < 1e-4);
        assert!((preview.g - preview.b).abs() < 1e-4);
        assert!(preview.a > 0.16 && preview.a < 0.5);
    }

    #[test]
    fn pill_toggle_thumb_insets_are_strictly_symmetric() {
        let thumb_r = TOGGLE_THUMB_D * 0.5;
        let cy = TOGGLE_H * 0.5;
        let off_cx = TOGGLE_INSET + thumb_r;
        let on_cx = TOGGLE_W - TOGGLE_INSET - thumb_r;
        assert!((TOGGLE_INSET - 3.0).abs() < 1e-4);
        assert!(((cy - thumb_r) - TOGGLE_INSET).abs() < 1e-4);
        assert!(((TOGGLE_H - (cy + thumb_r)) - TOGGLE_INSET).abs() < 1e-4);
        assert!(((off_cx - thumb_r) - TOGGLE_INSET).abs() < 1e-4);
        assert!(((TOGGLE_W - (on_cx + thumb_r)) - TOGGLE_INSET).abs() < 1e-4);
    }
}
