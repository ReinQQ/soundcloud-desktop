//! Seamless 44px minimalist titlebar with drag region, borderless nav arrows,
//! sleek 30px search bar, subtle status dots with clean `Unbounded` tooltips,
//! account control, and aligned 3-button Windows 11-style caption group.

use crate::app::Message;
use crate::artwork::ArtworkStore;
use crate::icons;
use crate::models::UserProfile;
use crate::theme::{
    self, AppPalette, FONT_UI, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD, STATUS_ERR, STATUS_OK, STATUS_WARN,
};
use iced::widget::{button, container, mouse_area, row, space, text, text_input, tooltip, Id};
use iced::{Alignment, Border, Color, ContentFit, Element, Length};
use sc_core::{redact_proxy_url, UpdateInfo};

/// Shared widget ID for focusing the titlebar search input on `Ctrl+K`.
pub fn search_input_id() -> Id {
    Id::new("sc-titlebar-search")
}

/// Renders the 44px seamless minimalist titlebar with a subtle bottom hairline.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    search_query: &'a str,
    can_go_back: bool,
    can_go_forward: bool,
    proxy_enabled: bool,
    proxy_url: &'a str,
    discord_enabled: bool,
    discord_status: &'a str,
    available_update: Option<&'a UpdateInfo>,
    user: Option<&'a UserProfile>,
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let brand = mouse_area(
        row![
            icons::brand_logo(20.0, pal.accent_gradient),
            text("SoundCloud")
                .size(12)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .on_press(Message::DragWindow)
    .on_double_click(Message::ToggleMaximize);

    let nav_btn = |is_back: bool, enabled: bool| {
        let color = if enabled {
            pal.text_primary
        } else {
            pal.text_muted
        };
        let icon = if is_back {
            icons::back(14.0, color)
        } else {
            icons::forward(14.0, color)
        };
        let mut b = button(
            container(icon)
                .width(Length::Fixed(26.0))
                .height(Length::Fixed(26.0))
                .center_x(Length::Fixed(26.0))
                .center_y(Length::Fixed(26.0)),
        )
        .padding(0)
        .style(theme::ghost_button(pal, 6.0));
        if enabled {
            b = b.on_press(if is_back {
                Message::NavigateBack
            } else {
                Message::NavigateForward
            });
        }
        b
    };

    let nav_arrows = row![
        nav_btn(true, can_go_back),
        nav_btn(false, can_go_forward),
    ]
    .spacing(2)
    .align_y(Alignment::Center);

    let search_bar = container(
        row![
            icons::search(13.5, pal.text_muted),
            text_input("Search tracks, artists...", search_query)
                .id(search_input_id())
                .size(11.5)
                .padding([5, 4])
                .width(Length::Fill)
                .on_input(Message::SearchQueryChanged)
                .on_submit(Message::SearchSubmit)
                .style(theme::search_input_style(pal)),
            text("Ctrl K")
                .size(10)
                .font(crate::theme::FONT_MONO)
                .color(pal.text_muted),
        ]
        .spacing(8)
        .padding([0, 12])
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(316.0))
    .height(Length::Fixed(30.0))
    .center_y(Length::Fixed(30.0))
    .style(move |_| container::Style {
        background: Some(pal.surface.into()),
        border: Border {
            color: pal.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    });

    let update_pill: Element<'a, Message> = match available_update {
        Some(upd) => tooltip(
            button(
                row![
                    status_dot(STATUS_OK),
                    text(format!("Update v{}", upd.version))
                        .size(11)
                        .font(FONT_UI_MEDIUM)
                        .color(STATUS_OK),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .on_press(Message::StartSelfUpdate)
            .style(theme::ghost_button(pal, 6.0)),
            compact_tooltip(
                format!("Install {} (SHA-256 verified)", upd.tag_name),
                pal,
            ),
            tooltip::Position::Bottom,
        )
        .into(),
        None => space::horizontal().width(Length::Fixed(0.0)).into(),
    };

    let proxy_dot_color = if proxy_enabled { STATUS_OK } else { pal.text_muted };
    let safe_proxy = if proxy_enabled {
        let redacted = redact_proxy_url(proxy_url);
        let host_label = redacted
            .split('@')
            .next_back()
            .unwrap_or(&redacted)
            .trim_end_matches('/');
        format!("Proxy · {host_label}")
    } else {
        "Direct connection".to_string()
    };
    let proxy_dot = tooltip(
        container(status_dot(proxy_dot_color))
            .width(Length::Fixed(22.0))
            .height(Length::Fixed(22.0))
            .center_x(Length::Fixed(22.0))
            .center_y(Length::Fixed(22.0)),
        compact_tooltip(safe_proxy, pal),
        tooltip::Position::Bottom,
    );

    let (discord_dot_color, discord_tip) = match (discord_enabled, discord_status) {
        (false, _) => (pal.text_muted, "Discord off"),
        (true, "connected") => (STATUS_OK, "Discord connected"),
        (true, "permission_denied") => (STATUS_ERR, "Discord blocked"),
        _ => (STATUS_WARN, "Discord waiting"),
    };
    let discord_dot = tooltip(
        container(status_dot(discord_dot_color))
            .width(Length::Fixed(22.0))
            .height(Length::Fixed(22.0))
            .center_x(Length::Fixed(22.0))
            .center_y(Length::Fixed(22.0)),
        compact_tooltip(discord_tip.to_string(), pal),
        tooltip::Position::Bottom,
    );

    let mini_btn = tooltip(
        button(
            container(
                text("⧉")
                    .size(13.0)
                    .color(pal.text_secondary),
            )
            .width(Length::Fixed(30.0))
            .height(Length::Fixed(30.0))
            .center_x(Length::Fixed(30.0))
            .center_y(Length::Fixed(30.0)),
        )
        .padding(0)
        .on_press(Message::ToggleMiniPlayer)
        .style(theme::ghost_button(pal, 7.0)),
        compact_tooltip("Mini-Player (Ctrl+M)".to_string(), pal),
        tooltip::Position::Bottom,
    );

    let settings_btn = tooltip(
        button(
            container(icons::settings(15.5, pal.text_secondary))
                .width(Length::Fixed(30.0))
                .height(Length::Fixed(30.0))
                .center_x(Length::Fixed(30.0))
                .center_y(Length::Fixed(30.0)),
        )
        .padding(0)
        .on_press(Message::OpenSettings)
        .style(theme::ghost_button(pal, 7.0)),
        compact_tooltip("Settings".to_string(), pal),
        tooltip::Position::Bottom,
    );

    let account_btn: Element<'a, Message> = match user {
        Some(profile) => {
            let avatar: Element<'a, Message> = match profile
                .avatar_url
                .as_deref()
                .and_then(|u| artwork.peek(u))
            {
                Some(handle) => iced::widget::image::Image::new(handle)
                    .width(Length::Fixed(26.0))
                    .height(Length::Fixed(26.0))
                    .content_fit(ContentFit::Cover)
                    .filter_method(iced::widget::image::FilterMethod::Linear)
                    .border_radius(999.0)
                    .into(),
                None => container(icons::user(13.5, pal.text_primary))
                    .width(Length::Fixed(26.0))
                    .height(Length::Fixed(26.0))
                    .center_x(Length::Fixed(26.0))
                    .center_y(Length::Fixed(26.0))
                    .style(move |_| container::Style {
                        background: Some(pal.surface.into()),
                        border: Border {
                            radius: 999.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .into(),
            };
            tooltip(
                button(avatar)
                    .padding(2)
                    .on_press(Message::ToggleAccountMenu)
                    .style(theme::ghost_button(pal, 999.0)),
                compact_tooltip(profile.username.clone(), pal),
                tooltip::Position::Bottom,
            )
            .into()
        }
        None => button(
            container(text("Sign in").size(11.5).font(FONT_UI_MEDIUM))
                .height(Length::Fixed(30.0))
                .center_y(Length::Fixed(30.0)),
        )
        .height(Length::Fixed(30.0))
        .padding([0, 13])
        .on_press(Message::OpenSignIn)
        .style(theme::secondary_button(pal, 8.0))
        .into(),
    };

    let win_controls = row![
        button(
            container(icons::minimize(14.0, pal.text_secondary))
                .width(Length::Fixed(38.0))
                .height(Length::Fixed(32.0))
                .center_x(Length::Fixed(38.0))
                .center_y(Length::Fixed(32.0)),
        )
        .padding(0)
        .on_press(Message::MinimizeWindow)
        .style(theme::ghost_button(pal, 5.0)),
        button(
            container(icons::maximize(13.0, pal.text_secondary))
                .width(Length::Fixed(38.0))
                .height(Length::Fixed(32.0))
                .center_x(Length::Fixed(38.0))
                .center_y(Length::Fixed(32.0)),
        )
        .padding(0)
        .on_press(Message::ToggleMaximize)
        .style(theme::ghost_button(pal, 5.0)),
        button(
            container(icons::close(14.0, pal.text_secondary))
                .width(Length::Fixed(38.0))
                .height(Length::Fixed(32.0))
                .center_x(Length::Fixed(38.0))
                .center_y(Length::Fixed(32.0)),
        )
        .padding(0)
        .on_press(Message::CloseWindow)
        .style(theme::window_close_button(pal)),
    ]
    .spacing(2)
    .align_y(Alignment::Center);

    let drag_left = mouse_area(
        space::horizontal()
            .width(Length::Fill)
            .height(Length::Fixed(44.0)),
    )
    .on_press(Message::DragWindow)
    .on_double_click(Message::ToggleMaximize);
    let drag_right = mouse_area(
        space::horizontal()
            .width(Length::Fill)
            .height(Length::Fixed(44.0)),
    )
    .on_press(Message::DragWindow)
    .on_double_click(Message::ToggleMaximize);

    let strip = container(
        row![
            brand,
            space::horizontal().width(Length::Fixed(10.0)),
            nav_arrows,
            drag_left,
            search_bar,
            drag_right,
            update_pill,
            proxy_dot,
            discord_dot,
            mini_btn,
            settings_btn,
            account_btn,
            space::horizontal().width(Length::Fixed(6.0)),
            win_controls,
        ]
        .spacing(4)
        .padding(iced::Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 16.0,
        })
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(44.0))
    .center_y(Length::Fixed(44.0))
    .style(move |_| theme::floating_panel(pal));

    iced::widget::column![
        strip,
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(move |_| theme::hairline_style(pal)),
    ]
    .into()
}

fn compact_tooltip<'a>(label: String, pal: AppPalette) -> Element<'a, Message> {
    container(
        text(label)
            .size(10.5)
            .font(FONT_UI)
            .color(pal.text_primary),
    )
    .padding([5, 9])
    .style(move |_| theme::tooltip_surface(pal))
    .into()
}

fn status_dot<'a>(color: Color) -> Element<'a, Message> {
    container(space::horizontal().width(Length::Fixed(6.0)))
        .width(Length::Fixed(6.0))
        .height(Length::Fixed(6.0))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: 999.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
