//! Embedded vector SVG icons rendered crisply at any DPI.

use crate::canvas_widgets::brand_logo_backdrop;
use crate::theme::AccentGradient;
use iced::widget::svg::{self, Handle, Svg};
use iced::widget::{container, stack};
use iced::{Color, Element, Length};

const ICON_SOUNDCLOUD_CLOUD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" shape-rendering="geometricPrecision"><path fill="currentColor" d="M23.999 14.165c-.052 1.796-1.612 3.169-3.4 3.169h-8.18a.68.68 0 0 1-.675-.683V7.862a.747.747 0 0 1 .452-.724s.75-.513 2.333-.513a5.364 5.364 0 0 1 2.763.755 5.433 5.433 0 0 1 2.57 3.54c.282-.08.574-.121.868-.12.884 0 1.73.358 2.347.992s.948 1.49.922 2.373ZM10.721 8.421c.247 2.98.427 5.697 0 8.672a.264.264 0 0 1-.53 0c-.395-2.946-.22-5.718 0-8.672a.264.264 0 0 1 .53 0ZM9.072 9.448c.285 2.659.37 4.986-.006 7.655a.277.277 0 0 1-.55 0c-.331-2.63-.256-5.02 0-7.655a.277.277 0 0 1 .556 0Zm-1.663-.257c.27 2.726.39 5.171 0 7.904a.266.266 0 0 1-.532 0c-.38-2.69-.257-5.21 0-7.904a.266.266 0 0 1 .532 0Zm-1.647.77a26.108 26.108 0 0 1-.008 7.147.272.272 0 0 1-.542 0 27.955 27.955 0 0 1 0-7.147.275.275 0 0 1 .55 0Zm-1.67 1.769c.421 1.865.228 3.5-.029 5.388a.257.257 0 0 1-.514 0c-.21-1.858-.398-3.549 0-5.389a.272.272 0 0 1 .543 0Zm-1.655-.273c.388 1.897.26 3.508-.01 5.412-.026.28-.514.283-.54 0-.244-1.878-.347-3.54-.01-5.412a.283.283 0 0 1 .56 0Zm-1.668.911c.4 1.268.257 2.292-.026 3.572a.257.257 0 0 1-.514 0c-.241-1.262-.354-2.312-.023-3.572a.283.283 0 0 1 .563 0Z"/></svg>"#;

const ICON_PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" shape-rendering="geometricPrecision"><path fill="currentColor" d="M7.5 5.25a1.25 1.25 0 0 1 1.9-1.07l10.2 6.75a1.25 1.25 0 0 1 0 2.14l-10.2 6.75a1.25 1.25 0 0 1-1.9-1.07V5.25Z"/></svg>"#;
const ICON_PAUSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" shape-rendering="geometricPrecision"><rect x="6.5" y="4.75" width="3.75" height="14.5" rx="1.25" fill="currentColor"/><rect x="13.75" y="4.75" width="3.75" height="14.5" rx="1.25" fill="currentColor"/></svg>"#;
const ICON_SHUFFLE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round" shape-rendering="geometricPrecision"><polyline points="16 3 21 3 21 8"/><line x1="4" y1="20" x2="21" y2="3"/><polyline points="21 16 21 21 16 21"/><line x1="15" y1="15" x2="21" y2="21"/><line x1="4" y1="4" x2="9" y2="9"/></svg>"#;
const ICON_HEART_OUTLINE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M20.4 4.9a5.2 5.2 0 0 0-7.4 0L12 5.9l-1-1a5.2 5.2 0 0 0-7.4 7.4l1 1L12 20.6l7.4-7.3 1-1a5.2 5.2 0 0 0 0-7.4Z"/></svg>"#;
const ICON_HEART_FILLED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M20.4 4.9a5.2 5.2 0 0 0-7.4 0L12 5.9l-1-1a5.2 5.2 0 0 0-7.4 7.4l1 1L12 20.6l7.4-7.3 1-1a5.2 5.2 0 0 0 0-7.4Z"/></svg>"#;
const ICON_QUEUE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4" y="5.65" width="16" height="1.75" rx="0.875" fill="currentColor"/><rect x="4" y="11.125" width="10" height="1.75" rx="0.875" fill="currentColor"/><rect x="4" y="16.6" width="10" height="1.75" rx="0.875" fill="currentColor"/><path fill="currentColor" d="M16.5 11.4a.7.7 0 0 1 1.08-.59l4.2 2.8a.7.7 0 0 1 0 1.18l-4.2 2.8a.7.7 0 0 1-1.08-.59v-5.6Z"/></svg>"#;
const ICON_VOLUME: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5.5 6.5 9.2 3 9.2 3 14.8 6.5 14.8 11 18.5 11 5.5"/><path d="M15.2 8.8a4.6 4.6 0 0 1 0 6.4"/><path d="M18.6 5.6a9 9 0 0 1 0 12.8"/></svg>"#;
const ICON_MUTE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5.5 6.5 9.2 3 9.2 3 14.8 6.5 14.8 11 18.5 11 5.5"/><line x1="21.5" y1="9.5" x2="16.5" y2="14.5"/><line x1="16.5" y1="9.5" x2="21.5" y2="14.5"/></svg>"#;
const ICON_SEARCH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"><circle cx="11" cy="11" r="6.75"/><line x1="19.5" y1="19.5" x2="16" y2="16"/></svg>"#;
const ICON_HOME: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 10.5 12 3.5l8.5 7V19.5a1 1 0 0 1-1 1H14.5v-5.5h-5v5.5h-5a1 1 0 0 1-1-1v-9Z"/></svg>"#;
const ICON_FEED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 11.5a8 8 0 0 1 8 8"/><path d="M4.5 5a14.5 14.5 0 0 1 14.5 14.5"/><circle cx="5.5" cy="18.5" r="1.5" fill="currentColor" stroke="none"/></svg>"#;
const ICON_PLAYLIST: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="5.625" width="11" height="1.75" rx="0.875" fill="currentColor" stroke="none"/><rect x="3.5" y="11.125" width="11" height="1.75" rx="0.875" fill="currentColor" stroke="none"/><rect x="3.5" y="16.625" width="7" height="1.75" rx="0.875" fill="currentColor" stroke="none"/><circle cx="17" cy="16.5" r="2.25"/><path d="M19.25 16.5V7.5l2.75-.75"/></svg>"#;
const ICON_PLUS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="4" y="10.8" width="16" height="2.4" rx="1.2" fill="currentColor"/><rect x="10.8" y="4" width="2.4" height="16" rx="1.2" fill="currentColor"/></svg>"#;
const ICON_TRASH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="3.5 6.5 5.5 6.5 20.5 6.5"/><path d="M18.5 6.5l-.9 13a1.8 1.8 0 0 1-1.8 1.7H8.2a1.8 1.8 0 0 1-1.8-1.7l-.9-13"/><rect x="9.125" y="10.75" width="1.75" height="6" rx="0.875" fill="currentColor" stroke="none"/><rect x="13.125" y="10.75" width="1.75" height="6" rx="0.875" fill="currentColor" stroke="none"/><path d="M9.2 6.5V4.5a1 1 0 0 1 1-1h3.6a1 1 0 0 1 1 1v2"/></svg>"#;
const ICON_SETTINGS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.09a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.09a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z"/></svg>"#;
const ICON_USER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"><circle cx="12" cy="8.25" r="3.75"/><path d="M5.25 19.75a6.75 6.75 0 0 1 13.5 0"/></svg>"#;
const ICON_MINIMIZE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="6" y="11.25" width="12" height="1.5" rx="0.75" fill="currentColor"/></svg>"#;
const ICON_MAXIMIZE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><rect x="6.5" y="6.5" width="11" height="11" rx="1.25"/></svg>"#;
const ICON_CLOSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round"><path d="M7 7l10 10M17 7L7 17"/></svg>"#;
const ICON_BACK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="15 18 9 12 15 6"/></svg>"#;
const ICON_FORWARD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="9 18 15 12 9 6"/></svg>"#;
const ICON_CHECK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="20 6.5 9.5 17 4.5 12"/></svg>"#;
const ICON_EDIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="11.5" y="19.125" width="9.5" height="1.75" rx="0.875" fill="currentColor" stroke="none"/><path d="M16.5 3.8a2.1 2.1 0 0 1 3 3L7.5 18.8l-3.8 1 1-3.8Z"/></svg>"#;
const ICON_COMMENT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M20.5 14.8a2 2 0 0 1-2 2H7.5l-4 3.7V5.5a2 2 0 0 1 2-2h13a2 2 0 0 1 2 2Z"/></svg>"#;
const ICON_CHEVRON_DOWN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"/></svg>"#;
const ICON_EXTERNAL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M18 13v5.5a2 2 0 0 1-2 2H5.5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2H11"/><polyline points="15 3.5 20.5 3.5 20.5 9"/><line x1="10" y1="14" x2="20.5" y2="3.5"/></svg>"#;
const ICON_LOCK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="5.5" y="11" width="13" height="9.5" rx="2"/><path d="M8.5 11V7.5a3.5 3.5 0 0 1 7 0V11"/></svg>"#;
const ICON_EYE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 12s3.5-6.5 9.5-6.5S21.5 12 21.5 12s-3.5 6.5-9.5 6.5S2.5 12 2.5 12Z"/><circle cx="12" cy="12" r="2.75"/></svg>"#;
const ICON_EYE_OFF: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M10.6 5.6A9.8 9.8 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17.5 17.5 0 0 1-2.5 3.4"/><path d="M6.6 6.6A17.7 17.7 0 0 0 2.5 12s3.5 6.5 9.5 6.5a9.7 9.7 0 0 0 5.4-1.6"/><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2"/><line x1="3.5" y1="3.5" x2="20.5" y2="20.5"/></svg>"#;
const ICON_ALERT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><rect x="11.1" y="7.1" width="1.8" height="6.2" rx="0.9" fill="currentColor" stroke="none"/><circle cx="12" cy="16.4" r="1.15" fill="currentColor" stroke="none"/></svg>"#;
const ICON_EQUALIZER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" shape-rendering="geometricPrecision"><rect x="5" y="4.5" width="2" height="15" rx="1" fill="currentColor" opacity="0.55"/><rect x="11" y="4.5" width="2" height="15" rx="1" fill="currentColor" opacity="0.55"/><rect x="17" y="4.5" width="2" height="15" rx="1" fill="currentColor" opacity="0.55"/><circle cx="6" cy="9.2" r="2.2" fill="currentColor"/><circle cx="12" cy="14.8" r="2.2" fill="currentColor"/><circle cx="18" cy="10.8" r="2.2" fill="currentColor"/></svg>"#;

/// Renders the dynamic SoundCloud cloud emblem over an MSAA rounded-square `gradient` badge.
#[must_use]
pub fn brand_logo<'a, Message: 'a>(size: f32, gradient: AccentGradient) -> Element<'a, Message> {
    let cloud = tinted(ICON_SOUNDCLOUD_CLOUD, size * 0.75, Color::WHITE);
    container(stack![
        brand_logo_backdrop(size, gradient),
        container(cloud)
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .center_x(Length::Fixed(size))
            .center_y(Length::Fixed(size)),
    ])
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

fn tinted<'a>(bytes: &'static [u8], size: f32, color: Color) -> Svg<'a> {
    svg::Svg::new(Handle::from_memory(bytes))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme, _status| svg::Style { color: Some(color) })
}

/// Play triangle icon.
#[must_use]
pub fn play<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_PLAY, size, color)
}
/// Pause bars icon.
#[must_use]
pub fn pause<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_PAUSE, size, color)
}
/// Shuffle icon.
#[must_use]
pub fn shuffle<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_SHUFFLE, size, color)
}
/// Like heart icon (filled when `liked` is `true`).
#[must_use]
pub fn heart<'a>(size: f32, liked: bool, color: Color) -> Svg<'a> {
    if liked {
        tinted(ICON_HEART_FILLED, size, color)
    } else {
        tinted(ICON_HEART_OUTLINE, size, color)
    }
}
/// Queue drawer icon.
#[must_use]
pub fn queue<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_QUEUE, size, color)
}
/// Volume / mute speaker icon.
#[must_use]
pub fn volume<'a>(size: f32, muted: bool, color: Color) -> Svg<'a> {
    if muted {
        tinted(ICON_MUTE, size, color)
    } else {
        tinted(ICON_VOLUME, size, color)
    }
}
/// Magnifying glass search icon.
#[must_use]
pub fn search<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_SEARCH, size, color)
}
/// Home icon.
#[must_use]
pub fn home<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_HOME, size, color)
}
/// Stream feed icon.
#[must_use]
pub fn feed<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_FEED, size, color)
}
/// Playlist icon.
#[must_use]
pub fn playlist<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_PLAYLIST, size, color)
}
/// Plus icon.
#[must_use]
pub fn plus<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_PLUS, size, color)
}
/// Trash/remove icon.
#[must_use]
pub fn trash<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_TRASH, size, color)
}
/// Settings gear icon.
#[must_use]
pub fn settings<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_SETTINGS, size, color)
}
/// User account icon.
#[must_use]
pub fn user<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_USER, size, color)
}
/// Window minimize icon.
#[must_use]
pub fn minimize<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_MINIMIZE, size, color)
}
/// Window maximize icon.
#[must_use]
pub fn maximize<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_MAXIMIZE, size, color)
}
/// Window/modal close icon.
#[must_use]
pub fn close<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_CLOSE, size, color)
}
/// Back arrow icon.
#[must_use]
pub fn back<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_BACK, size, color)
}
/// Forward chevron icon.
#[must_use]
pub fn forward<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_FORWARD, size, color)
}
/// Checkmark icon for verified badges and playlist membership.
#[must_use]
pub fn check<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_CHECK, size, color)
}
/// Edit pencil icon.
#[must_use]
pub fn edit<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_EDIT, size, color)
}
/// Comment bubble icon.
#[must_use]
pub fn comment<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_COMMENT, size, color)
}
/// Chevron down icon for collapsible sections.
#[must_use]
pub fn chevron_down<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_CHEVRON_DOWN, size, color)
}
/// External browser link icon.
#[must_use]
pub fn external_link<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_EXTERNAL, size, color)
}
/// Lock icon for DRM badge.
#[must_use]
pub fn lock<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_LOCK, size, color)
}
/// Eye icon for revealing masked credentials.
#[must_use]
pub fn eye<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_EYE, size, color)
}
/// Eye-off icon for hiding revealed credentials.
#[must_use]
pub fn eye_off<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_EYE_OFF, size, color)
}
/// Alert / error circle icon for error toasts.
#[must_use]
pub fn alert<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_ALERT, size, color)
}
/// Crisp 3-slider equalizer icon for the bottom player dock EQ popover trigger.
#[must_use]
pub fn equalizer<'a>(size: f32, color: Color) -> Svg<'a> {
    tinted(ICON_EQUALIZER, size, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
        let needle = format!("{name}=\"");
        let start = tag.find(&needle)? + needle.len();
        let rest = &tag[start..];
        let end = rest.find('"')?;
        Some(&rest[..end])
    }

    #[test]
    fn inline_svgs_have_no_degenerate_axis_aligned_lines() {
        let icons: &[(&str, &[u8])] = &[
            ("cloud", ICON_SOUNDCLOUD_CLOUD),
            ("play", ICON_PLAY),
            ("pause", ICON_PAUSE),
            ("shuffle", ICON_SHUFFLE),
            ("heart_outline", ICON_HEART_OUTLINE),
            ("heart_filled", ICON_HEART_FILLED),
            ("queue", ICON_QUEUE),
            ("volume", ICON_VOLUME),
            ("mute", ICON_MUTE),
            ("search", ICON_SEARCH),
            ("home", ICON_HOME),
            ("feed", ICON_FEED),
            ("playlist", ICON_PLAYLIST),
            ("alert", ICON_ALERT),
            ("plus", ICON_PLUS),
            ("trash", ICON_TRASH),
            ("settings", ICON_SETTINGS),
            ("user", ICON_USER),
            ("minimize", ICON_MINIMIZE),
            ("maximize", ICON_MAXIMIZE),
            ("close", ICON_CLOSE),
            ("back", ICON_BACK),
            ("forward", ICON_FORWARD),
            ("check", ICON_CHECK),
            ("edit", ICON_EDIT),
            ("comment", ICON_COMMENT),
            ("chevron_down", ICON_CHEVRON_DOWN),
            ("external", ICON_EXTERNAL),
            ("lock", ICON_LOCK),
            ("eye", ICON_EYE),
            ("eye_off", ICON_EYE_OFF),
            ("equalizer", ICON_EQUALIZER),
        ];

        for (name, bytes) in icons {
            let Ok(svg_str) = std::str::from_utf8(bytes) else {
                panic!("icon {name} is not valid utf-8");
            };
            let mut offset = 0;
            while let Some(rel) = svg_str[offset..].find("<line ") {
                let start = offset + rel;
                let end = svg_str[start..].find("/>").map_or(svg_str.len(), |i| start + i + 2);
                let tag = &svg_str[start..end];
                let x1 = extract_attr(tag, "x1").and_then(|v| v.parse::<f32>().ok());
                let x2 = extract_attr(tag, "x2").and_then(|v| v.parse::<f32>().ok());
                let y1 = extract_attr(tag, "y1").and_then(|v| v.parse::<f32>().ok());
                let y2 = extract_attr(tag, "y2").and_then(|v| v.parse::<f32>().ok());
                assert!(
                    !(x1.is_some() && x1 == x2),
                    "icon {name} has degenerate vertical <line>: {tag}"
                );
                assert!(
                    !(y1.is_some() && y1 == y2),
                    "icon {name} has degenerate horizontal <line>: {tag}"
                );
                offset = end;
            }
        }

        // ICON_PLUS explicitly uses two filled >=2.0px <rect> bars with explicit 24x24 dimensions
        // so resvg/wgpu never drops the vertical bar at compact dock sizes.
        let plus_str = std::str::from_utf8(ICON_PLUS).unwrap_or("");
        assert_eq!(plus_str.matches("<rect ").count(), 2);
        assert!(plus_str.contains(r#"width="24" height="24" viewBox="0 0 24 24""#));
        assert!(plus_str.contains(r#"height="2.4""#));
        assert!(plus_str.contains(r#"width="2.4""#));
    }
}
