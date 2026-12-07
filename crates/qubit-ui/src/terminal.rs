//! Native GPUI interactive terminal powered by official `libghostty-vt` (Ghostty's VT engine).
//!
//! Supports full xterm-256color / TrueColor SGR styling, alternate screen buffers (`vim`, `top`,
//! `less`), Ghostty key encoding (Tab completion, Ctrl/Alt/Meta combos, arrows, application cursor
//! mode, Kitty keyboard flags), bracketed paste (`⌘V`), scrollback history, automatic PTY resize,
//! and click-drag / double-click / triple-click text selection with `⌘C`.

use crate::selectable::clear_active_selection;
use crate::theme::{FONT_MONO, QubitTheme, alpha};
use ghostty_vt::key::{
    Action as KeyAction, Encoder as KeyEncoder, Event as KeyEvent, Key as GhosttyKey,
    Mods as KeyMods, OptionAsAlt,
};
use ghostty_vt::paste;
use ghostty_vt::render::{CellIterator, CursorVisualStyle, RenderState, RowIterator};
use ghostty_vt::screen::CellWide;
use ghostty_vt::style::{RgbColor, Underline};
use ghostty_vt::terminal::{
    Event as TermEvent, Mode as TermMode, Options as TermOptions, ScrollViewport, Terminal,
};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable,
    FontStyle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollEvent, SharedString, StrikethroughStyle, Styled, TextRun, UnderlineStyle, Window,
    canvas, div, fill, font, point, px, rgba, size,
};
use std::cell::RefCell;
use std::rc::Rc;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CellPos {
    col: u16,
    row: u16,
}

#[derive(Clone, Copy, Debug)]
struct TerminalSelection {
    anchor: CellPos,
    head: CellPos,
    dragging: bool,
}

impl TerminalSelection {
    fn ordered(self) -> (CellPos, CellPos) {
        if (self.anchor.row, self.anchor.col) <= (self.head.row, self.head.col) {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TerminalLayout {
    origin: Point<Pixels>,
    cell_w: Pixels,
    line_h: Pixels,
    cols: u16,
    rows: u16,
}

impl Default for TerminalLayout {
    fn default() -> Self {
        Self {
            origin: point(px(0.0), px(0.0)),
            cell_w: px(7.2),
            line_h: px(17.4),
            cols: 80,
            rows: 24,
        }
    }
}

#[derive(Clone, Debug)]
struct BgSpan {
    start_col: u16,
    col_count: u16,
    color: Hsla,
}

#[derive(Clone, Debug)]
struct RenderedRow {
    text: SharedString,
    runs: Vec<TextRun>,
    bg_spans: Vec<BgSpan>,
}

#[derive(Clone, Copy, Debug)]
struct RenderedCursor {
    x: u16,
    y: u16,
    style: CursorVisualStyle,
    color: Hsla,
}

#[derive(Clone, Debug)]
struct TerminalFrame {
    rows: Vec<RenderedRow>,
    cursor: Option<RenderedCursor>,
    selection: Option<(CellPos, CellPos)>,
    cols: u16,
    row_count: u16,
    font_size: Pixels,
    focused: bool,
    sel_bg: Hsla,
}

/// Interactive GPUI terminal entity backed by Ghostty's `libghostty-vt`.
pub struct GhosttyTerminal {
    terminal: Terminal,
    render_state: RenderState,
    row_iter: RowIterator,
    cell_iter: CellIterator,
    key_encoder: KeyEncoder,
    focus_handle: FocusHandle,
    cols: u16,
    rows: u16,
    layout: Rc<RefCell<TerminalLayout>>,
    selection: Option<TerminalSelection>,
    last_cells: Vec<Vec<String>>,
    scrolled_up: bool,
    scroll_accum: f32,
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
        let mut terminal = Terminal::new(TermOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 10_000_000,
        })
        .expect("libghostty-vt terminal init");

        let _ = terminal.set_default_bg_color(Some(RgbColor {
            r: 0x11,
            g: 0x11,
            b: 0x13,
        }));
        let _ = terminal.set_default_fg_color(Some(RgbColor {
            r: 0xe8,
            g: 0xe8,
            b: 0xed,
        }));
        let _ = terminal.set_default_cursor_color(Some(RgbColor {
            r: 0x8b,
            g: 0x9b,
            b: 0xff,
        }));

        let render_state = RenderState::new().expect("libghostty-vt render state init");
        let row_iter = RowIterator::new().expect("libghostty-vt row iterator init");
        let cell_iter = CellIterator::new().expect("libghostty-vt cell iterator init");
        let key_encoder = KeyEncoder::new().expect("libghostty-vt key encoder init");

        Self {
            terminal,
            render_state,
            row_iter,
            cell_iter,
            key_encoder,
            focus_handle: cx.focus_handle(),
            cols: 80,
            rows: 24,
            layout: Rc::new(RefCell::new(TerminalLayout::default())),
            selection: None,
            last_cells: Vec::new(),
            scrolled_up: false,
            scroll_accum: 0.0,
            font_px: 12.0,
        }
    }

    /// Set the glyph size in logical px at 100% zoom (clamped to 9..=24). The grid re-measures and
    /// emits `TerminalEvent::Resize` on the next frame.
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
        self.scrolled_up
    }

    /// Clear screen and scrollback (used when starting a fresh container session or pressing Clear).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.terminal.reset();
        self.selection = None;
        self.scrolled_up = false;
        self.scroll_accum = 0.0;
        self.last_cells.clear();
        cx.notify();
    }

    /// Snap the viewport back to the live prompt at the bottom of scrollback.
    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.terminal.scroll_viewport(ScrollViewport::Bottom);
        self.scrolled_up = false;
        self.scroll_accum = 0.0;
        cx.notify();
    }

    /// Feed raw PTY output bytes from Kubernetes exec into Ghostty's VT parser.
    pub fn feed_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        self.terminal.vt_write(bytes);

        let events: Vec<TermEvent> = self.terminal.events().collect();
        for ev in events {
            match ev {
                TermEvent::PtyWrite(reply) => {
                    if !reply.is_empty() {
                        cx.emit(TerminalEvent::Input(reply));
                    }
                }
                TermEvent::ClipboardWrite(cw) => {
                    if let Some(item) = cw
                        .contents
                        .iter()
                        .find(|c| c.mime.starts_with("text/"))
                        .or_else(|| cw.contents.first())
                    {
                        if let Ok(text) = std::str::from_utf8(&item.data) {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                        }
                    }
                }
                _ => {}
            }
        }

        self.scrolled_up = !self.terminal.is_viewport_active().unwrap_or(true);
        cx.notify();
    }

    /// Write a dim/colored local status line into the terminal buffer (e.g., connect/exit notices).
    pub fn write_local_notice(&mut self, text: &str, cx: &mut Context<Self>) {
        self.terminal.vt_write(text.as_bytes());
        self.scrolled_up = !self.terminal.is_viewport_active().unwrap_or(true);
        cx.notify();
    }

    /// Copy the active selection (if any) to the system clipboard. Returns `true` if copied.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.selection = None;
            cx.emit(TerminalEvent::Copied);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection?;
        let (start, end) = sel.ordered();
        if self.last_cells.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        let max_row = (self.last_cells.len() - 1) as u16;
        let r0 = start.row.min(max_row);
        let r1 = end.row.min(max_row);
        for r in r0..=r1 {
            let row_cells = &self.last_cells[r as usize];
            if row_cells.is_empty() {
                lines.push(String::new());
                continue;
            }
            let max_col = (row_cells.len() - 1) as u16;
            let c0 = if r == r0 { start.col.min(max_col) } else { 0 };
            let c1 = if r == r1 { end.col.min(max_col) } else { max_col };
            if c0 > c1 {
                lines.push(String::new());
                continue;
            }
            let mut s = String::new();
            for c in c0..=c1 {
                s.push_str(&row_cells[c as usize]);
            }
            lines.push(s.trim_end().to_string());
        }
        let joined = lines.join("\n");
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    }

    fn apply_resize(
        &mut self,
        cols: u16,
        rows: u16,
        cell_w_px: u32,
        cell_h_px: u32,
        cx: &mut Context<Self>,
    ) {
        let cols = cols.max(10);
        let rows = rows.max(4);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let _ = self.terminal.resize(cols, rows, cell_w_px.max(1), cell_h_px.max(1));
        self.selection = None;
        cx.emit(TerminalEvent::Resize { cols, rows });
        cx.notify();
    }

    fn pixel_to_cell(&self, pos: Point<Pixels>) -> CellPos {
        let layout = *self.layout.borrow();
        let rel_x = (f32::from(pos.x) - f32::from(layout.origin.x)).max(0.0);
        let rel_y = (f32::from(pos.y) - f32::from(layout.origin.y)).max(0.0);
        let cw = f32::from(layout.cell_w).max(1.0);
        let lh = f32::from(layout.line_h).max(1.0);
        let col = (rel_x / cw).floor() as u16;
        let row = (rel_y / lh).floor() as u16;
        CellPos {
            col: col.min(layout.cols.saturating_sub(1)),
            row: row.min(layout.rows.saturating_sub(1)),
        }
    }

    fn handle_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        clear_active_selection(cx);

        let cell = self.pixel_to_cell(ev.position);
        if ev.click_count >= 3 {
            // Triple-click selects the full line
            let max_col = self.cols.saturating_sub(1);
            self.selection = Some(TerminalSelection {
                anchor: CellPos { col: 0, row: cell.row },
                head: CellPos { col: max_col, row: cell.row },
                dragging: false,
            });
        } else if ev.click_count == 2 {
            // Double-click selects the word under cursor
            let (c0, c1) = self.word_bounds_at(cell);
            self.selection = Some(TerminalSelection {
                anchor: CellPos { col: c0, row: cell.row },
                head: CellPos { col: c1, row: cell.row },
                dragging: false,
            });
        } else {
            self.selection = Some(TerminalSelection {
                anchor: cell,
                head: cell,
                dragging: true,
            });
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn handle_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sel) = self.selection else {
            return;
        };
        if !sel.dragging {
            return;
        }
        if !ev.dragging() {
            self.selection = Some(TerminalSelection { dragging: false, ..sel });
            cx.notify();
            return;
        }
        let cell = self.pixel_to_cell(ev.position);
        if cell != sel.head {
            self.selection = Some(TerminalSelection { head: cell, ..sel });
            cx.notify();
        }
    }

    fn handle_mouse_up(
        &mut self,
        _ev: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(sel) = self.selection {
            if sel.dragging {
                if sel.anchor == sel.head {
                    self.selection = None;
                } else {
                    self.selection = Some(TerminalSelection { dragging: false, ..sel });
                }
                cx.notify();
            }
        }
    }

    fn handle_scroll_wheel(
        &mut self,
        ev: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line_h = self.layout.borrow().line_h;
        let delta_px = f32::from(ev.delta.pixel_delta(line_h).y);
        let lh = f32::from(line_h).max(12.0);
        self.scroll_accum += delta_px / lh;
        let whole_lines = self.scroll_accum.trunc() as isize;
        if whole_lines != 0 {
            self.scroll_accum -= whole_lines as f32;
            // In GPUI, scrolling up (toward older history) gives positive delta_y;
            // in Ghostty ScrollViewport::Delta, negative scrolls up into scrollback.
            self.terminal
                .scroll_viewport(ScrollViewport::Delta(-whole_lines));
            self.scrolled_up = !self.terminal.is_viewport_active().unwrap_or(true);
            self.selection = None;
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn word_bounds_at(&self, pos: CellPos) -> (u16, u16) {
        let Some(row) = self.last_cells.get(pos.row as usize) else {
            return (pos.col, pos.col);
        };
        if row.is_empty() {
            return (pos.col, pos.col);
        }
        let col = (pos.col as usize).min(row.len() - 1);
        let is_word = |s: &str| {
            s.chars()
                .next()
                .map(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '~'))
                .unwrap_or(false)
        };
        let target = is_word(&row[col]);
        let mut left = col;
        while left > 0 && is_word(&row[left - 1]) == target {
            left -= 1;
        }
        let mut right = col;
        while right + 1 < row.len() && is_word(&row[right + 1]) == target {
            right += 1;
        }
        (left as u16, right as u16)
    }

    fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &ev.keystroke;
        let mods = ks.modifiers;
        let key_lower = ks.key.to_lowercase();

        // Windows and Linux: Ctrl+Shift+C / Ctrl+C with a selection copy (plain Ctrl+C is still
        // SIGINT), Ctrl+V / Ctrl+Shift+V / Shift+Insert paste, as Windows Terminal does. AltGr
        // arrives as Ctrl+Alt with the character it typed (`@`, `{`, `\` on European layouts).
        if !cfg!(target_os = "macos") {
            let paste = (mods.control && !mods.alt && key_lower == "v")
                || (mods.shift && !mods.control && !mods.alt && key_lower == "insert");
            if paste {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    if !text.is_empty() {
                        self.send_paste(&text, cx);
                    }
                }
                cx.stop_propagation();
                return;
            }
            if mods.control && !mods.alt && key_lower == "c" && (mods.shift || self.selection.is_some()) {
                if self.copy_selection(cx) || mods.shift {
                    self.selection = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
            }
            if mods.control && mods.alt {
                if let Some(kc) = ks.key_char.as_deref().filter(|c| !c.is_empty() && !c.chars().any(char::is_control)) {
                    self.send_raw_input(kc.as_bytes().to_vec(), cx);
                    cx.stop_propagation();
                    return;
                }
            }
        }

        // macOS Command (Platform) shortcuts
        if mods.platform && cfg!(target_os = "macos") {
            match key_lower.as_str() {
                "c" => {
                    if self.copy_selection(cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard() {
                        if let Some(text) = item.text() {
                            if !text.is_empty() {
                                self.send_paste(&text, cx);
                            }
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    self.send_raw_input(vec![0x15], cx); // Ctrl+U: clear to start of line
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    self.send_raw_input(vec![0x01], cx); // Ctrl+A: start of line
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    self.send_raw_input(vec![0x05], cx); // Ctrl+E: end of line
                    cx.stop_propagation();
                    return;
                }
                // Let app-level shortcuts (Cmd+K palette, Cmd+/-/0 zoom, Cmd+W/Q) propagate!
                _ => return,
            }
        }

        // Shift+PageUp / Shift+PageDown for scrollback navigation
        if mods.shift && !mods.control && !mods.alt {
            if key_lower == "pageup" {
                let half = (self.rows as isize / 2).max(1);
                self.terminal.scroll_viewport(ScrollViewport::Delta(-half));
                self.scrolled_up = !self.terminal.is_viewport_active().unwrap_or(true);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if key_lower == "pagedown" {
                let half = (self.rows as isize / 2).max(1);
                self.terminal.scroll_viewport(ScrollViewport::Delta(half));
                self.scrolled_up = !self.terminal.is_viewport_active().unwrap_or(true);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        // Encode keystroke through Ghostty's native KeyEncoder
        let encoded = self.encode_keystroke(ks);
        if !encoded.is_empty() {
            self.send_raw_input(encoded, cx);
            cx.stop_propagation();
        }
    }

    fn send_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        let bracketed = self
            .terminal
            .mode(TermMode::BRACKETED_PASTE)
            .unwrap_or(false);
        let mut src = text.as_bytes().to_vec();
        let mut out = vec![0u8; src.len() + 32];
        let encoded = match paste::encode(&mut src, bracketed, &mut out) {
            Ok(len) => out[..len].to_vec(),
            Err(_) => {
                // Retry with larger buffer if needed
                let mut big = vec![0u8; src.len() * 2 + 64];
                let mut src2 = text.as_bytes().to_vec();
                match paste::encode(&mut src2, bracketed, &mut big) {
                    Ok(len) => big[..len].to_vec(),
                    Err(_) => text.replace('\n', "\r").into_bytes(),
                }
            }
        };
        if !encoded.is_empty() {
            self.send_raw_input(encoded, cx);
        }
    }

    fn send_raw_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if self.scrolled_up {
            self.terminal.scroll_viewport(ScrollViewport::Bottom);
            self.scrolled_up = false;
            self.scroll_accum = 0.0;
        }
        self.selection = None;
        cx.emit(TerminalEvent::Input(bytes));
        cx.notify();
    }

    fn encode_keystroke(&mut self, ks: &gpui::Keystroke) -> Vec<u8> {
        let mods = ks.modifiers;
        let key_lower = ks.key.to_lowercase();

        // Configure Ghostty's key encoder from live terminal state
        self.key_encoder.set_options_from_terminal(&self.terminal);
        self.key_encoder.set_macos_option_as_alt(OptionAsAlt::True);

        let gkey = map_gpui_key(&key_lower);
        let mut gmods = KeyMods::empty();
        if mods.shift {
            gmods |= KeyMods::SHIFT;
        }
        if mods.control {
            gmods |= KeyMods::CTRL;
        }
        if mods.alt {
            gmods |= KeyMods::ALT;
        }
        if mods.platform {
            gmods |= KeyMods::SUPER;
        }

        let mut encoded = Vec::new();
        if gkey != GhosttyKey::Unidentified {
            if let Ok(mut kev) = KeyEvent::new() {
                kev.set_action(KeyAction::Press);
                kev.set_key(gkey);
                kev.set_mods(gmods);

                // For printable keys without Ctrl, pass UTF-8 text + unshifted codepoint
                if !mods.control {
                    if let Some(kc) = crate::key_text(ks) {
                        if !kc.chars().all(|c| c.is_control()) {
                            kev.set_utf8(Some(kc));
                        }
                    }
                }
                if let Some(ch) = key_lower.chars().next() {
                    if key_lower.chars().count() == 1 {
                        kev.set_unshifted_codepoint(ch);
                    }
                }
                let _ = self.key_encoder.encode_to_vec(&kev, &mut encoded);
            }
        }

        // Fallback for composed / international / shifted punctuation characters
        if encoded.is_empty() && !mods.control {
            if let Some(kc) = crate::key_text(ks) {
                if mods.alt && kc.is_ascii() {
                    encoded.push(0x1b);
                }
                encoded.extend_from_slice(kc.as_bytes());
            }
        }

        encoded
    }

    fn build_frame(&mut self, window: &Window, t: &QubitTheme) -> TerminalFrame {
        let font_size = window.rem_size() * (self.font_px / 16.0);
        let focused = self.focus_handle.is_focused(window);
        let default_fg = t.obsidian_ink;
        let default_bg = t.obsidian;
        let sel_bg = alpha(t.accent, 0.38);

        let mut rows_out: Vec<RenderedRow> = Vec::with_capacity(self.rows as usize);
        let mut plain_grid: Vec<Vec<String>> = Vec::with_capacity(self.rows as usize);
        let mut cursor_out: Option<RenderedCursor> = None;

        if let Ok(snap) = self.render_state.update(&self.terminal) {
            let snap_cols = snap.cols().unwrap_or(self.cols);

            if let Ok(cur) = snap.cursor() {
                if cur.visible {
                    if let Some(vp) = cur.viewport {
                        let style = if focused {
                            cur.visual_style
                        } else {
                            CursorVisualStyle::BlockHollow
                        };
                        let color = snap
                            .cursor_color()
                            .ok()
                            .flatten()
                            .map(rgb_to_hsla)
                            .unwrap_or(t.accent);
                        cursor_out = Some(RenderedCursor {
                            x: vp.x,
                            y: vp.y,
                            style,
                            color,
                        });
                    }
                }
            }

            if let Ok(mut row_it) = self.row_iter.update(&snap) {
                let mut cell_utf8 = String::with_capacity(8);
                while let Some(row) = row_it.next() {
                    let mut text = String::with_capacity(snap_cols as usize);
                    let mut runs: Vec<TextRun> = Vec::new();
                    let mut bg_spans: Vec<BgSpan> = Vec::new();
                    let mut plain_row: Vec<String> = Vec::with_capacity(snap_cols as usize);

                    // Active run coalescing state
                    let mut active_key: Option<(Hsla, bool, bool, bool, bool)> = None;
                    let mut active_len: usize = 0;

                    if let Ok(mut cell_it) = self.cell_iter.update(row) {
                        let mut col: u16 = 0;
                        while let Some(cell) = cell_it.next() {
                            let wide = cell
                                .raw_cell()
                                .ok()
                                .and_then(|c| c.wide().ok())
                                .unwrap_or(CellWide::Narrow);

                            if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                                plain_row.push(String::new());
                                col = col.saturating_add(1);
                                continue;
                            }

                            let style = cell.style().unwrap_or_default();
                            let raw_fg = cell.fg_color().ok().flatten().map(rgb_to_hsla);
                            let raw_bg = cell.bg_color().ok().flatten().map(rgb_to_hsla);

                            let (mut fg, bg) = if style.inverse {
                                (raw_bg.unwrap_or(default_bg), Some(raw_fg.unwrap_or(default_fg)))
                            } else {
                                (raw_fg.unwrap_or(default_fg), raw_bg)
                            };

                            if style.faint {
                                fg.a *= 0.55;
                            }
                            if style.invisible {
                                fg.a = 0.0;
                            }

                            // Coalesce background spans
                            if let Some(bg_col) = bg {
                                let cell_span = if wide == CellWide::Wide { 2 } else { 1 };
                                if let Some(last) = bg_spans.last_mut() {
                                    if last.start_col + last.col_count == col
                                        && last.color == bg_col
                                    {
                                        last.col_count += cell_span;
                                    } else {
                                        bg_spans.push(BgSpan {
                                            start_col: col,
                                            col_count: cell_span,
                                            color: bg_col,
                                        });
                                    }
                                } else {
                                    bg_spans.push(BgSpan {
                                        start_col: col,
                                        col_count: cell_span,
                                        color: bg_col,
                                    });
                                }
                            }

                            cell_utf8.clear();
                            let _ = cell.graphemes_utf8(&mut cell_utf8);
                            if cell_utf8.is_empty() {
                                cell_utf8.push(' ');
                            }

                            plain_row.push(cell_utf8.clone());

                            let has_underline = style.underline != Underline::None;
                            let run_key = (
                                fg,
                                style.bold,
                                style.italic,
                                has_underline,
                                style.strikethrough,
                            );

                            if active_key == Some(run_key) {
                                active_len += cell_utf8.len();
                            } else {
                                if let Some(prev) = active_key {
                                    if active_len > 0 {
                                        runs.push(make_text_run(active_len, prev));
                                    }
                                }
                                active_key = Some(run_key);
                                active_len = cell_utf8.len();
                            }

                            text.push_str(&cell_utf8);
                            col = col.saturating_add(1);
                        }
                    }

                    if let Some(prev) = active_key {
                        if active_len > 0 {
                            runs.push(make_text_run(active_len, prev));
                        }
                    }

                    rows_out.push(RenderedRow {
                        text: SharedString::from(text),
                        runs,
                        bg_spans,
                    });
                    plain_grid.push(plain_row);
                }
            }
            let _ = snap.clean();
        }

        self.last_cells = plain_grid;

        TerminalFrame {
            row_count: rows_out.len() as u16,
            rows: rows_out,
            cursor: cursor_out,
            selection: self.selection.map(|s| s.ordered()),
            cols: self.cols,
            font_size,
            focused,
            sel_bg,
        }
    }
}

impl Render for GhosttyTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let frame = self.build_frame(window, &t);
        let layout_rc = self.layout.clone();
        let entity = cx.entity().clone();
        let cur_cols = self.cols;
        let cur_rows = self.rows;

        div()
            .id("ghostty-terminal-surface")
            .key_context("GhosttyTerminal")
            .track_focus(&self.focus_handle)
            .size_full()
            .cursor(CursorStyle::IBeam)
            .overflow_hidden()
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_scroll(cx.listener(Self::handle_scroll_wheel))
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                        let font_size = frame.font_size;
                        let line_h = font_size * 1.45;
                        let sample_run = TextRun {
                            len: 10,
                            font: font(FONT_MONO),
                            color: gpui::white(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped_sample = window.text_system().shape_line(
                            "MMMMMMMMMM".into(),
                            font_size,
                            &[sample_run],
                            None,
                        );
                        let cell_w = px((f32::from(shaped_sample.width) / 10.0).max(5.0));

                        let pad_x = px(10.0);
                        let pad_y = px(8.0);
                        let origin = point(bounds.origin.x + pad_x, bounds.origin.y + pad_y);
                        let avail_w = (f32::from(bounds.size.width) - f32::from(pad_x) * 2.0).max(40.0);
                        let avail_h = (f32::from(bounds.size.height) - f32::from(pad_y) * 2.0).max(24.0);
                        let target_cols = (avail_w / f32::from(cell_w)).floor().clamp(16.0, 400.0) as u16;
                        let target_rows = (avail_h / f32::from(line_h)).floor().clamp(4.0, 200.0) as u16;

                        *layout_rc.borrow_mut() = TerminalLayout {
                            origin,
                            cell_w,
                            line_h,
                            cols: cur_cols,
                            rows: cur_rows,
                        };

                        if target_cols != cur_cols || target_rows != cur_rows {
                            let cw_px = f32::from(cell_w).round().max(1.0) as u32;
                            let ch_px = f32::from(line_h).round().max(1.0) as u32;
                            let ent = entity.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = ent.update(cx, |term, cx| {
                                    term.apply_resize(target_cols, target_rows, cw_px, ch_px, cx);
                                });
                            });
                        }

                        (origin, cell_w, line_h, frame)
                    },
                    move |_bounds, (origin, cell_w, line_h, frame), window, cx| {
                        let cw = f32::from(cell_w);
                        let lh = f32::from(line_h);

                        // 1. Paint per-cell background spans
                        for (row_idx, row) in frame.rows.iter().enumerate() {
                            let y = origin.y + px(row_idx as f32 * lh);
                            for span in &row.bg_spans {
                                let x = origin.x + px(span.start_col as f32 * cw);
                                let w = px(span.col_count as f32 * cw);
                                window.paint_quad(fill(
                                    Bounds::new(point(x, y), size(w, line_h)),
                                    span.color,
                                ));
                            }
                        }

                        // 2. Paint selection highlight
                        if let Some((start, end)) = frame.selection {
                            let max_r = frame.row_count.saturating_sub(1);
                            let r0 = start.row.min(max_r);
                            let r1 = end.row.min(max_r);
                            for r in r0..=r1 {
                                let c0 = if r == r0 { start.col } else { 0 };
                                let c1 = if r == r1 {
                                    end.col
                                } else {
                                    frame.cols.saturating_sub(1)
                                };
                                if c0 <= c1 {
                                    let x = origin.x + px(c0 as f32 * cw);
                                    let y = origin.y + px(r as f32 * lh);
                                    let w = px((c1 - c0 + 1) as f32 * cw);
                                    window.paint_quad(fill(
                                        Bounds::new(point(x, y), size(w, line_h)),
                                        frame.sel_bg,
                                    ));
                                }
                            }
                        }

                        // 3. Paint shaped monospace text rows
                        for (row_idx, row) in frame.rows.iter().enumerate() {
                            if row.text.is_empty() || row.runs.is_empty() {
                                continue;
                            }
                            let y = origin.y + px(row_idx as f32 * lh);
                            let shaped = window.text_system().shape_line(
                                row.text.clone(),
                                frame.font_size,
                                &row.runs,
                                None,
                            );
                            let _ = shaped.paint(point(origin.x, y), line_h, gpui::TextAlign::Left, None, window, cx);
                        }

                        // 4. Paint Ghostty cursor
                        if let Some(cur) = frame.cursor {
                            let cx_pos = origin.x + px(cur.x as f32 * cw);
                            let cy_pos = origin.y + px(cur.y as f32 * lh);
                            match cur.style {
                                CursorVisualStyle::Bar => {
                                    window.paint_quad(fill(
                                        Bounds::new(point(cx_pos, cy_pos + px(1.0)), size(px(2.0), line_h - px(2.0))),
                                        cur.color,
                                    ));
                                }
                                CursorVisualStyle::Underline => {
                                    window.paint_quad(fill(
                                        Bounds::new(point(cx_pos, cy_pos + line_h - px(2.5)), size(cell_w, px(2.0))),
                                        cur.color,
                                    ));
                                }
                                CursorVisualStyle::BlockHollow => {
                                    let mut quad = fill(
                                        Bounds::new(point(cx_pos, cy_pos), size(cell_w, line_h)),
                                        gpui::transparent_black(),
                                    );
                                    quad.border_widths = gpui::Edges::all(px(1.0));
                                    quad.border_color = alpha(cur.color, 0.75);
                                    window.paint_quad(quad);
                                }
                                _ => {
                                    // Block cursor (semi-translucent so glyph beneath remains crisp)
                                    let c = if frame.focused {
                                        alpha(cur.color, 0.42)
                                    } else {
                                        alpha(cur.color, 0.22)
                                    };
                                    window.paint_quad(fill(
                                        Bounds::new(point(cx_pos, cy_pos), size(cell_w, line_h)),
                                        c,
                                    ));
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
    }
}

fn make_text_run(len: usize, key: (Hsla, bool, bool, bool, bool)) -> TextRun {
    let (color, bold, italic, underline, strikethrough) = key;
    let mut f = font(FONT_MONO);
    f.weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
    f.style = if italic { FontStyle::Italic } else { FontStyle::Normal };
    TextRun {
        len,
        font: f,
        color,
        background_color: None,
        underline: underline.then_some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: strikethrough.then_some(StrikethroughStyle {
            thickness: px(1.0),
            color: Some(color),
        }),
    }
}

#[inline]
fn rgb_to_hsla(c: RgbColor) -> Hsla {
    rgba(((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | 0xff).into()
}

fn map_gpui_key(key: &str) -> GhosttyKey {
    match key {
        "a" => GhosttyKey::A,
        "b" => GhosttyKey::B,
        "c" => GhosttyKey::C,
        "d" => GhosttyKey::D,
        "e" => GhosttyKey::E,
        "f" => GhosttyKey::F,
        "g" => GhosttyKey::G,
        "h" => GhosttyKey::H,
        "i" => GhosttyKey::I,
        "j" => GhosttyKey::J,
        "k" => GhosttyKey::K,
        "l" => GhosttyKey::L,
        "m" => GhosttyKey::M,
        "n" => GhosttyKey::N,
        "o" => GhosttyKey::O,
        "p" => GhosttyKey::P,
        "q" => GhosttyKey::Q,
        "r" => GhosttyKey::R,
        "s" => GhosttyKey::S,
        "t" => GhosttyKey::T,
        "u" => GhosttyKey::U,
        "v" => GhosttyKey::V,
        "w" => GhosttyKey::W,
        "x" => GhosttyKey::X,
        "y" => GhosttyKey::Y,
        "z" => GhosttyKey::Z,
        "0" | ")" => GhosttyKey::Digit0,
        "1" | "!" => GhosttyKey::Digit1,
        "2" | "@" => GhosttyKey::Digit2,
        "3" | "#" => GhosttyKey::Digit3,
        "4" | "$" => GhosttyKey::Digit4,
        "5" | "%" => GhosttyKey::Digit5,
        "6" | "^" => GhosttyKey::Digit6,
        "7" | "&" => GhosttyKey::Digit7,
        "8" | "*" => GhosttyKey::Digit8,
        "9" | "(" => GhosttyKey::Digit9,
        "-" | "_" => GhosttyKey::Minus,
        "=" | "+" => GhosttyKey::Equal,
        "[" | "{" => GhosttyKey::BracketLeft,
        "]" | "}" => GhosttyKey::BracketRight,
        "\\" | "|" => GhosttyKey::Backslash,
        ";" | ":" => GhosttyKey::Semicolon,
        "'" | "\"" => GhosttyKey::Quote,
        "`" | "~" => GhosttyKey::Backquote,
        "," | "<" => GhosttyKey::Comma,
        "." | ">" => GhosttyKey::Period,
        "/" | "?" => GhosttyKey::Slash,
        "space" | " " => GhosttyKey::Space,
        "enter" | "return" => GhosttyKey::Enter,
        "tab" => GhosttyKey::Tab,
        "backspace" => GhosttyKey::Backspace,
        "delete" => GhosttyKey::Delete,
        "escape" => GhosttyKey::Escape,
        "up" => GhosttyKey::ArrowUp,
        "down" => GhosttyKey::ArrowDown,
        "left" => GhosttyKey::ArrowLeft,
        "right" => GhosttyKey::ArrowRight,
        "home" => GhosttyKey::Home,
        "end" => GhosttyKey::End,
        "pageup" => GhosttyKey::PageUp,
        "pagedown" => GhosttyKey::PageDown,
        "insert" => GhosttyKey::Insert,
        "f1" => GhosttyKey::F1,
        "f2" => GhosttyKey::F2,
        "f3" => GhosttyKey::F3,
        "f4" => GhosttyKey::F4,
        "f5" => GhosttyKey::F5,
        "f6" => GhosttyKey::F6,
        "f7" => GhosttyKey::F7,
        "f8" => GhosttyKey::F8,
        "f9" => GhosttyKey::F9,
        "f10" => GhosttyKey::F10,
        "f11" => GhosttyKey::F11,
        "f12" => GhosttyKey::F12,
        _ => GhosttyKey::Unidentified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghostty_vt_basic_parse_and_resize() {
        let mut term = Terminal::new(TermOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 1000,
        })
        .unwrap();
        term.vt_write(b"hello \x1b[32mqubit\x1b[0m\r\n");
        assert_eq!(term.cols().unwrap(), 80);
        assert_eq!(term.rows().unwrap(), 24);
        assert_eq!(term.cursor_y().unwrap(), 1);
        term.resize(120, 40, 8, 16).unwrap();
        assert_eq!(term.cols().unwrap(), 120);
        assert_eq!(term.rows().unwrap(), 40);
    }

    #[test]
    fn ghostty_key_encoder_tab_and_ctrl_c() {
        let mut enc = KeyEncoder::new().unwrap();
        let mut ev = KeyEvent::new().unwrap();
        ev.set_action(KeyAction::Press);
        ev.set_key(GhosttyKey::Tab);
        let mut out = Vec::new();
        enc.encode_to_vec(&ev, &mut out).unwrap();
        assert_eq!(out, b"\t");

        let mut ev2 = KeyEvent::new().unwrap();
        ev2.set_action(KeyAction::Press);
        ev2.set_key(GhosttyKey::C);
        ev2.set_mods(KeyMods::CTRL);
        ev2.set_unshifted_codepoint('c');
        let mut out2 = Vec::new();
        enc.encode_to_vec(&ev2, &mut out2).unwrap();
        assert_eq!(out2, vec![0x03]);
    }
}
