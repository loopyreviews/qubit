//! Qubit top navigation bar:
//! macOS traffic lights + 3D Qubit orb & wordmark + Cluster Context & Namespace pills
//! + Command Palette search trigger + Light/Dark toggle + single Refresh/Syncing spinner icon.

use crate::workspace::{ActivePopover, Workspace};
use gpui::{
    Context, CursorStyle, Decorations, FontWeight, MouseButton, ResizeEdge, SharedString, Transformation, Window,
    WindowControlArea, div, prelude::*, radians,
};
use qubit_ui::{
    Mode, QubitTheme, Transition, alpha, qubit_icon, qubit_icon_button, qubit_kbd, qubit_kubernetes_logo, qubit_lockup,
    qubit_spinner, spx as px, tween, tween_from,
};

impl Workspace {
    pub(crate) fn render_topbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let csd = client_decorated(window);
        let ssh_mode = self.ssh_mode;
        let (ssh_unlocked, ssh_syncing) = {
            let s = self.ssh.read(cx);
            (s.is_unlocked(), s.syncing)
        };
        let mode_x = tween("mode-pill-x", if ssh_mode { 1.0 } else { 0.0 }, Transition::PANEL, window);
        // The bar's width in layout units (zoom scales those), less the window controls. As it
        // narrows, the search pill and the context pills give up width first; past that, pieces
        // go compact one at a time so nothing ever runs under its neighbour.
        let scale = f32::from(window.rem_size()) / 16.0;
        let controls = if cfg!(target_os = "macos") {
            78.0
        } else if cfg!(windows) {
            138.0 + 12.0
        } else if csd {
            96.0 + 12.0
        } else {
            24.0
        };
        let avail = (f32::from(window.viewport_size().width) - controls) / scale - 12.0;
        let icon_modes = avail < 960.0;
        let mark_only = avail < 860.0;
        let ns_icon = avail < 740.0;
        let palette_icon = avail < 660.0;
        let seg_w: [f32; 2] = if icon_modes { [34.0, 34.0] } else { [104.0, 66.0] };
        // The left group never shrinks past the sum of its pieces' smallest widths (the context
        // pills truncate down to theirs), so the search pill can't slide over them.
        let has_toggle = !ssh_mode || ssh_unlocked;
        let left_min = if has_toggle { 38.0 } else { 12.0 }
            + if mark_only { 37.0 } else { 97.0 }
            + 8.0
            + 4.0
            + seg_w[0]
            + seg_w[1]
            + if ssh_mode { 0.0 } else { 8.0 + 92.0 + 8.0 + if ns_icon { 54.0 } else { 78.0 } };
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
                    .left(px(2.0 + mode_x * seg_w[0]))
                    .w(px(seg_w[0] + (seg_w[1] - seg_w[0]) * mode_x))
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
                    .w(px(seg_w[i]))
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
                    .when(!icon_modes, |d| d.child(label))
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
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(46.0))
            // macOS: clearance for the traffic lights (fixed physical px). Windows draws its caption
            // buttons flush with the right edge instead.
            .pl(gpui::px(if cfg!(target_os = "macos") { 78.0 } else { 12.0 }))
            .pr(px(if cfg!(windows) { 0.0 } else if csd { 8.0 } else { 12.0 }))
            .bg(t.page)
            .gap(px(10.0))
            // The bar's empty space acts as the title bar: a double click zooms or minimizes the
            // window, whichever macOS is set to. The groups below occlude it, so double clicking a
            // control never does.
            // On Windows the same space is the caption: dragging moves the window and a double click
            // maximizes, natively.
            .child(
                div()
                    .id("topbar-titlebar")
                    .absolute()
                    .inset_0()
                    .when(cfg!(windows), |d| d.window_control_area(WindowControlArea::Drag))
                    .when(cfg!(target_os = "macos"), |d| {
                        d.on_mouse_down(MouseButton::Left, |e, window, _| {
                            if e.click_count == 2 {
                                window.titlebar_double_click();
                            }
                        })
                    })
                    // Linux without server decorations (GNOME on Wayland): the bar is the title
                    // bar. Drag moves, a double click maximizes, a right click opens the window menu.
                    .when(csd, |d| {
                        d.on_mouse_down(MouseButton::Left, |e, window, _| {
                            if e.click_count == 2 {
                                window.zoom_window();
                            } else {
                                window.start_window_move();
                            }
                        })
                        .on_mouse_down(MouseButton::Right, |e, window, _| window.show_window_menu(e.position))
                    }),
            )
            // Left group: Sidebar toggle + 3D Qubit Orb & Wordmark + Context & Namespace pills
            .child(
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(left_min))
                    // Without the toggle, the wordmark keeps clear of the traffic lights.
                    .when(ssh_mode && !ssh_unlocked, |d| d.pl(px(12.0)))
                    // Only where there's a sidebar to toggle: the locked vault (sign in, unlock) has none.
                    .when(!ssh_mode || ssh_unlocked, |d| {
                        d.child(qubit_icon_button("toggle-sidebar-btn", "layout-sidebar", &t).flex_shrink_0().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_open = !this.sidebar_open;
                                cx.notify();
                            }),
                        ))
                    })
                    // Qubit Script Brand Wordmark
                    .child(
                        div()
                            .id("brand-home")
                            .flex_shrink_0()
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
                            .child(div().pr(px(2.0)).child(if mark_only {
                                qubit_ui::qubit_mark(25.7 * 1.05, &t)
                            } else {
                                qubit_lockup(25.7, &t)
                            })),
                    )
                    .child(div().flex_shrink_0().child(mode_switch))
                    .when(ssh_mode, |d| {
                        d.child(self.ssh.update(cx, |s, cx| s.render_vault_pill(window, cx)))
                    })
                    // Cluster Context Switcher Pill
                    .when(!ssh_mode, |d| d.child(
                        div()
                            .id("ctx-picker-btn")
                            // In a narrow window (or zoomed in) the pills give up width, their
                            // names truncating, rather than running under the search pill.
                            .min_w(px(92.0))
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
                            .child(div().flex_shrink_0().size(px(6.5)).rounded(px(999.0)).bg(status_dot))
                            .child(
                                div()
                                    .min_w_0()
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
                                    .flex_shrink_0()
                                    .with_transformation(Transformation::rotate(radians(
                                        ctx_chev * std::f32::consts::PI,
                                    ))),
                            ),
                    ))
                    // Namespace Switcher Pill
                    .when(!ssh_mode, |d| d.child(
                        div()
                            .id("ns-picker-btn")
                            .when(!ns_icon, |d| d.min_w(px(78.0)))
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
                            .child(qubit_icon("folder", 12.5, t.muted).flex_shrink_0())
                            .when(!ns_icon, |d| d.child(
                                div()
                                    .min_w_0()
                                    .max_w(px(140.0))
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(if self.selected_namespace.is_some() {
                                        t.ink
                                    } else {
                                        t.ink_soft
                                    })
                                    .child(SharedString::from(ns_label)),
                            ))
                            .child(
                                qubit_icon("chevron-down", 12.0, t.muted)
                                    .flex_shrink_0()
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
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    // Gives up its width well before the context pills give up theirs.
                    .when(!palette_icon, |d| {
                        d.w(px(280.0)).min_w(px(92.0)).map(|mut d| {
                            d.style().flex_shrink = Some(40.0);
                            d
                        })
                    })
                    .when(palette_icon, |d| d.flex_shrink_0().justify_center())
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
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(qubit_icon("search", 13.0, t.muted).flex_shrink_0())
                            .when(!palette_icon, |d| d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child(if ssh_mode { "Connect to host or run action…" } else { "Jump to cluster, pod, or action…" }),
                            )),
                    )
                    .when(!palette_icon, |d| d.child(div().flex_shrink_0().child(qubit_kbd(qubit_ui::keys("⌘K", "Ctrl K"), &t)))),
            )
            // Right group: Restart to update (when one is staged) + Light/Dark icon + Refresh / Sync
            .child(
                div()
                    .occlude()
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
                            this.toggle_theme(cx);
                            let next = QubitTheme::of(cx).mode;
                            this.show_toast_keyed(
                                "theme",
                                format!("Switched to {} mode", if next == Mode::Dark { "Dark" } else { "Light" }),
                                cx,
                            );
                        })),
                    )
                    .child(
                        qubit_icon_button("settings-btn", "settings", &t)
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(None, window, cx))),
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
            .when(cfg!(windows), |d| d.child(caption_buttons(window, &t)))
            .when(csd, |d| d.child(linux_caption_buttons(window, &t)))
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
                            .map(|d| qubit_ui::qubit_menu_style(d, &t))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(qubit_ui::menu_scroll("ctx-scroll", 372.0, self.contexts.iter().enumerate().map(|(idx, ctx)| {
                                let selected = idx == active_idx;
                                let name = ctx.name.clone();
                                let dot = if ctx.is_demo {
                                    t.accent
                                } else if selected {
                                    t.ok
                                } else {
                                    alpha(t.muted, 0.5)
                                };
                                qubit_ui::menu_item(("ctx-opt", idx), None, name)
                                    .lead(div().size(px(7.0)).rounded(px(999.0)).bg(dot))
                                    .suffix(self.ka_context_row_lock(&ctx.name, &t))
                                    .checked(selected)
                                    .render(&t)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.popover = ActivePopover::None;
                                        this.switch_context(idx, cx);
                                    }))
                                    .into_any_element()
                            }), &t))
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
                            .map(|d| qubit_ui::qubit_menu_style(d, &t))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                qubit_ui::menu_item("ns-opt-all", None, "All namespaces")
                                    .checked(current_ns.is_none())
                                    .render(&t)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_namespace = None;
                                        this.popover = ActivePopover::None;
                                        cx.notify();
                                    })),
                            )
                            .child(qubit_ui::menu_separator(&t))
                            .child(qubit_ui::menu_scroll("ns-scroll", 340.0, namespaces.into_iter().enumerate().map(|(i, ns)| {
                                let selected = current_ns.as_deref() == Some(ns.as_str());
                                let ns_click = ns.clone();
                                qubit_ui::menu_item(("ns-opt", i), None, ns)
                                    .checked(selected)
                                    .render(&t)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_namespace = Some(ns_click.clone());
                                        this.popover = ActivePopover::None;
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }), &t)),
                    )
                    .into_any_element()
            }
        }
    }
}

/// Windows' minimize, maximize and close buttons, drawn in the app's bar (the native caption is
/// hidden): 46 px wide and flush with the window's top-right corner, as Windows 11 draws them.
/// Each is a window control area, so Windows handles the click (and Snap layouts on maximize).
fn caption_buttons(window: &Window, t: &QubitTheme) -> impl IntoElement {
    // Segoe MDL2 Assets (Windows 10 and later): ChromeMinimize, ChromeMaximize, ChromeRestore,
    // ChromeClose.
    let button = |id: &'static str, glyph: char, area: WindowControlArea, close: bool| {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.0))
            .h_full()
            .font_family("Segoe MDL2 Assets")
            .text_size(px(10.0))
            .text_color(t.ink_soft)
            .window_control_area(area)
            .when(close, |d| d.hover(|s| s.bg(gpui::rgb(0xc42b1c)).text_color(gpui::white())))
            .when(!close, |d| d.hover(|s| s.bg(alpha(t.ink, 0.08))))
            .child(glyph.to_string())
    };
    let max_glyph = if window.is_maximized() { '\u{E923}' } else { '\u{E922}' };
    div()
        .occlude()
        .flex()
        .h_full()
        .ml(px(6.0))
        .flex_shrink_0()
        .child(button("caption-min", '\u{E921}', WindowControlArea::Min, false))
        .child(button("caption-max", max_glyph, WindowControlArea::Max, false))
        .child(button("caption-close", '\u{E8BB}', WindowControlArea::Close, true))
}

/// Whether Qubit draws its own window frame: Linux, where the compositor declined to (GNOME on
/// Wayland). X11 window managers and KDE draw theirs.
pub(crate) fn client_decorated(window: &Window) -> bool {
    cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Client { .. })
}

/// Minimize, maximize and close for a client-decorated Linux window, as GNOME draws them: round,
/// on the right, a soft fill on hover.
fn linux_caption_buttons(window: &Window, t: &QubitTheme) -> impl IntoElement {
    let fill = alpha(t.ink, 0.07);
    let hover = alpha(t.ink, 0.14);
    let button = |id: &'static str| {
        div()
            .id(id)
            .size(px(24.0))
            .rounded(px(999.0))
            .bg(fill)
            .hover(|s| s.bg(hover))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .cursor_pointer()
    };
    let maximized = window.is_maximized();
    div()
        .occlude()
        .flex()
        .items_center()
        .gap(px(12.0))
        .ml(px(10.0))
        .flex_shrink_0()
        .child(
            button("caption-min")
                .on_click(|_, window, _| window.minimize_window())
                .child(div().w(px(8.0)).h(px(1.5)).mt(px(5.0)).rounded(px(1.0)).bg(t.ink_soft)),
        )
        .child(
            button("caption-max").on_click(|_, window, _| window.zoom_window()).child(
                div()
                    .size(px(if maximized { 7.0 } else { 8.0 }))
                    .rounded(px(1.5))
                    .border(px(1.4))
                    .border_color(t.ink_soft),
            ),
        )
        .child(button("caption-close").on_click(|_, window, _| window.remove_window()).child(qubit_icon("x", 11.0, t.ink_soft)))
}

/// Edges and corners that resize a client-decorated window, 6 px inside its frame.
pub(crate) fn linux_resize_handles(window: &Window) -> Option<impl IntoElement> {
    let tiling = match window.window_decorations() {
        Decorations::Client { tiling } if cfg!(target_os = "linux") => tiling,
        _ => return None,
    };
    if window.is_maximized() || window.is_fullscreen() {
        return None;
    }
    const E: f32 = 6.0;
    let handle = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .id(id)
            .absolute()
            .occlude()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
    };
    let mut layer = div().absolute().inset_0().size_full();
    if !tiling.top {
        layer = layer.child(handle("resize-t", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(px(E)).right(px(E)).h(px(E)));
    }
    if !tiling.bottom {
        layer = layer.child(handle("resize-b", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(px(E)).right(px(E)).h(px(E)));
    }
    if !tiling.left {
        layer = layer.child(handle("resize-l", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(px(E)).bottom(px(E)).w(px(E)));
    }
    if !tiling.right {
        layer = layer.child(handle("resize-r", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(px(E)).bottom(px(E)).w(px(E)));
    }
    if !tiling.top && !tiling.left {
        layer = layer.child(handle("resize-tl", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(px(E * 2.0)));
    }
    if !tiling.top && !tiling.right {
        layer = layer.child(handle("resize-tr", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(px(E * 2.0)));
    }
    if !tiling.bottom && !tiling.left {
        layer = layer.child(handle("resize-bl", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(px(E * 2.0)));
    }
    if !tiling.bottom && !tiling.right {
        layer = layer.child(handle("resize-br", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(px(E * 2.0)));
    }
    Some(layer)
}
