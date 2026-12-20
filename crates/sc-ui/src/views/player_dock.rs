//! 3-zone 84px minimalist bottom player dock:
//! - Left (~28%): 50x50 rounded cover + 2-line Title/Artist + Like & Add.
//! - Center (~44%): Transport row above full-width `00:00 — 22px WaveformScrubber — 00:00`.
//! - Right (~28%): Queue, Volume mute toggle, and slim 104px volume slider.

use crate::app::Message;
use crate::artwork::ArtworkStore;
use crate::canvas_widgets::{animated_heart_icon, dock_play_pulse, WaveformScrubber};
use crate::icons;
use crate::models::{format_duration, truncate_ellipsis};
use crate::motion::{lerp_color, waveform_reveal_scale, MotionState};
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI, FONT_UI_SEMIBOLD};
use crate::views::common::{alt_badge, artwork_box};
use iced::widget::{button, column, container, row, slider, space, stack, text, tooltip};
use iced::{Alignment, Border, Color, Element, Length};
use sc_audio::{PlayerSnapshot, PlayerState, RepeatMode};
use std::time::Duration;

/// Renders the 3-zone seamless bottom player dock separated by a single top hairline.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    snapshot: &'a PlayerSnapshot,
    waveform: &'a [f32],
    visual_level: f32,
    artwork: &'a ArtworkStore,
    is_liked: bool,
    _is_drm_blocked: bool,
    queue_open: bool,
    active_author_id: Option<u64>,
    volume: f32,
    muted: bool,
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let is_playing = snapshot.state == PlayerState::Playing;
    let is_buffering = snapshot.state == PlayerState::Buffering;
    let dark_glyph = Color::from_rgb(0x0e as f32 / 255.0, 0x0e as f32 / 255.0, 0x11 as f32 / 255.0);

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
            if is_liked { pal.accent } else { pal.text_muted },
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

    let left_zone = container(
        row![
            artwork_box(artwork, art_url, 50.0, 7.0, pal),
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
    let shuffle_color = lerp_color(pal.text_secondary, pal.accent, shuffle_tint);
    let repeat_color = lerp_color(pal.text_secondary, pal.accent, repeat_tint);

    let active_dot = |alpha: f32| {
        let a = alpha.clamp(0.0, 1.0);
        container(space::horizontal().width(Length::Fixed(3.0)))
            .width(Length::Fixed(3.0))
            .height(Length::Fixed(3.0))
            .style(move |_| container::Style {
                background: (a > 0.01).then_some(
                    Color::from_rgba(pal.accent.r, pal.accent.g, pal.accent.b, a).into(),
                ),
                border: Border {
                    radius: 999.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
    };

    let morph = motion.play_morph.value().clamp(0.0, 1.0);
    let play_glyph: Element<'a, Message> = if is_buffering {
        text("...").size(11).font(FONT_MONO).color(dark_glyph).into()
    } else if morph <= 0.005 {
        icons::play(15.0, dark_glyph).into()
    } else if morph >= 0.995 {
        icons::pause(15.0, dark_glyph).into()
    } else {
        stack![
            icons::play(15.0, dark_glyph).opacity(1.0 - morph),
            icons::pause(15.0, dark_glyph).opacity(morph),
        ]
        .into()
    };

    let repeat_icon: Element<'a, Message> = match snapshot.repeat {
        RepeatMode::One => row![
            icons::repeat(14.0, repeat_color),
            text("1").size(8.5).font(FONT_MONO).color(pal.accent),
        ]
        .spacing(1)
        .align_y(Alignment::Center)
        .into(),
        _ => icons::repeat(14.0, repeat_color).into(),
    };

    let play_btn_disc = button(
        container(play_glyph)
            .width(Length::Fixed(34.0))
            .height(Length::Fixed(34.0))
            .center_x(Length::Fixed(34.0))
            .center_y(Length::Fixed(34.0)),
    )
    .width(Length::Fixed(34.0))
    .height(Length::Fixed(34.0))
    .padding(0)
    .on_press(Message::TogglePlayPause)
    .style(theme::white_play_button(999.0));

    let play_btn_with_pulse = container(stack![
        dock_play_pulse(42.0, motion.play_pulse.value(), pal.accent),
        container(play_btn_disc)
            .width(Length::Fixed(42.0))
            .height(Length::Fixed(42.0))
            .center_x(Length::Fixed(42.0))
            .center_y(Length::Fixed(42.0)),
    ])
    .width(Length::Fixed(42.0))
    .height(Length::Fixed(42.0));

    let transport = row![
        column![
            button(icons::shuffle(14.0, shuffle_color))
                .padding([4, 6])
                .on_press(Message::ToggleShuffle)
                .style(theme::ghost_button(pal, 6.0)),
            active_dot(shuffle_tint),
        ]
        .spacing(1)
        .align_x(Alignment::Center),
        button(icons::prev(15.0, pal.text_primary))
            .padding(5)
            .on_press(Message::PrevTrack)
            .style(theme::ghost_button(pal, 999.0)),
        play_btn_with_pulse,
        button(icons::next(15.0, pal.text_primary))
            .padding(5)
            .on_press(Message::NextTrack)
            .style(theme::ghost_button(pal, 999.0)),
        column![
            button(repeat_icon)
                .padding([4, 6])
                .on_press(Message::CycleRepeat)
                .style(theme::ghost_button(pal, 6.0)),
            active_dot(repeat_tint),
        ]
        .spacing(1)
        .align_x(Alignment::Center),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let progress = if snapshot.duration.is_zero() {
        0.0
    } else {
        (snapshot.position.as_secs_f32() / snapshot.duration.as_secs_f32()).clamp(0.0, 1.0)
    };

    let reveal = waveform_reveal_scale(motion.dock_waveform_reveal.value());
    let scrubber_row = row![
        text(format_duration(snapshot.position))
            .size(10)
            .font(FONT_MONO)
            .color(pal.text_muted),
        WaveformScrubber::new(
            waveform,
            progress,
            snapshot.duration,
            pal,
            Message::SeekRequested,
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

    // ── Right Zone (~28%): Queue + Volume + 104px slider ──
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

    let right_zone = container(
        row![space::horizontal(), queue_btn, vol_controls]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .width(Length::FillPortion(28))
    .center_y(Length::Fill);

    column![
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(move |_| theme::hairline_style(pal)),
        container(
            row![left_zone, center_zone, right_zone]
                .spacing(20)
                .padding([0, 18])
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(83.0))
        .center_y(Length::Fixed(83.0))
        .clip(true)
        .style(move |_| theme::floating_panel(pal)),
    ]
    .into()
}
