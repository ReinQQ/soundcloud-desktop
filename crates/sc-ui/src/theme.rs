//! Minimalist tonal theme tokens, embedded fonts, and borderless/hairline widget styles.

use crate::motion::lerp_color;
use iced::overlay::menu;
use iced::widget::{button, container, pick_list, scrollable, slider, text_input, toggler};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector};
use sc_core::ThemeMode;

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

/// Restrained brand coral-red accent (`#fa243c`).
pub const ACCENT_CORAL: Color = Color::from_rgb(250.0 / 255.0, 36.0 / 255.0, 60.0 / 255.0);
/// Slightly brighter coral hover tint (`#ff3b5c`).
pub const ACCENT_CORAL_HOVER: Color = Color::from_rgb(1.0, 59.0 / 255.0, 92.0 / 255.0);
/// Calm green status ink (`#30d158`).
pub const STATUS_OK: Color = Color::from_rgb(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0);
/// Calm amber status ink (`#ff9f0a`).
pub const STATUS_WARN: Color = Color::from_rgb(1.0, 159.0 / 255.0, 10.0 / 255.0);
/// Calm red error ink (`#ff453a`).
pub const STATUS_ERR: Color = Color::from_rgb(1.0, 69.0 / 255.0, 58.0 / 255.0);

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
    /// Brand coral-red micro-accent.
    pub accent: Color,
    /// Soft coral wash.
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
}

impl AppPalette {
    /// Returns the curated minimalist palette for `mode`.
    #[must_use]
    pub const fn for_mode(mode: ThemeMode) -> Self {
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
                accent: ACCENT_CORAL,
                accent_soft: Color::from_rgba(250.0 / 255.0, 36.0 / 255.0, 60.0 / 255.0, 0.12),
                glow_alpha: 0.065,
                scrim_alpha: 0.72,
                segment_track: Color::from_rgb(0x11 as f32 / 255.0, 0x11 as f32 / 255.0, 0x14 as f32 / 255.0),
                segment_active: Color::from_rgb(0x28 as f32 / 255.0, 0x28 as f32 / 255.0, 0x30 as f32 / 255.0),
                tooltip_bg: Color::from_rgb(0x1e as f32 / 255.0, 0x1e as f32 / 255.0, 0x24 as f32 / 255.0),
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
                accent: ACCENT_CORAL,
                accent_soft: Color::from_rgba(250.0 / 255.0, 36.0 / 255.0, 60.0 / 255.0, 0.14),
                glow_alpha: 0.048,
                scrim_alpha: 0.88,
                segment_track: Color::BLACK,
                segment_active: Color::from_rgb(0x14 as f32 / 255.0, 0x14 as f32 / 255.0, 0x19 as f32 / 255.0),
                tooltip_bg: Color::from_rgb(0x0a as f32 / 255.0, 0x0a as f32 / 255.0, 0x0d as f32 / 255.0),
            },
        }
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
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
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
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.60),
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

/// Secondary tonal button (`#23232a`, `1px` hairline, `radius: 8`).
pub fn secondary_button(pal: AppPalette, radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let disabled = status == button::Status::Disabled;
        button::Style {
            background: Some(Background::Color(if hovered {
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
                color: if hovered {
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

/// Modern `36x20px` toggle switch (near-black OFF on AMOLED, `#e62a42` ON, crisp white thumb).
pub fn switch_style(pal: AppPalette) -> impl Fn(&Theme, toggler::Status) -> toggler::Style {
    move |_theme, status| {
        let (is_on, hovered) = match status {
            toggler::Status::Active { is_toggled } => (is_toggled, false),
            toggler::Status::Hovered { is_toggled } => (is_toggled, true),
            toggler::Status::Disabled { is_toggled } => (is_toggled, false),
        };
        let off_bg = if hovered {
            pal.switch_off_hover
        } else {
            pal.switch_off
        };
        let on_bg = if hovered {
            Color::from_rgb(0xf2 as f32 / 255.0, 0x36 as f32 / 255.0, 0x4e as f32 / 255.0)
        } else {
            Color::from_rgb(0xe6 as f32 / 255.0, 0x2a as f32 / 255.0, 0x42 as f32 / 255.0)
        };
        toggler::Style {
            background: Background::Color(if is_on { on_bg } else { off_bg }),
            background_border_width: 1.0,
            background_border_color: if is_on { Color::TRANSPARENT } else { pal.modal_border },
            foreground: Background::Color(Color::WHITE),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: Some(pal.text_primary),
            border_radius: Some(999.0.into()),
            padding_ratio: 0.12,
        }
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
        selected_text_color: Color::WHITE,
        selected_background: Background::Color(pal.segment_active),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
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

/// Primary monochrome white circular Play/Pause button for the player dock.
pub fn white_play_button(radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => Color::WHITE,
            button::Status::Disabled => Color::from_rgba(1.0, 1.0, 1.0, 0.45),
            button::Status::Active => Color::from_rgb(0xf2 as f32 / 255.0, 0xf2 as f32 / 255.0, 0xf5 as f32 / 255.0),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::from_rgb(0x11 as f32 / 255.0, 0x11 as f32 / 255.0, 0x13 as f32 / 255.0),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Button style for primary coral-red actions (used sparingly).
pub fn coral_button(radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => ACCENT_CORAL_HOVER,
            button::Status::Disabled => Color::from_rgba(250.0 / 255.0, 36.0 / 255.0, 60.0 / 255.0, 0.42),
            button::Status::Active => ACCENT_CORAL,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                radius: radius.into(),
                ..Default::default()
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
            Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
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
            Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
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
            Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.055)))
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
            text_input::Status::Focused { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.24),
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
                    Background::Color(if active { pal.accent } else { pal.text_primary }),
                    Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14)),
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
                background: Background::Color(Color::WHITE),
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
                background: Background::Color(scroller_color),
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
                background: Background::Color(scroller_color),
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
