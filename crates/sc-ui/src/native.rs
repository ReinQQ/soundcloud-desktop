//! Native Windows desktop integrations:
//! - System Media Transport Controls (SMTC) via `souvlaki`.
//! - System tray icon and context menu via `tray-icon` + `muda`.
//! - Win32 window hide/restore helper for `minimize_to_tray`.

use sc_core::ThemeMode;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::broadcast;

/// Select the renderer before iced starts. Windows synchronizes environment writes.
#[cfg(all(windows, feature = "renderer-wgpu"))]
pub fn set_renderer(backend: sc_core::RenderBackend) {
    // SAFETY: Windows supports concurrent environment access. This is called
    // once at startup, before the application starts its workers.
    #[allow(unsafe_code)]
    unsafe {
        std::env::set_var("WGPU_BACKEND", backend.as_wgpu_env())
    }
}

#[cfg(windows)]
pub use instance::claim_instance;

#[cfg(windows)]
mod instance {
    use super::{Duration, NativeEvent, emit_native_event};
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::io::{self, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::Instant;
    use tokio::io::AsyncReadExt;
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        System::{
            Pipes::GetNamedPipeServerProcessId, RemoteDesktop::ProcessIdToSessionId,
            Threading::CreateMutexW,
        },
        UI::WindowsAndMessaging::AllowSetForegroundWindow,
    };

    const WAKE_TIMEOUT: Duration = Duration::from_millis(750);

    // Named pipes span sessions, unlike Local\ mutexes. Include the user's profile
    // and Windows session so a second login can't wake the wrong desktop.
    fn pipe_name() -> io::Result<String> {
        let mut session = 0;
        // SAFETY: session points to writable storage for a DWORD.
        #[allow(unsafe_code)]
        if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let profile = sc_core::default_local_data_dir()
            .ok_or_else(|| io::Error::other("missing user profile directory"))?;
        let mut user = DefaultHasher::new();
        profile.hash(&mut user);
        Ok(format!(
            r"\\.\pipe\com.soundcloud.desktop.{session}.{:x}",
            user.finish()
        ))
    }

    /// Returns the primary lifetime guard, or wakes the primary and returns None.
    pub fn claim_instance() -> io::Result<Option<OwnedHandle>> {
        let guard = try_mutex(r"Local\com.soundcloud.desktop.single_instance")?;
        if guard.is_none() {
            // Bound even a stalled synchronous pipe operation during shutdown.
            let (done, finished) = std::sync::mpsc::channel();
            if std::thread::Builder::new()
                .spawn(move || {
                    if let Ok(name) = pipe_name() {
                        wake_primary(&name);
                    }
                    let _ = done.send(());
                })
                .is_ok()
            {
                let _ = finished.recv_timeout(WAKE_TIMEOUT);
            }
        }
        Ok(guard)
    }

    fn try_mutex(name: &str) -> io::Result<Option<OwnedHandle>> {
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        // SAFETY: live NUL-terminated name, default security, no initial ownership.
        // Read last error immediately, even when CreateMutexW returned a handle.
        #[allow(unsafe_code)]
        let (raw, status) = unsafe {
            let raw = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            (raw, GetLastError())
        };
        if raw.is_null() {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        // SAFETY: this call owns one non-null handle closed exactly once by Drop.
        #[allow(unsafe_code)]
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if status == ERROR_ALREADY_EXISTS {
            return Ok(None);
        }
        Ok(Some(handle))
    }

    fn wake_primary(name: &str) {
        let start = Instant::now();
        while start.elapsed() < WAKE_TIMEOUT {
            // Opening a busy local pipe fails immediately. Never wait for a reply.
            if let Ok(mut pipe) = std::fs::OpenOptions::new()
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(name)
            {
                let mut pid = 0;
                // SAFETY: pipe stays open throughout, and pid is a valid out parameter.
                #[allow(unsafe_code)]
                unsafe {
                    if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) != 0 {
                        AllowSetForegroundWindow(pid);
                    }
                }
                if pipe.write_all(&[1]).is_ok() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    pub(super) async fn listen() -> io::Result<()> {
        listen_on(&pipe_name()?).await
    }

    async fn listen_on(name: &str) -> io::Result<()> {
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .access_outbound(false)
            .create(name)?;
        loop {
            server.connect().await?;
            if let Ok(Ok(1)) = tokio::time::timeout(WAKE_TIMEOUT, server.read_u8()).await {
                emit_native_event(NativeEvent::Activate);
            }
            server.disconnect()?;
        }
    }

    #[tokio::test]
    async fn secondary_detects_mutex_and_wakes_listener_twice() -> io::Result<()> {
        let mutex = format!(r"Local\sc-test-{}", std::process::id());
        let guard = try_mutex(&mutex)?;
        assert!(guard.is_some());
        assert!(try_mutex(&mutex)?.is_none());
        let name = format!("{}.test-{}", pipe_name()?, std::process::id());
        let mut rx = super::subscribe_native_events();
        let server_name = name.clone();
        let listener = tokio::spawn(async move { listen_on(&server_name).await });
        for _ in 0..2 {
            let client_name = name.clone();
            tokio::task::spawn_blocking(move || wake_primary(&client_name)).await?;
            let event = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await?;
            assert_eq!(event.ok(), Some(NativeEvent::Activate));
        }
        listener.abort();
        drop(guard);
        assert!(try_mutex(&mutex)?.is_some());
        Ok(())
    }
}

/// Keep the listener alive for exactly the lifetime of the iced subscription.
#[cfg(windows)]
pub async fn listen_for_activation() {
    loop {
        if let Err(error) = instance::listen().await {
            tracing::warn!(%error, "activation pipe failed");
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

const APP_ICON_TEMPLATE_PNG: &[u8] = include_bytes!("../assets/icons/icon-128.png");
const EVENT_BUS_CAP: usize = 64;

struct IconTemplate {
    width: u32,
    height: u32,
    outer_alpha: Vec<u8>,
    cloud_alpha: Vec<u8>,
}

fn icon_template() -> Option<&'static IconTemplate> {
    static TEMPLATE: OnceLock<Option<IconTemplate>> = OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            let img = image::load_from_memory(APP_ICON_TEMPLATE_PNG).ok()?.to_rgba8();
            let (width, height) = img.dimensions();
            let count = (width as usize).checked_mul(height as usize)?;
            let mut outer_alpha = Vec::with_capacity(count);
            let mut cloud_alpha = Vec::with_capacity(count);
            let denom = ((width.saturating_sub(1)) + (height.saturating_sub(1))).max(1) as f32;

            for y in 0..height {
                for x in 0..width {
                    let px = img.get_pixel(x, y);
                    let a = px[3];
                    outer_alpha.push(a);
                    if a < 16 {
                        cloud_alpha.push(0);
                        continue;
                    }
                    // Recover exact anti-aliased white-cloud coverage from the reference coral
                    // gradient (#ff375f -> #fa243c -> #e01e37 along the main diagonal).
                    let t = ((x + y) as f32 / denom).clamp(0.0, 1.0);
                    let bg_g = if t <= 0.5 {
                        55.0 + (36.0 - 55.0) * (t * 2.0)
                    } else {
                        36.0 + (30.0 - 36.0) * ((t - 0.5) * 2.0)
                    };
                    let g = f32::from(px[1]);
                    let cov = ((g - bg_g) / (255.0 - bg_g)).clamp(0.0, 1.0);
                    // Suppress tiny compression noise (< 2.5%) on the pure gradient background.
                    let clean = if cov < 0.025 { 0.0 } else { cov };
                    cloud_alpha.push((clean * 255.0).round() as u8);
                }
            }

            Some(IconTemplate {
                width,
                height,
                outer_alpha,
                cloud_alpha,
            })
        })
        .as_ref()
}

/// Renders an in-memory RGBA icon (`size x size`) with a diagonal `start_rgb -> end_rgb`
/// rounded-square gradient background and crisp white SoundCloud emblem.
#[must_use]
pub fn render_gradient_app_icon_rgba(
    start_rgb: [u8; 3],
    end_rgb: [u8; 3],
    size: u32,
) -> Option<Vec<u8>> {
    if size == 0 {
        return None;
    }
    let tpl = icon_template()?;
    let w = tpl.width;
    let h = tpl.height;
    let denom = ((w.saturating_sub(1)) + (h.saturating_sub(1))).max(1) as f32;
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);

    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            let outer_a = tpl.outer_alpha[idx];
            if outer_a == 0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let t = ((x + y) as f32 / denom).clamp(0.0, 1.0);
            let bg_r = f32::from(start_rgb[0]) + (f32::from(end_rgb[0]) - f32::from(start_rgb[0])) * t;
            let bg_g = f32::from(start_rgb[1]) + (f32::from(end_rgb[1]) - f32::from(start_rgb[1])) * t;
            let bg_b = f32::from(start_rgb[2]) + (f32::from(end_rgb[2]) - f32::from(start_rgb[2])) * t;

            let cloud = f32::from(tpl.cloud_alpha[idx]) / 255.0;
            let r = (bg_r + (255.0 - bg_r) * cloud).round().clamp(0.0, 255.0) as u8;
            let g = (bg_g + (255.0 - bg_g) * cloud).round().clamp(0.0, 255.0) as u8;
            let b = (bg_b + (255.0 - bg_b) * cloud).round().clamp(0.0, 255.0) as u8;
            rgba.extend_from_slice(&[r, g, b, outer_a]);
        }
    }

    if size == w && size == h {
        return Some(rgba);
    }
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let resized = image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3);
    Some(resized.into_raw())
}

/// Creates a Win32 32-bit alpha-blended `HICON` from top-down RGBA bytes without leaking GDI bitmaps.
#[cfg(target_os = "windows")]
fn create_hicon_from_rgba(rgba: &[u8], width: u32, height: u32) -> Option<isize> {
    use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if rgba.len() != pixel_count.checked_mul(4)? || width == 0 || height == 0 {
        return None;
    }

    // Windows 32bpp icon color bitmaps use BGRA byte order.
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }
    // 1bpp AND mask stride is padded to 16-bit (2-byte) word boundaries per scanline; all zeros
    // defers transparency entirely to the 32bpp alpha channel.
    let mask_stride = ((width as usize).div_ceil(16)) * 2;
    let mask_bytes = vec![0u8; mask_stride * (height as usize)];

    // SAFETY: `bgra` and `mask_bytes` are valid initialized buffers sized for `width x height`
    // at 32bpp and 1bpp respectively; both GDI HBITMAP handles are unconditionally freed with
    // `DeleteObject` right after `CreateIconIndirect` copies them.
    #[allow(unsafe_code)]
    unsafe {
        let hbm_color = CreateBitmap(
            width as i32,
            height as i32,
            1,
            32,
            bgra.as_ptr().cast(),
        );
        if hbm_color.is_null() {
            return None;
        }
        let hbm_mask = CreateBitmap(
            width as i32,
            height as i32,
            1,
            1,
            mask_bytes.as_ptr().cast(),
        );
        if hbm_mask.is_null() {
            DeleteObject(hbm_color);
            return None;
        }
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(std::ptr::addr_of!(info));
        DeleteObject(hbm_color);
        DeleteObject(hbm_mask);
        if hicon.is_null() {
            None
        } else {
            Some(hicon as isize)
        }
    }
}

/// Discrete events originating from the system tray menu/icon or hardware media keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeEvent {
    /// A second launch always shows and focuses the main window.
    #[cfg(windows)]
    Activate,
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
    /// Global hotkey command to like/unlike the currently playing track while unfocused.
    GlobalLikeTrack,
}

/// Action bound to an OS-level global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalHotkeyAction {
    /// Toggle play/pause (`Ctrl+Alt+Space`).
    PlayPause,
    /// Skip to next track (`Ctrl+Alt+Right`).
    NextTrack,
    /// Previous track (`Ctrl+Alt+Left`).
    PrevTrack,
    /// Like or unlike the currently playing track (`Ctrl+Alt+L`).
    LikeTrack,
}

/// Platform-independent global hotkey specification (`modifiers` + virtual key code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalHotkeySpec {
    /// Stable Win32 hotkey ID (`1..=4`).
    pub id: i32,
    /// Human-readable shortcut label shown in Settings and the `?` Hotkeys modal.
    pub label: &'static str,
    /// Action emitted when triggered.
    pub action: GlobalHotkeyAction,
    /// Modifier bitmask (`MOD_ALT=1`, `MOD_CONTROL=2`, `MOD_SHIFT=4`, `MOD_WIN=8`).
    pub modifiers: u32,
    /// Virtual-key code (`VK_SPACE=0x20`, `VK_LEFT=0x25`, `VK_RIGHT=0x27`, `'L'=0x4C`).
    pub vk: u32,
}

/// Default global hotkeys registered when `AppSettings::global_hotkeys_enabled` is enabled.
pub const DEFAULT_GLOBAL_HOTKEYS: [GlobalHotkeySpec; 4] = [
    GlobalHotkeySpec {
        id: 1,
        label: "Ctrl+Alt+Space",
        action: GlobalHotkeyAction::PlayPause,
        modifiers: 0x0002 | 0x0001, // MOD_CONTROL | MOD_ALT
        vk: 0x20,                   // VK_SPACE
    },
    GlobalHotkeySpec {
        id: 2,
        label: "Ctrl+Alt+Right",
        action: GlobalHotkeyAction::NextTrack,
        modifiers: 0x0002 | 0x0001,
        vk: 0x27, // VK_RIGHT
    },
    GlobalHotkeySpec {
        id: 3,
        label: "Ctrl+Alt+Left",
        action: GlobalHotkeyAction::PrevTrack,
        modifiers: 0x0002 | 0x0001,
        vk: 0x25, // VK_LEFT
    },
    GlobalHotkeySpec {
        id: 4,
        label: "Ctrl+Alt+L",
        action: GlobalHotkeyAction::LikeTrack,
        modifiers: 0x0002 | 0x0001,
        vk: 0x4C, // 'L'
    },
];

/// Parses a human-readable hotkey string such as `"Ctrl+Alt+Space"` into `(modifiers, vk)`.
///
/// Rejects empty strings, missing non-modifier keys, or unknown tokens.
#[must_use]
pub fn parse_global_hotkey_spec(spec: &str) -> Option<(u32, u32)> {
    let mut mods: u32 = 0;
    let mut vk: Option<u32> = None;
    for raw in spec.split('+') {
        let tok = raw.trim();
        if tok.is_empty() {
            return None;
        }
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= 0x0002,
            "alt" => mods |= 0x0001,
            "shift" => mods |= 0x0004,
            "win" | "super" => mods |= 0x0008,
            "space" => {
                if vk.replace(0x20).is_some() {
                    return None;
                }
            }
            "left" | "arrowleft" => {
                if vk.replace(0x25).is_some() {
                    return None;
                }
            }
            "up" | "arrowup" => {
                if vk.replace(0x26).is_some() {
                    return None;
                }
            }
            "right" | "arrowright" => {
                if vk.replace(0x27).is_some() {
                    return None;
                }
            }
            "down" | "arrowdown" => {
                if vk.replace(0x28).is_some() {
                    return None;
                }
            }
            single if single.len() == 1 => {
                let b = single.as_bytes()[0].to_ascii_uppercase();
                if b.is_ascii_alphanumeric() {
                    if vk.replace(u32::from(b)).is_some() {
                        return None;
                    }
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let key = vk?;
    if mods == 0 {
        return None;
    }
    Some((mods, key))
}

/// Platform-independent physical window rectangle `(left, top, width, height)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    /// Left edge in screen coordinates.
    pub left: i32,
    /// Top edge in screen coordinates.
    pub top: i32,
    /// Outer width in physical pixels.
    pub width: i32,
    /// Outer height in physical pixels.
    pub height: i32,
}

/// Linearly interpolates between `from` and `to` using eased progress `t` clamped to `[0.0, 1.0]`.
#[must_use]
pub fn interpolate_window_rect(from: WindowRect, to: WindowRect, t: f32) -> WindowRect {
    let u = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mix = |a: i32, b: i32| (a as f32 + (b - a) as f32 * u).round() as i32;
    WindowRect {
        left: mix(from.left, to.left),
        top: mix(from.top, to.top),
        width: mix(from.width, to.width).max(120),
        height: mix(from.height, to.height).max(60),
    }
}

/// Clamps `rect` so it stays completely inside `work_area` (never hidden off-screen or under taskbar).
#[must_use]
pub fn clamp_rect_to_work_area(rect: WindowRect, work_area: WindowRect) -> WindowRect {
    let w = rect.width.clamp(120, work_area.width.max(120));
    let h = rect.height.clamp(60, work_area.height.max(60));
    let max_left = work_area.left + (work_area.width - w).max(0);
    let max_top = work_area.top + (work_area.height - h).max(0);
    WindowRect {
        left: rect.left.clamp(work_area.left, max_left),
        top: rect.top.clamp(work_area.top, max_top),
        width: w,
        height: h,
    }
}

/// Computes the target floating Mini-Player rectangle anchored neatly inside the current window
/// (bottom-right area) and clamped to the monitor work area when provided.
#[must_use]
pub fn compute_mini_target_rect(
    anchor: WindowRect,
    mini_w_px: i32,
    mini_h_px: i32,
    work_area: Option<WindowRect>,
) -> WindowRect {
    let w = mini_w_px.max(240);
    let h = mini_h_px.max(90);
    let raw = WindowRect {
        left: anchor.left + anchor.width - w - 20,
        top: anchor.top + anchor.height - h - 20,
        width: w,
        height: h,
    };
    match work_area {
        Some(wa) => clamp_rect_to_work_area(raw, wa),
        None => raw,
    }
}

/// Saved native window rectangle and maximized state for restoring cleanly out of Mini-Player mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedWindowBounds {
    /// Window left edge in physical screen coordinates.
    pub left: i32,
    /// Window top edge in physical screen coordinates.
    pub top: i32,
    /// Window outer width in physical pixels.
    pub width: i32,
    /// Window outer height in physical pixels.
    pub height: i32,
    /// Whether the window was maximized prior to entering Mini-Player.
    pub was_maximized: bool,
}

impl SavedWindowBounds {
    /// Returns the physical [`WindowRect`] representation of this saved window state.
    #[must_use]
    pub const fn as_rect(self) -> WindowRect {
        WindowRect {
            left: self.left,
            top: self.top,
            width: self.width,
            height: self.height,
        }
    }
}

#[cfg(target_os = "windows")]
struct GlobalHotkeyWorker {
    thread_id: u32,
    join: Option<std::thread::JoinHandle<()>>,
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
    #[cfg(target_os = "windows")]
    owned_small_icon: Option<isize>,
    #[cfg(target_os = "windows")]
    owned_big_icon: Option<isize>,
    #[cfg(target_os = "windows")]
    hotkey_worker: Option<GlobalHotkeyWorker>,
    saved_window_bounds: Option<SavedWindowBounds>,
    applied_window_icon_gradient: Option<([u8; 3], [u8; 3])>,
    applied_tray_icon_gradient: Option<([u8; 3], [u8; 3])>,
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
            #[cfg(target_os = "windows")]
            owned_small_icon: None,
            #[cfg(target_os = "windows")]
            owned_big_icon: None,
            #[cfg(target_os = "windows")]
            hotkey_worker: None,
            saved_window_bounds: None,
            applied_window_icon_gradient: None,
            applied_tray_icon_gradient: None,
        }
    }

    /// Initializes the Windows system tray icon and context menu (idempotent).
    #[cfg(target_os = "windows")]
    pub fn init_tray(&mut self, start_rgb: [u8; 3], end_rgb: [u8; 3]) {
        use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

        if self.tray.is_some() {
            return;
        }

        let Some(rgba32) = render_gradient_app_icon_rgba(start_rgb, end_rgb, 32) else {
            tracing::warn!("failed to render dynamic tray icon");
            return;
        };
        let icon = match tray_icon::Icon::from_rgba(rgba32, 32, 32) {
            Ok(ic) => ic,
            Err(e) => {
                tracing::warn!(error = %e, "failed to create tray icon handle");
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
            Ok(tray) => {
                self.tray = Some(tray);
                self.applied_tray_icon_gradient = Some((start_rgb, end_rgb));
            }
            Err(e) => tracing::warn!(error = %e, "failed to create system tray icon"),
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn init_tray(&mut self, _start_rgb: [u8; 3], _end_rgb: [u8; 3]) {}

    /// Dynamically updates the Windows taskbar/window icons (`ICON_SMALL` + `ICON_BIG`) and
    /// system tray icon to match `(start_rgb, end_rgb)`. Deduplicated so identical gradients
    /// perform zero GDI work, and previously owned `HICON` handles are cleanly destroyed.
    #[cfg(target_os = "windows")]
    pub fn update_app_icon(&mut self, start_rgb: [u8; 3], end_rgb: [u8; 3]) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DestroyIcon, SendMessageW, HICON, ICON_BIG, ICON_SMALL, WM_SETICON,
        };

        let key = (start_rgb, end_rgb);
        let need_tray = self.tray.is_some() && self.applied_tray_icon_gradient != Some(key);
        let need_window = self.hwnd.is_some_and(|h| h != 0)
            && self.applied_window_icon_gradient != Some(key);

        if !need_tray && !need_window {
            return;
        }

        let rgba32 = render_gradient_app_icon_rgba(start_rgb, end_rgb, 32);

        if need_tray
            && let (Some(tray), Some(bytes)) = (self.tray.as_ref(), rgba32.as_ref())
            && let Ok(ic) = tray_icon::Icon::from_rgba(bytes.clone(), 32, 32)
        {
            if let Err(e) = tray.set_icon(Some(ic)) {
                tracing::debug!(error = %e, "failed to update dynamic tray icon");
            } else {
                self.applied_tray_icon_gradient = Some(key);
            }
        }

        if need_window && let Some(raw_hwnd) = self.hwnd.filter(|&h| h != 0) {
            let hwnd = raw_hwnd as HWND;
            let new_small = rgba32
                .as_deref()
                .and_then(|b| create_hicon_from_rgba(b, 32, 32));
            let new_big = render_gradient_app_icon_rgba(start_rgb, end_rgb, 64)
                .as_deref()
                .and_then(|b| create_hicon_from_rgba(b, 64, 64));

            if let Some(h_small) = new_small {
                // SAFETY: `hwnd` is a non-zero live window handle on the UI thread and `h_small`
                // is a valid HICON just created by `CreateIconIndirect`. The previous owned HICON
                // is destroyed strictly after `WM_SETICON` replaces it.
                #[allow(unsafe_code)]
                unsafe {
                    SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, h_small);
                    if let Some(old) = self.owned_small_icon.replace(h_small) {
                        DestroyIcon(old as HICON);
                    }
                }
            }
            if let Some(h_big) = new_big {
                // SAFETY: Same as `ICON_SMALL` above for `ICON_BIG` (64x64 taskbar/Alt-Tab icon).
                #[allow(unsafe_code)]
                unsafe {
                    SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, h_big);
                    if let Some(old) = self.owned_big_icon.replace(h_big) {
                        DestroyIcon(old as HICON);
                    }
                }
            }
            if new_small.is_some() || new_big.is_some() {
                self.applied_window_icon_gradient = Some(key);
            }
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn update_app_icon(&mut self, start_rgb: [u8; 3], end_rgb: [u8; 3]) {
        let key = (start_rgb, end_rgb);
        self.applied_window_icon_gradient = Some(key);
        self.applied_tray_icon_gradient = Some(key);
    }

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

    /// Returns `true` when the main window is minimized (iconic) on Windows.
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn is_window_minimized(&self) -> bool {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;

        let Some(raw) = self.hwnd else {
            return false;
        };
        if raw == 0 {
            return false;
        }
        let hwnd = raw as HWND;

        // SAFETY: `hwnd` came from the active `iced` main window handle and is checked non-zero;
        // Win32 `IsIconic` safely returns 0 for stale or invalid handles.
        #[allow(unsafe_code)]
        unsafe {
            IsIconic(hwnd) != 0
        }
    }

    /// Returns `false` on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    #[must_use]
    pub fn is_window_minimized(&self) -> bool {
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

    /// Returns the saved pre-Mini-Player bounds without clearing them.
    #[must_use]
    pub const fn saved_window_bounds(&self) -> Option<SavedWindowBounds> {
        self.saved_window_bounds
    }

    /// Reads the current live physical window rectangle via Win32 `GetWindowRect`.
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn get_current_window_rect(&self) -> Option<WindowRect> {
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

        let raw = self.hwnd.filter(|&h| h != 0)?;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `raw` is a valid non-zero main HWND and `&mut rect` is properly initialized.
        #[allow(unsafe_code)]
        let ok = unsafe { GetWindowRect(raw as HWND, std::ptr::addr_of_mut!(rect)) != 0 };
        ok.then(|| WindowRect {
            left: rect.left,
            top: rect.top,
            width: (rect.right - rect.left).max(120),
            height: (rect.bottom - rect.top).max(60),
        })
    }

    /// Returns `None` on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    #[must_use]
    pub fn get_current_window_rect(&self) -> Option<WindowRect> {
        None
    }

    /// Returns the work-area rectangle (excluding taskbar) for the monitor containing `rect`.
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn get_monitor_work_area(&self, rect: WindowRect) -> Option<WindowRect> {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };

        let probe = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.left + rect.width,
            bottom: rect.top + rect.height,
        };
        // SAFETY: `probe` is an initialized POD `RECT`; `MONITOR_DEFAULTTONEAREST` always picks a monitor.
        #[allow(unsafe_code)]
        let hmon = unsafe { MonitorFromRect(std::ptr::addr_of!(probe), MONITOR_DEFAULTTONEAREST) };
        if hmon.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rcWork: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dwFlags: 0,
        };
        // SAFETY: `hmon` is non-null and `info.cbSize` matches `size_of::<MONITORINFO>()`.
        #[allow(unsafe_code)]
        let ok = unsafe { GetMonitorInfoW(hmon, std::ptr::addr_of_mut!(info)) != 0 };
        ok.then(|| WindowRect {
            left: info.rcWork.left,
            top: info.rcWork.top,
            width: (info.rcWork.right - info.rcWork.left).max(320),
            height: (info.rcWork.bottom - info.rcWork.top).max(200),
        })
    }

    /// Returns `None` on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    #[must_use]
    pub fn get_monitor_work_area(&self, _rect: WindowRect) -> Option<WindowRect> {
        None
    }

    /// Returns the active window's DPI scale factor (`1.0` at 96 DPI, `1.25` at 120 DPI, etc.).
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn dpi_scale(&self) -> f32 {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;

        let Some(raw) = self.hwnd.filter(|&h| h != 0) else {
            return 1.0;
        };
        // SAFETY: `raw` is a valid non-zero main HWND; `GetDpiForWindow` returns 0 on error.
        #[allow(unsafe_code)]
        let dpi = unsafe { GetDpiForWindow(raw as HWND) };
        if (48..=480).contains(&dpi) {
            dpi as f32 / 96.0
        } else {
            1.0
        }
    }

    /// Returns `1.0` on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    #[must_use]
    pub fn dpi_scale(&self) -> f32 {
        1.0
    }

    /// Smoothly positions and resizes the main window without stealing OS focus.
    #[cfg(target_os = "windows")]
    pub fn set_window_rect_no_activate(&self, rect: WindowRect, topmost: bool) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
        };

        let Some(raw) = self.hwnd.filter(|&h| h != 0) else {
            return;
        };
        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: `raw` is a valid non-zero main HWND on the UI thread.
        #[allow(unsafe_code)]
        unsafe {
            SetWindowPos(
                raw as HWND,
                insert_after,
                rect.left,
                rect.top,
                rect.width.max(120),
                rect.height.max(60),
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn set_window_rect_no_activate(&self, _rect: WindowRect, _topmost: bool) {}

    /// Captures the current full window bounds (and maximized state) before entering Mini-Player.
    /// Does not overwrite an already-saved full-window rect if toggled rapidly mid-transition.
    #[cfg(target_os = "windows")]
    pub fn capture_window_bounds(&mut self) {
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, ShowWindow, SW_RESTORE,
        };

        if self.saved_window_bounds.is_some() {
            return;
        }
        let Some(raw) = self.hwnd.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = raw as HWND;
        let was_maximized = self.is_window_maximized();
        if was_maximized {
            // SAFETY: Valid main window handle on UI thread; restore before capturing normal rect.
            #[allow(unsafe_code)]
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
            }
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `hwnd` is non-zero and `&mut rect` is a valid initialized `RECT`.
        #[allow(unsafe_code)]
        let ok = unsafe { GetWindowRect(hwnd, std::ptr::addr_of_mut!(rect)) != 0 };
        if ok {
            let w = (rect.right - rect.left).max(860);
            let h = (rect.bottom - rect.top).max(540);
            self.saved_window_bounds = Some(SavedWindowBounds {
                left: rect.left,
                top: rect.top,
                width: w,
                height: h,
                was_maximized,
            });
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn capture_window_bounds(&mut self) {}

    /// Toggles Windows `HWND_TOPMOST` / `HWND_NOTOPMOST` z-order without moving or resizing.
    #[cfg(target_os = "windows")]
    pub fn set_always_on_top(&self, topmost: bool) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };

        let Some(raw) = self.hwnd.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = raw as HWND;
        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: Valid main window handle on UI thread; `SWP_NOMOVE | SWP_NOSIZE` only updates z-order.
        #[allow(unsafe_code)]
        unsafe {
            SetWindowPos(
                hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn set_always_on_top(&self, _topmost: bool) {}

    /// Restores the previously captured full window position, size, and maximized state.
    #[cfg(target_os = "windows")]
    pub fn restore_saved_window_bounds(&mut self) -> Option<SavedWindowBounds> {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, ShowWindow, HWND_NOTOPMOST, SWP_SHOWWINDOW, SW_MAXIMIZE,
        };

        let saved = self.saved_window_bounds.take()?;
        let Some(raw) = self.hwnd.filter(|&h| h != 0) else {
            return Some(saved);
        };
        let hwnd = raw as HWND;
        // SAFETY: Valid main window handle on UI thread; restores previous normal rect and z-order.
        #[allow(unsafe_code)]
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_NOTOPMOST,
                saved.left,
                saved.top,
                saved.width,
                saved.height,
                SWP_SHOWWINDOW,
            );
            if saved.was_maximized {
                ShowWindow(hwnd, SW_MAXIMIZE);
            }
        }
        Some(saved)
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn restore_saved_window_bounds(&mut self) -> Option<SavedWindowBounds> {
        self.saved_window_bounds.take()
    }

    /// Registers or unregisters OS-level Windows global hotkeys cleanly on a dedicated 0% CPU
    /// `GetMessageW` worker thread. Returns human-readable labels for any shortcuts that conflicted.
    #[cfg(target_os = "windows")]
    pub fn set_global_hotkeys_enabled(&mut self, enabled: bool) -> Vec<String> {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

        if !enabled {
            self.stop_global_hotkeys();
            return Vec::new();
        }
        if self.hotkey_worker.is_some() {
            return Vec::new();
        }

        let (init_tx, init_rx) = std::sync::mpsc::channel::<(u32, Vec<String>)>();
        let join = std::thread::Builder::new()
            .name("sc-global-hotkeys".to_string())
            .spawn(move || {
                // SAFETY: `GetCurrentThreadId` has no preconditions.
                #[allow(unsafe_code)]
                let tid = unsafe { GetCurrentThreadId() };
                let mut registered_ids = Vec::with_capacity(DEFAULT_GLOBAL_HOTKEYS.len());
                let mut conflicts = Vec::new();

                for spec in DEFAULT_GLOBAL_HOTKEYS {
                    let (mods, vk) =
                        parse_global_hotkey_spec(spec.label).unwrap_or((spec.modifiers, spec.vk));
                    // SAFETY: Passing null `HWND` binds the hotkey to this dedicated thread's message queue.
                    #[allow(unsafe_code)]
                    let ok = unsafe {
                        RegisterHotKey(
                            std::ptr::null_mut(),
                            spec.id,
                            mods | MOD_NOREPEAT,
                            vk,
                        ) != 0
                    };
                    if ok {
                        registered_ids.push(spec.id);
                    } else {
                        tracing::warn!(shortcut = spec.label, "global hotkey already in use by another app");
                        conflicts.push(spec.label.to_string());
                    }
                }

                let _ = init_tx.send((tid, conflicts));

                if !registered_ids.is_empty() {
                    // SAFETY: Win32 `MSG` is a plain-old-data C struct valid when all-zeroed.
                    #[allow(unsafe_code)]
                    let mut msg: MSG = unsafe { std::mem::zeroed() };
                    loop {
                        // SAFETY: `&mut msg` is a valid initialized `MSG`; `GetMessageW` sleeps at 0% CPU.
                        #[allow(unsafe_code)]
                        let status = unsafe { GetMessageW(std::ptr::addr_of_mut!(msg), std::ptr::null_mut(), 0, 0) };
                        if status <= 0 {
                            break;
                        }
                        if msg.message == WM_HOTKEY {
                            let id = msg.wParam as i32;
                            if let Some(spec) = DEFAULT_GLOBAL_HOTKEYS.iter().find(|s| s.id == id) {
                                let ev = match spec.action {
                                    GlobalHotkeyAction::PlayPause => NativeEvent::MediaToggle,
                                    GlobalHotkeyAction::NextTrack => NativeEvent::MediaNext,
                                    GlobalHotkeyAction::PrevTrack => NativeEvent::MediaPrevious,
                                    GlobalHotkeyAction::LikeTrack => NativeEvent::GlobalLikeTrack,
                                };
                                emit_native_event(ev);
                            }
                        }
                    }
                    for id in registered_ids {
                        // SAFETY: Unregisters every hotkey ID registered by this thread above.
                        #[allow(unsafe_code)]
                        unsafe {
                            let _ = UnregisterHotKey(std::ptr::null_mut(), id);
                        }
                    }
                }
            });

        let Ok(handle) = join else {
            tracing::warn!("failed to spawn global hotkey listener thread");
            return vec!["listener thread".to_string()];
        };
        match init_rx.recv_timeout(Duration::from_secs(2)) {
            Ok((tid, conflicts)) => {
                if conflicts.len() < DEFAULT_GLOBAL_HOTKEYS.len() {
                    self.hotkey_worker = Some(GlobalHotkeyWorker {
                        thread_id: tid,
                        join: Some(handle),
                    });
                } else {
                    // All hotkeys conflicted; thread already exited.
                    let _ = handle.join();
                }
                conflicts
            }
            Err(_) => {
                // SAFETY: Fallback cleanup if startup handshake timed out.
                let _ = handle.join();
                vec!["initialization timeout".to_string()]
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn stop_global_hotkeys(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

        if let Some(mut worker) = self.hotkey_worker.take() {
            // SAFETY: Posts `WM_QUIT` to our own dedicated hotkey thread so `GetMessageW` returns 0
            // and unregisters every hotkey cleanly before joining.
            #[allow(unsafe_code)]
            unsafe {
                let _ = PostThreadMessageW(worker.thread_id, WM_QUIT, 0, 0);
            }
            if let Some(handle) = worker.join.take() {
                let _ = handle.join();
            }
        }
    }

    /// No-op on non-Windows targets.
    #[cfg(not(target_os = "windows"))]
    pub fn set_global_hotkeys_enabled(&mut self, _enabled: bool) -> Vec<String> {
        Vec::new()
    }

    /// Releases SMTC, system tray, global hotkeys, and owned Win32 icon handles cleanly before exit.
    pub fn shutdown(&mut self) {
        #[cfg(target_os = "windows")]
        {
            self.stop_global_hotkeys();
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DestroyIcon, SendMessageW, HICON, ICON_BIG, ICON_SMALL, WM_SETICON,
            };

            if let Some(mut controls) = self.smtc.take() {
                let _ = controls.set_playback(souvlaki::MediaPlayback::Stopped);
                let _ = controls.detach();
            }
            drop(self.tray.take());

            if let Some(old_small) = self.owned_small_icon.take() {
                // SAFETY: Detaches our owned icon from `hwnd` (if still present) before freeing.
                #[allow(unsafe_code)]
                unsafe {
                    if let Some(raw) = self.hwnd.filter(|&h| h != 0) {
                        SendMessageW(raw as HWND, WM_SETICON, ICON_SMALL as usize, 0);
                    }
                    DestroyIcon(old_small as HICON);
                }
            }
            if let Some(old_big) = self.owned_big_icon.take() {
                // SAFETY: Detaches our owned icon from `hwnd` (if still present) before freeing.
                #[allow(unsafe_code)]
                unsafe {
                    if let Some(raw) = self.hwnd.filter(|&h| h != 0) {
                        SendMessageW(raw as HWND, WM_SETICON, ICON_BIG as usize, 0);
                    }
                    DestroyIcon(old_big as HICON);
                }
            }
        }
        self.applied_window_icon_gradient = None;
        self.applied_tray_icon_gradient = None;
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

    #[test]
    fn render_gradient_app_icon_builds_rgba_with_gradient_and_white_emblem() {
        let start = [0xFF, 0x55, 0x00];
        let end = [0x4E, 0x83, 0xDB];

        let icon32 = render_gradient_app_icon_rgba(start, end, 32);
        assert!(icon32.is_some());
        if let Some(buf) = icon32 {
            assert_eq!(buf.len(), 32 * 32 * 4);
            // Outer rounded-square corner must remain transparent.
            assert_eq!(buf[3], 0);
        }

        let icon64 = render_gradient_app_icon_rgba(start, end, 64);
        assert!(icon64.is_some());
        if let Some(buf) = icon64 {
            assert_eq!(buf.len(), 64 * 64 * 4);
            // Top-left interior pixel reflects `start` (orange: R > B).
            let tl = (10 * 64 + 10) * 4;
            assert!(buf[tl] > buf[tl + 2]);
            // Bottom-right interior pixel reflects `end` (blue: B > R).
            let br = (53 * 64 + 53) * 4;
            assert!(buf[br + 2] > buf[br]);
            // Crisp white SoundCloud cloud pixels exist in the interior.
            let has_white = buf
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] >= 250 && p[1] >= 250 && p[2] >= 250 && p[3] >= 250);
            assert!(has_white);
        }

        assert!(render_gradient_app_icon_rgba(start, end, 0).is_none());
    }

    #[test]
    fn global_hotkey_spec_parser_validates_modifiers_and_keys() {
        for spec in DEFAULT_GLOBAL_HOTKEYS {
            assert_eq!(
                parse_global_hotkey_spec(spec.label),
                Some((spec.modifiers, spec.vk))
            );
        }
        assert_eq!(parse_global_hotkey_spec("Ctrl+Shift+M"), Some((0x0002 | 0x0004, u32::from(b'M'))));
        // Must require at least one modifier and exactly one key.
        assert_eq!(parse_global_hotkey_spec("Space"), None);
        assert_eq!(parse_global_hotkey_spec("Ctrl+Alt"), None);
        assert_eq!(parse_global_hotkey_spec("Ctrl+A+B"), None);
        assert_eq!(parse_global_hotkey_spec("Ctrl+UnknownKey"), None);
        assert_eq!(parse_global_hotkey_spec(""), None);
    }

    #[test]
    fn mini_player_window_rect_interpolation_and_monitor_clamping() {
        let full = WindowRect {
            left: 100,
            top: 80,
            width: 1280,
            height: 780,
        };
        let wa = WindowRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1040,
        };
        let mini = compute_mini_target_rect(full, 392, 114, Some(wa));
        assert_eq!(mini.width, 392);
        assert_eq!(mini.height, 114);
        assert!(mini.left >= wa.left && mini.left + mini.width <= wa.left + wa.width);
        assert!(mini.top >= wa.top && mini.top + mini.height <= wa.top + wa.height);

        let mid = interpolate_window_rect(full, mini, 0.5);
        assert!(mid.width < full.width && mid.width > mini.width);
        assert!(mid.height < full.height && mid.height > mini.height);
        assert_eq!(interpolate_window_rect(full, mini, 0.0), full);
        assert_eq!(interpolate_window_rect(full, mini, 1.0), mini);

        // Off-screen anchor clamps safely back inside monitor work area.
        let off = WindowRect {
            left: 1800,
            top: 1000,
            width: 600,
            height: 400,
        };
        let clamped = compute_mini_target_rect(off, 392, 114, Some(wa));
        assert_eq!(clamped.left + clamped.width, wa.left + wa.width);
        assert_eq!(clamped.top + clamped.height, wa.top + wa.height);
    }
}
