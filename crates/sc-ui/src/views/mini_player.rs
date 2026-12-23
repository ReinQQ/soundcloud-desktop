//! Compact frameless always-on-top Mini-Player (`392x114`) with draggable header/body,
//! cover art, title/artist, Like, Prev/Play-Pause/Next, slim waveform scrubber, and restore button.

use crate::app::Message;
use crate::artwork::ArtworkView;
use crate::canvas_widgets::{
    animated_heart_icon, transport_play_disc, transport_skip_icon, WaveformScrubber,
};
use crate::effects::{cover_glow_ring, VisualizerState};
use crate::icons;
use crate::models::{format_duration, truncate_ellipsis};
use crate::motion::{MotionState};
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_SEMIBOLD};
use crate::views::common::artwork_box;
use iced::widget::{button, column, container, mouse_area, row, space, stack, text, tooltip};
use iced::{Alignment, Element, Length, Padding};
use sc_audio::{PlayerSnapshot, PlayerState};
use sc_core::VisualizerMode;
use std::time::Duration;

/// Default logical width of the Compact Mini-Player floating strip.
pub const MINI_PLAYER_WIDTH: f32 = 392.0;
/// Default logical height of the Compact Mini-Player floating strip.
pub const MINI_PLAYER_HEIGHT: f32 = 114.0;

/// Renders the compact always-on-top Mini-Player view.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    snapshot: &'a PlayerSnapshot,
    waveform: &'a [f32],
    visual_level: f32,
    visualizer_mode: VisualizerMode,
    visualizer: &VisualizerState,
    artwork: ArtworkView<'a>,
    is_liked: bool,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let is_playing = snapshot.state == PlayerState::Playing;
    let is_buffering = snapshot.state == PlayerState::Buffering;
    let (_, _, _, viz_peak) = visualizer.glow_energies();

    let (title_str, artist_str, art_url, track_id_opt) = match &snapshot.track {
        Some(t) => (
            t.title.as_str(),
            t.artist.as_str(),
            t.artwork_url.as_deref(),
            Some(t.id),
        ),
        None => ("Nothing playing", "Select a track", None, None),
    };

    let cover_art = artwork_box(artwork, art_url, 52.0, 8.0, pal);
    let cover_elem: Element<'a, Message> = if visualizer_mode == VisualizerMode::PlayerGlow
        && is_playing
        && viz_peak > 0.005
    {
        container(stack![
            cover_glow_ring(viz_peak, pal.accent_gradient, 58.0),
            container(cover_art)
                .width(Length::Fixed(58.0))
                .height(Length::Fixed(58.0))
                .center_x(Length::Fixed(58.0))
                .center_y(Length::Fixed(58.0)),
        ])
        .width(Length::Fixed(58.0))
        .height(Length::Fixed(58.0))
        .into()
    } else {
        cover_art
    };

    let drag_meta = mouse_area(
        column![
            text(truncate_ellipsis(title_str, 21))
                .size(11.5)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_primary)
                .wrapping(text::Wrapping::None),
            text(truncate_ellipsis(artist_str, 23))
                .size(10.0)
                .color(pal.text_secondary)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(2)
        .width(Length::Fill),
    )
    .on_press(Message::DragWindow);

    let (like_scale, like_ring) = track_id_opt
        .map(|id| motion.like_pop_state(id))
        .unwrap_or((1.0, None));
    let like_btn: Element<'a, Message> = {
        let b = button(animated_heart_icon(
            24.0,
            13.5,
            is_liked,
            pal.text_secondary,
            pal.accent_gradient,
            like_scale,
            like_ring,
        ))
        .padding(0)
        .style(theme::ghost_button(pal, 6.0));
        match track_id_opt {
            Some(id) => b.on_press(Message::ToggleLike(id)).into(),
            None => b.into(),
        }
    };

    let morph = motion.play_morph.value().clamp(0.0, 1.0);
    let prev_btn = button(
        container(transport_skip_icon(13.5, false, pal.text_primary))
            .width(Length::Fixed(24.0))
            .height(Length::Fixed(24.0))
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(24.0)),
    )
    .padding(0)
    .on_press(Message::PrevTrack)
    .style(theme::ghost_button(pal, 999.0));

    let play_btn = button(transport_play_disc(
        34.0,
        30.0,
        is_buffering,
        morph,
        motion.play_pulse.value(),
        pal.accent_gradient,
    ))
    .width(Length::Fixed(34.0))
    .height(Length::Fixed(34.0))
    .padding(0)
    .on_press(Message::TogglePlayPause)
    .style(theme::transparent_circle_button());

    let next_btn = button(
        container(transport_skip_icon(13.5, true, pal.text_primary))
            .width(Length::Fixed(24.0))
            .height(Length::Fixed(24.0))
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(24.0)),
    )
    .padding(0)
    .on_press(Message::NextTrack)
    .style(theme::ghost_button(pal, 999.0));

    let restore_btn = tooltip(
        button(
            container(icons::maximize(12.0, pal.text_secondary))
                .width(Length::Fixed(24.0))
                .height(Length::Fixed(24.0))
                .center_x(Length::Fixed(24.0))
                .center_y(Length::Fixed(24.0)),
        )
        .padding(0)
        .on_press(Message::ToggleMiniPlayer)
        .style(theme::ghost_button(pal, 6.0)),
        container(text("Restore full window (Ctrl+M)").size(10.0).color(pal.text_primary))
            .padding([4, 8])
            .style(move |_| theme::tooltip_surface(pal)),
        tooltip::Position::Top,
    );

    let close_btn = button(
        container(icons::close(12.0, pal.text_secondary))
            .width(Length::Fixed(24.0))
            .height(Length::Fixed(24.0))
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(24.0)),
    )
    .padding(0)
    .on_press(Message::CloseWindow)
    .style(theme::window_close_button(pal));

    let top_row = row![
        mouse_area(cover_elem).on_press(Message::DragWindow),
        container(
            column![
                row![drag_meta, restore_btn, close_btn]
                    .spacing(2)
                    .align_y(Alignment::Center),
                row![
                    prev_btn,
                    play_btn,
                    next_btn,
                    space::horizontal(),
                    like_btn,
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(4)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let progress = if snapshot.duration.is_zero() {
        0.0
    } else {
        (snapshot.position.as_secs_f32() / snapshot.duration.as_secs_f32()).clamp(0.0, 1.0)
    };
    let reveal = motion.dock_waveform_reveal.value();
    let scrubber_row = row![
        text(format_duration(snapshot.position))
            .size(9.5)
            .font(FONT_MONO)
            .color(pal.text_secondary),
        WaveformScrubber::new(
            waveform,
            motion.visual_progress(progress),
            snapshot.duration,
            pal,
            |position, dragged, hovered| Message::Scrub {
                position,
                detail: false,
                dragged,
                hovered
            },
        )
        .with_energy(visual_level, is_playing)
        .with_motion(
            reveal,
            motion.dock_waveform_hover.value(),
            motion.playhead_phase,
            |hovered| Message::WaveformHoverChanged {
                is_detail: false,
                hovered,
            },
        )
        .view(16.0),
        text(format_duration(if snapshot.duration.is_zero() {
            Duration::ZERO
        } else {
            snapshot.duration
        }))
        .size(9.5)
        .font(FONT_MONO)
        .color(pal.text_secondary),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let body = column![top_row, scrubber_row]
        .spacing(6)
        .padding(Padding {
            top: 10.0,
            right: 12.0,
            bottom: 9.0,
            left: 12.0,
        })
        .width(Length::Fill)
        .height(Length::Fill);

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| theme::floating_panel(pal))
        .into()
}
