//! Unified, zero-idle-cost motion engine driving UI transitions from a single 60 fps clock.
//!
//! All animations are strictly bounded in duration or energy-gated and settle to `active = false`,
//! allowing `ScApp::subscription()` to drop the 16ms timer completely when idle, paused, or hidden.

use iced::Color;
use std::time::{Duration, Instant};

const MAX_SPRING_DT: f32 = 0.05;
const MAX_LIKE_POPS: usize = 8;

/// Duration of the heart like bounce pop (`1.0 -> 1.28 -> 0.92 -> 1.0`).
pub const LIKE_POP_DURATION: Duration = Duration::from_millis(280);
/// Duration of the waveform bar reveal when a new track's peaks arrive.
pub const WAVEFORM_REVEAL_DURATION: Duration = Duration::from_millis(220);
/// Duration of the waveform hover hairline/preview fade.
pub const WAVEFORM_HOVER_DURATION: Duration = Duration::from_millis(120);
/// Duration of left-sidebar active pill glide and tint crossfade.
pub const SIDEBAR_GLIDE_DURATION: Duration = Duration::from_millis(180);
/// Duration of route entrance fade and upward slide (`6px -> 0`).
pub const ROUTE_ENTER_DURATION: Duration = Duration::from_millis(180);
/// Duration of sliding pill transitions on tabs and segmented controls.
pub const TAB_SLIDE_DURATION: Duration = Duration::from_millis(160);
/// Duration of the clipped right-hand queue drawer slide (`0 <-> 296px`).
pub const QUEUE_SLIDE_DURATION: Duration = Duration::from_millis(210);
/// Duration of modal backdrop fade and vertical card settle (open).
pub const MODAL_ENTER_DURATION: Duration = Duration::from_millis(190);
/// Duration of modal backdrop fade and vertical card exit (close).
pub const MODAL_EXIT_DURATION: Duration = Duration::from_millis(160);
/// Duration of floating popovers (EQ popover & account menu) open/close animation.
pub const POPOVER_DURATION: Duration = Duration::from_millis(180);
/// Duration of Compact Mini-Player enter/exit bounds & content transition.
pub const MINI_PLAYER_DURATION: Duration = Duration::from_millis(210);
/// Duration of `pill_toggle` thumb slide animation.
pub const TOGGLE_SLIDE_DURATION: Duration = Duration::from_millis(160);
/// Duration of bottom toast slide-up fade.
pub const TOAST_ENTER_DURATION: Duration = Duration::from_millis(180);
/// Duration of the circular play/pause crossfade and pulse.
pub const PLAY_MORPH_DURATION: Duration = Duration::from_millis(160);
/// Duration of shelf card hover scrim fade-in.
pub const CARD_HOVER_IN_DURATION: Duration = Duration::from_millis(170);
/// Duration of shelf card hover scrim fade-out.
pub const CARD_HOVER_OUT_DURATION: Duration = Duration::from_millis(150);
/// Duration of smooth 2-color accent gradient interpolation on preset or cover change.
pub const ACCENT_TRANSITION_DURATION: Duration = Duration::from_millis(420);

/// Easing function used by [`Tween`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Easing {
    /// Smooth cubic ease-out (`1 - (1 - t)^3`).
    #[default]
    OutCubic,
    /// Snappy exponential ease-out resembling `cubic-bezier(0.16, 1, 0.3, 1)`.
    OutExpo,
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

/// Scale factor for the tactile heart pop (`1.0 -> 1.28 -> 0.92 -> 1.0`) over normalized `progress`.
#[must_use]
pub fn heart_pop_scale(progress: f32) -> f32 {
    let p = clamp01(progress);
    if p <= 0.0 || p >= 1.0 {
        return 1.0;
    }
    // Three-phase tactile bounce: quick snap up to 1.28, subtle recoil to 0.92, soft settle to 1.0.
    let s = if p < 0.30 {
        let u = p / 0.30;
        1.0 + 0.28 * ease_out_cubic(u)
    } else if p < 0.66 {
        let u = (p - 0.30) / 0.36;
        let cos_w = 0.5 * (1.0 - (u * std::f32::consts::PI).cos());
        1.28 - 0.36 * cos_w
    } else {
        let u = (p - 0.66) / 0.34;
        let cos_w = 0.5 * (1.0 - (u * std::f32::consts::PI).cos());
        0.92 + 0.08 * cos_w
    };
    s.clamp(0.92, 1.28)
}

/// Maps normalized waveform reveal progress `[0.0, 1.0]` to bar-height scale `[0.12, 1.0]`.
#[must_use]
pub fn waveform_reveal_scale(progress: f32) -> f32 {
    lerp(0.12, 1.0, ease_out_cubic(progress))
}

/// Fixed-duration eased tween guaranteed to settle cleanly to `active = false`.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    start: f32,
    target: f32,
    current: f32,
    started_at: Instant,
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
            started_at: Instant::now(),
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
        if (self.current - safe_target).abs() < 1e-4 && !self.active {
            self.start = safe_target;
            self.target = safe_target;
            self.current = safe_target;
            self.easing = easing;
            return;
        }
        if duration.is_zero() {
            self.snap(safe_target);
            return;
        }
        self.start = self.current;
        self.target = safe_target;
        self.started_at = now;
        self.duration = duration;
        self.easing = easing;
        self.active = true;
    }

    /// Restarts unconditionally from `from` to `to` over `duration` using `OutCubic`.
    pub fn restart(&mut self, from: f32, to: f32, duration: Duration, now: Instant) {
        self.restart_eased(from, to, duration, Easing::OutCubic, now);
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
        self.started_at = now;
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
        let elapsed = now.saturating_duration_since(self.started_at).as_secs_f32();
        let raw = elapsed / dur;
        if raw >= 1.0 {
            self.snap(self.target);
            return false;
        }
        let eased = match self.easing {
            Easing::OutCubic => ease_out_cubic(raw),
            Easing::OutExpo => ease_out_expo(raw),
        };
        let next = self.start + (self.target - self.start) * eased;
        self.current = if next.is_finite() { next } else { self.target };
        true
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
    stiffness: f32,
    damping: f32,
    active: bool,
}

impl Spring {
    /// Creates a settled spring parked at `initial`.
    #[must_use]
    pub fn settled(initial: f32, stiffness: f32, damping: f32) -> Self {
        let v = if initial.is_finite() { initial } else { 0.0 };
        Self {
            value: v,
            velocity: 0.0,
            target: v,
            stiffness: stiffness.max(1.0),
            damping: damping.max(0.1),
            active: false,
        }
    }

    /// Retargets the spring toward `target`.
    pub fn set_target(&mut self, target: f32) {
        let safe = if target.is_finite() { target } else { self.value };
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
        let force = (self.target - self.value) * self.stiffness;
        let drag = self.velocity * self.damping;
        self.velocity += (force - drag) * dt;
        self.value += self.velocity * dt;
        if !self.value.is_finite() || !self.velocity.is_finite() {
            self.snap(self.target);
            return false;
        }
        if (self.value - self.target).abs() < 0.001 && self.velocity.abs() < 0.005 {
            self.snap(self.target);
            return false;
        }
        true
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
    pub modal_enter: Tween,
    /// `0.0 <-> 1.0` EQ popover open/close slide and fade.
    pub eq_popover: Tween,
    /// `0.0 <-> 1.0` account dropdown menu open/close slide and fade.
    pub account_menu: Tween,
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
    pub sidebar_top_y: Tween,
    /// Animated opacity (`0.0..=1.0`) of the fixed top-nav pill.
    pub sidebar_top_alpha: Tween,
    /// Animated Y coordinate (px) inside the scrollable playlist list.
    pub sidebar_pl_y: Tween,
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
    pub library_tab_pos: Tween,
    /// Sliding tab index (`0.0..=2.0`) in Search (`Tracks | Playlists | Artists`).
    pub search_tab_pos: Tween,
    /// Sliding tab index (`0.0..=2.0`) in Profile (`Tracks | Playlists | Likes`).
    pub profile_tab_pos: Tween,
    /// Sliding segment index (`0.0..=1.0`) in Settings theme (`Dark Gray | AMOLED`).
    pub theme_seg_pos: Tween,
    /// Sliding segment index (`0.0..=3.0`) in Settings proxy scheme (`HTTP | HTTPS | SOCKS4 | SOCKS5`).
    pub proxy_seg_pos: Tween,

    // Transport & tactile button micro-interactions
    /// `0.0` (Play icon) <-> `1.0` (Pause icon) smooth crossfade.
    pub play_morph: Tween,
    /// `1.0 -> 0.0` soft press ring pulse on the circular Play/Pause dock button.
    pub play_pulse: Tween,
    /// `0.0 <-> 1.0` Shuffle active tint and indicator dot alpha.
    pub shuffle_tint: Tween,
    /// `0.0 <-> 1.0` Repeat active tint and indicator dot alpha.
    pub repeat_tint: Tween,
    /// Bounded recent Like toggle pops `(track_id, started_at, is_now_liked)`.
    like_pops: Vec<(u64, Instant, bool)>,
    like_pop_now: Instant,

    // Card hover crossfade
    /// Currently hovered discover card key.
    pub card_enter_key: Option<String>,
    /// `0.0 -> 1.0` enter overlay opacity for `card_enter_key`.
    pub card_enter_alpha: Tween,
    /// Recently exited discover card key (fades out cleanly while next card fades in).
    pub card_exit_key: Option<String>,
    /// `1.0 -> 0.0` exit overlay opacity for `card_exit_key`.
    pub card_exit_alpha: Tween,

    // Optional spring available for velocity-preserving interactions / tests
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
        let now = Instant::now();
        Self {
            last_tick: None,
            route_enter: Tween::settled(1.0),
            queue_slide: Tween::settled(0.0),
            modal_enter: Tween::settled(0.0),
            eq_popover: Tween::settled(0.0),
            account_menu: Tween::settled(0.0),
            mini_transition: Tween::settled(1.0),
            mini_reveal: Tween::settled(1.0),
            toast_enter: Tween::settled(1.0),
            eq_toggle_pos: Tween::settled(0.0),
            norm_toggle_pos: Tween::settled(0.0),
            dock_waveform_reveal: Tween::settled(1.0),
            detail_waveform_reveal: Tween::settled(1.0),
            dock_waveform_hover: Tween::settled(0.0),
            detail_waveform_hover: Tween::settled(0.0),
            playhead_phase: 0.0,
            sidebar_top_y: Tween::settled(0.0),
            sidebar_top_alpha: Tween::settled(1.0),
            sidebar_pl_y: Tween::settled(0.0),
            sidebar_pl_alpha: Tween::settled(0.0),
            sidebar_tint: Tween::settled(1.0),
            sidebar_prev_target: SidebarPillTarget::TopNav(0),
            sidebar_active_target: SidebarPillTarget::TopNav(0),
            library_tab_pos: Tween::settled(0.0),
            search_tab_pos: Tween::settled(0.0),
            profile_tab_pos: Tween::settled(0.0),
            theme_seg_pos: Tween::settled(0.0),
            proxy_seg_pos: Tween::settled(3.0),
            play_morph: Tween::settled(0.0),
            play_pulse: Tween::settled(0.0),
            shuffle_tint: Tween::settled(0.0),
            repeat_tint: Tween::settled(0.0),
            like_pops: Vec::new(),
            like_pop_now: now,
            card_enter_key: None,
            card_enter_alpha: Tween::settled(0.0),
            card_exit_key: None,
            card_exit_alpha: Tween::settled(0.0),
            playhead_spring: Spring::settled(0.0, 180.0, 22.0),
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
            || self.card_enter_alpha.is_active()
            || self.card_exit_alpha.is_active()
            || self.playhead_spring.is_active()
            || self.accent_tween.is_active()
    }

    /// Advances all active transitions to `now`.
    pub fn step(&mut self, now: Instant, is_playing: bool, visual_level: f32) {
        let dt = self
            .last_tick
            .map_or(0.016, |prev| now.saturating_duration_since(prev).as_secs_f32())
            .clamp(0.0, MAX_SPRING_DT);
        self.last_tick = Some(now);
        self.like_pop_now = now;

        let _ = self.route_enter.step(now);
        let _ = self.queue_slide.step(now);
        let _ = self.modal_enter.step(now);
        let _ = self.eq_popover.step(now);
        let _ = self.account_menu.step(now);
        let _ = self.mini_transition.step(now);
        let _ = self.mini_reveal.step(now);
        let _ = self.toast_enter.step(now);
        let _ = self.eq_toggle_pos.step(now);
        let _ = self.norm_toggle_pos.step(now);
        let _ = self.dock_waveform_reveal.step(now);
        let _ = self.detail_waveform_reveal.step(now);
        let _ = self.dock_waveform_hover.step(now);
        let _ = self.detail_waveform_hover.step(now);
        let _ = self.sidebar_top_y.step(now);
        let _ = self.sidebar_top_alpha.step(now);
        let _ = self.sidebar_pl_y.step(now);
        let _ = self.sidebar_pl_alpha.step(now);
        let _ = self.sidebar_tint.step(now);
        let _ = self.library_tab_pos.step(now);
        let _ = self.search_tab_pos.step(now);
        let _ = self.profile_tab_pos.step(now);
        let _ = self.theme_seg_pos.step(now);
        let _ = self.proxy_seg_pos.step(now);
        let _ = self.play_morph.step(now);
        let _ = self.play_pulse.step(now);
        let _ = self.shuffle_tint.step(now);
        let _ = self.repeat_tint.step(now);
        let _ = self.card_enter_alpha.step(now);
        let _ = self.card_exit_alpha.step(now);
        let _ = self.accent_tween.step(now);
        if !self.card_exit_alpha.is_active() && self.card_exit_alpha.value() <= 0.001 {
            self.card_exit_key = None;
        }
        if !self.card_enter_alpha.is_active()
            && self.card_enter_alpha.value() <= 0.001
            && self.card_enter_alpha.target() <= 0.001
        {
            self.card_enter_key = None;
        }

        self.like_pops
            .retain(|(_, started, _)| now.saturating_duration_since(*started) < LIKE_POP_DURATION);

        if is_playing {
            self.playhead_spring.set_target(clamp01(visual_level));
            self.playhead_phase = (self.playhead_phase + dt * 3.8).rem_euclid(std::f32::consts::TAU);
        } else {
            self.playhead_spring.snap(0.0);
        }
        let _ = self.playhead_spring.step(dt);

        if !self.has_active() && !is_playing {
            self.last_tick = None;
        }
    }

    /// Snaps every active animation cleanly to rest (used when hiding window to tray).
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
        self.card_enter_alpha.settle();
        self.card_exit_alpha.settle();
        if self.card_exit_alpha.value() <= 0.001 {
            self.card_exit_key = None;
        }
        if self.card_enter_alpha.value() <= 0.001 {
            self.card_enter_key = None;
        }
        self.playhead_spring.snap(0.0);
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
            .restart(0.0, 1.0, ACCENT_TRANSITION_DURATION, now);
    }

    /// Returns the currently interpolated `(start_rgb, end_rgb)` accent gradient pair.
    #[must_use]
    pub fn current_accent_rgb(&self) -> ([f32; 3], [f32; 3]) {
        let from = crate::theme::AccentGradient::from_rgb_pair(self.accent_from.0, self.accent_from.1);
        let to = crate::theme::AccentGradient::from_rgb_pair(self.accent_to.0, self.accent_to.1);
        from.lerp(to, self.accent_tween.value()).to_rgb_pair()
    }

    /// Starts the route entrance animation (`6px -> 0px` upward slide + fade) with `OutExpo`.
    pub fn start_route_enter(&mut self, now: Instant) {
        self.route_enter
            .restart_eased(0.0, 1.0, ROUTE_ENTER_DURATION, Easing::OutExpo, now);
    }

    /// Animates the queue drawer open (`true`) or closed (`false`) with `OutExpo`.
    pub fn set_queue_open(&mut self, open: bool, now: Instant) {
        self.queue_slide
            .go_eased(if open { 1.0 } else { 0.0 }, QUEUE_SLIDE_DURATION, Easing::OutExpo, now);
    }

    /// Starts the modal entrance scrim fade and vertical settle with `OutExpo`.
    pub fn start_modal_enter(&mut self, now: Instant) {
        self.modal_enter
            .go_eased(1.0, MODAL_ENTER_DURATION, Easing::OutExpo, now);
    }

    /// Starts the modal exit scrim fade and vertical drop with `OutExpo`.
    pub fn start_modal_exit(&mut self, now: Instant) {
        self.modal_enter
            .go_eased(0.0, MODAL_EXIT_DURATION, Easing::OutExpo, now);
    }

    /// Animates the bottom-dock EQ popover open (`true`) or closed (`false`).
    pub fn set_eq_popover_open(&mut self, open: bool, now: Instant) {
        self.eq_popover
            .go_eased(if open { 1.0 } else { 0.0 }, POPOVER_DURATION, Easing::OutExpo, now);
    }

    /// Animates the titlebar account dropdown menu open (`true`) or closed (`false`).
    pub fn set_account_menu_open(&mut self, open: bool, now: Instant) {
        self.account_menu
            .go_eased(if open { 1.0 } else { 0.0 }, POPOVER_DURATION, Easing::OutExpo, now);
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
            .go_eased(if on { 1.0 } else { 0.0 }, TOGGLE_SLIDE_DURATION, Easing::OutExpo, now);
    }

    /// Animates the Volume Normalization toggle thumb position (`0.0 <-> 1.0`).
    pub fn set_norm_toggle(&mut self, on: bool, now: Instant) {
        self.norm_toggle_pos
            .go_eased(if on { 1.0 } else { 0.0 }, TOGGLE_SLIDE_DURATION, Easing::OutExpo, now);
    }

    /// Starts the toast slide-up fade entrance with `OutExpo`.
    pub fn start_toast_enter(&mut self, now: Instant) {
        self.toast_enter
            .restart_eased(0.0, 1.0, TOAST_ENTER_DURATION, Easing::OutExpo, now);
    }

    /// Starts the `0.12 -> 1.0` bar reveal for dock or TrackDetail waveform.
    pub fn start_waveform_reveal(&mut self, is_detail: bool, now: Instant) {
        if is_detail {
            self.detail_waveform_reveal
                .restart(0.0, 1.0, WAVEFORM_REVEAL_DURATION, now);
        } else {
            self.dock_waveform_reveal
                .restart(0.0, 1.0, WAVEFORM_REVEAL_DURATION, now);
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
        self.like_pops.push((track_id, now, now_liked));
        self.like_pop_now = now;
    }

    /// Returns `(scale, ring_progress)` for `track_id`'s heart icon (`(1.0, None)` at rest).
    #[must_use]
    pub fn like_pop_state(&self, track_id: u64) -> (f32, Option<f32>) {
        let Some((_, started, is_liked)) = self.like_pops.iter().find(|(id, _, _)| *id == track_id)
        else {
            return (1.0, None);
        };
        let elapsed = self
            .like_pop_now
            .saturating_duration_since(*started)
            .as_secs_f32();
        let p = clamp01(elapsed / LIKE_POP_DURATION.as_secs_f32());
        if p >= 1.0 {
            return (1.0, None);
        }
        let ring = (*is_liked).then_some(p);
        (heart_pop_scale(p), ring)
    }

    /// Triggers the dock Play/Pause morph target and subtle tactile press pulse.
    pub fn set_playing(&mut self, playing: bool, pulse: bool, now: Instant) {
        self.play_morph
            .go(if playing { 1.0 } else { 0.0 }, PLAY_MORPH_DURATION, now);
        if pulse {
            self.play_pulse.restart(1.0, 0.0, Duration::from_millis(210), now);
        }
    }

    /// Animates Shuffle icon/dot coral tint.
    pub fn set_shuffle(&mut self, on: bool, now: Instant) {
        self.shuffle_tint
            .go(if on { 1.0 } else { 0.0 }, TAB_SLIDE_DURATION, now);
    }

    /// Animates Repeat icon/dot coral tint.
    pub fn set_repeat(&mut self, on: bool, now: Instant) {
        self.repeat_tint
            .go(if on { 1.0 } else { 0.0 }, TAB_SLIDE_DURATION, now);
    }

    /// Smoothly crossfades hover overlay scrim between shelf cards.
    pub fn set_hovered_card(&mut self, next: Option<String>, now: Instant) {
        if self.card_enter_key == next {
            return;
        }
        if let Some(prev) = self.card_enter_key.take() {
            let prev_alpha = self.card_enter_alpha.value();
            if prev_alpha > 0.01 {
                self.card_exit_key = Some(prev);
                self.card_exit_alpha
                    .restart(prev_alpha, 0.0, CARD_HOVER_OUT_DURATION, now);
            } else {
                self.card_exit_key = None;
                self.card_exit_alpha.snap(0.0);
            }
        }
        if let Some(key) = next {
            self.card_enter_key = Some(key);
            let start = if self.card_exit_key.is_none() { 0.0 } else { 0.15 };
            self.card_enter_alpha
                .restart(start, 1.0, CARD_HOVER_IN_DURATION, now);
        } else {
            self.card_enter_alpha.snap(0.0);
        }
    }

    /// Returns the smoothed hover overlay alpha (`0.0..=1.0`) for `card_key`.
    #[must_use]
    pub fn card_hover_alpha(&self, card_key: &str) -> f32 {
        if self.card_enter_key.as_deref() == Some(card_key) {
            return self.card_enter_alpha.value().clamp(0.0, 1.0);
        }
        if self.card_exit_key.as_deref() == Some(card_key) {
            return self.card_exit_alpha.value().clamp(0.0, 1.0);
        }
        0.0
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
        self.sidebar_tint.restart(0.0, 1.0, SIDEBAR_GLIDE_DURATION, now);

        match target {
            SidebarPillTarget::TopNav(idx) => {
                let y = top_y_for_idx(idx);
                let same_group = matches!(
                    self.sidebar_prev_target,
                    SidebarPillTarget::TopNav(prev_idx) if (prev_idx <= 1) == (idx <= 1)
                );
                if !same_group || self.sidebar_top_alpha.value() < 0.05 {
                    self.sidebar_top_y.snap(y);
                    self.sidebar_top_alpha
                        .restart(0.0, 1.0, SIDEBAR_GLIDE_DURATION, now);
                } else {
                    self.sidebar_top_y.go(y, SIDEBAR_GLIDE_DURATION, now);
                    self.sidebar_top_alpha.go(1.0, SIDEBAR_GLIDE_DURATION, now);
                }
                self.sidebar_pl_alpha.go(0.0, SIDEBAR_GLIDE_DURATION, now);
            }
            SidebarPillTarget::Playlist(idx) => {
                let y = pl_y_for_idx(idx);
                if self.sidebar_pl_alpha.value() < 0.05 {
                    self.sidebar_pl_y.snap(y);
                } else {
                    self.sidebar_pl_y.go(y, SIDEBAR_GLIDE_DURATION, now);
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let peak = heart_pop_scale(0.30);
        assert!((peak - 1.28).abs() < 1e-3);
        let dip = heart_pop_scale(0.66);
        assert!((dip - 0.92).abs() < 1e-3);
        for i in 0..=50 {
            let p = i as f32 / 50.0;
            let s = heart_pop_scale(p);
            assert!(s.is_finite() && (0.92..=1.28).contains(&s));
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
        assert!(scale > 1.0 && scale <= 1.28);
        assert!(ring.is_some());

        // Past longest duration (280ms) with is_playing=false: strictly settled -> 0 Hz clock!
        motion.step(t0 + Duration::from_millis(340), false, 0.0);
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
        let eq_mid = motion.eq_popover.value();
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
        let t2 = t1 + MINI_PLAYER_DURATION + Duration::from_millis(20);
        motion.step(t2, false, 0.0);
        assert!(!motion.has_active());
        assert_eq!(motion.eq_popover.value(), 0.0);
        assert_eq!(motion.account_menu.value(), 0.0);
        assert_eq!(motion.modal_enter.value(), 0.0);
        assert_eq!(motion.mini_transition.value(), 1.0);
        assert_eq!(motion.eq_toggle_pos.value(), 0.0);
        assert_eq!(motion.norm_toggle_pos.value(), 0.0);
    }

    #[test]
    fn spring_and_settle_all_stop_cleanly() {
        let mut s = Spring::settled(0.0, 200.0, 24.0);
        s.set_target(1.0);
        assert!(s.is_active());
        for _ in 0..120 {
            let _ = s.step(10.0); // huge dt spike must stay clamped and stable
            assert!(s.value().is_finite());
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
    fn sidebar_cross_group_snaps_instead_of_gliding_over_library_eyebrow() {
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
        motion.step(t0 + Duration::from_millis(250), false, 0.0);
        let t1 = t0 + Duration::from_millis(300);
        motion.set_sidebar_target(SidebarPillTarget::TopNav(2), top_y, pl_y, t1);
        assert_eq!(motion.sidebar_top_y.value(), top_y(2));
        assert!(motion.sidebar_top_alpha.is_active());
        assert_eq!(motion.sidebar_top_alpha.value(), 0.0);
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

        motion.step(t0 + ACCENT_TRANSITION_DURATION + Duration::from_millis(20), false, 0.0);
        assert!(!motion.has_active());
        let (fin_s, fin_e) = motion.current_accent_rgb();
        assert!((fin_s[2] - 1.0).abs() < 1e-4);
        assert!((fin_e[1] - 0.8).abs() < 1e-4);
    }
}
