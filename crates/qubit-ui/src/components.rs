//! Qubit flat borderless bento components for GPUI.

use crate::spx as px;
use crate::theme::{FONT_MONO, FONT_SANS, QubitTheme, alpha};
use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, Rems, SharedString, Styled, Transformation,
    Window, div, img, prelude::*, radians, svg,
};
use std::sync::OnceLock;
use std::time::Duration;
// std's on native; the browser's clock on wasm, where std's `Instant::now()` panics.
use web_time::Instant;

/// Crisp monochrome SVG icon from embedded assets.
pub fn qubit_icon(name: &str, size: f32, color: Hsla) -> gpui::Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .text_color(color)
        .flex_shrink_0()
}

/// An icon that may be a full-colour product logo: `logo:<name>` draws
/// `logos/<name>.svg` in its own colours, anything else is a tinted `qubit_icon`.
pub fn qubit_glyph(name: &str, size: f32, color: Hsla) -> AnyElement {
    match name.strip_prefix("logo:") {
        Some(logo) => img(SharedString::from(format!("logos/{logo}.svg")))
            .size(px(size))
            .flex_shrink_0()
            .into_any_element(),
        None => qubit_icon(name, size, color).into_any_element(),
    }
}

/// The Qubit mark: blue blades with a theme-coloured cut, drawn from two tinted layers.
pub fn qubit_mark(size: f32, t: &QubitTheme) -> Div {
    let layer = |path: &'static str, color: Hsla| {
        svg().path(path).absolute().top_0().left_0().size(px(size)).text_color(color)
    };
    div()
        .relative()
        .size(px(size))
        .flex_shrink_0()
        .child(layer("brand/mark-face.svg", t.brand_mark))
        .child(layer("brand/mark-sliver.svg", t.brand_sliver))
}

/// The Kubernetes logo in its own colours: the blue heptagon over a white helm wheel.
pub fn qubit_kubernetes_logo(size: f32) -> Div {
    let layer = |name: &str, color: Hsla| qubit_icon(name, size, color).absolute().top_0().left_0();
    div()
        .relative()
        .size(px(size))
        .flex_shrink_0()
        .child(layer("brand-kubernetes-fill", gpui::white()))
        .child(layer("brand-kubernetes", crate::theme::hex(0x326ce5)))
}

/// Wordmark width per unit of height (its glyph box is 7433 × 3353 font units).
const WORDMARK_ASPECT: f32 = 7433.0 / 3353.0;

/// The mark beside the "qubit" wordmark. `height` is the wordmark's glyph height
/// (ascender to descender, 1.118× the font size); the mark is 1.05× that, centred on it.
pub fn qubit_lockup(height: f32, t: &QubitTheme) -> Div {
    let mark = height * 1.05;
    div()
        .flex()
        .items_center()
        .gap(px(height * 0.12))
        .child(qubit_mark(mark, t))
        .child(
            svg()
                .path("brand/wordmark.svg")
                .w(px(height * WORDMARK_ASPECT))
                .h(px(height))
                .flex_shrink_0()
                .text_color(t.brand_ink),
        )
}

/// Smooth 30fps animated spinning loader icon for syncing states.
pub fn qubit_spinner(size: f32, color: Hsla, window: &Window, cx: &mut App) -> gpui::Svg {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_secs_f32();
    let angle = (elapsed * std::f32::consts::TAU * 1.15) % std::f32::consts::TAU;

    let view = window.current_view();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(33))
            .await;
        let _ = cx.update(|cx| cx.notify(view));
    })
    .detach();

    svg()
        .path("icons/loader-2.svg")
        .size(px(size))
        .text_color(color)
        .with_transformation(Transformation::rotate(radians(angle)))
        .flex_shrink_0()
}

/// Signature 14px-rounded warm-stone Bento Pane card (`--pane`, `--pane-radius: 14px`).
pub fn qubit_pane(t: &QubitTheme) -> Div {
    div()
        .bg(t.pane)
        .rounded(t.pane_radius)
        .overflow_hidden()
}

/// Flat elevated white (light) or charcoal (dark) inner card — zero borders, zero drop shadows.
pub fn qubit_card(t: &QubitTheme) -> Div {
    div().bg(t.card).rounded(px(11.0))
}

/// Deep obsidian showcase container (`.intro-card` / `.scripting-card` from Qubit design system).
pub fn qubit_obsidian_pane(t: &QubitTheme) -> Div {
    div()
        .bg(t.obsidian)
        .text_color(t.obsidian_ink)
        .rounded(t.pane_radius)
        .overflow_hidden()
}

// Menus: one flat surface for every dropdown, context menu and picker. Measured from the
// reference: a 16pt panel with 6pt padding and a hairline edge, 30pt rows whose 10pt-rounded fill
// sits concentric inside it, a 15pt icon and 13.5pt label in the text colour, and anything on the
// right (shortcut, value, chevron) muted. Separators are inset to the row content.

/// Corner radius of a menu, and of the rows inside it (concentric with its 6pt padding).
pub const MENU_RADIUS: f32 = 16.0;
pub const MENU_ROW_RADIUS: f32 = 10.0;
pub const MENU_PAD: f32 = 6.0;
pub const MENU_ROW_H: f32 = 30.0;
pub const MENU_TEXT: f32 = 13.5;
pub const MENU_ICON: f32 = 15.0;
/// Space between a row's icon and its label.
const MENU_GAP: f32 = 9.5;
/// Where a row's content starts and ends, inside its rounded fill.
const MENU_ROW_PX: f32 = 10.0;

/// The menu surface: flat fill, a half-point lit edge and a deep soft shadow. GPUI can't blur
/// what's behind an element, so the fill is opaque: text under an open menu never shows through.
pub fn qubit_menu_style<E: Styled>(mut e: E, t: &QubitTheme) -> E {
    let (mut fill, edge, shade) = if t.is_dark() {
        (crate::hex(0x2b2c2e), crate::hexa(0xffffff, 0.11), 0.5)
    } else {
        (crate::hex(0xffffff), crate::hexa(0x000000, 0.10), 0.14)
    };
    if let (true, Some(c)) = (t.is_dark(), t.tint.color()) {
        fill = crate::mix(fill, c, 0.08);
    }
    let hair: gpui::AbsoluteLength = gpui::px(0.5).into();
    e.style().border_widths = gpui::EdgesRefinement {
        top: Some(hair),
        right: Some(hair),
        bottom: Some(hair),
        left: Some(hair),
    };
    e.bg(fill)
        .border_color(edge)
        .rounded(px(MENU_RADIUS))
        .p(px(MENU_PAD))
        .flex()
        .flex_col()
        .gap(px(1.0))
        .font_family(FONT_SANS)
        .shadow(vec![
            gpui::BoxShadow {
                inset: false,
                color: crate::hexa(0x000000, shade * 0.35),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(3.0),
                spread_radius: gpui::px(0.0),
            },
            gpui::BoxShadow {
                inset: false,
                color: crate::hexa(0x000000, shade),
                offset: gpui::point(gpui::px(0.0), gpui::px(14.0)),
                blur_radius: gpui::px(36.0),
                spread_radius: gpui::px(-6.0),
            },
        ])
}

/// A new menu surface (see [`qubit_menu_style`]).
pub fn qubit_menu(t: &QubitTheme) -> Div {
    qubit_menu_style(div(), t)
}

/// A menu row under the pointer.
pub fn menu_hover(t: &QubitTheme) -> Hsla {
    alpha(t.ink, if t.is_dark() { 0.08 } else { 0.05 })
}

/// Where a finger is down, if one is. GPUI turns a touch into a click only when it lifts and
/// draws no hover for touch, so nothing would mark the row under the finger; the workspace keeps
/// this point and [`press_fill`] draws the row as pressed.
static TOUCH_PRESS: std::sync::Mutex<Option<(gpui::Point<gpui::Pixels>, Instant)>> = std::sync::Mutex::new(None);

/// How long a press shows without a release (a hold becomes a long press, which releases it).
pub const TOUCH_PRESS_FOR: Duration = Duration::from_millis(1200);

pub fn set_touch_press(at: Option<gpui::Point<gpui::Pixels>>) {
    if let Ok(mut p) = TOUCH_PRESS.lock() {
        *p = at.map(|at| (at, Instant::now()));
    }
}

pub fn touch_press() -> Option<gpui::Point<gpui::Pixels>> {
    let p = *TOUCH_PRESS.lock().ok()?;
    p.filter(|(_, at)| at.elapsed() < TOUCH_PRESS_FOR).map(|(p, _)| p)
}

/// Fills its parent with `color` while a finger is down inside it (its parent's `active` style,
/// for touch). Add it as the parent's first child, so the content draws over it.
pub fn press_fill(color: Hsla, radius: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if touch_press().is_some_and(|p| bounds.contains(&p)) {
                let r = window.rem_size() * (radius / 16.0);
                window.paint_quad(gpui::fill(bounds, color).corner_radii(r));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A row while it's pressed: firmer than hover, so a tap shows where it landed (touch has no hover).
pub fn menu_press(t: &QubitTheme) -> Hsla {
    alpha(t.ink, if t.is_dark() { 0.17 } else { 0.12 })
}

/// The chosen row in a list that keeps a highlight (a sidebar, a rail). Menus mark it with a check.
pub fn menu_selected(t: &QubitTheme) -> Hsla {
    alpha(t.ink, if t.is_dark() { 0.11 } else { 0.07 })
}

/// What sits at a menu row's right edge.
#[derive(Clone)]
pub enum MenuTrail {
    None,
    /// A key combination, as plain muted text ("⌘,").
    Shortcut(SharedString),
    /// A value or count, muted, truncated before the label is.
    Detail(SharedString),
    /// Opens a submenu.
    Submenu,
    /// Leaves the app (a website, docs).
    External,
}

/// One menu row. Build it with [`menu_item`], then `.render(t)` and add `on_click`.
pub struct MenuItem {
    id: ElementId,
    icon: Option<&'static str>,
    icon_color: Option<Hsla>,
    label: SharedString,
    trail: MenuTrail,
    checked: bool,
    danger: bool,
    disabled: bool,
    open: bool,
    lead: Option<AnyElement>,
    suffix: Option<AnyElement>,
}

/// A menu row: icon, label, and an optional shortcut, value, chevron or check on the right.
pub fn menu_item(id: impl Into<ElementId>, icon: impl Into<Option<&'static str>>, label: impl Into<SharedString>) -> MenuItem {
    MenuItem {
        id: id.into(),
        icon: icon.into(),
        icon_color: None,
        label: label.into(),
        trail: MenuTrail::None,
        checked: false,
        danger: false,
        disabled: false,
        open: false,
        lead: None,
        suffix: None,
    }
}

impl MenuItem {
    /// Tints the icon (a host's colour, a role's colour). Logos (`logo:name`) keep their own.
    pub fn icon_color(mut self, c: Option<Hsla>) -> Self {
        self.icon_color = c;
        self
    }
    pub fn shortcut(mut self, keys: Option<impl Into<SharedString>>) -> Self {
        if let Some(k) = keys {
            self.trail = MenuTrail::Shortcut(k.into());
        }
        self
    }
    pub fn detail(mut self, text: Option<impl Into<SharedString>>) -> Self {
        if let Some(d) = text {
            self.trail = MenuTrail::Detail(d.into());
        }
        self
    }
    pub fn submenu(mut self) -> Self {
        self.trail = MenuTrail::Submenu;
        self
    }
    pub fn external(mut self) -> Self {
        self.trail = MenuTrail::External;
        self
    }
    /// The current choice in a picker: a check at the right edge.
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
    /// A destructive row: solid red.
    pub fn danger(mut self, on: bool) -> Self {
        self.danger = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
    /// Something drawn in the icon column instead of an icon (a status dot, an avatar).
    pub fn lead(mut self, e: impl IntoElement) -> Self {
        self.lead = Some(e.into_any_element());
        self
    }
    /// Something drawn at the right edge, before the check (a lock).
    pub fn suffix(mut self, e: Option<AnyElement>) -> Self {
        self.suffix = e;
        self
    }
    /// Keeps the hover fill while this row's submenu is open.
    pub fn open(mut self, on: bool) -> Self {
        self.open = on;
        self
    }

    /// The larger actions in the always-dark profile menu, matching the website's .am-item.
    pub fn render_profile(self) -> gpui::Stateful<Div> {
        let muted = crate::hex(0xa1a1a6);
        let ink = crate::hex(if self.danger { 0xff6961 } else { 0xf2f2f3 });
        let hover = alpha(ink, if self.danger { 0.12 } else { 0.08 });
        let press = alpha(ink, 0.17);
        div()
            .id(self.id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(40.0))
            .px(px(12.0))
            .gap(px(12.0))
            .rounded(px(12.0))
            .text_size(px(14.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .when(self.disabled, |d| d.opacity(0.45))
            .when(!self.disabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| s.bg(press)).child(press_fill(press, 12.0))
            })
            .when_some(self.icon, |d, icon| d.child(qubit_icon(icon, 19.0, if self.danger { ink } else { muted })))
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .when_some(match self.trail { MenuTrail::Shortcut(k) => Some(k), _ => None }, |d, keys| {
                d.child(div().flex_shrink_0().text_size(px(13.5)).text_color(muted).child(keys))
            })
    }

    pub fn render(self, t: &QubitTheme) -> gpui::Stateful<Div> {
        let red = crate::hex(0xe5484d);
        let (fg, icon_fg, hover, press) = if self.danger {
            (gpui::white(), gpui::white(), alpha(red, 0.88), crate::mix(red, crate::hex(0x000000), 0.2))
        } else {
            (t.ink, self.icon_color.unwrap_or(t.ink), menu_hover(t), menu_press(t))
        };
        let muted = if self.danger { alpha(gpui::white(), 0.8) } else { t.muted };
        let faint = if self.danger { alpha(gpui::white(), 0.7) } else { alpha(t.ink, 0.42) };
        let row = div()
            .id(self.id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(MENU_GAP))
            .h(px(MENU_ROW_H))
            .px(px(MENU_ROW_PX))
            .rounded(px(MENU_ROW_RADIUS))
            .font_family(FONT_SANS)
            .text_size(px(MENU_TEXT))
            .when(self.danger, |d| d.bg(red))
            .when(self.open && !self.danger, |d| d.bg(hover))
            .when(self.disabled, |d| d.opacity(0.4))
            .when(!self.disabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| s.bg(press)).child(press_fill(press, MENU_ROW_RADIUS))
            })
            .when_some(self.lead, |d, l| {
                d.child(div().flex().items_center().justify_center().size(px(MENU_ICON)).flex_shrink_0().child(l))
            })
            .when_some(self.icon, |d, i| d.child(qubit_glyph(i, MENU_ICON, icon_fg)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(fg)
                    .font_weight(if self.danger { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                    .child(self.label),
            );
        let row = match self.trail {
            MenuTrail::None => row,
            MenuTrail::Shortcut(k) => row.child(div().flex_shrink_0().text_color(muted).child(k)),
            MenuTrail::Detail(v) => row.child(
                div().flex_shrink_0().max_w(px(150.0)).truncate().text_color(muted).child(v),
            ),
            MenuTrail::Submenu => row.child(qubit_icon("chevron-right", 13.0, faint)),
            MenuTrail::External => row.child(qubit_icon("arrow-up-right", 14.0, muted)),
        };
        row.when_some(self.suffix, |d, e| d.child(e)).when(self.checked, |d| d.child(qubit_icon("check", 14.0, if self.danger { gpui::white() } else { t.ink })))
    }
}

thread_local! {
    /// Scroll positions of `menu_scroll` areas, by id, so they survive re-renders.
    static MENU_SCROLLS: std::cell::RefCell<std::collections::HashMap<ElementId, gpui::ScrollHandle>> =
        Default::default();
    /// A thumb being dragged: its area, where the pointer went down, and the offset then.
    static MENU_THUMB_DRAG: std::cell::RefCell<Option<(ElementId, f32, f32)>> = const { std::cell::RefCell::new(None) };
}

/// The rows of a menu that can grow past `max_h`: they scroll, with a slim pill scrollbar at the
/// menu's right edge (GPUI draws none). The thumb sits in the menu's padding, held off its round
/// corners, in a faint text colour; it shows only when there is more to scroll to.
pub fn menu_scroll(id: impl Into<ElementId>, max_h: f32, rows: impl IntoIterator<Item = AnyElement>, t: &QubitTheme) -> Div {
    let id: ElementId = id.into();
    let handle = MENU_SCROLLS.with(|m| m.borrow_mut().entry(id.clone()).or_default().clone());
    let view = handle.bounds().size.height;
    let max = handle.max_offset().y;
    let geometry = (max > gpui::px(0.5) && view > gpui::px(0.0)).then(|| {
        let (view, max) = (f32::from(view), f32::from(max));
        let margin = 4.0;
        let track = view - margin * 2.0;
        let h = (track * view / (view + max)).max(24.0).min(track);
        (max, margin, track, h)
    });
    // Dragging the thumb: the pointer's travel along the track, scaled to the content.
    let drag_move = {
        let (id, handle) = (id.clone(), handle.clone());
        move |e: &gpui::MouseMoveEvent, window: &mut Window, _: &mut App| {
            let Some((max, _, track, h)) = geometry else { return };
            let Some((_, y0, off0)) = MENU_THUMB_DRAG.with(|d| d.borrow().clone()).filter(|d| d.0 == id) else { return };
            if !e.dragging() {
                MENU_THUMB_DRAG.with(|d| *d.borrow_mut() = None);
                return;
            }
            let off = (off0 + (f32::from(e.position.y) - y0) * max / (track - h).max(1.0)).clamp(0.0, max);
            handle.set_offset(gpui::point(gpui::px(0.0), gpui::px(-off)));
            window.refresh();
        }
    };
    let thumb = geometry.map(|(max, margin, track, h)| {
        let y = margin + (-f32::from(handle.offset().y) / max).clamp(0.0, 1.0) * (track - h);
        let (drag_id, drag_handle) = (id.clone(), handle.clone());
        let dragging = MENU_THUMB_DRAG.with(|d| d.borrow().as_ref().is_some_and(|d| d.0 == id));
        div()
            .absolute()
            .top(gpui::px(y))
            .right(gpui::px(-MENU_PAD + 1.5))
            .w(gpui::px(4.0))
            .h(gpui::px(h))
            .rounded(gpui::px(2.0))
            .bg(alpha(t.ink, if dragging { 0.45 } else if t.is_dark() { 0.28 } else { 0.22 }))
            .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                let start = (drag_id.clone(), f32::from(e.position.y), -f32::from(drag_handle.offset().y));
                MENU_THUMB_DRAG.with(|d| *d.borrow_mut() = Some(start));
                cx.stop_propagation();
            })
            .on_mouse_move(drag_move.clone())
    });
    div()
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .on_mouse_move(drag_move)
        .on_mouse_up(gpui::MouseButton::Left, |_, _, _| MENU_THUMB_DRAG.with(|d| *d.borrow_mut() = None))
        .child(
            div()
                .id(id)
                .track_scroll(&handle)
                .overflow_y_scroll()
                .max_h(px(max_h))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .children(rows),
        )
        .children(thumb)
}

/// A hairline between groups of rows, inset to the rows' content.
pub fn menu_separator(t: &QubitTheme) -> Div {
    div()
        .flex_shrink_0()
        .h(px(1.0))
        .mx(px(8.0))
        .my(px(4.5))
        .bg(alpha(t.ink, if t.is_dark() { 0.09 } else { 0.08 }))
}

/// A muted heading over a group of rows, aligned with the labels' left edge ("Group by").
pub fn menu_heading(label: impl Into<SharedString>, t: &QubitTheme) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_end()
        .h(px(24.0))
        .pb(px(3.0))
        .px(px(MENU_ROW_PX))
        .font_family(FONT_SANS)
        .text_size(px(12.0))
        .text_color(t.muted)
        .child(label.into())
}

/// Profile identity above the actions, with room for two truncated lines and a 40pt avatar.
pub fn profile_header(lead: impl IntoElement, title: impl Into<SharedString>, subtitle: Option<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(20.0))
        .pt(px(18.0))
        .pb(px(16.0))
        .child(lead)
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div().truncate().text_size(px(15.5)).line_height(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD).text_color(crate::hex(0xf2f2f3)).child(title.into()),
                )
                .when_some(subtitle, |d, s| {
                    d.child(div().truncate().text_size(px(13.5)).line_height(px(18.0)).text_color(crate::hex(0xa1a1a6)).child(s))
                }),
        )
}

/// Inner dark code block (`.code-block` from RexPage.css, `--pane-round: 8px`).
pub fn qubit_code_block(t: &QubitTheme) -> Div {
    div()
        .bg(t.obsidian_code)
        .text_color(t.obsidian_ink)
        .font_family(FONT_MONO)
        .text_size(px(12.5))
        .line_height(px(20.0))
        .rounded(t.pane_round)
        .px(px(14.0))
        .py(px(10.0))
}

/// Signature solid-ink pill CTA button (`.button` / `.button.download`: `border-radius: 999px`).
pub fn qubit_pill_primary(id: impl Into<ElementId>, label: impl Into<SharedString>, t: &QubitTheme) -> gpui::Stateful<Div> {
    let bg = t.ink;
    let fg = t.page;
    let hover_bg = alpha(t.ink, 0.84);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(14.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

/// Signature tinted secondary pill button (`.button.secondary`: `5%` ink fill, `999px` radius).
pub fn qubit_pill_secondary(id: impl Into<ElementId>, label: impl Into<SharedString>, t: &QubitTheme) -> gpui::Stateful<Div> {
    let bg = t.pill_secondary;
    let fg = t.ink_soft;
    let hover_bg = t.pill_secondary_hover;
    let hover_fg = t.ink;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(13.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::NORMAL)
        .text_size(px(13.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .child(label.into())
}

/// Destructive coral-red pill button — flat, zero borders.
pub fn qubit_pill_danger(id: impl Into<ElementId>, label: impl Into<SharedString>, t: &QubitTheme) -> gpui::Stateful<Div> {
    let bg = alpha(t.err, 0.12);
    let fg = t.err;
    let hover_bg = alpha(t.err, 0.22);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(13.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

/// Compact circular/pill icon button for top bar and pane controls.
pub fn qubit_icon_button(id: impl Into<ElementId>, icon_name: &str, t: &QubitTheme) -> gpui::Stateful<Div> {
    let hover_bg = t.pill_secondary;
    let hover_fg = t.ink;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(30.0))
        .rounded(px(999.0))
        .text_color(t.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .child(qubit_icon(icon_name, 15.0, t.ink_soft))
}

/// Compact obsidian-surface pill button for inside dark code/log/exec panels.
pub fn qubit_obsidian_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    t: &QubitTheme,
) -> gpui::Stateful<Div> {
    let bg = if active {
        t.obsidian_ink
    } else {
        alpha(t.obsidian_ink, 0.08)
    };
    let fg = if active {
        t.obsidian
    } else {
        alpha(t.obsidian_ink, 0.72)
    };
    let hover_bg = if active {
        alpha(t.obsidian_ink, 0.9)
    } else {
        alpha(t.obsidian_ink, 0.15)
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.0))
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(11.5))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

/// Flat borderless inline status pill with colored status dot.
pub fn qubit_status_pill(label: impl Into<SharedString>, dot_color: Hsla, t: &QubitTheme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(999.0))
        .bg(t.pill_secondary)
        .text_color(t.ink)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(11.5))
        .line_height(px(15.0))
        .flex_shrink_0()
        .child(
            div()
                .size(px(6.0))
                .rounded(px(999.0))
                .bg(dot_color)
                .flex_shrink_0(),
        )
        .child(label.into())
}

/// Flat borderless tag pill.
pub fn qubit_tag_pill(label: impl Into<SharedString>, t: &QubitTheme) -> Div {
    div()
        .flex()
        .items_center()
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(999.0))
        .bg(t.pill_secondary)
        .text_color(t.ink_soft)
        .font_family(FONT_SANS)
        .text_size(px(11.5))
        .line_height(px(14.0))
        .flex_shrink_0()
        .child(label.into())
}

/// Status color mapping for Kubernetes resource phases/states.
pub fn status_color(status: &str, t: &QubitTheme) -> Hsla {
    let s = status.to_ascii_lowercase();
    // Argo CD health and sync words; exact matches so "unhealthy" still reads as an error.
    match s.as_str() {
        "healthy" | "synced" => return t.ok,
        "degraded" | "missing" => return t.err,
        "progressing" | "outofsync" => return t.warn,
        _ => {}
    }
    if s.contains("running")
        || s.contains("ready")
        || s.contains("active")
        || s.contains("bound")
        || s.contains("succeeded")
        || s.contains("completed")
        || s.contains("deployed")
        || s.contains("normal")
        || s.contains("available")
        || s.contains("true")
    {
        t.ok
    } else if s.contains("crash")
        || s.contains("error")
        || s.contains("fail")
        || s.contains("backoff")
        || s.contains("oom")
        || s.contains("evict")
        || s.contains("notready")
        || s.contains("unhealthy")
        || s.contains("false")
    {
        t.err
    } else if s.contains("pend")
        || s.contains("init")
        || s.contains("creating")
        || s.contains("terminat")
        || s.contains("warn")
        || s.contains("suspend")
    {
        t.warn
    } else {
        t.accent
    }
}

/// Keyboard shortcut keycap badge (`⌘K`, `⌘R`) — flat, borderless.
pub fn qubit_kbd(keys: impl Into<SharedString>, t: &QubitTheme) -> Div {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .bg(t.pill_secondary)
        .text_color(t.muted)
        .font_family(FONT_MONO)
        .text_size(px(10.5))
        .line_height(px(13.0))
        .child(keys.into())
}

/// Subtle 5-segment Qubit iridescent rainbow-sunset bar (referencing the hero & Qubit icon spectrum).
pub fn qubit_spectrum_bar(height: f32, t: &QubitTheme) -> Div {
    div()
        .flex()
        .w_full()
        .h(px(height))
        .rounded(px(999.0))
        .overflow_hidden()
        .children(
            t.spectrum
                .iter()
                .map(|c| div().flex_1().h_full().bg(*c)),
        )
}

/// Horizontal hairline divider matching `--color-rule`.
pub fn qubit_rule(t: &QubitTheme) -> Div {
    div().w_full().h(px(1.0)).bg(t.rule)
}

/// Root window wrapper setting the exact Qubit website font family, crisp paper/page background, and ink.
pub fn qubit_root(cx: &App) -> Div {
    let t = QubitTheme::of(cx);
    div()
        .size_full()
        .bg(t.page)
        .text_color(t.ink)
        .font_family(FONT_SANS)
        .text_size(px(13.5))
        .line_height(px(19.0))
}

/// Format a human-friendly metric bar (CPU/Memory/Pods readiness) with Qubit proportions.
pub fn qubit_meter_bar(ratio: f32, color: Hsla, t: &QubitTheme) -> Div {
    let pct = (ratio.clamp(0.0, 1.0) * 100.0).round();
    div()
        .w_full()
        .h(px(5.0))
        .rounded(px(999.0))
        .bg(t.pill_secondary)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(pct / 100.0))
                .rounded(px(999.0))
                .bg(color),
        )
}

/// Accordion chevron header matching `.scripting-card` from Qubit design system.
pub fn qubit_section_chevron(expanded: bool, t: &QubitTheme) -> gpui::Svg {
    qubit_icon(
        if expanded { "chevron-down" } else { "chevron-right" },
        12.0,
        t.muted,
    )
}

/// Clean borderless segmented pill tabs.
pub fn qubit_segment_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    t: &QubitTheme,
) -> gpui::Stateful<Div> {
    let bg = if active { t.card } else { gpui::transparent_black() };
    let fg = if active { t.ink } else { t.muted };
    let hover_fg = t.ink;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.0))
        .h(px(28.0))
        .px(px(11.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(move |s| s.text_color(hover_fg))
        .child(label.into())
}

pub fn qubit_spacer(w: Rems) -> Div {
    div().w(w).flex_shrink_0()
}
