//! Track Detail view with hero metadata, clickable tags, interactive waveform comment pins,
//! comment composer, and clickable `@ m:ss` comment timestamps.

use crate::app::Message;
use crate::artwork::ArtworkView;
use crate::canvas_widgets::{
    ambient_glow_layer, animated_heart_icon, WaveformPin, WaveformScrubber,
};
use crate::icons;
use crate::models::{format_count, format_duration, UiTrackDetail};
use crate::motion::{MotionState};
use crate::theme::{
    self, AppPalette, FONT_MONO, FONT_UI_BOLD, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD, STATUS_ERR,
    STATUS_WARN,
};
use crate::views::common::{artwork_box, stage_scrollable};
use iced::widget::image::Handle as ImageHandle;
use iced::widget::{
    button, column, container, row, space, text, text_input, tooltip,
};
use iced::{Alignment, Border, Color, Element, Length};
use sc_core::StreamUnavailableReason;
use std::time::Duration;

const MAX_WAVEFORM_PINS: usize = 120;

/// Renders the opened track detail screen.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn view<'a>(
    detail: Option<&'a UiTrackDetail>,
    waveform: &'a [f32],
    visual_level: f32,
    loading: bool,
    error: Option<&'a str>,
    is_liked: bool,
    unavailable_reason: Option<StreamUnavailableReason>,
    is_active_track: bool,
    is_playing: bool,
    current_position: Duration,
    comment_draft: &'a str,
    comment_attach_time: bool,
    comment_posting: bool,
    comment_error: Option<&'a str>,
    signed_in: bool,
    artwork: ArtworkView<'a>,
    glow: (&ImageHandle, Option<&ImageHandle>),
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
        .spacing(18)
        .padding(iced::Padding {
            top: 20.0,
            right: 24.0,
            bottom: 40.0,
            left: 24.0,
        })
        .width(Length::Fill);

    if loading && detail.is_none() {
        body = body.push(
            text("Loading track details...")
                .size(13)
                .color(pal.text_secondary),
        );
    } else if let Some(err) = error
        && detail.is_none()
    {
        body = body.push(
            column![
                text("Could not load track")
                    .size(16)
                    .font(FONT_UI_SEMIBOLD)
                    .color(pal.text_primary),
                text(err).size(12.5).color(pal.text_secondary),
            ]
            .spacing(6),
        );
    } else if let Some(d) = detail {
        let track = &d.track;
        let duration = Duration::from_millis(track.duration_ms);
        let progress = if is_active_track && !duration.is_zero() {
            (current_position.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let play_icon = if is_active_track && is_playing {
            icons::pause(15.0, pal.on_accent)
        } else {
            icons::play(15.0, pal.on_accent)
        };
        let play_label = if is_active_track && is_playing {
            "Pause"
        } else {
            "Play"
        };
        let play_msg = if is_active_track {
            Message::TogglePlayPause
        } else {
            Message::PlayTracks {
                tracks: vec![track.clone()],
                start_index: 0,
            }
        };

        let artist_elem: Element<'a, Message> = match track.author_id {
            Some(uid) => button(
                row![
                    artwork_box(artwork, d.author_avatar_url.as_deref(), 22.0, 999.0, pal),
                    text(&track.artist)
                        .size(13.5)
                        .font(FONT_UI_MEDIUM)
                        .color(pal.text_primary),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .padding([3, 6])
            .on_press(Message::OpenProfile(uid))
            .style(theme::ghost_button(pal, 8.0))
            .into(),
            None => text(&track.artist)
                .size(13.5)
                .font(FONT_UI_MEDIUM)
                .color(pal.text_secondary)
                .into(),
        };

        let (like_scale, like_ring) = motion.like_pop_state(track.id);
        let mut action_row = row![
            button(
                row![play_icon, text(play_label).size(13).font(FONT_UI_MEDIUM)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([8, 22])
            .on_press(play_msg)
            .style(theme::accent_button(pal, 999.0)),
            button(
                row![
                    animated_heart_icon(
                        22.0,
                        15.0,
                        is_liked,
                        pal.text_primary,
                        pal.accent_gradient,
                        like_scale,
                        like_ring,
                    ),
                    text(if is_liked { "Liked" } else { "Like" })
                        .size(12.5)
                        .font(FONT_UI_MEDIUM),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([4, 14])
            .on_press(Message::ToggleLike(track.id))
            .style(theme::ghost_button(pal, 999.0)),
            button(
                row![
                    icons::plus(14.0, pal.text_primary),
                    text("Add to playlist").size(12.5).font(FONT_UI_MEDIUM),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .on_press(Message::OpenAddToPlaylist(track.id))
            .style(theme::ghost_button(pal, 999.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if let Some(ref url) = track.permalink_url {
            action_row = action_row.push(tooltip(
                button(icons::external_link(15.0, pal.text_secondary))
                    .padding(8)
                    .on_press(Message::OpenExternalUrl(url.clone()))
                    .style(theme::ghost_button(pal, 999.0)),
                container(text("Open in browser").size(11.5).color(pal.text_primary))
                    .padding([5, 9])
                    .style(move |_| theme::tooltip_surface(pal)),
                tooltip::Position::Top,
            ));
        }

        let mut title_row = row![
            text(&track.title)
                .size(22)
                .font(FONT_UI_BOLD)
                .color(pal.text_primary),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if let Some(reason_kind) = unavailable_reason
            && let Some(badge) = reason_kind.badge_label()
        {
            title_row = title_row.push(
                container(
                    row![
                        icons::lock(10.5, pal.text_muted),
                        text(badge).size(10).font(FONT_MONO).color(pal.text_muted),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([2, 8])
                .style(move |_| theme::pill_surface(pal, pal.border_strong, Color::TRANSPARENT)),
            );
        }

        let stats_text = {
            let mut parts = vec![
                format!("{} plays", format_count(d.playback_count)),
                format!("{} likes", format_count(d.likes_count)),
                format!("{} reposts", format_count(d.reposts_count)),
                format!("{} comments", format_count(d.comment_count)),
            ];
            if let Some(ref date) = d.release_date {
                parts.push(date.clone());
            }
            parts.join("  ·  ")
        };

        let hero = row![
            artwork_box(artwork, track.artwork_url.as_deref(), 190.0, 14.0, pal),
            column![
                title_row,
                artist_elem,
                text(stats_text)
                    .size(12)
                    .font(FONT_MONO)
                    .color(pal.text_secondary),
                space::vertical().height(Length::Fixed(6.0)),
                action_row,
            ]
            .spacing(10)
            .width(Length::Fill),
        ]
        .spacing(22)
        .align_y(Alignment::Center);

        body = body.push(hero);

        if let Some(reason_kind) = unavailable_reason {
            let note = match reason_kind {
                StreamUnavailableReason::RegionBlocked => {
                    "Not available in your region — try enabling or switching proxy region in Settings."
                }
                StreamUnavailableReason::GoPlusPreviewOnly => {
                    "This track requires a SoundCloud Go+ subscription."
                }
                StreamUnavailableReason::WidevineDrm => {
                    "Protected by Widevine DRM (not supported in native Rust player)."
                }
                StreamUnavailableReason::Unavailable => "This track stream is currently unavailable.",
            };
            body = body.push(
                container(
                    row![
                        icons::lock(12.5, STATUS_WARN),
                        text(note).size(11.5).color(pal.text_secondary),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([9, 13])
                .width(Length::Fill)
                .style(move |_| theme::card_style(pal, false)),
            );
        }

        let pins: Vec<WaveformPin> = d
            .comments
            .iter()
            .filter_map(|c| {
                let ts = c.timestamp_ms?;
                Some(WaveformPin {
                    timestamp_ms: ts,
                    label: c.author_username.clone(),
                })
            })
            .take(MAX_WAVEFORM_PINS)
            .collect();

        let wf_card = container(
            column![
                row![
                    text(format_duration(if is_active_track {
                        current_position
                    } else {
                        Duration::ZERO
                    }))
                    .size(11)
                    .font(FONT_MONO)
                    .color(pal.text_secondary),
                    space::horizontal(),
                    text(format_duration(duration))
                        .size(11)
                        .font(FONT_MONO)
                        .color(pal.text_muted),
                ],
                WaveformScrubber::new(waveform,
                    if is_active_track { motion.visual_progress(progress) } else { progress },
                    duration, pal, |position, dragged, hovered| Message::Scrub { position, detail: true, dragged, hovered })
                    .with_pins(pins)
                    .with_energy(
                        if is_active_track && is_playing {
                            visual_level
                        } else {
                            0.0
                        },
                        is_active_track && is_playing,
                    )
                    .with_motion(
                        motion.detail_waveform_reveal.value(),
                        motion.detail_waveform_hover.value(),
                        motion.playhead_phase,
                        |hovered| Message::WaveformHoverChanged {
                            is_detail: true,
                            hovered,
                        },
                    )
                    .view(68.0),
            ]
            .spacing(4),
        )
        .padding([12, 16])
        .width(Length::Fill)
        .style(move |_| theme::card_style(pal, false));
        body = body.push(wf_card);

        if !d.tags.is_empty() {
            let tag_pills: Vec<Element<'a, Message>> = d
                .tags
                .iter()
                .map(|tag| {
                    button(
                        text(format!("#{tag}"))
                            .size(11.5)
                            .font(FONT_MONO)
                            .color(pal.text_secondary),
                    )
                    .padding([4, 10])
                    .on_press(Message::SearchTag(tag.clone()))
                    .style(move |_, status| {
                        let hovered =
                            matches!(status, button::Status::Hovered | button::Status::Pressed);
                        button::Style {
                            background: Some(
                                if hovered {
                                    pal.surface_hover
                                } else {
                                    pal.panel
                                }
                                .into(),
                            ),
                            border: Border {
                                color: if hovered {
                                    pal.border_strong
                                } else {
                                    pal.border
                                },
                                width: 1.0,
                                radius: 999.0.into(),
                            },
                            text_color: pal.text_primary,
                            ..Default::default()
                        }
                    })
                    .into()
                })
                .collect();
            body = body.push(iced::widget::Row::with_children(tag_pills).spacing(6).wrap());
        }

        if !d.description.is_empty() {
            body = body.push(
                container(
                    text(&d.description)
                        .size(13)
                        .color(pal.text_secondary),
                )
                .padding([12, 14])
                .width(Length::Fill)
                .style(move |_| theme::card_style(pal, false)),
            );
        }

        let attach_label = if is_active_track {
            format!("@ {}", format_duration(current_position))
        } else {
            "@ 00:00".to_string()
        };

        let mut post_btn = button(
            text(if comment_posting { "Posting..." } else { "Post" })
                .size(12.5)
                .font(FONT_UI_MEDIUM),
        )
        .padding([8, 18])
        .style(theme::accent_button(pal, 999.0));
        if !comment_posting {
            post_btn = post_btn.on_press(Message::SubmitComment);
        }

        let composer: Element<'a, Message> = if signed_in {
            let mut comp_col = column![
                row![
                    text_input("Write a comment...", comment_draft)
                        .size(13)
                        .padding([9, 12])
                        .width(Length::Fill)
                        .on_input(Message::CommentDraftChanged)
                        .on_submit(Message::SubmitComment)
                        .style(theme::field_input_style(pal)),
                    button(
                        row![
                            icons::comment(13.0, if comment_attach_time { pal.accent } else { pal.text_secondary }),
                            text(attach_label).size(11.5).font(FONT_MONO),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .on_press(Message::ToggleCommentAttachTime)
                    .style(theme::tab_button(pal, comment_attach_time)),
                    post_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(6);
            if let Some(err) = comment_error {
                comp_col = comp_col.push(text(err).size(12).color(STATUS_ERR));
            }
            comp_col.into()
        } else {
            container(
                row![
                    text("Sign in to post comments on this track.")
                        .size(12.5)
                        .color(pal.text_secondary),
                    space::horizontal(),
                    button(text("Sign in").size(12).font(FONT_UI_MEDIUM))
                        .padding([6, 14])
                        .on_press(Message::OpenSignIn)
                        .style(theme::accent_button(pal, 999.0)),
                ]
                .align_y(Alignment::Center),
            )
            .padding([10, 14])
            .width(Length::Fill)
            .style(move |_| theme::card_style(pal, false))
            .into()
        };

        body = body.push(
            column![
                text(format!("Comments ({})", d.comments.len()))
                    .size(14.5)
                    .font(FONT_UI_SEMIBOLD)
                    .color(pal.text_primary),
                composer,
            ]
            .spacing(10),
        );

        if d.comments.is_empty() {
            body = body.push(
                text("No comments yet.")
                    .size(12.5)
                    .color(pal.text_muted),
            );
        } else {
            let mut list = column![].spacing(8);
            for comment in &d.comments {
                let author_elem: Element<'a, Message> = match comment.author_id {
                    Some(uid) => button(
                        text(&comment.author_username)
                            .size(12.5)
                            .font(FONT_UI_SEMIBOLD)
                            .color(pal.text_primary),
                    )
                    .padding(0)
                    .on_press(Message::OpenProfile(uid))
                    .style(theme::ghost_button(pal, 4.0))
                    .into(),
                    None => text(&comment.author_username)
                        .size(12.5)
                        .font(FONT_UI_SEMIBOLD)
                        .color(pal.text_primary)
                        .into(),
                };

                let mut meta_row = row![author_elem].spacing(8).align_y(Alignment::Center);
                if let Some(ts_ms) = comment.timestamp_ms {
                    let target = Duration::from_millis(ts_ms);
                    meta_row = meta_row.push(
                        button(
                            text(format!("@ {}", format_duration(target)))
                                .size(11)
                                .font(FONT_MONO)
                                .color(pal.accent_text),
                        )
                        .padding([2, 7])
                        .on_press(Message::SeekOrPlayTrackAt {
                            track: track.clone(),
                            position: target,
                        })
                        .style(move |_, status| {
                            let hovered = matches!(
                                status,
                                button::Status::Hovered | button::Status::Pressed
                            );
                            button::Style {
                                background: Some(
                                    if hovered {
                                        pal.accent_gradient.soft_wash(0.24)
                                    } else {
                                        pal.accent_soft
                                    }
                                    .into(),
                                ),
                                border: Border {
                                    color: pal.accent_gradient.soft_wash(0.35),
                                    width: 1.0,
                                    radius: 999.0.into(),
                                },
                                text_color: pal.accent_text,
                                ..Default::default()
                            }
                        }),
                    );
                }
                if let Some(ref date) = comment.created_at {
                    meta_row = meta_row.push(space::horizontal());
                    meta_row = meta_row.push(
                        text(date)
                            .size(11)
                            .font(FONT_MONO)
                            .color(pal.text_muted),
                    );
                }

                list = list.push(
                    container(
                        row![
                            artwork_box(artwork, comment.author_avatar_url.as_deref(), 32.0, 999.0, pal),
                            column![
                                meta_row,
                                text(&comment.body).size(12.5).color(pal.text_secondary),
                            ]
                            .spacing(3)
                            .width(Length::Fill),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Start),
                    )
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(move |_| theme::card_style(pal, false)),
                );
            }
            body = body.push(list);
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
