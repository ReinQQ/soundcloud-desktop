//! Visual effects driven by `wgpu` canvas geometry with strict `0 Hz` idle discipline:
//! - Passthrough falling snow overlay (`SnowField`, `snow_overlay`).
//! - Live PCM audio visualizer (`VisualizerState`, `visualizer_bars_widget`, `player_glow_overlay`,
//!   `cover_glow_ring`).

use crate::motion::lerp_color;
use crate::theme::AccentGradient;
use iced::mouse;
use iced::widget::canvas::{self, gradient, Canvas, Frame, Geometry, Gradient as CanvasGradient, Path};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use sc_audio::VISUALIZER_BANDS;
use sc_core::SnowMode;

const LIGHT_FLAKE_COUNT: usize = 44;
const HEAVY_FLAKE_COUNT: usize = 110;
const MAX_STEP_DT: f32 = 0.05;

#[derive(Debug, Clone, Copy)]
struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

/// Single deterministic falling 6-pointed crystalline snowflake particle.
///
/// Coordinates are stored normalized to the active viewport (`0.0..=1.0`) so resizing or exiting
/// Mini-Player mode never clusters particles into the previous smaller corner rectangle.
#[derive(Debug, Clone, Copy)]
pub struct SnowFlake {
    /// Normalized horizontal anchor position (`0.0..=1.0` across viewport width).
    pub x: f32,
    /// Normalized vertical position (`~0.0..=1.0` across viewport height, with small wrap margin).
    pub y: f32,
    /// Crystal outer arm radius in logical pixels.
    pub radius: f32,
    /// Vertical fall speed in logical pixels per second.
    pub speed_y: f32,
    /// Horizontal sinusoidal sway amplitude in logical pixels.
    pub sway_amp: f32,
    /// Angular sway frequency in radians per second.
    pub sway_freq: f32,
    /// Initial sine phase in radians.
    pub phase: f32,
    /// Instantaneous crystal rotation angle in radians (`0..TAU`).
    pub angle: f32,
    /// Per-flake gentle angular rotation speed in radians per second.
    pub spin_speed: f32,
    /// Subtle crisp white alpha opacity (`0.22..=0.68`).
    pub opacity: f32,
}

/// Computes the 6 symmetric radial arm endpoints (at `60°` intervals) for a crystalline flake.
#[must_use]
pub fn snowflake_arm_endpoints(center: Point, radius: f32, angle: f32) -> [Point; 6] {
    std::array::from_fn(|i| {
        let theta = angle + (i as f32) * (std::f32::consts::TAU / 6.0);
        Point::new(
            center.x + radius * theta.cos(),
            center.y + radius * theta.sin(),
        )
    })
}

/// Lightweight deterministic particle field for the falling snow overlay.
#[derive(Debug, Clone)]
pub struct SnowField {
    mode: SnowMode,
    flakes: Vec<SnowFlake>,
    elapsed: f32,
    rng: SplitMix64,
}

impl Default for SnowField {
    fn default() -> Self {
        Self::new()
    }
}

impl SnowField {
    /// Creates an inactive (`SnowMode::Off`) snow field with zero allocated particles.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            mode: SnowMode::Off,
            flakes: Vec::new(),
            elapsed: 0.0,
            rng: SplitMix64::new(0x5EED_5C00_2026_1221),
        }
    }

    /// Returns `true` when snow is actively enabled (`Light` or `Heavy`).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        !matches!(self.mode, SnowMode::Off)
    }

    /// Returns the currently active flake slice for testing.
    #[cfg(test)]
    #[must_use]
    pub fn flakes(&self) -> &[SnowFlake] {
        &self.flakes
    }

    /// Rebuilds or clears the particle population to match `mode`, uniformly scattered in `[0, 1]`.
    pub fn set_mode(&mut self, mode: SnowMode, _width: f32, _height: f32) {
        if self.mode == mode && (!self.flakes.is_empty() || mode == SnowMode::Off) {
            return;
        }
        self.mode = mode;
        let target_count = match mode {
            SnowMode::Off => {
                self.flakes.clear();
                self.elapsed = 0.0;
                return;
            }
            SnowMode::Light => LIGHT_FLAKE_COUNT,
            SnowMode::Heavy => HEAVY_FLAKE_COUNT,
        };
        self.flakes.clear();
        self.flakes.reserve(target_count);

        for _ in 0..target_count {
            let depth = self.rng.next_f32();
            let radius = match mode {
                SnowMode::Light => 2.2 + depth * 3.6,
                SnowMode::Heavy => 2.2 + depth * 4.8,
                SnowMode::Off => 2.0,
            };
            let speed_y = match mode {
                SnowMode::Light => 18.0 + depth * 30.0,
                SnowMode::Heavy => 24.0 + depth * 48.0,
                SnowMode::Off => 0.0,
            };
            let opacity = match mode {
                SnowMode::Light => 0.22 + depth * 0.34,
                SnowMode::Heavy => 0.26 + depth * 0.42,
                SnowMode::Off => 0.0,
            };
            let spin_dir = if self.rng.next_f32() < 0.5 { -1.0 } else { 1.0 };
            let spin_speed = spin_dir * self.rng.range(0.18, 0.85);
            self.flakes.push(SnowFlake {
                x: self.rng.next_f32(),
                y: self.rng.next_f32(),
                radius,
                speed_y,
                sway_amp: self.rng.range(7.0, 22.0) * (0.6 + 0.5 * depth),
                sway_freq: self.rng.range(0.60, 1.75),
                phase: self.rng.range(0.0, std::f32::consts::TAU),
                angle: self.rng.range(0.0, std::f32::consts::TAU),
                spin_speed,
                opacity,
            });
        }
    }

    /// Advances all flakes by `dt_secs` (clamped to `<= 50 ms`) in normalized viewport space.
    pub fn step(&mut self, dt_secs: f32, width: f32, height: f32) {
        if self.flakes.is_empty() || !dt_secs.is_finite() || dt_secs <= 0.0 {
            return;
        }
        let w = if width.is_finite() { width.max(320.0) } else { 1280.0 };
        let h = if height.is_finite() { height.max(240.0) } else { 720.0 };
        let dt = dt_secs.clamp(0.0, MAX_STEP_DT);
        self.elapsed = (self.elapsed + dt) % 10_000.0;

        for flake in &mut self.flakes {
            let y_margin = (flake.radius * 2.0 / h).min(0.08);
            let x_margin = (flake.sway_amp / w).min(0.08);
            flake.y += (flake.speed_y / h) * dt;
            // Gentle horizontal drift + slow crystal rotation.
            flake.x += (flake.speed_y * 0.09 / w) * dt;
            flake.angle = (flake.angle + flake.spin_speed * dt).rem_euclid(std::f32::consts::TAU);
            if flake.y > 1.0 + y_margin {
                flake.y = -y_margin;
                flake.x = self.rng.next_f32();
            }
            if flake.x > 1.0 + x_margin {
                flake.x -= 1.0 + x_margin * 2.0;
            } else if flake.x < -x_margin {
                flake.x += 1.0 + x_margin * 2.0;
            }
        }
    }

    /// Computes a flake's instantaneous render center `(x, y)` in logical pixels for a viewport
    /// of size `width x height`, including sinusoidal horizontal sway.
    #[must_use]
    pub fn flake_pos(&self, flake: &SnowFlake, width: f32, height: f32) -> Point {
        let sway = (self.elapsed * flake.sway_freq + flake.phase).sin() * flake.sway_amp;
        Point::new(flake.x * width + sway, flake.y * height)
    }
}

struct SnowOverlayProgram<'a> {
    field: &'a SnowField,
}

impl<Message> canvas::Program<Message> for SnowOverlayProgram<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        for flake in &self.field.flakes {
            let p = self.field.flake_pos(flake, bounds.width, bounds.height);
            let r = flake.radius;
            if p.x < -r - 4.0
                || p.x > bounds.width + r + 4.0
                || p.y < -r - 4.0
                || p.y > bounds.height + r + 4.0
            {
                continue;
            }
            let stroke_w = if r >= 4.6 {
                1.15
            } else if r >= 3.2 {
                1.0
            } else {
                0.85
            };
            let arm_stroke = canvas::Stroke {
                style: Color::from_rgba(1.0, 1.0, 1.0, flake.opacity).into(),
                width: stroke_w,
                line_cap: canvas::LineCap::Round,
                line_join: canvas::LineJoin::Round,
                ..Default::default()
            };

            let crystal = Path::new(|b| {
                // 3 diameters through center = 6 symmetric radial arms at 60° intervals.
                let tips = snowflake_arm_endpoints(p, r, flake.angle);
                for i in 0..3 {
                    b.move_to(tips[i]);
                    b.line_to(tips[i + 3]);
                }

                // Medium & large crystals gain fine V-shaped crystalline chevron branches.
                if r >= 3.1 {
                    let branch_origin_frac = 0.56_f32;
                    let branch_len = r * 0.34;
                    let branch_spread = 0.72_f32; // ~41° off each radial arm
                    for i in 0..6 {
                        let theta = flake.angle + (i as f32) * (std::f32::consts::TAU / 6.0);
                        let ox = p.x + r * branch_origin_frac * theta.cos();
                        let oy = p.y + r * branch_origin_frac * theta.sin();
                        let origin = Point::new(ox, oy);
                        let left_a = theta + branch_spread;
                        let right_a = theta - branch_spread;
                        b.move_to(Point::new(
                            ox + branch_len * left_a.cos(),
                            oy + branch_len * left_a.sin(),
                        ));
                        b.line_to(origin);
                        b.line_to(Point::new(
                            ox + branch_len * right_a.cos(),
                            oy + branch_len * right_a.sin(),
                        ));
                    }
                }
            });
            frame.stroke(&crystal, arm_stroke);

            // Delicate bright crystal core dot on larger flakes for crisp star sparkle.
            if r >= 4.4 {
                let core = Path::circle(p, 0.9);
                frame.fill(&core, Color::from_rgba(1.0, 1.0, 1.0, (flake.opacity * 1.15).min(0.85)));
            }
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

/// Renders a transparent, 100% input-passthrough falling snow canvas overlay.
#[must_use]
pub fn snow_overlay<'a, Message: 'a>(field: &'a SnowField) -> Element<'a, Message> {
    Canvas::new(SnowOverlayProgram { field })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ── Live PCM Audio Visualizer ─────────────────────────────────────────────────────────────

/// Smoothed multi-band audio energy state driving `Minimal Bars` and `Player Glow` visualizers.
#[derive(Debug, Clone)]
pub struct VisualizerState {
    bands: [f32; VISUALIZER_BANDS],
    bass: f32,
    mid: f32,
    high: f32,
    peak: f32,
}

impl Default for VisualizerState {
    fn default() -> Self {
        Self::new()
    }
}

impl VisualizerState {
    /// Creates a zeroed visualizer state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bands: [0.0; VISUALIZER_BANDS],
            bass: 0.0,
            mid: 0.0,
            high: 0.0,
            peak: 0.0,
        }
    }

    /// Immediately resets all band energies to `0.0` (used on pause, stop, or hide).
    pub fn reset(&mut self) {
        self.bands = [0.0; VISUALIZER_BANDS];
        self.bass = 0.0;
        self.mid = 0.0;
        self.high = 0.0;
        self.peak = 0.0;
    }

    /// Smooths incoming `VISUALIZER_BANDS` PCM energies with fast attack and musical gravity decay.
    pub fn update_from_raw(&mut self, raw: [f32; VISUALIZER_BANDS], is_playing: bool) {
        if !is_playing {
            self.reset();
            return;
        }
        let mut bass_acc = 0.0_f32;
        let mut mid_acc = 0.0_f32;
        let mut high_acc = 0.0_f32;
        let mut max_val = 0.0_f32;

        for (idx, (dst, &src_raw)) in self.bands.iter_mut().zip(raw.iter()).enumerate() {
            let target = if src_raw.is_finite() {
                src_raw.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let alpha = if target > *dst { 0.48 } else { 0.16 };
            let next = (*dst + (target - *dst) * alpha).clamp(0.0, 1.0);
            *dst = if next < 0.004 { 0.0 } else { next };
            max_val = max_val.max(*dst);
            if idx < 6 {
                bass_acc += *dst;
            } else if idx < 14 {
                mid_acc += *dst;
            } else {
                high_acc += *dst;
            }
        }
        self.bass = (bass_acc / 6.0).clamp(0.0, 1.0);
        self.mid = (mid_acc / 8.0).clamp(0.0, 1.0);
        self.high = (high_acc / (VISUALIZER_BANDS - 14) as f32).clamp(0.0, 1.0);
        self.peak = max_val;
    }

    /// Returns the smoothed 20-band energy array (`0.0..=1.0`).
    #[must_use]
    pub const fn bands(&self) -> [f32; VISUALIZER_BANDS] {
        self.bands
    }

    /// Returns smoothed `(bass, mid, high, peak)` summary energies (`0.0..=1.0`).
    #[must_use]
    pub const fn glow_energies(&self) -> (f32, f32, f32, f32) {
        (self.bass, self.mid, self.high, self.peak)
    }
}

struct VisualizerBarsProgram {
    bands: [f32; VISUALIZER_BANDS],
    gradient: AccentGradient,
    active: bool,
}

impl<Message> canvas::Program<Message> for VisualizerBarsProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        if w <= 4.0 || h <= 4.0 {
            return vec![frame.into_geometry()];
        }

        let count = VISUALIZER_BANDS;
        let gap = 2.0_f32;
        let total_gap = gap * (count.saturating_sub(1) as f32);
        let bar_w = ((w - total_gap) / count as f32).max(1.5);
        let min_h = if self.active { 2.5_f32 } else { 2.0_f32 };
        let max_h = (h - 2.0).max(min_h);

        for (i, &lvl) in self.bands.iter().enumerate() {
            let t = i as f32 / (count - 1).max(1) as f32;
            let bar_h = if self.active {
                (min_h + lvl.clamp(0.0, 1.0) * (max_h - min_h)).clamp(min_h, max_h)
            } else {
                min_h
            };
            let x = i as f32 * (bar_w + gap);
            let y = h - bar_h;
            let base = self.gradient.sample(t);
            let alpha = if self.active {
                0.45 + 0.55 * lvl.clamp(0.0, 1.0)
            } else {
                0.24
            };
            let crest = lerp_color(base, Color::WHITE, 0.18 * lvl.clamp(0.0, 1.0));
            let color = Color::from_rgba(crest.r, crest.g, crest.b, alpha);
            let rect = Path::rounded_rectangle(
                Point::new(x, y),
                Size::new(bar_w, bar_h),
                (bar_w * 0.5).into(),
            );
            frame.fill(&rect, color);
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

/// Renders a crisp 20-band minimalist spectrum visualizer using the active [`AccentGradient`].
#[must_use]
pub fn visualizer_bars_widget<'a, Message: 'a>(
    bands: [f32; VISUALIZER_BANDS],
    gradient: AccentGradient,
    active: bool,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    Canvas::new(VisualizerBarsProgram {
        bands,
        gradient,
        active,
    })
    .width(Length::Fixed(width))
    .height(Length::Fixed(height))
    .into()
}

struct PlayerGlowProgram {
    bass: f32,
    mid: f32,
    high: f32,
    gradient: AccentGradient,
}

impl<Message> canvas::Program<Message> for PlayerGlowProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let energy = (self.bass * 0.5 + self.mid * 0.35 + self.high * 0.15).clamp(0.0, 1.0);
        if w <= 4.0 || h <= 4.0 || energy <= 0.005 {
            return vec![frame.into_geometry()];
        }

        // Soft bottom-up gradient aura reacting to bass/mid/treble energy.
        let s = self.gradient.start;
        let m = self.gradient.sample(0.5);
        let e = self.gradient.end;
        let left_a = (0.04 + self.bass * 0.17).clamp(0.0, 0.24);
        let mid_a = (0.03 + self.mid * 0.14).clamp(0.0, 0.20);
        let right_a = (0.03 + self.high * 0.16).clamp(0.0, 0.22);

        let horiz = gradient::Linear::new(Point::new(0.0, h), Point::new(w, h))
            .add_stop(0.0, Color::from_rgba(s.r, s.g, s.b, left_a))
            .add_stop(0.5, Color::from_rgba(m.r, m.g, m.b, mid_a))
            .add_stop(1.0, Color::from_rgba(e.r, e.g, e.b, right_a));
        let band_h = (h * (0.45 + 0.45 * energy)).clamp(12.0, h);
        let bg = Path::rectangle(Point::new(0.0, h - band_h), Size::new(w, band_h));
        frame.fill(&bg, CanvasGradient::Linear(horiz));

        // Crisp 2px glowing baseline ribbon reacting to live peak energy.
        let ribbon = gradient::Linear::new(Point::new(0.0, h - 2.0), Point::new(w, h - 2.0))
            .add_stop(0.0, Color::from_rgba(s.r, s.g, s.b, (0.18 + self.bass * 0.55).min(0.8)))
            .add_stop(0.5, Color::from_rgba(m.r, m.g, m.b, (0.15 + self.mid * 0.50).min(0.75)))
            .add_stop(1.0, Color::from_rgba(e.r, e.g, e.b, (0.18 + self.high * 0.55).min(0.8)));
        let line = Path::rectangle(Point::new(0.0, h - 2.0), Size::new(w, 2.0));
        frame.fill(&line, CanvasGradient::Linear(ribbon));

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

/// Renders a reactive non-interactive gradient glow strip behind the bottom player dock.
#[must_use]
pub fn player_glow_overlay<'a, Message: 'a>(
    bass: f32,
    mid: f32,
    high: f32,
    gradient: AccentGradient,
    height: f32,
) -> Element<'a, Message> {
    Canvas::new(PlayerGlowProgram {
        bass,
        mid,
        high,
        gradient,
    })
    .width(Length::Fill)
    .height(Length::Fixed(height))
    .into()
}

struct CoverGlowRingProgram {
    energy: f32,
    gradient: AccentGradient,
}

impl<Message> canvas::Program<Message> for CoverGlowRingProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let e = self.energy.clamp(0.0, 1.0);
        if e <= 0.005 {
            return vec![frame.into_geometry()];
        }
        let s = self.gradient.start;
        let end = self.gradient.end;
        let grad = gradient::Linear::new(Point::new(0.0, 0.0), Point::new(bounds.width, bounds.height))
            .add_stop(0.0, Color::from_rgba(s.r, s.g, s.b, 0.18 + e * 0.48))
            .add_stop(1.0, Color::from_rgba(end.r, end.g, end.b, 0.18 + e * 0.48));
        let pad = (1.0 - e) * 2.5;
        let rect = Path::rounded_rectangle(
            Point::new(pad, pad),
            Size::new((bounds.width - pad * 2.0).max(2.0), (bounds.height - pad * 2.0).max(2.0)),
            10.0.into(),
        );
        frame.fill(&rect, CanvasGradient::Linear(grad));
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

/// Renders a subtle reactive accent glow halo around the active track cover art (`PlayerGlow` mode).
#[must_use]
pub fn cover_glow_ring<'a, Message: 'a>(
    energy: f32,
    gradient: AccentGradient,
    size: f32,
) -> Element<'a, Message> {
    Canvas::new(CoverGlowRingProgram { energy, gradient })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_field_modes_step_wrap_and_stop_when_off() {
        let mut snow = SnowField::new();
        assert!(!snow.is_active());
        assert!(snow.flakes().is_empty());

        snow.set_mode(SnowMode::Light, 1280.0, 720.0);
        assert!(snow.is_active());
        assert_eq!(snow.flakes().len(), LIGHT_FLAKE_COUNT);
        let initial_y: Vec<f32> = snow.flakes().iter().map(|f| f.y).collect();
        let initial_angles: Vec<f32> = snow.flakes().iter().map(|f| f.angle).collect();

        // Advance and verify downward movement, rotation, and 6-point symmetry.
        for _ in 0..10 {
            snow.step(0.016, 1280.0, 720.0);
        }
        assert!(snow
            .flakes()
            .iter()
            .zip(initial_y.iter())
            .any(|(f, &y0)| (f.y - y0).abs() > 1e-4));
        assert!(snow
            .flakes()
            .iter()
            .zip(initial_angles.iter())
            .all(|(f, &a0)| (f.angle - a0).abs() > 1e-4 && (0.0..std::f32::consts::TAU).contains(&f.angle)));

        // Verify 6-pointed arm endpoints sit equidistant from center with 180° opposite symmetry.
        let c = Point::new(50.0, 50.0);
        let tips = snowflake_arm_endpoints(c, 6.0, 0.35);
        for tip in &tips {
            let d = ((tip.x - c.x).powi(2) + (tip.y - c.y).powi(2)).sqrt();
            assert!((d - 6.0).abs() < 1e-4);
        }
        for i in 0..3 {
            assert!(((tips[i].x + tips[i + 3].x) * 0.5 - c.x).abs() < 1e-4);
            assert!(((tips[i].y + tips[i + 3].y) * 0.5 - c.y).abs() < 1e-4);
        }

        // Shrink window dramatically to Mini-Player dimensions and step, confirming normalized bounds stay finite.
        for _ in 0..40 {
            snow.step(0.05, 392.0, 114.0);
        }
        assert!(snow.flakes().iter().all(|f| {
            let p = snow.flake_pos(f, 392.0, 114.0);
            p.x.is_finite() && p.y.is_finite() && f.y <= 1.09 && f.y >= -0.09
        }));

        // Expand straight back to full window (1280x720) — flakes must span all quadrants with no top-left cluster.
        let mut left = 0usize;
        let mut right = 0usize;
        let mut top = 0usize;
        let mut bottom = 0usize;
        for f in snow.flakes() {
            let p = snow.flake_pos(f, 1280.0, 720.0);
            assert!(p.x.is_finite() && p.y.is_finite());
            if p.x < 640.0 {
                left += 1;
            } else {
                right += 1;
            }
            if p.y < 360.0 {
                top += 1;
            } else {
                bottom += 1;
            }
        }
        assert!(left > 5 && right > 5, "expected horizontal spread, got L={left} R={right}");
        assert!(top > 5 && bottom > 5, "expected vertical spread, got T={top} B={bottom}");

        snow.set_mode(SnowMode::Heavy, 1280.0, 720.0);
        assert_eq!(snow.flakes().len(), HEAVY_FLAKE_COUNT);

        snow.set_mode(SnowMode::Off, 1280.0, 720.0);
        assert!(!snow.is_active());
        assert!(snow.flakes().is_empty());
    }

    #[test]
    fn snow_field_mini_player_to_full_window_never_clusters() {
        let mut snow = SnowField::new();
        snow.set_mode(SnowMode::Light, 392.0, 114.0);
        for _ in 0..120 {
            snow.step(0.016, 392.0, 114.0);
        }
        let max_x = snow
            .flakes()
            .iter()
            .map(|f| snow.flake_pos(f, 1280.0, 720.0).x)
            .fold(f32::NEG_INFINITY, f32::max);
        let max_y = snow
            .flakes()
            .iter()
            .map(|f| snow.flake_pos(f, 1280.0, 720.0).y)
            .fold(f32::NEG_INFINITY, f32::max);
        let in_top_left_mini_box = snow
            .flakes()
            .iter()
            .filter(|f| {
                let p = snow.flake_pos(f, 1280.0, 720.0);
                p.x <= 392.0 && p.y <= 114.0
            })
            .count();

        assert!(max_x > 960.0, "flakes clustered left: max_x={max_x}");
        assert!(max_y > 540.0, "flakes clustered top: max_y={max_y}");
        assert!(
            in_top_left_mini_box < LIGHT_FLAKE_COUNT / 3,
            "too many flakes in Mini-Player corner: {in_top_left_mini_box}/{LIGHT_FLAKE_COUNT}"
        );
    }

    #[test]
    fn visualizer_state_smooths_attack_decay_and_zeros_on_reset() {
        let mut viz = VisualizerState::new();
        assert_eq!(viz.bands(), [0.0; VISUALIZER_BANDS]);

        let loud = [0.8_f32; VISUALIZER_BANDS];
        viz.update_from_raw(loud, true);
        let after_attack = viz.bands()[0];
        assert!(after_attack > 0.3 && after_attack < 0.8);

        // Decay toward zero when signal drops.
        viz.update_from_raw([0.0; VISUALIZER_BANDS], true);
        assert!(viz.bands()[0] < after_attack);

        // Non-playing immediately zeroes all bands & glow energies.
        viz.update_from_raw(loud, false);
        assert_eq!(viz.bands(), [0.0; VISUALIZER_BANDS]);
        assert_eq!(viz.glow_energies(), (0.0, 0.0, 0.0, 0.0));
    }
}
