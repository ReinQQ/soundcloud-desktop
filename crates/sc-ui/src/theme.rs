//! Minimalist tonal theme tokens, embedded fonts, and borderless/hairline widget styles.

use crate::motion::lerp_color;
use iced::gradient;
use iced::overlay::menu;
use iced::widget::{button, container, pick_list, scrollable, slider, text_input};
use iced::{Background, Border, Color, Font, Gradient, Radians, Shadow, Theme, Vector};
use sc_core::{AccentPreset, ThemeMode};

/// Embedded regular UI font (`Unbounded`, Latin + Cyrillic).
pub const UNBOUNDED_REGULAR_BYTES: &[u8] = include_bytes!("../assets/fonts/Unbounded-Regular.ttf");
/// Embedded medium UI font (`Unbounded`, Latin + Cyrillic).
pub const UNBOUNDED_MEDIUM_BYTES: &[u8] = include_bytes!("../assets/fonts/Unbounded-Medium.ttf");
/// Embedded semibold UI font (`Unbounded`, Latin + Cyrillic).
pub const UNBOUNDED_SEMIBOLD_BYTES: &[u8] = include_bytes!("../assets/fonts/Unbounded-SemiBold.ttf");
/// Embedded bold UI font (`Unbounded`, Latin + Cyrillic).
pub const UNBOUNDED_BOLD_BYTES: &[u8] = include_bytes!("../assets/fonts/Unbounded-Bold.ttf");
/// Embedded regular monospace font (`JetBrains Mono`) for tabular timestamps and counters.
pub const JB_MONO_REGULAR_BYTES: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
/// Embedded medium monospace font (`JetBrains Mono`).
pub const JB_MONO_MEDIUM_BYTES: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf");

/// Default `Unbounded` regular font (full Latin + Cyrillic coverage).
pub const FONT_UI: Font = Font::with_name("Unbounded");

/// `Unbounded` medium weight.
pub const FONT_UI_MEDIUM: Font = Font {
    family: iced::font::Family::Name("Unbounded"),
    weight: iced::font::Weight::Medium,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

/// `Unbounded` semibold weight.
pub const FONT_UI_SEMIBOLD: Font = Font {
    family: iced::font::Family::Name("Unbounded"),
    weight: iced::font::Weight::Semibold,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

/// `Unbounded` bold weight.
pub const FONT_UI_BOLD: Font = Font {
    family: iced::font::Family::Name("Unbounded"),
    weight: iced::font::Weight::Bold,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

/// `JetBrains Mono` regular for tabular timestamps, counters, and subtle status labels.
pub const FONT_MONO: Font = Font::with_name("JetBrains Mono");

/// Calm green status ink (`#30D158`).
pub const STATUS_OK: Color = rgb_u8(0x30, 0xD1, 0x58);
/// Calm amber status ink (`#FF9F0A`).
pub const STATUS_WARN: Color = rgb_u8(0xFF, 0x9F, 0x0A);
/// Calm red error ink (`#FF453A`).
pub const STATUS_ERR: Color = rgb_u8(0xFF, 0x45, 0x3A);

// ── Official SoundCloud Media Kit Brand Palette (`https://soundcloud.com/company/media-kit/`) ──
// Primary:
//   SoundCloud Orange: #FF5500 (255,  85,   0)
//   White:             #FAFAFA (250, 250, 250)
//   Black:             #121212 ( 18,  18,  18)
// Secondary:
//   Lime:              #DCF400 (220, 244,   0)
//   Yellow:            #FFB200 (255, 178,   0)
//   Red:               #EC2E10 (236,  46,  16)
//   Pink:              #FFA4F3 (255, 164, 243)
//   Lavender:          #B3A2F2 (179, 162, 242)
//   Blue:              #4E83DB ( 78, 131, 219)
//   Beige:             #98826D (152, 130, 109)
// Neutral Greys:
//   Grey 01: #272727 · Grey 02: #565656 · Grey 03: #A0A0A0 · Grey 04: #CACACA

/// Official SoundCloud Media Kit Primary Orange (`#FF5500`).
pub const SC_MEDIA_KIT_ORANGE: Color = rgb_u8(0xFF, 0x55, 0x00);
/// Official SoundCloud Media Kit Secondary Red (`#EC2E10`).
pub const SC_MEDIA_KIT_RED: Color = rgb_u8(0xEC, 0x2E, 0x10);
/// Official SoundCloud Media Kit Secondary Yellow (`#FFB200`).
pub const SC_MEDIA_KIT_YELLOW: Color = rgb_u8(0xFF, 0xB2, 0x00);
/// Official SoundCloud Media Kit Secondary Lime (`#DCF400`).
pub const SC_MEDIA_KIT_LIME: Color = rgb_u8(0xDC, 0xF4, 0x00);
/// Official SoundCloud Media Kit Secondary Pink (`#FFA4F3`).
pub const SC_MEDIA_KIT_PINK: Color = rgb_u8(0xFF, 0xA4, 0xF3);
/// Official SoundCloud Media Kit Secondary Lavender (`#B3A2F2`).
pub const SC_MEDIA_KIT_LAVENDER: Color = rgb_u8(0xB3, 0xA2, 0xF2);
/// Official SoundCloud Media Kit Secondary Blue (`#4E83DB`).
pub const SC_MEDIA_KIT_BLUE: Color = rgb_u8(0x4E, 0x83, 0xDB);
/// Official SoundCloud Media Kit Secondary Beige (`#98826D`).
pub const SC_MEDIA_KIT_BEIGE: Color = rgb_u8(0x98, 0x82, 0x6D);
/// Official SoundCloud Media Kit Black (`#121212`) used for high-contrast ink on bright accents.
pub const SC_MEDIA_KIT_BLACK: Color = rgb_u8(0x12, 0x12, 0x12);
/// Signature Coral-Red start stop (`#FF375F`, matching `app-icon.svg`).
pub const CORAL_START: Color = rgb_u8(0xFF, 0x37, 0x5F);
/// Signature Coral-Red end stop (`#E01E37`, matching `app-icon.svg`).
pub const CORAL_END: Color = rgb_u8(0xE0, 0x1E, 0x37);

const fn rgb_u8(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

/// Unified 2-color accent gradient (`start` -> `end`) driving waveforms, controls, buttons,
/// header emblem, and Windows taskbar/tray icons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentGradient {
    /// Leading (top-left / left) gradient color stop.
    pub start: Color,
    /// Trailing (bottom-right / right) gradient color stop.
    pub end: Color,
}

impl AccentGradient {
    /// Signature Coral-Red default gradient (`#FF375F` -> `#E01E37`).
    pub const CORAL_RED: Self = Self::new(CORAL_START, CORAL_END);
    /// Official Media Kit Flame gradient (`#FF5500` -> `#EC2E10`).
    pub const SOUNDCLOUD_FLAME: Self = Self::new(SC_MEDIA_KIT_ORANGE, SC_MEDIA_KIT_RED);
    /// Official Media Kit Solar Pulse gradient (`#FFB200` -> `#FF5500`).
    pub const SOLAR_PULSE: Self = Self::new(SC_MEDIA_KIT_YELLOW, SC_MEDIA_KIT_ORANGE);
    /// Official Media Kit Acid Lime gradient (`#DCF400` -> `#FFB200`).
    pub const ACID_LIME: Self = Self::new(SC_MEDIA_KIT_LIME, SC_MEDIA_KIT_YELLOW);
    /// Official Media Kit Neon Bloom gradient (`#FFA4F3` -> `#B3A2F2`).
    pub const NEON_BLOOM: Self = Self::new(SC_MEDIA_KIT_PINK, SC_MEDIA_KIT_LAVENDER);
    /// Official Media Kit Electric Iris gradient (`#B3A2F2` -> `#4E83DB`).
    pub const ELECTRIC_IRIS: Self = Self::new(SC_MEDIA_KIT_LAVENDER, SC_MEDIA_KIT_BLUE);
    /// Official Media Kit Studio Warmth gradient (`#FF5500` -> `#98826D`).
    pub const STUDIO_WARMTH: Self = Self::new(SC_MEDIA_KIT_ORANGE, SC_MEDIA_KIT_BEIGE);

    /// Creates a new 2-color accent gradient.
    #[must_use]
    pub const fn new(start: Color, end: Color) -> Self {
        Self { start, end }
    }

    /// Creates an [`AccentGradient`] from normalized `[r, g, b]` float triples.
    #[must_use]
    pub fn from_rgb_pair(start: [f32; 3], end: [f32; 3]) -> Self {
        Self {
            start: Color::from_rgb(
                start[0].clamp(0.0, 1.0),
                start[1].clamp(0.0, 1.0),
                start[2].clamp(0.0, 1.0),
            ),
            end: Color::from_rgb(
                end[0].clamp(0.0, 1.0),
                end[1].clamp(0.0, 1.0),
                end[2].clamp(0.0, 1.0),
            ),
        }
    }

    /// Returns the curated [`AccentGradient`] for `preset` (`AdaptiveCoverGlow` falls back to `CORAL_RED`).
    #[must_use]
    pub const fn from_preset(preset: AccentPreset) -> Self {
        match preset {
            AccentPreset::CoralRed | AccentPreset::AdaptiveCoverGlow => Self::CORAL_RED,
            AccentPreset::SoundCloudFlame => Self::SOUNDCLOUD_FLAME,
            AccentPreset::SolarPulse => Self::SOLAR_PULSE,
            AccentPreset::AcidLime => Self::ACID_LIME,
            AccentPreset::NeonBloom => Self::NEON_BLOOM,
            AccentPreset::ElectricIris => Self::ELECTRIC_IRIS,
            AccentPreset::StudioWarmth => Self::STUDIO_WARMTH,
        }
    }

    /// Converts both stops to normalized `[r, g, b]` float triples.
    #[must_use]
    pub const fn to_rgb_pair(self) -> ([f32; 3], [f32; 3]) {
        (
            [self.start.r, self.start.g, self.start.b],
            [self.end.r, self.end.g, self.end.b],
        )
    }

    /// Converts both stops to 8-bit `(r, g, b)` triples for bitmap icon generation.
    #[must_use]
    pub fn to_rgb_u8(self) -> ([u8; 3], [u8; 3]) {
        let to_u8 = |c: Color| {
            [
                (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            ]
        };
        (to_u8(self.start), to_u8(self.end))
    }

    /// Samples the gradient at normalized position `t` in `[0.0, 1.0]`.
    #[must_use]
    pub fn sample(self, t: f32) -> Color {
        lerp_color(self.start, self.end, t)
    }

    /// Smoothly interpolates between `self` and `other` by `t` in `[0.0, 1.0]`.
    #[must_use]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            start: lerp_color(self.start, other.start, t),
            end: lerp_color(self.end, other.end, t),
        }
    }

    /// Balanced solid fallback color (slightly biased toward `start` for crispness).
    #[must_use]
    pub fn solid(self) -> Color {
        self.sample(0.42)
    }

    /// Soft translucent wash derived from the gradient midpoint.
    #[must_use]
    pub fn soft_wash(self, alpha: f32) -> Color {
        let c = self.solid();
        c.scale_alpha(alpha.clamp(0.0, 1.0))
    }

    /// Contrast-safe vibrant accent ink suitable for active titles and labels on AMOLED / Dark Gray.
    #[must_use]
    pub fn text_accent(self) -> Color {
        let base = self.sample(0.35);
        let lum = relative_luminance(base);
        if lum >= 0.24 {
            base
        } else {
            // Lift dark saturated hues toward white so text maintains >= 4.5:1 contrast on #131316.
            let boost = ((0.24 - lum) / 0.24).clamp(0.0, 0.55);
            lerp_color(base, Color::WHITE, boost)
        }
    }

    /// High-contrast foreground text/icon color (`#FFFFFF` or `#121212`) for labels placed ON this gradient.
    #[must_use]
    pub fn on_gradient_text(self) -> Color {
        let avg_lum = 0.5 * (relative_luminance(self.start) + relative_luminance(self.end));
        if avg_lum > 0.44 {
            SC_MEDIA_KIT_BLACK
        } else {
            Color::WHITE
        }
    }

    /// Returns a muted ambient glow RGB tint derived from this gradient.
    #[must_use]
    pub fn ambient_rgb(self) -> [f32; 3] {
        let c = self.sample(0.45);
        [
            (c.r * 0.72 + 0.06).clamp(0.05, 0.85),
            (c.g * 0.72 + 0.05).clamp(0.05, 0.85),
            (c.b * 0.72 + 0.07).clamp(0.05, 0.85),
        ]
    }

    /// Horizontal (`left -> right`) `iced::Gradient` for toggles, sliders, and bars.
    #[must_use]
    pub fn linear_horizontal(self) -> Gradient {
        Gradient::Linear(
            gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, self.start)
                .add_stop(1.0, self.end),
        )
    }

    /// Diagonal (`top-left -> bottom-right`) `iced::Gradient` for buttons, badges, and logos.
    #[must_use]
    pub fn linear_diagonal(self) -> Gradient {
        Gradient::Linear(
            gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_4 * 3.0))
                .add_stop(0.0, self.start)
                .add_stop(1.0, self.end),
        )
    }

    /// Slightly brightened diagonal `iced::Gradient` for hover/pressed states.
    #[must_use]
    pub fn linear_diagonal_hover(self) -> Gradient {
        Gradient::Linear(
            gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_4 * 3.0))
                .add_stop(
                    0.0,
                    lerp_color(self.start, Color::WHITE.scale_alpha(self.start.a), 0.12),
                )
                .add_stop(
                    1.0,
                    lerp_color(self.end, Color::WHITE.scale_alpha(self.end.a), 0.12),
                ),
        )
    }

    /// Dimmed diagonal `iced::Gradient` for disabled primary buttons.
    #[must_use]
    pub fn linear_diagonal_disabled(self) -> Gradient {
        Gradient::Linear(
            gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_4 * 3.0))
                .add_stop(0.0, self.start.scale_alpha(0.42))
                .add_stop(1.0, self.end.scale_alpha(0.42)),
        )
    }
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    let v = c.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Computes WCAG 2.1 relative luminance (`0.0..=1.0`) for an sRGB [`Color`].
#[must_use]
pub fn relative_luminance(c: Color) -> f32 {
    0.2126 * srgb_channel_to_linear(c.r)
        + 0.7152 * srgb_channel_to_linear(c.g)
        + 0.0722 * srgb_channel_to_linear(c.b)
}

/// Complete tonal palette for a [`ThemeMode`].
#[derive(Debug, Clone, Copy)]
pub struct AppPalette {
    /// Main content canvas.
    pub canvas: Color,
    /// Seamless sidebar, titlebar, and player dock surface.
    pub panel: Color,
    /// Elevated tonal surface for cards, modals, and inputs.
    pub surface: Color,
    /// Subtle hover fill.
    pub surface_hover: Color,
    /// Modal / drawer / popover primary surface (`#000000` on AMOLED).
    pub modal_bg: Color,
    /// Queue drawer surface (`#0e0e11` on Dark Gray, `#000000` on AMOLED).
    pub drawer_bg: Color,
    /// Toast surface (`tooltip_bg` on Dark Gray, `#000000` on AMOLED).
    pub toast_bg: Color,
    /// Outer hairline border for modals, popovers, inputs, and diagnostic boxes.
    pub modal_border: Color,
    /// Recessed text input surface (`#000000` on AMOLED).
    pub input_bg: Color,
    /// Popup menu surface (`#050507` on AMOLED).
    pub menu_bg: Color,
    /// `PickList` trigger fill.
    pub control_bg: Color,
    /// `PickList` trigger hover fill.
    pub control_hover: Color,
    /// Secondary tonal button hover fill.
    pub secondary_hover: Color,
    /// Toggle switch OFF track fill.
    pub switch_off: Color,
    /// Toggle switch OFF hover track fill.
    pub switch_off_hover: Color,
    /// Single-axis hairline divider stroke.
    pub border: Color,
    /// Slightly stronger border reserved for modals and focused inputs.
    pub border_strong: Color,
    /// Primary ink.
    pub text_primary: Color,
    /// Secondary label ink.
    pub text_secondary: Color,
    /// Muted hint / metadata ink.
    pub text_muted: Color,
    /// Active unified 2-color accent gradient.
    pub accent_gradient: AccentGradient,
    /// Solid fallback accent derived from [`Self::accent_gradient`].
    pub accent: Color,
    /// Contrast-safe accent ink for active track titles and labels on dark surfaces.
    pub accent_text: Color,
    /// Contrast-safe foreground text/icon color (`#FFFFFF` or `#121212`) on primary gradient buttons.
    pub on_accent: Color,
    /// Soft translucent wash derived from [`Self::accent_gradient`].
    pub accent_soft: Color,
    /// Maximum ambient glow opacity for hero headers (`<= 0.07` Dark Gray, `<= 0.05` AMOLED).
    pub glow_alpha: f32,
    /// Modal backdrop scrim opacity.
    pub scrim_alpha: f32,
    /// Outer segmented-control track fill.
    pub segment_track: Color,
    /// Active raised segment fill.
    pub segment_active: Color,
    /// Tooltip surface fill.
    pub tooltip_bg: Color,
    /// `true` when a custom wallpaper or full-window ambient glow backdrop is rendered behind `stage`.
    pub has_backdrop: bool,
}

impl AppPalette {
    /// Returns the curated minimalist palette for `mode` using the default Coral-Red gradient.
    #[must_use]
    pub fn for_mode(mode: ThemeMode) -> Self {
        Self::for_mode_and_gradient(mode, AccentGradient::CORAL_RED)
    }

    /// Returns the curated minimalist palette for `mode` paired with `accent_gradient`.
    #[must_use]
    pub fn for_mode_and_gradient(mode: ThemeMode, accent_gradient: AccentGradient) -> Self {
        let accent = accent_gradient.solid();
        let accent_text = accent_gradient.text_accent();
        let on_accent = accent_gradient.on_gradient_text();
        match mode {
            ThemeMode::DarkGray => Self {
                canvas: Color::from_rgb(0x13 as f32 / 255.0, 0x13 as f32 / 255.0, 0x16 as f32 / 255.0),
                panel: Color::from_rgb(0x0e as f32 / 255.0, 0x0e as f32 / 255.0, 0x11 as f32 / 255.0),
                surface: Color::from_rgb(0x1a as f32 / 255.0, 0x1a as f32 / 255.0, 0x1f as f32 / 255.0),
                surface_hover: Color::from_rgb(0x23 as f32 / 255.0, 0x23 as f32 / 255.0, 0x29 as f32 / 255.0),
                modal_bg: Color::from_rgb(0x1a as f32 / 255.0, 0x1a as f32 / 255.0, 0x1f as f32 / 255.0),
                drawer_bg: Color::from_rgb(0x0e as f32 / 255.0, 0x0e as f32 / 255.0, 0x11 as f32 / 255.0),
                toast_bg: Color::from_rgb(0x1e as f32 / 255.0, 0x1e as f32 / 255.0, 0x24 as f32 / 255.0),
                modal_border: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                input_bg: Color::from_rgb(0x0e as f32 / 255.0, 0x0e as f32 / 255.0, 0x11 as f32 / 255.0),
                menu_bg: Color::from_rgb(0x1c as f32 / 255.0, 0x1c as f32 / 255.0, 0x22 as f32 / 255.0),
                control_bg: Color::from_rgb(0x1f as f32 / 255.0, 0x1f as f32 / 255.0, 0x26 as f32 / 255.0),
                control_hover: Color::from_rgb(0x25 as f32 / 255.0, 0x25 as f32 / 255.0, 0x2d as f32 / 255.0),
                secondary_hover: Color::from_rgb(0x2b as f32 / 255.0, 0x2b as f32 / 255.0, 0x33 as f32 / 255.0),
                switch_off: Color::from_rgb(0x2a as f32 / 255.0, 0x2a as f32 / 255.0, 0x32 as f32 / 255.0),
                switch_off_hover: Color::from_rgb(0x34 as f32 / 255.0, 0x34 as f32 / 255.0, 0x3e as f32 / 255.0),
                border: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
                border_strong: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                text_primary: Color::from_rgb(0xf4 as f32 / 255.0, 0xf4 as f32 / 255.0, 0xf6 as f32 / 255.0),
                text_secondary: Color::from_rgb(0x9a as f32 / 255.0, 0x9a as f32 / 255.0, 0xa4 as f32 / 255.0),
                text_muted: Color::from_rgb(0x64 as f32 / 255.0, 0x64 as f32 / 255.0, 0x6f as f32 / 255.0),
                accent_gradient,
                accent,
                accent_text,
                on_accent,
                accent_soft: accent_gradient.soft_wash(0.13),
                glow_alpha: 0.065,
                scrim_alpha: 0.72,
                segment_track: Color::from_rgb(0x11 as f32 / 255.0, 0x11 as f32 / 255.0, 0x14 as f32 / 255.0),
                segment_active: Color::from_rgb(0x28 as f32 / 255.0, 0x28 as f32 / 255.0, 0x30 as f32 / 255.0),
                tooltip_bg: Color::from_rgb(0x1e as f32 / 255.0, 0x1e as f32 / 255.0, 0x24 as f32 / 255.0),
                has_backdrop: false,
            },
            ThemeMode::Amoled => Self {
                canvas: Color::BLACK,
                panel: Color::from_rgb(0x05 as f32 / 255.0, 0x05 as f32 / 255.0, 0x07 as f32 / 255.0),
                surface: Color::from_rgb(0x0c as f32 / 255.0, 0x0c as f32 / 255.0, 0x0f as f32 / 255.0),
                surface_hover: Color::from_rgb(0x10 as f32 / 255.0, 0x10 as f32 / 255.0, 0x14 as f32 / 255.0),
                modal_bg: Color::BLACK,
                drawer_bg: Color::BLACK,
                toast_bg: Color::BLACK,
                modal_border: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                input_bg: Color::BLACK,
                menu_bg: Color::from_rgb(0x05 as f32 / 255.0, 0x05 as f32 / 255.0, 0x07 as f32 / 255.0),
                control_bg: Color::BLACK,
                control_hover: Color::from_rgb(0x0e as f32 / 255.0, 0x0e as f32 / 255.0, 0x12 as f32 / 255.0),
                secondary_hover: Color::from_rgb(0x16 as f32 / 255.0, 0x16 as f32 / 255.0, 0x1b as f32 / 255.0),
                switch_off: Color::from_rgb(0x12 as f32 / 255.0, 0x12 as f32 / 255.0, 0x16 as f32 / 255.0),
                switch_off_hover: Color::from_rgb(0x1c as f32 / 255.0, 0x1c as f32 / 255.0, 0x22 as f32 / 255.0),
                border: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                border_strong: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
                text_primary: Color::from_rgb(0xf4 as f32 / 255.0, 0xf4 as f32 / 255.0, 0xf6 as f32 / 255.0),
                text_secondary: Color::from_rgb(0x9a as f32 / 255.0, 0x9a as f32 / 255.0, 0xa4 as f32 / 255.0),
                text_muted: Color::from_rgb(0x64 as f32 / 255.0, 0x64 as f32 / 255.0, 0x6f as f32 / 255.0),
                accent_gradient,
                accent,
                accent_text,
                on_accent,
                accent_soft: accent_gradient.soft_wash(0.15),
                glow_alpha: 0.048,
                scrim_alpha: 0.88,
                segment_track: Color::BLACK,
                segment_active: Color::from_rgb(0x14 as f32 / 255.0, 0x14 as f32 / 255.0, 0x19 as f32 / 255.0),
                tooltip_bg: Color::from_rgb(0x0a as f32 / 255.0, 0x0a as f32 / 255.0, 0x0d as f32 / 255.0),
                has_backdrop: false,
            },
        }
    }

    /// Returns the curated minimalist palette for `mode` paired with `accent_gradient`,
    /// optional translucent `panel_opacity` (`0.35..=1.0`), `has_custom_bg`, and `has_backdrop`.
    #[must_use]
    pub fn for_mode_and_options(
        mode: ThemeMode,
        accent_gradient: AccentGradient,
        panel_opacity: f32,
        has_custom_bg: bool,
        has_backdrop: bool,
    ) -> Self {
        let mut pal = Self::for_mode_and_gradient(mode, accent_gradient);
        pal.has_backdrop = has_backdrop;
        if has_custom_bg {
            let op = panel_opacity.clamp(0.35, 1.0);
            let card_op = (op * 0.92).clamp(0.30, 0.98);
            let modal_op = op.max(0.78).clamp(0.78, 0.98);
            let with_a = |c: Color, a: f32| Color::from_rgba(c.r, c.g, c.b, a);
            pal.panel = with_a(pal.panel, op);
            pal.surface = with_a(pal.surface, card_op);
            pal.surface_hover = with_a(pal.surface_hover, (card_op + 0.08).min(0.98));
            pal.drawer_bg = with_a(pal.drawer_bg, op.max(0.72));
            pal.modal_bg = with_a(pal.modal_bg, modal_op);
            pal.toast_bg = with_a(pal.toast_bg, modal_op);
            pal.menu_bg = with_a(pal.menu_bg, modal_op);
            pal.tooltip_bg = with_a(pal.tooltip_bg, modal_op);
            pal.input_bg = with_a(pal.input_bg, op.max(0.68));
            pal.control_bg = with_a(pal.control_bg, op.max(0.68));
            pal.segment_track = with_a(pal.segment_track, op.max(0.62));
        }
        pal
    }

    /// Interpolate the complete tonal palette without changing the layout.
    pub fn interpolate(mut self, to: Self, amount: f32) -> Self {
        self.map_colors(to, |a, b| lerp_color(a, b, amount));
        self.glow_alpha = crate::motion::lerp(self.glow_alpha, to.glow_alpha, amount);
        self.scrim_alpha = crate::motion::lerp(self.scrim_alpha, to.scrim_alpha, amount);
        self
    }

    /// Iced exposes opacity per primitive. Fade text, surfaces, borders and icons together.
    pub fn faded(mut self, alpha: f32) -> Self {
        if alpha < 1.0 {
            self.map_colors(self, |color, _| color.scale_alpha(alpha));
        }
        self
    }

    fn map_colors(&mut self, to: Self, map: impl Fn(Color, Color) -> Color) {
        self.canvas = map(self.canvas, to.canvas);
        self.panel = map(self.panel, to.panel);
        self.surface = map(self.surface, to.surface);
        self.surface_hover = map(self.surface_hover, to.surface_hover);
        self.modal_bg = map(self.modal_bg, to.modal_bg);
        self.drawer_bg = map(self.drawer_bg, to.drawer_bg);
        self.toast_bg = map(self.toast_bg, to.toast_bg);
        self.modal_border = map(self.modal_border, to.modal_border);
        self.input_bg = map(self.input_bg, to.input_bg);
        self.menu_bg = map(self.menu_bg, to.menu_bg);
        self.control_bg = map(self.control_bg, to.control_bg);
        self.control_hover = map(self.control_hover, to.control_hover);
        self.secondary_hover = map(self.secondary_hover, to.secondary_hover);
        self.switch_off = map(self.switch_off, to.switch_off);
        self.switch_off_hover = map(self.switch_off_hover, to.switch_off_hover);
        self.border = map(self.border, to.border);
        self.border_strong = map(self.border_strong, to.border_strong);
        self.text_primary = map(self.text_primary, to.text_primary);
        self.text_secondary = map(self.text_secondary, to.text_secondary);
        self.text_muted = map(self.text_muted, to.text_muted);
        self.accent = map(self.accent, to.accent);
        self.accent_text = map(self.accent_text, to.accent_text);
        self.on_accent = map(self.on_accent, to.on_accent);
        self.accent_soft = map(self.accent_soft, to.accent_soft);
        self.segment_track = map(self.segment_track, to.segment_track);
        self.segment_active = map(self.segment_active, to.segment_active);
        self.tooltip_bg = map(self.tooltip_bg, to.tooltip_bg);
        self.accent_gradient.start = map(self.accent_gradient.start, to.accent_gradient.start);
        self.accent_gradient.end = map(self.accent_gradient.end, to.accent_gradient.end);
    }

    /// Builds an [`iced::Theme`] backed by this palette.
    #[must_use]
    pub fn to_iced_theme(self, mode: ThemeMode) -> Theme {
        let name = match mode {
            ThemeMode::DarkGray => "SoundCloud Dark Gray",
            ThemeMode::Amoled => "SoundCloud AMOLED",
        };
        Theme::custom(
            name.to_string(),
            iced::theme::Palette {
                background: self.canvas,
                text: self.text_primary,
                primary: self.accent,
                success: STATUS_OK,
                warning: STATUS_WARN,
                danger: STATUS_ERR,
            },
        )
    }
}

/// Flat main canvas container style.
#[must_use]
pub fn canvas_bg(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.canvas)),
        text_color: Some(pal.text_primary),
        ..Default::default()
    }
}

/// Seamless tonal panel background with zero outer rounded border.
#[must_use]
pub fn floating_panel(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.panel)),
        text_color: Some(pal.text_primary),
        ..Default::default()
    }
}

/// Queue drawer background (`#0e0e11` on Dark Gray, true `#000000` on AMOLED).
#[must_use]
pub fn drawer_panel(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.drawer_bg)),
        text_color: Some(pal.text_primary),
        ..Default::default()
    }
}

/// Toast notification surface matching modal border crispness (`#000000` on AMOLED).
#[must_use]
pub fn toast_surface(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.toast_bg)),
        border: Border {
            color: pal.modal_border,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45 * pal.text_primary.a),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 16.0,
        },
        text_color: Some(pal.text_primary),
        snap: true,
    }
}

/// Single-pixel horizontal hairline divider style.
#[must_use]
pub fn hairline_style(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.border)),
        ..Default::default()
    }
}

/// Borderless tonal card style (`radius: 10`), subtly lifting on hover.
#[must_use]
pub fn card_style(pal: AppPalette, hovered: bool) -> container::Style {
    container::Style {
        background: Some(Background::Color(if hovered {
            pal.surface_hover
        } else {
            pal.surface
        })),
        border: Border {
            radius: 10.0.into(),
            ..Default::default()
        },
        text_color: Some(pal.text_primary),
        snap: true,
        ..Default::default()
    }
}

/// Minimalist skeleton loading placeholder box without borders.
#[must_use]
pub fn skeleton_box(pal: AppPalette, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.surface)),
        border: Border {
            radius: radius.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Elevated modal card surface with a single crisp outer hairline (`radius: 14`).
#[must_use]
pub fn modal_card(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.modal_bg)),
        border: Border {
            color: pal.modal_border,
            width: 1.0,
            radius: 14.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.60 * pal.text_primary.a),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 36.0,
        },
        text_color: Some(pal.text_primary),
        snap: true,
    }
}

/// Sleek compact tooltip box (`radius: 6`, `#1e1e24` dark fill, subtle `rgba(255,255,255,0.08)` hairline).
#[must_use]
pub fn tooltip_surface(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.tooltip_bg)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
            width: 1.0,
            radius: 6.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        text_color: Some(pal.text_primary),
        snap: true,
    }
}

/// Secondary tonal button (`#23232a`, `1px` hairline, `radius: 8`) with crisp press feedback.
pub fn secondary_button(pal: AppPalette, radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = status == button::Status::Hovered;
        let pressed = status == button::Status::Pressed;
        let disabled = status == button::Status::Disabled;
        button::Style {
            background: Some(Background::Color(if pressed {
                pal.control_bg
            } else if hovered {
                pal.secondary_hover
            } else {
                pal.surface_hover
            })),
            text_color: if disabled {
                pal.text_muted
            } else {
                pal.text_primary
            },
            border: Border {
                color: if pressed {
                    pal.accent_gradient.soft_wash(0.45)
                } else if hovered {
                    pal.border_strong
                } else {
                    pal.modal_border
                },
                width: 1.0,
                radius: radius.into(),
            },
            ..Default::default()
        }
    }
}

/// Outer pill track for unified segmented controls (`radius: 9`, `1px` hairline).
#[must_use]
pub fn segment_track_style(pal: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(pal.segment_track)),
        border: Border {
            color: pal.modal_border,
            width: 1.0,
            radius: 9.0.into(),
        },
        snap: true,
        ..Default::default()
    }
}

/// Styled `34px` dropdown trigger matching the active modal palette (`8px` radius).
pub fn pick_list_style(pal: AppPalette) -> impl Fn(&Theme, pick_list::Status) -> pick_list::Style {
    move |_theme, status| {
        let hovered = matches!(status, pick_list::Status::Hovered | pick_list::Status::Opened { .. });
        pick_list::Style {
            text_color: pal.text_primary,
            placeholder_color: pal.text_muted,
            handle_color: pal.text_secondary,
            background: Background::Color(if hovered {
                pal.control_hover
            } else {
                pal.control_bg
            }),
            border: Border {
                color: if hovered {
                    pal.border_strong
                } else {
                    pal.modal_border
                },
                width: 1.0,
                radius: 8.0.into(),
            },
        }
    }
}

/// Matching dark popup menu style for [`pick_list_style`].
pub fn pick_menu_style(pal: AppPalette) -> impl Fn(&Theme) -> menu::Style {
    move |_theme| menu::Style {
        background: Background::Color(pal.menu_bg),
        border: Border {
            color: pal.border_strong,
            width: 1.0,
            radius: 8.0.into(),
        },
        text_color: pal.text_primary,
        selected_text_color: Color::WHITE.scale_alpha(pal.text_primary.a),
        selected_background: Background::Color(pal.segment_active),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55 * pal.text_primary.a),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
    }
}

/// Quiet tooltip / badge surface (`radius: 999`).
#[must_use]
pub fn pill_surface(pal: AppPalette, border_color: Color, bg: Color) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: if border_color.a > 0.0 { 1.0 } else { 0.0 },
            radius: 999.0.into(),
        },
        text_color: Some(pal.text_primary),
        snap: true,
        ..Default::default()
    }
}

/// Fully transparent hit-target button for MSAA canvas-rendered circular transport discs.
pub fn transparent_circle_button() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, _status| button::Style {
        background: None,
        text_color: Color::WHITE,
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Primary button styled with the active 2-color accent gradient, contrast-safe ink, and press feedback.
pub fn accent_button(
    pal: AppPalette,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered => {
                Background::Gradient(pal.accent_gradient.linear_diagonal_hover())
            }
            button::Status::Pressed => Background::Gradient(
                pal.accent_gradient
                    .lerp(
                        AccentGradient::new(
                            lerp_color(pal.accent_gradient.start, Color::BLACK, 0.14),
                            lerp_color(pal.accent_gradient.end, Color::BLACK, 0.14),
                        ),
                        1.0,
                    )
                    .linear_diagonal(),
            ),
            button::Status::Disabled => {
                Background::Gradient(pal.accent_gradient.linear_diagonal_disabled())
            }
            button::Status::Active => {
                Background::Gradient(pal.accent_gradient.linear_diagonal())
            }
        };
        button::Style {
            background: Some(bg),
            text_color: pal.on_accent,
            border: Border {
                color: if status == button::Status::Pressed {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.22)
                } else {
                    Color::TRANSPARENT
                },
                width: if status == button::Status::Pressed {
                    1.0
                } else {
                    0.0
                },
                radius: radius.into(),
            },
            ..Default::default()
        }
    }
}

/// Quiet icon/text button with subtle neutral hover fill.
pub fn ghost_button(pal: AppPalette, radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => Some(Background::Color(pal.surface_hover)),
            button::Status::Active | button::Status::Disabled => None,
        };
        button::Style {
            background: bg,
            text_color: match status {
                button::Status::Disabled => pal.text_muted,
                button::Status::Hovered | button::Status::Pressed => pal.text_primary,
                button::Status::Active => pal.text_secondary,
            },
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Minimalist sidebar navigation item using transparent base so a gliding `canvas` pill shows
/// smoothly underneath, with animated text color interpolation.
pub fn nav_button_gliding(
    pal: AppPalette,
    weight: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if hovered && weight < 0.85 {
            Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                0.04 * (1.0 - weight * 0.7),
            )))
        } else {
            None
        };
        let base_text = lerp_color(pal.text_secondary, pal.text_primary, weight);
        let text_color = if hovered {
            pal.text_primary
        } else {
            base_text
        };
        button::Style {
            background: bg,
            text_color,
            border: Border {
                radius: 7.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Transparent tab button used over a sliding GPU pill backdrop.
pub fn transparent_tab_button(
    pal: AppPalette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if !active && hovered {
            Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                0.04 * pal.text_primary.a,
            )))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if active || hovered {
                pal.text_primary
            } else {
                pal.text_secondary
            },
            border: Border {
                radius: 7.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Transparent segment button used over a sliding GPU pill backdrop inside [`segment_track_style`].
pub fn transparent_segment_button(
    pal: AppPalette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if !active && hovered {
            Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                0.04 * pal.text_primary.a,
            )))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if active || hovered {
                pal.text_primary
            } else {
                pal.text_secondary
            },
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Clean queue/track row button with subtle neutral tint.
pub fn track_row_button(pal: AppPalette, playing: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if playing {
            Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                0.055 * pal.text_primary.a,
            )))
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            Some(Background::Color(pal.surface_hover))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: pal.text_primary,
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Calm Windows 11-style caption Close button (`#c42b1c` red on hover).
pub fn window_close_button(pal: AppPalette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| match status {
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(Background::Color(Color::from_rgb(0xc4 as f32 / 255.0, 0x2b as f32 / 255.0, 0x1c as f32 / 255.0))),
            text_color: Color::WHITE,
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        },
        _ => button::Style {
            background: None,
            text_color: pal.text_secondary,
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        },
    }
}

/// Subtle tonal tab selector (borderless neutral pill active state).
pub fn tab_button(pal: AppPalette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.12)))
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            Some(Background::Color(pal.surface_hover))
        } else {
            Some(Background::Color(pal.surface))
        };
        button::Style {
            background: bg,
            text_color: if active {
                pal.text_primary
            } else {
                pal.text_secondary
            },
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Sleek low-contrast search input style.
pub fn search_input_style(pal: AppPalette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_theme, _status| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: pal.text_muted,
        placeholder: pal.text_muted,
        value: pal.text_primary,
        selection: pal.accent_soft,
    }
}

/// Standard modal text input style (`radius: 8`, true `#000000` on AMOLED).
pub fn field_input_style(pal: AppPalette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_theme, status| {
        let border_color = match status {
            text_input::Status::Focused { .. } => {
                Color::from_rgba(1.0, 1.0, 1.0, 0.24 * pal.text_primary.a)
            }
            text_input::Status::Hovered => pal.border_strong,
            _ => pal.modal_border,
        };
        text_input::Style {
            background: Background::Color(pal.input_bg),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 8.0.into(),
            },
            icon: pal.text_muted,
            placeholder: pal.text_muted,
            value: pal.text_primary,
            selection: pal.accent_soft,
        }
    }
}

/// Slim minimalist volume slider style (4px track, 10px thumb strictly bounded inside rail padding).
pub fn volume_slider_style(pal: AppPalette) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |_theme, status| {
        let active = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
        slider::Style {
            rail: slider::Rail {
                backgrounds: (
                    if active {
                        Background::Gradient(pal.accent_gradient.linear_horizontal())
                    } else {
                        Background::Color(pal.text_primary)
                    },
                    Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14 * pal.text_primary.a)),
                ),
                width: 4.0,
                border: Border {
                    radius: 2.0.into(),
                    ..Default::default()
                },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle {
                    radius: 5.0,
                },
                background: Background::Color(Color::WHITE.scale_alpha(pal.text_primary.a)),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    }
}

/// Subtle scrollbar styling that blends seamlessly into dark planes.
pub fn subtle_scrollable(pal: AppPalette) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_theme, status| {
        let scroller_color = match status {
            scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. } => {
                Color::from_rgba(1.0, 1.0, 1.0, 0.22)
            }
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: Background::Color(scroller_color.scale_alpha(pal.text_primary.a)),
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(pal.modal_bg),
                border: Border {
                    color: pal.modal_border,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                shadow: Shadow::default(),
                icon: pal.text_secondary,
            },
        }
    }
}

/// Sleek modal scrollbar (`rgba(255,255,255,0.16)` thumb, `0.28` on hover/drag, transparent track).
pub fn modal_scrollable(pal: AppPalette) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_theme, status| {
        let scroller_color = match status {
            scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. } => {
                Color::from_rgba(1.0, 1.0, 1.0, 0.28)
            }
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.16),
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: Background::Color(scroller_color.scale_alpha(pal.text_primary.a)),
                border: Border {
                    radius: 3.0.into(),
                    ..Default::default()
                },
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(pal.modal_bg),
                border: Border {
                    color: pal.modal_border,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                shadow: Shadow::default(),
                icon: pal.text_secondary,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_gradient_lerp_and_sample_stay_bounded_and_accurate() {
        let a = AccentGradient::CORAL_RED;
        let b = AccentGradient::ELECTRIC_IRIS;
        let mid = a.lerp(b, 0.5);
        assert!((mid.start.r - 0.5 * (a.start.r + b.start.r)).abs() < 1e-4);
        assert!((mid.end.b - 0.5 * (a.end.b + b.end.b)).abs() < 1e-4);
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);

        let s0 = a.sample(0.0);
        let s1 = a.sample(1.0);
        assert!((s0.r - a.start.r).abs() < 1e-4);
        assert!((s1.b - a.end.b).abs() < 1e-4);
    }

    #[test]
    fn media_kit_presets_and_contrast_helpers_remain_legible() {
        assert_eq!(
            AccentGradient::SOUNDCLOUD_FLAME.to_rgb_u8(),
            ([0xFF, 0x55, 0x00], [0xEC, 0x2E, 0x10])
        );
        assert_eq!(
            AccentGradient::ACID_LIME.to_rgb_u8(),
            ([0xDC, 0xF4, 0x00], [0xFF, 0xB2, 0x00])
        );
        assert_eq!(
            AccentGradient::NEON_BLOOM.to_rgb_u8(),
            ([0xFF, 0xA4, 0xF3], [0xB3, 0xA2, 0xF2])
        );
        assert_eq!(
            AccentGradient::ELECTRIC_IRIS.to_rgb_u8(),
            ([0xB3, 0xA2, 0xF2], [0x4E, 0x83, 0xDB])
        );

        // Bright Acid Lime and Neon Bloom gradients must select dark ink for readability.
        assert_eq!(AccentGradient::ACID_LIME.on_gradient_text(), SC_MEDIA_KIT_BLACK);
        assert_eq!(AccentGradient::NEON_BLOOM.on_gradient_text(), SC_MEDIA_KIT_BLACK);
        // Deep Coral Red and SoundCloud Flame select crisp white ink.
        assert_eq!(AccentGradient::CORAL_RED.on_gradient_text(), Color::WHITE);
        assert_eq!(AccentGradient::SOUNDCLOUD_FLAME.on_gradient_text(), Color::WHITE);

        // Even a very dark custom gradient lifts text_accent() to stay readable on AMOLED/Dark Gray.
        let dark = AccentGradient::new(rgb_u8(0x18, 0x10, 0x40), rgb_u8(0x10, 0x18, 0x35));
        assert!(relative_luminance(dark.text_accent()) >= 0.16);
    }
}
