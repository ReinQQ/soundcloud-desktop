//! Right-anchored 296px floating Queue Drawer with `Up Next` (Now Playing, reorderable upcoming
//! list, remove, clear upcoming, Save Queue as Playlist) and `History` (recently played tracks).

use crate::app::{Message, QueueTab};
use crate::artwork::ArtworkStore;
use crate::icons;
use crate::models::{format_duration, truncate_ellipsis, UiTrack};
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use crate::views::common::artwork_box;
use iced::widget::{button, column, container, rich_text, row, scrollable, space, span, text, tooltip};
use iced::{Alignment, Border, Element, Length};
use std::time::Duration;

/// Maximum number of recently played tracks retained in session play history.
pub const MAX_PLAY_HISTORY: usize = 50;

/// Records `track` at the top of `history`, deduplicating adjacent/earlier entries and capping size.
pub fn record_play_history(history: &mut Vec<UiTrack>, track: UiTrack) {
    history.retain(|t| t.id != track.id);
    history.insert(0, track);
    if history.len() > MAX_PLAY_HISTORY {
        history.truncate(MAX_PLAY_HISTORY);
    }
}

/// Renders the floating right-hand Queue & History Drawer.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    active_tab: QueueTab,
    queue_tracks: &'a [UiTrack],
    current_index: Option<usize>,
    play_history: &'a [UiTrack],
    saving_queue_playlist: bool,
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let tab_btn = |label: &'static str, tab: QueueTab| {
        let selected = active_tab == tab;
        button(
            text(label)
                .size(11.5)
                .font(FONT_UI_MEDIUM)
                .color(if selected {
                    pal.text_primary
                } else {
                    pal.text_secondary
                }),
        )
        .padding([5, 11])
        .on_press(Message::QueueTabSelected(tab))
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
                    } else {
                        pal.modal_border
                    },
                    width: 1.0,
                    radius: 7.0.into(),
                },
                text_color: pal.text_primary,
                ..Default::default()
            }
        })
    };

    let header = row![
        tab_btn("Up Next", QueueTab::UpNext),
        tab_btn("History", QueueTab::History),
        space::horizontal(),
        button(icons::close(14.0, pal.text_secondary))
            .padding(5)
            .on_press(Message::ToggleQueueDrawer)
            .style(theme::ghost_button(pal, 6.0)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut content = column![].spacing(10);

    match active_tab {
        QueueTab::UpNext => {
            if queue_tracks.is_empty() {
                content = content.push(
                    text("Your queue is empty. Play a track to fill it.")
                        .size(12.0)
                        .color(pal.text_secondary),
                );
            } else {
                let mut save_btn = button(
                    text(if saving_queue_playlist {
                        "Saving…"
                    } else {
                        "Save as Playlist"
                    })
                    .size(10.5)
                    .font(FONT_UI_MEDIUM),
                )
                .padding([5, 10])
                .style(theme::accent_button(pal, 7.0));
                if !saving_queue_playlist {
                    save_btn = save_btn.on_press(Message::SaveQueueAsPlaylist);
                }

                let mut actions = row![save_btn, space::horizontal()]
                    .spacing(6)
                    .align_y(Alignment::Center);
                if queue_tracks.len() > 1 && current_index.is_some() {
                    actions = actions.push(
                        button(text("Clear up next").size(10.0).font(FONT_UI_MEDIUM))
                            .padding([4, 8])
                            .on_press(Message::ClearUpcomingQueue)
                            .style(theme::ghost_button(pal, 6.0)),
                    );
                }
                actions = actions.push(
                    button(text("Clear").size(10.0).font(FONT_UI_MEDIUM))
                        .padding([4, 8])
                        .on_press(Message::ClearQueue)
                        .style(theme::ghost_button(pal, 6.0)),
                );
                content = content.push(actions);

                if let Some(idx) = current_index
                    && let Some(active) = queue_tracks.get(idx)
                {
                    content = content.push(
                        text("Now playing")
                            .size(11.0)
                            .font(FONT_UI_SEMIBOLD)
                            .color(pal.text_secondary),
                    );
                    content = content.push(queue_row(
                        active,
                        idx,
                        true,
                        false,
                        false,
                        artwork,
                        pal,
                    ));
                }

                let upcoming: Vec<(usize, &UiTrack)> = queue_tracks
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| Some(*idx) != current_index)
                    .collect();
                if !upcoming.is_empty() {
                    content = content.push(space::vertical().height(Length::Fixed(4.0)));
                    content = content.push(
                        row![
                            text("Up next")
                                .size(11.0)
                                .font(FONT_UI_SEMIBOLD)
                                .color(pal.text_secondary),
                            space::horizontal(),
                            text(format!("{} tracks", upcoming.len()))
                                .size(10.0)
                                .font(FONT_MONO)
                                .color(pal.text_muted),
                        ]
                        .align_y(Alignment::Center),
                    );
                    let mut list = column![].spacing(3);
                    let total_upcoming = upcoming.len();
                    for (pos, (idx, tr)) in upcoming.into_iter().enumerate() {
                        let can_up = pos > 0;
                        let can_down = pos + 1 < total_upcoming;
                        list = list.push(queue_row(tr, idx, false, can_up, can_down, artwork, pal));
                    }
                    content = content.push(list);
                }
            }
        }
        QueueTab::History => {
            if play_history.is_empty() {
                content = content.push(
                    text("No recently played tracks yet.")
                        .size(12.0)
                        .color(pal.text_secondary),
                );
            } else {
                content = content.push(
                    row![
                        text(format!("Recently played ({})", play_history.len()))
                            .size(11.0)
                            .font(FONT_UI_SEMIBOLD)
                            .color(pal.text_secondary),
                        space::horizontal(),
                        button(text("Clear").size(10.0).font(FONT_UI_MEDIUM))
                            .padding([4, 8])
                            .on_press(Message::ClearPlayHistory)
                            .style(theme::ghost_button(pal, 6.0)),
                    ]
                    .align_y(Alignment::Center),
                );
                let mut list = column![].spacing(3);
                for (idx, tr) in play_history.iter().enumerate() {
                    list = list.push(history_row(tr, idx, artwork, pal));
                }
                content = content.push(list);
            }
        }
    }

    let body = column![
        header,
        scrollable(content)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(5.0).scroller_width(5.0),
            ))
            .height(Length::Fill)
            .style(theme::modal_scrollable(pal)),
    ]
    .spacing(12)
    .padding(14)
    .width(Length::Fixed(295.0))
    .height(Length::Fill);

    row![
        container(space::vertical())
            .width(Length::Fixed(1.0))
            .height(Length::Fill)
            .style(move |_| theme::hairline_style(pal)),
        container(body)
            .width(Length::Fixed(295.0))
            .height(Length::Fill)
            .style(move |_| theme::drawer_panel(pal)),
    ]
    .height(Length::Fill)
    .into()
}

fn queue_row<'a>(
    track: &'a UiTrack,
    index: usize,
    is_current: bool,
    can_move_up: bool,
    can_move_down: bool,
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let main = button(
        row![
            artwork_box(artwork, track.artwork_url.as_deref(), 34.0, 6.0, pal),
            container(
                column![
                    rich_text::<(), Message, iced::Theme, iced::Renderer>([span(
                        truncate_ellipsis(&track.title, 15),
                    )
                    .color(if is_current {
                        pal.accent_text
                    } else {
                        pal.text_primary
                    })
                    .font(FONT_UI_MEDIUM)])
                    .size(11)
                    .font(FONT_UI_MEDIUM)
                    .wrapping(text::Wrapping::None),
                    text(truncate_ellipsis(&track.artist, 17))
                        .size(10)
                        .color(pal.text_secondary)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(2)
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .clip(true),
            text(format_duration(Duration::from_millis(track.duration_ms)))
                .size(10.0)
                .font(FONT_MONO)
                .color(if is_current {
                    pal.text_primary
                } else {
                    pal.text_muted
                }),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 6])
    .width(Length::Fill)
    .on_press(Message::PlayQueueIndex(index))
    .style(theme::track_row_button(pal, is_current));

    let mut actions = row![].spacing(1).align_y(Alignment::Center);
    if !is_current && (can_move_up || can_move_down) {
        let mut up_btn = button(
            text("↑")
                .size(11.0)
                .font(FONT_MONO)
                .color(if can_move_up {
                    pal.text_secondary
                } else {
                    pal.text_muted
                }),
        )
        .padding([3, 4])
        .style(theme::ghost_button(pal, 5.0));
        if can_move_up {
            up_btn = up_btn.on_press(Message::MoveQueueItem {
                index,
                delta: -1,
            });
        }
        let mut down_btn = button(
            text("↓")
                .size(11.0)
                .font(FONT_MONO)
                .color(if can_move_down {
                    pal.text_secondary
                } else {
                    pal.text_muted
                }),
        )
        .padding([3, 4])
        .style(theme::ghost_button(pal, 5.0));
        if can_move_down {
            down_btn = down_btn.on_press(Message::MoveQueueItem { index, delta: 1 });
        }
        actions = actions.push(up_btn).push(down_btn);
    }

    actions = actions
        .push(
            tooltip(
                button(icons::trash(12.5, pal.text_muted))
                    .padding(4)
                    .on_press(Message::RemoveQueueIndex(index))
                    .style(theme::ghost_button(pal, 5.0)),
                container(text("Remove").size(10.5).color(pal.text_primary))
                    .padding([4, 8])
                    .style(move |_| theme::tooltip_surface(pal)),
                tooltip::Position::Top,
            ),
        );

    row![main, actions]
        .spacing(2)
        .align_y(Alignment::Center)
        .into()
}

fn history_row<'a>(
    track: &'a UiTrack,
    index: usize,
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let main = button(
        row![
            artwork_box(artwork, track.artwork_url.as_deref(), 34.0, 6.0, pal),
            container(
                column![
                    text(truncate_ellipsis(&track.title, 17))
                        .size(11)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_primary)
                        .wrapping(text::Wrapping::None),
                    text(truncate_ellipsis(&track.artist, 19))
                        .size(10)
                        .color(pal.text_secondary)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(2)
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .clip(true),
            text(format_duration(Duration::from_millis(track.duration_ms)))
                .size(10.0)
                .font(FONT_MONO)
                .color(pal.text_muted),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 6])
    .width(Length::Fill)
    .on_press(Message::PlayHistoryIndex(index))
    .style(theme::track_row_button(pal, false));

    row![
        main,
        button(icons::plus(13.5, pal.text_muted))
            .padding(5)
            .on_press(Message::OpenAddToPlaylist(track.id))
            .style(theme::ghost_button(pal, 5.0)),
    ]
    .spacing(2)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ui_track(id: u64) -> UiTrack {
        UiTrack {
            id,
            title: format!("Track {id}"),
            artist: "Artist".to_string(),
            author_id: None,
            artwork_url: None,
            waveform_url: None,
            permalink_url: None,
            duration_ms: 120_000,
        }
    }

    #[test]
    fn play_history_deduplicates_moves_to_top_and_caps_len() {
        let mut hist = Vec::new();
        for id in 1..=60 {
            record_play_history(&mut hist, sample_ui_track(id));
        }
        assert_eq!(hist.len(), MAX_PLAY_HISTORY);
        assert_eq!(hist.first().map(|t| t.id), Some(60));

        // Replaying an older entry promotes it to index 0 without duplicating.
        record_play_history(&mut hist, sample_ui_track(42));
        assert_eq!(hist.len(), MAX_PLAY_HISTORY);
        assert_eq!(hist.first().map(|t| t.id), Some(42));
        assert_eq!(hist.iter().filter(|t| t.id == 42).count(), 1);
    }
}
