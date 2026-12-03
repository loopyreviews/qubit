//! Native 120Hz GPUI motion primitives: cubic-bezier `tween` and `tween_from` backed by
//! GPUI `with_element_state` + `window.request_animation_frame()`.
//! Zero overhead once settled; silky-smooth ProMotion transitions when state changes.

use gpui::{ElementId, Window};
use std::time::{Duration, Instant};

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

/// Animate smoothly toward `target` whenever `target` changes. Starts settled at `target` on first frame.
pub fn tween(id: impl Into<ElementId>, target: f32, tr: Transition, window: &mut Window) -> f32 {
    tween_from(id, target, target, tr, window)
}

/// Animate from `initial` to `target` on mount, and smoothly from current value on subsequent changes.
pub fn tween_from(
    id: impl Into<ElementId>,
    initial: f32,
    target: f32,
    tr: Transition,
    window: &mut Window,
) -> f32 {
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
}
