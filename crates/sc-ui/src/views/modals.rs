//! Modernized modal overlays (Settings, Sign-In, Add-to-Playlist, Edit Profile),
//! Account popover menu, and non-blocking toast notifications.

use crate::app::{ActiveModal, Message, ToastNotice};
use crate::artwork::ArtworkStore;
use crate::canvas_widgets::sliding_tab_backdrop;
use crate::icons;
use crate::models::{truncate_ellipsis, UiPlaylist, UserProfile};
use crate::motion::clamp01;
use crate::theme::{
    self, AppPalette, FONT_MONO, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD, STATUS_ERR,
    STATUS_OK, STATUS_WARN,
};
use crate::views::common::artwork_box;
use iced::widget::image::{FilterMethod, Handle as ImageHandle, Image};
use iced::widget::{
    button, center, column, container, mouse_area, opaque, pick_list, row, scrollable, space,
    text, text_input, toggler, Stack,
};
use iced::{Alignment, Border, Color, ContentFit, Element, Length, Padding};
use sc_core::{ProxyTestDetails, ThemeMode, UpdateInfo, YtdlpStatus, CURRENT_VERSION};

const BTN_H: f32 = 34.0;

/// View-only snapshot passed to [`view_modal`] for Settings modal fields.
pub struct SettingsModalView<'a> {
    /// Draft theme mode.
    pub theme: ThemeMode,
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
    /// Newly available GitHub Release, if found.
    pub available_update: Option<&'a UpdateInfo>,
    /// Specific redacted error from the last update check, if it failed.
    pub update_error: Option<&'a str>,
    /// Inline validation or save error.
    pub error: Option<&'a str>,
}

/// View-only snapshot passed to [`view_modal`] for `AddToPlaylist`.
pub struct AddToPlaylistModalView<'a> {
    /// Target track ID.
    pub track_id: u64,
    /// User's playlists.
    pub playlists: &'a [UiPlaylist],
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

fn modal_backdrop<'a>(
    content: Element<'a, Message>,
    pal: AppPalette,
    enter_progress: f32,
    allow_backdrop_close: bool,
) -> Element<'a, Message> {
    let p = clamp01(enter_progress);
    let scrim_alpha = pal.scrim_alpha * p;
    let settle_top = 20.0 * (1.0 - p);
    let settled = container(opaque(content)).padding(Padding {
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
    if allow_backdrop_close {
        mouse_area(backdrop).on_press(Message::CloseModal).into()
    } else {
        backdrop.into()
    }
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

fn switch_row<'a>(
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

    let sw = toggler(is_on)
        .size(20.0)
        .spacing(0)
        .on_toggle(on_toggle)
        .style(theme::switch_style(pal));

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
        b = b.style(theme::coral_button(8.0));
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

/// Renders the compact top-right account popover menu when clicking the own avatar pill.
#[must_use]
pub fn view_account_menu<'a>(user: &'a UserProfile, pal: AppPalette) -> Element<'a, Message> {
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

    mouse_area(
        container(opaque(menu))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Top)
            .padding(Padding {
                top: 48.0,
                right: 132.0,
                bottom: 0.0,
                left: 0.0,
            }),
    )
    .on_press(Message::CloseAccountMenu)
    .into()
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
    artwork: &'a ArtworkStore,
    enter_progress: f32,
    pal: AppPalette,
) -> Element<'a, Message> {
    let allow_close = match modal {
        ActiveModal::Settings => !settings.saving,
        ActiveModal::SignIn => !sign_in.busy,
        ActiveModal::EditProfile => !edit_profile.saving,
        ActiveModal::AddToPlaylist(_) => !add_playlist.busy,
    };

    let card = match modal {
        ActiveModal::SignIn => sign_in_card(sign_in, pal),
        ActiveModal::Settings => settings_card(settings, pal),
        ActiveModal::AddToPlaylist(_) => add_to_playlist_card(add_playlist, artwork, pal),
        ActiveModal::EditProfile => edit_profile_card(edit_profile, artwork, pal),
    };
    modal_backdrop(card, pal, enter_progress, allow_close)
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
        body = body.push(text(err).size(12).color(STATUS_ERR));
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
        container(text(num).size(10.5).font(FONT_MONO).color(pal.accent))
            .width(Length::Fixed(20.0))
            .height(Length::Fixed(20.0))
            .center_x(Length::Fixed(20.0))
            .center_y(Length::Fixed(20.0))
            .style(move |_| theme::pill_surface(
                pal,
                Color::from_rgba(250.0 / 255.0, 36.0 / 255.0, 60.0 / 255.0, 0.28),
                pal.accent_soft,
            )),
        text(body).size(12.5).color(pal.text_secondary),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn settings_card<'a>(v: SettingsModalView<'a>, pal: AppPalette) -> Element<'a, Message> {
    let theme_segment = container(
        container(
            Stack::new()
                .push(sliding_tab_backdrop(
                    v.theme_seg_pos,
                    2,
                    2.0,
                    pal.segment_active,
                    Color::from_rgba(1.0, 1.0, 1.0, 0.08),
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
        text("Theme")
            .size(11.5)
            .font(FONT_UI_MEDIUM)
            .color(pal.text_primary),
        space::horizontal(),
        theme_segment,
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let mut device_options = vec!["System default".to_string()];
    device_options.extend(v.audio_devices.iter().cloned());
    let selected_device = v
        .audio_device
        .map(str::to_owned)
        .unwrap_or_else(|| "System default".to_string());

    let picker = Stack::new()
        .push(
            pick_list(device_options, Some(selected_device), |choice| {
                if choice == "System default" {
                    Message::DraftAudioDeviceChanged(None)
                } else {
                    Message::DraftAudioDeviceChanged(Some(choice))
                }
            })
            .width(Length::Fixed(272.0))
            .padding(Padding {
                top: 7.0,
                right: 30.0,
                bottom: 7.0,
                left: 12.0,
            })
            .text_size(11.5)
            .handle(pick_list::Handle::None)
            .style(theme::pick_list_style(pal))
            .menu_style(theme::pick_menu_style(pal)),
        )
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
                    Color::from_rgba(1.0, 1.0, 1.0, 0.08),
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
            .secure(!v.proxy_revealed)
            .font(FONT_MONO)
            .size(11.5)
            .padding([8, 10])
            .width(Length::Fill)
            .on_input(Message::DraftProxyUrlChanged)
            .style(theme::field_input_style(pal)),
        eye_toggle_btn(v.proxy_revealed, Message::ToggleProxyReveal, pal),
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
    .spacing(8)
    .align_y(Alignment::Center);

    let mut content = column![
        section_eyebrow("APPEARANCE & AUDIO", pal),
        theme_row,
        device_row,
        space::vertical().height(Length::Fixed(4.0)),
        modal_divider(pal),
        space::vertical().height(Length::Fixed(4.0)),
        section_eyebrow("NETWORK & PROXY", pal),
        switch_row(
            "Route traffic through proxy",
            Some("Applies to API calls, streams, and artwork"),
            v.proxy_enabled,
            Message::DraftProxyEnabledChanged,
            pal,
        ),
        row![
            text("Protocol")
                .size(11.5)
                .color(pal.text_secondary),
            space::horizontal(),
            protocol_segment,
        ]
        .spacing(16)
        .align_y(Alignment::Center),
        proxy_input_row,
    ]
    .spacing(14)
    .padding(Padding {
        top: 18.0,
        right: 24.0,
        bottom: 20.0,
        left: 24.0,
    });

    if let Some(res) = v.proxy_test_result {
        let color = if res.success { STATUS_OK } else { STATUS_ERR };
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
                    text(format!("IP: {}  ·  API: {}", res.step1_ip_status, res.step2_resolve_status))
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

    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(modal_divider(pal));
    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(section_eyebrow("PLAYBACK", pal));
    content = content.push(switch_row(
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
        (format!("yt-dlp {ver} ({src})"), STATUS_OK)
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
    if v.ytdlp_bot_check_seen {
        content = content.push(
            text("Last attempt blocked by YouTube bot check on active proxy IP")
                .size(10.5)
                .color(STATUS_WARN),
        );
    }

    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(modal_divider(pal));
    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(section_eyebrow("INTEGRATIONS & WINDOW", pal));
    content = content.push(switch_row(
        "Discord Rich Presence",
        Some("Show active track status in Discord"),
        v.discord_enabled,
        Message::DraftDiscordEnabledChanged,
        pal,
    ));
    content = content.push(switch_row(
        "Minimize to tray on close",
        Some("Keep audio playing in the background"),
        v.minimize_to_tray,
        Message::DraftMinimizeToTrayChanged,
        pal,
    ));

    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(modal_divider(pal));
    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(section_eyebrow("SOFTWARE UPDATES", pal));
    let (upd_status, upd_color) = if v.update_checking {
        (format!("v{CURRENT_VERSION} — Checking…"), pal.text_muted)
    } else if let Some(info) = v.available_update {
        (
            format!("v{CURRENT_VERSION} — Update available: v{}", info.version),
            STATUS_OK,
        )
    } else if let Some(err) = v.update_error {
        (format!("v{CURRENT_VERSION} — {err}"), STATUS_ERR)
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
        upd_row = upd_row.push(uniform_btn(
            "Open",
            false,
            true,
            Message::OpenExternalUrl(info.html_url.clone()),
            pal,
        ));
    }
    upd_row = upd_row.push(uniform_btn(
        if v.update_checking { "Checking…" } else { "Check" },
        false,
        !v.update_checking,
        Message::CheckForUpdates,
        pal,
    ));
    content = content.push(upd_row);

    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(modal_divider(pal));
    content = content.push(space::vertical().height(Length::Fixed(4.0)));
    content = content.push(section_eyebrow("ACCOUNT", pal));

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
                    STATUS_OK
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

    if v.advanced_open {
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

    if let Some(err) = v.error {
        content = content.push(text(err).size(12).color(STATUS_ERR));
    }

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
            container(
                scrollable(content)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(5.0).scroller_width(5.0),
                    ))
                    .height(Length::Shrink)
                    .style(theme::modal_scrollable(pal)),
            )
            .max_height(470.0),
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
    artwork: &'a ArtworkStore,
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
                        toggler(v.new_public)
                            .label(if v.new_public { "Public" } else { "Private" })
                            .size(18.0)
                            .text_size(12)
                            .spacing(8)
                            .on_toggle(Message::NewPlaylistPublicChanged)
                            .style(theme::switch_style(pal)),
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
        body = body.push(text(err).size(12).color(STATUS_ERR));
    }

    let filter_lc = v.filter.trim().to_ascii_lowercase();
    let owned: Vec<&UiPlaylist> = v
        .playlists
        .iter()
        .filter(|p| {
            p.numeric_id.is_some()
                && (filter_lc.is_empty() || p.title.to_ascii_lowercase().contains(&filter_lc))
        })
        .collect();

    let mut list = column![].spacing(3);
    if owned.is_empty() {
        list = list.push(
            text(if v.playlists.is_empty() {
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
                let already_in = pl.track_ids.contains(&v.track_id);
                let status_badge: Element<'a, Message> = if already_in {
                    row![
                        icons::check(13.0, STATUS_OK),
                        text(format!("{}", pl.track_count))
                            .size(11)
                            .font(FONT_MONO)
                            .color(STATUS_OK),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .into()
                } else {
                    text(format!("{}", pl.track_count))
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
                    .on_press(Message::ConfirmAddToPlaylist {
                        playlist_id: pid,
                        track_id: v.track_id,
                    })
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
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let avatar_preview: Element<'a, Message> = match v.avatar_preview {
        Some(handle) => Image::new(handle.clone())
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
            .width(Length::Fixed(188.0))
            .height(Length::Fixed(64.0))
            .content_fit(ContentFit::Cover)
            .filter_method(FilterMethod::Linear)
            .border_radius(8.0)
            .into(),
        None => match v.current_banner_url.and_then(|u| artwork.peek(u)) {
            Some(handle) => Image::new(handle)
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
        body = body.push(text(err).size(12).color(STATUS_ERR));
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
            .color(Color::from_rgba(
                pal.text_primary.r,
                pal.text_primary.g,
                pal.text_primary.b,
                p,
            )),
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
        button(icons::close(12.0, pal.text_secondary).opacity(p))
            .padding(4)
            .on_press(Message::DismissToast)
            .style(theme::ghost_button(pal, 6.0)),
    );

    container(content)
        .padding([9, 13])
        .style(move |_| {
            let mut s = theme::toast_surface(pal);
            s.background = Some(
                Color::from_rgba(pal.toast_bg.r, pal.toast_bg.g, pal.toast_bg.b, p).into(),
            );
            s.border.color.a *= p;
            s.shadow.color.a *= p;
            s
        })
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
