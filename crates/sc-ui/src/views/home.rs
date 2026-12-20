//! Home/Discover view featuring clean chevron-scrolled shelves and skeleton placeholders.

use crate::app::Message;
use crate::artwork::ArtworkStore;
use crate::icons;
use crate::models::{DiscoverShelf, ShelfItem, UiTrack};
use crate::motion::MotionState;
use crate::theme::{self, AppPalette, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use crate::views::common::{shelf_card, skeleton_shelf, stage_scrollable};
use iced::widget::{button, column, container, row, scrollable, space, text, Id};
use iced::{Alignment, Element, Length, Padding};

/// Deterministic widget ID for horizontal shelf `index` so chevron buttons can scroll it smoothly.
#[must_use]
pub fn shelf_scroll_id(index: usize) -> Id {
    Id::from(format!("sc-discover-shelf-{index}"))
}

/// Renders the Discover view with clean horizontal card shelves (zero floating gray scrollbar bars).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    shelves: &'a [DiscoverShelf],
    loading: bool,
    error: Option<&'a str>,
    artwork: &'a ArtworkStore,
    active_track_id: Option<u64>,
    is_playing: bool,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let header = row![
        text("Discover")
            .size(22)
            .font(FONT_UI_BOLD)
            .color(pal.text_primary),
    ]
    .align_y(Alignment::Center);

    let stage_pad = Padding {
        top: 22.0,
        right: 32.0,
        bottom: 40.0,
        left: 32.0,
    };

    if loading && shelves.is_empty() {
        return stage_scrollable(
            column![header, skeleton_shelf(pal), skeleton_shelf(pal)]
                .spacing(28)
                .padding(stage_pad),
            pal,
        );
    }

    if let Some(err) = error
        && shelves.is_empty()
    {
        return container(
            column![
                icons::feed(28.0, pal.text_muted),
                text("Could not load Discover")
                    .size(17)
                    .font(FONT_UI_SEMIBOLD)
                    .color(pal.text_primary),
                text(err).size(12.5).color(pal.text_secondary),
                button(text("Retry").size(12.5).font(FONT_UI_MEDIUM))
                    .padding([8, 20])
                    .on_press(Message::RefreshDiscover)
                    .style(theme::tab_button(pal, true)),
            ]
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into();
    }

    let mut body = column![header].spacing(24).padding(stage_pad);

    for (shelf_idx, shelf) in shelves.iter().enumerate() {
        let context_tracks: Vec<UiTrack> = shelf
            .items
            .iter()
            .filter_map(|item| match item {
                ShelfItem::Track(t) => Some(t.clone()),
                ShelfItem::Playlist(_) => None,
            })
            .collect();

        let mut track_cursor = 0usize;
        let mut cards = Vec::with_capacity(shelf.items.len());
        for (item_idx, item) in shelf.items.iter().enumerate() {
            let ctx_idx = match item {
                ShelfItem::Track(_) => {
                    let i = track_cursor;
                    track_cursor += 1;
                    i
                }
                ShelfItem::Playlist(_) => 0,
            };
            let card_key = format!("s{shelf_idx}:i{item_idx}");
            cards.push(shelf_card(
                item,
                context_tracks.clone(),
                ctx_idx,
                artwork,
                active_track_id,
                is_playing,
                motion.card_hover_alpha(&card_key),
                card_key,
                pal,
            ));
        }

        let shelf_header = row![
            text(&shelf.title)
                .size(15)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_primary),
            space::horizontal(),
            button(
                container(icons::back(13.0, pal.text_secondary))
                    .width(Length::Fixed(26.0))
                    .height(Length::Fixed(26.0))
                    .center_x(Length::Fixed(26.0))
                    .center_y(Length::Fixed(26.0)),
            )
            .padding(0)
            .on_press(Message::ScrollShelf {
                index: shelf_idx,
                delta_x: -540.0,
            })
            .style(theme::ghost_button(pal, 6.0)),
            button(
                container(icons::forward(13.0, pal.text_secondary))
                    .width(Length::Fixed(26.0))
                    .height(Length::Fixed(26.0))
                    .center_x(Length::Fixed(26.0))
                    .center_y(Length::Fixed(26.0)),
            )
            .padding(0)
            .on_press(Message::ScrollShelf {
                index: shelf_idx,
                delta_x: 540.0,
            })
            .style(theme::ghost_button(pal, 6.0)),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let strip = scrollable(iced::widget::Row::with_children(cards).spacing(12).padding([2, 0]))
            .id(shelf_scroll_id(shelf_idx))
            .width(Length::Fill)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::hidden(),
            ));

        body = body.push(column![shelf_header, strip].spacing(10));
    }

    if shelves.is_empty() {
        body = body.push(
            text("No recommendations available right now.")
                .size(13)
                .color(pal.text_secondary),
        );
    }

    stage_scrollable(body, pal)
}
