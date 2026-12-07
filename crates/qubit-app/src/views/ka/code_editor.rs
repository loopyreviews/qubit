//! A small multi-line code editor for YAML: monospace, painted on a canvas like the Ghostty
//! terminal, with YAML colours, line numbers, a selection, undo, auto-indent and the usual macOS
//! keys. `TextBuffer` holds the editing logic (tested); `CodeEditor` is the GPUI entity.

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, SharedString, TextRun, Window, canvas, div, fill, font, point, prelude::*,
    px, size,
};
use qubit_ui::syntax::yaml_line_highlights_at;
use qubit_ui::{FONT_MONO, QubitTheme, alpha};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    /// Column in characters.
    pub col: usize,
}

fn byte_at(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map(|(b, _)| b).unwrap_or(s.len())
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

const TAB: usize = 4;

/// Screen column of character `col` (tabs advance to the next multiple of four).
fn vcol(s: &str, col: usize) -> usize {
    if !s.contains('\t') {
        return col;
    }
    let mut v = 0;
    for (i, c) in s.chars().enumerate() {
        if i >= col {
            return v;
        }
        v = if c == '\t' { (v / TAB + 1) * TAB } else { v + 1 };
    }
    v + (col - char_len(s))
}

/// Character nearest screen column `v`.
fn col_at(s: &str, v: f32) -> usize {
    if !s.contains('\t') {
        return v.round().max(0.0) as usize;
    }
    let mut at = 0usize;
    for (i, c) in s.chars().enumerate() {
        let next = if c == '\t' { (at / TAB + 1) * TAB } else { at + 1 };
        if v < (at + next) as f32 / 2.0 {
            return i;
        }
        at = next;
    }
    char_len(s) + (v - at as f32).round().max(0.0) as usize
}

/// The line as drawn: tabs expanded to spaces.
fn shown(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\t') {
        return s.into();
    }
    let mut out = String::with_capacity(s.len() + 8);
    let mut v = 0;
    for c in s.chars() {
        if c == '\t' {
            let n = TAB - v % TAB;
            out.extend(std::iter::repeat_n(' ', n));
            v += n;
        } else {
            out.push(c);
            v += 1;
        }
    }
    out.into()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// Lines, a cursor, an optional selection anchor, and undo history.
#[derive(Clone, Debug)]
pub struct TextBuffer {
    pub lines: Vec<String>,
    pub cursor: Pos,
    pub anchor: Option<Pos>,
    preferred_col: Option<usize>,
    undo: Vec<(Vec<String>, Pos)>,
    redo: Vec<(Vec<String>, Pos)>,
    /// Coalesce consecutive typed characters into one undo step.
    typing: bool,
    /// Keep tab characters (shown four columns wide) instead of turning them into spaces.
    pub keep_tabs: bool,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextBuffer {
    /// A buffer that keeps tab characters as they are (files edited over SFTP).
    pub fn with_tabs(text: &str) -> Self {
        let mut b = Self::new("");
        b.lines = text.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
        b.keep_tabs = true;
        b
    }

    pub fn new(text: &str) -> Self {
        let text = text.replace("\r\n", "\n").replace('\t', "  ");
        let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self { lines, cursor: Pos::default(), anchor: None, preferred_col: None, undo: vec![], redo: vec![], typing: false, keep_tabs: false }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        Pos { line, col: p.col.min(char_len(&self.lines[line])) }
    }

    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cursor {
            return None;
        }
        Some(if a < self.cursor { (a, self.cursor) } else { (self.cursor, a) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection()?;
        Some(self.slice(s, e))
    }

    fn slice(&self, s: Pos, e: Pos) -> String {
        if s.line == e.line {
            let l = &self.lines[s.line];
            return l[byte_at(l, s.col)..byte_at(l, e.col)].to_string();
        }
        let mut out = String::new();
        let first = &self.lines[s.line];
        out.push_str(&first[byte_at(first, s.col)..]);
        for l in &self.lines[s.line + 1..e.line] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        let last = &self.lines[e.line];
        out.push_str(&last[..byte_at(last, e.col)]);
        out
    }

    fn checkpoint(&mut self, typing: bool) {
        if typing && self.typing {
            return;
        }
        self.undo.push((self.lines.clone(), self.cursor));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = typing;
    }

    pub fn undo(&mut self) -> bool {
        let Some((lines, cur)) = self.undo.pop() else { return false };
        self.redo.push((std::mem::replace(&mut self.lines, lines), self.cursor));
        self.cursor = self.clamp(cur);
        self.anchor = None;
        self.typing = false;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((lines, cur)) = self.redo.pop() else { return false };
        self.undo.push((std::mem::replace(&mut self.lines, lines), self.cursor));
        self.cursor = self.clamp(cur);
        self.anchor = None;
        self.typing = false;
        true
    }

    /// Remove the selection's text, leaving the cursor where it began.
    fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let tail = {
            let last = &self.lines[e.line];
            last[byte_at(last, e.col)..].to_string()
        };
        let first = &mut self.lines[s.line];
        first.truncate(byte_at(first, s.col));
        first.push_str(&tail);
        self.lines.drain(s.line + 1..=e.line);
        self.cursor = s;
        self.anchor = None;
        true
    }

    /// Insert text at the cursor, replacing the selection.
    pub fn insert(&mut self, text: &str) {
        let typing = text.chars().count() == 1 && text != "\n" && self.selection().is_none();
        self.checkpoint(typing);
        self.delete_selection();
        let text = text.replace("\r\n", "\n");
        let text = if self.keep_tabs { text } else { text.replace('\t', "  ") };
        let line = &self.lines[self.cursor.line];
        let b = byte_at(line, self.cursor.col);
        let (head, tail) = (line[..b].to_string(), line[b..].to_string());
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            self.lines[self.cursor.line] = format!("{head}{first}{tail}");
            self.cursor.col += char_len(first);
        } else {
            self.lines[self.cursor.line] = format!("{head}{first}");
            let n = rest.len();
            for (i, part) in rest.iter().enumerate() {
                let s = if i == n - 1 { format!("{part}{tail}") } else { part.to_string() };
                self.lines.insert(self.cursor.line + 1 + i, s);
            }
            self.cursor = Pos { line: self.cursor.line + n, col: char_len(rest[n - 1]) };
        }
        self.preferred_col = None;
    }

    /// Enter: keep the line's indent, one level deeper after a `key:` or `- key:` opener.
    pub fn newline(&mut self) {
        let line = &self.lines[self.cursor.line];
        let before = &line[..byte_at(line, self.cursor.col)];
        let mut indent: String = before.chars().take_while(|c| *c == ' ').collect();
        let trimmed = before.trim_end();
        let list_item_map = trimmed.trim_start().starts_with("- ") && trimmed.trim_start().contains(": ");
        if trimmed.ends_with(':') || list_item_map {
            indent.push_str("  ");
        }
        self.insert(&format!("\n{indent}"));
        self.typing = false;
    }

    pub fn backspace(&mut self) {
        if self.selection().is_some() {
            self.checkpoint(false);
            self.delete_selection();
            return;
        }
        self.anchor = None;
        let Pos { line, col } = self.cursor;
        if col == 0 && line == 0 {
            return;
        }
        self.checkpoint(true);
        if col == 0 {
            let cur = self.lines.remove(line);
            let prev = &mut self.lines[line - 1];
            let pc = char_len(prev);
            prev.push_str(&cur);
            self.cursor = Pos { line: line - 1, col: pc };
        } else {
            let l = &mut self.lines[line];
            // Inside leading spaces, remove back to the previous two-space stop.
            let lead = l.chars().take_while(|c| *c == ' ').count();
            let n = if col <= lead && col >= 2 { 2 - (col % 2) } else { 1 };
            let s = byte_at(l, col - n);
            let e = byte_at(l, col);
            l.replace_range(s..e, "");
            self.cursor.col -= n;
        }
        self.preferred_col = None;
    }

    pub fn delete_forward(&mut self) {
        if self.selection().is_some() {
            self.checkpoint(false);
            self.delete_selection();
            return;
        }
        self.anchor = None;
        let Pos { line, col } = self.cursor;
        let len = char_len(&self.lines[line]);
        if col >= len {
            if line + 1 < self.lines.len() {
                self.checkpoint(false);
                let next = self.lines.remove(line + 1);
                self.lines[line].push_str(&next);
            }
            return;
        }
        self.checkpoint(true);
        let l = &mut self.lines[line];
        let (s, e) = (byte_at(l, col), byte_at(l, col + 1));
        l.replace_range(s..e, "");
    }

    /// Indent (or with `out`, outdent) every line the selection touches by two spaces.
    pub fn indent_lines(&mut self, out: bool) {
        self.checkpoint(false);
        let (s, e) = self.selection().unwrap_or((self.cursor, self.cursor));
        for i in s.line..=e.line {
            let l = &mut self.lines[i];
            if out {
                let n = l.chars().take_while(|c| *c == ' ').count().min(2);
                l.replace_range(..n, "");
                if i == self.cursor.line {
                    self.cursor.col = self.cursor.col.saturating_sub(n);
                }
                if let Some(a) = self.anchor.as_mut().filter(|a| a.line == i) {
                    a.col = a.col.saturating_sub(n);
                }
            } else {
                l.insert_str(0, "  ");
                if i == self.cursor.line {
                    self.cursor.col += 2;
                }
                if let Some(a) = self.anchor.as_mut().filter(|a| a.line == i) {
                    a.col += 2;
                }
            }
        }
    }

    fn begin_move(&mut self, extend: bool) {
        self.typing = false;
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
    }

    pub fn move_to(&mut self, p: Pos, extend: bool) {
        self.begin_move(extend);
        self.cursor = self.clamp(p);
        self.preferred_col = None;
    }

    pub fn move_h(&mut self, dir: isize, word: bool, extend: bool) {
        if let Some((s, e)) = self.selection().filter(|_| !extend) {
            self.anchor = None;
            self.cursor = if dir < 0 { s } else { e };
            return;
        }
        self.begin_move(extend);
        let Pos { line, col } = self.cursor;
        let chars: Vec<char> = self.lines[line].chars().collect();
        if dir < 0 {
            if col == 0 {
                if line > 0 {
                    self.cursor = Pos { line: line - 1, col: char_len(&self.lines[line - 1]) };
                }
            } else if word {
                let mut c = col;
                while c > 0 && !is_word(chars[c - 1]) {
                    c -= 1;
                }
                while c > 0 && is_word(chars[c - 1]) {
                    c -= 1;
                }
                self.cursor.col = c;
            } else {
                self.cursor.col -= 1;
            }
        } else if col >= chars.len() {
            if line + 1 < self.lines.len() {
                self.cursor = Pos { line: line + 1, col: 0 };
            }
        } else if word {
            let mut c = col;
            while c < chars.len() && !is_word(chars[c]) {
                c += 1;
            }
            while c < chars.len() && is_word(chars[c]) {
                c += 1;
            }
            self.cursor.col = c;
        } else {
            self.cursor.col += 1;
        }
        self.preferred_col = None;
    }

    pub fn move_v(&mut self, lines: isize, extend: bool) {
        self.begin_move(extend);
        let want = self.preferred_col.unwrap_or(self.cursor.col);
        let target = (self.cursor.line as isize + lines).clamp(0, self.lines.len() as isize - 1) as usize;
        if target == self.cursor.line {
            self.cursor.col = if lines < 0 { 0 } else { char_len(&self.lines[target]) };
        } else {
            self.cursor = Pos { line: target, col: want.min(char_len(&self.lines[target])) };
        }
        self.preferred_col = Some(want);
    }

    /// Home goes to the first non-space character, then to column 0.
    pub fn home(&mut self, extend: bool) {
        self.begin_move(extend);
        let lead = self.lines[self.cursor.line].chars().take_while(|c| *c == ' ').count();
        self.cursor.col = if self.cursor.col == lead { 0 } else { lead };
        self.preferred_col = None;
    }

    pub fn end(&mut self, extend: bool) {
        self.begin_move(extend);
        self.cursor.col = char_len(&self.lines[self.cursor.line]);
        self.preferred_col = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::default());
        let last = self.lines.len() - 1;
        self.cursor = Pos { line: last, col: char_len(&self.lines[last]) };
    }

    pub fn select_word_at(&mut self, p: Pos) {
        let p = self.clamp(p);
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        let (mut s, mut e) = (p.col, p.col);
        while s > 0 && is_word(chars[s - 1]) {
            s -= 1;
        }
        while e < chars.len() && is_word(chars[e]) {
            e += 1;
        }
        self.anchor = Some(Pos { line: p.line, col: s });
        self.cursor = Pos { line: p.line, col: e };
    }
}

pub enum CodeEditorEvent {
    Changed,
    /// ⌘S / ⌘⏎.
    Save,
    Escape,
}

#[derive(Clone, Copy, Default)]
struct Layout {
    origin: Point<Pixels>,
    text_x: f32,
    cell_w: f32,
    line_h: f32,
    view_w: f32,
    view_h: f32,
}

pub struct CodeEditor {
    focus: FocusHandle,
    pub buf: TextBuffer,
    scroll_y: f32,
    scroll_x: f32,
    layout: Rc<RefCell<Layout>>,
    dragging: bool,
    /// Bumped on every edit (callers compare to know whether the text changed).
    pub version: u64,
    /// A line to tint red (the API's validation error points at it).
    pub error_line: Option<usize>,
    reveal_pending: bool,
    /// YAML colours, or plain text with only comment lines dimmed.
    pub yaml: bool,
}

impl EventEmitter<CodeEditorEvent> for CodeEditor {}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CodeEditor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            buf: TextBuffer::default(),
            scroll_y: 0.0,
            scroll_x: 0.0,
            layout: Rc::new(RefCell::new(Layout { cell_w: 7.0, line_h: 18.0, ..Default::default() })),
            dragging: false,
            version: 0,
            error_line: None,
            reveal_pending: false,
            yaml: true,
        }
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buf = if self.yaml { TextBuffer::new(text) } else { TextBuffer::with_tabs(text) };
        self.scroll_y = 0.0;
        self.scroll_x = 0.0;
        self.error_line = None;
        self.version = self.version.wrapping_add(1);
        cx.notify();
    }

    pub fn text(&self) -> String {
        self.buf.text()
    }

    /// Tint a line red and move the cursor there (0-based).
    pub fn show_error_line(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        self.error_line = line.map(|l| l.min(self.buf.lines.len().saturating_sub(1)));
        if let Some(l) = self.error_line {
            self.buf.move_to(Pos { line: l, col: 0 }, false);
            self.reveal_pending = true;
        }
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.version = self.version.wrapping_add(1);
        self.error_line = None;
        self.reveal_pending = true;
        cx.emit(CodeEditorEvent::Changed);
        cx.notify();
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.reveal_pending = true;
        cx.notify();
    }

    /// Scroll so the cursor is visible.
    fn reveal_cursor(&mut self) {
        let l = *self.layout.borrow();
        if l.line_h <= 0.0 || l.view_h <= 0.0 {
            return;
        }
        let y = self.buf.cursor.line as f32 * l.line_h;
        if y < self.scroll_y {
            self.scroll_y = y;
        } else if y + l.line_h > self.scroll_y + l.view_h {
            self.scroll_y = y + l.line_h - l.view_h;
        }
        let text_w = (l.view_w - l.text_x).max(40.0);
        let x = vcol(&self.buf.lines[self.buf.cursor.line], self.buf.cursor.col) as f32 * l.cell_w;
        if x < self.scroll_x {
            self.scroll_x = (x - l.cell_w * 4.0).max(0.0);
        } else if x + l.cell_w * 2.0 > self.scroll_x + text_w {
            self.scroll_x = x + l.cell_w * 6.0 - text_w;
        }
    }

    fn clamp_scroll(&mut self) {
        let l = *self.layout.borrow();
        let content_h = self.buf.lines.len() as f32 * l.line_h + 24.0;
        self.scroll_y = self.scroll_y.clamp(0.0, (content_h - l.view_h).max(0.0));
        let longest = self.buf.lines.iter().map(|s| vcol(s, char_len(s))).max().unwrap_or(0) as f32;
        let content_w = longest * l.cell_w + l.cell_w * 4.0;
        self.scroll_x = self.scroll_x.clamp(0.0, (content_w - (l.view_w - l.text_x)).max(0.0));
    }

    fn pos_at(&self, p: Point<Pixels>) -> Pos {
        let l = *self.layout.borrow();
        let y = f32::from(p.y) - f32::from(l.origin.y) + self.scroll_y;
        let x = f32::from(p.x) - f32::from(l.origin.x) - l.text_x + self.scroll_x;
        let line = (y / l.line_h.max(1.0)).floor().max(0.0) as usize;
        let col = self.buf.lines.get(line).map_or(0, |s| col_at(s, x / l.cell_w.max(1.0)));
        self.buf.clamp(Pos { line, col })
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let p = self.pos_at(ev.position);
        if ev.click_count == 2 {
            self.buf.select_word_at(p);
        } else if ev.click_count >= 3 {
            self.buf.anchor = Some(Pos { line: p.line, col: 0 });
            self.buf.cursor = if p.line + 1 < self.buf.lines.len() {
                Pos { line: p.line + 1, col: 0 }
            } else {
                Pos { line: p.line, col: char_len(&self.buf.lines[p.line]) }
            };
        } else {
            self.buf.move_to(p, ev.modifiers.shift);
            self.dragging = true;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if !ev.dragging() {
            self.dragging = false;
            return;
        }
        let p = self.pos_at(ev.position);
        if p != self.buf.cursor {
            self.buf.move_to(p, true);
            self.moved(cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lh = px(self.layout.borrow().line_h);
        let d = ev.delta.pixel_delta(lh);
        self.scroll_y -= f32::from(d.y);
        self.scroll_x -= f32::from(d.x);
        self.clamp_scroll();
        cx.stop_propagation();
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let key = ks.key.as_str();
        let page = ((self.layout.borrow().view_h / self.layout.borrow().line_h.max(1.0)) as isize - 2).max(4);
        let mut edited = false;
        let mut handled = true;
        // ⌘ on macOS, Ctrl elsewhere. On Windows, Ctrl with arrows and Backspace moves or deletes a
        // word (⌥ on macOS), and Ctrl+Home/End reach the ends of the document.
        let mac = cfg!(target_os = "macos");
        let word = m.alt || (!mac && m.control);
        let command = m.secondary(cx) && (mac || !matches!(key, "left" | "right" | "backspace" | "home" | "end"));
        if command {
            match key {
                "a" => self.buf.select_all(),
                "c" => {
                    if let Some(s) = self.buf.selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(s));
                    }
                }
                "x" => {
                    if let Some(s) = self.buf.selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(s));
                        self.buf.backspace();
                        edited = true;
                    }
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        self.buf.insert(&text);
                        self.buf.typing = false;
                        edited = true;
                    }
                }
                "z" if m.shift => edited = self.buf.redo(),
                "z" => edited = self.buf.undo(),
                "s" | "enter" => {
                    cx.emit(CodeEditorEvent::Save);
                }
                "left" => self.buf.home(m.shift),
                "right" => self.buf.end(m.shift),
                "up" => self.buf.move_to(Pos::default(), m.shift),
                "down" => {
                    let last = self.buf.lines.len() - 1;
                    let col = char_len(&self.buf.lines[last]);
                    self.buf.move_to(Pos { line: last, col }, m.shift);
                }
                "backspace" => {
                    if self.buf.selection().is_none() {
                        self.buf.move_to(Pos { line: self.buf.cursor.line, col: 0 }, true);
                    }
                    self.buf.backspace();
                    edited = true;
                }
                "/" => {
                    self.toggle_comment();
                    edited = true;
                }
                "]" => {
                    self.buf.indent_lines(false);
                    edited = true;
                }
                "[" => {
                    self.buf.indent_lines(true);
                    edited = true;
                }
                _ => handled = false,
            }
        } else {
            match key {
                "left" => self.buf.move_h(-1, word, m.shift),
                "right" => self.buf.move_h(1, word, m.shift),
                "up" => self.buf.move_v(-1, m.shift),
                "down" => self.buf.move_v(1, m.shift),
                "pageup" => self.buf.move_v(-page, m.shift),
                "pagedown" => self.buf.move_v(page, m.shift),
                "home" if !mac && m.control => self.buf.move_to(Pos::default(), m.shift),
                "end" if !mac && m.control => {
                    let last = self.buf.lines.len() - 1;
                    let col = char_len(&self.buf.lines[last]);
                    self.buf.move_to(Pos { line: last, col }, m.shift);
                }
                "home" => self.buf.home(m.shift),
                "end" => self.buf.end(m.shift),
                "backspace" if word => {
                    if self.buf.selection().is_none() {
                        self.buf.move_h(-1, true, true);
                    }
                    self.buf.backspace();
                    edited = true;
                }
                "backspace" => {
                    self.buf.backspace();
                    edited = true;
                }
                "delete" => {
                    self.buf.delete_forward();
                    edited = true;
                }
                "enter" => {
                    self.buf.newline();
                    edited = true;
                }
                "tab" => {
                    if m.shift || self.buf.selection().is_some_and(|(s, e)| s.line != e.line) {
                        self.buf.indent_lines(m.shift);
                    } else {
                        self.buf.insert("  ");
                        self.buf.typing = false;
                    }
                    edited = true;
                }
                "escape" => {
                    if self.buf.anchor.take().is_none() {
                        cx.emit(CodeEditorEvent::Escape);
                    }
                }
                _ => {
                    handled = false;
                    let typed = qubit_ui::key_text(ks).filter(|k| !k.chars().any(|c| c.is_control()));
                    // Ctrl+Alt is AltGr on Windows: it types (`@`, `{` on European layouts).
                    let altgr = !mac && m.control && m.alt;
                    if let Some(kc) = typed.filter(|_| (!m.control || altgr) && !m.function) {
                        self.buf.insert(kc);
                        edited = true;
                        handled = true;
                    }
                }
            }
        }
        if handled {
            cx.stop_propagation();
            if edited {
                self.changed(cx);
            } else {
                self.moved(cx);
            }
        }
    }

    /// ⌘/ toggles `# ` on the selected lines.
    fn toggle_comment(&mut self) {
        let (s, e) = self.buf.selection().unwrap_or((self.buf.cursor, self.buf.cursor));
        self.buf.checkpoint(false);
        let all = (s.line..=e.line).all(|i| self.buf.lines[i].trim_start().starts_with('#') || self.buf.lines[i].trim().is_empty());
        for l in &mut self.buf.lines[s.line..=e.line] {
            let lead = l.len() - l.trim_start().len();
            if all {
                if l[lead..].starts_with("# ") {
                    l.replace_range(lead..lead + 2, "");
                } else if l[lead..].starts_with('#') {
                    l.replace_range(lead..lead + 1, "");
                }
            } else if !l.trim().is_empty() {
                l.insert_str(lead, "# ");
            }
        }
        self.buf.cursor = self.buf.clamp(self.buf.cursor);
        self.buf.anchor = self.buf.anchor.map(|a| self.buf.clamp(a));
    }
}

fn runs_for(line: &str, yaml: bool, t: &QubitTheme) -> Vec<TextRun> {
    let mut hl = Vec::new();
    if yaml {
        yaml_line_highlights_at(line, 0, t, &mut hl);
    } else {
        let trimmed = line.trim_start();
        if ["#", "//", ";", "--"].iter().any(|c| trimmed.starts_with(c)) {
            let at = line.len() - trimmed.len();
            hl.push((at..line.len(), gpui::HighlightStyle { color: Some(t.obsidian_muted), ..Default::default() }));
        }
    }
    let base = TextRun {
        len: 0,
        font: font(FONT_MONO),
        color: t.obsidian_ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0usize;
    for (r, style) in hl {
        if r.start < at || r.end > line.len() || r.start >= r.end {
            continue;
        }
        if r.start > at {
            runs.push(TextRun { len: r.start - at, ..base.clone() });
        }
        runs.push(TextRun { len: r.end - r.start, color: style.color.unwrap_or(t.obsidian_ink), ..base.clone() });
        at = r.end;
    }
    if at < line.len() {
        runs.push(TextRun { len: line.len() - at, ..base.clone() });
    }
    runs
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reveal_pending {
            self.reveal_pending = false;
            self.reveal_cursor();
        }
        self.clamp_scroll();
        let focused = self.focus.is_focused(window);
        let font_size = window.rem_size() * (11.5 / 16.0);
        let layout_rc = self.layout.clone();
        let lines = self.buf.lines.clone();
        let line_count = lines.len();
        let cursor = self.buf.cursor;
        let selection = self.buf.selection();
        let (scroll_x, scroll_y) = (self.scroll_x, self.scroll_y);
        let error_line = self.error_line;
        let yaml = self.yaml;
        let entity = cx.entity().clone();

        div()
            .id("ka-code-editor")
            .key_context("CodeEditor")
            .track_focus(&self.focus)
            .size_full()
            .cursor(CursorStyle::IBeam)
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                        let sample = window.text_system().shape_line(
                            "MMMMMMMMMM".into(),
                            font_size,
                            &[TextRun {
                                len: 10,
                                font: font(FONT_MONO),
                                color: gpui::white(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let cell_w = (f32::from(sample.width) / 10.0).max(4.0);
                        let line_h = (f32::from(font_size) * 1.57).round();
                        let digits = line_count.to_string().len().max(3) as f32;
                        let text_x = digits * cell_w + 22.0;
                        let origin = point(bounds.origin.x, bounds.origin.y + px(10.0));
                        let new = Layout {
                            origin,
                            text_x,
                            cell_w,
                            line_h,
                            view_w: f32::from(bounds.size.width),
                            view_h: f32::from(bounds.size.height) - 10.0,
                        };
                        let old = *layout_rc.borrow();
                        *layout_rc.borrow_mut() = new;
                        if (old.view_h - new.view_h).abs() > 0.5 || (old.cell_w - new.cell_w).abs() > 0.01 {
                            let e = entity.clone();
                            window.defer(cx, move |_, cx| {
                                e.update(cx, |ed, cx| {
                                    ed.clamp_scroll();
                                    cx.notify();
                                });
                            });
                        }
                        new
                    },
                    move |bounds, l, window, cx| {
                        let t = QubitTheme::of(cx);
                        let first = (scroll_y / l.line_h).floor().max(0.0) as usize;
                        let visible = (l.view_h / l.line_h).ceil() as usize + 2;
                        let last = (first + visible).min(lines.len());
                        let text_left = f32::from(bounds.origin.x) + l.text_x;
                        let text_bounds = Bounds::new(
                            point(px(text_left - 2.0), bounds.origin.y),
                            size(px((l.view_w - l.text_x + 2.0).max(0.0)), bounds.size.height),
                        );
                        let y_of = |i: usize| f32::from(l.origin.y) + i as f32 * l.line_h - scroll_y;
                        let x_of = |c: usize| text_left + c as f32 * l.cell_w - scroll_x;
                        // Current line and error line.
                        if focused && selection.is_none() && cursor.line >= first && cursor.line < last {
                            window.paint_quad(fill(
                                Bounds::new(point(bounds.origin.x, px(y_of(cursor.line))), size(bounds.size.width, px(l.line_h))),
                                alpha(t.obsidian_ink, 0.045),
                            ));
                        }
                        if let Some(el) = error_line.filter(|e| *e >= first && *e < last) {
                            window.paint_quad(fill(
                                Bounds::new(point(bounds.origin.x, px(y_of(el))), size(bounds.size.width, px(l.line_h))),
                                alpha(t.err, 0.16),
                            ));
                        }
                        // Gutter.
                        for i in first..last {
                            let num = SharedString::from(format!("{}", i + 1));
                            let color = if i == cursor.line { alpha(t.obsidian_ink, 0.7) } else { alpha(t.obsidian_muted, 0.55) };
                            let shaped = window.text_system().shape_line(
                                num.clone(),
                                font_size,
                                &[TextRun { len: num.len(), font: font(FONT_MONO), color, background_color: None, underline: None, strikethrough: None }],
                                None,
                            );
                            let x = f32::from(bounds.origin.x) + l.text_x - 14.0 - f32::from(shaped.width);
                            let _ = shaped.paint(point(px(x), px(y_of(i))), px(l.line_h), gpui::TextAlign::Left, None, window, cx);
                        }
                        window.with_content_mask(Some(gpui::ContentMask { bounds: text_bounds }), |window| {
                            // Selection.
                            if let Some((s, e)) = selection {
                                let (from, to) = (s.line.max(first), e.line.min(last.saturating_sub(1)));
                                for (i, line) in lines.iter().enumerate().take(to + 1).skip(from) {
                                    let len = char_len(line);
                                    let c0 = vcol(line, if i == s.line { s.col } else { 0 });
                                    let c1 = if i == e.line { vcol(line, e.col) } else { vcol(line, len) + 1 };
                                    if c1 > c0 {
                                        window.paint_quad(fill(
                                            Bounds::new(point(px(x_of(c0)), px(y_of(i))), size(px((c1 - c0) as f32 * l.cell_w), px(l.line_h))),
                                            alpha(t.accent, 0.34),
                                        ));
                                    }
                                }
                            }
                            // Text.
                            for (i, line) in lines.iter().enumerate().take(last).skip(first) {
                                if line.is_empty() {
                                    continue;
                                }
                                let line = shown(line);
                                let runs = runs_for(&line, yaml, &t);
                                let shaped = window.text_system().shape_line(SharedString::from(line.into_owned()), font_size, &runs, None);
                                let _ = shaped.paint(point(px(text_left - scroll_x), px(y_of(i))), px(l.line_h), gpui::TextAlign::Left, None, window, cx);
                            }
                            // Cursor.
                            if focused && cursor.line >= first && cursor.line < last {
                                window.paint_quad(fill(
                                    Bounds::new(point(px(x_of(vcol(&lines[cursor.line], cursor.col)) - 0.5), px(y_of(cursor.line) + 2.0)), size(px(2.0), px(l.line_h - 4.0))),
                                    t.accent,
                                ));
                            }
                        });
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_kept_and_measured() {
        let b = TextBuffer::with_tabs("server {\r\n\tlisten 80;\r\n}");
        assert_eq!(b.text(), "server {\n\tlisten 80;\n}");
        assert_eq!(vcol("\tlisten", 1), 4);
        assert_eq!(vcol("ab\tc", 3), 4);
        assert_eq!(col_at("\tlisten", 4.0), 1);
        assert_eq!(col_at("\tlisten", 1.0), 0);
        assert_eq!(shown("a\tb"), "a   b");
    }

    #[test]
    fn typing_inserting_and_undo() {
        let mut b = TextBuffer::new("a: 1\nb: 2");
        b.move_to(Pos { line: 0, col: 4 }, false);
        for c in ["0", "0"] {
            b.insert(c);
        }
        assert_eq!(b.text(), "a: 100\nb: 2");
        assert!(b.undo());
        assert_eq!(b.text(), "a: 1\nb: 2");
        assert!(b.redo());
        assert_eq!(b.text(), "a: 100\nb: 2");
    }

    #[test]
    fn newline_keeps_and_deepens_indent() {
        let mut b = TextBuffer::new("spec:\n  ports:");
        b.move_to(Pos { line: 1, col: 8 }, false);
        b.newline();
        assert_eq!(b.text(), "spec:\n  ports:\n    ");
        assert_eq!(b.cursor, Pos { line: 2, col: 4 });
        b.insert("- name: http");
        b.newline();
        assert_eq!(b.lines[3], "      ");
    }

    #[test]
    fn selection_replace_and_multiline_paste() {
        let mut b = TextBuffer::new("one\ntwo\nthree");
        b.move_to(Pos { line: 0, col: 1 }, false);
        b.move_to(Pos { line: 2, col: 2 }, true);
        assert_eq!(b.selected_text().unwrap(), "ne\ntwo\nth");
        b.insert("X\nY");
        assert_eq!(b.text(), "oX\nYree");
        assert_eq!(b.cursor, Pos { line: 1, col: 1 });
    }

    #[test]
    fn backspace_joins_lines_and_eats_indent_stops() {
        let mut b = TextBuffer::new("a:\n    b");
        b.move_to(Pos { line: 1, col: 4 }, false);
        b.backspace();
        assert_eq!(b.lines[1], "  b");
        b.backspace();
        assert_eq!(b.lines[1], "b");
        b.backspace();
        assert_eq!(b.text(), "a:b");
        b.delete_forward();
        assert_eq!(b.text(), "a:");
    }

    #[test]
    fn indent_and_outdent_selected_lines() {
        let mut b = TextBuffer::new("a\nb\nc");
        b.move_to(Pos { line: 0, col: 0 }, false);
        b.move_to(Pos { line: 1, col: 1 }, true);
        b.indent_lines(false);
        assert_eq!(b.text(), "  a\n  b\nc");
        b.indent_lines(true);
        assert_eq!(b.text(), "a\nb\nc");
    }

    #[test]
    fn word_moves_and_unicode_columns() {
        let mut b = TextBuffer::new("name: café-bar baz");
        b.move_h(1, true, false);
        assert_eq!(b.cursor.col, 4);
        b.move_h(1, true, false);
        assert_eq!(b.cursor.col, 14);
        b.insert("!");
        assert_eq!(b.text(), "name: café-bar! baz");
        b.end(false);
        b.move_v(-1, false);
        assert_eq!(b.cursor, Pos { line: 0, col: 0 });
    }
}
