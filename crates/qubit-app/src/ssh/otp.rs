//! The six-box two-factor code field, with the same motion as Breezy's `InputOTP`
//! (packages/ui/src/components/input-otp.tsx): a ring that springs to the caret and stretches over a
//! selection, digits that rise in as they're typed, a wash across the boxes when a code is pasted,
//! a wave while it's checked, and a green sweep with a small hop when it's accepted.
//!
//! An invisible `QubitInput` sits over the boxes and does the typing, pasting, selecting and IME;
//! this only draws its text and caret as boxes.

use gpui::{App, Div, ElementId, Entity, FontWeight, SharedString, Window, div, prelude::*};
use qubit_ui::{
    Ease, QubitInput, QubitTheme, Spring, Transition, alpha, reduce_motion, spring, spring_from,
    spring_set, spx as px, tween,
};
use web_time::Instant;

use super::widgets::{green, red};

pub const LEN: usize = 6;

const SLOT_W: f32 = 50.0;
const SLOT_H: f32 = 56.0;
const GAP: f32 = 10.0;
const RADIUS: f32 = 12.0;
/// The ring is drawn this far outside the box it surrounds (its stroke is 2px).
const RING: f32 = 2.0;

/// Paste and success sweeps: (seconds per box, seconds between boxes), Breezy's `SWEEP_TIMING`.
const PASTE: (f32, f32) = (0.4, 0.045);
const SUCCESS: (f32, f32) = (0.42, 0.048);
/// One loop of the "checking" wave and the delay between neighbouring boxes.
const WAVE: (f32, f32) = (1.1, 0.09);
/// `cubic-bezier(0.22, 1, 0.36, 1)`, the curve every sweep runs on.
const SWEEP_EASE: Ease = Ease(0.22, 1.0, 0.36, 1.0);
/// About motion's `{ type: 'spring', duration: 0.3, bounce: 0.18 }` for the ring.
const RING_SPRING: Spring = Spring { stiffness: 520.0, damping: 34.0 };
/// About `{ type: 'spring', duration: 0.3, bounce: 0.2 }` for a digit rising in.
const DIGIT_SPRING: Spring = Spring { stiffness: 480.0, damping: 30.0 };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Paste,
    Success,
}

#[derive(Clone, Copy, Debug)]
pub struct Sweep {
    from: usize,
    to: usize,
    tone: Tone,
    started: Instant,
}

impl Sweep {
    fn timing(&self) -> (f32, f32) {
        match self.tone {
            Tone::Paste => PASTE,
            Tone::Success => SUCCESS,
        }
    }

    /// 0..1 through box `i`'s part of the sweep, or `None` when the sweep doesn't touch it.
    fn progress(&self, i: usize, now: Instant) -> Option<f32> {
        if i < self.from || i >= self.to {
            return None;
        }
        let (dur, stagger) = self.timing();
        let t = now.duration_since(self.started).as_secs_f32() - (i - self.from) as f32 * stagger;
        Some((t / dur).clamp(0.0, 1.0))
    }

    fn running(&self, now: Instant) -> bool {
        let (dur, stagger) = self.timing();
        now.duration_since(self.started).as_secs_f32() < dur + stagger * (self.to - self.from) as f32
    }
}

/// What the field remembers between frames.
#[derive(Default, Debug)]
pub struct OtpState {
    sweep: Option<Sweep>,
    /// Digits in the field after the last change, to tell a paste from a keystroke.
    filled: usize,
    /// When the code went off to be checked; drives the wave.
    checking: Option<Instant>,
    pub invalid: bool,
    pub success: bool,
}

impl OtpState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The field now holds `len` digits.
    pub fn changed(&mut self, len: usize) {
        if len > self.filled + 1 && !reduce_motion() {
            self.sweep = Some(Sweep { from: self.filled, to: len, tone: Tone::Paste, started: Instant::now() });
        }
        self.filled = len;
        self.invalid = false;
    }

    pub fn checking(&mut self, on: bool) {
        self.checking = on.then(Instant::now);
    }

    /// The code was wrong: red ring, empty boxes.
    pub fn rejected(&mut self) {
        self.checking = None;
        self.invalid = true;
        self.filled = 0;
        self.sweep = None;
    }

    pub fn accepted(&mut self) {
        self.checking = None;
        self.success = true;
        if !reduce_motion() {
            self.sweep = Some(Sweep { from: 0, to: LEN, tone: Tone::Success, started: Instant::now() });
        }
    }
}

fn eid(id: &str, part: impl std::fmt::Display) -> ElementId {
    SharedString::from(format!("{id}-{part}")).into()
}

/// Keep only digits, at most six.
pub fn sanitize(v: &str) -> String {
    v.chars().filter(char::is_ascii_digit).take(LEN).collect()
}

/// Width of the whole row.
pub const WIDTH: f32 = SLOT_W * LEN as f32 + GAP * (LEN - 1) as f32;

/// Piecewise-linear keyframes over `u` in 0..1: `[(at, value), ...]`, `at` ascending.
fn keyframes(u: f32, frames: &[(f32, f32)]) -> f32 {
    let mut prev = frames[0];
    for &f in frames {
        if u <= f.0 {
            let span = f.0 - prev.0;
            let k = if span <= 0.0 { 1.0 } else { (u - prev.0) / span };
            return prev.1 + (f.1 - prev.1) * k;
        }
        prev = f;
    }
    prev.1
}

/// The ease-in-out of CSS's `ease-in-out`, for the wave.
fn ease_in_out(x: f32) -> f32 {
    Ease(0.42, 0.0, 0.58, 1.0).at(x)
}

/// The field. `focused` is whether `input` has focus; `checking` whether the code is with the
/// server right now.
pub fn otp_field(
    id: &'static str,
    input: &Entity<QubitInput>,
    state: &OtpState,
    focused: bool,
    window: &mut Window,
    cx: &App,
    t: &QubitTheme,
) -> Div {
    let now = Instant::now();
    let (code, sel) = {
        let i = input.read(cx);
        (i.text().to_string(), i.selected_range())
    };
    let chars: Vec<char> = code.chars().collect();
    let complete = chars.len() >= LEN;

    // Which boxes the caret covers (digits are one byte each, so byte offsets are box indices).
    let first = sel.start.min(LEN - 1);
    let last = if sel.end > sel.start { (sel.end - 1).min(LEN - 1) } else { first };
    let shown = focused && !state.success && (!complete || last > first);
    let step = SLOT_W + GAP;
    let (x, w) = (first as f32 * step, (last - first) as f32 * step + SLOT_W);
    let (rx, rw) = if shown {
        (spring(eid(id, "ring-x"), x, RING_SPRING, window), spring(eid(id, "ring-w"), w, RING_SPRING, window))
    } else {
        // Out of sight it waits where it will reappear, instead of flying in from where it left.
        spring_set(eid(id, "ring-x"), x, window);
        spring_set(eid(id, "ring-w"), w, window);
        (x, w)
    };
    let ring_o = tween(eid(id, "ring-o"), if shown { 1.0 } else { 0.0 }, Transition::ms(200, Ease::OUT), window);

    let mut animating = false;
    if let Some(s) = state.sweep {
        animating |= s.running(now);
    }
    let checking = state.checking.filter(|_| complete && !state.success && !reduce_motion());
    animating |= checking.is_some();
    if animating {
        window.request_animation_frame();
    }

    let slots = (0..LEN).map(|i| {
        let ch = chars.get(i).copied();
        let active = focused && i >= first && i <= last;
        let sweep = state.sweep.and_then(|s| s.progress(i, now).map(|u| (s.tone, u)));

        // A hop as the success wash passes over the box.
        let hop = match sweep {
            Some((Tone::Success, u)) => keyframes(SWEEP_EASE.at(u), &[(0.0, 0.0), (0.45, -3.0), (1.0, 0.0)]),
            _ => 0.0,
        };

        // The wave while the code is being checked.
        let (wave_o, wave_y) = match checking {
            Some(since) => {
                let t = now.duration_since(since).as_secs_f32() - i as f32 * WAVE.1;
                if t < 0.0 {
                    (0.55, 0.0)
                } else {
                    let u = (t / WAVE.0).fract();
                    let k = if u < 0.3 { ease_in_out(u / 0.3) } else if u < 0.6 { 1.0 - ease_in_out((u - 0.3) / 0.3) } else { 0.0 };
                    (0.55 + 0.45 * k, -2.0 * k)
                }
            }
            None => (1.0, 0.0),
        };

        let trail = sweep.map(|(tone, u)| {
            let e = SWEEP_EASE.at(u);
            match tone {
                Tone::Paste => {
                    let o = keyframes(e, &[(0.0, 0.0), (0.4, 1.0), (1.0, 0.0)]);
                    let sx = 0.4 + 0.6 * e;
                    div()
                        .absolute()
                        .top_0()
                        .left(px(SLOT_W * (1.0 - sx) / 2.0))
                        .w(px(SLOT_W * sx))
                        .h(px(SLOT_H))
                        .rounded(px(RADIUS))
                        .bg(alpha(t.ink, 0.16 * o))
                }
                Tone::Success => {
                    let o = keyframes(e, &[(0.0, 0.0), (0.35, 1.0), (1.0, 0.0)]);
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(RADIUS))
                        .bg(alpha(green(), 0.22 * o))
                        .border_1()
                        .border_color(alpha(green(), 0.45 * o))
                }
            }
        });

        // The digit rises into place; the "0" placeholder fades out under it.
        let digit = ch.map(|c| {
            let p = spring_from(eid(id, format_args!("digit-{i}-{c}")), 0.0, 1.0, DIGIT_SPRING, window);
            div()
                .absolute()
                .top(px((1.0 - p) * 6.0 + wave_y))
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.ink)
                .opacity(p.clamp(0.0, 1.0) * wave_o)
                .child(c.to_string())
        });
        let hint = tween(eid(id, format_args!("hint-{i}")), if ch.is_some() { 0.0 } else { 1.0 }, Transition::ms(150, Ease::OUT), window);

        div()
            .relative()
            .flex_shrink_0()
            .w(px(SLOT_W))
            .h(px(SLOT_H))
            .top(px(hop))
            .rounded(px(RADIUS))
            .bg(alpha(t.ink, if active { 0.10 } else { 0.06 }))
            .border_1()
            .border_color(alpha(t.ink, 0.08))
            .text_size(px(24.0))
            .font_weight(FontWeight::SEMIBOLD)
            .children(trail)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(alpha(t.ink, 0.2))
                    .opacity(hint)
                    .child("0"),
            )
            .children(digit)
    });

    div()
        .relative()
        .w(px(WIDTH))
        .h(px(SLOT_H))
        .flex()
        .gap(px(GAP))
        .children(slots)
        .child(
            div()
                .absolute()
                .top(px(-RING))
                .left(px(rx - RING))
                .w(px(rw + RING * 2.0))
                .h(px(SLOT_H + RING * 2.0))
                .rounded(px(RADIUS + RING))
                .border_2()
                .border_color(if state.invalid { red() } else { alpha(t.ink, 0.75) })
                .opacity(ring_o),
        )
        // The real input, invisible, over everything: it takes the clicks and the keys.
        .child(div().absolute().top_0().left_0().size_full().opacity(0.0).child(input.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_keeps_six_digits() {
        assert_eq!(sanitize("12 34-56 78"), "123456");
        assert_eq!(sanitize("abc"), "");
    }

    #[test]
    fn keyframes_interpolate() {
        let f = [(0.0, 0.0), (0.4, 1.0), (1.0, 0.0)];
        assert_eq!(keyframes(0.0, &f), 0.0);
        assert!((keyframes(0.2, &f) - 0.5).abs() < 1e-5);
        assert_eq!(keyframes(0.4, &f), 1.0);
        assert_eq!(keyframes(1.0, &f), 0.0);
    }

    #[test]
    fn paste_sweeps_only_the_new_digits() {
        let mut s = OtpState::default();
        s.changed(1);
        assert!(s.sweep.is_none(), "a keystroke is not a paste");
        s.changed(6);
        let sw = s.sweep.expect("a paste sweeps");
        assert_eq!((sw.from, sw.to, sw.tone), (1, 6, Tone::Paste));
    }
}
