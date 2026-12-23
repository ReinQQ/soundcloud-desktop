//! Modernized modal overlays (Settings, Sign-In, Add-to-Playlist, Edit Profile),
//! Account popover menu, and non-blocking toast notifications.

use crate::app::{ActiveModal, Message, ToastNotice};
use crate::artwork::ArtworkView;
use crate::canvas_widgets::{passive_when, pill_toggle_at, sliding_tab_backdrop};
use crate::icons;
use crate::models::{format_bytes, truncate_ellipsis, UiPlaylist, UserProfile};
use crate::motion::{clamp01, MotionState, OverlayMotion};
use crate::theme::{
    self, AccentGradient, AppPalette, FONT_MONO, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD,
    STATUS_ERR, STATUS_OK, STATUS_WARN,
};
use crate::views::common::artwork_box;
use iced::widget::image::{FilterMethod, Handle as ImageHandle, Image};
use iced::widget::{
    button, center, column, container, mouse_area, opaque, row, scrollable, slider,
    space, text, text_input, Stack,
};
use iced::{Alignment, Border, Color, ContentFit, Element, Length, Padding};
use sc_audio::{EQ_BAND_LABELS, EQ_MAX_DB, EQ_MIN_DB};
use sc_core::{
    AnimationFps, RenderBackend, AccentPreset, CacheUsage, EqPreset, ProxyTestDetails, SnowMode, ThemeMode, UpdateInfo,
    VisualizerMode, YtdlpStatus, CURRENT_VERSION,
};

const BTN_H: f32 = 34.0;

/// View-only snapshot passed to [`view_modal`] for Settings modal fields.
pub struct SettingsModalView<'a> {
    /// Per-control transitions for the current frame.
    pub motion: &'a MotionState,
    /// Compact filter query typed at the top of the Settings modal.
    pub search_query: &'a str,
    /// Draft theme mode.
    pub theme: ThemeMode,
    /// Draft 2-color accent gradient preset (or `AdaptiveCoverGlow`).
    pub accent_preset: AccentPreset,
    /// Draft custom background image/GIF/WebP file path (`None` = solid surface).
    pub custom_bg_path: Option<&'a str>,
    /// Whether a background image or blur pass is currently decoding off-thread.
    pub bg_loading: bool,
    /// Optional status/cap notice from custom background decoding.
    pub bg_status_note: Option<&'a str>,
    /// Draft background dim scrim opacity (`0.0..=0.90`).
    pub bg_dim: f32,
    /// Draft one-shot background blur radius (`0..=24` px).
    pub bg_blur: u8,
    /// Draft translucent panel opacity over custom background (`0.35..=1.0`).
    pub panel_opacity: f32,
    /// Draft auto-match accent gradient from custom background toggle.
    pub bg_auto_accent: bool,
    /// Draft ambient canvas glow intensity (`0.0..=1.0`; `0.0` = Off / pure AMOLED).
    pub ambient_glow_intensity: f32,
    /// Draft falling snow overlay mode (`Off` / `Light` / `Heavy`).
    pub snow_mode: SnowMode,
    /// Live animation preference.
    pub fps: AnimationFps,
    /// Next launch preference.
    pub backend: RenderBackend,
    /// Startup backend.
    pub active: RenderBackend,
    /// Why the startup API was selected.
    pub backend_source: crate::BackendSource,
    /// Draft live PCM audio visualizer mode (`Off` / `PlayerGlow` / `MinimalBars`).
    pub visualizer_mode: VisualizerMode,
    /// Live 5-band equalizer enable toggle.
    pub eq_enabled: bool,
    /// Live 5-band equalizer preset.
    pub eq_preset: EqPreset,
    /// Live smooth volume normalization toggle.
    pub volume_normalization: bool,
    /// Draft Windows global hotkeys toggle.
    pub global_hotkeys_enabled: bool,
    /// Latest computed disk cache usage breakdown (`None` while scanning).
    pub cache_usage: Option<CacheUsage>,
    /// Whether `Clear Cache` is currently running.
    pub cache_clearing: bool,
    /// Draft proxy enabled flag.
    pub proxy_enabled: bool,
    /// Draft proxy URL string.
    pub proxy_url: &'a str,
    /// Whether proxy URL credentials are temporarily revealed (`false` by default).
    pub proxy_revealed: bool,
    /// Draft Discord RPC toggle.
    pub discord_enabled: bool,
    /// Draft minimize-to-tray toggle.
    pub minimize_to_tray: bool,
    /// Draft opt-in `yt-dlp` audio fallback toggle for `WidevineDrm` tracks.
    pub ytdlp_fallback_enabled: bool,
    /// Latest local `yt-dlp` availability probe result.
    pub ytdlp_status: &'a YtdlpStatus,
    /// Whether an in-app `yt-dlp` download/update is currently running.
    pub ytdlp_downloading: bool,
    /// Last installation error, kept next to the status across modal reopenings.
    pub ytdlp_error: Option<&'a str>,
    /// Whether a recent `yt-dlp` attempt hit YouTube's bot check on the active proxy IP.
    pub ytdlp_bot_check_seen: bool,
    /// Draft audio output device name (`None` = system default).
    pub audio_device: Option<&'a str>,
    /// Enumerated `cpal` output devices.
    pub audio_devices: &'a [String],
    /// Whether `Test Proxy` is currently running.
    pub proxy_testing: bool,
    /// Latest diagnostic result from `Test Proxy`.
    pub proxy_test_result: Option<&'a ProxyTestDetails>,
    /// Collapsible Advanced DataDome section expansion flag.
    pub advanced_open: bool,
    /// Draft `datadome` cookie paste field.
    pub datadome_input: &'a str,
    /// Whether a `datadome` cookie is currently saved in settings.
    pub datadome_is_set: bool,
    /// Signed-in user summary, if any.
    pub user: Option<&'a UserProfile>,
    /// Whether `SaveSettings` is currently in flight (blocks backdrop close).
    pub saving: bool,
    /// Responsive modal width clamped to current window width (`460..=620`).
    pub max_width: f32,
    /// Animated sliding index (`0.0..=1.0`) for `Dark Gray | AMOLED`.
    pub theme_seg_pos: f32,
    /// Animated sliding index (`0.0..=3.0`) for `HTTP | HTTPS | SOCKS4 | SOCKS5`.
    pub proxy_seg_pos: f32,
    /// Whether a GitHub Releases update check is currently in flight.
    pub update_checking: bool,
    /// Whether a 1-click SHA-256 self-update download/verification is currently running.
    pub update_installing: bool,
    /// Optional status text while installing a verified update.
    pub update_status_msg: Option<&'a str>,
    /// Newly available GitHub Release, if found.
    pub available_update: Option<&'a UpdateInfo>,
    /// Specific redacted error from the last update check, if it failed.
    pub update_error: Option<&'a str>,
    /// Inline validation or save error.
    pub error: Option<&'a str>,
}

/// View-only snapshot passed to [`view_modal`] for `AddToPlaylist`.
pub struct AddToPlaylistModalView<'a> {
    /// Per-control transitions for the current frame.
    pub motion: &'a MotionState,
    /// Target track ID.
    pub track_id: u64,
    /// User's playlists.
    pub playlists: &'a [UiPlaylist],
    /// Signed-in owner.
    pub user_id: Option<u64>,
    /// Playlist and removal flag of the pending toggle.
    pub pending: Option<(i64, bool)>,
    /// Playlists whose membership could not be verified.
    pub failed: &'a std::collections::HashSet<i64>,
    /// Filter query typed inside the modal.
    pub filter: &'a str,
    /// Whether inline `+ New Playlist` creator is open.
    pub creating: bool,
    /// Draft title for new playlist.
    pub new_title: &'a str,
    /// Draft visibility (`true` = public, `false` = private).
    pub new_public: bool,
    /// Busy flag while creating/adding.
    pub busy: bool,
    /// Inline error message.
    pub error: Option<&'a str>,
}

/// View-only snapshot passed to [`view_modal`] for `EditProfile`.
pub struct EditProfileModalView<'a> {
    /// Draft display name.
    pub username: &'a str,
    /// Draft city.
    pub city: &'a str,
    /// Draft country.
    pub country: &'a str,
    /// Draft bio/description.
    pub description: &'a str,
    /// Current avatar URL before replacement.
    pub current_avatar_url: Option<&'a str>,
    /// Current banner URL before replacement.
    pub current_banner_url: Option<&'a str>,
    /// Preview handle for a newly picked local avatar image.
    pub avatar_preview: Option<&'a ImageHandle>,
    /// Preview handle for a newly picked local banner image.
    pub banner_preview: Option<&'a ImageHandle>,
    /// Busy flag during upload/save.
    pub saving: bool,
    /// Inline error text.
    pub error: Option<&'a str>,
}

/// View-only snapshot passed to [`view_modal`] for Sign-In modal fields.
pub struct SignInModalView<'a> {
    /// Currently signed-in user, if any.
    pub user: Option<&'a UserProfile>,
    /// Draft `oauth_token` input string.
    pub token_input: &'a str,
    /// Whether the pasted `oauth_token` is temporarily revealed (`false` by default).
    pub token_revealed: bool,
    /// Verification in progress.
    pub busy: bool,
    /// Inline auth error message.
    pub error: Option<&'a str>,
}

/// View-only snapshot passed to [`view_eq_popover`] for the main-screen EQ popover.
pub struct EqPopoverView {
    /// Whether the 5-band equalizer is currently active (not bypassed).
    pub enabled: bool,
    /// Animated thumb position (`0.0` = off, `1.0` = on) for the EQ bypass toggle.
    pub enabled_thumb: f32,
    /// Currently selected EQ preset (`Custom` when sliders diverge from built-in presets).
    pub preset: EqPreset,
    /// Five band gains in dB (`-12.0..=+12.0`).
    pub bands_db: [f32; 5],
    /// Whether smooth volume normalization is enabled.
    pub volume_normalization: bool,
    /// Animated thumb position (`0.0` = off, `1.0` = on) for the normalization toggle.
    pub norm_thumb: f32,
    /// Eased open/close animation progress (`0.0..=1.0`).
    pub motion: OverlayMotion,
    /// `true` while open; `false` during fade-out so clicks pass straight through.
    pub interactive: bool,
}

fn modal_backdrop<'a>(
    content: Element<'a, Message>,
    pal: AppPalette,
    motion: OverlayMotion,
    allow_backdrop_close: bool,
    interactive: bool,
) -> Element<'a, Message> {
    let p = motion.opacity.value();
    let scrim_alpha = pal.scrim_alpha * p;
    // A centered container shifts the card by half its extra top padding.
    let settle_top = 2.0 * motion.offset.value();
    let card_body = opaque(content);
    let settled = container(card_body).padding(Padding {
        top: settle_top,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });
    let backdrop = container(center(settled))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Color::from_rgba(0.0, 0.0, 0.0, scrim_alpha).into()),
            ..Default::default()
        });
    let mut layer = mouse_area(backdrop);
    if allow_backdrop_close {
        layer = layer.on_press(Message::CloseModal);
    }
    passive_when(opaque(layer), !interactive)
}

fn modal_header<'a>(title: &'static str, allow_close: bool, pal: AppPalette) -> Element<'a, Message> {
    let mut close_btn = button(
        container(icons::close(14.5, pal.text_secondary))
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .center_x(Length::Fixed(28.0))
            .center_y(Length::Fixed(28.0)),
    )
    .padding(0)
    .style(theme::ghost_button(pal, 7.0));
    if allow_close {
        close_btn = close_btn.on_press(Message::CloseModal);
    }

    container(
        row![
            text(title)
                .size(15)
                .font(FONT_UI_BOLD)
                .color(pal.text_primary),
            space::horizontal(),
            close_btn,
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 18.0,
        right: 20.0,
        bottom: 14.0,
        left: 22.0,
    })
    .width(Length::Fill)
    .into()
}

fn modal_divider<'a>(pal: AppPalette) -> Element<'a, Message> {
    container(space::horizontal())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| theme::hairline_style(pal))
        .into()
}

fn section_eyebrow<'a>(label: &'static str, pal: AppPalette) -> Element<'a, Message> {
    text(label)
        .size(9.5)
        .font(FONT_UI_SEMIBOLD)
        .color(pal.text_muted)
        .into()
}

fn animated_switch<'a>(
    motion: &MotionState,
    index: usize,
    message: Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    mouse_area(pill_toggle_at(
        Some(motion.switch_hover[index].value()),
        motion.switches[index].value(),
        message,
        pal,
    ))
    .on_enter(Message::SwitchHover(index, true))
    .on_exit(Message::SwitchHover(index, false))
    .into()
}

fn switch_row<'a>(
    motion: &MotionState,
    index: usize,
    label: &'static str,
    subtitle: Option<&'static str>,
    is_on: bool,
    on_toggle: fn(bool) -> Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    let label_col: Element<'a, Message> = match subtitle {
        Some(sub) => column![
            text(label)
                .size(11.5)
                .font(FONT_UI_MEDIUM)
                .color(pal.text_primary),
            text(sub).size(10).color(pal.text_muted),
        ]
        .spacing(3)
        .width(Length::Fill)
        .into(),
        None => text(label)
            .size(11.5)
            .font(FONT_UI_MEDIUM)
            .color(pal.text_primary)
            .width(Length::Fill)
            .into(),
    };

    let sw = animated_switch(motion, index, on_toggle(!is_on), pal);

    row![label_col, sw]
        .spacing(16)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn uniform_btn<'a>(
    label: &'a str,
    primary: bool,
    enabled: bool,
    on_press: Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    let mut b = button(
        container(text(label).size(11.5).font(FONT_UI_MEDIUM))
            .height(Length::Fixed(BTN_H))
            .center_y(Length::Fixed(BTN_H)),
    )
    .height(Length::Fixed(BTN_H))
    .padding([0, 16]);

    if primary {
        b = b.style(theme::accent_button(pal, 8.0));
    } else {
        b = b.style(theme::secondary_button(pal, 8.0));
    }
    if enabled {
        b = b.on_press(on_press);
    }
    b.into()
}

fn eye_toggle_btn<'a>(revealed: bool, msg: Message, pal: AppPalette) -> Element<'a, Message> {
    button(
        container(if revealed {
            icons::eye_off(14.5, pal.text_secondary)
        } else {
            icons::eye(14.5, pal.text_secondary)
        })
        .width(Length::Fixed(BTN_H))
        .height(Length::Fixed(BTN_H))
        .center_x(Length::Fixed(BTN_H))
        .center_y(Length::Fixed(BTN_H)),
    )
    .width(Length::Fixed(BTN_H))
    .height(Length::Fixed(BTN_H))
    .padding(0)
    .on_press(msg)
    .style(theme::secondary_button(pal, 8.0))
    .into()
}

/// Renders the compact top-right account popover menu with smooth fade/slide support.
#[must_use]
pub fn view_account_menu<'a>(
    user: &'a UserProfile,
    motion: OverlayMotion,
    interactive: bool,
    pal: AppPalette,
) -> Element<'a, Message> {
    let pal = pal.faded(motion.opacity.value());
    let menu = container(
        column![
            container(
                column![
                    text(&user.username)
                        .size(13)
                        .font(FONT_UI_SEMIBOLD)
                        .color(pal.text_primary),
                    text(format!("ID {}", user.id))
                        .size(10.5)
                        .font(FONT_MONO)
                        .color(pal.text_muted),
                ]
                .spacing(2),
            )
            .padding([7, 10]),
            modal_divider(pal),
            space::vertical().height(Length::Fixed(2.0)),
            menu_action_btn("View Profile", Message::OpenProfile(user.id), pal),
            menu_action_btn("Settings", Message::OpenSettings, pal),
            menu_action_btn("Reconnect Token", Message::OpenSignIn, pal),
            menu_action_btn("Sign Out", Message::SignOut, pal),
        ]
        .spacing(2)
        .width(Length::Fixed(192.0)),
    )
    .padding(6)
    .style(move |_| theme::modal_card(pal));
    let body = opaque(menu);
    let slide_top = 48.0 + motion.offset.value();
    let positioned = container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Right)
        .align_y(iced::alignment::Vertical::Top)
        .padding(Padding {
            top: slide_top,
            right: 132.0,
            bottom: 0.0,
            left: 0.0,
        });

    passive_when(
        mouse_area(positioned).on_press(Message::CloseAccountMenu).into(),
        !interactive,
    )
}

/// Renders the compact frosted Equalizer popover anchored above the dock's EQ button.
#[must_use]
pub fn view_eq_popover<'a>(v: EqPopoverView, pal: AppPalette) -> Element<'a, Message> {
    let p = v.motion.opacity.value();
    let pal = pal.faded(p);
    let accent_mid = pal.accent_gradient.sample(0.5);
    let is_custom = v.preset == EqPreset::Custom;
    let is_flat = v.preset == EqPreset::Flat
        && v.bands_db.iter().all(|g| g.abs() <= 0.05);

    let reset_btn = button(
        container(
            text("Reset")
                .size(10.5)
                .font(FONT_UI_MEDIUM)
                .color(if is_flat {
                    pal.text_muted
                } else {
                    pal.text_secondary
                }),
        )
        .height(Length::Fixed(24.0))
        .center_y(Length::Fixed(24.0)),
    )
    .padding([0, 9])
    .height(Length::Fixed(24.0))
    .on_press_maybe((v.interactive && !is_flat).then_some(Message::EqResetFlat))
    .style(theme::ghost_button(pal, 6.0));

    let header = row![
        icons::equalizer(
            14.5,
            Color::from_rgba(
                if v.enabled { accent_mid.r } else { pal.text_secondary.r },
                if v.enabled { accent_mid.g } else { pal.text_secondary.g },
                if v.enabled { accent_mid.b } else { pal.text_secondary.b },
                p,
            ),
        ),
        text("Equalizer")
            .size(13.0)
            .font(FONT_UI_BOLD)
            .color(pal.text_primary),
        space::horizontal(),
        reset_btn,
        pill_toggle_at(
            None,
            v.enabled_thumb,
            Message::EqEnabledChanged(!v.enabled),
            pal,
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut preset_pills: Vec<Element<'a, Message>> = EqPreset::BUILTIN
        .iter()
        .copied()
        .map(|preset| {
            let selected = v.preset == preset;
            button(
                text(preset.label())
                    .size(10.0)
                    .font(FONT_UI_MEDIUM)
                    .color(if selected {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    })
                    .wrapping(text::Wrapping::None),
            )
            .padding([5, 9])
            .on_press_maybe(v.interactive.then_some(Message::EqPresetSelected(preset)))
            .style(move |_, status| {
                let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                let bg = if selected {
                    pal.accent_soft
                } else if hovered {
                    pal.surface_hover
                } else {
                    pal.segment_track
                };
                let bd = if selected {
                    Color::from_rgba(accent_mid.r, accent_mid.g, accent_mid.b, 0.72 * p)
                } else if hovered {
                    pal.border_strong
                } else {
                    pal.modal_border
                };
                button::Style {
                    background: Some(bg.into()),
                    border: Border {
                        color: bd,
                        width: 1.0,
                        radius: 7.0.into(),
                    },
                    text_color: pal.text_primary,
                    ..Default::default()
                }
            })
            .into()
        })
        .collect();

    if is_custom {
        preset_pills.push(
            container(
                text("Custom")
                    .size(10.0)
                    .font(FONT_UI_MEDIUM)
                    .color(pal.accent_text),
            )
            .padding([5, 9])
            .style(move |_| container::Style {
                background: Some(
                    pal.accent_soft
                    .into(),
                ),
                border: Border {
                    color: Color::from_rgba(accent_mid.r, accent_mid.g, accent_mid.b, 0.72 * p),
                    width: 1.0,
                    radius: 7.0.into(),
                },
                ..Default::default()
            })
            .into(),
        );
    }

    let mut sliders_col = column![].spacing(8);
    for (idx, freq_label) in EQ_BAND_LABELS.iter().enumerate() {
        let db = v.bands_db[idx].clamp(EQ_MIN_DB, EQ_MAX_DB);
        let sign = if db > 0.05 { "+" } else { "" };
        let label_alpha = if v.enabled { 0.92 * p } else { 0.45 * p };
        sliders_col = sliders_col.push(
            row![
                text(*freq_label)
                    .size(10.5)
                    .font(FONT_MONO)
                    .color(Color::from_rgba(
                        pal.text_secondary.r,
                        pal.text_secondary.g,
                        pal.text_secondary.b,
                        label_alpha,
                    ))
                    .width(Length::Fixed(48.0)),
                slider(EQ_MIN_DB..=EQ_MAX_DB, db, move |val| Message::EqBandChanged {
                    band: idx,
                    gain_db: val,
                })
                .on_release(Message::CommitEqSettings)
                .step(0.5_f32)
                .width(Length::Fill)
                .style(theme::volume_slider_style(pal)),
                text(format!("{sign}{db:.1} dB"))
                    .size(10.0)
                    .font(FONT_MONO)
                    .color(if v.enabled && db.abs() > 0.05 {
                        pal.accent_text
                    } else {
                        Color::from_rgba(
                            pal.text_muted.r,
                            pal.text_muted.g,
                            pal.text_muted.b,
                            label_alpha,
                        )
                    })
                    .width(Length::Fixed(52.0))
                    .align_x(Alignment::End),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    let norm_row = row![
        column![
            text("Volume normalization")
                .size(11.5)
                .font(FONT_UI_MEDIUM)
                .color(pal.text_primary),
            text("Smooth RMS leveling & soft limiter")
                .size(9.5)
                .color(pal.text_muted),
        ]
        .spacing(2)
        .width(Length::Fill),
        pill_toggle_at(
            None,
            v.norm_thumb,
            Message::VolumeNormChanged(!v.volume_normalization),
            pal,
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let card = container(
        column![
            header,
            iced::widget::Row::with_children(preset_pills)
                .spacing(5)
                .wrap(),
            modal_divider(pal),
            sliders_col,
            modal_divider(pal),
            norm_row,
        ]
        .spacing(11)
        .width(Length::Fixed(336.0)),
    )
    .padding(Padding {
        top: 14.0,
        right: 16.0,
        bottom: 14.0,
        left: 16.0,
    })
    .style(move |_| {
        let mut s = theme::modal_card(pal);
        if let Some(iced::Background::Color(mut bg)) = s.background {
            bg.a = (bg.a * 0.94).min(0.96);
            s.background = Some(bg.into());
        }
        s.border = Border {
            color: Color::from_rgba(
                accent_mid.r * 0.35 + pal.modal_border.r * 0.65,
                accent_mid.g * 0.35 + pal.modal_border.g * 0.65,
                accent_mid.b * 0.35 + pal.modal_border.b * 0.65,
                0.78 * p,
            ),
            width: 1.0,
            radius: 12.0.into(),
        };
        s.shadow = iced::Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.52 * p),
            offset: iced::Vector::new(0.0, 10.0),
            blur_radius: 26.0,
        };
        s
    });

    let body = opaque(card);
    let bottom_pad = 92.0 - v.motion.offset.value();
    let positioned = container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Right)
        .align_y(iced::alignment::Vertical::Bottom)
        .padding(Padding {
            top: 0.0,
            right: 138.0,
            bottom: bottom_pad,
            left: 0.0,
        });

    passive_when(
        mouse_area(positioned).on_press(Message::CloseEqPopover).into(),
        !v.interactive,
    )
}

fn menu_action_btn<'a>(label: &'static str, msg: Message, pal: AppPalette) -> Element<'a, Message> {
    button(
        container(text(label).size(12.5).font(FONT_UI_MEDIUM).color(pal.text_primary))
            .height(Length::Fixed(30.0))
            .center_y(Length::Fixed(30.0)),
    )
    .width(Length::Fill)
    .height(Length::Fixed(30.0))
    .padding([0, 10])
    .on_press(msg)
    .style(theme::ghost_button(pal, 6.0))
    .into()
}

/// Renders the currently open modal overlay.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view_modal<'a>(
    modal: &'a ActiveModal,
    sign_in: SignInModalView<'a>,
    settings: SettingsModalView<'a>,
    add_playlist: AddToPlaylistModalView<'a>,
    edit_profile: EditProfileModalView<'a>,
    artwork: ArtworkView<'a>,
    motion: OverlayMotion,
    interactive: bool,
    pal: AppPalette,
) -> Element<'a, Message> {
    let allow_close = match modal {
        ActiveModal::Settings => !settings.saving && !settings.update_installing,
        ActiveModal::SignIn => !sign_in.busy,
        ActiveModal::EditProfile => !edit_profile.saving,
        ActiveModal::AddToPlaylist(_) => !add_playlist.busy,
        ActiveModal::Hotkeys => true,
    };

    let pal = pal.faded(motion.opacity.value());
    let card = match modal {
        ActiveModal::SignIn => sign_in_card(sign_in, pal),
        ActiveModal::Settings => settings_card(settings, pal),
        ActiveModal::AddToPlaylist(_) => add_to_playlist_card(add_playlist, artwork, pal),
        ActiveModal::EditProfile => edit_profile_card(edit_profile, artwork, pal),
        ActiveModal::Hotkeys => hotkeys_card(settings.global_hotkeys_enabled, pal),
    };
    modal_backdrop(card, pal, motion, allow_close, interactive)
}

fn hotkeys_card<'a>(global_enabled: bool, pal: AppPalette) -> Element<'a, Message> {
    let key_row = |keys: &'static str, desc: &'static str| {
        row![
            text(desc)
                .size(11.5)
                .color(pal.text_primary)
                .width(Length::Fill),
            container(
                text(keys)
                    .size(10.5)
                    .font(FONT_MONO)
                    .color(pal.accent_text),
            )
            .padding([3, 8])
            .style(move |_| theme::pill_surface(pal, pal.modal_border, pal.segment_track)),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
    };

    let in_app = column![
        section_eyebrow("IN-APP SHORTCUTS", pal),
        key_row("Space", "Play / Pause"),
        key_row("← / →", "Seek -5s / +5s"),
        key_row("↑ / ↓", "Volume up / down"),
        key_row("Ctrl + K", "Focus search bar"),
        key_row("Ctrl + ,", "Open Settings"),
        key_row("Ctrl + M", "Toggle Compact Mini-Player"),
        key_row("Q", "Toggle Queue & History drawer"),
        key_row("E", "Toggle Equalizer (EQ) popover"),
        key_row("Alt + ← / →", "Navigate Back / Forward"),
        key_row("?", "Show this shortcuts cheatsheet"),
        key_row("Esc", "Close modal, menu, or drawer"),
    ]
    .spacing(8);

    let global_status = if global_enabled {
        "Enabled (works unfocused / in tray)"
    } else {
        "Disabled — enable in Settings → Integrations"
    };
    let global_sec = column![
        row![
            section_eyebrow("GLOBAL HOTKEYS (WINDOWS)", pal),
            space::horizontal(),
            text(global_status)
                .size(10.0)
                .color(if global_enabled { STATUS_OK.scale_alpha(pal.text_primary.a) } else { pal.text_muted }),
        ]
        .align_y(Alignment::Center),
        key_row("Ctrl + Alt + Space", "Play / Pause"),
        key_row("Ctrl + Alt + →", "Next track"),
        key_row("Ctrl + Alt + ←", "Previous track"),
        key_row("Ctrl + Alt + L", "Like / Unlike active track"),
    ]
    .spacing(8);

    let body = column![in_app, modal_divider(pal), global_sec]
        .spacing(14)
        .padding(Padding {
            top: 16.0,
            right: 22.0,
            bottom: 18.0,
            left: 22.0,
        });

    let footer = container(
        row![
            space::horizontal(),
            uniform_btn("Done", true, true, Message::CloseModal, pal),
        ]
        .spacing(8),
    )
    .padding(Padding {
        top: 12.0,
        right: 22.0,
        bottom: 16.0,
        left: 22.0,
    })
    .width(Length::Fill);

    container(
        column![
            modal_header("Keyboard Shortcuts", true, pal),
            modal_divider(pal),
            body,
            modal_divider(pal),
            footer,
        ]
        .width(Length::Fixed(488.0)),
    )
    .style(move |_| theme::modal_card(pal))
    .into()
}

fn sign_in_card<'a>(v: SignInModalView<'a>, pal: AppPalette) -> Element<'a, Message> {
    let title = if v.user.is_some() {
        "Account"
    } else {
        "Sign in with oauth_token"
    };
    let mut body = column![].spacing(14).padding(Padding {
        top: 16.0,
        right: 22.0,
        bottom: 18.0,
        left: 22.0,
    });

    if let Some(profile) = v.user {
        body = body.push(
            container(
                row![
                    icons::user(20.0, pal.accent),
                    column![
                        text(&profile.username)
                            .size(14)
                            .font(FONT_UI_SEMIBOLD)
                            .color(pal.text_primary),
                        text(format!("ID {}", profile.id))
                            .size(11)
                            .font(FONT_MONO)
                            .color(pal.text_muted),
                    ]
                    .spacing(2),
                    space::horizontal(),
                    uniform_btn("Profile", false, true, Message::OpenProfile(profile.id), pal),
                    uniform_btn("Sign out", false, true, Message::SignOut, pal),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(12)
            .width(Length::Fill)
            .style(move |_| theme::card_style(pal, false)),
        );
    }

    let steps = container(
        column![
            step_line("1", "Open soundcloud.com in your browser and press F12.", pal),
            step_line("2", "Go to Application → Cookies → https://soundcloud.com.", pal),
            step_line("3", "Copy the value of oauth_token and paste it below.", pal),
        ]
        .spacing(8),
    )
    .padding(12)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(pal.segment_track.into()),
        border: Border {
            color: pal.modal_border,
            width: 1.0,
            radius: 9.0.into(),
        },
        ..Default::default()
    });

    body = body.push(steps);
    body = body.push(
        row![
            text_input("Paste oauth_token value", v.token_input)
                .secure(!v.token_revealed)
                .font(FONT_MONO)
                .size(11.5)
                .padding([8, 10])
                .width(Length::Fill)
                .on_input(Message::TokenInputChanged)
                .on_submit(Message::SubmitToken)
                .style(theme::field_input_style(pal)),
            eye_toggle_btn(v.token_revealed, Message::ToggleTokenReveal, pal),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    if let Some(err) = v.error {
        body = body.push(
            text(err)
                .size(12)
                .color(STATUS_ERR.scale_alpha(pal.text_primary.a)),
        );
    }

    let footer = container(
        row![
            space::horizontal(),
            uniform_btn("Cancel", false, !v.busy, Message::CloseModal, pal),
            uniform_btn(
                if v.busy { "Verifying..." } else { "Connect" },
                true,
                !v.busy,
                Message::SubmitToken,
                pal,
            ),
        ]
        .spacing(8),
    )
    .padding(Padding {
        top: 12.0,
        right: 22.0,
        bottom: 16.0,
        left: 22.0,
    })
    .width(Length::Fill);

    container(
        column![
            modal_header(title, !v.busy, pal),
            modal_divider(pal),
            body,
            modal_divider(pal),
            footer,
        ]
        .width(Length::Fixed(468.0)),
    )
    .style(move |_| theme::modal_card(pal))
    .into()
}

fn step_line<'a>(num: &'static str, body: &'static str, pal: AppPalette) -> Element<'a, Message> {
    row![
        container(text(num).size(10.5).font(FONT_MONO).color(pal.accent_text))
            .width(Length::Fixed(20.0))
            .height(Length::Fixed(20.0))
            .center_x(Length::Fixed(20.0))
            .center_y(Length::Fixed(20.0))
            .style(move |_| theme::pill_surface(
                pal,
                pal.accent_gradient.soft_wash(0.30),
                pal.accent_soft,
            )),
        text(body).size(12.5).color(pal.text_secondary),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn matches_settings_filter(query_lc: &str, haystack: &str) -> bool {
    if query_lc.is_empty() {
        return true;
    }
    query_lc
        .split_whitespace()
        .all(|tok| haystack.to_ascii_lowercase().contains(tok))
}

fn accent_preset_pill<'a>(
    preset: AccentPreset,
    selected: bool,
    pal: AppPalette,
) -> Element<'a, Message> {
    let preview_grad = if preset == AccentPreset::AdaptiveCoverGlow {
        pal.accent_gradient
    } else {
        let gradient = AccentGradient::from_preset(preset);
        AccentGradient {
            start: gradient.start.scale_alpha(pal.text_primary.a),
            end: gradient.end.scale_alpha(pal.text_primary.a),
        }
    };
    let swatch = container(space::horizontal().width(Length::Fixed(14.0)))
        .width(Length::Fixed(14.0))
        .height(Length::Fixed(14.0))
        .style(move |_| container::Style {
            background: Some(preview_grad.linear_diagonal().into()),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.25 * pal.text_primary.a),
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        });

    button(
        row![
            swatch,
            text(preset.label())
                .size(10.5)
                .font(FONT_UI_MEDIUM)
                .color(if selected {
                    pal.text_primary
                } else {
                    pal.text_secondary
                })
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([6, 10])
    .on_press(Message::DraftAccentPresetChanged(preset))
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(
                if selected {
                    pal.accent_soft
                } else if hovered {
                    pal.surface_hover
                } else {
                    pal.segment_track
                }
                .into(),
            ),
            border: Border {
                color: if selected {
                    pal.accent_gradient.solid()
                } else if hovered {
                    pal.border_strong
                } else {
                    pal.modal_border
                },
                width: 1.0,
                radius: 8.0.into(),
            },
            text_color: pal.text_primary,
            ..Default::default()
        }
    })
    .into()
}

fn option_choice_pill<'a>(
    label: &'static str,
    selected: bool,
    msg: Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    button(
        text(label)
            .size(10.5)
            .font(FONT_UI_MEDIUM)
            .color(if selected {
                pal.text_primary
            } else {
                pal.text_secondary
            })
            .wrapping(text::Wrapping::None),
    )
    .padding([6, 11])
    .on_press(msg)
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(
                if selected {
                    pal.accent_soft
                } else if hovered {
                    pal.surface_hover
                } else {
                    pal.segment_track
                }
                .into(),
            ),
            border: Border {
                color: if selected {
                    pal.accent_gradient.solid()
                } else if hovered {
                    pal.border_strong
                } else {
                    pal.modal_border
                },
                width: 1.0,
                radius: 8.0.into(),
            },
            text_color: pal.text_primary,
            ..Default::default()
        }
    })
    .into()
}

fn slider_setting_row<'a>(
    label: &'static str,
    value_label: String,
    control: Element<'a, Message>,
    pal: AppPalette,
) -> Element<'a, Message> {
    column![
        row![
            text(label)
                .size(11.5)
                .font(FONT_UI_MEDIUM)
                .color(pal.text_primary),
            space::horizontal(),
            text(value_label)
                .size(10.5)
                .font(FONT_MONO)
                .color(pal.text_secondary),
        ]
        .align_y(Alignment::Center),
        control,
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

fn settings_card<'a>(v: SettingsModalView<'a>, pal: AppPalette) -> Element<'a, Message> {
    let query_lc = v.search_query.trim().to_ascii_lowercase();
    let show_rate = matches_settings_filter(
        &query_lc, "appearance animation animations fps frame rate disable off 30 60 120 144 240",
    );
    let show_renderer = matches_settings_filter(
        &query_lc, "appearance renderer backend graphics vulkan dx12 restart",
    );
    let show_appearance = show_rate || show_renderer || matches_settings_filter(
        &query_lc,
        "appearance audio theme dark gray amoled accent gradient palette coral flame solar lime neon iris warmth adaptive cover glow custom background wallpaper image gif webp dim scrim blur panel opacity ambient glow snow falling visualizer bars spectrum pcm output device speaker",
    );
    let show_theme_row = matches_settings_filter(
        &query_lc,
        "appearance theme surface dark gray amoled",
    );
    let show_accent_row = matches_settings_filter(
        &query_lc,
        "appearance accent color gradient palette media kit coral red soundcloud flame solar pulse acid lime neon bloom electric iris studio warmth adaptive cover glow",
    );
    let show_ambient_glow_row = matches_settings_filter(
        &query_lc,
        "appearance ambient glow tint canvas backdrop amoled intensity",
    );
    let show_custom_bg_row = matches_settings_filter(
        &query_lc,
        "appearance custom background wallpaper image png jpg jpeg webp gif animated dim scrim blur panel opacity glass auto match accent",
    );
    let show_snow_row = matches_settings_filter(
        &query_lc,
        "appearance effects snow falling overlay light heavy winter",
    );
    let show_visualizer_row = matches_settings_filter(
        &query_lc,
        "appearance audio effects visualizer pcm spectrum minimal bars player glow reactive",
    );
    let show_device_row = matches_settings_filter(
        &query_lc,
        "audio output device speaker headphone sound",
    );
    let show_storage = matches_settings_filter(
        &query_lc,
        "storage cache disk artwork waveform theme assets clear size space",
    );
    let show_network = matches_settings_filter(
        &query_lc,
        "network proxy socks5 socks4 http https protocol test connection route traffic",
    );
    let show_playback = matches_settings_filter(
        &query_lc,
        "playback eq equalizer 5-band biquad bass boost vocal electronic late night flat volume normalization limiter gain yt-dlp ytdlp fallback widevine drm alt youtube download update",
    );
    let show_eq_row = matches_settings_filter(
        &query_lc,
        "playback eq equalizer 5-band biquad bass boost vocal electronic late night flat 60hz 230hz 910hz 3.6khz 14khz",
    );
    let show_norm_row = matches_settings_filter(
        &query_lc,
        "playback volume normalization loudness limiter gain auto level",
    );
    let show_ytdlp_row = matches_settings_filter(
        &query_lc,
        "playback yt-dlp ytdlp fallback widevine drm alt youtube download update",
    );
    let show_integrations = matches_settings_filter(
        &query_lc,
        "integrations window discord rich presence rpc minimize tray close background global hotkeys shortcuts keyboard media keys",
    );
    let show_discord_row = matches_settings_filter(
        &query_lc,
        "integrations discord rich presence rpc status",
    );
    let show_tray_row = matches_settings_filter(
        &query_lc,
        "integrations window minimize tray close background",
    );
    let show_hotkeys_row = matches_settings_filter(
        &query_lc,
        "integrations global hotkeys shortcuts keyboard media keys ctrl alt",
    );
    let show_updates = matches_settings_filter(
        &query_lc,
        "software updates version check github release update now sha256 self update install",
    );
    let show_account = matches_settings_filter(
        &query_lc,
        "account sign in out reconnect token advanced datadome cookie 403",
    );
    let show_account_row = matches_settings_filter(
        &query_lc,
        "account sign in out reconnect token",
    );
    let show_datadome_row = matches_settings_filter(
        &query_lc,
        "account advanced datadome cookie 403",
    );

    let theme_segment = container(
        container(
            Stack::new()
                .push(sliding_tab_backdrop(
                    v.theme_seg_pos,
                    2,
                    2.0,
                    pal.segment_active,
                    Color::from_rgba(1.0, 1.0, 1.0, 0.08 * pal.text_primary.a),
                    6.0,
                ))
                .push(
                    row![
                        segment_item(
                            "Dark Gray",
                            92.0,
                            v.theme == ThemeMode::DarkGray,
                            Message::DraftThemeChanged(ThemeMode::DarkGray),
                            pal,
                        ),
                        segment_item(
                            "AMOLED",
                            92.0,
                            v.theme == ThemeMode::Amoled,
                            Message::DraftThemeChanged(ThemeMode::Amoled),
                            pal,
                        ),
                    ]
                    .spacing(2),
                ),
        )
        .width(Length::Fixed(92.0 * 2.0 + 2.0))
        .height(Length::Fixed(26.0)),
    )
    .padding(3)
    .style(move |_| theme::segment_track_style(pal));

    let theme_row = row![
        text("Surface")
            .size(11.5)
            .font(FONT_UI_MEDIUM)
            .color(pal.text_primary),
        space::horizontal(),
        theme_segment,
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let preset_pills: Vec<Element<'a, Message>> = AccentPreset::ALL
        .iter()
        .copied()
        .map(|preset| accent_preset_pill(preset, v.accent_preset == preset, pal))
        .collect();
    let accent_section = column![
        row![
            text("Accent palette")
                .size(11.5)
                .font(FONT_UI_MEDIUM)
                .color(pal.text_primary),
            space::horizontal(),
            text(v.accent_preset.label())
                .size(10.5)
                .font(FONT_MONO)
                .color(pal.accent_text),
        ]
        .align_y(Alignment::Center),
        iced::widget::Row::with_children(preset_pills)
            .spacing(6)
            .wrap(),
    ]
    .spacing(8);

    let mut device_options = vec!["System default".to_string()];
    device_options.extend(v.audio_devices.iter().cloned());
    let selected_device = v
        .audio_device
        .map(str::to_owned)
        .unwrap_or_else(|| "System default".to_string());

    let picker = Stack::new()
        .push(super::device_picker::view(
            device_options,
            selected_device,
            v.motion.device_menu,
            pal,
        ))
        .push(
            container(icons::chevron_down(13.5, pal.text_secondary))
                .width(Length::Fixed(272.0))
                .height(Length::Fixed(BTN_H))
                .align_x(iced::alignment::Horizontal::Right)
                .align_y(iced::alignment::Vertical::Center)
                .padding([0, 10]),
        );

    let device_row = row![
        text("Audio output")
            .size(11.5)
            .font(FONT_UI_MEDIUM)
            .color(pal.text_primary),
        space::horizontal(),
        picker,
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let active_scheme = v
        .proxy_url
        .trim()
        .split_once("://")
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();

    let protocol_segment = container(
        container(
            Stack::new()
                .push(sliding_tab_backdrop(
                    v.proxy_seg_pos,
                    4,
                    2.0,
                    pal.segment_active,
                    Color::from_rgba(1.0, 1.0, 1.0, 0.08 * pal.text_primary.a),
                    6.0,
                ))
                .push(
                    row![
                        scheme_segment("HTTP", "http", &active_scheme, 66.0, pal),
                        scheme_segment("HTTPS", "https", &active_scheme, 66.0, pal),
                        scheme_segment("SOCKS4", "socks4", &active_scheme, 66.0, pal),
                        scheme_segment("SOCKS5", "socks5", &active_scheme, 66.0, pal),
                    ]
                    .spacing(2),
                ),
        )
        .width(Length::Fixed(66.0 * 4.0 + 6.0))
        .height(Length::Fixed(24.0)),
    )
    .padding(3)
    .style(move |_| theme::segment_track_style(pal));

    let proxy_input_row = row![
        text_input("socks5://user:pass@127.0.0.1:10808", v.proxy_url)
            .id("proxy-url")
            .secure(!v.proxy_revealed)
            .font(FONT_MONO)
            .size(11.5)
            .padding([8, 10])
            .width(Length::Fill)
            .on_input(Message::DraftProxyUrlChanged)
            .style(theme::field_input_style(pal)),
        eye_toggle_btn(v.proxy_revealed, Message::ToggleProxyReveal, pal),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut content = column![].spacing(14).padding(Padding {
        top: 16.0,
        right: 24.0,
        bottom: 20.0,
        left: 24.0,
    });
    let mut section_count = 0usize;

    let push_section_sep = |col: iced::widget::Column<'a, Message>, count: &mut usize| {
        let next = if *count > 0 {
            col.push(space::vertical().height(Length::Fixed(4.0)))
                .push(modal_divider(pal))
                .push(space::vertical().height(Length::Fixed(4.0)))
        } else {
            col
        };
        *count += 1;
        next
    };

    if show_appearance {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("APPEARANCE & AUDIO", pal));
        if show_theme_row || query_lc.is_empty() {
            content = content.push(theme_row);
        }
        if show_accent_row || query_lc.is_empty() {
            content = content.push(accent_section);
        }
        if show_ambient_glow_row || query_lc.is_empty() {
            let glow_pct = (v.ambient_glow_intensity.clamp(0.0, 1.0) * 100.0).round() as u32;
            let glow_label = if glow_pct == 0 {
                if v.theme == ThemeMode::Amoled {
                    "Off (pure #000000)".to_string()
                } else {
                    "Off".to_string()
                }
            } else {
                format!("{glow_pct}%")
            };
            content = content.push(slider_setting_row(
                "Ambient background glow",
                glow_label,
                slider(
                    0.0..=1.0,
                    v.ambient_glow_intensity.clamp(0.0, 1.0),
                    Message::DraftAmbientGlowChanged,
                )
                .step(0.01_f32)
                .width(Length::Fill)
                .style(theme::volume_slider_style(pal))
                .into(),
                pal,
            ));
        }
        if show_custom_bg_row || query_lc.is_empty() {
            let bg_name = v
                .custom_bg_path
                .and_then(|p| std::path::Path::new(p).file_name())
                .and_then(|n| n.to_str())
                .map(|n| truncate_ellipsis(n, 28));
            let bg_subtitle = if v.bg_loading {
                "Decoding & preparing background…".to_string()
            } else if let Some(name) = bg_name {
                format!("Active: {name}")
            } else {
                "PNG, JPG, WebP, or animated GIF/WebP (no MP4)".to_string()
            };
            let mut bg_controls = column![
                row![
                    column![
                        text("Custom background")
                            .size(11.5)
                            .font(FONT_UI_MEDIUM)
                            .color(pal.text_primary),
                        text(bg_subtitle)
                            .size(10.0)
                            .color(if v.custom_bg_path.is_some() {
                                pal.accent_text
                            } else {
                                pal.text_muted
                            }),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    uniform_btn(
                        if v.bg_loading { "Loading…" } else { "Choose…" },
                        false,
                        !v.bg_loading && !v.saving,
                        Message::PickCustomBackground,
                        pal,
                    ),
                    uniform_btn(
                        "Remove",
                        false,
                        v.custom_bg_path.is_some() && !v.bg_loading && !v.saving,
                        Message::RemoveCustomBackground,
                        pal,
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10);

            if let Some(note) = v.bg_status_note {
                bg_controls = bg_controls.push(
                    text(note)
                        .size(10.0)
                        .color(STATUS_WARN.scale_alpha(pal.text_primary.a)),
                );
            }

            if v.custom_bg_path.is_some() {
                let dim_pct = (v.bg_dim.clamp(0.0, 0.90) * 100.0).round() as u32;
                bg_controls = bg_controls.push(slider_setting_row(
                    "Background dim / scrim",
                    format!("{dim_pct}%"),
                    slider(0.0..=0.90, v.bg_dim.clamp(0.0, 0.90), Message::DraftBgDimChanged)
                        .step(0.01_f32)
                        .width(Length::Fill)
                        .style(theme::volume_slider_style(pal))
                        .into(),
                    pal,
                ));

                bg_controls = bg_controls.push(slider_setting_row(
                    "Background blur",
                    format!("{} px", v.bg_blur.min(24)),
                    slider(0..=24_u8, v.bg_blur.min(24), Message::DraftBgBlurChanged)
                        .on_release(Message::CommitDraftBgBlur)
                        .step(1_u8)
                        .width(Length::Fill)
                        .style(theme::volume_slider_style(pal))
                        .into(),
                    pal,
                ));

                let op_pct = (v.panel_opacity.clamp(0.35, 1.0) * 100.0).round() as u32;
                bg_controls = bg_controls.push(slider_setting_row(
                    "Panel opacity",
                    format!("{op_pct}%"),
                    slider(
                        0.35..=1.0,
                        v.panel_opacity.clamp(0.35, 1.0),
                        Message::DraftPanelOpacityChanged,
                    )
                    .step(0.01_f32)
                    .width(Length::Fill)
                    .style(theme::volume_slider_style(pal))
                    .into(),
                    pal,
                ));

                bg_controls = bg_controls.push(switch_row(
                    v.motion,
                    0,
                    "Auto-match accent from background",
                    Some("Derives the 2-color gradient directly from your background image"),
                    v.bg_auto_accent,
                    Message::DraftBgAutoAccentChanged,
                    pal,
                ));
            }

            content = content.push(
                container(bg_controls)
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(pal.segment_track.into()),
                        border: Border {
                            color: pal.modal_border,
                            width: 1.0,
                            radius: 9.0.into(),
                        },
                        ..Default::default()
                    }),
            );
        }
        if show_rate || query_lc.is_empty() {
            let pills = AnimationFps::ALL.into_iter().map(|rate| {
                option_choice_pill(rate.label(), rate == v.fps, Message::DraftRate(rate), pal)
            });
            let hint = if v.fps == AnimationFps::Off && v.snow_mode != SnowMode::Off {
                "Transitions off · Snowfall paused"
            } else {
                "Frames per second · Off pauses transitions and snow"
            };
            content = content.push(
                column![
                    text("Animations")
                        .size(11.5)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_primary),
                    text(hint).size(10).color(pal.text_muted),
                    iced::widget::Row::with_children(pills).spacing(4),
                ]
                .spacing(6),
            );
        }
        if show_renderer || query_lc.is_empty() {
            let mut section = column![
                text("Renderer")
                    .size(11.5)
                    .font(FONT_UI_MEDIUM)
                    .color(pal.text_primary)
            ]
            .spacing(6);
            if cfg!(feature = "renderer-wgpu") {
                let pills = [RenderBackend::Vulkan, RenderBackend::Dx12]
                    .into_iter()
                    .map(|api| {
                        option_choice_pill(
                            api.label(),
                            api == v.backend,
                            Message::DraftBackend(api),
                            pal,
                        )
                    });
                use crate::BackendSource;
                let overridden = matches!(
                    v.backend_source,
                    BackendSource::Environment | BackendSource::OtherEnvironment
                );
                let status = match v.backend_source {
                    BackendSource::Saved => format!("Active: {}", v.active.label()),
                    BackendSource::Fallback => "Active: DX12 (Vulkan unavailable)".to_owned(),
                    BackendSource::Environment => {
                        format!("Active: {} (WGPU_BACKEND override)", v.active.label())
                    }
                    BackendSource::OtherEnvironment => "Active: WGPU_BACKEND override".to_owned(),
                };
                section = section
                    .push(text(status).size(10).color(pal.text_muted))
                    .push(iced::widget::Row::with_children(pills).spacing(6));
                if v.backend != v.active || v.backend_source == BackendSource::OtherEnvironment {
                    section = section.push(
                        row![
                            text(if overridden {
                                "Remove override before restart"
                            } else {
                                "Restart required to apply"
                            })
                            .size(10)
                            .color(pal.text_secondary),
                            space::horizontal(),
                            uniform_btn(
                                "Restart now",
                                false,
                                !v.saving && !v.update_installing && !overridden,
                                Message::SaveAndRestart,
                                pal
                            ),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }
            } else {
                section = section.push(text("Active: Tiny-skia").size(10).color(pal.text_muted));
            }
            content = content.push(section);
        }
        if show_snow_row || query_lc.is_empty() {
            let snow_pills: Vec<Element<'a, Message>> = SnowMode::ALL
                .iter()
                .copied()
                .map(|m| {
                    option_choice_pill(
                        m.label(),
                        v.snow_mode == m,
                        Message::DraftSnowModeChanged(m),
                        pal,
                    )
                })
                .collect();
            content = content.push(
                row![
                    text("Snow effect")
                        .size(11.5)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_primary),
                    space::horizontal(),
                    iced::widget::Row::with_children(snow_pills).spacing(6),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
        if show_visualizer_row || query_lc.is_empty() {
            let viz_pills: Vec<Element<'a, Message>> = VisualizerMode::ALL
                .iter()
                .copied()
                .map(|m| {
                    option_choice_pill(
                        m.label(),
                        v.visualizer_mode == m,
                        Message::DraftVisualizerModeChanged(m),
                        pal,
                    )
                })
                .collect();
            content = content.push(
                row![
                    text("Audio visualizer")
                        .size(11.5)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_primary),
                    space::horizontal(),
                    iced::widget::Row::with_children(viz_pills).spacing(6),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
        if show_device_row || query_lc.is_empty() {
            content = content.push(device_row);
        }
    }

    if show_storage {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("STORAGE & CACHE", pal));
        let (cache_summary, cache_detail, can_clear) = match v.cache_usage {
            Some(u) => {
                let mut parts = vec![
                    format!("Artwork {}", format_bytes(u.images_bytes)),
                    format!("Waveforms {}", format_bytes(u.waveforms_bytes)),
                ];
                if u.theme_assets_bytes > 0 {
                    parts.push(format!("Themes {}", format_bytes(u.theme_assets_bytes)));
                }
                (
                    format!("{} ({} files)", format_bytes(u.total_bytes()), u.file_count),
                    parts.join(" · "),
                    u.total_bytes() > 0 && !v.cache_clearing && !v.saving,
                )
            }
            None => (
                "Calculating…".to_string(),
                "Scanning artwork, waveforms, and theme assets".to_string(),
                false,
            ),
        };
        content = content.push(
            row![
                column![
                    text(cache_summary)
                        .size(11.5)
                        .font(FONT_MONO)
                        .color(pal.text_primary),
                    text(cache_detail)
                        .size(10.0)
                        .color(pal.text_muted),
                ]
                .spacing(3)
                .width(Length::Fill),
                uniform_btn(
                    if v.cache_clearing {
                        "Clearing…"
                    } else {
                        "Clear Cache"
                    },
                    false,
                    can_clear,
                    Message::ClearMediaCache,
                    pal,
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }

    if show_network {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("NETWORK & PROXY", pal));
        content = content.push(switch_row(
            v.motion,
            1,
            "Route traffic through proxy",
            Some("Applies to API calls, streams, and artwork"),
            v.proxy_enabled,
            Message::DraftProxyEnabledChanged,
            pal,
        ));
        content = content.push(
            row![
                text("Protocol")
                    .size(11.5)
                    .color(pal.text_secondary),
                space::horizontal(),
                protocol_segment,
                uniform_btn(
                    if v.proxy_testing {
                        "Testing..."
                    } else {
                        "Test Proxy"
                    },
                    false,
                    !v.proxy_testing && !v.saving,
                    Message::TestProxy,
                    pal,
                ),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        );
        content = content.push(proxy_input_row);

        if let Some(res) = v.proxy_test_result {
            let color = if res.success {
                STATUS_OK.scale_alpha(pal.text_primary.a)
            } else {
                STATUS_ERR.scale_alpha(pal.text_primary.a)
            };
            let header_line = if res.success {
                format!(
                    "Proxy connected · {} {}",
                    res.exit_ip.as_deref().unwrap_or("unknown"),
                    res.country.as_deref().unwrap_or("")
                )
            } else {
                format!(
                    "Proxy failed · {}",
                    res.error.as_deref().unwrap_or("check proxy URL")
                )
            };
            content = content.push(
                container(
                    column![
                        text(header_line)
                            .size(12)
                            .font(FONT_UI_SEMIBOLD)
                            .color(color),
                        text(format!(
                            "IP: {}  ·  API: {}",
                            res.step1_ip_status, res.step2_resolve_status
                        ))
                        .size(11)
                        .font(FONT_MONO)
                        .color(pal.text_secondary),
                        text(format!("Stream: {}", res.step3_media_status))
                            .size(11)
                            .font(FONT_MONO)
                            .color(pal.text_muted),
                    ]
                    .spacing(3),
                )
                .padding([10, 12])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(pal.segment_track.into()),
                    border: Border {
                        color: pal.modal_border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                }),
            );
        }
    }

    if show_playback {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("PLAYBACK & DSP", pal));

        if show_norm_row || show_eq_row || query_lc.is_empty() {
            let eq_summary = if v.eq_enabled {
                format!("EQ: On · {}", v.eq_preset.label())
            } else {
                "EQ: Bypassed".to_string()
            };
            let norm_summary = if v.volume_normalization {
                "Normalization: On"
            } else {
                "Normalization: Off"
            };
            let status_color = if v.eq_enabled || v.volume_normalization {
                pal.accent_text
            } else {
                pal.text_secondary
            };
            content = content.push(
                container(
                    row![
                        column![
                            text("Equalizer & volume normalization")
                                .size(11.5)
                                .font(FONT_UI_MEDIUM)
                                .color(pal.text_primary),
                            text(format!("{eq_summary}  ·  {norm_summary}"))
                                .size(10.5)
                                .font(FONT_MONO)
                                .color(status_color),
                            text("Adjust live in the player dock popover (shortcut: E)")
                                .size(10.0)
                                .color(pal.text_muted),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                        uniform_btn(
                            "Open EQ",
                            false,
                            !v.saving,
                            Message::OpenEqFromSettings,
                            pal,
                        ),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([10, 12])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(pal.segment_track.into()),
                    border: Border {
                        color: pal.modal_border,
                        width: 1.0,
                        radius: 9.0.into(),
                    },
                    ..Default::default()
                }),
            );
        }

        if show_ytdlp_row || query_lc.is_empty() {
            content = content.push(switch_row(
                v.motion,
                2,
                "Fallback via yt-dlp for Widevine DRM",
                Some("Plays matched audio via active proxy (never skips Region/Go+ checks)"),
                v.ytdlp_fallback_enabled,
                Message::DraftYtdlpFallbackChanged,
                pal,
            ));
            let (ytdlp_line, ytdlp_color) = if v.ytdlp_status.available {
                let ver = v.ytdlp_status.version.as_deref().unwrap_or("unknown");
                let src = v
                    .ytdlp_status
                    .source
                    .map(|s| s.label())
                    .unwrap_or("local");
                (format!("yt-dlp {ver} ({src})"), STATUS_OK.scale_alpha(pal.text_primary.a))
            } else {
                ("Not installed".to_string(), pal.text_muted)
            };
            let dl_label = if v.ytdlp_downloading {
                "Downloading…"
            } else if v.ytdlp_status.available {
                "Update"
            } else {
                "Download"
            };
            content = content.push(
                row![
                    text(ytdlp_line)
                        .size(10.5)
                        .font(FONT_MONO)
                        .color(ytdlp_color),
                    space::horizontal(),
                    uniform_btn(
                        dl_label,
                        false,
                        !v.ytdlp_downloading && !v.saving,
                        Message::DownloadYtdlp,
                        pal,
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            if let Some(error) = v.ytdlp_error {
                content = content.push(
                    text(error)
                        .size(12)
                        .color(STATUS_ERR.scale_alpha(pal.text_primary.a)),
                );
            }
            if v.ytdlp_bot_check_seen {
                content = content.push(
                    text("Last attempt blocked by YouTube bot check on active proxy IP")
                        .size(10.5)
                        .color(STATUS_WARN.scale_alpha(pal.text_primary.a)),
                );
            }
        }
    }

    if show_integrations {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("INTEGRATIONS & WINDOW", pal));
        if show_discord_row || query_lc.is_empty() {
            content = content.push(switch_row(
                v.motion,
                3,
                "Discord Rich Presence",
                Some("Show active track status in Discord"),
                v.discord_enabled,
                Message::DraftDiscordEnabledChanged,
                pal,
            ));
        }
        if show_tray_row || query_lc.is_empty() {
            content = content.push(switch_row(
                v.motion,
                4,
                "Minimize to tray on close",
                Some("Keep audio playing in the background"),
                v.minimize_to_tray,
                Message::DraftMinimizeToTrayChanged,
                pal,
            ));
        }
        if show_hotkeys_row || query_lc.is_empty() {
            content = content.push(switch_row(
                v.motion,
                5,
                "Global hotkeys (Windows)",
                Some("Ctrl+Alt+Space (Play/Pause), Left/Right (Prev/Next), L (Like)"),
                v.global_hotkeys_enabled,
                Message::DraftGlobalHotkeysChanged,
                pal,
            ));
            content = content.push(
                row![
                    text("Press ? anywhere to view all keyboard shortcuts")
                        .size(10.5)
                        .color(pal.text_muted),
                    space::horizontal(),
                    uniform_btn(
                        "Shortcuts (?)",
                        false,
                        !v.saving,
                        Message::OpenHotkeysModal,
                        pal,
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
    }

    if show_updates {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("SOFTWARE UPDATES", pal));
        let (upd_status, upd_color) = if v.update_installing {
            (
                v.update_status_msg
                    .unwrap_or("Downloading & verifying SHA-256…")
                    .to_string(),
                pal.accent_text,
            )
        } else if v.update_checking {
            (format!("v{CURRENT_VERSION} — Checking…"), pal.text_muted)
        } else if let Some(info) = v.available_update {
            (
                format!("v{CURRENT_VERSION} — Update available: v{}", info.version),
                STATUS_OK.scale_alpha(pal.text_primary.a),
            )
        } else if let Some(err) = v.update_error {
            (
                format!("v{CURRENT_VERSION} — {err}"),
                STATUS_ERR.scale_alpha(pal.text_primary.a),
            )
        } else {
            (format!("v{CURRENT_VERSION} — Up to date"), pal.text_secondary)
        };
        let mut upd_row = row![
            text(upd_status)
                .size(11.0)
                .font(FONT_MONO)
                .color(upd_color),
            space::horizontal(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(info) = v.available_update {
            if info.supports_one_click_update() {
                upd_row = upd_row.push(uniform_btn(
                    if v.update_installing {
                        "Updating…"
                    } else {
                        "Update Now"
                    },
                    true,
                    !v.update_installing && !v.saving,
                    Message::StartSelfUpdate,
                    pal,
                ));
            }
            upd_row = upd_row.push(uniform_btn(
                "Open",
                false,
                !v.update_installing,
                Message::OpenExternalUrl(info.html_url.clone()),
                pal,
            ));
        }
        upd_row = upd_row.push(uniform_btn(
            if v.update_checking { "Checking…" } else { "Check" },
            false,
            !v.update_checking && !v.update_installing,
            Message::CheckForUpdates,
            pal,
        ));
        content = content.push(upd_row);
        if let Some(err) = v.update_error
            && v.available_update.is_some()
        {
            content = content.push(
                text(err)
                    .size(10.5)
                    .color(STATUS_ERR.scale_alpha(pal.text_primary.a)),
            );
        }
    }

    if show_account {
        content = push_section_sep(content, &mut section_count);
        content = content.push(section_eyebrow("ACCOUNT", pal));

        if show_account_row || query_lc.is_empty() {
            let account_row = match v.user {
                Some(u) => row![
                    text(format!("Signed in as {}", u.username))
                        .size(13)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_primary),
                    space::horizontal(),
                    uniform_btn("Reconnect", false, !v.saving, Message::OpenSignIn, pal),
                    uniform_btn("Sign Out", false, !v.saving, Message::SignOut, pal),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                None => row![
                    text("Not signed in")
                        .size(13)
                        .color(pal.text_secondary),
                    space::horizontal(),
                    uniform_btn("Sign In", false, !v.saving, Message::OpenSignIn, pal),
                ]
                .align_y(Alignment::Center),
            };
            content = content.push(account_row);
        }

        if show_datadome_row || query_lc.is_empty() {
            let adv_toggle = button(
                row![
                    if v.advanced_open {
                        icons::chevron_down(13.0, pal.text_secondary)
                    } else {
                        icons::forward(13.0, pal.text_secondary)
                    },
                    text("Advanced (DataDome cookie)")
                        .size(11)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_secondary),
                    text(if v.datadome_is_set { "Saved" } else { "Not set" })
                        .size(10.5)
                        .font(FONT_MONO)
                        .color(if v.datadome_is_set {
                            STATUS_OK.scale_alpha(pal.text_primary.a)
                        } else {
                            pal.text_muted
                        }),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([5, 6])
            .on_press(Message::ToggleAdvancedSettings)
            .style(theme::ghost_button(pal, 6.0));
            content = content.push(adv_toggle);

            if v.advanced_open || (!query_lc.is_empty() && show_datadome_row) {
                content = content.push(
                    column![
                        text("Paste a fresh datadome cookie only if likes or comments return HTTP 403 DataDome.")
                            .size(11.5)
                            .color(pal.text_muted),
                        text_input("Leave empty to clear / keep unset", v.datadome_input)
                            .secure(true)
                            .font(FONT_MONO)
                            .size(11.5)
                            .padding([8, 10])
                            .on_input(Message::DraftDatadomeChanged)
                            .style(theme::field_input_style(pal)),
                    ]
                    .spacing(6),
                );
            }
        }
    }

    if section_count == 0 {
        content = content.push(
            container(
                text(format!("No settings match \"{}\".", v.search_query.trim()))
                    .size(12)
                    .color(pal.text_muted),
            )
            .width(Length::Fill)
            .padding([20, 0])
            .center_x(Length::Fill),
        );
    }

    if let Some(err) = v.error {
        content = content.push(
            text(err)
                .size(12)
                .color(STATUS_ERR.scale_alpha(pal.text_primary.a)),
        );
    }

    let mut search_bar_row = row![
        icons::search(13.5, pal.text_muted),
        text_input("Filter settings (theme, proxy, cache, yt-dlp...)", v.search_query)
            .size(11.5)
            .padding([5, 4])
            .width(Length::Fill)
            .on_input(Message::SettingsSearchChanged)
            .style(theme::search_input_style(pal)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !v.search_query.is_empty() {
        search_bar_row = search_bar_row.push(
            button(icons::close(11.5, pal.text_secondary))
                .padding(4)
                .on_press(Message::SettingsSearchChanged(String::new()))
                .style(theme::ghost_button(pal, 5.0)),
        );
    }

    let search_strip = container(
        container(search_bar_row)
            .padding([2, 10])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(pal.input_bg.into()),
                border: Border {
                    color: pal.modal_border,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }),
    )
    .padding(Padding {
        top: 10.0,
        right: 22.0,
        bottom: 10.0,
        left: 22.0,
    })
    .width(Length::Fill);

    let footer = container(
        row![
            space::horizontal(),
            uniform_btn("Cancel", false, !v.saving, Message::CloseModal, pal),
            uniform_btn(
                if v.saving { "Saving..." } else { "Save changes" },
                true,
                !v.saving,
                Message::SaveSettings,
                pal,
            ),
        ]
        .spacing(8),
    )
    .padding(Padding {
        top: 12.0,
        right: 22.0,
        bottom: 16.0,
        left: 22.0,
    })
    .width(Length::Fill);

    container(
        column![
            modal_header("Settings", !v.saving, pal),
            modal_divider(pal),
            search_strip,
            modal_divider(pal),
            container(
                scrollable(content)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(5.0).scroller_width(5.0),
                    ))
                    .height(Length::Shrink)
                    .style(theme::modal_scrollable(pal)),
            )
            .max_height(440.0),
            modal_divider(pal),
            footer,
        ]
        .width(Length::Fixed(v.max_width)),
    )
    .style(move |_| theme::modal_card(pal))
    .into()
}

fn segment_item<'a>(
    label: &'static str,
    width: f32,
    active: bool,
    msg: Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    button(
        container(text(label).size(11).font(FONT_UI_MEDIUM))
            .width(Length::Fixed(width))
            .height(Length::Fixed(26.0))
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(26.0)),
    )
    .width(Length::Fixed(width))
    .height(Length::Fixed(26.0))
    .padding(0)
    .on_press(msg)
    .style(theme::transparent_segment_button(pal, active))
    .into()
}

fn scheme_segment<'a>(
    label: &'static str,
    scheme: &'static str,
    active_scheme: &str,
    width: f32,
    pal: AppPalette,
) -> Element<'a, Message> {
    let selected = active_scheme == scheme
        || (scheme == "socks5" && active_scheme == "socks5h")
        || (scheme == "socks4" && active_scheme == "socks4a");
    button(
        container(text(label).size(10).font(FONT_UI_MEDIUM))
            .width(Length::Fixed(width))
            .height(Length::Fixed(24.0))
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(24.0)),
    )
    .width(Length::Fixed(width))
    .height(Length::Fixed(24.0))
    .padding(0)
    .on_press(Message::DraftProxySchemeSelected(scheme))
    .style(theme::transparent_segment_button(pal, selected))
    .into()
}

fn add_to_playlist_card<'a>(
    v: AddToPlaylistModalView<'a>,
    artwork: ArtworkView<'a>,
    pal: AppPalette,
) -> Element<'a, Message> {
    let mut body = column![
        row![
            text_input("Filter playlists...", v.filter)
                .size(12.5)
                .padding([8, 12])
                .width(Length::Fill)
                .on_input(Message::AddPlaylistFilterChanged)
                .style(theme::field_input_style(pal)),
            uniform_btn("New", false, !v.busy, Message::ToggleNewPlaylistCreator, pal),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(10)
    .padding(Padding {
        top: 14.0,
        right: 22.0,
        bottom: 18.0,
        left: 22.0,
    });

    if v.creating {
        body = body.push(
            container(
                column![
                    text_input("Playlist title", v.new_title)
                        .size(12.5)
                        .padding([8, 12])
                        .on_input(Message::NewPlaylistTitleChanged)
                        .on_submit(Message::SubmitNewPlaylist(v.track_id))
                        .style(theme::field_input_style(pal)),
                    row![
                        row![
                            animated_switch(
                                v.motion,
                                6,
                                Message::NewPlaylistPublicChanged(!v.new_public),
                                pal,
                            ),
                            text(if v.new_public { "Public" } else { "Private" })
                                .size(12)
                                .color(pal.text_primary),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        space::horizontal(),
                        uniform_btn(
                            if v.busy { "Creating..." } else { "Create & Add" },
                            true,
                            !v.busy,
                            Message::SubmitNewPlaylist(v.track_id),
                            pal,
                        ),
                    ]
                    .align_y(Alignment::Center),
                ]
                .spacing(10),
            )
            .padding(12)
            .width(Length::Fill)
            .style(move |_| theme::card_style(pal, false)),
        );
    }

    if let Some(err) = v.error {
        body = body.push(
            text(err)
                .size(12)
                .color(STATUS_ERR.scale_alpha(pal.text_primary.a)),
        );
    }

    let filter_lc = v.filter.trim().to_ascii_lowercase();
    let owned: Vec<&UiPlaylist> = v
        .playlists
        .iter()
        .filter(|p| {
            p.editable_id(v.user_id).is_some()
                && (filter_lc.is_empty() || p.title.to_ascii_lowercase().contains(&filter_lc))
        })
        .collect();

    let mut list = column![].spacing(3);
    if owned.is_empty() {
        list = list.push(
            text(if filter_lc.is_empty() {
                "No playlists yet. Click \"New\" above."
            } else {
                "No playlists match your filter."
            })
            .size(12.5)
            .color(pal.text_secondary),
        );
    } else {
        for pl in owned {
            if let Some(pid) = pl.numeric_id {
                let pending = v.pending.filter(|(id, _)| *id == pid);
                let already_in =
                    pending.map_or_else(|| pl.track_ids.contains(&v.track_id), |(_, remove)| !remove);
                let label = if pending.is_some() {
                    "Saving…".to_string()
                } else if v.failed.contains(&pid) {
                    "Unavailable".to_string()
                } else if !pl.track_ids_complete {
                    "Checking…".to_string()
                } else {
                    pl.track_count.to_string()
                };
                let status_badge: Element<'a, Message> = if already_in {
                    row![
                        icons::check(13.0, STATUS_OK.scale_alpha(pal.text_primary.a)),
                        text(label)
                            .size(11)
                            .font(FONT_MONO)
                            .color(STATUS_OK.scale_alpha(pal.text_primary.a)),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .into()
                } else {
                    text(label)
                        .size(11)
                        .font(FONT_MONO)
                        .color(pal.text_muted)
                        .into()
                };

                list = list.push(
                    button(
                        row![
                            artwork_box(artwork, pl.artwork_url.as_deref(), 34.0, 6.0, pal),
                            container(
                                text(truncate_ellipsis(&pl.title, 34))
                                    .size(13)
                                    .font(FONT_UI_MEDIUM)
                                    .color(pal.text_primary)
                                    .wrapping(text::Wrapping::None),
                            )
                            .width(Length::Fill)
                            .clip(true),
                            status_badge,
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .on_press_maybe((!v.busy && pl.track_ids_complete).then_some(
                        Message::TogglePlaylistTrack {
                            playlist_id: pid,
                            track_id: v.track_id,
                        },
                    ))
                    .style(theme::ghost_button(pal, 8.0)),
                );
            }
        }
    }

    body = body.push(
        scrollable(list)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(5.0).scroller_width(5.0),
            ))
            .height(Length::Fixed(240.0))
            .style(theme::modal_scrollable(pal)),
    );

    container(
        column![modal_header("Add to playlist", !v.busy, pal), modal_divider(pal), body]
            .width(Length::Fixed(430.0)),
    )
    .style(move |_| theme::modal_card(pal))
    .into()
}

fn edit_profile_card<'a>(
    v: EditProfileModalView<'a>,
    artwork: ArtworkView<'a>,
    pal: AppPalette,
) -> Element<'a, Message> {
    let avatar_preview: Element<'a, Message> = match v.avatar_preview {
        Some(handle) => Image::new(handle.clone())
            .opacity(pal.text_primary.a)
            .width(Length::Fixed(64.0))
            .height(Length::Fixed(64.0))
            .content_fit(ContentFit::Cover)
            .filter_method(FilterMethod::Linear)
            .border_radius(999.0)
            .into(),
        None => artwork_box(artwork, v.current_avatar_url, 64.0, 999.0, pal),
    };

    let banner_preview: Element<'a, Message> = match v.banner_preview {
        Some(handle) => Image::new(handle.clone())
            .opacity(pal.text_primary.a)
            .width(Length::Fixed(188.0))
            .height(Length::Fixed(64.0))
            .content_fit(ContentFit::Cover)
            .filter_method(FilterMethod::Linear)
            .border_radius(8.0)
            .into(),
        None => match v
            .current_banner_url
            .and_then(|u| artwork.image(u, pal.text_primary.a))
        {
            Some(handle) => handle
                .width(Length::Fixed(188.0))
                .height(Length::Fixed(64.0))
                .content_fit(ContentFit::Cover)
                .filter_method(FilterMethod::Linear)
                .border_radius(8.0)
                .into(),
            None => container(text("No banner").size(11.5).color(pal.text_muted))
                .width(Length::Fixed(188.0))
                .height(Length::Fixed(64.0))
                .center_x(Length::Fixed(188.0))
                .center_y(Length::Fixed(64.0))
                .style(move |_| container::Style {
                    background: Some(pal.segment_track.into()),
                    border: Border {
                        color: pal.modal_border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                })
                .into(),
        },
    };

    let media_pickers = row![
        column![
            avatar_preview,
            uniform_btn("Avatar", false, !v.saving, Message::PickProfileAvatar, pal),
        ]
        .spacing(8)
        .align_x(Alignment::Center),
        space::horizontal().width(Length::Fixed(16.0)),
        column![
            banner_preview,
            uniform_btn("Banner", false, !v.saving, Message::PickProfileBanner, pal),
        ]
        .spacing(8)
        .align_x(Alignment::Center),
    ]
    .align_y(Alignment::Center);

    let mut body = column![
        media_pickers,
        labeled_input(
            "Display Name",
            "Username",
            v.username,
            Message::DraftProfileUsernameChanged,
            pal,
        ),
        row![
            labeled_input("City", "City", v.city, Message::DraftProfileCityChanged, pal),
            labeled_input(
                "Country",
                "Country",
                v.country,
                Message::DraftProfileCountryChanged,
                pal,
            ),
        ]
        .spacing(10),
        labeled_input(
            "Bio",
            "Tell listeners about yourself",
            v.description,
            Message::DraftProfileBioChanged,
            pal,
        ),
    ]
    .spacing(12)
    .padding(Padding {
        top: 16.0,
        right: 22.0,
        bottom: 18.0,
        left: 22.0,
    });

    if let Some(err) = v.error {
        body = body.push(
            text(err)
                .size(12)
                .color(STATUS_ERR.scale_alpha(pal.text_primary.a)),
        );
    }

    let footer = container(
        row![
            space::horizontal(),
            uniform_btn("Cancel", false, !v.saving, Message::CloseModal, pal),
            uniform_btn(
                if v.saving { "Saving..." } else { "Save changes" },
                true,
                !v.saving,
                Message::SubmitEditProfile,
                pal,
            ),
        ]
        .spacing(8),
    )
    .padding(Padding {
        top: 12.0,
        right: 22.0,
        bottom: 16.0,
        left: 22.0,
    })
    .width(Length::Fill);

    container(
        column![
            modal_header("Edit Profile", !v.saving, pal),
            modal_divider(pal),
            body,
            modal_divider(pal),
            footer,
        ]
        .width(Length::Fixed(480.0)),
    )
    .style(move |_| theme::modal_card(pal))
    .into()
}

fn labeled_input<'a>(
    label: &'static str,
    placeholder: &'static str,
    value: &'a str,
    on_input: fn(String) -> Message,
    pal: AppPalette,
) -> Element<'a, Message> {
    column![
        text(label)
            .size(11.5)
            .font(FONT_UI_MEDIUM)
            .color(pal.text_secondary),
        text_input(placeholder, value)
            .size(12.5)
            .padding([8, 12])
            .width(Length::Fill)
            .on_input(on_input)
            .style(theme::field_input_style(pal)),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

/// Semantic icon category rendered inside floating toasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastIconKind {
    /// Amber lock for Widevine/region DRM notices.
    Lock,
    /// Red alert glyph for errors (`is_error == true`).
    Error,
    /// Green checkmark strictly for successful confirmations.
    Success,
}

/// Maps toast flags to its semantic icon (never returns [`ToastIconKind::Success`] for errors).
#[must_use]
pub const fn toast_icon_kind(is_drm: bool, is_error: bool) -> ToastIconKind {
    if is_drm {
        ToastIconKind::Lock
    } else if is_error {
        ToastIconKind::Error
    } else {
        ToastIconKind::Success
    }
}

/// Renders a compact non-blocking floating toast notification with slide-in fade support.
#[must_use]
pub fn view_toast<'a>(
    toast: &'a ToastNotice,
    enter_progress: f32,
    pal: AppPalette,
) -> Element<'a, Message> {
    let p = clamp01(enter_progress);
    let pal = pal.faded(p);
    let icon_kind = toast_icon_kind(toast.is_drm, toast.is_error);
    let accent = match icon_kind {
        ToastIconKind::Lock => STATUS_WARN,
        ToastIconKind::Error => STATUS_ERR,
        ToastIconKind::Success => STATUS_OK,
    };

    let mut content = row![
        match icon_kind {
            ToastIconKind::Lock => icons::lock(13.5, accent).opacity(p),
            ToastIconKind::Error => icons::alert(13.5, accent).opacity(p),
            ToastIconKind::Success => icons::check(13.5, accent).opacity(p),
        },
        text(&toast.message)
            .size(12.5)
            .font(FONT_UI_MEDIUM)
            .color(pal.text_primary),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if toast.open_settings_advanced {
        content = content.push(uniform_btn(
            "Settings",
            false,
            true,
            Message::OpenSettingsAdvanced,
            pal,
        ));
    } else if let Some(ref url) = toast.action_url {
        content = content.push(uniform_btn(
            "Open",
            false,
            true,
            Message::OpenExternalUrl(url.clone()),
            pal,
        ));
    }

    content = content.push(
        button(icons::close(12.0, pal.text_secondary))
            .padding(4)
            .on_press(Message::DismissToast)
            .style(theme::ghost_button(pal, 6.0)),
    );

    container(content)
        .padding([9, 13])
        .style(move |_| theme::toast_surface(pal))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_icon_kind_never_uses_check_for_errors() {
        assert_eq!(toast_icon_kind(false, true), ToastIconKind::Error);
        assert_eq!(toast_icon_kind(true, false), ToastIconKind::Lock);
        assert_eq!(toast_icon_kind(true, true), ToastIconKind::Lock);
        assert_eq!(toast_icon_kind(false, false), ToastIconKind::Success);
    }
}
