//! Small building blocks shared by every SSH view, drawn with Qubit's tokens: solid buttons,
//! solid badges, filled fields with red errors underneath, switches, menu rows, motion-blurred
//! titles and flat avatars.

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Div, ElementId, Entity, FontWeight, Hsla, SharedString, Stateful, Window, div,
    prelude::*,
};
use qubit_model::Role;
use qubit_ui::{
    FONT_MONO, FONT_SANS, QubitInput, QubitTheme, Transition, alpha, hex, qubit_icon, spx as px,
    tween,
};

/// Solid button fills. Every button carries white text (ink on page for `Primary`).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Tone {
    Primary,
    Create,
    Danger,
    Secondary,
    Warn,
}

pub fn green() -> Hsla {
    // Vibrant green; white bold 12.5px label sits at ~3.4:1.
    hex(0x16a34a)
}

pub fn red() -> Hsla {
    hex(0xe5484d)
}

pub fn neutral(t: &QubitTheme) -> Hsla {
    if t.is_dark() { hex(0x3a3a40) } else { hex(0x5c6358) }
}

pub fn yellow() -> Hsla {
    // Vibrant yellow takes black text (white on yellow is unreadable).
    hex(0xf5c518)
}

pub const BTN_H: f32 = 30.0;

pub fn btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<&'static str>,
    tone: Tone,
    enabled: bool,
    t: &QubitTheme,
) -> Stateful<Div> {
    let (bg, fg) = match tone {
        Tone::Primary => (t.ink, t.page),
        Tone::Create => (green(), gpui::white()),
        Tone::Danger => (red(), gpui::white()),
        Tone::Secondary => (neutral(t), gpui::white()),
        Tone::Warn => (yellow(), hex(0x111111)),
    };
    let bg = if enabled { bg } else { alpha(bg, 0.42) };
    let hover = alpha(bg, 0.86);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(BTN_H))
        .px(px(13.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.5))
        .flex_shrink_0()
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
        .when_some(icon, |d, i| d.child(qubit_icon(i, 13.0, fg)))
        .child(label.into())
}

/// Round icon-only button on a pane (no fill at rest, like the topbar's).
pub fn icon_btn(id: impl Into<ElementId>, icon: &'static str, t: &QubitTheme) -> Stateful<Div> {
    let hover = t.pill_secondary;
    div()
        .id(id)
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(999.0))
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(qubit_icon(icon, 14.0, t.ink_soft))
}

/// Solid, loud, small badge: white bold text on a vibrant fill, slightly tight tracking.
pub fn badge(label: impl Into<SharedString>, bg: Hsla, fg: Hsla, icon: Option<&'static str>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(3.0))
        .h(px(18.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(bg)
        .text_color(fg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::BOLD)
        .text_size(px(10.0))
        .line_height(px(12.0))
        .flex_shrink_0()
        .when_some(icon, |d, i| d.child(qubit_icon(i, 10.5, fg)))
        .child(label.into())
}

pub fn role_color(role: Role) -> Hsla {
    match role {
        Role::Owner => hex(0xb3202a),
        Role::Admin => hex(0xf05462),
        Role::Member => hex(0x3b6ff5),
        Role::ReadOnly => hex(0x6e736b),
    }
}

pub fn role_badge(role: Role) -> Div {
    let (label, icon) = match role {
        Role::Owner => ("OWNER", "crown"),
        Role::Admin => ("ADMIN", "shield"),
        Role::Member => ("MEMBER", "user"),
        Role::ReadOnly => ("READ ONLY", "eye"),
    };
    badge(label, role_color(role), gpui::white(), Some(icon))
}

pub fn you_badge() -> Div {
    badge("YOU", hex(0x7a7f77), gpui::white(), None)
}

/// Grey monospace pill for fingerprints, key types and paths.
pub fn mono_pill(text: impl Into<SharedString>, t: &QubitTheme) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(t.pill_secondary)
        .text_color(t.ink_soft)
        .font_family(FONT_MONO)
        .text_size(px(11.0))
        .line_height(px(15.0))
        .flex_shrink_0()
        .child(text.into())
}

pub fn chip(text: impl Into<SharedString>, t: &QubitTheme) -> Div {
    div()
        .px(px(8.0))
        .py(px(1.5))
        .rounded(px(999.0))
        .bg(t.pill_secondary)
        .text_color(t.ink_soft)
        .font_family(FONT_SANS)
        .text_size(px(11.0))
        .line_height(px(15.0))
        .flex_shrink_0()
        .child(text.into())
}

/// First few tags on one line, then `+N`.
pub fn chips(tags: &[String], max: usize, t: &QubitTheme) -> Div {
    let extra = tags.len().saturating_sub(max);
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .children(tags.iter().take(max).map(|s| chip(s.clone(), t)))
        .when(extra > 0, |d| d.child(chip(format!("+{extra}"), t)))
}

pub fn status_dot(color: Hsla, size: f32) -> Div {
    div().size(px(size)).rounded(px(999.0)).bg(color).flex_shrink_0()
}

/// Filled, rounded field around a bare `QubitInput`, red ring when invalid, red line underneath.
pub fn field(
    input: &Entity<QubitInput>,
    icon: Option<&'static str>,
    error: Option<String>,
    focused: bool,
    t: &QubitTheme,
) -> Div {
    let border = if error.is_some() {
        red()
    } else if focused {
        t.rule_strong
    } else {
        t.rule
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .w_full()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .w_full()
                .h(px(32.0))
                .px(px(12.0))
                .rounded(px(999.0))
                .bg(t.card)
                .border_1()
                .border_color(border)
                .when_some(icon, |d, i| d.child(qubit_icon(i, 13.0, t.muted)))
                .child(div().flex_1().min_w_0().child(input.clone())),
        )
        .when_some(error, |d, e| d.child(error_line(e)))
}

pub fn error_line(msg: impl Into<SharedString>) -> Div {
    div()
        .px(px(4.0))
        .text_size(px(11.5))
        .line_height(px(15.0))
        .text_color(red())
        .child(msg.into())
}

/// Shared search field: filled pill with the magnifier at its left edge.
pub fn search_field(input: &Entity<QubitInput>, w: f32, t: &QubitTheme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .w(px(w))
        .h(px(32.0))
        .px(px(11.0))
        .rounded(px(999.0))
        .bg(t.card)
        .child(qubit_icon("search", 13.0, t.muted))
        .child(div().flex_1().min_w_0().child(input.clone()))
}

/// Our own switch: sliding knob, green when on.
pub fn switch(id: impl Into<ElementId>, on: bool, window: &mut Window, t: &QubitTheme) -> Stateful<Div> {
    let id: ElementId = id.into();
    let p = tween((id.clone(), "knob"), if on { 1.0 } else { 0.0 }, Transition::MICRO, window);
    let track = qubit_ui::mix(alpha(t.ink, 0.16), green(), p);
    div()
        .id(id)
        .w(px(34.0))
        .h(px(20.0))
        .rounded(px(999.0))
        .bg(track)
        .flex_shrink_0()
        .cursor_pointer()
        .relative()
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(2.0 + 14.0 * p))
                .size(px(16.0))
                .rounded(px(999.0))
                .bg(gpui::white()),
        )
}

/// Our own check box for selection lists.
pub fn check(on: bool, t: &QubitTheme) -> Div {
    div()
        .size(px(16.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .when(on, |d| d.bg(green()).child(qubit_icon("check", 11.0, gpui::white())))
        .when(!on, |d| d.border_1().border_color(t.rule_strong).bg(t.card))
}

/// Dropdown trigger: visible fill at rest, value with icon, rotating chevron.
pub fn dropdown_trigger(
    id: impl Into<ElementId>,
    icon: Option<&'static str>,
    label: impl Into<SharedString>,
    open: bool,
    muted_label: bool,
    window: &mut Window,
    t: &QubitTheme,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let rot = tween((id.clone(), "chev"), if open { 1.0 } else { 0.0 }, Transition::MICRO, window);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(7.0))
        .w_full()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(999.0))
        .bg(if open { t.pill_secondary_hover } else { t.pill_secondary })
        .cursor_pointer()
        .hover(|s| s.bg(t.pill_secondary_hover))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .when_some(icon, |d, i| d.child(qubit_icon(i, 13.0, t.ink_soft)))
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(if muted_label { t.muted } else { t.ink })
                        .child(label.into()),
                ),
        )
        .child(
            qubit_icon("chevron-down", 12.0, t.muted).with_transformation(
                gpui::Transformation::rotate(gpui::radians(rot * std::f32::consts::PI)),
            ),
        )
}

/// Menu surface matching Qubit's popovers.
pub fn menu_panel(t: &QubitTheme) -> Div {
    div()
        .bg(t.popover)
        .border_1()
        .border_color(t.rule)
        .rounded(t.pane_radius)
        .p(px(6.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
}

/// Menu option: icon, title, one-line description, check when selected.
pub fn menu_option(
    id: impl Into<ElementId>,
    icon: &'static str,
    icon_color: Option<Hsla>,
    title: impl Into<SharedString>,
    desc: Option<SharedString>,
    selected: bool,
    t: &QubitTheme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(9.0))
        .bg(if selected { t.pane } else { gpui::transparent_black() })
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(qubit_icon(icon, 14.0, icon_color.unwrap_or(t.ink_soft)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(15.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.ink)
                        .truncate()
                        .child(title.into()),
                )
                .when_some(desc, |d, s| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(15.0))
                            .text_color(t.muted)
                            .truncate()
                            .child(s),
                    )
                }),
        )
        .when(selected, |d| d.child(qubit_icon("check", 13.0, t.ink)))
}

/// Context menu row; destructive rows are solid red.
pub fn menu_row(
    id: impl Into<ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
    danger: bool,
    t: &QubitTheme,
) -> Stateful<Div> {
    let (bg, fg, ic, hover) = if danger {
        (red(), gpui::white(), gpui::white(), alpha(red(), 0.86))
    } else {
        (gpui::transparent_black(), t.ink, t.muted, t.hover)
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.0))
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(bg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(qubit_icon(icon, 13.5, ic))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(if danger { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(fg)
                .child(label.into()),
        )
}

/// Text with a vertical motion-blur smear proportional to `blur` (0 = sharp).
pub fn blur_text(
    text: SharedString,
    size: f32,
    weight: FontWeight,
    color: Hsla,
    blur: f32,
) -> Div {
    let sharp = (1.0 - blur * 0.55).clamp(0.3, 1.0);
    let base = div()
        .relative()
        .text_size(px(size))
        .font_weight(weight)
        .whitespace_nowrap();
    if blur < 0.04 {
        return base.text_color(color).child(text);
    }
    let taps: [(f32, f32); 6] = [(-4.5, 0.10), (-2.8, 0.16), (-1.2, 0.2), (1.2, 0.2), (2.8, 0.16), (4.5, 0.10)];
    let mut d = base.child(
        div()
            .text_color(alpha(color, sharp))
            .child(text.clone()),
    );
    for (dy, w) in taps {
        d = d.child(
            div()
                .absolute()
                .left_0()
                .top(px(dy * blur))
                .text_color(alpha(color, w * blur))
                .child(text.clone()),
        );
    }
    d
}

/// Bell curve for a 0..1 transition progress: 0 at both ends, 1 in the middle.
pub fn blur_of(p: f32) -> f32 {
    if p >= 0.995 {
        0.0
    } else {
        (1.0 - (2.0 * p - 1.0).abs()).powf(0.7)
    }
}

/// Page header: big title (motion-blurred while the view settles), count, actions on the right.
pub fn page_header(
    title: impl Into<SharedString>,
    count: Option<String>,
    enter_p: f32,
    actions: Vec<AnyElement>,
    t: &QubitTheme,
) -> Div {
    let blur = blur_of(enter_p);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .min_h(px(32.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(10.0))
                .min_w_0()
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .line_height(px(26.0))
                        .pt(px((1.0 - enter_p) * 6.0))
                        .child(blur_text(title.into(), 21.0, FontWeight::MEDIUM, t.ink, blur)),
                )
                .when_some(count, |d, c| {
                    d.child(div().text_size(px(12.5)).text_color(t.muted).child(c))
                }),
        )
        .child(div().flex().items_center().gap(px(8.0)).children(actions))
}

/// Section heading inside a page: sentence case, slightly heavier than body.
pub fn section_title(label: impl Into<SharedString>, t: &QubitTheme) -> Div {
    div()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.ink)
        .child(label.into())
}

/// Settings-style row: name and one line of why on the left, control on the right.
pub fn setting_row(
    name: impl Into<SharedString>,
    why: Option<&'static str>,
    control: impl IntoElement,
    t: &QubitTheme,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.ink)
                        .child(name.into()),
                )
                .when_some(why, |d, w| {
                    d.child(div().text_size(px(11.5)).text_color(t.muted).child(w))
                }),
        )
        .child(div().w(px(300.0)).flex_shrink_0().flex().justify_end().child(control))
}

/// Form row used in editors: label above a full-width control (compact, single column).
pub fn form_field(label: impl Into<SharedString>, control: impl IntoElement, t: &QubitTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .min_w_0()
        .child(
            div()
                .px(px(4.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.muted)
                .child(label.into()),
        )
        .child(control)
}

pub fn hairline(t: &QubitTheme) -> Div {
    div().mx(px(16.0)).h(px(1.0)).bg(t.rule)
}

/// Flat circular avatar with initials, colour picked from the name.
pub fn avatar(name: &str, size: f32) -> Div {
    let palette = [0x3b6ff5, 0x16a34a, 0x1593c9, 0xe06832, 0x1d4f8f, 0x0e9aa7, 0xc78816];
    let h = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let bg = hex(palette[(h as usize) % palette.len()]);
    let initials: String = name
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.')
        .filter(|s| !s.is_empty())
        .take(2)
        .filter_map(|s| s.chars().next())
        .flat_map(|c| c.to_uppercase())
        .collect();
    div()
        .size(px(size))
        .rounded(px(999.0))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .text_color(gpui::white())
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(size * 0.4))
        .child(initials)
}

pub fn empty_state(
    icon: &'static str,
    title: impl Into<SharedString>,
    line: Option<SharedString>,
    action: Option<AnyElement>,
    t: &QubitTheme,
) -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .py(px(40.0))
        .child(qubit_icon(icon, 26.0, t.muted))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.ink)
                .child(title.into()),
        )
        .when_some(line, |d, l| {
            d.child(div().text_size(px(12.0)).text_color(t.muted).child(l))
        })
        .when_some(action, |d, a| d.child(div().pt(px(6.0)).child(a)))
}

/// Shortest English relative time: "now", "5m ago", "3h ago", "2d ago", or the date.
pub fn ago(at: DateTime<Utc>) -> String {
    let s = (Utc::now() - at).num_seconds().max(0);
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        86_400..=2_591_999 => format!("{}d ago", s / 86_400),
        _ => at.format("%b %-d, %Y").to_string(),
    }
}

/// "6 days left", "3 hours left", "expired".
pub fn left(until: DateTime<Utc>) -> String {
    let s = (until - Utc::now()).num_seconds();
    if s <= 0 {
        "expired".into()
    } else if s < 3600 {
        format!("{}m left", (s / 60).max(1))
    } else if s < 86_400 {
        let h = s / 3600;
        format!("{h} hour{} left", if h == 1 { "" } else { "s" })
    } else {
        let d = s / 86_400;
        format!("{d} day{} left", if d == 1 { "" } else { "s" })
    }
}

pub fn bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v < 10.0 {
        format!("{v:.1} {}", U[i])
    } else {
        format!("{v:.0} {}", U[i])
    }
}

/// Parse `#rrggbb` (host / group colour) into a theme colour.
pub fn parse_color(s: Option<&str>) -> Option<Hsla> {
    let s = s?.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok().map(hex)
}

/// Host palette offered in the editor (vibrant, readable on both themes).
pub const HOST_COLORS: [&str; 8] = [
    "#3b6ff5", "#16a34a", "#b080f6", "#e06832", "#e5484d", "#0e9aa7", "#d4a017", "#7a7f77",
];

/// Plain glyphs a host's squircle can wear, in the host's own colour; unset means the OS glyph.
pub const HOST_ICONS: [&str; 14] = [
    "server", "database", "cloud", "world", "terminal", "box", "cpu", "network", "shield-lock", "rocket",
    "device-desktop", "building", "layers", "key",
];

/// A ready-made icon: a brand mark on its brand colour (the Ubuntu circle of friends on orange).
pub struct HostPreset {
    pub name: &'static str,
    pub glyph: &'static str,
    pub color: &'static str,
}

const fn preset(name: &'static str, glyph: &'static str, color: &'static str) -> HostPreset {
    HostPreset { name, glyph, color }
}

/// Brand colours from Simple Icons, a few lifted where the mark would sink into a dark pane.
pub const HOST_PRESETS: [HostPreset; 28] = [
    preset("Ubuntu", "os-ubuntu", "#e95420"),
    preset("Debian", "os-debian", "#a81d33"),
    preset("Red Hat", "os-redhat", "#ee0000"),
    preset("Fedora", "os-fedora", "#51a2da"),
    preset("Arch Linux", "os-archlinux", "#1793d1"),
    preset("Alpine", "os-alpinelinux", "#0d597f"),
    preset("CentOS", "os-centos", "#262577"),
    preset("Rocky Linux", "os-rockylinux", "#10b981"),
    preset("Linux Mint", "os-linuxmint", "#86be43"),
    preset("NixOS", "os-nixos", "#5277c3"),
    preset("FreeBSD", "os-freebsd", "#ab2b28"),
    preset("Raspberry Pi", "os-raspberrypi", "#a22846"),
    preset("Linux", "os-linux", "#fcc624"),
    preset("macOS", "os-apple", "#3a3a3c"),
    preset("Windows", "brand-windows", "#0078d4"),
    preset("Docker", "os-docker", "#2496ed"),
    preset("Kubernetes", "os-kubernetes", "#326ce5"),
    preset("Proxmox", "os-proxmox", "#e57000"),
    preset("PostgreSQL", "os-postgresql", "#4169e1"),
    preset("Redis", "os-redis", "#ff4438"),
    preset("MongoDB", "os-mongodb", "#47a248"),
    preset("NGINX", "os-nginx", "#009639"),
    preset("Cloudflare", "os-cloudflare", "#f38020"),
    preset("DigitalOcean", "os-digitalocean", "#0080ff"),
    preset("Hetzner", "os-hetzner", "#d50c2d"),
    preset("Google Cloud", "os-googlecloud", "#4285f4"),
    preset("Home Assistant", "os-homeassistant", "#18bcf2"),
    preset("TrueNAS", "os-truenas", "#0095d5"),
];

/// The glyph in a host's squircle: its chosen icon, else its OS.
pub fn host_glyph(icon: Option<&str>, os: Option<&str>) -> &'static str {
    icon.and_then(|i| {
        HOST_ICONS.iter().copied().chain(HOST_PRESETS.iter().map(|p| p.glyph)).find(|x| *x == i)
    })
    .unwrap_or_else(|| os_icon(os))
}

/// A host's icon: a squircle filled with its colour (`neutral` when it has none), the glyph on top,
/// white or near-black, whichever reads on the fill.
pub fn host_squircle(glyph: &str, color: Option<Hsla>, neutral: Hsla, neutral_ink: Hsla, size: f32) -> Div {
    let (bg, fg) = match color {
        Some(c) => {
            let rgb = c.to_rgb();
            let light = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b > 0.62;
            (c, if light { hex(0x1a1a1a) } else { gpui::white() })
        }
        None => (neutral, neutral_ink),
    };
    // Filled brand marks carry more ink than the outline glyphs, so they sit a touch smaller.
    let scale = if glyph.starts_with("os-") { 0.56 } else { 0.6 };
    div()
        .size(px(size))
        .flex_shrink_0()
        // A continuous-corner look: a radius just under a third of the side.
        .rounded(px(size * 0.3))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(qubit_icon(glyph, (size * scale).round(), fg))
}

/// OS glyph for a host's `os` field.
pub fn os_icon(os: Option<&str>) -> &'static str {
    match os.map(|s| s.to_ascii_lowercase()) {
        Some(s) if s.contains("ubuntu") => "os-ubuntu",
        Some(s) if s.contains("debian") => "os-debian",
        Some(s) if s.contains("mac") || s.contains("darwin") => "os-apple",
        Some(s) if s.contains("windows") => "brand-windows",
        Some(s) if s.contains("fedora") => "os-fedora",
        Some(s) if s.contains("centos") => "os-centos",
        Some(s) if s.contains("rocky") => "os-rockylinux",
        Some(s) if s.contains("redhat") || s.contains("rhel") => "os-redhat",
        Some(s) if s.contains("alpine") => "os-alpinelinux",
        Some(s) if s.contains("arch") => "os-archlinux",
        Some(s) if s.contains("nixos") => "os-nixos",
        Some(s) if s.contains("freebsd") => "os-freebsd",
        Some(s) if s.contains("docker") || s.contains("container") => "os-docker",
        Some(s) if s.contains("linux") => "os-linux",
        _ => "server",
    }
}

/// A whole view: pane, header, and a card that holds the content.
pub fn list_page(header: impl IntoElement, body: impl IntoElement, t: &QubitTheme) -> Div {
    qubit_ui::qubit_pane(t)
        .size_full()
        .flex()
        .flex_col()
        .p(px(14.0))
        .gap(px(10.0))
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .rounded(px(11.0))
                .bg(t.card)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(body),
        )
}

/// One row inside a list card (hover fill, fixed height, horizontal layout).
pub fn list_row(id: impl Into<ElementId>, t: &QubitTheme) -> Stateful<Div> {
    let hover = t.hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(44.0))
        .mx(px(6.0))
        .px(px(10.0))
        .rounded(px(9.0))
        .hover(move |s| s.bg(hover))
}

/// Staggered settle for list rows when a view opens or the filter changes.
pub fn row_settle(row: Stateful<Div>, ix: usize, p: f32) -> Stateful<Div> {
    let stagger = ((ix % 14) as f32) * 0.022;
    let r = if p < 0.995 { ((p - stagger) / (1.0 - stagger)).clamp(0.0, 1.0) } else { 1.0 };
    row.opacity(0.25 + 0.75 * r).mt(px((1.0 - r) * 6.0))
}

/// Solid grey "Copy" that turns green "Copied" for a moment.
pub fn copy_btn(id: impl Into<ElementId>, copied: bool, t: &QubitTheme) -> Stateful<Div> {
    if copied {
        btn(id, "Copied", Some("check"), Tone::Create, true, t)
    } else {
        btn(id, "Copy", Some("copy"), Tone::Secondary, true, t)
    }
}

/// Name on the left of a row: title and a muted second part on one line.
pub fn row_title(title: impl Into<SharedString>, sub: Option<SharedString>, t: &QubitTheme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .flex_1()
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(300.0))
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.ink)
                .child(title.into()),
        )
        .when_some(sub, |d, s| {
            d.child(div().min_w_0().truncate().text_size(px(12.0)).text_color(t.muted).child(s))
        })
}

/// Code block on the obsidian surface with an optional trailing control.
pub fn code_block(text: impl Into<SharedString>, copy: Option<AnyElement>, t: &QubitTheme) -> Div {
    div()
        .rounded(px(10.0))
        .bg(t.obsidian)
        .p(px(12.0))
        .flex()
        .items_start()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(FONT_MONO)
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(t.obsidian_ink)
                .child(text.into()),
        )
        .when_some(copy, |d, c| d.child(c))
}
