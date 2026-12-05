//! Qubit top navigation bar:
//! macOS traffic lights + 3D Qubit orb & wordmark + Cluster Context & Namespace pills
//! + Command Palette search trigger + Light/Dark toggle + single Refresh/Syncing spinner icon.

use crate::workspace::{ActivePopover, Workspace};
use gpui::{
    Context, FontWeight, MouseButton, SharedString, Transformation, Window, div, prelude::*,
    radians,
};
use qubit_ui::{
    Mode, QubitTheme, Transition, alpha, qubit_icon, qubit_icon_button, qubit_kbd, qubit_kubernetes_logo, qubit_lockup,
    qubit_spinner, spx as px, tween, tween_from,
};

impl Workspace {
    pub(crate) fn render_topbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let ssh_mode = self.ssh_mode;
        let (ssh_unlocked, ssh_syncing) = {
            let s = self.ssh.read(cx);
            (s.is_unlocked(), s.syncing)
        };
        let mode_x = tween("mode-pill-x", if ssh_mode { 1.0 } else { 0.0 }, Transition::PANEL, window);
        const SEG_W: [f32; 2] = [104.0, 66.0];
        let mode_switch = div()
            .relative()
            .flex()
            .items_center()
            .h(px(30.0))
            .p(px(2.0))
            .rounded(px(999.0))
            .bg(t.pill_secondary)
            .child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .left(px(2.0 + mode_x * SEG_W[0]))
                    .w(px(SEG_W[0] + (SEG_W[1] - SEG_W[0]) * mode_x))
                    .h(px(26.0))
                    .rounded(px(999.0))
                    // In dark mode the card colour is barely lighter than the track, so the
                    // selected segment gets a clearly lifted grey.
                    .bg(if t.is_dark() { qubit_ui::hex(0x34343a) } else { t.card }),
            )
            .children([(false, "Kubernetes", ""), (true, "SSH", "terminal")].into_iter().enumerate().map(|(i, (on, label, icon))| {
                let active = on == ssh_mode;
                div()
                    .id(("mode-seg", i))
                    .relative()
                    .w(px(SEG_W[i]))
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .rounded(px(999.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { t.ink } else { t.muted })
                    .on_click(cx.listener(move |this, _, window, cx| this.set_ssh_mode(on, window, cx)))
                    .map(|d| {
                        if on {
                            d.child(qubit_icon(icon, 12.5, if active { t.ink } else { t.muted }))
                        } else {
                            d.child(qubit_kubernetes_logo(14.0))
                        }
                    })
                    .child(label)
            }));
        let ctx_name = self.active_context_name();
        let ns_label = self
            .selected_namespace
            .clone()
            .unwrap_or_else(|| "All Namespaces".into());
        let is_ctx_open = self.popover == ActivePopover::ContextPicker;
        let is_ns_open = self.popover == ActivePopover::NamespacePicker;
        let ctx_chev = tween("ctx-chev", if is_ctx_open { 1.0 } else { 0.0 }, Transition::MICRO, window);
        let ns_chev = tween("ns-chev", if is_ns_open { 1.0 } else { 0.0 }, Transition::MICRO, window);

        let status_dot = if self.loading {
            t.accent
        } else if self.error.is_some() {
            t.err
        } else if self.snapshot.overview.is_demo {
            t.accent
        } else {
            t.ok
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(46.0))
            .pl(gpui::px(78.0)) // macOS transparent titlebar traffic lights clearance (fixed physical px)
            .pr(px(12.0))
            .bg(t.page)
            .gap(px(10.0))
            // Left group: Sidebar toggle + 3D Qubit Orb & Wordmark + Context & Namespace pills
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .child(
                        qubit_icon_button("toggle-sidebar-btn", "layout-sidebar", &t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_open = !this.sidebar_open;
                                cx.notify();
                            }),
                        ),
                    )
                    // Qubit Script Brand Wordmark
                    .child(
                        div()
                            .id("brand-home")
                            .flex()
                            .items_center()
                            .px(px(4.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.ssh_mode {
                                    this.ssh.update(cx, |s, cx| {
                                        if s.is_unlocked() {
                                            s.set_view(crate::ssh::SshView::Hosts, window, cx);
                                        }
                                    });
                                } else {
                                    this.select_kind(qubit_kube::ResourceKind::Overview, cx);
                                }
                            }))
                            // The wordmark at the size the 23px brand font drew it (glyph box 25.7px).
                            .child(div().pr(px(2.0)).child(qubit_lockup(25.7, &t))),
                    )
                    .child(mode_switch)
                    .when(ssh_mode, |d| {
                        d.child(self.ssh.update(cx, |s, cx| s.render_vault_pill(window, cx)))
                    })
                    // Cluster Context Switcher Pill
                    .when(!ssh_mode, |d| d.child(
                        div()
                            .id("ctx-picker-btn")
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .h(px(30.0))
                            .px(px(11.0))
                            .rounded(px(999.0))
                            .bg(if is_ctx_open {
                                t.pill_secondary_hover
                            } else {
                                t.pill_secondary
                            })
                            .cursor_pointer()
                            .hover(|s| s.bg(t.pill_secondary_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.popover = if this.popover == ActivePopover::ContextPicker {
                                    ActivePopover::None
                                } else {
                                    ActivePopover::ContextPicker
                                };
                                cx.notify();
                            }))
                            .child(div().size(px(6.5)).rounded(px(999.0)).bg(status_dot))
                            .child(
                                div()
                                    .max_w(px(170.0))
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(12.5))
                                    .text_color(t.ink)
                                    .child(SharedString::from(ctx_name)),
                            )
                            .children(self.ka_context_pill_lock(&t))
                            .child(
                                qubit_icon("chevron-down", 12.0, t.muted)
                                    .with_transformation(Transformation::rotate(radians(
                                        ctx_chev * std::f32::consts::PI,
                                    ))),
                            ),
                    ))
                    // Namespace Switcher Pill
                    .when(!ssh_mode, |d| d.child(
                        div()
                            .id("ns-picker-btn")
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(30.0))
                            .px(px(11.0))
                            .rounded(px(999.0))
                            .bg(if is_ns_open {
                                t.pill_secondary_hover
                            } else {
                                t.pill_secondary
                            })
                            .cursor_pointer()
                            .hover(|s| s.bg(t.pill_secondary_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.popover = if this.popover == ActivePopover::NamespacePicker {
                                    ActivePopover::None
                                } else {
                                    ActivePopover::NamespacePicker
                                };
                                cx.notify();
                            }))
                            .child(qubit_icon("folder", 12.5, t.muted))
                            .child(
                                div()
                                    .max_w(px(140.0))
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(if self.selected_namespace.is_some() {
                                        t.ink
                                    } else {
                                        t.ink_soft
                                    })
                                    .child(SharedString::from(ns_label)),
                            )
                            .child(
                                qubit_icon("chevron-down", 12.0, t.muted)
                                    .with_transformation(Transformation::rotate(radians(
                                        ns_chev * std::f32::consts::PI,
                                    ))),
                            ),
                    )),
            )
            // Center: Quick Command Palette Pill Trigger
            .child(
                div()
                    .id("cmd-palette-trigger")
                    .flex()
                    .items_center()
                    .justify_between()
                    .w(px(280.0))
                    .h(px(30.0))
                    .px(px(12.0))
                    .rounded(px(999.0))
                    .bg(t.pane)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.pill_secondary_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(qubit_icon("search", 13.0, t.muted))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child(if ssh_mode { "Connect to host or run action…" } else { "Jump to cluster, pod, or action…" }),
                            ),
                    )
                    .child(qubit_kbd("⌘K", &t)),
            )
            // Right group: Restart to update (when one is staged) + Light/Dark icon + Refresh / Sync
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .when(self.updater.ready_version().is_some(), |d| {
                        d.child(
                            div()
                                .id("restart-to-update")
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .h(px(28.0))
                                .px(px(11.0))
                                .mr(px(4.0))
                                .rounded(px(999.0))
                                .bg(t.accent)
                                .text_color(gpui::white())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.86))
                                .on_click(cx.listener(|this, _, window, cx| this.restart_to_update(window, cx)))
                                .child(qubit_icon("download", 13.0, gpui::white()))
                                .child("Restart to update"),
                        )
                    })
                    .when(!ssh_mode, |d| {
                        d.child(
                            qubit_icon_button("dock-btn", "terminal", &t)
                                .on_click(cx.listener(|this, _, window, cx| this.kc_toggle_dock(window, cx))),
                        )
                    })
                    .child(
                        qubit_icon_button("agents-btn", "robot", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.agents_open(crate::agents::Tab::Access, cx))),
                    )
                    .child(
                        qubit_icon_button(
                            "theme-toggle-btn",
                            if t.is_dark() { "sun" } else { "moon" },
                            &t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = match QubitTheme::of(cx).mode {
                                Mode::Light => Mode::Dark,
                                Mode::Dark => Mode::Light,
                            };
                            qubit_ui::set_mode(cx, next);
                            this.toast = Some(format!(
                                "Switched to {} mode",
                                if next == Mode::Dark { "Dark" } else { "Light" }
                            ));
                            cx.notify();
                        })),
                    )
                    .when(ssh_mode && ssh_unlocked, |d| {
                        d.child(
                            qubit_icon_button("ssh-lock-btn", "lock", &t).on_click(cx.listener(|this, _, _, cx| {
                                this.ssh.update(cx, |s, cx| s.lock(cx));
                            })),
                        )
                    })
                    .child(
                        div()
                            .id("refresh-sync-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(30.0))
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(t.pill_secondary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.ssh_mode {
                                    this.ssh.update(cx, |s, cx| s.sync_now(true, cx));
                                } else {
                                    this.refresh_cluster(cx);
                                }
                            }))
                            .child(if (!ssh_mode && self.loading) || (ssh_mode && ssh_syncing) {
                                qubit_spinner(15.0, t.accent, window, cx)
                            } else {
                                qubit_icon("refresh", 15.0, t.ink_soft)
                            }),
                    ),
            )
    }

    /// Floating dropdown popover for Context Picker or Namespace Picker with pure fade-in at final position.
    pub(crate) fn render_popovers(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        match self.popover {
            ActivePopover::None => div().into_any_element(),
            ActivePopover::GroupByPicker => {
                self.render_group_by_popover(window, cx).into_any_element()
            }
            ActivePopover::InspectorActions => {
                self.render_inspector_actions_popover(window, cx).into_any_element()
            }
            ActivePopover::RowContextMenu => {
                self.render_row_context_menu(window, cx).into_any_element()
            }
            ActivePopover::ContextPicker => {
                let p = tween_from("ctx-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
                let active_idx = self.active_context_idx;
                div()
                    .id("popover-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.popover = ActivePopover::None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.popover = ActivePopover::None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("context-popover")
                            .absolute()
                            .top(px(48.0))
                            .left(px(164.0))
                            .opacity(p)
                            .w(px(340.0))
                            .max_h(px(440.0))
                            .bg(t.popover)
                            .border_1()
                            .border_color(t.rule)
                            .rounded(t.pane_radius)
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .overflow_y_scroll()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .children(self.contexts.iter().enumerate().map(|(idx, ctx)| {
                                let selected = idx == active_idx;
                                let name = ctx.name.clone();
                                let server = if ctx.server.is_empty() {
                                    ctx.cluster.clone()
                                } else {
                                    ctx.server.clone()
                                };
                                let dot = if ctx.is_demo {
                                    t.accent
                                } else if selected {
                                    t.ok
                                } else {
                                    alpha(t.muted, 0.5)
                                };
                                div()
                                    .id(("ctx-opt", idx))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(9.0))
                                    .bg(if selected { t.pane } else { gpui::transparent_black() })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.popover = ActivePopover::None;
                                        this.switch_context(idx, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(div().size(px(7.0)).rounded(px(999.0)).bg(dot).flex_shrink_0())
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.ink)
                                                            .truncate()
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(t.muted)
                                                            .truncate()
                                                            .child(server),
                                                    ),
                                            ),
                                    )
                                    .children(self.ka_context_row_lock(&ctx.name, &t))
                                    .when(selected, |d| d.child(qubit_icon("check", 13.0, t.ink)))
                            }))
                            // Read-only switches (views/ka)
                            .child(self.render_ka_read_only_toggles(window, cx)),
                    )
                    .into_any_element()
            }
            ActivePopover::NamespacePicker => {
                let p = tween_from("ns-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
                let current_ns = self.selected_namespace.clone();
                let namespaces = self.snapshot.namespaces.clone();
                div()
                    .id("ns-popover-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.popover = ActivePopover::None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.popover = ActivePopover::None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("ns-popover")
                            .absolute()
                            .top(px(48.0))
                            .left(px(330.0))
                            .opacity(p)
                            .w(px(240.0))
                            .max_h(px(400.0))
                            .bg(t.popover)
                            .border_1()
                            .border_color(t.rule)
                            .rounded(t.pane_radius)
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .overflow_y_scroll()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .id("ns-opt-all")
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(6.5))
                                    .rounded(px(9.0))
                                    .bg(if current_ns.is_none() {
                                        t.pane
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_namespace = None;
                                        this.popover = ActivePopover::None;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.ink)
                                            .child("All Namespaces"),
                                    )
                                    .when(current_ns.is_none(), |d| d.child(qubit_icon("check", 13.0, t.ink))),
                            )
                            .children(namespaces.into_iter().enumerate().map(|(i, ns)| {
                                let selected = current_ns.as_deref() == Some(ns.as_str());
                                let ns_click = ns.clone();
                                div()
                                    .id(("ns-opt", i))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(6.5))
                                    .rounded(px(9.0))
                                    .bg(if selected { t.pane } else { gpui::transparent_black() })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_namespace = Some(ns_click.clone());
                                        this.popover = ActivePopover::None;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(t.ink)
                                            .truncate()
                                            .child(ns),
                                    )
                                    .when(selected, |d| d.child(qubit_icon("check", 13.0, t.ink)))
                            })),
                    )
                    .into_any_element()
            }
        }
    }
}
