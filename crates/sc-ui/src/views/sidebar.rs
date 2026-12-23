//! Seamless 216px minimalist left navigation rail with neutral tonal active pills,
//! `LIBRARY` section eyebrow, and scrollable `YOUR PLAYLISTS` quick-access list.

use crate::app::{Message, NavRoute};
use crate::canvas_widgets::gliding_pill_backdrop;
use crate::icons;
use crate::models::{truncate_ellipsis, UiPlaylist};
use crate::motion::{lerp_color, MotionState, SidebarPillTarget};
use crate::theme::{self, AppPalette, FONT_MONO, FONT_UI_MEDIUM, FONT_UI_SEMIBOLD};
use iced::widget::{button, column, container, row, scrollable, space, stack, text};
use iced::{Alignment, Color, Element, Length, Padding};

/// Fixed row height for primary navigation links (`Home`, `Feed`, `Likes`, `Playlists`).
pub const NAV_ROW_H: f32 = 34.0;
/// Fixed row height for `YOUR PLAYLISTS` entries.
pub const PLAYLIST_ROW_H: f32 = 30.0;

/// Exact Y offset (px) of top-nav item `idx` inside the stacked top navigation container.
#[must_use]
pub const fn top_nav_pill_y(idx: usize) -> f32 {
    match idx {
        0 => 0.0,   // Home
        1 => 36.0,  // Feed
        2 => 104.0, // Likes (34 + 2 + 34 + 16 + 14 + 4)
        _ => 140.0, // Playlists
    }
}

/// Exact Y offset (px) of quick-access playlist `idx` inside the stacked playlists container.
#[must_use]
pub const fn playlist_pill_y(idx: usize) -> f32 {
    idx as f32 * (PLAYLIST_ROW_H + 1.0)
}

/// Maps `active` route and sidebar playlists list to the corresponding gliding pill target.
#[must_use]
pub fn pill_target_for_route(route: &NavRoute, playlists: &[UiPlaylist]) -> SidebarPillTarget {
    match route {
        NavRoute::Home => SidebarPillTarget::TopNav(0),
        NavRoute::Feed => SidebarPillTarget::TopNav(1),
        NavRoute::Library | NavRoute::Likes => SidebarPillTarget::TopNav(2),
        NavRoute::Playlists => SidebarPillTarget::TopNav(3),
        NavRoute::PlaylistDetail(id) => playlists
            .iter()
            .position(|p| p.id_or_urn == *id)
            .map_or(SidebarPillTarget::None, SidebarPillTarget::Playlist),
        NavRoute::Search | NavRoute::TrackDetail(_) | NavRoute::Profile(_) => SidebarPillTarget::None,
    }
}

/// Renders the seamless 216px left navigation rail with a gliding active pill and smooth tints.
#[must_use]
pub fn view<'a>(
    active: &NavRoute,
    signed_in: bool,
    likes_count: usize,
    playlists: &'a [UiPlaylist],
    motion: &MotionState,
    pal: AppPalette,
) -> Element<'a, Message> {
    let nav_item = |label: &'static str,
                    route: NavRoute,
                    target: SidebarPillTarget,
                    icon: Element<'a, Message>,
                    badge: Option<String>| {
        let weight = motion.sidebar_item_weight(target);
        let label_color = lerp_color(pal.text_secondary, pal.text_primary, weight);
        let mut inner = row![
            icon,
            text(label)
                .size(11.5)
                .font(FONT_UI_MEDIUM)
                .color(label_color)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill);
        if let Some(count) = badge {
            inner = inner.push(space::horizontal());
            inner = inner.push(
                text(count)
                    .size(11)
                    .font(FONT_MONO)
                    .color(pal.text_muted),
            );
        }
        let content = container(inner)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill);

        button(content)
            .width(Length::Fill)
            .height(Length::Fixed(NAV_ROW_H))
            .padding(Padding {
                top: 0.0,
                right: 11.0,
                bottom: 0.0,
                left: 11.0,
            })
            .on_press(Message::Navigate(route))
            .style(theme::nav_button_gliding(pal, weight))
    };

    let icon_color = |target: SidebarPillTarget| {
        let weight = motion.sidebar_item_weight(target);
        lerp_color(pal.text_secondary, pal.accent, weight)
    };

    let likes_badge = (likes_count > 0).then(|| likes_count.to_string());
    let pl_badge = (!playlists.is_empty()).then(|| playlists.len().to_string());
    let pill_color = Color::from_rgba(1.0, 1.0, 1.0, 0.08);

    // Explicit spacing(0) guarantees every row's Y offset matches `top_nav_pill_y` identically.
    let top_rows = column![
        nav_item(
            "Home",
            NavRoute::Home,
            SidebarPillTarget::TopNav(0),
            icons::home(15.0, icon_color(SidebarPillTarget::TopNav(0))).into(),
            None,
        ),
        space::vertical().height(Length::Fixed(2.0)),
        nav_item(
            "Feed",
            NavRoute::Feed,
            SidebarPillTarget::TopNav(1),
            icons::feed(15.0, icon_color(SidebarPillTarget::TopNav(1))).into(),
            None,
        ),
        space::vertical().height(Length::Fixed(16.0)),
        container(
            text("LIBRARY")
                .size(9.5)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_muted),
        )
        .height(Length::Fixed(14.0))
        .center_y(Length::Fixed(14.0))
        .padding([0, 11]),
        space::vertical().height(Length::Fixed(4.0)),
        nav_item(
            "Likes",
            NavRoute::Likes,
            SidebarPillTarget::TopNav(2),
            icons::heart(
                15.0,
                matches!(active, NavRoute::Likes | NavRoute::Library),
                icon_color(SidebarPillTarget::TopNav(2)),
            )
            .into(),
            likes_badge,
        ),
        space::vertical().height(Length::Fixed(2.0)),
        nav_item(
            "Playlists",
            NavRoute::Playlists,
            SidebarPillTarget::TopNav(3),
            icons::playlist(15.0, icon_color(SidebarPillTarget::TopNav(3))).into(),
            pl_badge,
        ),
    ]
    .spacing(0)
    .width(Length::Fill);

    let (old_y, old_alpha) = motion.outgoing_pill.unwrap_or_default();
    let top_stack = container(stack![
        gliding_pill_backdrop(
            old_y,
            NAV_ROW_H,
            old_alpha * (1.0 - motion.sidebar_tint.value()),
            pill_color,
            7.0,
        ),
        gliding_pill_backdrop(
            motion.sidebar_top_y.value(),
            NAV_ROW_H,
            motion.sidebar_top_alpha.value(),
            pill_color,
            7.0,
        ),
        top_rows,
    ])
    .width(Length::Fill)
    .height(Length::Fixed(top_nav_pill_y(3) + NAV_ROW_H));

    let mut top_nav = column![
        top_stack,
        space::vertical().height(Length::Fixed(16.0)),
        container(
            text("YOUR PLAYLISTS")
                .size(9.5)
                .font(FONT_UI_SEMIBOLD)
                .color(pal.text_muted),
        )
        .height(Length::Fixed(14.0))
        .center_y(Length::Fixed(14.0))
        .padding([0, 11]),
        space::vertical().height(Length::Fixed(4.0)),
    ]
    .spacing(0);

    let playlist_section: Element<'a, Message> = if !signed_in {
        container(
            text("Sign in to sync playlists")
                .size(12)
                .color(pal.text_muted),
        )
        .padding([4, 11])
        .into()
    } else if playlists.is_empty() {
        container(text("No playlists yet").size(12).color(pal.text_muted))
            .padding([4, 11])
            .into()
    } else {
        let mut list = column![].spacing(1).width(Length::Fill);
        for (idx, pl) in playlists.iter().enumerate() {
            let target = SidebarPillTarget::Playlist(idx);
            let weight = motion.sidebar_item_weight(target);
            let label = truncate_ellipsis(&pl.title, 17);
            let item = container(
                text(label)
                    .size(11)
                    .font(FONT_UI_MEDIUM)
                    .color(lerp_color(pal.text_secondary, pal.text_primary, weight))
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill)
            .clip(true);

            list = list.push(
                button(item)
                    .width(Length::Fill)
                    .height(Length::Fixed(PLAYLIST_ROW_H))
                    .padding([0, 11])
                    .on_press(Message::OpenPlaylist(pl.id_or_urn.clone()))
                    .style(theme::nav_button_gliding(pal, weight)),
            );
        }
        let total_pl_h = (playlist_pill_y(playlists.len().saturating_sub(1)) + PLAYLIST_ROW_H).max(PLAYLIST_ROW_H);
        let stacked_list = container(stack![
            gliding_pill_backdrop(
                motion.sidebar_pl_y.value(),
                PLAYLIST_ROW_H,
                motion.sidebar_pl_alpha.value(),
                pill_color,
                7.0,
            ),
            list,
        ])
        .width(Length::Fill)
        .height(Length::Fixed(total_pl_h));

        scrollable(stacked_list)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::subtle_scrollable(pal))
            .into()
    };

    top_nav = top_nav.push(playlist_section);

    let rail = container(
        top_nav
            .padding(Padding {
                top: 14.0,
                right: 10.0,
                bottom: 12.0,
                left: 10.0,
            })
            .width(Length::Fixed(215.0))
            .height(Length::Fill),
    )
    .width(Length::Fixed(215.0))
    .height(Length::Fill)
    .clip(true)
    .style(move |_| theme::floating_panel(pal));

    row![
        rail,
        container(space::vertical())
            .width(Length::Fixed(1.0))
            .height(Length::Fill)
            .style(move |_| theme::hairline_style(pal)),
    ]
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_pill_geometry_aligns_with_rows_and_initial_motion_state() {
        let motion = MotionState::new();
        assert_eq!(motion.sidebar_top_y.value(), top_nav_pill_y(0));
        assert_eq!(top_nav_pill_y(0), 0.0);
        assert_eq!(top_nav_pill_y(1), NAV_ROW_H + 2.0);
        // After Feed (34 + 2 + 34), 16px gap + 14px eyebrow + 4px gap = 104px (Likes directly under LIBRARY).
        assert_eq!(top_nav_pill_y(2), 104.0);
        assert_eq!(top_nav_pill_y(3), 104.0 + NAV_ROW_H + 2.0);
        assert_eq!(playlist_pill_y(0), 0.0);
        assert_eq!(playlist_pill_y(3), 3.0 * (PLAYLIST_ROW_H + 1.0));
        assert_eq!(
            pill_target_for_route(&NavRoute::Library, &[]),
            SidebarPillTarget::TopNav(2)
        );
        assert_eq!(
            pill_target_for_route(&NavRoute::Likes, &[]),
            SidebarPillTarget::TopNav(2)
        );
        assert_eq!(
            pill_target_for_route(&NavRoute::Playlists, &[]),
            SidebarPillTarget::TopNav(3)
        );
    }
}
