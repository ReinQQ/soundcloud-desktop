//! Unified, zero-idle-cost motion engine driving UI transitions from a single 60 fps clock.
//!
//! All animations are strictly bounded in duration or energy-gated and settle to `active = false`,
//! allowing `ScApp::subscription()` to drop the 16ms timer completely when idle, paused, or hidden.

use iced::Color;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const MAX_SPRING_DT: f32 = 0.05;
const MAX_LIKE_POPS: usize = 8;

/// Duration of the heart like bounce pop (`1.0 -> 1.16 -> 1.0`).
pub const LIKE_POP_DURATION: Duration = Duration::from_millis(280);
/// Duration of the waveform bar reveal when a new track's peaks arrive.
pub const WAVEFORM_REVEAL_DURATION: Duration = Duration::from_millis(280);
/// Duration of the waveform hover hairline/preview fade.
pub const WAVEFORM_HOVER_DURATION: Duration = Duration::from_millis(160);
/// Duration of left-sidebar active pill glide and tint crossfade.
pub const SIDEBAR_GLIDE_DURATION: Duration = Duration::from_millis(220);
/// Duration of route entrance fade and upward slide (`8px -> 0`).
pub const ROUTE_ENTER_DURATION: Duration = Duration::from_millis(260);
/// Duration of shuffle and repeat tint transitions.
const TINT_DURATION: Duration = Duration::from_millis(260);
/// Duration of the clipped right-hand queue drawer slide (`0 <-> 296px`).
pub const QUEUE_SLIDE_DURATION: Duration = Duration::from_millis(290);
/// Duration of modal backdrop fade and vertical card settle (open).
pub const MODAL_ENTER_DURATION: Duration = Duration::from_millis(220);
/// Duration of modal backdrop fade and vertical card exit (close).
pub const MODAL_EXIT_DURATION: Duration = Duration::from_millis(190);
/// Duration of floating popovers (EQ popover & account menu) open/close animation.
pub const POPOVER_DURATION: Duration = Duration::from_millis(180);
/// Duration of Compact Mini-Player enter/exit bounds & content transition.
pub const MINI_PLAYER_DURATION: Duration = Duration::from_millis(210);
/// Duration of switch thumb slide animation.
pub const TOGGLE_SLIDE_DURATION: Duration = Duration::from_millis(200);
/// Duration of bottom toast slide-up fade.
pub const TOAST_ENTER_DURATION: Duration = Duration::from_millis(220);
/// Duration of the circular play/pause crossfade and pulse.
pub const PLAY_MORPH_DURATION: Duration = Duration::from_millis(200);
/// Duration of shelf card hover scrim fade-in.
pub const CARD_HOVER_IN_DURATION: Duration = Duration::from_millis(180);
/// Duration of shelf card hover scrim fade-out.
pub const CARD_HOVER_OUT_DURATION: Duration = Duration::from_millis(180);
/// Duration of smooth 2-color accent gradient interpolation on preset or cover change.
pub const ACCENT_TRANSITION_DURATION: Duration = Duration::from_millis(520);

const POPOVER_EXIT: Duration = Duration::from_millis(150);
const TOAST_EXIT: Duration = Duration::from_millis(190);
const ARTWORK_LIMIT: usize = crate::artwork::MAX_TEXTURE_ENTRIES;
const HOVER_LIMIT: usize = 8;
const SCROLL_DURATION: Duration = Duration::from_millis(300);

/// Easing function used by [`Tween`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Easing {
    /// Smooth cubic ease-out (`1 - (1 - t)^3`).
    #[default]
    OutCubic,
    /// Snappy exponential ease-out resembling `cubic-bezier(0.16, 1, 0.3, 1)`.
    OutExpo,
    /// Smooth deceleration with a long tail.
    OutQuart,
    /// Longer tail for small spatial adjustments.
    OutQuint,
    /// Soft acceleration and deceleration.
    InOutCubic,
    /// Low-contrast ambient transitions.
    InOutSine,
    /// Unshaped clock for per-bar stagger and pulse envelopes.
    Linear,
}

/// Clamps `t` to `[0.0, 1.0]`, replacing non-finite values with `0.0`.
#[must_use]
pub fn clamp01(t: f32) -> f32 {
    if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Ease-out cubic curve (`1 - (1 - t)^3`), clamped strictly to `[0.0, 1.0]`.
#[must_use]
pub fn ease_out_cubic(t: f32) -> f32 {
    let x = clamp01(t);
    1.0 - (1.0 - x).powi(3)
}

/// Quartic deceleration.
pub fn ease_out_quart(t: f32) -> f32 {
    1.0 - (1.0 - clamp01(t)).powi(4)
}

/// Quintic deceleration.
pub fn ease_out_quint(t: f32) -> f32 {
    1.0 - (1.0 - clamp01(t)).powi(5)
}

/// Symmetric cubic easing.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let x = clamp01(t);
    if x < 0.5 {
        4.0 * x.powi(3)
    } else {
        1.0 - 4.0 * (1.0 - x).powi(3)
    }
}

/// Cosine interpolation with zero endpoint slopes.
pub fn ease_in_out_sine(t: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * clamp01(t)).cos()
}

/// Snappy exponential ease-out curve resembling `cubic-bezier(0.16, 1, 0.3, 1)`,
/// normalized so `f(0) = 0.0` and `f(1) = 1.0`.
#[must_use]
pub fn ease_out_expo(t: f32) -> f32 {
    let x = clamp01(t);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let norm = 1.0 - 2.0_f32.powf(-10.0);
    ((1.0 - 2.0_f32.powf(-10.0 * x)) / norm).clamp(0.0, 1.0)
}

/// Linearly interpolates between `a` and `b` using `t` clamped to `[0.0, 1.0]`.
#[must_use]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    let u = clamp01(t);
    if u <= 0.0 {
        return a;
    }
    if u >= 1.0 {
        return b;
    }
    a + (b - a) * u
}

/// Linearly interpolates two RGBA colors channel-by-channel.
#[must_use]
pub fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let u = clamp01(t);
    if u <= 0.0 {
        return a;
    }
    if u >= 1.0 {
        return b;
    }
    Color::from_rgba(
        (a.r + (b.r - a.r) * u).clamp(0.0, 1.0),
        (a.g + (b.g - a.g) * u).clamp(0.0, 1.0),
        (a.b + (b.b - a.b) * u).clamp(0.0, 1.0),
        (a.a + (b.a - a.a) * u).clamp(0.0, 1.0),
    )
}

/// Scale factor for the tactile heart pop (`1.0 -> 1.16 -> 1.0`) over normalized `progress`.
#[must_use]
pub fn heart_pop_scale(progress: f32) -> f32 {
    let p = clamp01(progress);
    if p <= 0.0 || p >= 1.0 {
        return 1.0;
    }
    1.0 + 0.16 * ease_in_out_sine(if p < 0.4 { p / 0.4 } else { (1.0 - p) / 0.6 })
}

/// Maps normalized waveform reveal progress `[0.0, 1.0]` to bar-height scale `[0.12, 1.0]`.
#[must_use]
pub fn waveform_reveal_scale(progress: f32) -> f32 {
    lerp(0.12, 1.0, ease_out_quart(progress))
}

/// Fixed-duration eased tween guaranteed to settle cleanly to `active = false`.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    start: f32,
    target: f32,
    current: f32,
    last_step: Instant,
    elapsed: Duration,
    duration: Duration,
    easing: Easing,
    active: bool,
}

impl Tween {
    /// Creates a settled tween parked at `initial`.
    #[must_use]
    pub fn settled(initial: f32) -> Self {
        let v = if initial.is_finite() { initial } else { 0.0 };
        Self {
            start: v,
            target: v,
            current: v,
            last_step: Instant::now(),
            elapsed: Duration::ZERO,
            duration: Duration::ZERO,
            easing: Easing::OutCubic,
            active: false,
        }
    }

    /// Starts animating from the current interpolated value toward `target` using `OutCubic`.
    pub fn go(&mut self, target: f32, duration: Duration, now: Instant) {
        self.go_eased(target, duration, Easing::OutCubic, now);
    }

    /// Starts animating from the current interpolated value toward `target` using `easing`.
    pub fn go_eased(&mut self, target: f32, duration: Duration, easing: Easing, now: Instant) {
        let safe_target = if target.is_finite() { target } else { self.current };
        if (self.target - safe_target).abs() < 1e-4 && self.active {
            return;
        }
        if (self.current - safe_target).abs() < 1e-4 || duration.is_zero() {
            self.snap(safe_target);
            return;
        }
        self.start = self.current;
        self.target = safe_target;
        self.last_step = now;
        self.elapsed = Duration::ZERO;
        self.duration = duration;
        self.easing = easing;
        self.active = true;
    }

    /// Restarts unconditionally from `from` to `to` over `duration` using `easing`.
    pub fn restart_eased(
        &mut self,
        from: f32,
        to: f32,
        duration: Duration,
        easing: Easing,
        now: Instant,
    ) {
        let f = if from.is_finite() { from } else { 0.0 };
        let t = if to.is_finite() { to } else { f };
        if duration.is_zero() {
            self.snap(t);
            return;
        }
        self.start = f;
        self.target = t;
        self.current = f;
        self.last_step = now;
        self.elapsed = Duration::ZERO;
        self.duration = duration;
        self.easing = easing;
        self.active = true;
    }

    /// Immediately jumps to `value` and stops animating.
    pub fn snap(&mut self, value: f32) {
        let v = if value.is_finite() { value } else { 0.0 };
        self.start = v;
        self.target = v;
        self.current = v;
        self.duration = Duration::ZERO;
        self.active = false;
    }

    /// Finishes any in-flight motion at its target value.
    pub fn settle(&mut self) {
        if self.active {
            self.snap(self.target);
        }
    }

    /// Advances the tween to `now`, returning `true` if still animating.
    pub fn step(&mut self, now: Instant) -> bool {
        if !self.active {
            return false;
        }
        let dur = self.duration.as_secs_f32();
        if dur <= 0.0 {
            self.snap(self.target);
            return false;
        }
        let dt = now.saturating_duration_since(self.last_step);
        self.last_step = self.last_step.max(now);
        self.elapsed += dt.min(Duration::from_millis(50));
        let raw = self.elapsed.as_secs_f32() / dur;
        if raw >= 1.0 {
            self.snap(self.target);
            return false;
        }
        let eased = match self.easing {
            Easing::OutCubic => ease_out_cubic(raw),
            Easing::OutExpo => ease_out_expo(raw),
            Easing::OutQuart => ease_out_quart(raw),
            Easing::OutQuint => ease_out_quint(raw),
            Easing::InOutCubic => ease_in_out_cubic(raw),
            Easing::InOutSine => ease_in_out_sine(raw),
            Easing::Linear => raw,
        };
        let next = self.start + (self.target - self.start) * eased;
        self.current = if next.is_finite() { next } else { self.target };
        true
    }

    /// Release a retained overlay at zero, including an immediate reversal before frame one.
    pub fn clear_if_closed<T>(&self, content: &mut Option<T>) {
        if self.closed() {
            *content = None;
        }
    }

    /// True only when a closing transition has reached zero.
    pub fn closed(&self) -> bool {
        !self.active && self.current == 0.0
    }

    /// Returns the current interpolated value.
    #[must_use]
    pub const fn value(&self) -> f32 {
        self.current
    }

    /// Returns the target endpoint.
    #[must_use]
    pub const fn target(&self) -> f32 {
        self.target
    }

    /// Returns whether this tween is currently running.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }
}

/// Damped harmonic spring for tactile, clamped-`dt` motion that settles cleanly to rest.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    omega: f32,
    active: bool,
}

impl Spring {
    /// Creates a settled spring parked at `initial`.
    #[must_use]
    pub fn critical(initial: f32, omega: f32) -> Self {
        let v = if initial.is_finite() { initial } else { 0.0 };
        Self {
            value: v,
            velocity: 0.0,
            target: v,
            omega: omega.clamp(1.0, 60.0),
            active: false,
        }
    }

    /// Retargets the spring toward `target`.
    pub fn set_target(&mut self, target: f32) {
        let safe = if target.is_finite() { target } else { self.value };
        if (safe - self.value) * self.velocity <= 0.0 {
            self.velocity = 0.0;
        }
        self.target = safe;
        if (self.value - safe).abs() > 0.001 || self.velocity.abs() > 0.005 {
            self.active = true;
        }
    }

    /// Immediately parks at `target` with zero velocity.
    pub fn snap(&mut self, target: f32) {
        let safe = if target.is_finite() { target } else { 0.0 };
        self.value = safe;
        self.target = safe;
        self.velocity = 0.0;
        self.active = false;
    }

    /// Integrates one step using `dt_secs` clamped to `MAX_SPRING_DT`.
    pub fn step(&mut self, dt_secs: f32) -> bool {
        if !self.active {
            return false;
        }
        let dt = if dt_secs.is_finite() && dt_secs > 0.0 {
            dt_secs.min(MAX_SPRING_DT)
        } else {
            return self.active;
        };
        // Exact solution of the critically damped oscillator. Bound incoming
        // velocity when retargeted close to rest so we cannot pass the endpoint.
        let x = self.value - self.target;
        let w = self.omega;
        let v = self.velocity.clamp(-w * x.abs(), w * x.abs());
        let decay = (-w * dt).exp();
        let c = v + w * x;
        self.value = self.target + (x + c * dt) * decay;
        self.velocity = (v - w * c * dt) * decay;
        if !self.value.is_finite() || !self.velocity.is_finite() {
            self.snap(self.target);
            return false;
        }
        if (self.value - self.target).abs() < 0.002 && self.velocity.abs() < 0.06 {
            self.snap(self.target);
            return false;
        }
        true
    }

    /// Park at the requested endpoint.
    pub fn settle(&mut self) {
        self.snap(self.target);
    }

    /// Returns the current spring position.
    #[must_use]
    pub const fn value(&self) -> f32 {
        self.value
    }

    /// Returns whether the spring is still in motion.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }
}

/// Which section of the left navigation rail owns the active highlight pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarPillTarget {
    /// Non-scrolling top nav rows (`0 = Home, 1 = Feed, 2 = Library, 3 = Likes, 4 = Playlists`).
    TopNav(usize),
    /// Scrollable `YOUR PLAYLISTS` row index.
    Playlist(usize),
    /// Route with no active sidebar row (`Search`, `TrackDetail`, `Profile`).
    None,
}

/// Independent alpha and displacement let either direction reverse in place.
/// A fresh entry travels farther than a dismissal.
#[derive(Debug, Clone, Copy)]
pub struct OverlayMotion {
    /// Current opacity and visibility target.
    pub opacity: Tween,
    /// Downward displacement in logical pixels.
    pub offset: Tween,
}

impl OverlayMotion {
    pub fn hidden() -> Self {
        Self {
            opacity: Tween::settled(0.0),
            offset: Tween::settled(0.0),
        }
    }

    fn set_open(&mut self, open: bool, modal: bool, now: Instant) {
        if self.opacity.target() == f32::from(open) {
            return;
        }
        let (enter, exit, lift, drop) = if modal {
            (MODAL_ENTER_DURATION, MODAL_EXIT_DURATION, 10.0, 6.0)
        } else {
            (POPOVER_DURATION, POPOVER_EXIT, 6.0, 4.0)
        };
        if open && self.opacity.closed() {
            self.offset.snap(lift);
        }
        let (duration, curve) = if open {
            (enter, Easing::OutQuart)
        } else {
            (exit, Easing::InOutCubic)
        };
        self.opacity.go_eased(f32::from(open), duration, curve, now);
        self.offset
            .go_eased(if open { 0.0 } else { drop }, duration, curve, now);
        if self.opacity.closed() {
            self.offset.settle();
        }
    }

    fn step(&mut self, now: Instant) {
        self.opacity.step(now);
        self.offset.step(now);
    }

    fn is_active(&self) -> bool {
        self.opacity.is_active() || self.offset.is_active()
    }

    fn settle(&mut self) {
        self.opacity.settle();
        self.offset.settle();
    }
}

/// Centralized animation clock and transition state owned by `ScApp`.
#[derive(Debug, Clone)]
pub struct MotionState {
    last_tick: Option<Instant>,

    // Stage & overlays
    /// `0.0 -> 1.0` route entrance transition.
    pub route_enter: Tween,
    /// `0.0 <-> 1.0` queue drawer width factor (`0 <-> 296px`).
    pub queue_slide: Tween,
    /// `0.0 <-> 1.0` modal backdrop fade and vertical settle (open & exit).
    pub modal_enter: OverlayMotion,
    /// `0.0 <-> 1.0` EQ popover open/close slide and fade.
    pub eq_popover: OverlayMotion,
    /// `0.0 <-> 1.0` account dropdown menu open/close slide and fade.
    pub account_menu: OverlayMotion,
    /// `0.0 -> 1.0` Compact Mini-Player enter/exit eased progress.
    pub mini_transition: Tween,
    /// `0.0 -> 1.0` content crossfade reveal on Mini-Player / Full switch.
    pub mini_reveal: Tween,
    /// `0.0 -> 1.0` toast slide-up fade.
    pub toast_enter: Tween,
    /// Smooth `0.0 <-> 1.0` thumb positions for `pill_toggle` controls.
    pub eq_toggle_pos: Tween,
    /// Smooth `0.0 <-> 1.0` thumb position for Volume Normalization toggle.
    pub norm_toggle_pos: Tween,

    // Waveforms
    /// `0.12 -> 1.0` dock waveform track-change reveal.
    pub dock_waveform_reveal: Tween,
    /// `0.12 -> 1.0` TrackDetail waveform track-change reveal.
    pub detail_waveform_reveal: Tween,
    /// `0.0 <-> 1.0` dock waveform hover hairline/preview alpha.
    pub dock_waveform_hover: Tween,
    /// `0.0 <-> 1.0` TrackDetail waveform hover hairline/preview alpha.
    pub detail_waveform_hover: Tween,
    /// Subtle continuous phase (`0..TAU`) advancing only while actively playing.
    pub playhead_phase: f32,

    // Left sidebar gliding pill & tint crossfade
    /// Animated Y coordinate (px) inside the fixed top-nav block.
    pub sidebar_top_y: Spring,
    /// Animated opacity (`0.0..=1.0`) of the fixed top-nav pill.
    pub sidebar_top_alpha: Tween,
    /// Animated Y coordinate (px) inside the scrollable playlist list.
    pub sidebar_pl_y: Spring,
    /// Animated opacity (`0.0..=1.0`) of the scrollable playlist pill.
    pub sidebar_pl_alpha: Tween,
    /// `0.0 -> 1.0` icon/text tint crossfade from `sidebar_prev_target` to `sidebar_active_target`.
    pub sidebar_tint: Tween,
    /// Previous sidebar highlight target (for smooth fade-out tint).
    pub sidebar_prev_target: SidebarPillTarget,
    /// Current sidebar highlight target (for smooth fade-in tint).
    pub sidebar_active_target: SidebarPillTarget,

    // Tabs & segmented controls
    /// Sliding tab index (`0.0..=1.0`) in Library (`Likes | Playlists`).
    pub library_tab_pos: Spring,
    /// Sliding tab index (`0.0..=2.0`) in Search (`Tracks | Playlists | Artists`).
    pub search_tab_pos: Spring,
    /// Sliding tab index (`0.0..=2.0`) in Profile (`Tracks | Playlists | Likes`).
    pub profile_tab_pos: Spring,
    /// Sliding segment index (`0.0..=1.0`) in Settings theme (`Dark Gray | AMOLED`).
    pub theme_seg_pos: Spring,
    /// Sliding segment index (`0.0..=3.0`) in Settings proxy scheme (`HTTP | HTTPS | SOCKS4 | SOCKS5`).
    pub proxy_seg_pos: Spring,

    // Transport & tactile button micro-interactions
    /// `0.0` (Play icon) <-> `1.0` (Pause icon) smooth crossfade.
    pub play_morph: Tween,
    /// `1.0 -> 0.0` soft press ring pulse on the circular Play/Pause dock button.
    pub play_pulse: Tween,
    /// `0.0 <-> 1.0` Shuffle active tint and indicator dot alpha.
    pub shuffle_tint: Tween,
    /// `0.0 <-> 1.0` Repeat active tint and indicator dot alpha.
    pub repeat_tint: Tween,
    like_pops: Vec<(u64, Tween, bool)>,
    hovered: Option<String>,
    cards: HashMap<String, Tween>,
    artwork: HashMap<String, Tween>,
    shelf: Option<(usize, Tween)>,
    /// Fades in content on first load, independently of navigation.
    pub content: Tween,
    /// Changes the palette from Dark Gray to AMOLED.
    pub dark_mix: Tween,
    /// Hero cover glow crossfade.
    pub hero_glow: Tween,
    /// Full window accent glow crossfade.
    pub canvas_glow: Tween,
    /// Old fixed rail pill during cross-section changes.
    pub outgoing_pill: Option<(f32, f32)>,
    /// Selected track highlight crossfade.
    pub row_mix: Tween,
    previous_track: Option<u64>,
    /// Playlist count highlight.
    count_flash: Tween,
    /// Smooth visual progress for discrete seeks.
    seek: Tween,
    /// Opacity of the queue contents (independent of clipped width).
    pub queue_alpha: Tween,
    /// Per-switch position, indexed independently of Settings search results.
    pub switches: [Tween; 7],
    /// Smooth hover intensity of the settings controls.
    pub switch_hover: [Tween; 7],
    /// Audio device menu.
    pub device_menu: OverlayMotion,

    /// Smooth subtle spring driving playhead pulse boost (`0.0..=1.0`).
    pub playhead_spring: Spring,

    // Unified 2-color accent gradient transition (`0 Hz` idle once settled)
    accent_from: ([f32; 3], [f32; 3]),
    accent_to: ([f32; 3], [f32; 3]),
    accent_tween: Tween,
}

impl Default for MotionState {
    fn default() -> Self {
        Self::new()
    }
}

impl MotionState {
    /// Initializes all transitions settled at their calm resting defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_tick: None,
            route_enter: Tween::settled(1.0),
            queue_slide: Tween::settled(0.0),
            modal_enter: OverlayMotion::hidden(),
            eq_popover: OverlayMotion::hidden(),
            account_menu: OverlayMotion::hidden(),
            mini_transition: Tween::settled(1.0),
            mini_reveal: Tween::settled(1.0),
            toast_enter: Tween::settled(0.0),
            eq_toggle_pos: Tween::settled(0.0),
            norm_toggle_pos: Tween::settled(0.0),
            dock_waveform_reveal: Tween::settled(1.0),
            detail_waveform_reveal: Tween::settled(1.0),
            dock_waveform_hover: Tween::settled(0.0),
            detail_waveform_hover: Tween::settled(0.0),
            playhead_phase: 0.0,
            sidebar_top_y: Spring::critical(0.0, 28.0),
            sidebar_top_alpha: Tween::settled(1.0),
            sidebar_pl_y: Spring::critical(0.0, 28.0),
            sidebar_pl_alpha: Tween::settled(0.0),
            sidebar_tint: Tween::settled(1.0),
            sidebar_prev_target: SidebarPillTarget::TopNav(0),
            sidebar_active_target: SidebarPillTarget::TopNav(0),
            library_tab_pos: Spring::critical(0.0, 28.0),
            search_tab_pos: Spring::critical(0.0, 28.0),
            profile_tab_pos: Spring::critical(0.0, 28.0),
            theme_seg_pos: Spring::critical(0.0, 28.0),
            proxy_seg_pos: Spring::critical(3.0, 28.0),
            play_morph: Tween::settled(0.0),
            play_pulse: Tween::settled(0.0),
            shuffle_tint: Tween::settled(0.0),
            repeat_tint: Tween::settled(0.0),
            like_pops: Vec::new(),
            hovered: None,
            cards: HashMap::new(),
            artwork: HashMap::new(),
            shelf: None,
            content: Tween::settled(1.0),
            dark_mix: Tween::settled(0.0),
            hero_glow: Tween::settled(1.0),
            canvas_glow: Tween::settled(1.0),
            outgoing_pill: None,
            row_mix: Tween::settled(1.0),
            previous_track: None,
            count_flash: Tween::settled(0.0),
            seek: Tween::settled(1.0),
            queue_alpha: Tween::settled(0.0),
            switches: [Tween::settled(0.0); 7],
            switch_hover: [Tween::settled(0.0); 7],
            device_menu: OverlayMotion::hidden(),
            playhead_spring: Spring::critical(0.0, 16.0),
            accent_from: (
                [1.0, 55.0 / 255.0, 95.0 / 255.0],
                [224.0 / 255.0, 30.0 / 255.0, 55.0 / 255.0],
            ),
            accent_to: (
                [1.0, 55.0 / 255.0, 95.0 / 255.0],
                [224.0 / 255.0, 30.0 / 255.0, 55.0 / 255.0],
            ),
            accent_tween: Tween::settled(1.0),
        }
    }

    /// Returns `true` if any finite UI transition is still running.
    /// When `false` and playback is paused/idle (or hidden), `AnimTick` stops completely (0 Hz).
    #[must_use]
    pub fn has_active(&self) -> bool {
        self.route_enter.is_active()
            || self.queue_slide.is_active()
            || self.modal_enter.is_active()
            || self.eq_popover.is_active()
            || self.account_menu.is_active()
            || self.mini_transition.is_active()
            || self.mini_reveal.is_active()
            || self.toast_enter.is_active()
            || self.eq_toggle_pos.is_active()
            || self.norm_toggle_pos.is_active()
            || self.dock_waveform_reveal.is_active()
            || self.detail_waveform_reveal.is_active()
            || self.dock_waveform_hover.is_active()
            || self.detail_waveform_hover.is_active()
            || self.sidebar_top_y.is_active()
            || self.sidebar_top_alpha.is_active()
            || self.sidebar_pl_y.is_active()
            || self.sidebar_pl_alpha.is_active()
            || self.sidebar_tint.is_active()
            || self.library_tab_pos.is_active()
            || self.search_tab_pos.is_active()
            || self.profile_tab_pos.is_active()
            || self.theme_seg_pos.is_active()
            || self.proxy_seg_pos.is_active()
            || self.play_morph.is_active()
            || self.play_pulse.is_active()
            || self.shuffle_tint.is_active()
            || self.repeat_tint.is_active()
            || !self.like_pops.is_empty()
            || self.cards.values().any(Tween::is_active)
            || !self.artwork.is_empty()
            || self.shelf.is_some()
            || self
                .switches
                .iter()
                .chain(&self.switch_hover)
                .any(Tween::is_active)
            || self.playhead_spring.is_active()
            || self.content.is_active()
            || self.dark_mix.is_active()
            || self.hero_glow.is_active()
            || self.canvas_glow.is_active()
            || self.row_mix.is_active()
            || self.count_flash.is_active()
            || self.seek.is_active()
            || self.queue_alpha.is_active()
            || self.device_menu.is_active()
            || self.accent_tween.is_active()
    }

    /// Advances all active transitions to `now`.
    pub fn step(&mut self, now: Instant, is_playing: bool, visual_level: f32) -> Option<(usize, f32)> {
        let dt = self
            .last_tick
            .map_or(0.016, |prev| now.saturating_duration_since(prev).as_secs_f32())
            .clamp(0.0, MAX_SPRING_DT);
        self.last_tick = Some(now);

        let _ = self.route_enter.step(now);
        let _ = self.queue_slide.step(now);
        self.modal_enter.step(now);
        self.eq_popover.step(now);
        self.account_menu.step(now);
        let _ = self.mini_transition.step(now);
        let _ = self.mini_reveal.step(now);
        let _ = self.toast_enter.step(now);
        let _ = self.eq_toggle_pos.step(now);
        let _ = self.norm_toggle_pos.step(now);
        let _ = self.dock_waveform_reveal.step(now);
        let _ = self.detail_waveform_reveal.step(now);
        let _ = self.dock_waveform_hover.step(now);
        let _ = self.detail_waveform_hover.step(now);
        let _ = self.sidebar_top_y.step(dt);
        let _ = self.sidebar_top_alpha.step(now);
        let _ = self.sidebar_pl_y.step(dt);
        let _ = self.sidebar_pl_alpha.step(now);
        let _ = self.sidebar_tint.step(now);
        let _ = self.library_tab_pos.step(dt);
        let _ = self.search_tab_pos.step(dt);
        let _ = self.profile_tab_pos.step(dt);
        let _ = self.theme_seg_pos.step(dt);
        let _ = self.proxy_seg_pos.step(dt);
        let _ = self.play_morph.step(now);
        let _ = self.play_pulse.step(now);
        let _ = self.shuffle_tint.step(now);
        let _ = self.repeat_tint.step(now);
        self.content.step(now);
        self.dark_mix.step(now);
        self.hero_glow.step(now);
        self.canvas_glow.step(now);
        self.row_mix.step(now);
        self.count_flash.step(now);
        self.seek.step(now);
        self.queue_alpha.step(now);
        self.device_menu.step(now);
        self.accent_tween.step(now);
        self.cards.retain(|_, t| t.step(now) || t.target() > 0.0);
        self.artwork.retain(|_, t| t.step(now));
        self.like_pops.retain_mut(|(_, t, _)| t.step(now));
        for tween in self.switches.iter_mut().chain(&mut self.switch_hover) {
            tween.step(now);
        }
        if !self.sidebar_tint.is_active() {
            self.outgoing_pill = None;
        }
        if is_playing {
            self.playhead_spring.set_target(clamp01(visual_level));
            self.playhead_phase = (self.playhead_phase + dt * 3.8).rem_euclid(std::f32::consts::TAU);
        } else {
            self.playhead_spring.snap(0.0);
        }
        let _ = self.playhead_spring.step(dt);

        let scroll = self.shelf.as_mut().map(|(index, tween)| {
            let previous = tween.value();
            tween.step(now);
            (*index, tween.value() - previous)
        });
        if self.shelf.as_ref().is_some_and(|(_, tween)| !tween.is_active()) {
            self.shelf = None;
        }
        if !self.has_active() && !is_playing {
            self.last_tick = None;
        }
        scroll
    }

    /// Off retains static hover affordances while discarding transient effects.
    pub fn apply_rate(&mut self, rate: sc_core::AnimationFps) {
        if rate != sc_core::AnimationFps::Off {
            return;
        }
        let hovered = self.hovered.take();
        let mut cards = std::mem::take(&mut self.cards);
        let switches = self.switch_hover.map(|t| Tween::settled(t.target()));
        self.settle_all();
        cards.retain(|_, t| {
            t.settle();
            t.value() > 0.0
        });
        self.cards = cards;
        self.hovered = hovered;
        self.switch_hover = switches;
    }

    /// Clear transient state on tray hide.
    pub fn settle_all(&mut self) {
        self.last_tick = None;
        self.route_enter.settle();
        self.queue_slide.settle();
        self.modal_enter.settle();
        self.eq_popover.settle();
        self.account_menu.settle();
        self.mini_transition.settle();
        self.mini_reveal.settle();
        self.toast_enter.settle();
        self.eq_toggle_pos.settle();
        self.norm_toggle_pos.settle();
        self.dock_waveform_reveal.settle();
        self.detail_waveform_reveal.settle();
        self.dock_waveform_hover.settle();
        self.detail_waveform_hover.settle();
        self.sidebar_top_y.settle();
        self.sidebar_top_alpha.settle();
        self.sidebar_pl_y.settle();
        self.sidebar_pl_alpha.settle();
        self.sidebar_tint.settle();
        self.library_tab_pos.settle();
        self.search_tab_pos.settle();
        self.profile_tab_pos.settle();
        self.theme_seg_pos.settle();
        self.proxy_seg_pos.settle();
        self.play_morph.settle();
        self.play_pulse.settle();
        self.shuffle_tint.settle();
        self.repeat_tint.settle();
        self.like_pops.clear();
        self.cards.clear();
        self.hovered = None;
        self.outgoing_pill = None;
        self.artwork.clear();
        self.shelf = None;
        for tween in &mut self.switches {
            tween.settle();
        }
        for tween in &mut self.switch_hover {
            tween.snap(0.0);
        }
        self.playhead_spring.snap(0.0);
        self.content.settle();
        self.dark_mix.settle();
        self.hero_glow.settle();
        self.canvas_glow.settle();
        self.row_mix.settle();
        self.count_flash.settle();
        self.seek.settle();
        self.queue_alpha.settle();
        self.device_menu.settle();
        self.accent_tween.settle();
    }

    /// Immediately parks the active 2-color accent gradient at `(start, end)` with zero animation.
    pub fn snap_accent(&mut self, start: [f32; 3], end: [f32; 3]) {
        self.accent_from = (start, end);
        self.accent_to = (start, end);
        self.accent_tween.snap(1.0);
    }

    /// Smoothly transitions the active 2-color accent gradient toward `(start, end)` and stops
    /// ticking once settled.
    pub fn set_accent_target(&mut self, start: [f32; 3], end: [f32; 3], now: Instant) {
        let delta = (self.accent_to.0[0] - start[0]).abs()
            + (self.accent_to.0[1] - start[1]).abs()
            + (self.accent_to.0[2] - start[2]).abs()
            + (self.accent_to.1[0] - end[0]).abs()
            + (self.accent_to.1[1] - end[1]).abs()
            + (self.accent_to.1[2] - end[2]).abs();
        if delta < 0.008 {
            return;
        }
        self.accent_from = self.current_accent_rgb();
        self.accent_to = (start, end);
        self.accent_tween
            .restart_eased(0.0, 1.0, ACCENT_TRANSITION_DURATION, Easing::InOutSine, now);
    }

    /// Returns the currently interpolated `(start_rgb, end_rgb)` accent gradient pair.
    #[must_use]
    pub fn current_accent_rgb(&self) -> ([f32; 3], [f32; 3]) {
        let from = crate::theme::AccentGradient::from_rgb_pair(self.accent_from.0, self.accent_from.1);
        let to = crate::theme::AccentGradient::from_rgb_pair(self.accent_to.0, self.accent_to.1);
        from.lerp(to, self.accent_tween.value()).to_rgb_pair()
    }

    /// Starts the route entrance animation (`8px -> 0px` upward slide + fade) with a soft settle.
    pub fn start_route_enter(&mut self, now: Instant) {
        self.route_enter
            .restart_eased(0.0, 1.0, ROUTE_ENTER_DURATION, Easing::OutQuart, now);
    }

    /// Animates the queue drawer open (`true`) or closed (`false`) with a soft settle.
    pub fn set_queue_open(&mut self, open: bool, now: Instant) {
        if open && self.queue_slide.value() <= 0.0 {
            self.queue_alpha.snap(0.4);
        }
        self.queue_alpha.go_eased(if open { 1.0 } else { 0.0 }, QUEUE_SLIDE_DURATION, Easing::InOutSine, now);
        self.queue_slide
            .go_eased(if open { 1.0 } else { 0.0 }, QUEUE_SLIDE_DURATION, Easing::OutQuart, now);
    }

    /// Starts the modal entrance scrim fade and vertical settle with a soft settle.
    pub fn start_modal_enter(&mut self, now: Instant) {
        self.modal_enter.set_open(true, true, now);
    }

    /// Starts the modal exit scrim fade and vertical drop with a soft settle.
    pub fn start_modal_exit(&mut self, now: Instant) {
        self.modal_enter.set_open(false, true, now);
    }

    /// Animates the bottom-dock EQ popover open (`true`) or closed (`false`).
    pub fn set_eq_popover_open(&mut self, open: bool, now: Instant) {
        self.eq_popover.set_open(open, false, now);
    }

    /// Animate the anchored output picker.
    pub fn set_device_menu(&mut self, open: bool, now: Instant) {
        self.device_menu.set_open(open, false, now);
    }

    /// Animates the titlebar account dropdown menu open (`true`) or closed (`false`).
    pub fn set_account_menu_open(&mut self, open: bool, now: Instant) {
        self.account_menu.set_open(open, false, now);
    }

    /// Starts a Compact Mini-Player enter/exit window bounds & content crossfade transition.
    pub fn start_mini_transition(&mut self, now: Instant) {
        self.mini_transition
            .restart_eased(0.0, 1.0, MINI_PLAYER_DURATION, Easing::OutExpo, now);
        self.mini_reveal
            .restart_eased(0.0, 1.0, MINI_PLAYER_DURATION, Easing::OutExpo, now);
    }

    /// Animates the EQ bypass toggle thumb position (`0.0 <-> 1.0`).
    pub fn set_eq_toggle(&mut self, on: bool, now: Instant) {
        self.eq_toggle_pos
            .go_eased(if on { 1.0 } else { 0.0 }, TOGGLE_SLIDE_DURATION, Easing::OutQuart, now);
    }

    /// Animates the Volume Normalization toggle thumb position (`0.0 <-> 1.0`).
    pub fn set_norm_toggle(&mut self, on: bool, now: Instant) {
        self.norm_toggle_pos
            .go_eased(if on { 1.0 } else { 0.0 }, TOGGLE_SLIDE_DURATION, Easing::OutQuart, now);
    }

    /// Starts the toast slide-up fade entrance with a soft settle.
    pub fn start_toast_enter(&mut self, now: Instant) {
        self.toast_enter
            .go_eased(1.0, TOAST_ENTER_DURATION, Easing::OutQuart, now);
    }

    /// Starts the `0.12 -> 1.0` bar reveal for dock or TrackDetail waveform.
    pub fn start_waveform_reveal(&mut self, is_detail: bool, now: Instant) {
        if is_detail {
            self.detail_waveform_reveal
                .restart_eased(0.0, 1.0, WAVEFORM_REVEAL_DURATION, Easing::Linear, now);
        } else {
            self.dock_waveform_reveal
                .restart_eased(0.0, 1.0, WAVEFORM_REVEAL_DURATION, Easing::Linear, now);
        }
    }

    /// Animates waveform hover cursor opacity (`0.0 <-> 1.0`) for dock or TrackDetail.
    pub fn set_waveform_hovered(&mut self, is_detail: bool, hovered: bool, now: Instant) {
        let tgt = if hovered { 1.0 } else { 0.0 };
        if is_detail {
            self.detail_waveform_hover.go(tgt, WAVEFORM_HOVER_DURATION, now);
        } else {
            self.dock_waveform_hover.go(tgt, WAVEFORM_HOVER_DURATION, now);
        }
    }

    /// Triggers a tactile scale bounce pop on the heart icon for `track_id`.
    pub fn trigger_like_pop(&mut self, track_id: u64, now_liked: bool, now: Instant) {
        self.like_pops.retain(|(id, _, _)| *id != track_id);
        if self.like_pops.len() >= MAX_LIKE_POPS {
            self.like_pops.remove(0);
        }
        let mut pop = Tween::settled(0.0);
        pop.go_eased(1.0, LIKE_POP_DURATION, Easing::Linear, now);
        self.like_pops.push((track_id, pop, now_liked));
    }

    /// Returns `(scale, ring_progress)` for `track_id`'s heart icon (`(1.0, None)` at rest).
    #[must_use]
    pub fn like_pop_state(&self, track_id: u64) -> (f32, Option<f32>) {
        let Some((_, pop, is_liked)) = self.like_pops.iter().find(|(id, _, _)| *id == track_id)
        else {
            return (1.0, None);
        };
        let p = pop.value();
        if p >= 1.0 {
            return (1.0, None);
        }
        let ring = (*is_liked).then_some(p);
        (heart_pop_scale(p), ring)
    }

    /// Triggers the dock Play/Pause morph target and subtle tactile press pulse.
    pub fn set_playing(&mut self, playing: bool, pulse: bool, now: Instant) {
        self.play_morph
            .go_eased(if playing { 1.0 } else { 0.0 }, PLAY_MORPH_DURATION, Easing::InOutSine, now);
        if pulse {
            self.play_pulse
                .restart_eased(1.0, 0.0, Duration::from_millis(280), Easing::InOutSine, now);
        }
    }

    /// Animates Shuffle icon/dot coral tint.
    pub fn set_shuffle(&mut self, on: bool, now: Instant) {
        self.shuffle_tint
            .go(if on { 1.0 } else { 0.0 }, TINT_DURATION, now);
    }

    /// Animates Repeat icon/dot coral tint.
    pub fn set_repeat(&mut self, on: bool, now: Instant) {
        self.repeat_tint
            .go(if on { 1.0 } else { 0.0 }, TINT_DURATION, now);
    }

    /// Smoothly crossfades hover overlay scrim between shelf cards.
    pub fn set_hovered_card(&mut self, next: Option<String>, now: Instant) {
        if self.hovered == next {
            return;
        }
        if let Some(key) = self.hovered.take()
            && let Some(tween) = self.cards.get_mut(&key)
        {
            tween.go_eased(0.0, CARD_HOVER_OUT_DURATION, Easing::InOutSine, now);
        }
        if let Some(key) = &next {
            if self.cards.len() >= HOVER_LIMIT
                && !self.cards.contains_key(key)
                && let Some(old) = self
                    .cards
                    .iter()
                    .min_by(|a, b| a.1.value().total_cmp(&b.1.value()))
                    .map(|(key, _)| key.clone())
            {
                self.cards.remove(&old);
            }
            self.cards
                .entry(key.clone())
                .or_insert_with(|| Tween::settled(0.0))
                .go_eased(1.0, CARD_HOVER_IN_DURATION, Easing::OutQuart, now);
        }
        self.hovered = next;
    }

    /// Ignore stale mouse exits delivered after an adjacent card's enter.
    pub fn leave_card(&mut self, key: &str, now: Instant) {
        if self.hovered.as_deref() == Some(key) {
            self.set_hovered_card(None, now);
        }
    }

    /// Current opacity of a shelf or grid card's hover affordance.
    pub fn card_hover_alpha(&self, key: &str) -> f32 {
        self.cards.get(key).map_or(0.0, Tween::value)
    }

    /// Register the first decode only. Tier upgrades keep their existing opacity.
    pub fn artwork_arrived(&mut self, url: String, now: Instant) {
        if self.artwork.contains_key(&url) {
            return;
        }
        if self.artwork.len() == ARTWORK_LIMIT
            && let Some(old) = self
                .artwork
                .iter()
                .max_by(|a, b| a.1.value().total_cmp(&b.1.value()))
                .map(|(key, _)| key.clone())
        {
            self.artwork.remove(&old);
        }
        let mut alpha = Tween::settled(0.0);
        alpha.go_eased(1.0, Duration::from_millis(220), Easing::OutQuart, now);
        self.artwork.insert(url, alpha);
    }

    /// Settled cached images have no animation entry.
    pub fn artwork_alpha(&self, url: &str) -> f32 {
        self.artwork.get(url).map_or(1.0, Tween::value)
    }

    /// Scroll by the requested distance, preserving remaining same-direction clicks.
    pub fn scroll_shelf(&mut self, index: usize, delta: f32, now: Instant) {
        if !delta.is_finite() || delta == 0.0 {
            return;
        }
        let mut distance = delta;
        if let Some((old, tween)) = self.shelf
            && old == index
            && tween.target() * delta > 0.0
        {
            distance += tween.target() - tween.value();
        }
        let mut tween = Tween::settled(0.0);
        tween.go_eased(distance, SCROLL_DURATION, Easing::OutQuart, now);
        self.shelf = Some((index, tween));
    }

    /// Yield to manual input or navigation.
    pub fn cancel_scroll(&mut self) {
        self.shelf = None;
    }

    /// True only while a chevron scroll is in progress.
    pub fn scrolling(&self) -> bool {
        self.shelf.is_some()
    }

    /// Dismiss a toast without dropping its contents mid-fade.
    pub fn close_toast(&mut self, now: Instant) {
        self.toast_enter
            .go_eased(0.0, TOAST_EXIT, Easing::InOutCubic, now);
    }

    /// Reveal the first non-skeleton frame.
    pub fn reveal_content(&mut self, now: Instant) {
        self.content
            .restart_eased(0.0, 1.0, Duration::from_millis(240), Easing::OutQuart, now);
    }

    /// Ease both edges of the brief count tint after a playlist edit.
    pub fn flash_count(&mut self, now: Instant) {
        self.count_flash
            .restart_eased(0.0, 1.0, Duration::from_millis(320), Easing::Linear, now);
    }

    pub fn count_weight(&self) -> f32 {
        let p = self.count_flash.value();
        ease_in_out_sine(if p < 0.33 { p / 0.33 } else { (1.0 - p) / 0.67 })
    }

    /// Fade selection between rows without moving the play target.
    pub fn track_changed(&mut self, previous: Option<u64>, now: Instant) {
        self.previous_track = previous;
        self.row_mix
            .restart_eased(0.0, 1.0, PLAY_MORPH_DURATION, Easing::InOutSine, now);
        self.seek.settle();
    }

    /// Weight for either side of the current selection transition.
    pub fn track_weight(&self, id: u64, active: bool) -> f32 {
        if active {
            self.row_mix.value()
        } else if self.previous_track == Some(id) {
            1.0 - self.row_mix.value()
        } else {
            0.0
        }
    }

    /// Animate a discrete seek from the current visual position. Drags never use this path.
    pub fn seek_to(&mut self, from: f32, to: f32, now: Instant) {
        self.seek.restart_eased(
            self.visual_progress(from),
            clamp01(to),
            Duration::from_millis(150),
            Easing::OutQuint,
            now,
        );
    }

    /// Return to the live playback position once the glide has settled.
    pub fn visual_progress(&self, actual: f32) -> f32 {
        if self.seek.is_active() {
            self.seek.value()
        } else {
            clamp01(actual)
        }
    }

    /// Cancel any pending glide when the user grabs the playhead.
    pub fn end_seek(&mut self) {
        self.seek.settle();
    }

    /// Computes and animates the left sidebar gliding pill target using fixed rail geometry.
    pub fn set_sidebar_target(
        &mut self,
        target: SidebarPillTarget,
        top_y_for_idx: fn(usize) -> f32,
        pl_y_for_idx: fn(usize) -> f32,
        now: Instant,
    ) {
        if target == self.sidebar_active_target {
            return;
        }
        self.sidebar_prev_target = self.sidebar_active_target;
        self.sidebar_active_target = target;
        self.outgoing_pill = None;
        self.sidebar_tint
            .restart_eased(0.0, 1.0, SIDEBAR_GLIDE_DURATION, Easing::InOutSine, now);

        match target {
            SidebarPillTarget::TopNav(idx) => {
                let y = top_y_for_idx(idx);
                let same_group = matches!(
                    self.sidebar_prev_target,
                    SidebarPillTarget::TopNav(prev_idx) if (prev_idx <= 1) == (idx <= 1)
                );
                if !same_group || self.sidebar_top_alpha.value() < 0.05 {
                    if !same_group && self.sidebar_top_alpha.value() > 0.0 {
                        self.outgoing_pill =
                            Some((self.sidebar_top_y.value(), self.sidebar_top_alpha.value()));
                    }
                    self.sidebar_top_y.snap(y);
                    self.sidebar_top_alpha
                        .restart_eased(0.0, 1.0, SIDEBAR_GLIDE_DURATION, Easing::InOutSine, now);
                } else {
                    self.sidebar_top_y.set_target(y);
                    self.sidebar_top_alpha.go(1.0, SIDEBAR_GLIDE_DURATION, now);
                }
                self.sidebar_pl_alpha.go(0.0, SIDEBAR_GLIDE_DURATION, now);
            }
            SidebarPillTarget::Playlist(idx) => {
                let y = pl_y_for_idx(idx);
                if self.sidebar_pl_alpha.value() < 0.05 {
                    self.sidebar_pl_y.snap(y);
                } else {
                    self.sidebar_pl_y.set_target(y);
                }
                self.sidebar_pl_alpha.go(1.0, SIDEBAR_GLIDE_DURATION, now);
                self.sidebar_top_alpha.go(0.0, SIDEBAR_GLIDE_DURATION, now);
            }
            SidebarPillTarget::None => {
                self.sidebar_top_alpha.go(0.0, SIDEBAR_GLIDE_DURATION, now);
                self.sidebar_pl_alpha.go(0.0, SIDEBAR_GLIDE_DURATION, now);
            }
        }
    }

    /// Returns interpolated selection weight `[0.0, 1.0]` for `target` (used for icon/text tint).
    #[must_use]
    pub fn sidebar_item_weight(&self, target: SidebarPillTarget) -> f32 {
        let t = self.sidebar_tint.value();
        if target == self.sidebar_active_target {
            clamp01(t)
        } else if target == self.sidebar_prev_target {
            clamp01(1.0 - t)
        } else {
            0.0
        }
    }
}

/// Fractional frame credit in nanoseconds times Hz. Discard missed whole
/// frames after stalls instead of scheduling a burst of catch-up updates.
#[derive(Default)]
pub struct FrameGate {
    previous: Option<Instant>,
    credit: u128,
}

impl FrameGate {
    pub fn ready(&mut self, now: Instant, fps: u32) -> bool {
        let Some(previous) = self.previous else {
            self.previous = Some(now);
            // Seed one microsecond once to absorb fractional-nanosecond
            // truncation at e.g. 240 Hz without adding drift per frame.
            self.credit = u128::from(fps) * 1_000;
            return true;
        };
        let dt = now.saturating_duration_since(previous);
        self.previous = Some(previous.max(now));
        if dt >= Duration::from_millis(50) {
            self.credit = u128::from(fps) * 1_000;
            return true;
        }
        self.credit += dt.as_nanos() * u128::from(fps);
        let ready = self.credit >= 1_000_000_000;
        if ready {
            // Keep at most one frame of phase error. A slightly late
            // display refresh must not cause another missed frame.
            self.credit = (self.credit - 1_000_000_000).min(999_999_999);
        }
        ready
    }
}

#[test]
fn refresh_gate_preserves_remainders() {
    for fps in [30, 60, 120, 144, 240] {
        let mut gate = FrameGate::default();
        let start = Instant::now();
        assert!(gate.ready(start, fps));
        let steps = (1..=2400)
            .filter(|i| gate.ready(start + Duration::from_nanos(i * 1_000_000_000 / 240), fps))
            .count();
        assert_eq!(steps, fps as usize * 10);
        let late = start + Duration::from_secs(60);
        assert!(gate.ready(late, fps));
        assert!(!gate.ready(late, fps));
        assert!(!gate.ready(late + Duration::from_millis(1), fps));
    }
}

#[test]
fn disabled_motion_unmounts_and_preserves_hover() {
    let mut m = MotionState::new();
    let now = Instant::now();
    m.start_modal_enter(now);
    m.settle_all();
    m.start_modal_exit(now);
    m.set_hovered_card(Some("cover".to_owned()), now);
    m.apply_rate(sc_core::AnimationFps::Off);
    let mut modal = Some(());
    m.modal_enter.opacity.clear_if_closed(&mut modal);
    assert!(modal.is_none() && !m.has_active());
    assert_eq!(m.card_hover_alpha("cover"), 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advance(motion: &mut MotionState, from: Instant, millis: u64) {
        for ms in (16..millis).step_by(16).chain([millis]) {
            motion.step(from + Duration::from_millis(ms), false, 0.0);
        }
    }

    #[test]
    fn new_curves_are_monotone_and_clamped() {
        for curve in [
            ease_out_quart,
            ease_out_quint,
            ease_in_out_cubic,
            ease_in_out_sine,
        ] {
            assert_eq!(curve(-1.0), 0.0);
            assert_eq!(curve(0.0), 0.0);
            assert_eq!(curve(1.0), 1.0);
            assert_eq!(curve(2.0), 1.0);
            assert_eq!(curve(f32::NAN), 0.0);
            let mut last = 0.0;
            for step in 1..=1000 {
                let v = curve(step as f32 / 1000.0);
                assert!((last..=1.0).contains(&v));
                last = v;
            }
        }
    }

    #[test]
    fn retained_overlays_release_only_after_uninterrupted_exit() {
        let mut m = MotionState::new();
        let mut modal = Some("settings");
        let mut toast = Some("removed");
        let t = Instant::now();
        m.start_modal_enter(t);
        m.set_device_menu(true, t);
        m.start_toast_enter(t);
        advance(&mut m, t, 220);
        assert!(!m.has_active());
        let t = t + MODAL_ENTER_DURATION;
        m.start_modal_exit(t);
        m.set_device_menu(false, t);
        m.close_toast(t);
        advance(&mut m, t, 80);
        let t = t + Duration::from_millis(80);
        let mid = m.modal_enter.opacity.value();
        assert!(mid > 0.0 && mid < 1.0);
        m.modal_enter.opacity.clear_if_closed(&mut modal);
        assert!(modal.is_some());
        let offset = m.modal_enter.offset.value();
        assert!(offset > 0.0 && offset < 6.0);
        m.start_modal_enter(t);
        assert_eq!(m.modal_enter.offset.value(), offset);
        assert_eq!(m.modal_enter.opacity.value(), mid);
        advance(&mut m, t, 220);
        assert_eq!(m.modal_enter.opacity.value(), 1.0);
        assert!(m.device_menu.opacity.closed());
        m.toast_enter.clear_if_closed(&mut toast);
        assert!(toast.is_none());
        let t = t + MODAL_ENTER_DURATION;
        m.start_modal_exit(t);
        advance(&mut m, t, 190);
        m.modal_enter.opacity.clear_if_closed(&mut modal);
        assert!(modal.is_none());
        assert!(!m.has_active());
    }

    #[test]
    fn artwork_and_hover_pools_are_bounded_and_prune_to_idle() {
        let mut m = MotionState::new();
        let t = Instant::now();
        assert_eq!(m.artwork_alpha("cached"), 1.0);
        for id in 0..=ARTWORK_LIMIT {
            m.artwork_arrived(id.to_string(), t);
        }
        let newest = ARTWORK_LIMIT.to_string();
        assert_eq!(m.artwork.len(), ARTWORK_LIMIT);
        assert_eq!(m.artwork_alpha(&newest), 0.0);
        for id in 0..=HOVER_LIMIT {
            m.set_hovered_card(Some(id.to_string()), t);
        }
        assert!(m.cards.len() <= HOVER_LIMIT);
        let later = t + Duration::from_secs(2);
        m.step(later, false, 0.0);
        let mid = m.artwork_alpha(&newest);
        assert!((mid - ease_out_quart(50.0 / 220.0)).abs() < 1e-5);
        m.artwork_arrived(newest.clone(), later);
        assert_eq!(m.artwork_alpha(&newest), mid);
        m.leave_card("0", later);
        assert!(m.hovered.is_some());
        m.set_hovered_card(None, later);
        advance(&mut m, later, 220);
        assert!(m.artwork.is_empty() && m.cards.is_empty());
        assert_eq!(m.artwork_alpha(&newest), 1.0);
        assert!(!m.has_active());
    }

    #[test]
    fn shelf_scroll_accumulates_deltas_and_yields_to_manual_input() {
        let mut m = MotionState::new();
        let t = Instant::now();
        m.scroll_shelf(2, 400.0, t);
        let mut sum = 0.0;
        for i in 1..=20 {
            let frame = t + Duration::from_millis(i * 15);
            let Some((index, dx)) = m.step(frame, false, 0.0) else {
                panic!("missing scroll delta")
            };
            assert_eq!(index, 2);
            assert!((0.0..100.0).contains(&dx));
            sum += dx;
            assert!((sum - 400.0 * ease_out_quart(i as f32 / 20.0)).abs() < 0.001);
        }
        assert_eq!(sum, 400.0);
        assert!(!m.has_active());
        let t = t + SCROLL_DURATION;
        m.scroll_shelf(1, -320.0, t);
        assert!(matches!(m.step(t + Duration::from_millis(16), false, 0.0), Some((1, dx)) if dx < 0.0));
        m.cancel_scroll();
        assert!(!m.has_active());
        assert_eq!(m.step(t + SCROLL_DURATION, false, 0.0), None);
    }

    #[test]
    fn click_seek_glides_but_drag_and_hide_settle_immediately() {
        let t = Instant::now();
        let mut m = MotionState::new();
        m.seek_to(0.1, 0.8, t);
        assert_eq!(m.visual_progress(0.8), 0.1);
        advance(&mut m, t, 32);
        let mid = m.visual_progress(0.8);
        assert!(mid > 0.1 && mid < 0.8);
        m.end_seek();
        assert_eq!(m.visual_progress(0.42), 0.42);
        assert!(!m.has_active());

        m.flash_count(t);
        m.scroll_shelf(0, 256.0, t);
        m.artwork_arrived("cover".to_owned(), t);
        m.switches[0].go_eased(1.0, TOGGLE_SLIDE_DURATION, Easing::OutQuart, t);
        m.set_queue_open(true, t);
        m.start_modal_enter(t);
        m.set_device_menu(true, t);
        advance(&mut m, t, 48);
        assert!(m.count_weight() > 0.0);
        assert!(m.switches[0].value() > 0.0 && m.switches[0].value() < 1.0);
        assert!(m.queue_alpha.value() > 0.4 && m.queue_alpha.value() < 1.0);
        m.settle_all();
        assert!(!m.has_active());
        assert_eq!(m.count_weight(), 0.0);
        assert_eq!(m.modal_enter.offset.value(), 0.0);
        assert_eq!(m.switches[0].value(), 1.0);
        assert_eq!(m.queue_alpha.value(), 1.0);
    }

    #[test]
    fn easing_and_interpolators_stay_clamped_and_finite() {
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(2.5), 1.0);
        assert_eq!(ease_out_cubic(f32::NAN), 0.0);

        assert_eq!(ease_out_expo(-1.0), 0.0);
        assert_eq!(ease_out_expo(0.0), 0.0);
        assert_eq!(ease_out_expo(1.0), 1.0);
        assert_eq!(ease_out_expo(3.0), 1.0);
        assert_eq!(ease_out_expo(f32::NAN), 0.0);
        // Expo curve reaches near-peak much faster than linear/cubic at t=0.5.
        assert!(ease_out_expo(0.5) > 0.95 && ease_out_expo(0.5) < 1.0);

        let mid = ease_out_cubic(0.5);
        assert!((mid - 0.875).abs() < 1e-4);

        assert!((waveform_reveal_scale(0.0) - 0.12).abs() < 1e-4);
        assert!((waveform_reveal_scale(1.0) - 1.0).abs() < 1e-4);
        for i in 0..=20 {
            let p = i as f32 / 20.0;
            let s = waveform_reveal_scale(p);
            assert!(s.is_finite() && (0.12..=1.0).contains(&s));
        }

        assert_eq!(heart_pop_scale(0.0), 1.0);
        assert_eq!(heart_pop_scale(1.0), 1.0);
        let peak = heart_pop_scale(0.40);
        assert!((peak - 1.16).abs() < 1e-3);
        assert!(heart_pop_scale(0.66) < peak);
        for i in 0..=50 {
            let p = i as f32 / 50.0;
            let s = heart_pop_scale(p);
            assert!(s.is_finite() && (1.0..=1.16).contains(&s));
        }

        let c = lerp_color(Color::BLACK, Color::WHITE, 0.5);
        assert!((c.r - 0.5).abs() < 1e-4);
        assert!((c.g - 0.5).abs() < 1e-4);
        assert!((c.b - 0.5).abs() < 1e-4);
        assert!((c.a - 1.0).abs() < 1e-4);
    }

    #[test]
    fn motion_state_has_active_flips_strictly_false_once_settled() {
        let mut motion = MotionState::new();
        assert!(!motion.has_active());

        let t0 = Instant::now();
        motion.start_route_enter(t0);
        motion.set_queue_open(true, t0);
        motion.start_modal_enter(t0);
        motion.start_toast_enter(t0);
        motion.start_waveform_reveal(false, t0);
        motion.start_waveform_reveal(true, t0);
        motion.set_waveform_hovered(false, true, t0);
        motion.trigger_like_pop(42, true, t0);
        motion.set_playing(true, true, t0);
        motion.set_hovered_card(Some("s0:i0".to_string()), t0);
        motion.set_sidebar_target(
            SidebarPillTarget::TopNav(3),
            |i| i as f32 * 36.0,
            |i| i as f32 * 31.0,
            t0,
        );
        assert!(motion.has_active());

        // Mid-flight at 60ms: still active, finite values.
        motion.step(t0 + Duration::from_millis(60), false, 0.0);
        assert!(motion.has_active());
        assert!(motion.route_enter.value().is_finite());
        assert!(motion.queue_slide.value() > 0.0 && motion.queue_slide.value() < 1.0);
        let (scale, ring) = motion.like_pop_state(42);
        assert!(scale > 1.0 && scale <= 1.16);
        assert!(ring.is_some());

        advance(&mut motion, t0 + Duration::from_millis(60), 600);
        assert!(!motion.has_active());
        assert_eq!(motion.queue_slide.value(), 1.0);
        assert_eq!(motion.route_enter.value(), 1.0);
        assert_eq!(motion.dock_waveform_reveal.value(), 1.0);
        assert_eq!(motion.like_pop_state(42), (1.0, None));
    }

    #[test]
    fn popovers_modal_exit_and_mini_transition_retarget_and_settle_zero_hz() {
        let mut motion = MotionState::new();
        let t0 = Instant::now();

        motion.set_eq_popover_open(true, t0);
        motion.set_account_menu_open(true, t0);
        motion.start_modal_enter(t0);
        motion.start_mini_transition(t0);
        motion.set_eq_toggle(true, t0);
        motion.set_norm_toggle(true, t0);
        assert!(motion.has_active());

        // Rapid mid-flight reversal cleanly retargets from current interpolated position.
        let t1 = t0 + Duration::from_millis(60);
        motion.step(t1, false, 0.0);
        let eq_mid = motion.eq_popover.opacity.value();
        assert!(eq_mid > 0.0 && eq_mid < 1.0);
        assert!(motion.eq_toggle_pos.value() > 0.0 && motion.eq_toggle_pos.value() < 1.0);

        motion.set_eq_popover_open(false, t1);
        motion.set_account_menu_open(false, t1);
        motion.start_modal_exit(t1);
        motion.start_mini_transition(t1);
        motion.set_eq_toggle(false, t1);
        motion.set_norm_toggle(false, t1);
        assert!(motion.has_active());

        // Once settled past MINI_PLAYER_DURATION, everything hits exact target and 0 Hz idle.
        advance(&mut motion, t1, 230);
        assert!(!motion.has_active());
        assert_eq!(motion.eq_popover.opacity.value(), 0.0);
        assert_eq!(motion.account_menu.opacity.value(), 0.0);
        assert_eq!(motion.modal_enter.opacity.value(), 0.0);
        assert_eq!(motion.mini_transition.value(), 1.0);
        assert_eq!(motion.eq_toggle_pos.value(), 0.0);
        assert_eq!(motion.norm_toggle_pos.value(), 0.0);
    }

    #[test]
    fn spring_and_settle_all_stop_cleanly() {
        let mut s = Spring::critical(0.0, 28.0);
        s.set_target(1.0);
        assert!(s.is_active());
        for _ in 0..120 {
            let before = s.value();
            let _ = s.step(10.0); // huge dt spike must stay clamped and stable
            assert!((before..=1.0).contains(&s.value()));
        }
        assert!(!s.is_active());
        assert_eq!(s.value(), 1.0);

        let mut motion = MotionState::new();
        let t0 = Instant::now();
        motion.start_modal_enter(t0);
        motion.trigger_like_pop(7, true, t0);
        assert!(motion.has_active());
        motion.settle_all();
        assert!(!motion.has_active());
    }

    #[test]
    fn sidebar_cross_group_fades_without_gliding_over_library_eyebrow() {
        let mut motion = MotionState::new();
        let t0 = Instant::now();
        let top_y = |i: usize| match i {
            0 => 0.0,
            1 => 36.0,
            2 => 104.0,
            _ => 140.0,
        };
        let pl_y = |i: usize| i as f32 * 31.0;

        // Same group (Home -> Feed): glides smoothly.
        motion.set_sidebar_target(SidebarPillTarget::TopNav(1), top_y, pl_y, t0);
        motion.step(t0 + Duration::from_millis(60), false, 0.0);
        let y_mid = motion.sidebar_top_y.value();
        assert!(y_mid > 0.0 && y_mid < 36.0);

        // Settle on Feed, then jump across LIBRARY eyebrow to Likes (1 -> 2).
        advance(&mut motion, t0 + Duration::from_millis(60), 240);
        let t1 = t0 + Duration::from_millis(300);
        motion.set_sidebar_target(SidebarPillTarget::TopNav(2), top_y, pl_y, t1);
        assert_eq!(motion.sidebar_top_y.value(), top_y(2));
        assert!(motion.sidebar_top_alpha.is_active());
        assert_eq!(motion.sidebar_top_alpha.value(), 0.0);
        assert!(motion.outgoing_pill.is_some());
        advance(&mut motion, t1, 220);
        assert!(motion.outgoing_pill.is_none());
        assert!(!motion.has_active());
    }

    #[test]
    fn accent_gradient_transition_interpolates_and_settles_to_zero_hz() {
        let mut motion = MotionState::new();
        let t0 = Instant::now();
        motion.snap_accent([1.0, 0.0, 0.0], [0.8, 0.0, 0.0]);
        assert!(!motion.has_active());

        motion.set_accent_target([0.0, 0.5, 1.0], [0.2, 0.8, 1.0], t0);
        assert!(motion.has_active());

        motion.step(t0 + Duration::from_millis(120), false, 0.0);
        let (mid_s, mid_e) = motion.current_accent_rgb();
        assert!(mid_s[0] > 0.0 && mid_s[0] < 1.0);
        assert!(mid_e[2] > 0.0 && mid_e[2] < 1.0);

        advance(&mut motion, t0 + Duration::from_millis(120), 520);
        assert!(!motion.has_active());
        let (fin_s, fin_e) = motion.current_accent_rgb();
        assert!((fin_s[2] - 1.0).abs() < 1e-4);
        assert!((fin_e[1] - 0.8).abs() < 1e-4);
    }
}
