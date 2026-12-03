//! Native GPUI drag-selectable, double/triple-click copyable text element supporting
//! single-line and multi-line syntax-highlighted documents with `⌘C` / `⌘A`.

use gpui::{
    App, BorrowAppContext, Bounds, CursorStyle, Element, ElementId, FocusHandle, Global,
    HighlightStyle, Hitbox, HitboxBehavior, Hsla, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, StyledText, Window,
};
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
}

impl Global for GlobalTextSelection {}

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
        self.active_id = None;
        self.anchor = 0;
        self.head = 0;
        self.dragging = false;
    }

    pub fn select_all(&mut self) -> bool {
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
    cx.try_global::<GlobalTextSelection>()
        .and_then(|s| s.selected_str().map(str::to_string))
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
        let active_sel = cx
            .try_global::<GlobalTextSelection>()
            .and_then(|s| (s.active_id == Some(self.id)).then(|| s.range()));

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
    fn word_and_line_bounds_handle_k8s_tokens() {
        let text = "2026-12-03T16:14:02Z INFO booting api-gateway-7d9f4c8b6\nsecond line";
        let w = word_bounds(text, 40);
        assert_eq!(&text[w], "api-gateway-7d9f4c8b6");
        let l = line_bounds(text, 40);
        assert_eq!(&text[l], "2026-12-03T16:14:02Z INFO booting api-gateway-7d9f4c8b6");
    }
}
