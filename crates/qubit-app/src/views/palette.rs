//! `⌘K` Command Palette — instant fuzzy switching across Clusters, Namespaces, Resource Views,
//! loaded Kubernetes resources, and IDE actions (Light/Dark theme, Refresh, Live Watch).

use crate::workspace::{PaletteItem, Workspace};
use gpui::{Context, FontWeight, MouseButton, Window, div, prelude::*};
use qubit_ui::{QubitTheme, Transition, alpha, qubit_glyph, qubit_icon, qubit_kbd, spx as px, tween, tween_from};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const ROW_H: f32 = 34.0;
const ROW_GAP: f32 = 2.0;

impl Workspace {
    pub(crate) fn render_palette(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.palette_open {
            return div().into_any_element();
        }
        let t = QubitTheme::of(cx);
        // Pure fade-in from final position (no top-down drop)
        let p = tween_from("palette-in", 0.0, 1.0, Transition::OVERLAY, window);
        let items = self.palette_matches(cx);
        let shown_count = items.len().min(36);
        let selected_idx = self.palette_idx.min(shown_count.saturating_sub(1));

        // Smoothly animate results container height and gliding selection pill;
        // individual rows animate by stable item key (no whole-list re-fade flicker!)
        let target_body_h = if shown_count == 0 {
            64.0
        } else {
            ((shown_count as f32) * (ROW_H + ROW_GAP) + 12.0).min(410.0)
        };
        let body_h = tween("pal-body-h", target_body_h, Transition::PANEL, window);
        let sel_y = tween(
            "pal-sel-y",
            (selected_idx as f32) * (ROW_H + ROW_GAP),
            Transition::MICRO,
            window,
        );
        let content_h = (shown_count as f32) * (ROW_H + ROW_GAP);
        let row_enter_op = if self.palette_query_gen == 0 { 1.0 } else { 0.0 };

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.36 * p))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(86.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.palette_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("palette-modal")
                    .w(px(580.0))
                    .opacity(p)
                    .bg(t.popover)
                    .border_1()
                    .border_color(t.rule)
                    .rounded(t.pane_radius)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Floating Rounded Pill Search Bar (zero divider!)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .mx(px(8.0))
                            .mt(px(8.0))
                            .mb(px(4.0))
                            .h(px(40.0))
                            .px(px(14.0))
                            .rounded(px(999.0))
                            .bg(t.pane)
                            .child(qubit_icon("search", 15.0, t.muted))
                            .child(div().flex_1().min_w_0().child(self.palette_input.clone()))
                            .child(qubit_kbd("ESC", &t)),
                    )
                    // Smoothly resized Results List with keyed per-row position glide & enter-only fade
                    .child(
                        div()
                            .id("palette-results")
                            .h(px(body_h))
                            .overflow_y_scroll()
                            .p(px(6.0))
                            .child(if shown_count == 0 {
                                let empty_op = tween_from(
                                    "pal-empty-op",
                                    0.0,
                                    1.0,
                                    Transition::MICRO,
                                    window,
                                );
                                div()
                                    .p(px(16.0))
                                    .opacity(empty_op)
                                    .text_size(px(13.0))
                                    .text_color(t.muted)
                                    .child("No matching clusters, views, or resources.")
                                    .into_any_element()
                            } else {
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(content_h))
                                    // Smoothly gliding active row background pill
                                    .child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .top(px(sel_y))
                                            .h(px(ROW_H))
                                            .rounded(px(9.0))
                                            .bg(t.pane),
                                    )
                                    .children(items.into_iter().take(shown_count).enumerate().map(
                                        |(i, item)| {
                                            let key = item.stable_key();
                                            let target_y = (i as f32) * (ROW_H + ROW_GAP);
                                            let row_y = tween(
                                                ("pal-row-y", key),
                                                target_y,
                                                Transition::PANEL,
                                                window,
                                            );
                                            let row_op = tween_from(
                                                ("pal-row-op", key),
                                                row_enter_op,
                                                1.0,
                                                Transition::MICRO,
                                                window,
                                            );
                                            let (icon, title, subtitle, category) = item.display();
                                            let item_exec = item.clone();
                                            div()
                                                .id(("pal-item", key))
                                                .absolute()
                                                .left_0()
                                                .right_0()
                                                .top(px(row_y))
                                                .h(px(ROW_H))
                                                .opacity(row_op)
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(10.0))
                                                .px(px(10.0))
                                                .rounded(px(9.0))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(t.hover))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.execute_palette_item(
                                                            item_exec.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(9.0))
                                                        .min_w_0()
                                                        .child(qubit_glyph(icon, 14.0, t.ink_soft))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_baseline()
                                                                .gap(px(8.0))
                                                                .min_w_0()
                                                                .child(
                                                                    div()
                                                                        .text_size(px(13.0))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(t.ink)
                                                                        .truncate()
                                                                        .child(title),
                                                                )
                                                                .when(!subtitle.is_empty(), |d| {
                                                                    d.child(
                                                                        div()
                                                                            .text_size(px(11.5))
                                                                            .text_color(t.muted)
                                                                            .truncate()
                                                                            .child(subtitle),
                                                                    )
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(t.muted)
                                                        .flex_shrink_0()
                                                        .child(category),
                                                )
                                        },
                                    ))
                                    .into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl PaletteItem {
    /// Stable per-item identity so rows that remain visible across keystrokes keep their
    /// opacity at 1.0 (zero flicker) and smoothly glide into their new vertical rank.
    pub fn stable_key(&self) -> u64 {
        let mut h = DefaultHasher::new();
        match self {
            PaletteItem::SwitchContext(idx, name, _) => {
                0u8.hash(&mut h);
                idx.hash(&mut h);
                name.hash(&mut h);
            }
            PaletteItem::SelectNamespace(ns) => {
                1u8.hash(&mut h);
                ns.hash(&mut h);
            }
            PaletteItem::OpenKind(kind) => {
                2u8.hash(&mut h);
                kind.kubectl_name().hash(&mut h);
            }
            PaletteItem::OpenResource(kind, uid, name, ns) => {
                3u8.hash(&mut h);
                kind.kubectl_name().hash(&mut h);
                uid.hash(&mut h);
                name.hash(&mut h);
                ns.hash(&mut h);
            }
            PaletteItem::PopoutResource(kind, uid, name, ns) => {
                14u8.hash(&mut h);
                kind.kubectl_name().hash(&mut h);
                uid.hash(&mut h);
                name.hash(&mut h);
                ns.hash(&mut h);
            }
            PaletteItem::ToggleTheme => 4u8.hash(&mut h),
            PaletteItem::RefreshCluster => 5u8.hash(&mut h),
            PaletteItem::ToggleSidebar => 6u8.hash(&mut h),
            PaletteItem::ToggleLiveWatch => 7u8.hash(&mut h),
            PaletteItem::SwitchMode(on) => (8u8, *on).hash(&mut h),
            PaletteItem::CheckForUpdates => 9u8.hash(&mut h),
            PaletteItem::ShowTour => 10u8.hash(&mut h),
            PaletteItem::OpenAgents => 11u8.hash(&mut h),
            PaletteItem::OpenTerminal => 12u8.hash(&mut h),
            PaletteItem::OpenSettings => 13u8.hash(&mut h),
            PaletteItem::Ssh(item) => item.stable_key(&mut h),
            PaletteItem::Kb(item) => item.stable_key(&mut h),
        }
        h.finish()
    }

    pub fn display(&self) -> (&'static str, String, String, &'static str) {
        match self {
            PaletteItem::SwitchContext(idx, name, server) => (
                "server",
                name.clone(),
                if server.is_empty() {
                    format!("context #{idx}")
                } else {
                    server.clone()
                },
                "CONTEXT",
            ),
            PaletteItem::SelectNamespace(ns) => (
                "folder",
                ns.clone().unwrap_or_else(|| "All Namespaces".into()),
                "Scope cluster view".into(),
                "NAMESPACE",
            ),
            PaletteItem::OpenKind(kind) => (
                kind.icon(),
                kind.label().into(),
                kind.kubectl_name().into(),
                "VIEW",
            ),
            PaletteItem::OpenResource(kind, uid, name, ns) => (
                kind.icon(),
                name.clone(),
                format!(
                    "{}{}",
                    ns.as_deref().map(|n| format!("{n} · ")).unwrap_or_default(),
                    uid.chars().take(8).collect::<String>()
                ),
                kind.label(),
            ),
            PaletteItem::PopoutResource(kind, _uid, name, ns) => (
                "arrow-up-right",
                name.clone(),
                format!(
                    "{}Open in popout window",
                    ns.as_deref().map(|n| format!("{n} · ")).unwrap_or_default()
                ),
                kind.label(),
            ),
            PaletteItem::ToggleTheme => (
                "sun",
                "Toggle Light / Dark Theme".into(),
                "Switch Qubit website palette".into(),
                "ACTION",
            ),
            PaletteItem::RefreshCluster => (
                "refresh",
                "Refresh Cluster Snapshot".into(),
                "Reload all Kubernetes resources".into(),
                "ACTION",
            ),
            PaletteItem::ToggleSidebar => (
                "layout-sidebar",
                "Toggle Sidebar Rail".into(),
                qubit_ui::keys("⌘B", "Ctrl+B").into(),
                "ACTION",
            ),
            PaletteItem::ToggleLiveWatch => (
                "activity",
                "Toggle Live Auto-Refresh".into(),
                "Poll cluster every 6 seconds".into(),
                "ACTION",
            ),
            PaletteItem::SwitchMode(on) => (
                if *on { "terminal" } else { "box" },
                if *on { "Switch to SSH".into() } else { "Switch to Kubernetes".into() },
                qubit_ui::keys("⌘⇧M", "Ctrl+Shift+M").into(),
                "MODE",
            ),
            PaletteItem::CheckForUpdates => (
                "download",
                "Check for Updates".into(),
                format!("Qubit {}", crate::updater::current_version()),
                "ACTION",
            ),
            PaletteItem::OpenSettings => (
                "settings",
                "Settings".into(),
                "Theme, shortcuts, terminal and more".into(),
                "ACTION",
            ),
            PaletteItem::ShowTour => (
                "info-circle",
                "Show Welcome Tour".into(),
                "Qubit's features, then sign in".into(),
                "ACTION",
            ),
            PaletteItem::OpenTerminal => (
                "terminal",
                "Open Terminal".into(),
                "⌃`".into(),
                "ACTION",
            ),
            PaletteItem::OpenAgents => (
                "robot",
                "Agents".into(),
                "Claude Code, Codex and Muse access".into(),
                "ACTION",
            ),
            PaletteItem::Ssh(item) => item.display(),
            PaletteItem::Kb(item) => item.display(),
        }
    }
}
