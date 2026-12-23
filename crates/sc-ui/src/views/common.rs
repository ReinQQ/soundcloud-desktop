//! Shared artwork thumbnails, shelf cards, and unified `track_row` component.

use crate::app::{Message, NavRoute};
use crate::artwork::ArtworkView;
use crate::canvas_widgets::{animated_heart_icon, bottom_fade_scrim, sliding_tab_backdrop};
use crate::icons;
use crate::models::{format_duration, truncate_ellipsis, ShelfItem, UiPlaylist, UiTrack};
use crate::motion::MotionState;
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use iced::widget::image::FilterMethod;
use iced::widget::{
    button, column, container, mouse_area, rich_text, row, scrollable, space, span, stack, text,
    tooltip,
};
use iced::{Alignment, Border, Color, ContentFit, Element, Length, Padding};
use sc_core::StreamUnavailableReason;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Fixed outer width of a playlist card inside multi-row grids.
pub const PLAYLIST_CARD_WIDTH: f32 = 168.0;
/// Fixed outer width of an artist card inside multi-row grids.
pub const ARTIST_CARD_WIDTH: f32 = 156.0;
/// Uniform horizontal and vertical spacing between cards inside multi-row grids.
pub const GRID_GAP: f32 = 14.0;

/// Computes how many fixed-width cards fit cleanly inside `available_width`.
#[must_use]
pub fn grid_columns(available_width: f32, card_width: f32, gap: f32) -> usize {
    if !available_width.is_finite() || card_width <= 0.0 || available_width <= card_width {
        return 1;
    }
    let g = gap.max(0.0);
    (((available_width + g) / (card_width + g)).floor() as usize).max(1)
}

/// Arranges `cards` into explicit multi-row `Column` chunks so every item renders reliably
/// inside `scrollable` views across narrow and ultrawide windows without `Row::wrap()`.
#[must_use]
pub fn responsive_card_grid<'a>(
    cards: Vec<Element<'a, Message>>,
    available_width: f32,
    card_width: f32,
    gap: f32,
) -> Element<'a, Message> {
    let cols = grid_columns(available_width, card_width, gap);
    let mut rows = column![].spacing(gap);
    let mut iter = cards.into_iter();
    loop {
        let chunk: Vec<Element<'a, Message>> = iter.by_ref().take(cols).collect();
        if chunk.is_empty() {
            break;
        }
        rows = rows.push(iced::widget::Row::with_children(chunk).spacing(gap));
    }
    rows.width(Length::Fill).into()
}

/// Renders a rounded square cover art thumbnail or subtle placeholder surface.
#[must_use]
pub fn artwork_box<'a>(
    artwork: ArtworkView<'a>,
    url: Option<&str>,
    size: f32,
    radius: f32,
    pal: AppPalette,
) -> Element<'a, Message> {
    let placeholder = || container(icons::playlist(size * 0.34, pal.text_muted))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .style(move |_| container::Style {
            background: Some(pal.surface.into()),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    if let Some(u) = url
        && let Some(handle) = artwork.image(u, pal.text_primary.a)
    {
        let image = handle
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .content_fit(ContentFit::Cover)
            .filter_method(FilterMethod::Linear)
            .border_radius(radius);
        if artwork.alpha(u) < 1.0 {
            return stack![placeholder(), image].into();
        }
        return image.into();
    }
    placeholder().into()
}

/// Wraps a scrollable main-stage view with crisp clipping and a subtle non-interactive bottom
/// fade scrim so partially scrolled rows dissolve gently above the `PlayerDock` top hairline.
#[must_use]
pub fn stage_scrollable<'a>(content: impl Into<Element<'a, Message>>, pal: AppPalette) -> Element<'a, Message> {
    let scroller = scrollable(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::subtle_scrollable(pal));
    if pal.has_backdrop {
        return container(scroller)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .into();
    }
    let fade = container(bottom_fade_scrim(pal.canvas, 24.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(iced::alignment::Vertical::Bottom);
    container(stack![scroller, fade])
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .into()
}

/// Equal-width tab bar backed by a smoothly gliding GPU pill highlight.
#[must_use]
pub fn sliding_tab_bar<'a>(
    items: Vec<(String, bool, Message)>,
    pos: f32,
    tab_width: f32,
    pal: AppPalette,
) -> Element<'a, Message> {
    let count = items.len();
    const GAP: f32 = 4.0;
    const PAD: f32 = 3.0;
    const TAB_H: f32 = 30.0;
    let inner_w = tab_width * count as f32 + GAP * count.saturating_sub(1) as f32;

    let mut buttons_row = iced::widget::Row::new().spacing(GAP);
    for (label, active, msg) in items {
        buttons_row = buttons_row.push(
            button(
                container(
                    text(label)
                        .size(11.5)
                        .font(FONT_UI_MEDIUM)
                        .wrapping(text::Wrapping::None),
                )
                .width(Length::Fixed(tab_width))
                .height(Length::Fixed(TAB_H))
                .center_x(Length::Fixed(tab_width))
                .center_y(Length::Fixed(TAB_H)),
            )
            .width(Length::Fixed(tab_width))
            .height(Length::Fixed(TAB_H))
            .padding(0)
            .on_press(msg)
            .style(theme::transparent_tab_button(pal, active)),
        );
    }

    container(
        container(stack![
            sliding_tab_backdrop(
                pos,
                count,
                GAP,
                pal.segment_active,
                Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                7.0,
            ),
            buttons_row,
        ])
        .width(Length::Fixed(inner_w))
        .height(Length::Fixed(TAB_H)),
    )
    .padding(PAD)
    .style(move |_| theme::segment_track_style(pal))
    .into()
}

/// Renders a square rounded discover card with smooth hover scrim reveal and centered Play/Pause overlay.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn shelf_card<'a>(
    item: &'a ShelfItem,
    context_tracks: Vec<UiTrack>,
    index_in_context: usize,
    artwork: ArtworkView<'a>,
    active_track_id: Option<u64>,
    is_playing: bool,
    motion: &MotionState,
    card_key: String,
    pal: AppPalette,
) -> Element<'a, Message> {
    const COVER: f32 = 156.0;
    let is_active_track = match item {
        ShelfItem::Track(t) => active_track_id == Some(t.id),
        ShelfItem::Playlist(_) => false,
    };
    let weight = match item {
        ShelfItem::Track(t) => motion.track_weight(t.id, is_active_track),
        ShelfItem::Playlist(_) => 0.0,
    };
    let hover_alpha = motion.card_hover_alpha(&card_key);
    let overlay_alpha = hover_alpha.max(weight);

    let cover_elem = artwork_box(artwork, item.artwork_url(), COVER, 10.0, pal);

    let play_action = match item {
        ShelfItem::Track(_) => Message::PlayTracks {
            tracks: context_tracks,
            start_index: index_in_context,
        },
        ShelfItem::Playlist(pl) => Message::OpenPlaylist(pl.id_or_urn.clone()),
    };

    let overlay_msg = if is_active_track {
        Message::TogglePlayPause
    } else {
        play_action.clone()
    };
    let card_body = hover_cover(
        cover_elem,
        COVER,
        overlay_alpha,
        is_active_track && is_playing,
        overlay_msg,
    );
    let title = text(truncate_ellipsis(item.title(), 16))
        .size(11.5)
        .font(FONT_UI_SEMIBOLD)
        .color(pal.text_primary)
        .wrapping(text::Wrapping::None)
        .width(Length::Fixed(COVER));
    let sub = text(truncate_ellipsis(item.subtitle(), 19))
        .size(10.5)
        .color(pal.text_secondary)
        .wrapping(text::Wrapping::None)
        .width(Length::Fixed(COVER));

    let sheen = hover_alpha.clamp(0.0, 1.0);
    let content = container(
        column![card_body, title, sub]
            .spacing(6)
            .width(Length::Fixed(COVER)),
    )
    .width(Length::Fixed(COVER + 16.0))
    .clip(true)
    .padding(8)
    .style(move |_| container::Style {
        background: (sheen > 0.01).then_some(Color::from_rgba(1.0, 1.0, 1.0, 0.032 * sheen).into()),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.06 * sheen),
            width: if sheen > 0.01 { 1.0 } else { 0.0 },
            radius: 10.0.into(),
        },
        text_color: Some(pal.text_primary),
        ..Default::default()
    });

    mouse_area(content)
        .on_press(play_action)
        .on_enter(Message::CardHovered(Some(card_key.clone())))
        .on_exit(Message::CardLeft(card_key))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

fn hover_cover<'a>(
    cover_elem: Element<'a, Message>,
    size: f32,
    alpha: f32,
    pause: bool,
    overlay_msg: Message,
) -> Element<'a, Message> {
    if alpha > 0.001 {
        let icon_size = 20.0;
        let lift_top = (1.0 - alpha) * 8.0;
        let overlay_icon = if pause {
            icons::pause(icon_size, Color::WHITE).opacity(alpha)
        } else {
            icons::play(icon_size, Color::WHITE).opacity(alpha)
        };
        let play_circle = button(
            container(overlay_icon)
                .width(Length::Fixed(38.0))
                .height(Length::Fixed(38.0))
                .center_x(Length::Fixed(38.0))
                .center_y(Length::Fixed(38.0)),
        )
        .width(Length::Fixed(38.0))
        .height(Length::Fixed(38.0))
        .padding(0)
        .on_press(overlay_msg)
        .style(move |_theme, status| {
            let hovered = matches!(status, button::Status::Hovered);
            let pressed = matches!(status, button::Status::Pressed);
            let bg_a = if pressed {
                0.98
            } else if hovered {
                0.94
            } else {
                0.82
            } * alpha;
            let bd_a = if pressed {
                0.38
            } else if hovered {
                0.30
            } else {
                0.18
            } * alpha;
            button::Style {
                background: Some(Color::from_rgba(18.0 / 255.0, 18.0 / 255.0, 22.0 / 255.0, bg_a).into()),
                text_color: Color::from_rgba(1.0, 1.0, 1.0, alpha),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, bd_a),
                    width: 1.0,
                    radius: 999.0.into(),
                },
                shadow: iced::Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, if pressed { 0.24 } else { 0.38 } * alpha),
                    offset: iced::Vector::new(0.0, if pressed { 2.0 } else { 4.0 }),
                    blur_radius: if pressed { 7.0 } else { 12.0 },
                },
                ..Default::default()
            }
        });
        let scrim = container(play_circle)
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .padding(Padding {
                top: lift_top,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            })
            .center_x(Length::Fixed(size))
            .center_y(Length::Fixed(size))
            .style(move |_| container::Style {
                background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.28 * alpha).into()),
                border: Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        stack![cover_elem, scrim].into()
    } else {
        cover_elem
    }

}

/// Renders a playlist card for grids and search results.
#[must_use]
pub fn playlist_card<'a>(
    pl: &'a UiPlaylist,
    artwork: ArtworkView<'a>,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    const COVER: f32 = 152.0;
    let key = format!("playlist:{}", pl.id_or_urn);
    let alpha = motion.card_hover_alpha(&key);
    let open = Message::OpenPlaylist(pl.id_or_urn.clone());
    let body = container(
        column![
            hover_cover(
                artwork_box(artwork, pl.artwork_url.as_deref(), COVER, 10.0, pal),
                COVER,
                alpha,
                false,
                open.clone()
            ),
            text(truncate_ellipsis(&pl.title, 15))
                .size(11.5)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_primary)
                .wrapping(text::Wrapping::None)
                .width(Length::Fixed(COVER)),
            text(format!("{} tracks", pl.track_count))
                .size(10)
                .font(FONT_MONO)
                .color(pal.text_secondary),
        ]
        .spacing(6)
        .width(Length::Fixed(COVER)),
    )
    .width(Length::Fixed(COVER))
    .clip(true);

    mouse_area(container(body)
        .width(Length::Fixed(COVER + 16.0))
        .padding(8)
        .style(move |_| container::Style {
            background: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.04 * alpha).into()),
            border: Border {
                color: Color::WHITE.scale_alpha(0.07 * alpha),
                width: 1.0, radius: 10.0.into(),
            },
            ..Default::default()
        }))
        .on_enter(Message::CardHovered(Some(key.clone())))
        .on_exit(Message::CardLeft(key))
        .on_press(open)
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

/// Tiny muted `ALT` pill badge shown when playback uses matched `yt-dlp` audio fallback.
#[must_use]
pub fn alt_badge<'a>(label: &'a str, pal: AppPalette) -> Element<'a, Message> {
    let pill = container(
        text(label)
            .size(9.0)
            .font(FONT_MONO)
            .color(pal.text_muted),
    )
    .padding([1, 5])
    .style(move |_| theme::pill_surface(pal, pal.border_strong, Color::TRANSPARENT));

    tooltip(
        pill,
        container(
            text("Playing matched audio via yt-dlp")
                .size(11.0)
                .color(pal.text_primary),
        )
        .padding([5, 9])
        .style(move |_| theme::tooltip_surface(pal)),
        tooltip::Position::Top,
    )
    .into()
}

/// Unified `TrackRow` widget used across Search, Feed, Likes, and Playlist detail views.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn track_row<'a>(
    track: &'a UiTrack,
    index: usize,
    context_tracks: &[UiTrack],
    artwork: ArtworkView<'a>,
    liked_ids: &HashSet<u64>,
    unavailable: &HashMap<u64, StreamUnavailableReason>,
    active_track_id: Option<u64>,
    is_playing: bool,
    active_is_alt: bool,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let is_active = active_track_id == Some(track.id);
    let weight = motion.track_weight(track.id, is_active);
    let is_liked = liked_ids.contains(&track.id);
    let badge_label = unavailable.get(&track.id).and_then(|r| r.badge_label());

    let ink = crate::motion::lerp_color(pal.text_secondary, pal.accent, weight);
    let play_icon = if is_active && is_playing {
        icons::pause(14.0, ink)
    } else {
        icons::play(14.0, ink)
    };

    let play_msg = if is_active {
        Message::TogglePlayPause
    } else {
        Message::PlayTracks {
            tracks: context_tracks.to_vec(),
            start_index: index,
        }
    };

    let title_text = truncate_ellipsis(&track.title, 46);
    let artist_text = truncate_ellipsis(&track.artist, 36);

    let title_color = crate::motion::lerp_color(pal.text_primary, pal.accent_text, weight);
    let styled_title = || {
        rich_text::<(), Message, iced::Theme, iced::Renderer>([
            span(title_text.clone())
                .color(title_color)
                .font(FONT_UI_MEDIUM),
        ])
        .size(12)
        .font(FONT_UI_MEDIUM)
        .wrapping(text::Wrapping::None)
    };
    let title_elem: Element<'a, Message> = if is_active && active_is_alt {
        row![
            button(styled_title())
                .padding(0)
                .on_press(Message::OpenTrackDetail(track.id))
                .style(theme::ghost_button(pal, 4.0)),
            alt_badge("ALT", pal),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    } else if let Some(badge) = badge_label {
        row![
            button(styled_title())
                .padding(0)
                .on_press(Message::OpenTrackDetail(track.id))
                .style(theme::ghost_button(pal, 4.0)),
            container(
                row![
                    icons::lock(9.5, pal.text_muted),
                    text(badge).size(9.5).font(FONT_MONO).color(pal.text_muted),
                ]
                .spacing(3)
                .align_y(Alignment::Center),
            )
            .padding([1, 6])
            .style(move |_| theme::pill_surface(pal, pal.border_strong, Color::TRANSPARENT)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        button(styled_title())
            .padding(0)
            .on_press(Message::OpenTrackDetail(track.id))
            .style(theme::ghost_button(pal, 4.0))
            .into()
    };

    let artist_elem: Element<'a, Message> = match track.author_id {
        Some(uid) => button(
            text(artist_text)
                .size(10.5)
                .color(pal.text_secondary)
                .wrapping(text::Wrapping::None),
        )
        .padding(0)
        .on_press(Message::OpenProfile(uid))
        .style(theme::ghost_button(pal, 4.0))
        .into(),
        None => text(artist_text)
            .size(10.5)
            .color(pal.text_secondary)
            .wrapping(text::Wrapping::None)
            .into(),
    };

    let play_trigger = button(
        row![
            container(play_icon).width(Length::Fixed(22.0)).center_x(Length::Fixed(22.0)),
            artwork_box(artwork, track.artwork_url.as_deref(), 40.0, 6.0, pal),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([4, 4])
    .on_press(play_msg)
    .style(theme::ghost_button(pal, 8.0));

    // Lift right-side action icons and duration ink on the active accent-tinted row so they stay
    // crisp and legible across all Media Kit and Adaptive Cover Glow gradient presets.
    let active_action_ink =
        crate::motion::lerp_color(pal.text_muted, pal.text_primary.scale_alpha(0.88), weight);

    let (like_scale, like_ring) = motion.like_pop_state(track.id);
    let like_btn = button(animated_heart_icon(
        27.0,
        15.0,
        is_liked,
        active_action_ink,
        pal.accent_gradient,
        like_scale,
        like_ring,
    ))
    .padding(0)
    .on_press(Message::ToggleLike(track.id))
    .style(theme::ghost_button(pal, 6.0));

    let add_btn = tooltip(
        button(icons::plus(15.0, active_action_ink))
            .padding(6)
            .on_press(Message::OpenAddToPlaylist(track.id))
            .style(theme::ghost_button(pal, 6.0)),
        container(text("Add to playlist").size(11.5).color(pal.text_primary))
            .padding([5, 9])
            .style(move |_| theme::tooltip_surface(pal)),
        tooltip::Position::Top,
    );

    let dur_label = text(format_duration(Duration::from_millis(track.duration_ms)))
        .size(11)
        .font(FONT_MONO)
        .color(active_action_ink);

    container(
        row![
            play_trigger,
            container(
                column![title_elem, artist_elem]
                    .spacing(2)
                    .width(Length::Fill),
            )
            .width(Length::Fill)
            .clip(true),
            like_btn,
            add_btn,
            container(dur_label).width(Length::Fixed(52.0)).align_x(Alignment::End),
        ]
        .spacing(10)
        .padding(Padding {
            top: 4.0,
            right: 10.0,
            bottom: 4.0,
            left: 4.0,
        })
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(56.0))
    .center_y(Length::Fixed(56.0))
    .style(move |_| {
        if weight > 0.0 {
            container::Style {
                background: Some(pal.accent_soft.scale_alpha(weight).into()),
                border: Border {
                    color: pal.accent_gradient.soft_wash(0.24 * weight),
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }
        } else {
            container::Style::default()
        }
    })
    .into()
}

/// Shared skeleton card placeholder used while Discover loads.
#[must_use]
pub fn skeleton_shelf<'a>(pal: AppPalette) -> Element<'a, Message> {
    let cards: Vec<Element<'a, Message>> = (0..5)
        .map(|_| {
            column![
                container(space::horizontal().width(Length::Fixed(156.0)))
                    .width(Length::Fixed(156.0))
                    .height(Length::Fixed(156.0))
                    .style(move |_| theme::skeleton_box(pal, 10.0)),
                container(space::horizontal().width(Length::Fixed(124.0)))
                    .height(Length::Fixed(12.0))
                    .style(move |_| theme::skeleton_box(pal, 4.0)),
                container(space::horizontal().width(Length::Fixed(86.0)))
                    .height(Length::Fixed(10.0))
                    .style(move |_| theme::skeleton_box(pal, 4.0)),
            ]
            .spacing(8)
            .into()
        })
        .collect();

    column![
        container(space::horizontal().width(Length::Fixed(160.0)))
            .height(Length::Fixed(18.0))
            .style(move |_| theme::skeleton_box(pal, 6.0)),
        iced::widget::Row::with_children(cards).spacing(14),
    ]
    .spacing(12)
    .into()
}

/// Small signed-in empty prompt pointing back to Sign In or Home.
#[must_use]
pub fn auth_required_banner<'a>(title: &'a str, body: &'a str, pal: AppPalette) -> Element<'a, Message> {
    container(
        column![
            text(title)
                .size(18)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_primary),
            text(body).size(13).color(pal.text_secondary),
            row![
                button(text("Sign in").size(13).font(FONT_UI_MEDIUM))
                    .padding([8, 18])
                    .on_press(Message::OpenSignIn)
                    .style(theme::accent_button(pal, 999.0)),
                button(text("Browse Discover").size(13).font(FONT_UI_MEDIUM))
                    .padding([8, 16])
                    .on_press(Message::Navigate(NavRoute::Home))
                    .style(theme::ghost_button(pal, 999.0)),
            ]
            .spacing(10),
        ]
        .spacing(12)
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}
