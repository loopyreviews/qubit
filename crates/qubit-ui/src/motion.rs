//! Native 120Hz GPUI motion primitives: cubic-bezier `tween` and `tween_from` backed by
//! GPUI `with_element_state` + `window.request_animation_frame()`.
//! Zero overhead once settled; silky-smooth ProMotion transitions when state changes.

use gpui::{ElementId, Window};
use std::time::Duration;
// std's on native; the browser's clock on wasm, where std's `Instant::now()` panics.
use web_time::Instant;

/// Cubic-bezier timing curve `(x1, y1, x2, y2)`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Ease(pub f32, pub f32, pub f32, pub f32);

impl Ease {
    /// Crisp decelerating ease-out (`cubic-bezier(0.23, 1, 0.32, 1)`): instant response, calm settle.
    pub const OUT: Ease = Ease(0.23, 1.0, 0.32, 1.0);
    /// Swift UI transition (`cubic-bezier(0.16, 1, 0.3, 1)`): sidebars and drawers.
    pub const SWIFT: Ease = Ease(0.16, 1.0, 0.3, 1.0);
    /// Smooth standard ease (`cubic-bezier(0.4, 0, 0.2, 1)`).
    pub const STANDARD: Ease = Ease(0.4, 0.0, 0.2, 1.0);

    pub fn at(self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let Ease(x1, y1, x2, y2) = self;
        let curve = |t: f32, a: f32, b: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        let (mut lo, mut hi, mut t) = (0.0f32, 1.0f32, x);
        for _ in 0..20 {
            let v = curve(t, x1, x2);
            if (v - x).abs() < 1e-5 {
                break;
            }
            if v < x {
                lo = t;
            } else {
                hi = t;
            }
            t = (lo + hi) * 0.5;
        }
        curve(t, y1, y2)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Transition {
    pub duration: Duration,
    pub ease: Ease,
}

impl Transition {
    pub const fn ms(ms: u64, ease: Ease) -> Self {
        Self {
            duration: Duration::from_millis(ms),
            ease,
        }
    }

    /// Subtle micro-interaction (chevrons, sort icons, hover pills): 140ms.
    pub const MICRO: Self = Self::ms(140, Ease::OUT);
    /// Popovers, dropdowns, palette, toasts: 145ms.
    pub const OVERLAY: Self = Self::ms(145, Ease::OUT);
    /// Sidebar & inspector slide panels: 190ms.
    pub const PANEL: Self = Self::ms(190, Ease::SWIFT);
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

struct TweenState {
    from: f32,
    to: f32,
    started: Instant,
}

impl TweenState {
    fn sample(&self, tr: Transition, now: Instant) -> (f32, bool) {
        if (self.from - self.to).abs() < 1e-4 || tr.duration.is_zero() {
            return (self.to, false);
        }
        let x = now.duration_since(self.started).as_secs_f32() / tr.duration.as_secs_f32();
        if x >= 1.0 {
            (self.to, false)
        } else {
            (lerp(self.from, self.to, tr.ease.at(x)), true)
        }
    }
}

static REDUCE_MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Reduce motion (a setting): tweens and springs jump straight to their targets.
pub fn set_reduce_motion(on: bool) {
    REDUCE_MOTION.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Animate smoothly toward `target` whenever `target` changes. Starts settled at `target` on first frame.
pub fn tween(id: impl Into<ElementId>, target: f32, tr: Transition, window: &mut Window) -> f32 {
    tween_from(id, target, target, tr, window)
}

/// Run a 0..1 transition when a mounted view changes revision. A fresh view (including
/// one revisited after navigating away) starts at rest, even with a nonzero revision.
pub fn tween_on_change(id: impl Into<ElementId>, revision: usize, tr: Transition, window: &mut Window) -> f32 {
    window.with_global_id(id.into(), |global_id, window| {
        let mounted = window.with_element_state::<(), _>(global_id, |prev, _| (prev.is_some(), ()));
        tween_from(revision, if mounted { 0.0 } else { 1.0 }, 1.0, tr, window)
    })
}

/// Animate from `initial` to `target` on mount, and smoothly from current value on subsequent changes.
pub fn tween_from(
    id: impl Into<ElementId>,
    initial: f32,
    target: f32,
    tr: Transition,
    window: &mut Window,
) -> f32 {
    let tr = if reduce_motion() { Transition { duration: Duration::ZERO, ..tr } } else { tr };
    let now = Instant::now();
    let (value, moving) = window.with_global_id(id.into(), |global_id, window| {
        window.with_element_state::<TweenState, _>(global_id, |state, _| {
            let mut st = state.unwrap_or(TweenState {
                from: initial,
                to: target,
                started: now,
            });
            if (st.to - target).abs() > 1e-4 {
                let current = st.sample(tr, now).0;
                st = TweenState {
                    from: current,
                    to: target,
                    started: now,
                };
            }
            let result = st.sample(tr, now);
            (result, st)
        })
    });
    if moving {
        window.request_animation_frame();
    }
    value
}

// ---------------------------------------------------------------------------------------------
// Springs
// ---------------------------------------------------------------------------------------------

/// A damped spring. Unlike a tween it keeps its velocity when the target moves mid-flight, so a
/// tab that's still sliding when another one opens carries on smoothly instead of restarting, and
/// an underdamped one overshoots a little and settles: the "bouncy" feel.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    /// Lively, with a visible overshoot (damping ratio ~0.55): tabs sliding into place.
    pub const BOUNCY: Spring = Spring { stiffness: 420.0, damping: 22.5 };
    /// Quick and nearly critically damped (~0.85): things leaving, highlights following.
    pub const SNAPPY: Spring = Spring { stiffness: 560.0, damping: 40.0 };
    /// Soft and slower, still a touch of overshoot (~0.65): larger surfaces.
    pub const GENTLE: Spring = Spring { stiffness: 240.0, damping: 20.0 };
}

struct SpringState {
    value: f32,
    velocity: f32,
    target: f32,
    /// Distance of the current move, so "at rest" scales with it (pixels vs 0..1 progress).
    span: f32,
    last: Instant,
}

impl SpringState {
    fn advance(&mut self, s: Spring, now: Instant) -> bool {
        // Long gaps (a hidden window, a stall) shouldn't fling the value; cap one frame at 1/20 s.
        let mut dt = now.duration_since(self.last).as_secs_f32().min(0.05);
        self.last = now;
        const STEP: f32 = 1.0 / 480.0;
        while dt > 0.0 {
            let h = dt.min(STEP);
            let accel = -s.stiffness * (self.value - self.target) - s.damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            dt -= h;
        }
        let rest = 0.001 * self.span.max(1.0);
        if (self.value - self.target).abs() < rest && self.velocity.abs() < rest * 10.0 {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

/// Spring toward `target`, starting settled at it on the first frame.
pub fn spring(id: impl Into<ElementId>, target: f32, s: Spring, window: &mut Window) -> f32 {
    spring_from(id, target, target, s, window)
}

/// Spring from `initial` on mount, then toward `target` whenever it changes, keeping velocity.
pub fn spring_from(id: impl Into<ElementId>, initial: f32, target: f32, s: Spring, window: &mut Window) -> f32 {
    let now = Instant::now();
    let (value, moving) = window.with_global_id(id.into(), |global_id, window| {
        window.with_element_state::<SpringState, _>(global_id, |state, _| {
            let mut st = state.unwrap_or(SpringState {
                value: initial,
                velocity: 0.0,
                target,
                span: (target - initial).abs(),
                last: now,
            });
            if (st.target - target).abs() > 1e-4 {
                st.span = (target - st.value).abs().max(st.span * 0.25);
                st.target = target;
            }
            if reduce_motion() {
                st.value = st.target;
                st.velocity = 0.0;
                return ((st.value, false), st);
            }
            let moving = st.advance(s, now);
            ((st.value, moving), st)
        })
    });
    if moving {
        window.request_animation_frame();
    }
    value
}

/// Puts a spring at `value`, at rest, without animating: an element that was hidden reappears in
/// its new place rather than flying there from where it was last seen.
pub fn spring_set(id: impl Into<ElementId>, value: f32, window: &mut Window) {
    let now = Instant::now();
    window.with_global_id(id.into(), |global_id, window| {
        window.with_element_state::<SpringState, _>(global_id, |_, _| {
            ((), SpringState { value, velocity: 0.0, target: value, span: 1.0, last: now })
        })
    });
}

/// Pins a spring to a value the pointer is driving (a dragged tab), measuring its velocity so
/// that, once let go, [`spring`] carries that momentum into the settle.
pub fn spring_track(id: impl Into<ElementId>, value: f32, window: &mut Window) {
    let now = Instant::now();
    window.with_global_id(id.into(), |global_id, window| {
        window.with_element_state::<SpringState, _>(global_id, |state, _| {
            let st = match state {
                Some(prev) => {
                    let dt = now.duration_since(prev.last).as_secs_f32();
                    let v = if dt > 0.0 && dt < 0.1 { (value - prev.value) / dt } else { 0.0 };
                    // Smooth the pointer's jitter a little.
                    SpringState { value, velocity: prev.velocity * 0.4 + v * 0.6, target: value, span: prev.span, last: now }
                }
                None => SpringState { value, velocity: 0.0, target: value, span: 1.0, last: now },
            };
            ((), st)
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_endpoints_and_monotonicity() {
        assert_eq!(Ease::OUT.at(0.0), 0.0);
        assert_eq!(Ease::OUT.at(1.0), 1.0);
        assert!(Ease::OUT.at(0.3) > 0.5);
        assert!(Ease::SWIFT.at(0.5) > Ease::SWIFT.at(0.2));
    }

    fn run(s: Spring, from: f32, to: f32) -> (f32, f32, f32) {
        let t0 = Instant::now();
        let mut st = SpringState { value: from, velocity: 0.0, target: to, span: (to - from).abs(), last: t0 };
        let (mut peak, mut settled_at) = (from, 0.0);
        for frame in 1..=600 {
            let now = t0 + Duration::from_micros(frame * 8_333);
            let moving = st.advance(s, now);
            peak = if to > from { peak.max(st.value) } else { peak.min(st.value) };
            if !moving {
                settled_at = frame as f32 / 120.0;
                break;
            }
        }
        (st.value, peak, settled_at)
    }

    #[test]
    fn springs_settle_and_bounce() {
        let (end, peak, t) = run(Spring::BOUNCY, 0.0, 100.0);
        assert_eq!(end, 100.0);
        assert!(peak > 104.0 && peak < 125.0, "bouncy overshoots a little: {peak}");
        assert!(t > 0.2 && t < 1.0, "settles quickly: {t}s");
        let (end, peak, _) = run(Spring::SNAPPY, 1.0, 0.0);
        assert_eq!(end, 0.0);
        assert!(peak > -0.03, "snappy barely overshoots: {peak}");
    }
}
