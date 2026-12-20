//! Right-anchored 300px floating Queue Drawer showing active track and Up Next.

use crate::app::Message;
use crate::artwork::ArtworkStore;
use crate::icons;
use crate::models::{format_duration, truncate_ellipsis, UiTrack};
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use crate::views::common::artwork_box;
use iced::widget::{button, column, container, rich_text, row, scrollable, space, span, text};
use iced::{Alignment, Element, Length};
use std::time::Duration;

/// Renders the floating right-hand Queue Drawer.
#[must_use]
pub fn view<'a>(
    queue_tracks: &'a [UiTrack],
    current_index: Option<usize>,
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let header = row![
        text("Queue")
            .size(14)
            .font(FONT_UI_SEMIBOLD)
            .color(pal.text_primary),
        space::horizontal(),
        button(text("Clear").size(11).font(FONT_UI_MEDIUM))
            .padding([4, 10])
            .on_press(Message::ClearQueue)
            .style(theme::ghost_button(pal, 6.0)),
        button(icons::close(14.0, pal.text_secondary))
            .padding(5)
            .on_press(Message::ToggleQueueDrawer)
            .style(theme::ghost_button(pal, 6.0)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut content = column![].spacing(10);

    if queue_tracks.is_empty() {
        content = content.push(
            text("Your queue is empty. Play a track to fill it.")
                .size(12.5)
                .color(pal.text_secondary),
        );
    } else {
        if let Some(idx) = current_index
            && let Some(active) = queue_tracks.get(idx)
        {
            content = content.push(
                text("Now playing")
                    .size(12)
                    .font(FONT_UI_MEDIUM)
                    .color(pal.text_secondary),
            );
            content = content.push(queue_row(active, idx, true, artwork, pal));
        }

        let upcoming: Vec<(usize, &UiTrack)> = queue_tracks
            .iter()
            .enumerate()
            .filter(|(idx, _)| Some(*idx) != current_index)
            .collect();
        if !upcoming.is_empty() {
            content = content.push(space::vertical().height(Length::Fixed(6.0)));
            content = content.push(
                text("Up next")
                    .size(12)
                    .font(FONT_UI_MEDIUM)
                    .color(pal.text_secondary),
            );
            let mut list = column![].spacing(3);
            for (idx, tr) in upcoming {
                list = list.push(queue_row(tr, idx, false, artwork, pal));
            }
            content = content.push(list);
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
    artwork: &'a ArtworkStore,
    pal: AppPalette,
) -> Element<'a, Message> {
    let main = button(
        row![
            artwork_box(artwork, track.artwork_url.as_deref(), 36.0, 6.0, pal),
            container(
                column![
                    rich_text::<(), Message, iced::Theme, iced::Renderer>([span(
                        truncate_ellipsis(&track.title, 17),
                    )
                    .color(if is_current {
                        pal.accent
                    } else {
                        pal.text_primary
                    })
                    .font(FONT_UI_MEDIUM)])
                    .size(11)
                    .font(FONT_UI_MEDIUM)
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
                .size(10.5)
                .font(FONT_MONO)
                .color(pal.text_muted),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([6, 6])
    .width(Length::Fill)
    .on_press(Message::PlayQueueIndex(index))
    .style(theme::track_row_button(pal, is_current));

    row![
        main,
        button(icons::plus(14.0, pal.text_muted))
            .padding(5)
            .on_press(Message::OpenAddToPlaylist(track.id))
            .style(theme::ghost_button(pal, 6.0)),
        button(icons::trash(13.0, pal.text_muted))
            .padding(5)
            .on_press(Message::RemoveQueueIndex(index))
            .style(theme::ghost_button(pal, 6.0)),
    ]
    .spacing(2)
    .align_y(Alignment::Center)
    .into()
}
