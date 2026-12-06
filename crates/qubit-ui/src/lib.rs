//! Qubit UI — 1:1 Qubit design system website design system for GPUI.

pub mod assets;
pub mod charts;
pub mod components;
pub mod file_icons;
pub mod input;
pub mod motion;
pub mod selectable;
pub mod syntax;
pub mod terminal;
pub mod theme;

pub use assets::Assets;
pub use charts::{ChartSeries, grafana_area_chart, grafana_radial_gauge, grafana_sparkline};
pub use components::*;
pub use input::{InputChanged, InputEscaped, InputSubmitted, QubitInput};
pub use motion::{
    Ease, Spring, Transition, lerp, reduce_motion, set_reduce_motion, spring, spring_from, spring_track, tween,
    tween_from,
};
pub use selectable::{
    GlobalTextSelection, SelectableText, active_selected_text, clear_active_selection,
    register_selection_focus, select_all_active_text, selectable_highlighted_text,
    selectable_line, selectable_text,
};
pub use syntax::{
    cli_command_highlights, highlight_cli_command, highlight_log_line, highlight_yaml_line,
    log_document_highlights, yaml_document_highlights,
};
pub use terminal::{GhosttyTerminal, TerminalEvent};
pub use theme::{FONT_BRAND, FONT_MONO, FONT_SANS, Mode, QubitTheme, Tint, alpha, hex, hexa, mix};

use gpui::{App, Rems, rems};

/// Zoom-aware logical pixel: converts `v` px at 100% zoom into `Rems` so `window.set_rem_size`
/// scales fonts, icons, pills, spacing, tables, and sliding indicators proportionally.
#[inline]
pub fn spx(v: f32) -> Rems {
    rems(v / 16.0)
}

/// Register embedded Suisse Intl fonts, keybindings, and initial Qubit theme.
pub fn init(cx: &mut App, mode: Mode) {
    cx.text_system()
        .add_fonts(assets::fonts())
        .expect("Qubit UI embedded fonts should load");
    file_icons::warm();
    input::bind_keys(cx);
    selectable::init_selection(cx);
    cx.set_global(QubitTheme::new(mode));
}

/// Switch Light/Dark mode (keeping the colour theme) and repaint all windows immediately.
pub fn set_mode(cx: &mut App, mode: Mode) {
    let tint = cx.try_global::<QubitTheme>().map(|t| t.tint).unwrap_or_default();
    cx.set_global(QubitTheme::tinted(mode, tint));
    cx.refresh_windows();
}

/// Switch the colour theme (keeping light or dark) and repaint all windows.
pub fn set_tint(cx: &mut App, tint: Tint) {
    let mode = cx.try_global::<QubitTheme>().map(|t| t.mode).unwrap_or(Mode::Dark);
    cx.set_global(QubitTheme::tinted(mode, tint));
    cx.refresh_windows();
}
