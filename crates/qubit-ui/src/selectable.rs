//! Native GPUI drag-selectable, double/triple-click copyable text element supporting
//! single-line and multi-line syntax-highlighted documents with `⌘C` / `⌘A`.

use gpui::{
    App, BorrowAppContext, Bounds, CursorStyle, Element, ElementId, FocusHandle, Global,
    HighlightStyle, Hitbox, HitboxBehavior, Hsla, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, StyledText, Window,
};
use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// Global selection state so only one text block holds an active selection at a time
/// and `⌘C` / `⌘A` work seamlessly across the entire workspace.
#[derive(Default, Clone, Debug)]
pub struct GlobalTextSelection {
    pub active_id: Option<u64>,
    pub text: SharedString,
    pub anchor: usize,
    pub head: usize,
    pub dragging: bool,
    pub workspace_focus: Option<FocusHandle>,
    /// A selection that spans the lines of one list (log lines), when one is active instead of a
    /// single block's.
    pub lines: Option<LineSelection>,
}

impl Global for GlobalTextSelection {}

/// A selection across separately rendered lines that share a group, such as a log view's rows.
/// Positions are `(line, byte)`, with `line` any stable, ordered line number.
#[derive(Clone, Debug, Default)]
pub struct LineSelection {
    pub group: u64,
    pub anchor: (u64, usize),
    pub head: (u64, usize),
    pub dragging: bool,
    /// Text of the lines painted while this selection was live, for copying.
    pub texts: BTreeMap<u64, SharedString>,
}

impl LineSelection {
    fn ordered(&self) -> ((u64, usize), (u64, usize)) {
        if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) }
    }

    /// The selected bytes of `line`, whose text is `text`.
    pub fn range_for(&self, line: u64, text: &str) -> Option<Range<usize>> {
        let (a, b) = self.ordered();
        if line < a.0 || line > b.0 {
            return None;
        }
        let start = if line == a.0 { clamp_char_boundary(text, a.1) } else { 0 };
        let end = if line == b.0 { clamp_char_boundary(text, b.1) } else { text.len() };
        (start < end).then_some(start..end)
    }

    /// The selected text, lines joined with newlines.
    pub fn selected_string(&self) -> Option<String> {
        let (a, b) = self.ordered();
        if a == b {
            return None;
        }
        let mut out = Vec::new();
        for (&line, text) in self.texts.range(a.0..=b.0) {
            out.push(self.range_for(line, text).map(|r| text[r].to_string()).unwrap_or_default());
        }
        let s = out.join("\n");
        (!s.is_empty()).then_some(s)
    }
}

impl GlobalTextSelection {
    pub fn range(&self) -> Range<usize> {
        let len = self.text.len();
        let a = clamp_char_boundary(&self.text, self.anchor.min(len));
        let b = clamp_char_boundary(&self.text, self.head.min(len));
        if a <= b { a..b } else { b..a }
    }

    pub fn selected_str(&self) -> Option<&str> {
        let r = self.range();
        if r.is_empty() {
            None
        } else {
            self.text.get(r)
        }
    }

    pub fn clear(&mut self) {
        self.lines = None;
        self.active_id = None;
        self.anchor = 0;
        self.head = 0;
        self.dragging = false;
    }

    pub fn select_all(&mut self) -> bool {
        if let Some(ls) = self.lines.as_mut() {
            // Every line this list has shown while selecting.
            let (Some((&first, _)), Some((&last, text))) = (ls.texts.first_key_value(), ls.texts.last_key_value()) else {
                return false;
            };
            ls.anchor = (first, 0);
            ls.head = (last, text.len());
            ls.dragging = false;
            return true;
        }
        if self.active_id.is_some() && !self.text.is_empty() {
            self.anchor = 0;
            self.head = self.text.len();
            self.dragging = false;
            true
        } else {
            false
        }
    }
}

pub fn init_selection(cx: &mut App) {
    if cx.try_global::<GlobalTextSelection>().is_none() {
        cx.set_global(GlobalTextSelection::default());
    }
}

pub fn register_selection_focus(handle: FocusHandle, cx: &mut App) {
    init_selection(cx);
    cx.update_global::<GlobalTextSelection, _>(|sel, _| {
        sel.workspace_focus = Some(handle);
    });
}

pub fn active_selected_text(cx: &App) -> Option<String> {
    let sel = cx.try_global::<GlobalTextSelection>()?;
    match &sel.lines {
        Some(ls) => ls.selected_string(),
        None => sel.selected_str().map(str::to_string),
    }
}

pub fn select_all_active_text(cx: &mut App) -> bool {
    if let Some(sel) = cx.try_global::<GlobalTextSelection>().cloned() {
        let mut next = sel;
        if next.select_all() {
            cx.set_global(next);
            return true;
        }
    }
    false
}

pub fn clear_active_selection(cx: &mut App) {
    if cx.try_global::<GlobalTextSelection>().is_some() {
        cx.update_global::<GlobalTextSelection, _>(|s, _| s.clear());
    }
}

fn hash_id(key: &str) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

fn clamp_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn word_bounds(s: &str, idx: usize) -> Range<usize> {
    if s.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(s, idx);
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':');
    let mut start = idx;
    for (i, c) in s[..idx].char_indices().rev() {
        if is_word(c) {
            start = i;
        } else {
            break;
        }
    }
    let mut end = idx;
    for (i, c) in s[idx..].char_indices() {
        if is_word(c) {
            end = idx + i + c.len_utf8();
        } else {
            break;
        }
    }
    if start == end && idx < s.len() {
        if let Some(c) = s[idx..].chars().next() {
            end = idx + c.len_utf8();
        }
    }
    start..end
}

fn line_bounds(s: &str, idx: usize) -> Range<usize> {
    if s.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(s, idx);
    let start = s[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = s[idx..].find('\n').map(|i| idx + i).unwrap_or(s.len());
    start..end
}

/// Overlay a selection background range onto sorted non-overlapping syntax highlights.
pub fn merge_selection_highlight(
    text: &str,
    base: &[(Range<usize>, HighlightStyle)],
    sel: Range<usize>,
    sel_bg: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let sel_start = clamp_char_boundary(text, sel.start);
    let sel_end = clamp_char_boundary(text, sel.end);
    if sel_start >= sel_end {
        return base.to_vec();
    }

    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(base.len() + 3);
    let mut cursor = 0usize;

    let push_gap = |out: &mut Vec<(Range<usize>, HighlightStyle)>, gap: Range<usize>| {
        if gap.start >= gap.end {
            return;
        }
        let s = gap.start.max(sel_start);
        let e = gap.end.min(sel_end);
        if s < e {
            out.push((
                s..e,
                HighlightStyle {
                    background_color: Some(sel_bg),
                    ..Default::default()
                },
            ));
        }
    };

    for (range, style) in base {
        let rs = clamp_char_boundary(text, range.start);
        let re = clamp_char_boundary(text, range.end);
        if rs >= re {
            continue;
        }
        if cursor < rs {
            push_gap(&mut out, cursor..rs);
        }
        // Intersect [rs..re) with [sel_start..sel_end)
        let os = rs.max(sel_start);
        let oe = re.min(sel_end);
        if os >= oe {
            out.push((rs..re, *style));
        } else {
            if rs < os {
                out.push((rs..os, *style));
            }
            let mut highlighted = *style;
            highlighted.background_color = Some(sel_bg);
            out.push((os..oe, highlighted));
            if oe < re {
                out.push((oe..re, *style));
            }
        }
        cursor = re;
    }

    if cursor < text.len() {
        push_gap(&mut out, cursor..text.len());
    }

    out
}

/// Drag-selectable, double/triple-click copyable text element.
pub struct SelectableText {
    id: u64,
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection_bg: Hsla,
    styled: Option<StyledText>,
    /// `(group, line)` when this is one line of a list that selects across lines.
    line: Option<(u64, u64)>,
}

pub fn selectable_text(
    id: impl AsRef<str>,
    text: impl Into<SharedString>,
    selection_bg: Hsla,
) -> SelectableText {
    SelectableText {
        id: hash_id(id.as_ref()),
        text: text.into(),
        highlights: Vec::new(),
        selection_bg,
        styled: None,
        line: None,
    }
}

pub fn selectable_highlighted_text(
    id: impl AsRef<str>,
    text: impl Into<SharedString>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection_bg: Hsla,
) -> SelectableText {
    SelectableText {
        id: hash_id(id.as_ref()),
        text: text.into(),
        highlights,
        selection_bg,
        styled: None,
        line: None,
    }
}

/// One line of a list whose selection runs across lines (drag from one log line to another).
/// `group` names the list; `line` is the line's stable, ordered number within it.
pub fn selectable_line(
    group: impl AsRef<str>,
    line: u64,
    text: impl Into<SharedString>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection_bg: Hsla,
) -> SelectableText {
    let group = hash_id(group.as_ref());
    SelectableText {
        id: hash_id(&format!("{group}:{line}")),
        text: text.into(),
        highlights,
        selection_bg,
        styled: None,
        line: Some((group, line)),
    }
}

impl IntoElement for SelectableText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Integer(self.id))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let active_sel = cx.try_global::<GlobalTextSelection>().and_then(|s| match (self.line, &s.lines) {
            (Some((group, line)), Some(ls)) if ls.group == group => ls.range_for(line, &self.text),
            (Some(_), _) => None,
            (None, _) => (s.active_id == Some(self.id)).then(|| s.range()),
        });

        let final_highlights = if let Some(sel) = active_sel {
            merge_selection_highlight(&self.text, &self.highlights, sel, self.selection_bg)
        } else {
            self.highlights.clone()
        };

        let mut styled = StyledText::new(self.text.clone());
        if !final_highlights.is_empty() {
            styled = styled.with_highlights(final_highlights);
        }
        let (layout_id, _) = styled.request_layout(None, None, window, cx);
        self.styled = Some(styled);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some(styled) = self.styled.as_mut() {
            styled.prepaint(None, None, bounds, &mut (), window, cx);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(styled) = self.styled.as_mut() else {
            return;
        };
        let layout = styled.layout().clone();
        styled.paint(None, None, bounds, &mut (), &mut (), window, cx);

        window.set_cursor_style(CursorStyle::IBeam, hitbox);

        if let Some((group, line)) = self.line {
            paint_line_handlers(group, line, self.text.clone(), layout, bounds, hitbox.clone(), window, cx);
            return;
        }

        let block_id = self.id;
        let text = self.text.clone();
        let hb = hitbox.clone();
        let layout_down = layout.clone();

        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != gpui::DispatchPhase::Bubble || ev.button != MouseButton::Left {
                return;
            }
            if hb.is_hovered(window) {
                let raw_idx = match layout_down.index_for_position(ev.position) {
                    Ok(i) | Err(i) => i,
                };
                let idx = clamp_char_boundary(&text, raw_idx);
                let focus_handle = cx
                    .try_global::<GlobalTextSelection>()
                    .and_then(|s| s.workspace_focus.clone());
                if let Some(fh) = focus_handle {
                    window.focus(&fh);
                }
                cx.update_global::<GlobalTextSelection, _>(|sel, _| {
                    let was_same = sel.active_id == Some(block_id);
                    sel.lines = None;
                    sel.active_id = Some(block_id);
                    sel.text = text.clone();
                    if ev.click_count >= 3 {
                        let r = line_bounds(&text, idx);
                        sel.anchor = r.start;
                        sel.head = r.end;
                        sel.dragging = false;
                    } else if ev.click_count == 2 {
                        let r = word_bounds(&text, idx);
                        sel.anchor = r.start;
                        sel.head = r.end;
                        sel.dragging = false;
                    } else if ev.modifiers.shift && was_same {
                        sel.head = idx;
                        sel.dragging = true;
                    } else {
                        sel.anchor = idx;
                        sel.head = idx;
                        sel.dragging = true;
                    }
                });
                cx.stop_propagation();
                window.refresh();
            } else {
                let should_clear = cx
                    .try_global::<GlobalTextSelection>()
                    .map(|s| s.active_id == Some(block_id))
                    .unwrap_or(false);
                if should_clear {
                    cx.update_global::<GlobalTextSelection, _>(|sel, _| {
                        if sel.active_id == Some(block_id) {
                            sel.clear();
                        }
                    });
                    window.refresh();
                }
            }
        });

        let layout_move = layout.clone();
        let text_move = self.text.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if phase != gpui::DispatchPhase::Bubble {
                return;
            }
            let is_dragging = cx
                .try_global::<GlobalTextSelection>()
                .map(|s| s.active_id == Some(block_id) && s.dragging)
                .unwrap_or(false);
            if is_dragging {
                let raw_idx = match layout_move.index_for_position(ev.position) {
                    Ok(i) | Err(i) => i,
                };
                let idx = clamp_char_boundary(&text_move, raw_idx);
                cx.update_global::<GlobalTextSelection, _>(|sel, _| {
                    if sel.active_id == Some(block_id) {
                        sel.head = idx;
                    }
                });
                window.refresh();
            }
        });

        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
            if phase != gpui::DispatchPhase::Bubble || ev.button != MouseButton::Left {
                return;
            }
            let is_dragging = cx
                .try_global::<GlobalTextSelection>()
                .map(|s| s.active_id == Some(block_id) && s.dragging)
                .unwrap_or(false);
            if is_dragging {
                cx.update_global::<GlobalTextSelection, _>(|sel, _| {
                    if sel.active_id == Some(block_id) {
                        sel.dragging = false;
                    }
                });
                window.refresh();
            }
        });
    }
}

/// Mouse handling for one line of a cross-line selection: press starts it on this line, and a
/// drag moves its head to whichever line of the group is under the pointer.
#[allow(clippy::too_many_arguments)]
fn paint_line_handlers(
    group: u64,
    line: u64,
    text: SharedString,
    layout: gpui::TextLayout,
    bounds: Bounds<Pixels>,
    hb: Hitbox,
    window: &mut Window,
    cx: &mut App,
) {
    // Keep the text of every line shown while the selection is live, so copying can join them.
    if cx.try_global::<GlobalTextSelection>().and_then(|s| s.lines.as_ref()).is_some_and(|ls| ls.group == group) {
        cx.update_global::<GlobalTextSelection, _>(|sel, _| {
            if let Some(ls) = sel.lines.as_mut() {
                ls.texts.insert(line, text.clone());
            }
        });
    }

    let (text_down, layout_down) = (text.clone(), layout.clone());
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if phase != gpui::DispatchPhase::Bubble || ev.button != MouseButton::Left {
            return;
        }
        if !hb.is_hovered(window) {
            // A press anywhere else drops this list's selection; the line that was pressed (if
            // any) starts a new one and stops the event.
            let mine = cx.try_global::<GlobalTextSelection>().and_then(|s| s.lines.as_ref()).is_some_and(|ls| ls.group == group);
            if mine {
                cx.update_global::<GlobalTextSelection, _>(|sel, _| sel.clear());
                window.refresh();
            }
            return;
        }
        let raw = match layout_down.index_for_position(ev.position) {
            Ok(i) | Err(i) => i,
        };
        let idx = clamp_char_boundary(&text_down, raw);
        if let Some(fh) = cx.try_global::<GlobalTextSelection>().and_then(|s| s.workspace_focus.clone()) {
            window.focus(&fh);
        }
        cx.update_global::<GlobalTextSelection, _>(|sel, _| {
            sel.active_id = None;
            let extend = ev.modifiers.shift && ev.click_count == 1 && sel.lines.as_ref().is_some_and(|ls| ls.group == group);
            let ls = sel.lines.get_or_insert_with(LineSelection::default);
            if !extend {
                *ls = LineSelection { group, ..Default::default() };
            }
            ls.texts.insert(line, text_down.clone());
            if ev.click_count >= 3 {
                ls.anchor = (line, 0);
                ls.head = (line, text_down.len());
                ls.dragging = false;
            } else if ev.click_count == 2 {
                let r = word_bounds(&text_down, idx);
                ls.anchor = (line, r.start);
                ls.head = (line, r.end);
                ls.dragging = false;
            } else if extend {
                ls.head = (line, idx);
                ls.dragging = true;
            } else {
                ls.anchor = (line, idx);
                ls.head = (line, idx);
                ls.dragging = true;
            }
        });
        cx.stop_propagation();
        window.refresh();
    });

    let text_move = text.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if phase != gpui::DispatchPhase::Bubble {
            return;
        }
        // Only the line whose row the pointer is in moves the head (left or right of the text too).
        if ev.position.y < bounds.top() || ev.position.y >= bounds.bottom() {
            return;
        }
        let dragging = cx
            .try_global::<GlobalTextSelection>()
            .and_then(|s| s.lines.as_ref())
            .is_some_and(|ls| ls.group == group && ls.dragging);
        if !dragging {
            return;
        }
        let idx = if ev.position.x < bounds.left() {
            0
        } else if ev.position.x >= bounds.right() {
            text_move.len()
        } else {
            let raw = match layout.index_for_position(ev.position) {
                Ok(i) | Err(i) => i,
            };
            clamp_char_boundary(&text_move, raw)
        };
        let changed = cx.update_global::<GlobalTextSelection, _>(|sel, _| match sel.lines.as_mut() {
            Some(ls) if ls.head != (line, idx) => {
                ls.texts.insert(line, text_move.clone());
                ls.head = (line, idx);
                true
            }
            _ => false,
        });
        if changed {
            window.refresh();
        }
    });

    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase != gpui::DispatchPhase::Bubble || ev.button != MouseButton::Left {
            return;
        }
        let dragging = cx
            .try_global::<GlobalTextSelection>()
            .and_then(|s| s.lines.as_ref())
            .is_some_and(|ls| ls.group == group && ls.dragging);
        if dragging {
            cx.update_global::<GlobalTextSelection, _>(|sel, _| {
                if let Some(ls) = sel.lines.as_mut() {
                    ls.dragging = false;
                }
            });
            window.refresh();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::hsla;

    #[test]
    fn merge_selection_splits_highlights_cleanly() {
        let text = "image: nginx:1.27";
        let base = vec![
            (0..5, HighlightStyle { color: Some(hsla(0.6, 0.8, 0.7, 1.0)), ..Default::default() }),
            (5..6, HighlightStyle { color: Some(hsla(0.9, 0.4, 0.6, 1.0)), ..Default::default() }),
            (7..17, HighlightStyle { color: Some(hsla(0.4, 0.7, 0.6, 1.0)), ..Default::default() }),
        ];
        let sel_bg = hsla(0.6, 0.8, 0.5, 0.35);
        let merged = merge_selection_highlight(text, &base, 3..12, sel_bg);
        // Verify sorted, non-overlapping, valid bounds
        let mut prev_end = 0;
        for (r, _) in &merged {
            assert!(r.start >= prev_end && r.start < r.end && r.end <= text.len());
            prev_end = r.end;
        }
        // Selection background present across 3..12
        assert!(merged.iter().any(|(r, s)| *r == (3..5) && s.background_color == Some(sel_bg)));
        assert!(merged.iter().any(|(r, s)| *r == (6..7) && s.background_color == Some(sel_bg)));
        assert!(merged.iter().any(|(r, s)| *r == (7..12) && s.background_color == Some(sel_bg)));
    }

    #[test]
    fn line_selection_spans_and_copies_lines() {
        let mut ls = LineSelection { group: 1, anchor: (12, 6), head: (10, 2), ..Default::default() };
        ls.texts.insert(10, "alpha one".into());
        ls.texts.insert(11, "beta".into());
        ls.texts.insert(12, "gamma three".into());
        assert_eq!(ls.range_for(10, "alpha one"), Some(2..9));
        assert_eq!(ls.range_for(11, "beta"), Some(0..4));
        assert_eq!(ls.range_for(12, "gamma three"), Some(0..6));
        assert_eq!(ls.range_for(13, "x"), None);
        assert_eq!(ls.selected_string().as_deref(), Some("pha one\nbeta\ngamma "));
        let mut sel = GlobalTextSelection { lines: Some(ls), ..Default::default() };
        assert!(sel.select_all());
        assert_eq!(sel.lines.as_ref().unwrap().selected_string().as_deref(), Some("alpha one\nbeta\ngamma three"));
    }

    #[test]
    fn word_and_line_bounds_handle_k8s_tokens() {
        let text = "2026-12-03T16:14:02Z INFO booting api-gateway-7d9f4c8b6\nsecond line";
        let w = word_bounds(text, 40);
        assert_eq!(&text[w], "api-gateway-7d9f4c8b6");
        let l = line_bounds(text, 40);
        assert_eq!(&text[l], "2026-12-03T16:14:02Z INFO booting api-gateway-7d9f4c8b6");
    }
}
