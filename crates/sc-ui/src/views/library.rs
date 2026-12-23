//! Library (`Liked Tracks` & `Playlists`), Feed, and Playlist Detail views.

use crate::app::{LibraryTab, Message};
use crate::artwork::ArtworkView;
use crate::canvas_widgets::ambient_glow_layer;
use crate::icons;
use crate::models::{format_duration, UiPlaylist, UiTrack};
use crate::motion::MotionState;
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use crate::views::common::{
    artwork_box, auth_required_banner, playlist_card, responsive_card_grid, sliding_tab_bar,
    stage_scrollable, track_row, GRID_GAP, PLAYLIST_CARD_WIDTH,
};
use iced::widget::image::Handle as ImageHandle;
use iced::widget::{button, column, container, row, space, text, tooltip};
use iced::{Alignment, Element, Length};
use sc_core::StreamUnavailableReason;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Renders the Library view (`Liked Tracks` and `Playlists` tabs).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view_library<'a>(
    signed_in: bool,
    tab: LibraryTab,
    likes: &'a [UiTrack],
    playlists: &'a [UiPlaylist],
    loading: bool,
    error: Option<&'a str>,
    artwork: ArtworkView<'a>,
    liked_ids: &HashSet<u64>,
    unavailable: &HashMap<u64, StreamUnavailableReason>,
    active_track_id: Option<u64>,
    is_playing: bool,
    active_is_alt: bool,
    content_width: f32,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    if !signed_in {
        return auth_required_banner(
            "Sign in to access your library",
            "Connect your SoundCloud oauth_token to sync likes and playlists.",
            pal,
        );
    }

    let tabs = sliding_tab_bar(
        vec![
            (
                format!("Liked Tracks ({})", likes.len()),
                tab == LibraryTab::Likes,
                Message::SelectLibraryTab(LibraryTab::Likes),
            ),
            (
                format!("Playlists ({})", playlists.len()),
                tab == LibraryTab::Playlists,
                Message::SelectLibraryTab(LibraryTab::Playlists),
            ),
        ],
        motion.library_tab_pos.value(),
        148.0,
        pal,
    );

    let mut body = column![
        row![
            text("Library")
                .size(22)
                .font(FONT_UI_BOLD)
                .color(pal.text_primary),
            iced::widget::space::horizontal(),
            button(text("Refresh").size(11.5).font(FONT_UI_MEDIUM))
                .padding([6, 12])
                .on_press(Message::RefreshLibrary)
                .style(theme::ghost_button(pal, 8.0)),
        ]
        .align_y(Alignment::Center),
        tabs,
    ]
    .spacing(16)
    .width(Length::Fill)
    .padding(iced::Padding {
        top: 24.0,
        right: 32.0,
        bottom: 40.0,
        left: 32.0,
    });

    if loading && likes.is_empty() && playlists.is_empty() {
        body = body.push(skeleton_rows(pal));
    } else if let Some(err) = error
        && likes.is_empty()
        && playlists.is_empty()
    {
        body = body.push(
            column![
                text("Could not load library")
                    .size(15)
                    .font(FONT_UI_SEMIBOLD)
                    .color(pal.text_primary),
                text(err).size(12.5).color(pal.text_secondary),
            ]
            .spacing(6),
        );
    } else {
        match tab {
            LibraryTab::Likes => {
                if likes.is_empty() {
                    body = body.push(
                        text("Tracks you like on SoundCloud appear here.")
                            .size(13)
                            .color(pal.text_secondary),
                    );
                } else {
                    let mut list = column![].spacing(2);
                    for (idx, tr) in likes.iter().enumerate() {
                        list = list.push(track_row(
                            tr,
                            idx,
                            likes,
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
            LibraryTab::Playlists => {
                if playlists.is_empty() {
                    body = body.push(
                        text("No playlists in your library yet.")
                            .size(13)
                            .color(pal.text_secondary),
                    );
                } else {
                    let cards: Vec<Element<'a, Message>> = playlists
                        .iter()
                        .map(|pl| playlist_card(pl, artwork, motion, pal))
                        .collect();
                    body = body.push(responsive_card_grid(
                        cards,
                        (content_width - 64.0).max(PLAYLIST_CARD_WIDTH),
                        PLAYLIST_CARD_WIDTH,
                        GRID_GAP,
                    ));
                }
            }
        }
    }

    stage_scrollable(body, pal)
}

/// Renders the authenticated Stream Feed view with `"Load more"` pagination and retry banner.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view_feed<'a>(
    signed_in: bool,
    tracks: &'a [UiTrack],
    has_more: bool,
    loading: bool,
    loading_more: bool,
    error: Option<&'a str>,
    artwork: ArtworkView<'a>,
    liked_ids: &HashSet<u64>,
    unavailable: &HashMap<u64, StreamUnavailableReason>,
    active_track_id: Option<u64>,
    is_playing: bool,
    active_is_alt: bool,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    if !signed_in {
        return auth_required_banner(
            "Sign in to view your feed",
            "Connect your SoundCloud account to see new uploads and reposts.",
            pal,
        );
    }

    let mut body = column![
        row![
            text("Feed")
                .size(26)
                .font(FONT_UI_BOLD)
                .color(pal.text_primary),
            space::horizontal(),
            button(text("Refresh").size(12).font(FONT_UI_MEDIUM))
                .padding([6, 12])
                .on_press(Message::RefreshFeed)
                .style(theme::ghost_button(pal, 8.0)),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(16)
    .padding(iced::Padding {
        top: 28.0,
        right: 32.0,
        bottom: 40.0,
        left: 32.0,
    });

    if let Some(err) = error {
        body = body.push(
            container(
                row![
                    column![
                        text("Could not refresh feed")
                            .size(13.5)
                            .font(FONT_UI_SEMIBOLD)
                            .color(pal.text_primary),
                        text(err).size(12).color(pal.text_secondary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(text("Retry").size(12).font(FONT_UI_MEDIUM))
                        .padding([6, 14])
                        .on_press(Message::RefreshFeed)
                        .style(theme::accent_button(pal, 999.0)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding([12, 14])
            .width(Length::Fill)
            .style(move |_| theme::card_style(pal, false)),
        );
    }

    if loading && tracks.is_empty() {
        body = body.push(skeleton_rows(pal));
    } else if tracks.is_empty() && error.is_none() {
        body = body.push(
            text("No recent items in your stream feed.")
                .size(13)
                .color(pal.text_secondary),
        );
    } else if !tracks.is_empty() {
        let mut list = column![].spacing(2);
        for (idx, tr) in tracks.iter().enumerate() {
            list = list.push(track_row(
                tr,
                idx,
                tracks,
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

        if has_more {
            let mut more_btn = button(
                text(if loading_more {
                    "Loading more..."
                } else {
                    "Load more"
                })
                .size(12.5)
                .font(FONT_UI_MEDIUM),
            )
            .padding([8, 22])
            .style(theme::ghost_button(pal, 999.0));
            if !loading_more {
                more_btn = more_btn.on_press(Message::LoadMoreFeed);
            }
            body = body.push(container(more_btn).width(Length::Fill).center_x(Length::Fill));
        }
    }

    stage_scrollable(body, pal)
}

/// Renders an opened playlist or system-playlist detail view.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view_playlist_detail<'a>(
    playlist: Option<&'a UiPlaylist>,
    user_id: Option<u64>,
    editing: bool,
    tracks: &'a [UiTrack],
    loading: bool,
    error: Option<&'a str>,
    artwork: ArtworkView<'a>,
    glow: (&ImageHandle, Option<&ImageHandle>),
    liked_ids: &HashSet<u64>,
    unavailable: &HashMap<u64, StreamUnavailableReason>,
    active_track_id: Option<u64>,
    is_playing: bool,
    active_is_alt: bool,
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

    let mut body = column![back_btn].spacing(18).padding(iced::Padding {
        top: 20.0,
        right: 24.0,
        bottom: 40.0,
        left: 24.0,
    })
    .width(Length::Fill);

    if loading && playlist.is_none() {
        let header_skel = row![
            container(space::horizontal().width(Length::Fixed(180.0)))
                .width(Length::Fixed(180.0))
                .height(Length::Fixed(180.0))
                .style(move |_| theme::skeleton_box(pal, 12.0)),
            column![
                container(space::horizontal().width(Length::Fixed(72.0)))
                    .height(Length::Fixed(11.0))
                    .style(move |_| theme::skeleton_box(pal, 4.0)),
                container(space::horizontal().width(Length::Fixed(280.0)))
                    .height(Length::Fixed(26.0))
                    .style(move |_| theme::skeleton_box(pal, 6.0)),
                container(space::horizontal().width(Length::Fixed(170.0)))
                    .height(Length::Fixed(13.0))
                    .style(move |_| theme::skeleton_box(pal, 4.0)),
                space::vertical().height(Length::Fixed(6.0)),
                row![
                    container(space::horizontal().width(Length::Fixed(110.0)))
                        .height(Length::Fixed(34.0))
                        .style(move |_| theme::skeleton_box(pal, 999.0)),
                    container(space::horizontal().width(Length::Fixed(96.0)))
                        .height(Length::Fixed(34.0))
                        .style(move |_| theme::skeleton_box(pal, 999.0)),
                ]
                .spacing(10),
            ]
            .spacing(10)
            .align_x(Alignment::Start),
        ]
        .spacing(22)
        .align_y(Alignment::Center);

        body = body.push(header_skel);
        body = body.push(skeleton_rows(pal));
    } else if let Some(err) = error
        && playlist.is_none()
    {
        body = body.push(text(err).size(13).color(pal.text_secondary));
    } else if let Some(pl) = playlist {
        let total_ms: u64 = tracks.iter().map(|t| t.duration_ms).sum();
        let owner_elem: Element<'a, Message> = match pl.owner_id {
            Some(uid) => button(
                text(&pl.owner)
                    .size(13)
                    .font(FONT_UI_MEDIUM)
                    .color(pal.text_primary),
            )
            .padding(0)
            .on_press(Message::OpenProfile(uid))
            .style(theme::ghost_button(pal, 4.0))
            .into(),
            None => text(&pl.owner)
                .size(13)
                .font(FONT_UI_MEDIUM)
                .color(pal.text_secondary)
                .into(),
        };

        let controls: Element<'a, Message> = if !tracks.is_empty() {
            row![
                button(
                    row![
                        icons::play(14.0, pal.on_accent),
                        text("Play All").size(13).font(FONT_UI_MEDIUM),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 20])
                .on_press(Message::PlayTracks {
                    tracks: tracks.to_vec(),
                    start_index: 0,
                })
                .style(theme::accent_button(pal, 999.0)),
                button(
                    row![
                        icons::shuffle(14.0, pal.text_primary),
                        text("Shuffle").size(13).font(FONT_UI_MEDIUM),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 16])
                .on_press(Message::ShufflePlayTracks(tracks.to_vec()))
                .style(theme::ghost_button(pal, 999.0)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        } else {
            button(text("Empty").size(13))
                .padding([8, 16])
                .style(theme::ghost_button(pal, 999.0))
                .into()
        };

        let hero = row![
            artwork_box(artwork, pl.artwork_url.as_deref(), 164.0, 12.0, pal),
            column![
                text(&pl.title)
                    .size(22)
                    .font(FONT_UI_BOLD)
                    .color(pal.text_primary),
                row![
                    owner_elem,
                    text(format!(
                        "  ·  {} tracks  ·  {}",
                        pl.track_count,
                        format_duration(Duration::from_millis(total_ms))
                    ))
                    .size(12)
                    .font(FONT_MONO)
                    .color(crate::motion::lerp_color(
                        pal.text_secondary,
                        pal.accent_text,
                        motion.count_weight()
                    )),
                ]
                .align_y(Alignment::Center),
                space::vertical().height(Length::Fixed(8.0)),
                controls,
            ]
            .spacing(8)
            .align_x(Alignment::Start),
        ]
        .spacing(20)
        .align_y(Alignment::Center);

        body = body.push(hero);

        let mut list = column![].spacing(2);
        for (idx, tr) in tracks.iter().enumerate() {
            let track = track_row(
                tr,
                idx,
                tracks,
                artwork,
                liked_ids,
                unavailable,
                active_track_id,
                is_playing,
                active_is_alt,
                motion,
                pal,
            );
            if let Some(playlist_id) = pl.editable_id(user_id) {
                let remove = tooltip(
                    button(icons::trash(15.0, pal.text_secondary))
                        .padding(6)
                        .on_press_maybe((!editing).then_some(Message::RemovePlaylistRow {
                            playlist_id,
                            track_id: tr.id,
                            index: idx,
                        }))
                        .style(theme::ghost_button(pal, 6.0)),
                    container(text("Remove from playlist").size(11.5).color(pal.text_primary))
                        .padding([5, 9])
                        .style(move |_| theme::tooltip_surface(pal)),
                    tooltip::Position::Top,
                );
                list = list.push(row![track, remove].spacing(4).align_y(Alignment::Center));
            } else {
                list = list.push(track);
            }
        }
        body = body.push(list);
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

fn skeleton_rows<'a>(pal: AppPalette) -> Element<'a, Message> {
    let mut rows_skel = column![].spacing(8).width(Length::Fill);
    for idx in 0..5 {
        let title_w = 180.0 + ((idx * 37) % 140) as f32;
        let artist_w = 100.0 + ((idx * 23) % 80) as f32;
        rows_skel = rows_skel.push(
            container(
                row![
                    container(space::horizontal().width(Length::Fixed(24.0)))
                        .height(Length::Fixed(12.0))
                        .style(move |_| theme::skeleton_box(pal, 4.0)),
                    container(space::horizontal().width(Length::Fixed(40.0)))
                        .width(Length::Fixed(40.0))
                        .height(Length::Fixed(40.0))
                        .style(move |_| theme::skeleton_box(pal, 6.0)),
                    column![
                        container(space::horizontal().width(Length::Fixed(title_w)))
                            .height(Length::Fixed(13.0))
                            .style(move |_| theme::skeleton_box(pal, 4.0)),
                        container(space::horizontal().width(Length::Fixed(artist_w)))
                            .height(Length::Fixed(10.0))
                            .style(move |_| theme::skeleton_box(pal, 4.0)),
                    ]
                    .spacing(6),
                    space::horizontal(),
                    container(space::horizontal().width(Length::Fixed(42.0)))
                        .height(Length::Fixed(12.0))
                        .style(move |_| theme::skeleton_box(pal, 4.0)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([8, 12]),
        );
    }
    rows_skel.into()
}
