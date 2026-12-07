//! The browser build's stand-in for `terminal.rs`: `libghostty-vt` is a native (Zig-built)
//! library, so in the browser the terminal is a quiet placeholder with the same public API. It
//! keeps the focus handle and key context (so keymaps treat it as a terminal), shows one line,
//! ignores bytes and keys, and never emits events.

use crate::theme::{FONT_MONO, QubitTheme};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Window, div, font, px,
};

/// Events emitted by `GhosttyTerminal` for the host workspace / Kubernetes exec stream.
#[derive(Clone, Debug)]
pub enum TerminalEvent {
    /// Encoded keyboard, paste, or VT query response bytes to write to the remote PTY stdin.
    Input(Vec<u8>),
    /// Terminal grid dimensions changed; forward to Kubernetes `TerminalSize`.
    Resize { cols: u16, rows: u16 },
    /// User copied selected terminal text (`⌘C`).
    Copied,
}

const NOTICE: &str = "Terminal is in the desktop app";

/// Placeholder for the GPUI terminal in the browser.
pub struct GhosttyTerminal {
    focus_handle: FocusHandle,
    cols: u16,
    rows: u16,
    /// Glyph size in logical px at 100% zoom (default 12).
    font_px: f32,
}

impl EventEmitter<TerminalEvent> for GhosttyTerminal {}

impl Focusable for GhosttyTerminal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl GhosttyTerminal {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            cols: 80,
            rows: 24,
            font_px: 12.0,
        }
    }

    /// Set the glyph size in logical px at 100% zoom (clamped to 9..=24).
    pub fn set_font_size(&mut self, px: f32, cx: &mut Context<Self>) {
        let px = px.clamp(9.0, 24.0);
        if (self.font_px - px).abs() > f32::EPSILON {
            self.font_px = px;
            cx.notify();
        }
    }

    pub fn font_size(&self) -> f32 {
        self.font_px
    }

    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub fn is_scrolled_up(&self) -> bool {
        false
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    pub fn scroll_to_bottom(&mut self, _cx: &mut Context<Self>) {}

    /// Ignored in the browser.
    pub fn feed_bytes(&mut self, _bytes: &[u8], _cx: &mut Context<Self>) {}

    /// Ignored in the browser.
    pub fn write_local_notice(&mut self, _text: &str, _cx: &mut Context<Self>) {}

    pub fn copy_selection(&mut self, _cx: &mut Context<Self>) -> bool {
        false
    }

    pub fn has_selection(&self) -> bool {
        false
    }

    pub fn selected_text(&self) -> Option<String> {
        None
    }
}

impl Render for GhosttyTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let font_size = window.rem_size() * (self.font_px / 16.0);
        div()
            .id("ghostty-terminal-surface")
            .key_context("GhosttyTerminal")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .px(px(10.0))
            .py(px(8.0))
            .font(font(FONT_MONO))
            .text_size(font_size)
            .text_color(t.obsidian_muted)
            .child(NOTICE)
    }
}
