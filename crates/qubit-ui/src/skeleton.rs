//! Skeletons: soft bones in the shape of the content that's on its way, so a view keeps its
//! layout while it loads instead of showing a spinner or "Loading…". Every bone on screen shares
//! one slow pulse; with Reduce motion they hold still.

use crate::motion::reduce_motion;
use crate::spx as px;
use crate::theme::{Mode, QubitTheme, alpha};
use gpui::{App, Div, Hsla, Window, div, prelude::*, relative};
use std::sync::OnceLock;
use std::time::Duration;
// std's on native; the browser's clock on wasm, where std's `Instant::now()` panics.
use web_time::Instant;

/// Bone fill on the page, a pane or a card.
pub fn bone_color(t: &QubitTheme) -> Hsla {
    alpha(t.ink, if t.mode == Mode::Dark { 0.09 } else { 0.075 })
}

/// Bone fill on the obsidian surfaces (logs, editors, terminals).
pub fn obsidian_bone_color(t: &QubitTheme) -> Hsla {
    alpha(t.obsidian_ink, 0.12)
}

/// Opacity of the shared pulse right now: 1.0 → 0.5 → 1.0 every 1.5 s, eased. Keeps the current
/// view repainting while a skeleton is on screen.
pub fn skeleton_pulse(window: &Window, cx: &mut App) -> f32 {
    if reduce_motion() {
        return 1.0;
    }
    static START: OnceLock<Instant> = OnceLock::new();
    let x = (START.get_or_init(Instant::now).elapsed().as_secs_f32() % 1.5) / 1.5;
    let wave = 0.5 - 0.5 * (x * std::f32::consts::TAU).cos();
    let view = window.current_view();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(40)).await;
        let _ = cx.update(|cx| cx.notify(view));
    })
    .detach();
    1.0 - 0.5 * wave
}

/// A wrapper that carries the pulse; put bones inside it.
pub fn skeleton(window: &Window, cx: &mut App) -> Div {
    div().opacity(skeleton_pulse(window, cx))
}

/// One bone of a fixed size.
pub fn bone(w: f32, h: f32, color: Hsla) -> Div {
    div().w(px(w)).h(px(h)).flex_shrink_0().rounded(px((h * 0.5).min(6.0))).bg(color)
}

/// One bone as a fraction of its parent's width.
pub fn bone_rel(frac: f32, h: f32, color: Hsla) -> Div {
    div().w(relative(frac)).h(px(h)).flex_shrink_0().rounded(px((h * 0.5).min(6.0))).bg(color)
}

/// A round bone (avatar, status dot, gauge).
pub fn bone_round(size: f32, color: Hsla) -> Div {
    div().size(px(size)).flex_shrink_0().rounded(px(999.0)).bg(color)
}

/// Widths that vary row to row like real names and lines do, the same every frame.
pub fn bone_width(i: usize) -> f32 {
    const W: [f32; 9] = [0.62, 0.44, 0.71, 0.53, 0.36, 0.66, 0.48, 0.58, 0.41];
    W[i % W.len()]
}

/// Lower rows fade out, so a skeleton reads as "more coming", not as a fixed number of rows.
pub fn row_fade(i: usize, n: usize) -> f32 {
    1.0 - 0.6 * (i as f32 / n.max(1) as f32)
}

/// Shape of one row in [`skeleton_list`].
#[derive(Clone, Copy)]
pub struct SkelRow {
    /// Row height (a list row is 44, a two-line row 52).
    pub height: f32,
    /// A leading round bone (avatar) or square one (icon), and its size.
    pub lead: Option<(f32, bool)>,
    /// A second, shorter line under the title.
    pub sub: bool,
    /// Trailing pills (role, badge, age) and their widths.
    pub trailing: &'static [f32],
}

impl SkelRow {
    pub const LIST: SkelRow = SkelRow { height: 44.0, lead: Some((15.0, false)), sub: false, trailing: &[54.0] };
    pub const PERSON: SkelRow = SkelRow { height: 52.0, lead: Some((28.0, true)), sub: true, trailing: &[58.0] };
}

/// Rows in the shape of a list card's rows (`ssh::widgets::list_row`: 6pt inset, 10pt padding).
pub fn skeleton_list(n: usize, row: SkelRow, color: Hsla) -> Div {
    div().flex().flex_col().py(px(6.0)).children((0..n).map(|i| {
        div()
            .h(px(row.height))
            .mx(px(6.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .opacity(row_fade(i, n))
            .when_some(row.lead, |d, (size, round)| {
                d.child(if round { bone_round(size, color) } else { bone(size, size, color).rounded(px(4.0)) })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(bone_rel(bone_width(i) * 0.7, 9.0, color))
                    .when(row.sub, |d| d.child(bone_rel(bone_width(i + 4) * 0.55, 7.0, color))),
            )
            .children(row.trailing.iter().map(|w| bone(*w, 16.0, color).rounded(px(999.0))))
    }))
}

/// Lines of text: with `gutter`, code (line numbers, indented lines); without, a log (flush left).
pub fn skeleton_lines(n: usize, gutter: bool, color: Hsla) -> Div {
    const INDENT: [f32; 12] = [0.0, 0.0, 16.0, 16.0, 32.0, 16.0, 0.0, 16.0, 32.0, 32.0, 16.0, 0.0];
    div().flex().flex_col().py(px(10.0)).children((0..n).map(|i| {
        div()
            .h(px(18.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(14.0))
            .opacity(row_fade(i, n))
            .when(gutter, |d| d.child(div().w(px(22.0)).flex().justify_end().child(bone(10.0 + 4.0 * ((i + 1) >= 10) as u8 as f32, 7.0, color))))
            .child(div().pl(px(if gutter { INDENT[i % INDENT.len()] } else { 0.0 })).flex_1().min_w_0().child(bone_rel(bone_width(i * 2 + 1) * 0.8, 8.0, color)))
    }))
}
