//! Native Windows desktop integrations:
//! - System Media Transport Controls (SMTC) via `souvlaki`.
//! - System tray icon and context menu via `tray-icon` + `muda`.
//! - Win32 window hide/restore helper for `minimize_to_tray`.

use sc_core::ThemeMode;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::broadcast;

#[cfg(target_os = "windows")]
const TRAY_ICON_PNG: &[u8] = include_bytes!("../assets/icons/icon-32.png");
const EVENT_BUS_CAP: usize = 64;

/// Discrete events originating from the system tray menu/icon or hardware media keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeEvent {
    /// Left-click on the tray icon or `"Show / Hide"` menu item.
    TrayToggleWindow,
    /// Tray menu `"Play / Pause"` action.
    TrayTogglePlayPause,
    /// Tray menu `"Next Track"` action.
    TrayNextTrack,
    /// Tray menu `"Quit"` action requesting full clean teardown.
    TrayQuit,
    /// SMTC play command.
    MediaPlay,
    /// SMTC pause command.
    MediaPause,
    /// SMTC play/pause toggle command.
    MediaToggle,
    /// SMTC next track command.
    MediaNext,
    /// SMTC previous track command.
    MediaPrevious,
    /// SMTC stop command.
    MediaStop,
    /// SMTC seek-to-position command.
    MediaSeek(Duration),
}

/// Playback status reported to Windows SMTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcState {
    /// Stopped / idle.
    Stopped,
    /// Actively playing at `position`.
    Playing,
    /// Paused at `position`.
    Paused,
}

/// Snapshot passed to [`NativeIntegration::update_media`].
pub struct SmtcUpdate<'a> {
    /// SoundCloud numeric track ID.
    pub track_id: u64,
    /// Track title.
    pub title: &'a str,
    /// Track artist name.
    pub artist: &'a str,
    /// High-res HTTPS cover art URL if available.
    pub cover_url: Option<&'a str>,
    /// Total duration.
    pub duration: Duration,
    /// Current playback position.
    pub position: Duration,
    /// Current SMTC playback state.
    pub state: SmtcState,
}

fn event_bus() -> &'static broadcast::Sender<NativeEvent> {
    static BUS: OnceLock<broadcast::Sender<NativeEvent>> = OnceLock::new();
    BUS.get_or_init(|| {
        let (tx, _rx) = broadcast::channel(EVENT_BUS_CAP);
        tx
    })
}

/// Subscribes to native tray and SMTC events without blocking OS callbacks.
#[must_use]
pub fn subscribe_native_events() -> broadcast::Receiver<NativeEvent> {
    event_bus().subscribe()
}

#[cfg(target_os = "windows")]
fn emit_native_event(ev: NativeEvent) {
    // Non-blocking send on bounded broadcast ring avoids deadlocking WinRT/Win32 callbacks.
    let _ = event_bus().send(ev);
}

/// Extracts the native Win32 `HWND` integer from an `iced` window handle.
#[must_use]
pub fn extract_hwnd(win: &dyn iced::window::Window) -> Option<isize> {
    use iced::window::raw_window_handle::RawWindowHandle;
    let handle = win.window_handle().ok()?;
    match handle.as_raw() {
        #[cfg(target_os = "windows")]
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// Converts an RGB byte triple `(r, g, b)` to Win32 `COLORREF` (`0x00BBGGRR`).
#[must_use]
pub const fn rgb_to_colorref(rgb: (u8, u8, u8)) -> u32 {
    (rgb.0 as u32) | ((rgb.1 as u32) << 8) | ((rgb.2 as u32) << 16)
}

/// Returns the subtle DWM border color blended with `mode`.
#[must_use]
pub const fn border_rgb_for_theme(mode: ThemeMode) -> (u8, u8, u8) {
    match mode {
        ThemeMode::DarkGray => (0x24, 0x24, 0x2a),
        ThemeMode::Amoled => (0x1f, 0x1f, 0x24),
    }
}

/// Main-thread owner for Windows tray icon and SMTC controls.
///
/// Explicitly call [`Self::shutdown`] before exiting so the notification-area icon and
/// SMTC session vanish immediately with zero orphaned OS handles.
pub struct NativeIntegration {
    hwnd: Option<isize>,
    last_maximized: Option<bool>,
    last_meta_key: Option<(u64, String, String, Option<String>, Duration)>,
    last_state: Option<SmtcState>,
    last_sent_pos_sec: Option<u64>,
    #[cfg(target_os = "windows")]
    tray: Option<tray_icon::TrayIcon>,
    #[cfg(target_os = "windows")]
    smtc: Option<souvlaki::MediaControls>,
}

impl Default for NativeIntegration {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeIntegration {
    /// Creates an uninitialized integration handle; call [`Self::init_tray`] and
    /// [`Self::init_smtc`] once the `iced` window is opened on the main thread.
    #[must_use]
    pub fn new() -> Self {
        Self {
            hwnd: None,
            last_maximized: None,
            last_meta_key: None,
            last_state: None,
            last_sent_pos_sec: None,
            #[cfg(target_os = "windows")]
            tray: None,
            #[cfg(target_os = "windows")]
            smtc: None,
        }
    }

    /// Initializes the Windows system tray icon and context menu (idempotent).
    #[cfg(target_os = "windows")]
    pub fn init_tray(&mut self) {
        use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

        if self.tray.is_some() {
            return;
        }

        let icon = match image::load_from_memory(TRAY_ICON_PNG) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                match tray_icon::Icon::from_rgba(rgba.into_raw(), w, h) {
                    Ok(ic) => ic,
                    Err(e) => {
                        tracing::warn!(error = %e, "failed to create tray icon handle");
                        return;
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "failed to decode embedded tray icon");
                return;
            }
        };

        let show_hide = MenuItem::new("Show / Hide", true, None);
        let play_pause = MenuItem::new("Play / Pause", true, None);
        let next_track = MenuItem::new("Next Track", true, None);
        let separator = PredefinedMenuItem::separator();
        let quit_item = MenuItem::new("Quit", true, None);

        let show_id = show_hide.id().clone();
        let play_id = play_pause.id().clone();
        let next_id = next_track.id().clone();
        let quit_id = quit_item.id().clone();

        let menu = Menu::new();
        if let Err(e) = menu.append_items(&[&show_hide, &play_pause, &next_track, &separator, &quit_item]) {
            tracing::warn!(error = %e, "failed to populate tray context menu");
            return;
        }

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                emit_native_event(NativeEvent::TrayToggleWindow);
            }
        }));

        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if event.id == show_id {
                emit_native_event(NativeEvent::TrayToggleWindow);
            } else if event.id == play_id {
                emit_native_event(NativeEvent::TrayTogglePlayPause);
            } else if event.id == next_id {
                emit_native_event(NativeEvent::TrayNextTrack);
            } else if event.id == quit_id {
                emit_native_event(NativeEvent::TrayQuit);
            }
        })));

        match TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("SoundCloud Desktop")
            .with_icon(icon)
            .build()
        {
            Ok(tray) => self.tray = Some(tray),
            Err(e) => tracing::warn!(error = %e, "failed to create system tray icon"),
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn init_tray(&mut self) {}

    /// Attaches Windows SMTC controls to `hwnd` (idempotent, safely ignores `0` or failures).
    #[cfg(target_os = "windows")]
    pub fn init_smtc(&mut self, hwnd: isize) {
        use souvlaki::{MediaControlEvent, MediaControls, PlatformConfig};
        use std::ffi::c_void;

        if hwnd == 0 {
            return;
        }
        self.hwnd = Some(hwnd);
        if self.smtc.is_some() {
            return;
        }

        let config = PlatformConfig {
            display_name: "SoundCloud",
            dbus_name: "io.github.reinqq.soundcloud",
            hwnd: Some(hwnd as *mut c_void),
        };
        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, "failed to initialize windows smtc");
                return;
            }
        };

        if let Err(e) = controls.attach(move |ev: MediaControlEvent| match ev {
            MediaControlEvent::Play => emit_native_event(NativeEvent::MediaPlay),
            MediaControlEvent::Pause => emit_native_event(NativeEvent::MediaPause),
            MediaControlEvent::Toggle => emit_native_event(NativeEvent::MediaToggle),
            MediaControlEvent::Next => emit_native_event(NativeEvent::MediaNext),
            MediaControlEvent::Previous => emit_native_event(NativeEvent::MediaPrevious),
            MediaControlEvent::Stop => emit_native_event(NativeEvent::MediaStop),
            MediaControlEvent::SetPosition(pos) => emit_native_event(NativeEvent::MediaSeek(pos.0)),
            _ => {}
        }) {
            tracing::warn!(error = %e, "failed to attach windows smtc event handler");
            return;
        }

        self.smtc = Some(controls);
    }

    /// Stores the window handle on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn init_smtc(&mut self, hwnd: isize) {
        if hwnd != 0 {
            self.hwnd = Some(hwnd);
        }
    }

    /// Updates SMTC metadata (only when track fields change) and playback status/timeline.
    #[cfg(target_os = "windows")]
    pub fn update_media(&mut self, update: SmtcUpdate<'_>) {
        use souvlaki::{MediaMetadata, MediaPlayback, MediaPosition};

        let Some(ref mut controls) = self.smtc else {
            return;
        };

        let SmtcUpdate {
            track_id,
            title,
            artist,
            cover_url,
            duration,
            position,
            state,
        } = update;

        let key = (
            track_id,
            title.to_owned(),
            artist.to_owned(),
            cover_url.map(str::to_owned),
            duration,
        );
        if self.last_meta_key.as_ref() != Some(&key) {
            let safe_cover = cover_url.filter(|u| u.starts_with("https://"));
            let meta = MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                album: Some("SoundCloud"),
                cover_url: safe_cover,
                duration: (!duration.is_zero()).then_some(duration),
            };
            if let Err(e) = controls.set_metadata(meta) {
                tracing::debug!(error = %e, "smtc set_metadata failed");
            } else {
                self.last_meta_key = Some(key);
            }
        }

        let pos_sec = position.as_secs();
        let state_changed = self.last_state != Some(state);
        let pos_jumped = self
            .last_sent_pos_sec
            .is_none_or(|prev| prev.abs_diff(pos_sec) >= 2);
        if state_changed || pos_jumped {
            let pb = match state {
                SmtcState::Playing => MediaPlayback::Playing {
                    progress: Some(MediaPosition(position)),
                },
                SmtcState::Paused => MediaPlayback::Paused {
                    progress: Some(MediaPosition(position)),
                },
                SmtcState::Stopped => MediaPlayback::Stopped,
            };
            if let Err(e) = controls.set_playback(pb) {
                tracing::debug!(error = %e, "smtc set_playback failed");
            } else {
                self.last_state = Some(state);
                self.last_sent_pos_sec = Some(pos_sec);
            }
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn update_media(&mut self, _update: SmtcUpdate<'_>) {}

    /// Marks Windows SMTC playback as stopped and clears cached track state.
    #[cfg(target_os = "windows")]
    pub fn clear_media(&mut self) {
        self.last_meta_key = None;
        self.last_state = Some(SmtcState::Stopped);
        self.last_sent_pos_sec = None;
        if let Some(ref mut controls) = self.smtc {
            let _ = controls.set_playback(souvlaki::MediaPlayback::Stopped);
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn clear_media(&mut self) {
        self.last_meta_key = None;
        self.last_state = Some(SmtcState::Stopped);
        self.last_sent_pos_sec = None;
    }

    /// Returns `true` when the main window exists, is visible, and is not minimized.
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn is_window_shown(&self) -> bool {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

        let Some(raw) = self.hwnd else {
            return true;
        };
        if raw == 0 {
            return true;
        }
        let hwnd = raw as HWND;

        // SAFETY: `hwnd` was obtained from the active `iced` main window handle and checked
        // non-zero; Win32 IsWindowVisible/IsIconic tolerate stale handles safely.
        #[allow(unsafe_code)]
        unsafe {
            IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0
        }
    }

    /// Returns `true` on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    #[must_use]
    pub fn is_window_shown(&self) -> bool {
        true
    }

    /// Hides or restores the application window on Windows using the cached `HWND`.
    #[cfg(target_os = "windows")]
    pub fn set_window_visible(&self, visible: bool) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsIconic, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
        };

        let Some(raw) = self.hwnd else {
            return;
        };
        if raw == 0 {
            return;
        }
        let hwnd = raw as HWND;

        // SAFETY: `hwnd` was obtained from the active `iced` main window handle on the UI
        // thread, checked non-zero, and Win32 ShowWindow/IsIconic/SetForegroundWindow safely
        // ignore stale handles if the window is tearing down.
        #[allow(unsafe_code)]
        unsafe {
            if visible {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                } else {
                    ShowWindow(hwnd, SW_SHOW);
                }
                SetForegroundWindow(hwnd);
            } else {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn set_window_visible(&self, _visible: bool) {}

    /// Returns `true` when the main window is maximized on Windows (`false` otherwise).
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn is_window_maximized(&self) -> bool {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed;

        let Some(raw) = self.hwnd else {
            return false;
        };
        if raw == 0 {
            return false;
        }
        let hwnd = raw as HWND;

        // SAFETY: `hwnd` came from the active `iced` main window handle and is checked non-zero;
        // Win32 `IsZoomed` safely returns 0 for stale or invalid handles.
        #[allow(unsafe_code)]
        unsafe {
            IsZoomed(hwnd) != 0
        }
    }

    /// Returns `false` on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    #[must_use]
    pub fn is_window_maximized(&self) -> bool {
        false
    }

    /// Applies Windows 11 DWM rounded corners (`DWMWCP_ROUND` when restored,
    /// `DWMWCP_DONOTROUND` when maximized). Silently ignored on Windows 10.
    #[cfg(target_os = "windows")]
    pub fn apply_window_corners(&mut self, is_maximized: bool) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWCP_DONOTROUND, DWMWCP_ROUND,
            DWMWA_WINDOW_CORNER_PREFERENCE,
        };

        let Some(raw) = self.hwnd else {
            return;
        };
        if raw == 0 {
            return;
        }
        let hwnd = raw as HWND;
        let pref: i32 = if is_maximized {
            DWMWCP_DONOTROUND
        } else {
            DWMWCP_ROUND
        };

        // SAFETY: `hwnd` came from the active `iced` main window handle on the UI thread, is
        // non-zero, and `&pref` points to a valid initialized `i32` for `size_of::<i32>()` bytes.
        // Unsupported attributes on Windows 10 return `E_INVALIDARG`, which we ignore cleanly.
        #[allow(unsafe_code)]
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                std::ptr::addr_of!(pref).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }
        self.last_maximized = Some(is_maximized);
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn apply_window_corners(&mut self, is_maximized: bool) {
        self.last_maximized = Some(is_maximized);
    }

    /// Applies Windows 11 DWM border color (`COLORREF` `0x00BBGGRR`, or system default if `None`).
    /// Silently ignored on Windows 10.
    #[cfg(target_os = "windows")]
    pub fn apply_window_border(&self, rgb: Option<(u8, u8, u8)>) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT,
        };

        let Some(raw) = self.hwnd else {
            return;
        };
        if raw == 0 {
            return;
        }
        let hwnd = raw as HWND;
        let colorref: u32 = rgb.map_or(DWMWA_COLOR_DEFAULT, rgb_to_colorref);

        // SAFETY: `hwnd` came from the active `iced` main window handle on the UI thread, is
        // non-zero, and `&colorref` points to a valid initialized `u32` for `size_of::<u32>()`
        // bytes. Unsupported attributes on Windows 10 return `E_INVALIDARG` and are ignored.
        #[allow(unsafe_code)]
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                std::ptr::addr_of!(colorref).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn apply_window_border(&self, _rgb: Option<(u8, u8, u8)>) {}

    /// Initializes frameless Windows 11 rounded silhouette, subtle 1px native shadow margin,
    /// and themed DWM border color.
    #[cfg(target_os = "windows")]
    pub fn init_window_chrome(&mut self, mode: ThemeMode) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
        use windows_sys::Win32::UI::Controls::MARGINS;

        let Some(raw) = self.hwnd else {
            return;
        };
        if raw == 0 {
            return;
        }
        let hwnd = raw as HWND;
        let margins = MARGINS {
            cxLeftWidth: 1,
            cxRightWidth: 1,
            cyTopHeight: 1,
            cyBottomHeight: 1,
        };

        // SAFETY: `hwnd` came from the active `iced` main window handle on the UI thread, is
        // non-zero, and `margins` is a valid initialized `MARGINS` struct.
        #[allow(unsafe_code)]
        unsafe {
            let _ = DwmExtendFrameIntoClientArea(hwnd, std::ptr::addr_of!(margins));
        }
        let maximized = self.is_window_maximized();
        self.apply_window_corners(maximized);
        self.apply_window_border(Some(border_rgb_for_theme(mode)));
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn init_window_chrome(&mut self, _mode: ThemeMode) {}

    /// Re-applies rounded corners strictly when the window's maximized state changes.
    pub fn sync_window_corners(&mut self) {
        let maximized = self.is_window_maximized();
        if self.last_maximized != Some(maximized) {
            self.apply_window_corners(maximized);
        }
    }

    /// Releases SMTC and system tray OS handles cleanly before exit.
    pub fn shutdown(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if let Some(mut controls) = self.smtc.take() {
                let _ = controls.set_playback(souvlaki::MediaPlayback::Stopped);
                let _ = controls.detach();
            }
            drop(self.tray.take());
        }
        self.hwnd = None;
    }
}

impl Drop for NativeIntegration {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorref_packs_bgr_byte_order() {
        assert_eq!(rgb_to_colorref((0x24, 0x24, 0x2a)), 0x002a_2424);
        assert_eq!(rgb_to_colorref((0x1f, 0x1f, 0x24)), 0x0024_1f1f);
        assert_eq!(rgb_to_colorref((0xfa, 0x24, 0x3c)), 0x003c_24fa);
        assert_eq!(rgb_to_colorref((0, 0, 0)), 0);
        assert_eq!(rgb_to_colorref((0xff, 0x00, 0x00)), 0x0000_00ff);
        assert_eq!(rgb_to_colorref((0x00, 0x00, 0xff)), 0x00ff_0000);
        assert_eq!(border_rgb_for_theme(ThemeMode::DarkGray), (0x24, 0x24, 0x2a));
        assert_eq!(border_rgb_for_theme(ThemeMode::Amoled), (0x1f, 0x1f, 0x24));
    }
}
