//! 3-zone 84px minimalist bottom player dock:
//! - Left (~28%): 50x50 rounded cover + 2-line Title/Artist + Like & Add.
//! - Center (~44%): Transport row above full-width `00:00 — 22px WaveformScrubber — 00:00`.
//! - Right (~28%): Queue, Volume mute toggle, and slim 104px volume slider.

use crate::app::Message;
use crate::artwork::ArtworkView;
use crate::canvas_widgets::{
    animated_heart_icon, transport_active_dot, transport_play_disc, transport_repeat_icon,
    transport_shuffle_icon, transport_skip_icon, WaveformScrubber,
};
use crate::effects::{cover_glow_ring, player_glow_overlay, visualizer_bars_widget, VisualizerState};
use crate::icons;
use crate::models::{format_duration, truncate_ellipsis};
use crate::motion::{MotionState};
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI, FONT_UI_SEMIBOLD};
use crate::views::common::{alt_badge, artwork_box};
use iced::widget::{button, column, container, row, slider, space, stack, text, tooltip};
use iced::{Alignment, Element, Length, Padding};
use sc_audio::{PlayerSnapshot, PlayerState, RepeatMode};
use sc_core::VisualizerMode;
use std::time::Duration;

const TRANSPORT_SLOT_H: f32 = 42.0;
const TRANSPORT_SIDE_W: f32 = 34.0;
const TRANSPORT_PLAY_W: f32 = 42.0;
const TRANSPORT_BTN_BOX: f32 = 28.0;
const TRANSPORT_GAP: f32 = 10.0;

/// Renders the 3-zone seamless bottom player dock separated by a single top hairline.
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
    _is_drm_blocked: bool,
    queue_open: bool,
    eq_enabled: bool,
    eq_popover_open: bool,
    active_author_id: Option<u64>,
    volume: f32,
    muted: bool,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let is_playing = snapshot.state == PlayerState::Playing;
    let is_buffering = snapshot.state == PlayerState::Buffering;
    let (viz_bass, viz_mid, viz_high, viz_peak) = visualizer.glow_energies();

    // ── Left Zone (~28%): Cover + stacked Title/Artist + Heart & + ──
    let (title_str, artist_str, art_url, track_id_opt) = match &snapshot.track {
        Some(t) => (
            t.title.as_str(),
            t.artist.as_str(),
            t.artwork_url.as_deref(),
            Some(t.id),
        ),
        None => ("Nothing playing", "Select a track", None, None),
    };

    let short_title = truncate_ellipsis(title_str, 22);
    let short_artist = truncate_ellipsis(artist_str, 22);

    let title_elem: Element<'a, Message> = if let Some(tid) = track_id_opt {
        let base_title = button(
            text(short_title)
                .size(11.5)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_primary)
                .wrapping(text::Wrapping::None),
        )
        .padding(0)
        .on_press(Message::OpenTrackDetail(tid))
        .style(theme::ghost_button(pal, 4.0));
        if snapshot.is_alt_source {
            row![
                base_title,
                alt_badge(snapshot.alt_label.as_deref().unwrap_or("ALT"), pal),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        } else {
            base_title.into()
        }
    } else {
        text(short_title)
            .size(11.5)
            .font(FONT_UI_SEMIBOLD)
            .color(pal.text_secondary)
            .wrapping(text::Wrapping::None)
            .into()
    };

    let artist_elem: Element<'a, Message> = match active_author_id {
        Some(uid) => button(
            text(short_artist)
                .size(10.5)
                .color(pal.text_secondary)
                .wrapping(text::Wrapping::None),
        )
        .padding(0)
        .on_press(Message::OpenProfile(uid))
        .style(theme::ghost_button(pal, 4.0))
        .into(),
        None => text(short_artist)
            .size(10.5)
            .color(pal.text_muted)
            .wrapping(text::Wrapping::None)
            .into(),
    };

    let (like_scale, like_ring) = track_id_opt
        .map(|id| motion.like_pop_state(id))
        .unwrap_or((1.0, None));
    let like_btn: Element<'a, Message> = {
        let btn = button(animated_heart_icon(
            27.0,
            15.0,
            is_liked,
            pal.text_muted,
            pal.accent_gradient,
            like_scale,
            like_ring,
        ))
        .padding(0)
        .style(theme::ghost_button(pal, 6.0));
        match track_id_opt {
            Some(id) => btn.on_press(Message::ToggleLike(id)).into(),
            None => btn.into(),
        }
    };

    // Match TrackRow's exact integer 15.0px icon + padding(6) pattern so `+` renders crisply at all DPIs.
    let add_btn: Element<'a, Message> = {
        let btn = button(icons::plus(15.0, pal.text_secondary))
            .padding(6)
            .style(theme::ghost_button(pal, 6.0));
        match track_id_opt {
            Some(id) => tooltip(
                btn.on_press(Message::OpenAddToPlaylist(id)),
                container(text("Add to playlist").size(11.5).font(FONT_UI).color(pal.text_primary))
                    .padding([5, 9])
                    .style(move |_| theme::tooltip_surface(pal)),
                tooltip::Position::Top,
            )
            .into(),
            None => btn.into(),
        }
    };

    let cover_art = artwork_box(artwork, art_url, 50.0, 7.0, pal);
    let cover_elem: Element<'a, Message> = if visualizer_mode == VisualizerMode::PlayerGlow
        && is_playing
        && viz_peak > 0.005
    {
        container(stack![
            cover_glow_ring(viz_peak, pal.accent_gradient, 56.0),
            container(cover_art)
                .width(Length::Fixed(56.0))
                .height(Length::Fixed(56.0))
                .center_x(Length::Fixed(56.0))
                .center_y(Length::Fixed(56.0)),
        ])
        .width(Length::Fixed(56.0))
        .height(Length::Fixed(56.0))
        .into()
    } else {
        cover_art
    };

    let left_zone = container(
        row![
            cover_elem,
            container(
                column![title_elem, artist_elem]
                    .spacing(3)
                    .align_x(Alignment::Start),
            )
            .width(Length::Fill)
            .clip(true),
            row![like_btn, add_btn].spacing(2).align_y(Alignment::Center),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Length::FillPortion(28))
    .clip(true);

    // ── Center Zone (~44%): Transport row above 00:00 — 24px Waveform — 00:00 ──
    let shuffle_tint = motion.shuffle_tint.value();
    let repeat_tint = motion.repeat_tint.value();
    let morph = motion.play_morph.value().clamp(0.0, 1.0);

    // Every transport slot uses identical 42px height with icons centered at y = 21.0.
    // Active indicator dots overlay in the bottom margin so they never shift icon centers.
    let side_toggle_slot = |icon: Element<'a, Message>, dot_alpha: f32, msg: Message| {
        let centered_btn = container(
            button(
                container(icon)
                    .width(Length::Fixed(TRANSPORT_BTN_BOX))
                    .height(Length::Fixed(TRANSPORT_BTN_BOX))
                    .center_x(Length::Fixed(TRANSPORT_BTN_BOX))
                    .center_y(Length::Fixed(TRANSPORT_BTN_BOX)),
            )
            .width(Length::Fixed(TRANSPORT_BTN_BOX))
            .height(Length::Fixed(TRANSPORT_BTN_BOX))
            .padding(0)
            .on_press(msg)
            .style(theme::ghost_button(pal, 999.0)),
        )
        .width(Length::Fixed(TRANSPORT_SIDE_W))
        .height(Length::Fixed(TRANSPORT_SLOT_H))
        .center_x(Length::Fixed(TRANSPORT_SIDE_W))
        .center_y(Length::Fixed(TRANSPORT_SLOT_H));

        let dot_overlay = container(transport_active_dot(4.0, dot_alpha, pal.accent_gradient))
            .width(Length::Fixed(TRANSPORT_SIDE_W))
            .height(Length::Fixed(TRANSPORT_SLOT_H))
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 2.0,
                left: 0.0,
            });

        container(stack![centered_btn, dot_overlay])
            .width(Length::Fixed(TRANSPORT_SIDE_W))
            .height(Length::Fixed(TRANSPORT_SLOT_H))
    };

    let skip_slot = |is_next: bool, msg: Message| {
        container(
            button(
                container(transport_skip_icon(16.0, is_next, pal.text_primary))
                    .width(Length::Fixed(TRANSPORT_BTN_BOX))
                    .height(Length::Fixed(TRANSPORT_BTN_BOX))
                    .center_x(Length::Fixed(TRANSPORT_BTN_BOX))
                    .center_y(Length::Fixed(TRANSPORT_BTN_BOX)),
            )
            .width(Length::Fixed(TRANSPORT_BTN_BOX))
            .height(Length::Fixed(TRANSPORT_BTN_BOX))
            .padding(0)
            .on_press(msg)
            .style(theme::ghost_button(pal, 999.0)),
        )
        .width(Length::Fixed(TRANSPORT_SIDE_W))
        .height(Length::Fixed(TRANSPORT_SLOT_H))
        .center_x(Length::Fixed(TRANSPORT_SIDE_W))
        .center_y(Length::Fixed(TRANSPORT_SLOT_H))
    };

    let play_slot = button(transport_play_disc(
        TRANSPORT_PLAY_W,
        34.0,
        is_buffering,
        morph,
        motion.play_pulse.value(),
        pal.accent_gradient,
    ))
    .width(Length::Fixed(TRANSPORT_PLAY_W))
    .height(Length::Fixed(TRANSPORT_SLOT_H))
    .padding(0)
    .on_press(Message::TogglePlayPause)
    .style(theme::transparent_circle_button());

    let transport = row![
        side_toggle_slot(
            transport_shuffle_icon(16.0, pal.text_secondary, pal.accent_gradient, shuffle_tint),
            shuffle_tint,
            Message::ToggleShuffle,
        ),
        skip_slot(false, Message::PrevTrack),
        play_slot,
        skip_slot(true, Message::NextTrack),
        side_toggle_slot(
            transport_repeat_icon(
                16.0,
                snapshot.repeat == RepeatMode::One,
                pal.text_secondary,
                pal.accent_gradient,
                repeat_tint,
            ),
            repeat_tint,
            Message::CycleRepeat,
        ),
    ]
    .spacing(TRANSPORT_GAP)
    .align_y(Alignment::Center);

    let progress = if snapshot.duration.is_zero() {
        0.0
    } else {
        (snapshot.position.as_secs_f32() / snapshot.duration.as_secs_f32()).clamp(0.0, 1.0)
    };

    let reveal = motion.dock_waveform_reveal.value();
    let scrubber_row = row![
        text(format_duration(snapshot.position))
            .size(10)
            .font(FONT_MONO)
            .color(pal.text_muted),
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
        .view(24.0),
        text(format_duration(if snapshot.duration.is_zero() {
            Duration::ZERO
        } else {
            snapshot.duration
        }))
        .size(10)
        .font(FONT_MONO)
        .color(pal.text_muted),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let center_zone = container(
        column![transport, scrubber_row]
            .spacing(3)
            .align_x(Alignment::Center)
            .width(Length::Fill),
    )
    .width(Length::FillPortion(44))
    .center_y(Length::Fill);

    // ── Right Zone (~28%): EQ + Queue + Volume + 104px slider ──
    let eq_dot_alpha = if eq_enabled { 1.0 } else { 0.0 };
    let eq_btn_inner = container(
        button(icons::equalizer(
            15.0,
            if eq_popover_open || eq_enabled {
                pal.accent_text
            } else {
                pal.text_secondary
            },
        ))
        .padding(6)
        .on_press(Message::ToggleEqPopover)
        .style(theme::ghost_button(pal, 6.0)),
    )
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(32.0))
    .center_x(Length::Fixed(28.0))
    .center_y(Length::Fixed(32.0));
    let eq_dot_overlay = container(transport_active_dot(4.0, eq_dot_alpha, pal.accent_gradient))
        .width(Length::Fixed(28.0))
        .height(Length::Fixed(32.0))
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Bottom);
    let eq_btn = tooltip(
        container(stack![eq_btn_inner, eq_dot_overlay])
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(32.0)),
        container(
            text("Equalizer (E)")
                .size(11.5)
                .font(FONT_UI)
                .color(pal.text_primary),
        )
        .padding([5, 9])
        .style(move |_| theme::tooltip_surface(pal)),
        tooltip::Position::Top,
    );

    let queue_btn = tooltip(
        button(icons::queue(
            15.0,
            if queue_open {
                pal.accent
            } else {
                pal.text_secondary
            },
        ))
        .padding(6)
        .on_press(Message::ToggleQueueDrawer)
        .style(theme::ghost_button(pal, 6.0)),
        container(text("Queue").size(11.5).font(FONT_UI).color(pal.text_primary))
            .padding([5, 9])
            .style(move |_| theme::tooltip_surface(pal)),
        tooltip::Position::Top,
    );

    let effective_vol = if muted { 0.0 } else { volume.clamp(0.0, 1.0) };
    let vol_controls = row![
        button(icons::volume(
            15.0,
            muted || volume <= 0.001,
            pal.text_secondary,
        ))
        .padding(6)
        .on_press(Message::ToggleMute)
        .style(theme::ghost_button(pal, 6.0)),
        container(
            slider(0.0..=1.0, effective_vol, Message::VolumeChanged)
                .step(0.01_f32)
                .width(Length::Fixed(104.0))
                .style(theme::volume_slider_style(pal)),
        )
        .padding([0, 6]),
    ]
    .spacing(2)
    .align_y(Alignment::Center);

    let mut right_items = row![space::horizontal()]
        .spacing(8)
        .align_y(Alignment::Center);
    if visualizer_mode == VisualizerMode::MinimalBars {
        right_items = right_items.push(
            container(visualizer_bars_widget(
                visualizer.bands(),
                pal.accent_gradient,
                is_playing,
                84.0,
                22.0,
            ))
            .padding([0, 4]),
        );
    }
    right_items = right_items.push(eq_btn).push(queue_btn).push(vol_controls);

    let right_zone = container(right_items)
        .width(Length::FillPortion(28))
        .center_y(Length::Fill);

    let dock_row = container(
        row![left_zone, center_zone, right_zone]
            .spacing(20)
            .padding([0, 18])
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(83.0))
    .center_y(Length::Fixed(83.0));

    let dock_body: Element<'a, Message> = if visualizer_mode == VisualizerMode::PlayerGlow
        && is_playing
        && viz_peak > 0.005
    {
        container(stack![
            player_glow_overlay(viz_bass, viz_mid, viz_high, pal.accent_gradient, 83.0),
            dock_row,
        ])
        .width(Length::Fill)
        .height(Length::Fixed(83.0))
        .clip(true)
        .style(move |_| theme::floating_panel(pal))
        .into()
    } else {
        dock_row
            .clip(true)
            .style(move |_| theme::floating_panel(pal))
            .into()
    };

    column![
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(move |_| theme::hairline_style(pal)),
        dock_body,
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_slots_are_vertically_aligned_and_horizontally_symmetric() {
        let centers_x = [
            TRANSPORT_SIDE_W * 0.5,
            TRANSPORT_SIDE_W + TRANSPORT_GAP + TRANSPORT_SIDE_W * 0.5,
            2.0 * (TRANSPORT_SIDE_W + TRANSPORT_GAP) + TRANSPORT_PLAY_W * 0.5,
            2.0 * (TRANSPORT_SIDE_W + TRANSPORT_GAP) + TRANSPORT_PLAY_W + TRANSPORT_GAP + TRANSPORT_SIDE_W * 0.5,
            2.0 * (TRANSPORT_SIDE_W + TRANSPORT_GAP)
                + TRANSPORT_PLAY_W
                + 2.0 * TRANSPORT_GAP
                + TRANSPORT_SIDE_W
                + TRANSPORT_SIDE_W * 0.5,
        ];
        let play_cx = centers_x[2];
        assert!(((play_cx - centers_x[1]) - (centers_x[3] - play_cx)).abs() < 1e-4);
        assert!(((play_cx - centers_x[0]) - (centers_x[4] - play_cx)).abs() < 1e-4);
        // Active dot sits cleanly below the centered 28px button inside the 42px slot without overlap.
        let btn_bottom = (TRANSPORT_SLOT_H + TRANSPORT_BTN_BOX) * 0.5;
        let dot_top = TRANSPORT_SLOT_H - 2.0 - 4.0;
        assert!(dot_top >= btn_bottom);
    }
}
