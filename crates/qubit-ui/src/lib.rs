//! Qubit UI — 1:1 Qubit design system website design system for GPUI.

pub mod assets;
pub mod components;
pub mod input;
pub mod motion;
pub mod syntax;
pub mod theme;

pub use assets::Assets;
pub use components::*;
pub use input::{InputChanged, InputEscaped, InputSubmitted, QubitInput};
pub use motion::{Ease, Transition, lerp, tween, tween_from};
pub use syntax::{highlight_cli_command, highlight_log_line, highlight_yaml_line};
pub use theme::{FONT_MONO, FONT_SANS, Mode, QubitTheme, alpha, hex, hexa, mix};

use gpui::App;

/// Register Suisse Intl & JetBrains Mono fonts, keybindings, and initial Qubit theme.
pub fn init(cx: &mut App, mode: Mode) {
    cx.text_system()
        .add_fonts(assets::fonts())
        .expect("Qubit UI embedded fonts should load");
    input::bind_keys(cx);
    cx.set_global(QubitTheme::new(mode));
}

/// Switch Light/Dark mode and repaint all windows immediately.
pub fn set_mode(cx: &mut App, mode: Mode) {
    cx.set_global(QubitTheme::new(mode));
    cx.refresh_windows();
}
