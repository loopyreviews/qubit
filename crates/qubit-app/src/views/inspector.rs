//! Right Bento Inspector Pane (`14px` rounded, `500px` wide) styled 1:1 after Qubit design system:
//! - Segmented pill tabs: Overview | YAML | Logs | Exec | Instances | Events
//! - Live Scale (`-` / `+`), Rollout Restart, Copy YAML, Base64 Secret Reveal, and Delete controls
//! - Deep Obsidian Code/Logs/Exec panels (`#111310`) with Qubit exact `--code-*` syntax colors

use crate::workspace::{ActivePopover, ExecStatus, InspectorTab, Workspace};
use gpui::{
    ClipboardItem, Context, Focusable, FontWeight, MouseButton, ScrollWheelEvent, SharedString,
    Window, div, prelude::*,
};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    FONT_MONO, FONT_SANS, QubitTheme, Transition, alpha, log_document_highlights, qubit_card,
    qubit_code_block, qubit_glyph, qubit_icon, qubit_icon_button, qubit_obsidian_pane, qubit_obsidian_pill,
    qubit_pane, qubit_pill_secondary, qubit_status_pill, qubit_tag_pill,
    selectable_highlighted_text, selectable_text, spx as px, status_color, tween, tween_from,
    yaml_document_highlights,
};

impl Workspace {
    pub(crate) fn render_inspector(
        &self,
        row: &ResourceRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let tab = self.inspector_tab;
        let show_logs = row.kind.supports_logs();
        let show_exec = row.kind.supports_exec();
        let show_crd = row.crd_meta.is_some();
        let actions_open = self.popover == ActivePopover::InspectorActions;

        // Build visible segmented tabs with exact centered widths for zero-lag sliding indicator
        let mut tabs: Vec<(InspectorTab, &'static str, &'static str, f32)> = vec![
            (InspectorTab::Overview, "tab-overview", "Overview", 78.0),
            (InspectorTab::Yaml, "tab-yaml", "YAML", 56.0),
        ];
        if show_logs {
            tabs.push((InspectorTab::Logs, "tab-logs", "Logs", 54.0));
        }
        if show_exec {
            tabs.push((InspectorTab::Exec, "tab-exec", "Exec", 54.0));
        }
        if show_crd {
            tabs.push((InspectorTab::CrdInstances, "tab-crd", "Instances", 82.0));
        }
        tabs.push((InspectorTab::Events, "tab-events", "Events", 64.0));

        const TAB_GAP: f32 = 4.0;
        let mut target_x = 0.0f32;
        let mut target_w = tabs[0].3;
        let mut cursor_x = 0.0f32;
        for &(t_kind, _, _, w) in &tabs {
            if t_kind == tab {
                target_x = cursor_x;
                target_w = w;
                break;
            }
            cursor_x += w + TAB_GAP;
        }
        let pill_x = tween("insp-tab-x", target_x, Transition::PANEL, window);
        let pill_w = tween("insp-tab-w", target_w, Transition::PANEL, window);
        let body_op = tween_from(
            ("insp-tab-body", tab as usize),
            0.0,
            1.0,
            Transition::MICRO,
            window,
        );

        qubit_pane(&t)
            .w_full()
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            // Compact Inspector Header (single title row + inline namespace + status/actions/close + segmented tabs)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(30.0))
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(qubit_glyph(row.kind.icon(), 16.0, t.muted))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(15.5))
                                            .text_color(t.ink)
                                            .truncate()
                                            .child(selectable_text(
                                                format!("insp-title-{}", row.uid),
                                                SharedString::from(row.name.clone()),
                                                alpha(t.accent, 0.28),
                                            )),
                                    )
                                    .when_some(row.namespace.clone(), |d, ns| {
                                        d.child(qubit_tag_pill(ns, &t))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_shrink_0()
                                    .child(qubit_status_pill(
                                        row.status.clone(),
                                        status_color(&row.status, &t),
                                        &t,
                                    ))
                                    .child(
                                        qubit_icon_button("inspector-actions-btn", "dots", &t)
                                            .when(actions_open, |d| d.bg(t.pill_secondary))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.popover = if this.popover
                                                    == ActivePopover::InspectorActions
                                                {
                                                    ActivePopover::None
                                                } else {
                                                    ActivePopover::InspectorActions
                                                };
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        qubit_icon_button("close-inspector-btn", "x", &t).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.popover = ActivePopover::None;
                                                this.close_inspector(cx);
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    // Animated Segmented Pill Tabs with sliding active pill indicator
                    .child(
                        div()
                            .p(px(3.0))
                            .rounded(px(999.0))
                            .bg(t.pill_secondary)
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(TAB_GAP))
                                    // Smoothly sliding & width-morphing active tab pill
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(pill_x))
                                            .top_0()
                                            .w(px(pill_w))
                                            .h(px(28.0))
                                            .rounded(px(999.0))
                                            .bg(t.card),
                                    )
                                    .children(tabs.into_iter().map(|(t_kind, id, label, w)| {
                                        let active = tab == t_kind;
                                        let hover_fg = t.ink;
                                        div()
                                            .id(id)
                                            .relative()
                                            .w(px(w))
                                            .h(px(28.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(999.0))
                                            .font_family(FONT_SANS)
                                            .text_size(px(12.5))
                                            .font_weight(if active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if active { t.ink } else { t.muted })
                                            .cursor_pointer()
                                            .hover(move |s| s.text_color(hover_fg))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.set_inspector_tab(t_kind, window, cx);
                                            }))
                                            .child(label)
                                    })),
                            ),
                    ),
            )
            // Inspector Tab Body (subtle fade-in at final position when switching tabs)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .opacity(body_op)
                    .child(match tab {
                        InspectorTab::Overview => {
                            self.render_inspector_overview(row, cx).into_any_element()
                        }
                        InspectorTab::Yaml => {
                            self.render_inspector_yaml(row, cx).into_any_element()
                        }
                        InspectorTab::Logs => {
                            self.render_inspector_logs(row, window, cx).into_any_element()
                        }
                        InspectorTab::Exec => {
                            self.render_inspector_exec(row, window, cx).into_any_element()
                        }
                        InspectorTab::CrdInstances => {
                            self.render_inspector_crd_instances(row, cx).into_any_element()
                        }
                        InspectorTab::Events => {
                            self.render_inspector_events(row, cx).into_any_element()
                        }
                    }),
            )
    }

    /// Floating multi-row Actions popover for the currently inspected resource (pure fade-in).
    pub(crate) fn render_inspector_actions_popover(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(row) = self.selected_resource().cloned() else {
            return div().into_any_element();
        };
        let t = QubitTheme::of(cx);
        let p = tween_from("insp-act-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
        let row_kind = row.kind;
        let row_name = row.name.clone();
        let row_ns = row.namespace.clone();
        let desired_replicas = row.replicas_desired;
        let yaml_for_copy = row.to_yaml(self.strip_managed_fields);
        let kubectl_cmd = match &row_ns {
            Some(ns) => format!(
                "kubectl get {} {} -n {} -o yaml",
                row_kind.kubectl_name(),
                row_name,
                ns
            ),
            None => format!(
                "kubectl get {} {} -o yaml",
                row_kind.kubectl_name(),
                row_name
            ),
        };
        let can_delete = matches!(
            row_kind,
            ResourceKind::Pods
                | ResourceKind::Deployments
                | ResourceKind::StatefulSets
                | ResourceKind::DaemonSets
                | ResourceKind::ReplicaSets
                | ResourceKind::Services
                | ResourceKind::Ingresses
                | ResourceKind::ConfigMaps
                | ResourceKind::Secrets
                | ResourceKind::Jobs
                | ResourceKind::CronJobs
                | ResourceKind::Pvcs
        );

        let name_copy = row_name.clone();
        let cmd_copy = kubectl_cmd;

        div()
            .id("insp-actions-backdrop")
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
                    .id("insp-actions-popover")
                    .absolute()
                    .top(px(94.0))
                    .right(px(20.0))
                    .opacity(p)
                    .w(px(236.0))
                    .bg(t.popover)
                    .border_1()
                    .border_color(t.rule)
                    .rounded(t.pane_radius)
                    .p(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Pod / workload quick views
                    .when(row_kind.supports_logs(), |d| {
                        d.child(
                            action_menu_row("act-open-logs", "file-text", "View Logs", false, &t)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.popover = ActivePopover::None;
                                    this.set_inspector_tab(InspectorTab::Logs, window, cx);
                                })),
                        )
                    })
                    .when(row_kind.supports_exec(), |d| {
                        d.child(
                            action_menu_row("act-open-exec", "terminal", "Exec Shell", false, &t)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.popover = ActivePopover::None;
                                    this.set_inspector_tab(InspectorTab::Exec, window, cx);
                                })),
                        )
                    })
                    // Workload Scale row
                    .when(row_kind.supports_scale(), |d| {
                        let cur = desired_replicas.unwrap_or(1);
                        let ns_dec = row_ns.clone().unwrap_or_else(|| "default".into());
                        let name_dec = row_name.clone();
                        let ns_inc = row_ns.clone().unwrap_or_else(|| "default".into());
                        let name_inc = row_name.clone();
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(32.0))
                                .px(px(10.0))
                                .rounded(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(9.0))
                                        .child(qubit_icon("layers", 14.0, t.muted))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .text_color(t.ink)
                                                .child("Replicas"),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .id("scale-dec-btn")
                                                .size(px(22.0))
                                                .rounded(px(999.0))
                                                .bg(t.pill_secondary)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(t.pill_secondary_hover))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.trigger_scale(
                                                        row_kind,
                                                        ns_dec.clone(),
                                                        name_dec.clone(),
                                                        (cur - 1).max(0),
                                                        cx,
                                                    );
                                                }))
                                                .child(qubit_icon("minus", 11.0, t.ink)),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.ink)
                                                .w(px(22.0))
                                                .flex()
                                                .justify_center()
                                                .child(cur.to_string()),
                                        )
                                        .child(
                                            div()
                                                .id("scale-inc-btn")
                                                .size(px(22.0))
                                                .rounded(px(999.0))
                                                .bg(t.pill_secondary)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(t.pill_secondary_hover))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.trigger_scale(
                                                        row_kind,
                                                        ns_inc.clone(),
                                                        name_inc.clone(),
                                                        cur + 1,
                                                        cx,
                                                    );
                                                }))
                                                .child(qubit_icon("plus", 11.0, t.ink)),
                                        ),
                                ),
                        )
                    })
                    // Rollout Restart row
                    .when(row_kind.supports_restart(), |d| {
                        let ns_r = row_ns.clone().unwrap_or_else(|| "default".into());
                        let name_r = row_name.clone();
                        d.child(
                            action_menu_row(
                                "rollout-restart-btn",
                                "rotate-clockwise-2",
                                "Rollout Restart",
                                false,
                                &t,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.popover = ActivePopover::None;
                                this.trigger_restart(row_kind, ns_r.clone(), name_r.clone(), cx);
                            })),
                        )
                    })
                    // Copy utilities
                    .child(
                        action_menu_row("act-copy-name", "copy", "Copy Name", false, &t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                                this.popover = ActivePopover::None;
                                this.toast = Some("Copied resource name".into());
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        action_menu_row("act-copy-yaml", "file-code", "Copy YAML", false, &t)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    yaml_for_copy.clone(),
                                ));
                                this.popover = ActivePopover::None;
                                this.toast = Some("Copied YAML".into());
                                cx.notify();
                            })),
                    )
                    .child(
                        action_menu_row(
                            "act-copy-kubectl",
                            "command",
                            "Copy kubectl Command",
                            false,
                            &t,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd_copy.clone()));
                            this.popover = ActivePopover::None;
                            this.toast = Some("Copied kubectl command".into());
                            cx.notify();
                        })),
                    )
                    // Destructive Delete row
                    .when(can_delete, |d| {
                        let ns_del = row_ns.clone();
                        let name_del = row_name.clone();
                        d.child(div().h(px(1.0)).mx(px(6.0)).my(px(3.0)).bg(t.rule))
                            .child(
                                action_menu_row("delete-res-btn", "trash", "Delete", true, &t)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.popover = ActivePopover::None;
                                        this.trigger_delete(
                                            row_kind,
                                            ns_del.clone(),
                                            name_del.clone(),
                                            cx,
                                        );
                                    })),
                            )
                    }),
            )
            .into_any_element()
    }

    fn render_inspector_overview(
        &self,
        row: &ResourceRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let reveal_secrets = self.reveal_secrets;
        let usage = self.usage_for(row);
        let extras = usage.and_then(|u| super::usage::pod_extras(u, &t));

        div()
            .id("insp-overview-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Live CPU / Disk / Memory Usage Card (Pods & Nodes)
            .when_some(row.usage, |d, u| {
                let fmt_cpu = |cores: f32| {
                    if cores <= 0.0001 {
                        "0m".to_string()
                    } else if cores < 1.0 {
                        format!("{:.0}m", cores * 1000.0)
                    } else {
                        format!("{:.2} cores", cores)
                    }
                };
                let fmt_gib = |gib: f32| {
                    if gib <= 0.0001 {
                        "0 MiB".to_string()
                    } else if gib < 1.0 {
                        format!("{:.1} MiB", gib * 1024.0)
                    } else {
                        format!("{:.2} GiB", gib)
                    }
                };
                let fmt_pct = |p: f32| {
                    if p <= 0.001 {
                        "0%".to_string()
                    } else if p < 0.1 {
                        "<1%".to_string()
                    } else if p < 1.0 {
                        format!("{:.1}%", p)
                    } else {
                        format!("{:.0}%", p)
                    }
                };
                let meter_row = |label: &'static str, raw: String, pct: f32, col: gpui::Hsla| {
                    let bar_col = if pct >= 88.0 { t.err } else { col };
                    let ratio = if pct <= 0.001 {
                        0.0
                    } else {
                        (pct / 100.0).clamp(0.03, 1.0)
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(t.muted)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(12.0))
                                        .child(div().text_color(t.ink).child(raw))
                                        .child(div().text_color(t.muted).child(fmt_pct(pct))),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(4.5))
                                .rounded(px(999.0))
                                .bg(t.pill_secondary)
                                .overflow_hidden()
                                .when(ratio > 0.0, |b| {
                                    b.child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(ratio))
                                            .rounded(px(999.0))
                                            .bg(bar_col),
                                    )
                                }),
                        )
                };
                d.child(
                    qubit_card(&t)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(9.0))
                        .child(section_title("Usage", &t))
                        .child(meter_row("CPU", fmt_cpu(u.cpu_cores), u.cpu_pct, t.blue))
                        .child(meter_row("Disk", fmt_gib(u.disk_gib), u.disk_pct, t.amber))
                        .child(meter_row("Memory", fmt_gib(u.mem_gib), u.mem_pct, t.accent)),
                )
            })
            // Network and volume fill, beside the pod's own usage.
            .when_some(extras, |d, e| d.child(e))
            // Summary Metadata Card
            .child(
                qubit_card(&t)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(section_title("Metadata", &t))
                    .child(kv_row("Name", &row.name, true, &t))
                    .when_some(row.namespace.as_deref(), |d, ns| {
                        d.child(kv_row("Namespace", ns, true, &t))
                    })
                    .child(kv_row("Age", &row.age, true, &t))
                    .child(kv_row("UID", &row.uid, true, &t))
                    .when_some(row.owner.as_deref(), |d, o| {
                        d.child(kv_row("Controlled By", o, true, &t))
                    })
                    .when_some(row.event_message.as_deref(), |d, msg| {
                        d.child(kv_row("Message", msg, false, &t))
                    }),
            )
            // Containers Card (Pods / Deployments)
            .when(!row.containers.is_empty(), |d| {
                d.child(
                    qubit_card(&t)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(section_title(&format!("Containers ({})", row.containers.len()), &t))
                                .when(row.kind == ResourceKind::Pods, |d| d.child(self.usage_range_switch(&t, cx))),
                        )
                        .children(row.containers.iter().enumerate().map(|(i, c)| {
                            let live = usage.and_then(|u| u.containers.iter().find(|x| x.name == c.name)).cloned();
                            let c_name_logs = c.name.clone();
                            let c_name_exec = c.name.clone();
                            let is_pod = row.kind == ResourceKind::Pods;
                            div()
                                .id(("ctr-card", i))
                                .p(px(10.0))
                                .rounded(px(9.0))
                                .bg(t.pane)
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(7.0))
                                                .child(
                                                    div()
                                                        .size(px(7.0))
                                                        .rounded(px(999.0))
                                                        .bg(if c.ready { t.ok } else { t.warn }),
                                                )
                                                .child(
                                                    div()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_size(px(13.0))
                                                        .text_color(t.ink)
                                                        .child(selectable_text(
                                                            format!("ctr-name-{}-{i}", row.uid),
                                                            c.name.clone(),
                                                            alpha(t.accent, 0.28),
                                                        )),
                                                ),
                                        )
                                        .child(qubit_status_pill(
                                            if c.restarts > 0 {
                                                format!("{} · {} restarts", c.state, c.restarts)
                                            } else {
                                                c.state.clone()
                                            },
                                            status_color(&c.state, &t),
                                            &t,
                                        )),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(t.muted)
                                        .child(selectable_text(
                                            format!("ctr-img-{}-{i}", row.uid),
                                            c.image.clone(),
                                            alpha(t.accent, 0.28),
                                        )),
                                )
                                .when_some(live.as_ref(), |d, u| d.child(super::usage::container_usage(c, u, row, &t)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        // With live usage the bars below carry request and limit.
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap(px(4.0))
                                                .when(live.is_none(), |d| {
                                                    d.child(qubit_tag_pill(format!("CPU {}/{}", c.cpu_req, c.cpu_lim), &t))
                                                        .child(qubit_tag_pill(format!("MEM {}/{}", c.mem_req, c.mem_lim), &t))
                                                }),
                                        )
                                        .when(is_pod, |act| {
                                            act.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(
                                                        qubit_pill_secondary(
                                                            ("ctr-logs", i),
                                                            "Logs",
                                                            &t,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.active_container =
                                                                    Some(c_name_logs.clone());
                                                                this.set_inspector_tab(
                                                                    InspectorTab::Logs,
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        qubit_pill_secondary(
                                                            ("ctr-exec", i),
                                                            "Shell",
                                                            &t,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.active_container =
                                                                    Some(c_name_exec.clone());
                                                                this.set_inspector_tab(
                                                                    InspectorTab::Exec,
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                    ),
                                            )
                                        }),
                                )
                        })),
                )
            })
            // Conditions Card
            .when(!row.conditions.is_empty(), |d| {
                d.child(
                    qubit_card(&t)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(section_title("Conditions", &t))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(row.conditions.iter().map(|c| {
                                    // A "True" Pressure/Error/Warning condition is bad news; values
                                    // other than True/False (Argo's Synced, Degraded…) use their colour.
                                    let bad_when_true = c.type_.contains("Pressure")
                                        || c.type_.ends_with("Error")
                                        || c.type_.ends_with("Warning");
                                    let color = match c.status.as_str() {
                                        "True" if bad_when_true => t.warn,
                                        "True" => t.ok,
                                        "False" if bad_when_true => t.ok,
                                        "False" => t.warn,
                                        other => status_color(other, &t),
                                    };
                                    qubit_status_pill(format!("{}={}", c.type_, c.status), color, &t)
                                })),
                        ),
                )
            })
            // ConfigMap / Secret Data Card (with 1-click Base64 Reveal toggle for Secrets!)
            .when(!row.kv_data.is_empty(), |d| {
                d.child(
                    qubit_card(&t)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(section_title(
                                    &format!("Data ({} keys)", row.kv_data.len()),
                                    &t,
                                ))
                                .when(row.is_secret, |btn| {
                                    btn.child(
                                        qubit_pill_secondary(
                                            "reveal-secret-btn",
                                            if reveal_secrets { "Mask Values" } else { "Reveal Base64" },
                                            &t,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reveal_secrets = !this.reveal_secrets;
                                            cx.notify();
                                        })),
                                    )
                                }),
                        )
                        .children(row.kv_data.iter().enumerate().map(|(i, (k, v))| {
                            let display_val = if row.is_secret && !reveal_secrets {
                                "••••••••••••••••••••".to_string()
                            } else {
                                v.clone()
                            };
                            let val_cp = v.clone();
                            let k_cp = k.clone();
                            div()
                                .id(("kv-item", i))
                                .p(px(9.0))
                                .rounded(px(8.0))
                                .bg(t.pane)
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(t.hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(val_cp.clone()));
                                    this.toast = Some(format!("Copied value for `{k_cp}`"));
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.muted)
                                        .child(selectable_text(
                                            format!("kv-k-{}-{i}", row.uid),
                                            k.clone(),
                                            alpha(t.accent, 0.28),
                                        )),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.5))
                                        .text_color(t.ink)
                                        .child(selectable_text(
                                            format!("kv-v-{}-{i}", row.uid),
                                            display_val,
                                            alpha(t.accent, 0.28),
                                        )),
                                )
                        })),
                )
            })
            // Labels Card (Qubit outline tag pills!)
            .when(!row.labels.is_empty(), |d| {
                d.child(
                    qubit_card(&t)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(section_title(&format!("Labels ({})", row.labels.len()), &t))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.0))
                                .children(row.labels.iter().enumerate().map(|(li, (k, v))| {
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
                                        .child(selectable_text(
                                            format!("lbl-{}-{li}", row.uid),
                                            format!("{k}={v}"),
                                            alpha(t.accent, 0.28),
                                        ))
                                })),
                        ),
                )
            })
    }

    fn render_inspector_yaml(&self, row: &ResourceRow, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let yaml = row.to_yaml(self.strip_managed_fields);
        let yaml_for_copy = yaml.clone();
        let lines: Vec<String> = yaml.lines().map(String::from).collect();

        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .mx(px(10.0))
                    .mt(px(10.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(999.0))
                    .bg(t.obsidian_code)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        qubit_obsidian_pill(
                            "toggle-managed-fields",
                            if self.strip_managed_fields { "Clean" } else { "Full" },
                            self.strip_managed_fields,
                            &t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.strip_managed_fields = !this.strip_managed_fields;
                            cx.notify();
                        })),
                    )
                    .child(
                        qubit_obsidian_pill("copy-yaml-btn", "Copy", false, &t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    yaml_for_copy.clone(),
                                ));
                                this.toast = Some("Copied YAML".into());
                                cx.notify();
                            }),
                        ),
                    ),
            )
            // Scrollable drag-selectable syntax-highlighted YAML document
            .child({
                let capped: Vec<String> = lines.into_iter().take(1200).collect();
                let line_nums: String = (1..=capped.len())
                    .map(|n| format!("{n:>4}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let (yaml_doc, yaml_hl) = yaml_document_highlights(&capped, &t);
                let obs_sel_bg = alpha(t.accent, 0.38);
                div()
                    .id("yaml-scroll")
                    .flex_1()
                    .overflow_scroll()
                    .p(px(12.0))
                    .font_family(FONT_MONO)
                    .text_size(px(11.5))
                    .line_height(px(18.0))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w(px(34.0))
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_color(alpha(t.obsidian_muted, 0.55))
                                    .child(line_nums),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .text_color(t.obsidian_ink)
                                    .child(selectable_highlighted_text(
                                        format!("yaml-doc-{}", row.uid),
                                        yaml_doc,
                                        yaml_hl,
                                        obs_sel_bg,
                                    )),
                            ),
                    )
            })
    }

    fn render_container_tabs(
        &self,
        row: &ResourceRow,
        scope: &'static str,
        restart_logs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        if row.containers.is_empty() {
            return div().into_any_element();
        }
        const CTR_GAP: f32 = 2.0;
        const CTR_H: f32 = 24.0;

        let items: Vec<(String, f32)> = row
            .containers
            .iter()
            .map(|c| {
                let w = ((c.name.len() as f32) * 6.4 + 18.0).clamp(38.0, 148.0);
                (c.name.clone(), w)
            })
            .collect();

        let active_idx = items
            .iter()
            .position(|(name, _)| self.active_container.as_deref() == Some(name.as_str()))
            .unwrap_or(0);

        let mut target_x = 0.0f32;
        let mut target_w = items[0].1;
        let mut cursor_x = 0.0f32;
        for (i, (_, w)) in items.iter().enumerate() {
            if i == active_idx {
                target_x = cursor_x;
                target_w = *w;
                break;
            }
            cursor_x += *w + CTR_GAP;
        }

        let pill_x = tween((scope, 0usize), target_x, Transition::PANEL, window);
        let pill_w = tween((scope, 1usize), target_w, Transition::PANEL, window);

        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(CTR_GAP))
            .flex_shrink_0()
            // Smoothly sliding active container pill
            .child(
                div()
                    .absolute()
                    .left(px(pill_x))
                    .top_0()
                    .w(px(pill_w))
                    .h(px(CTR_H))
                    .rounded(px(999.0))
                    .bg(t.obsidian_ink),
            )
            .children(items.into_iter().enumerate().map(|(i, (cname, w))| {
                let selected = i == active_idx;
                let click_name = cname.clone();
                let fg = if selected {
                    t.obsidian
                } else {
                    alpha(t.obsidian_ink, 0.72)
                };
                let hover_fg = if selected { t.obsidian } else { t.obsidian_ink };
                div()
                    .id((scope, i + 10))
                    .relative()
                    .w(px(w))
                    .h(px(CTR_H))
                    .px(px(7.0))
                    .rounded(px(999.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(FONT_SANS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(hover_fg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active_container = Some(click_name.clone());
                        this.log_previous = false;
                        if restart_logs {
                            this.start_log_stream(cx);
                        } else if this.inspector_tab == InspectorTab::Exec {
                            this.start_exec_session(window, cx);
                        } else {
                            cx.notify();
                        }
                    }))
                    .child(div().truncate().child(cname))
            }))
            .into_any_element()
    }

    fn render_inspector_logs(
        &self,
        row: &ResourceRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let filter = self.log_filter_query.to_ascii_lowercase();
        let filtered_logs: Vec<String> = self
            .log_lines
            .iter()
            .filter(|l| filter.is_empty() || l.to_ascii_lowercase().contains(&filter))
            .cloned()
            .collect();
        let logs_copy = filtered_logs.join("\n");
        let search_p = tween(
            "log-search-exp",
            if self.log_search_open { 1.0 } else { 0.0 },
            Transition::PANEL,
            window,
        );
        let active_ctr_restarts = row
            .containers
            .iter()
            .find(|c| self.active_container.as_deref() == Some(c.name.as_str()))
            .or_else(|| row.containers.first())
            .map(|c| c.restarts)
            .unwrap_or(0);
        let obs_sel_bg = alpha(t.accent, 0.38);

        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            // Single consolidated floating top pill bar (snug container tabs + expandable search + icon toggles)
            .child(
                div()
                    .mx(px(10.0))
                    .mt(px(10.0))
                    .p(px(3.0))
                    .rounded(px(999.0))
                    .bg(t.obsidian_code)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .overflow_hidden()
                    // Left: snug sliding container switcher tabs
                    .child(self.render_container_tabs(row, "log-ctr-bar", true, window, cx))
                    // Right: expandable search icon + compact stream action icons
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .flex_shrink_0()
                            // Expandable inline search bar
                            .child(
                                div()
                                    .h(px(24.0))
                                    .rounded(px(999.0))
                                    .bg(alpha(t.obsidian_ink, 0.11 * search_p))
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .id("log-search-btn")
                                            .size(px(24.0))
                                            .rounded(px(999.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(alpha(t.obsidian_ink, 0.12)))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.log_search_open = true;
                                                window.focus(
                                                    &this.log_filter_input.read(cx).focus_handle(cx),
                                                );
                                                cx.notify();
                                            }))
                                            .child(qubit_icon(
                                                "search",
                                                12.5,
                                                if self.log_search_open
                                                    || !self.log_filter_query.is_empty()
                                                {
                                                    t.obsidian_ink
                                                } else {
                                                    alpha(t.obsidian_ink, 0.65)
                                                },
                                            )),
                                    )
                                    .when(search_p > 0.02, |d| {
                                        d.child(
                                            div()
                                                .w(px(154.0 * search_p))
                                                .h(px(24.0))
                                                .pr(px(3.0))
                                                .overflow_hidden()
                                                .opacity(search_p)
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child(self.log_filter_input.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .id("log-search-close")
                                                        .size(px(18.0))
                                                        .rounded(px(999.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(|s| {
                                                            s.bg(alpha(t.obsidian_ink, 0.14))
                                                        })
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.log_search_open = false;
                                                                this.log_filter_query.clear();
                                                                this.log_filter_input.update(
                                                                    cx,
                                                                    |i, cx| i.clear(cx),
                                                                );
                                                                window.focus(&this.focus_handle);
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(qubit_icon(
                                                            "x",
                                                            10.5,
                                                            t.obsidian_muted,
                                                        )),
                                                ),
                                        )
                                    }),
                            )
                            // Sticky-to-bottom follow toggle icon (does NOT restart the stream!)
                            .child(
                                obsidian_bar_icon_btn(
                                    "log-follow",
                                    "arrow-down",
                                    self.log_follow,
                                    &t,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.log_follow = !this.log_follow;
                                    if this.log_follow {
                                        this.log_scroll.scroll_to_bottom();
                                    }
                                    cx.notify();
                                })),
                            )
                            // Timestamps toggle icon
                            .child(
                                obsidian_bar_icon_btn(
                                    "log-ts",
                                    "clock",
                                    self.log_timestamps,
                                    &t,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.log_timestamps = !this.log_timestamps;
                                    this.start_log_stream(cx);
                                })),
                            )
                            // Previous container toggle icon (only shown when container has restarts)
                            .when(active_ctr_restarts > 0 || self.log_previous, |d| {
                                d.child(
                                    obsidian_bar_icon_btn(
                                        "log-prev",
                                        "history",
                                        self.log_previous,
                                        &t,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.log_previous = !this.log_previous;
                                        this.start_log_stream(cx);
                                    })),
                                )
                            })
                            // Copy all filtered logs icon
                            .child(
                                obsidian_bar_icon_btn("log-copy", "copy", false, &t).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            logs_copy.clone(),
                                        ));
                                        this.toast = Some("Copied logs to clipboard".into());
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            )
            // Drag-selectable syntax-highlighted log stream with sticky-to-bottom tracking
            .child({
                if self.log_follow && !filtered_logs.is_empty() {
                    self.log_scroll.scroll_to_bottom();
                }
                let max_h = f32::from(self.log_scroll.max_offset().height);
                let off_y = f32::from(self.log_scroll.offset().y);
                let show_jump_bottom =
                    !self.log_follow && !filtered_logs.is_empty() && max_h > 40.0 && (-off_y) + 32.0 < max_h;

                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("logs-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.log_scroll)
                            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                                let dy = f32::from(ev.delta.pixel_delta(gpui::px(18.0)).y);
                                if dy > 2.0 && this.log_follow {
                                    // User scrolled up to read earlier logs -> release sticky follow
                                    this.log_follow = false;
                                    cx.notify();
                                } else if dy < -2.0 && !this.log_follow {
                                    // Re-engage sticky follow when user reaches bottom
                                    let max_h = f32::from(this.log_scroll.max_offset().height);
                                    let next_y = f32::from(this.log_scroll.offset().y) + dy;
                                    if max_h <= 1.0 || (-next_y) + 28.0 >= max_h {
                                        this.log_follow = true;
                                        this.log_scroll.scroll_to_bottom();
                                        cx.notify();
                                    }
                                }
                            }))
                            .p(px(12.0))
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .line_height(px(18.0))
                            .text_color(t.obsidian_ink)
                            .child(if filtered_logs.is_empty() {
                                div()
                                    .py(px(24.0))
                                    .text_color(t.obsidian_muted)
                                    .child(if self.log_streaming {
                                        "Streaming logs from container…"
                                    } else {
                                        "No log lines matching filter."
                                    })
                                    .into_any_element()
                            } else {
                                let tail: Vec<String> = filtered_logs
                                    .into_iter()
                                    .rev()
                                    .take(800)
                                    .rev()
                                    .collect();
                                let (log_doc, log_hl) = log_document_highlights(&tail, &t);
                                div()
                                    .w_full()
                                    .child(selectable_highlighted_text(
                                        format!("logs-doc-{}", row.uid),
                                        log_doc,
                                        log_hl,
                                        obs_sel_bg,
                                    ))
                                    .into_any_element()
                            }),
                    )
                    // Floating "Follow bottom" pill when scrolled up
                    .when(show_jump_bottom, |d| {
                        d.child(
                            div()
                                .id("logs-jump-bottom")
                                .absolute()
                                .bottom(px(12.0))
                                .right(px(12.0))
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(999.0))
                                .bg(t.obsidian_ink)
                                .text_color(t.obsidian)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.5))
                                .cursor_pointer()
                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.88)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.log_follow = true;
                                    this.log_scroll.scroll_to_bottom();
                                    cx.notify();
                                }))
                                .child(qubit_icon("arrow-down", 12.0, t.obsidian))
                                .child("Latest"),
                        )
                    })
            })
    }

    fn render_inspector_exec(
        &self,
        row: &ResourceRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let (status_col, status_label) = match &self.exec_status {
            ExecStatus::Connected => (t.ok, "Connected"),
            ExecStatus::Connecting => (t.amber, "Connecting…"),
            ExecStatus::Disconnected(Some(_)) => (t.err, "Disconnected"),
            ExecStatus::Disconnected(None) => (t.obsidian_muted, "Exited"),
            ExecStatus::Idle => (t.obsidian_muted, "Idle"),
        };
        let is_disconnected = matches!(self.exec_status, ExecStatus::Disconnected(_));
        let is_scrolled_up = self.exec_terminal.read(cx).is_scrolled_up();

        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            // Consolidated floating top pill bar (container tabs + live Ghostty session status + Clear/Reconnect)
            .child(
                div()
                    .mx(px(10.0))
                    .mt(px(10.0))
                    .p(px(3.0))
                    .rounded(px(999.0))
                    .bg(t.obsidian_code)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(if row.containers.is_empty() {
                        div()
                            .pl(px(8.0))
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(11.5))
                            .text_color(t.obsidian_muted)
                            .child("Shell")
                            .into_any_element()
                    } else {
                        self.render_container_tabs(row, "exec-ctr-bar", false, window, cx)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            // Live session status pill
                            .child(
                                div()
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(999.0))
                                    .bg(alpha(t.obsidian_ink, 0.06))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.5))
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .rounded(px(999.0))
                                            .bg(status_col),
                                    )
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(11.0))
                                            .text_color(alpha(t.obsidian_ink, 0.78))
                                            .child(status_label),
                                    ),
                            )
                            // Clear terminal viewport
                            .child(
                                div()
                                    .id("exec-clear-btn")
                                    .size(px(24.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.12)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.exec_terminal.update(cx, |term, cx| term.reset(cx));
                                        window.focus(&this.exec_terminal.read(cx).focus_handle(cx));
                                        cx.notify();
                                    }))
                                    .child(qubit_icon("trash", 12.0, alpha(t.obsidian_ink, 0.65))),
                            )
                            // Reconnect fresh persistent shell
                            .child(
                                div()
                                    .id("exec-reconnect-btn")
                                    .size(px(24.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.12)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_exec_session(window, cx);
                                    }))
                                    .child(qubit_icon(
                                        "refresh",
                                        12.0,
                                        if is_disconnected {
                                            t.obsidian_ink
                                        } else {
                                            alpha(t.obsidian_ink, 0.65)
                                        },
                                    )),
                            ),
                    ),
            )
            // Full-bleed Ghostty VT interactive terminal surface
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(self.exec_terminal.clone())
                    // Floating "↓ Live" pill when scrolled up in scrollback
                    .when(is_scrolled_up, |d| {
                        d.child(
                            div()
                                .id("exec-jump-live")
                                .absolute()
                                .bottom(px(12.0))
                                .right(px(12.0))
                                .occlude()
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(999.0))
                                .bg(t.obsidian_ink)
                                .text_color(t.obsidian)
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.5))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.exec_terminal
                                        .update(cx, |term, cx| term.scroll_to_bottom(cx));
                                    window.focus(&this.exec_terminal.read(cx).focus_handle(cx));
                                    cx.notify();
                                }))
                                .child(qubit_icon("arrow-down", 12.0, t.obsidian))
                                .child("Live"),
                        )
                    })
                    // Floating "Reconnect" pill when shell exits or disconnects
                    .when(is_disconnected && !is_scrolled_up, |d| {
                        d.child(
                            div()
                                .id("exec-reconnect-pill")
                                .absolute()
                                .bottom(px(12.0))
                                .right(px(12.0))
                                .occlude()
                                .h(px(28.0))
                                .px(px(11.0))
                                .rounded(px(999.0))
                                .bg(t.obsidian_ink)
                                .text_color(t.obsidian)
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.5))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_exec_session(window, cx);
                                }))
                                .child(qubit_icon("refresh", 12.0, t.obsidian))
                                .child("Reconnect"),
                        )
                    }),
            )
    }

    fn render_inspector_crd_instances(
        &self,
        _row: &ResourceRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        div()
            .id("crd-inst-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(if self.crd_loading {
                qubit_card(&t)
                    .p(px(18.0))
                    .text_color(t.muted)
                    .child("Fetching live Custom Resource instances…")
                    .into_any_element()
            } else if self.crd_instances.is_empty() {
                qubit_card(&t)
                    .p(px(18.0))
                    .text_color(t.muted)
                    .child("No Custom Resource instances found for this CRD.")
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(self.crd_instances.iter().enumerate().map(|(i, (name, ns, age, val))| {
                        let yaml = serde_yaml::to_string(val).unwrap_or_default();
                        qubit_card(&t)
                            .id(("crd-inst", i))
                            .p(px(12.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(12.5))
                                            .text_color(t.ink)
                                            .child(selectable_text(
                                                format!("crd-name-{i}"),
                                                name.clone(),
                                                alpha(t.accent, 0.28),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .when_some(ns.clone(), |d, n| d.child(qubit_tag_pill(n, &t)))
                                            .child(
                                                div()
                                                    .font_family(FONT_MONO)
                                                    .text_size(px(11.0))
                                                    .text_color(t.muted)
                                                    .child(age.clone()),
                                            ),
                                    ),
                            )
                            .child(
                                qubit_code_block(&t)
                                    .id(("crd-yaml-scroll", i))
                                    .text_size(px(11.0))
                                    .max_h(px(130.0))
                                    .overflow_y_scroll()
                                    .child(selectable_text(
                                        format!("crd-yaml-{i}"),
                                        yaml,
                                        alpha(t.accent, 0.38),
                                    )),
                            )
                    }))
                    .into_any_element()
            })
    }

    fn render_inspector_events(
        &self,
        row: &ResourceRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let matching: Vec<_> = self
            .snapshot
            .rows(ResourceKind::Events)
            .iter()
            .filter(|e| {
                e.name.contains(&row.name)
                    || e.cells.iter().any(|c| c.contains(&row.name))
                    || e.event_message
                        .as_deref()
                        .map(|m| m.contains(&row.name))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();

        div()
            .id("insp-events-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(if matching.is_empty() {
                qubit_card(&t)
                    .p(px(18.0))
                    .text_color(t.muted)
                    .child(format!("No recent events recorded for `{}`.", row.name))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(matching.into_iter().enumerate().map(|(ei, ev)| {
                        let dot = status_color(&ev.status, &t);
                        qubit_card(&t)
                            .p(px(12.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(qubit_status_pill(ev.status.clone(), dot, &t))
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .text_color(t.muted)
                                            .child(ev.age),
                                    ),
                            )
                            .child(
                                div()
                                    .font_size_12()
                                    .text_color(t.ink)
                                    .child(selectable_text(
                                        format!("insp-ev-{}-{ei}", row.uid),
                                        ev.event_message.unwrap_or(ev.name),
                                        alpha(t.accent, 0.28),
                                    )),
                            )
                    }))
                    .into_any_element()
            })
    }
}

fn obsidian_bar_icon_btn(
    id: &'static str,
    icon: &'static str,
    active: bool,
    t: &QubitTheme,
) -> gpui::Stateful<gpui::Div> {
    let bg = if active {
        t.obsidian_ink
    } else {
        gpui::transparent_black()
    };
    let fg = if active {
        t.obsidian
    } else {
        alpha(t.obsidian_ink, 0.65)
    };
    let hover_bg = if active {
        alpha(t.obsidian_ink, 0.88)
    } else {
        alpha(t.obsidian_ink, 0.12)
    };
    div()
        .id(id)
        .size(px(24.0))
        .rounded(px(999.0))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(qubit_icon(icon, 12.5, fg))
}

fn action_menu_row(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    danger: bool,
    t: &QubitTheme,
) -> gpui::Stateful<gpui::Div> {
    let fg = if danger { t.err } else { t.ink };
    let icon_col = if danger { t.err } else { t.muted };
    let hover_bg = if danger { alpha(t.err, 0.12) } else { t.hover };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.0))
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(qubit_icon(icon, 14.0, icon_col))
        .child(
            div()
                .font_family(FONT_SANS)
                .text_size(px(12.5))
                .font_weight(if danger {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .child(label),
        )
}

fn section_title(label: &str, t: &QubitTheme) -> impl IntoElement {
    div()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.muted)
        .child(label.to_string())
}

fn kv_row(key: &str, val: &str, _mono: bool, t: &QubitTheme) -> impl IntoElement {
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(12.5))
                .text_color(t.muted)
                .flex_shrink_0()
                .child(key.to_string()),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(t.ink)
                .min_w_0()
                .child(selectable_text(
                    format!("kv-row-{key}"),
                    val.to_string(),
                    alpha(t.accent, 0.28),
                )),
        )
}

trait DivText12: Styled {
    fn font_size_12(self) -> Self {
        self.text_size(px(12.0))
    }
}
impl DivText12 for gpui::Div {}
