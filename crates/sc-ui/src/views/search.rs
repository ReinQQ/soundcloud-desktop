//! Search view with `Tracks`, `Playlists`, and `Artists` tabs.

use crate::app::{Message, SearchTab};
use crate::artwork::ArtworkView;
use crate::models::{truncate_ellipsis, SearchResults};
use crate::motion::MotionState;
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use crate::views::common::{
    artwork_box, playlist_card, responsive_card_grid, sliding_tab_bar, stage_scrollable, track_row,
    ARTIST_CARD_WIDTH, GRID_GAP, PLAYLIST_CARD_WIDTH,
};
use iced::widget::{button, column, text};
use iced::{Alignment, Element, Length};
use sc_core::StreamUnavailableReason;
use std::collections::{HashMap, HashSet};

/// Renders categorized search results.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    query: &'a str,
    tab: SearchTab,
    results: &'a SearchResults,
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
    let heading = if query.trim().is_empty() {
        "Search".to_string()
    } else {
        format!("Results for \"{}\"", query.trim())
    };

    let tabs = sliding_tab_bar(
        vec![
            (
                format!("Tracks ({})", results.tracks.len()),
                tab == SearchTab::Tracks,
                Message::SelectSearchTab(SearchTab::Tracks),
            ),
            (
                format!("Playlists ({})", results.playlists.len()),
                tab == SearchTab::Playlists,
                Message::SelectSearchTab(SearchTab::Playlists),
            ),
            (
                format!("Artists ({})", results.artists.len()),
                tab == SearchTab::Artists,
                Message::SelectSearchTab(SearchTab::Artists),
            ),
        ],
        motion.search_tab_pos.value(),
        122.0,
        pal,
    );

    let mut body = column![
        text(heading)
            .size(20)
            .font(FONT_UI_BOLD)
            .color(pal.text_primary),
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

    if query.trim().is_empty() {
        body = body.push(
            text("Type in the search bar above or press Ctrl+K to search SoundCloud.")
                .size(13)
                .color(pal.text_secondary),
        );
    } else if loading {
        body = body.push(
            text("Searching SoundCloud...")
                .size(13)
                .color(pal.text_secondary),
        );
    } else if let Some(err) = error {
        body = body.push(
            column![
                text("Search failed")
                    .size(15)
                    .font(FONT_UI_SEMIBOLD)
                    .color(pal.text_primary),
                text(err).size(12.5).color(pal.text_secondary),
                button(text("Retry").size(12.5).font(FONT_UI_MEDIUM))
                    .padding([7, 16])
                    .on_press(Message::SearchSubmit)
                    .style(theme::accent_button(pal, 999.0)),
            ]
            .spacing(8),
        );
    } else {
        match tab {
            SearchTab::Tracks => {
                if results.tracks.is_empty() {
                    body = body.push(
                        text("No matching tracks found.")
                            .size(13)
                            .color(pal.text_secondary),
                    );
                } else {
                    let mut list = column![].spacing(2);
                    for (idx, tr) in results.tracks.iter().enumerate() {
                        list = list.push(track_row(
                            tr,
                            idx,
                            &results.tracks,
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
            SearchTab::Playlists => {
                if results.playlists.is_empty() {
                    body = body.push(
                        text("No matching playlists found.")
                            .size(13)
                            .color(pal.text_secondary),
                    );
                } else {
                    let cards: Vec<Element<'a, Message>> = results
                        .playlists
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
            SearchTab::Artists => {
                if results.artists.is_empty() {
                    body = body.push(
                        text("No matching artists found.")
                            .size(13)
                            .color(pal.text_secondary),
                    );
                } else {
                    let cards: Vec<Element<'a, Message>> = results
                        .artists
                        .iter()
                        .map(|artist| {
                            let key = format!("artist:{}", artist.id);
                            let alpha = motion.card_hover_alpha(&key);
                            iced::widget::mouse_area(button(
                                column![
                                    artwork_box(
                                        artwork,
                                        artist.avatar_url.as_deref(),
                                        112.0,
                                        999.0,
                                        pal,
                                    ),
                                    text(truncate_ellipsis(&artist.username, 14))
                                        .size(11.5)
                                        .font(FONT_UI_SEMIBOLD)
                                        .color(pal.text_primary)
                                        .wrapping(text::Wrapping::None)
                                        .width(Length::Fixed(132.0)),
                                    text(format!("{} followers", artist.followers))
                                        .size(10)
                                        .font(FONT_MONO)
                                        .color(pal.text_secondary)
                                        .wrapping(text::Wrapping::None),
                                ]
                                .spacing(6)
                                .width(Length::Fixed(132.0))
                                .align_x(Alignment::Center),
                            )
                            .width(Length::Fixed(ARTIST_CARD_WIDTH))
                            .padding(12)
                            .clip(true)
                            .on_press(Message::OpenProfile(artist.id))
                            .style(move |_, _| {
                                let mut style = theme::card_style(pal, false);
                                style.background = Some(crate::motion::lerp_color(pal.surface, pal.surface_hover, alpha).into());
                                button::Style {
                                    background: style.background,
                                    border: style.border,
                                    text_color: pal.text_primary,
                                    ..Default::default()
                                }
                            }))
                            .on_enter(Message::CardHovered(Some(key.clone())))
                            .on_exit(Message::CardLeft(key))
                            .into()
                        })
                        .collect();
                    body = body.push(responsive_card_grid(
                        cards,
                        (content_width - 64.0).max(ARTIST_CARD_WIDTH),
                        ARTIST_CARD_WIDTH,
                        GRID_GAP,
                    ));
                }
            }
        }
    }

    stage_scrollable(body, pal)
}
