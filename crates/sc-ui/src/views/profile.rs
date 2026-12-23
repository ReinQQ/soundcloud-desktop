//! User/Artist profile view with banner, circular avatar, verified badge, stats,
//! Follow/Edit Profile actions, and `Tracks / Playlists / Likes` tabs.

use crate::app::{Message, ProfileTab};
use crate::artwork::ArtworkView;
use crate::canvas_widgets::ambient_glow_layer;
use crate::icons;
use crate::models::{format_count, UiUserProfileDetail};
use crate::motion::MotionState;
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use crate::views::common::{
    artwork_box, playlist_card, responsive_card_grid, sliding_tab_bar, stage_scrollable, track_row,
    GRID_GAP, PLAYLIST_CARD_WIDTH,
};
use iced::widget::image::{FilterMethod, Handle as ImageHandle};
use iced::widget::{button, column, container, row, space, stack, text};
use iced::{Alignment, Border, Color, ContentFit, Element, Length};
use sc_core::StreamUnavailableReason;
use std::collections::{HashMap, HashSet};

/// Renders a user or artist profile screen.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    profile: Option<&'a UiUserProfileDetail>,
    tab: ProfileTab,
    is_self: bool,
    loading: bool,
    error: Option<&'a str>,
    follow_busy: bool,
    artwork: ArtworkView<'a>,
    glow: (&ImageHandle, Option<&ImageHandle>),
    liked_ids: &HashSet<u64>,
    unavailable: &HashMap<u64, StreamUnavailableReason>,
    active_track_id: Option<u64>,
    is_playing: bool,
    active_is_alt: bool,
    content_width: f32,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let back_btn = button(
        row![
            icons::back(15.0, pal.text_secondary),
            text("Back").size(12.5).font(FONT_UI_MEDIUM),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding([6, 10])
    .on_press(Message::NavigateBack)
    .style(theme::ghost_button(pal, 8.0));

    let mut body = column![back_btn]
        .spacing(16)
        .padding(iced::Padding {
            top: 20.0,
            right: 24.0,
            bottom: 40.0,
            left: 24.0,
        })
        .width(Length::Fill);

    if loading && profile.is_none() {
        body = body.push(text("Loading profile...").size(13).color(pal.text_secondary));
    } else if let Some(err) = error
        && profile.is_none()
    {
        body = body.push(
            column![
                text("Could not load profile")
                    .size(16)
                    .font(FONT_UI_SEMIBOLD)
                    .color(pal.text_primary),
                text(err).size(12.5).color(pal.text_secondary),
            ]
            .spacing(6),
        );
    } else if let Some(p) = profile {
        let banner_bg: Element<'a, Message> = match p
            .banner_url
            .as_deref()
            .and_then(|u| artwork.image(u, pal.text_primary.a))
        {
            Some(handle) => handle
                .width(Length::Fill)
                .height(Length::Fixed(164.0))
                .content_fit(ContentFit::Cover)
                .filter_method(FilterMethod::Linear)
                .border_radius(14.0)
                .into(),
            None => container(space::horizontal().width(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fixed(164.0))
                .style(move |_| container::Style {
                    background: Some(pal.accent_soft.into()),
                    border: Border {
                        color: pal.border,
                        width: 1.0,
                        radius: 14.0.into(),
                    },
                    ..Default::default()
                })
                .into(),
        };

        let scrim = container(space::horizontal().width(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed(164.0))
            .style(|_| container::Style {
                background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.34).into()),
                border: Border {
                    radius: 14.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });

        let mut name_row = row![
            text(&p.username)
                .size(22)
                .font(FONT_UI_BOLD)
                .color(pal.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if p.verified {
            name_row = name_row.push(
                container(icons::check(11.0, pal.on_accent))
                    .width(Length::Fixed(20.0))
                    .height(Length::Fixed(20.0))
                    .center_x(Length::Fixed(20.0))
                    .center_y(Length::Fixed(20.0))
                    .style(move |_| container::Style {
                        background: Some(pal.accent_gradient.linear_diagonal().into()),
                        border: Border {
                            radius: 999.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            );
        }

        let location = [p.city.trim(), p.country.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");

        let stats = format!(
            "{} followers  ·  {} following  ·  {} tracks",
            format_count(p.followers_count),
            format_count(p.followings_count),
            format_count(p.track_count.max(p.tracks.len() as u64)),
        );

        let action_btn: Element<'a, Message> = if is_self {
            button(
                row![
                    icons::edit(14.0, pal.text_primary),
                    text("Edit Profile").size(12.5).font(FONT_UI_MEDIUM),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 16])
            .on_press(Message::OpenEditProfile)
            .style(theme::ghost_button(pal, 999.0))
            .into()
        } else {
            let label = if p.is_following { "Following" } else { "Follow" };
            let is_following = p.is_following;
            let mut btn = button(text(label).size(12.5).font(FONT_UI_MEDIUM))
                .padding([8, 20])
                .style(move |t, s| {
                    if is_following {
                        theme::ghost_button(pal, 999.0)(t, s)
                    } else {
                        theme::accent_button(pal, 999.0)(t, s)
                    }
                });
            if !follow_busy {
                btn = btn.on_press(Message::ToggleFollow(p.id));
            }
            btn.into()
        };

        let mut meta_col = column![name_row].spacing(4);
        if !p.full_name.is_empty() && !p.full_name.eq_ignore_ascii_case(&p.username) {
            meta_col = meta_col.push(text(&p.full_name).size(13).color(pal.text_secondary));
        }
        if !location.is_empty() {
            meta_col = meta_col.push(
                text(location)
                    .size(12)
                    .color(pal.text_muted),
            );
        }
        meta_col = meta_col.push(
            text(stats)
                .size(11.5)
                .font(FONT_MONO)
                .color(pal.text_secondary),
        );

        let hero_info = row![
            artwork_box(artwork, p.avatar_url.as_deref(), 96.0, 999.0, pal),
            meta_col.width(Length::Fill),
            action_btn,
        ]
        .spacing(16)
        .padding([16, 18])
        .align_y(Alignment::Center);

        body = body.push(
            container(stack![
                banner_bg,
                scrim,
                container(hero_info)
                    .width(Length::Fill)
                    .height(Length::Fixed(164.0))
                    .align_y(iced::alignment::Vertical::Bottom),
            ])
            .clip(true)
            .width(Length::Fill),
        );

        if !p.description.trim().is_empty() {
            body = body.push(
                container(text(p.description.trim()).size(12.5).color(pal.text_secondary))
                    .padding([10, 14])
                    .width(Length::Fill)
                    .style(move |_| theme::card_style(pal, false)),
            );
        }

        let tabs = sliding_tab_bar(
            vec![
                (
                    format!("Tracks ({})", p.tracks.len()),
                    tab == ProfileTab::Tracks,
                    Message::SelectProfileTab(ProfileTab::Tracks),
                ),
                (
                    format!("Playlists ({})", p.playlists.len()),
                    tab == ProfileTab::Playlists,
                    Message::SelectProfileTab(ProfileTab::Playlists),
                ),
                (
                    format!("Likes ({})", p.likes.len()),
                    tab == ProfileTab::Likes,
                    Message::SelectProfileTab(ProfileTab::Likes),
                ),
            ],
            motion.profile_tab_pos.value(),
            126.0,
            pal,
        );

        body = body.push(tabs);

        match tab {
            ProfileTab::Tracks => {
                if p.tracks.is_empty() {
                    body = body.push(text("No tracks uploaded yet.").size(13).color(pal.text_secondary));
                } else {
                    let mut list = column![].spacing(2);
                    for (idx, tr) in p.tracks.iter().enumerate() {
                        list = list.push(track_row(
                            tr,
                            idx,
                            &p.tracks,
                            artwork,
                            liked_ids,
                            unavailable,
                            active_track_id,
                            is_playing,
                            active_is_alt,
                            motion,
                            pal,
                        ));
                    }
                    body = body.push(list);
                }
            }
            ProfileTab::Playlists => {
                if p.playlists.is_empty() {
                    body = body.push(text("No public playlists yet.").size(13).color(pal.text_secondary));
                } else {
                    let cards: Vec<Element<'a, Message>> = p
                        .playlists
                        .iter()
                        .map(|pl| playlist_card(pl, artwork, motion, pal))
                        .collect();
                    body = body.push(responsive_card_grid(
                        cards,
                        (content_width - 48.0).max(PLAYLIST_CARD_WIDTH),
                        PLAYLIST_CARD_WIDTH,
                        GRID_GAP,
                    ));
                }
            }
            ProfileTab::Likes => {
                if p.likes.is_empty() {
                    body = body.push(text("No liked tracks yet.").size(13).color(pal.text_secondary));
                } else {
                    let mut list = column![].spacing(2);
                    for (idx, tr) in p.likes.iter().enumerate() {
                        list = list.push(track_row(
                            tr,
                            idx,
                            &p.likes,
                            artwork,
                            liked_ids,
                            unavailable,
                            active_track_id,
                            is_playing,
                            active_is_alt,
                            motion,
                            pal,
                        ));
                    }
                    body = body.push(list);
                }
            }
        }
    }

    stage_scrollable(
        iced::widget::Stack::new()
            .push(body)
            .push_under(ambient_glow_layer(
                glow,
                motion.hero_glow.value(),
                pal.text_primary.a,
            ))
            .width(Length::Fill),
        pal,
    )
}
