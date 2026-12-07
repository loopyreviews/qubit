//! Column widths people set by dragging a column's edge in any table, kept in the prefs file.
//!
//! A table asks [`width`] for each column (falling back to its own default) and puts a [`grip`]
//! in each resizable header cell. The grip measures the cell as drawn, so a column whose default
//! is a share of the table (Permissions) resizes from wherever it is on screen. Double-clicking a
//! grip puts the column back to its default.

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Global, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Window, canvas, div, prelude::*,
};
use qubit_ui::{QubitTheme, alpha, spx as px};
use std::collections::{BTreeMap, HashMap};

const MIN_W: f32 = 44.0;
const MAX_W: f32 = 1200.0;

/// Which edge of the column the grip sits on. Columns to the right of a table's flexible column
/// grow leftwards, so their grip is on the left; the boundary then follows the pointer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

#[derive(Default)]
struct ColumnWidths {
    /// "table/column" → width in layout units (zoom doesn't change it).
    widths: BTreeMap<String, f32>,
    /// Each grip's column as last drawn, in layout units.
    measured: HashMap<String, f32>,
    drag: Option<Drag>,
}

struct Drag {
    key: String,
    start_x: f32,
    start_w: f32,
    sign: f32,
}

impl Global for ColumnWidths {}

fn key(table: &str, col: &str) -> String {
    format!("{table}/{col}")
}

/// Load the saved widths. Snapshot runs start from the defaults.
pub fn init(cx: &mut App) {
    let widths = if std::env::var_os("QUBIT_SNAPSHOT").is_some() {
        BTreeMap::new()
    } else {
        crate::settings::read_pref("column_widths").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    };
    cx.set_global(ColumnWidths { widths, ..Default::default() });
}

fn save(cx: &App) {
    if std::env::var_os("QUBIT_SNAPSHOT").is_some() {
        return;
    }
    if let Some(g) = cx.try_global::<ColumnWidths>() {
        crate::settings::write_pref("column_widths", serde_json::to_value(&g.widths).unwrap_or_default());
    }
}

/// The width someone dragged this column to, if they did.
pub fn width(cx: &App, table: &str, col: &str) -> Option<f32> {
    cx.try_global::<ColumnWidths>()?.widths.get(&key(table, col)).copied()
}

fn scale(window: &Window) -> f32 {
    f32::from(window.rem_size()) / 16.0
}

/// The grab strip on one edge of a header cell, plus what measures the cell. Put it last in a
/// `relative()` header cell.
pub fn grip(table: &str, col: &str, edge: Edge, t: &QubitTheme, cx: &App) -> impl IntoElement {
    let k = key(table, col);
    let active = cx.try_global::<ColumnWidths>().and_then(|g| g.drag.as_ref()).is_some_and(|d| d.key == k);
    let (k_measure, k_down, k_drag) = (k.clone(), k.clone(), k.clone());
    let line = alpha(t.ink, 0.28);
    let line_active = t.accent;
    div()
        .absolute()
        .inset_0()
        // Measure the cell as drawn, so a drag starts from its real width.
        .child(
            canvas(
                move |bounds: Bounds<Pixels>, window, cx| {
                    let w = f32::from(bounds.size.width) / scale(window);
                    if let Some(g) = cx.try_global::<ColumnWidths>()
                        && g.measured.get(&k_measure) != Some(&w)
                    {
                        cx.global_mut::<ColumnWidths>().measured.insert(k_measure.clone(), w);
                    }
                },
                // While this column is the one being dragged, follow the pointer anywhere in the
                // window until the button comes up.
                move |_, _, window, _| {
                    if !active {
                        return;
                    }
                    window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                    window.on_mouse_event(|ev: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let s = scale(window);
                        let g = cx.global_mut::<ColumnWidths>();
                        let Some(d) = &g.drag else { return };
                        let w = (d.start_w + d.sign * (f32::from(ev.position.x) - d.start_x) / s).clamp(MIN_W, MAX_W).round();
                        if g.widths.get(&d.key) != Some(&w) {
                            let key = d.key.clone();
                            g.widths.insert(key, w);
                            window.refresh();
                        }
                    });
                    let k = k_drag.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let g = cx.global_mut::<ColumnWidths>();
                        if g.drag.as_ref().is_some_and(|d| d.key == k) {
                            g.drag = None;
                            save(cx);
                            window.refresh();
                        }
                    });
                },
            )
            .size_full(),
        )
        .child(
            div()
                .id(gpui::SharedString::from(format!("col-grip-{k}")))
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(10.0))
                .when(edge == Edge::Left, |d| d.left(px(-8.0)))
                .when(edge == Edge::Right, |d| d.right(px(-8.0)))
                .flex()
                .justify_center()
                .cursor(CursorStyle::ResizeLeftRight)
                .group("col-grip")
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                    // Never a click on the header under it (that sorts).
                    cx.stop_propagation();
                    let g = cx.global_mut::<ColumnWidths>();
                    if ev.click_count >= 2 {
                        g.widths.remove(&k_down);
                        g.drag = None;
                        save(cx);
                    } else {
                        let start_w = g.widths.get(&k_down).or_else(|| g.measured.get(&k_down)).copied().unwrap_or(120.0);
                        g.drag = Some(Drag {
                            key: k_down.clone(),
                            start_x: f32::from(ev.position.x),
                            start_w,
                            sign: if edge == Edge::Left { -1.0 } else { 1.0 },
                        });
                    }
                    window.refresh();
                })
                .child(
                    div()
                        .w(px(2.0))
                        .my(px(7.0))
                        .rounded(px(1.0))
                        .when(active, |d| d.bg(line_active))
                        .when(!active, |d| d.group_hover("col-grip", |s| s.bg(line))),
                ),
        )
}
