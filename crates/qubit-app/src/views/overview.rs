//! Grafana-inspired native GPU-accelerated Kubernetes Overview Dashboard:
//! - Compact cluster identity header with quick jump pills
//! - Multi-series GPU area/line time-series chart (Memory / Disk / CPU)
//! - 2×2 Grafana radial arc gauges (Memory & CPU) + filled sparkline stat cards (Pods & Warnings)
//! - Vertical bar gauge panels (Per-Node Utilization & Top Namespaces by Pods)
//! - Bottom split row: Workloads Needing Attention + Obsidian Live Cluster Stream

use crate::workspace::Workspace;
use gpui::{Context, FontWeight, Hsla, SharedString, Window, div, prelude::*};
use qubit_kube::ResourceKind;
use qubit_ui::{
    ChartSeries, FONT_MONO, FONT_SANS, QubitTheme, alpha, grafana_area_chart,
    grafana_radial_gauge, grafana_sparkline, qubit_card, qubit_icon, qubit_obsidian_pane,
    qubit_pane, qubit_pill_primary, qubit_pill_secondary, qubit_status_pill,
    selectable_text, spx as px, status_color,
};
use std::collections::HashMap;

impl Workspace {
    pub(crate) fn render_overview(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let ov = &self.snapshot.overview;
        let ctx_name = self.active_context_name();

        let nodes = self.snapshot.rows(ResourceKind::Nodes);
        let pods = self.snapshot.rows(ResourceKind::Pods);
        let events = self.snapshot.rows(ResourceKind::Events);
        let recent_events: Vec<_> = events.iter().take(16).cloned().collect();
        let unhealthy_pods: Vec<_> = pods
            .iter()
            .filter(|p| {
                p.status != "Running" && p.status != "Succeeded" && p.status != "Completed"
            })
            .take(5)
            .cloned()
            .collect();

        // Aggregate live cluster CPU / Disk / Memory telemetry
        let (mut cpu_used_cores, mut mem_used_gib, mut disk_pct_sum, mut cpu_pct_sum, mut mem_pct_sum, mut n_cnt) =
            (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for n in nodes {
            if let Some(u) = n.usage {
                cpu_used_cores += u.cpu_cores;
                mem_used_gib += u.mem_gib;
                cpu_pct_sum += u.cpu_pct;
                disk_pct_sum += u.disk_pct;
                mem_pct_sum += u.mem_pct;
                n_cnt += 1.0;
            }
        }
        let avg_cpu_pct = if n_cnt > 0.0 { cpu_pct_sum / n_cnt } else { 0.0 };
        let avg_disk_pct = if n_cnt > 0.0 { disk_pct_sum / n_cnt } else { 0.0 };
        let avg_mem_pct = if n_cnt > 0.0 { mem_pct_sum / n_cnt } else { 0.0 };

        // Time-series history arrays for Grafana charts
        let (cpu_series, disk_series, mem_series, pods_series, warn_series) =
            if self.telemetry_history.len() >= 2 {
                (
                    self.telemetry_history.iter().map(|s| s.cpu_pct).collect::<Vec<_>>(),
                    self.telemetry_history.iter().map(|s| s.disk_pct).collect::<Vec<_>>(),
                    self.telemetry_history.iter().map(|s| s.mem_pct).collect::<Vec<_>>(),
                    self.telemetry_history.iter().map(|s| s.pods_running).collect::<Vec<_>>(),
                    self.telemetry_history.iter().map(|s| s.warnings).collect::<Vec<_>>(),
                )
            } else {
                (
                    vec![avg_cpu_pct, avg_cpu_pct],
                    vec![avg_disk_pct, avg_disk_pct],
                    vec![avg_mem_pct, avg_mem_pct],
                    vec![ov.pods_running as f32, ov.pods_running as f32],
                    vec![ov.warning_events as f32, ov.warning_events as f32],
                )
            };

        let chart_series = vec![
            ChartSeries {
                color: t.accent,
                values: mem_series,
                fill_alpha: 0.24,
            },
            ChartSeries {
                color: t.amber,
                values: disk_series,
                fill_alpha: 0.14,
            },
            ChartSeries {
                color: t.blue,
                values: cpu_series,
                fill_alpha: 0.20,
            },
        ];

        // Per-node bar gauge data (up to 8 nodes)
        let node_bars: Vec<(String, String, f32, Hsla)> = nodes
            .iter()
            .take(8)
            .enumerate()
            .map(|(i, n)| {
                let u = n.usage.unwrap_or_default();
                let pct = u.mem_pct.max(u.cpu_pct);
                let palette = [t.blue, t.accent, t.ok, t.amber, t.sky];
                let col = if pct >= 88.0 {
                    t.err
                } else {
                    palette[i % palette.len()]
                };
                (n.uid.clone(), n.name.clone(), pct, col)
            })
            .collect();

        // Top 6 namespaces by pod count
        let mut ns_counts: HashMap<String, usize> = HashMap::new();
        for p in pods {
            let ns = p.namespace.clone().unwrap_or_else(|| "default".into());
            *ns_counts.entry(ns).or_insert(0) += 1;
        }
        let mut ns_sorted: Vec<(String, usize)> = ns_counts.into_iter().collect();
        ns_sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ns_sorted.truncate(6);
        let max_ns_pods = ns_sorted.first().map(|(_, c)| *c).unwrap_or(1).max(1) as f32;

        let gauge_color = |pct: f32, base: Hsla| {
            if pct >= 88.0 {
                t.err
            } else if pct >= 70.0 {
                t.amber
            } else {
                base
            }
        };

        // Nothing from this cluster yet: bones while it loads. After a failed load, no made-up
        // zeros or "All Healthy"; the banner says what went wrong.
        let cold = nodes.is_empty() && ov.pods_total == 0;
        let skel = cold && self.loading;
        let dead = cold && !skel;
        let bc = qubit_ui::bone_color(&t);
        let obc = qubit_ui::obsidian_bone_color(&t);
        let pulse = if skel { qubit_ui::skeleton_pulse(window, cx) } else { 1.0 };
        let pill_bone = |w: f32| qubit_ui::bone(w, 22.0, bc).rounded(px(999.0)).opacity(pulse);
        let legend = (!skel).then_some(());

        div()
            .id("overview-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(t.pane_gap)
            // Error banner if cluster failed to connect
            .when_some(self.error.clone(), |d, err| {
                d.child(
                    div()
                        .bg(alpha(t.err, 0.1))
                        .border_1()
                        .border_color(alpha(t.err, 0.3))
                        .rounded(t.pane_radius)
                        .px(px(18.0))
                        .py(px(14.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .min_w_0()
                                .child(qubit_icon("alert-triangle", 17.0, t.err))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_size(px(13.0))
                                                .text_color(t.ink)
                                                .child(format!("Could not connect to `{ctx_name}`")),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_MONO)
                                                .text_size(px(11.5))
                                                .text_color(t.ink_soft)
                                                .child(selectable_text(
                                                    "overview-err",
                                                    err,
                                                    alpha(t.accent, 0.28),
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .flex_shrink_0()
                                .child(
                                    qubit_pill_secondary("err-demo-btn", "Open Demo Cluster", &t)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(i) =
                                                this.contexts.iter().position(|c| c.is_demo)
                                            {
                                                this.switch_context(i, cx);
                                            }
                                        })),
                                )
                                .child(
                                    qubit_pill_primary("err-retry-btn", "Retry", &t).on_click(
                                        cx.listener(|this, _, _, cx| this.refresh_cluster(cx)),
                                    ),
                                ),
                        ),
                )
            })
            // Compact Cluster Identity Header Strip
            .child(
                qubit_pane(&t)
                    .flex_shrink_0()
                    .px(px(20.0))
                    .py(px(14.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(10.0))
                            .min_w_0()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(21.0))
                                    .line_height(px(26.0))
                                    .text_color(t.ink)
                                    .child(selectable_text(
                                        "overview-ctx-name",
                                        SharedString::from(ctx_name.clone()),
                                        alpha(t.accent, 0.28),
                                    )),
                            )
                            .when(!ov.k8s_version.is_empty(), |d| {
                                d.child(
                                    div()
                                        .font_family(FONT_SANS)
                                        .text_size(px(14.5))
                                        .text_color(t.muted)
                                        .child(format!(
                                            "{} · {}ms",
                                            ov.k8s_version, ov.latency_ms
                                        )),
                                )
                            })
                            .when(skel, |d| d.child(qubit_ui::bone(92.0, 10.0, bc).opacity(pulse)))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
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
                                    .when(skel, |d| d.py(px(6.5)).child(qubit_ui::bone(150.0, 7.0, bc).opacity(pulse)))
                                    .when(!skel, |d| {
                                        d.child(selectable_text(
                                            "overview-api-srv",
                                            if ov.api_server.is_empty() {
                                                "~/.kube/config".to_string()
                                            } else {
                                                ov.api_server.clone()
                                            },
                                            alpha(t.accent, 0.28),
                                        ))
                                    }),
                            )
                            .when(skel, |d| d.child(pill_bone(124.0)).child(pill_bone(104.0)))
                            .when(!cold, |d| d.child(qubit_status_pill(
                                format!("{}/{} Nodes Ready", ov.nodes_ready, ov.nodes_total),
                                if ov.nodes_ready == ov.nodes_total && ov.nodes_total > 0 {
                                    t.ok
                                } else {
                                    t.warn
                                },
                                &t,
                            )))
                            .when(!cold, |d| d.child(qubit_status_pill(
                                format!("{} Namespaces", ov.namespaces_total),
                                t.accent,
                                &t,
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .flex_shrink_0()
                            .child(
                                qubit_pill_primary("hero-pods-btn", "Inspect Pods", &t).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.select_kind(ResourceKind::Pods, cx);
                                    }),
                                ),
                            )
                            .child(
                                qubit_pill_secondary("hero-deploys-btn", "Deployments", &t)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.select_kind(ResourceKind::Deployments, cx);
                                    })),
                            )
                            .child(
                                qubit_pill_secondary("hero-nodes-btn", "Nodes", &t).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.select_kind(ResourceKind::Nodes, cx);
                                    }),
                                ),
                            ),
                    ),
            )
            // ROW 1: Grafana Time-Series Area Chart + 2×2 Radial Gauges & Sparkline Stat Cards
            .child(
                div()
                    .flex()
                    .gap(t.pane_gap)
                    .h(px(236.0))
                    .flex_shrink_0()
                    // Left: Multi-Series Time-Series Chart (Memory / Disk / CPU)
                    .child(
                        qubit_pane(&t)
                            .flex_1()
                            .min_w_0()
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(13.5))
                                            .text_color(t.ink)
                                            .child("Memory / Disk / CPU"),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .text_size(px(11.0))
                                            .text_color(t.muted)
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .rounded(px(999.0))
                                                    .bg(t.ok),
                                            )
                                            .child("Live · 8s"),
                                    ),
                            )
                            // Y-Axis + GPU-painted Area/Line Canvas
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(30.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .items_end()
                                            .py(px(2.0))
                                            .text_size(px(10.0))
                                            .text_color(t.muted)
                                            .child("100%")
                                            .child("75%")
                                            .child("50%")
                                            .child("25%")
                                            .child("0%"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .child(if skel {
                                                div().size_full().rounded(px(8.0)).bg(alpha(bc, 0.6)).opacity(pulse).into_any_element()
                                            } else {
                                                grafana_area_chart(chart_series, t.rule, 100.0).into_any_element()
                                            }),
                                    ),
                            )
                            // Bottom Grafana Series Legend
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x(px(16.0))
                                    .gap_y(px(4.0))
                                    .pl(px(38.0))
                                    .child(legend_item("Memory", legend.map(|_| format!("{:.1}%", avg_mem_pct)), pulse, t.accent, &t))
                                    .child(legend_item("Disk", legend.map(|_| format!("{:.1}%", avg_disk_pct)), pulse, t.amber, &t))
                                    .child(legend_item("CPU", legend.map(|_| format!("{:.1}%", avg_cpu_pct)), pulse, t.blue, &t)),
                            ),
                    )
                    // Right: 2×2 Grafana Radial Gauges (top) + Sparkline Stat Cards (bottom)
                    .child(
                        div()
                            // A share of the width, so the chart beside it keeps room at any zoom.
                            .w(gpui::relative(0.34))
                            .min_w(px(240.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(t.pane_gap)
                            // Top half: 2 Radial Arc Gauges (Memory & CPU)
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .gap(t.pane_gap)
                                    .child(self.render_gauge_panel(
                                        "gauge-mem", skel.then_some(pulse),
                                        "Memory",
                                        avg_mem_pct / 100.0,
                                        format!("{:.0}%", avg_mem_pct),
                                        format!("{:.0} / {:.0} GiB", mem_used_gib, ov.mem_capacity_gib),
                                        gauge_color(avg_mem_pct, t.ok),
                                        ResourceKind::Nodes,
                                        &t,
                                        cx,
                                    ))
                                    .child(self.render_gauge_panel(
                                        "gauge-cpu", skel.then_some(pulse),
                                        "CPU",
                                        avg_cpu_pct / 100.0,
                                        format!("{:.0}%", avg_cpu_pct),
                                        format!("{:.1} / {:.0} vCPU", cpu_used_cores, ov.cpu_capacity_cores),
                                        gauge_color(avg_cpu_pct, t.ok),
                                        ResourceKind::Nodes,
                                        &t,
                                        cx,
                                    )),
                            )
                            // Bottom half: 2 Sparkline Stat Cards (Pods Running & Warnings)
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .gap(t.pane_gap)
                                    .child(self.render_spark_panel(
                                        "spark-pods", skel.then_some(pulse),
                                        "Pods Running",
                                        format!("{} / {}", ov.pods_running, ov.pods_total),
                                        pods_series,
                                        if ov.pods_failed > 0 { t.amber } else { t.ok },
                                        ResourceKind::Pods,
                                        &t,
                                        cx,
                                    ))
                                    .child(self.render_spark_panel(
                                        "spark-warn", skel.then_some(pulse),
                                        "Warnings",
                                        ov.warning_events.to_string(),
                                        warn_series,
                                        if ov.warning_events > 0 { t.err } else { t.ok },
                                        ResourceKind::Events,
                                        &t,
                                        cx,
                                    )),
                            ),
                    ),
            )
            // ROW 2: Grafana Vertical Bar Gauge Panels (Per-Node Utilization & Top Namespaces)
            .child(
                div()
                    .flex()
                    .gap(t.pane_gap)
                    .h(px(184.0))
                    .flex_shrink_0()
                    // Left: Node Utilization Vertical Bar Gauge
                    .child(
                        qubit_pane(&t)
                            .flex_1()
                            .min_w_0()
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(13.5))
                                            .text_color(t.ink)
                                            .child("Node Utilization"),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(t.muted)
                                            .when(!cold, |d| d.child(format!("{} nodes · peak mem/cpu", nodes.len()))),
                                    ),
                            )
                            .child(if node_bars.is_empty() {
                                // No nodes means nothing has loaded (or the load failed).
                                if skel { bars_skeleton(8, bc, t.card).opacity(pulse).into_any_element() } else { div().into_any_element() }
                            } else {
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .gap(px(10.0))
                                    .children(node_bars.into_iter().enumerate().map(
                                        |(i, (uid, name, pct, col))| {
                                            let fill_ratio = (pct / 100.0).clamp(0.04, 1.0);
                                            let short_name = name
                                                .split('.')
                                                .next()
                                                .unwrap_or(&name)
                                                .to_string();
                                            div()
                                                .id(("node-bar", i))
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(px(5.0))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.active_kind = ResourceKind::Nodes;
                                                    this.select_resource_by_uid(&uid, window, cx);
                                                }))
                                                .child(
                                                    div()
                                                        .font_family(FONT_SANS)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_size(px(15.0))
                                                        .line_height(px(18.0))
                                                        .text_color(col)
                                                        .child(format!("{:.0}%", pct)),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .w_full()
                                                        .rounded(px(6.0))
                                                        .bg(t.card)
                                                        .overflow_hidden()
                                                        .flex()
                                                        .flex_col()
                                                        .justify_end()
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .h(gpui::relative(fill_ratio))
                                                                .bg(alpha(col, 0.28))
                                                                .border_t_2()
                                                                .border_color(col),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .flex()
                                                        .justify_center()
                                                        .child(
                                                            div()
                                                                .text_size(px(10.5))
                                                                .text_color(t.muted)
                                                                .truncate()
                                                                .child(short_name),
                                                        ),
                                                )
                                        },
                                    ))
                                    .into_any_element()
                            }),
                    )
                    // Right: Top Namespaces by Pods Vertical Bar Gauge
                    .child(
                        qubit_pane(&t)
                            .flex_1()
                            .min_w_0()
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(13.5))
                                            .text_color(t.ink)
                                            .child("Pods by Namespace"),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(t.muted)
                                            .when(!cold, |d| d.child(format!("{} total pods", ov.pods_total))),
                                    ),
                            )
                            .child(if ns_sorted.is_empty() && skel {
                                bars_skeleton(6, bc, t.card).opacity(pulse).into_any_element()
                            } else if ns_sorted.is_empty() && dead {
                                div().into_any_element()
                            } else if ns_sorted.is_empty() {
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child("No pods")
                                    .into_any_element()
                            } else {
                                let palette = [t.blue, t.accent, t.ok, t.amber, t.sky, t.blue];
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .gap(px(10.0))
                                    .children(ns_sorted.into_iter().enumerate().map(
                                        |(i, (ns, count))| {
                                            let col = palette[i % palette.len()];
                                            let fill_ratio =
                                                (count as f32 / max_ns_pods).clamp(0.08, 1.0);
                                            let ns_click = ns.clone();
                                            div()
                                                .id(("ns-bar", i))
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(px(5.0))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_namespace =
                                                        Some(ns_click.clone());
                                                    this.select_kind(ResourceKind::Pods, cx);
                                                }))
                                                .child(
                                                    div()
                                                        .font_family(FONT_SANS)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_size(px(15.0))
                                                        .line_height(px(18.0))
                                                        .text_color(col)
                                                        .child(count.to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .w_full()
                                                        .rounded(px(6.0))
                                                        .bg(t.card)
                                                        .overflow_hidden()
                                                        .flex()
                                                        .flex_col()
                                                        .justify_end()
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .h(gpui::relative(fill_ratio))
                                                                .bg(alpha(col, 0.28))
                                                                .border_t_2()
                                                                .border_color(col),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .flex()
                                                        .justify_center()
                                                        .child(
                                                            div()
                                                                .text_size(px(10.5))
                                                                .text_color(t.muted)
                                                                .truncate()
                                                                .child(ns),
                                                        ),
                                                )
                                        },
                                    ))
                                    .into_any_element()
                            }),
                    ),
            )
            // ROW 3: Workloads Needing Attention + Obsidian Live Cluster Stream
            .child(
                div()
                    .flex()
                    .gap(t.pane_gap)
                    .flex_1()
                    .min_h(px(230.0))
                    // Left: Workload Attention
                    .child(
                        qubit_pane(&t)
                            .flex_1()
                            .p(px(16.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(14.0))
                                            .text_color(t.ink)
                                            .child("Workloads Needing Attention"),
                                    )
                                    .when(skel, |d| d.child(pill_bone(84.0)))
                                    .when(!cold, |d| {
                                        d.child(qubit_status_pill(
                                            if unhealthy_pods.is_empty() {
                                                "All Healthy".to_string()
                                            } else {
                                                format!("{} Alerts", unhealthy_pods.len())
                                            },
                                            if unhealthy_pods.is_empty() { t.ok } else { t.err },
                                            &t,
                                        ))
                                    }),
                            )
                            .child(if skel {
                                // Shaped like the pod cards below: name, namespace · age, status.
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .opacity(pulse)
                                    .children((0..4).map(|i| {
                                        qubit_card(&t)
                                            .px(px(12.0))
                                            .h(px(52.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .opacity(qubit_ui::row_fade(i, 4))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(7.0))
                                                    .child(qubit_ui::bone_rel(qubit_ui::bone_width(i) * 0.7, 9.0, bc))
                                                    .child(qubit_ui::bone_rel(qubit_ui::bone_width(i + 3) * 0.45, 7.0, bc)),
                                            )
                                            .child(qubit_ui::bone(78.0, 20.0, bc).rounded(px(999.0)))
                                    }))
                                    .into_any_element()
                            } else if dead {
                                div().into_any_element()
                            } else if unhealthy_pods.is_empty() {
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(6.0))
                                    .py(px(18.0))
                                    .child(qubit_icon("circle-check", 22.0, t.ok))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.ink)
                                            .child("Every pod in this cluster is healthy."),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .children(unhealthy_pods.into_iter().enumerate().map(
                                        |(i, pod)| {
                                            let uid = pod.uid.clone();
                                            let ns = pod.namespace.clone().unwrap_or_default();
                                            let status = pod.status.clone();
                                            let dot = status_color(&status, &t);
                                            qubit_card(&t)
                                                .id(("attn-pod", i))
                                                .px(px(12.0))
                                                .py(px(9.0))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(t.hover))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.active_kind = ResourceKind::Pods;
                                                        this.select_resource_by_uid(
                                                            &uid, window, cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .font_family(FONT_SANS)
                                                                .text_size(px(13.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(t.ink)
                                                                .truncate()
                                                                .child(pod.name),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_family(FONT_SANS)
                                                                .text_size(px(11.5))
                                                                .text_color(t.muted)
                                                                .truncate()
                                                                .child(format!("{ns} · {}", pod.age)),
                                                        ),
                                                )
                                                .child(qubit_status_pill(status, dot, &t))
                                        },
                                    ))
                                    .into_any_element()
                            }),
                    )
                    // Right: Obsidian Live Cluster Stream
                    .child(
                        qubit_obsidian_pane(&t)
                            .flex_1()
                            .p(px(16.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(qubit_icon("terminal", 14.0, t.code_ok()))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_size(px(14.0))
                                                    .text_color(t.obsidian_ink)
                                                    .child("Live Cluster Stream"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("obs-events-link")
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .font_size_12()
                                            .text_color(t.obsidian_muted)
                                            .cursor_pointer()
                                            .hover(|s| s.text_color(t.obsidian_ink))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.select_kind(ResourceKind::Events, cx);
                                            }))
                                            .child("All Events →"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .flex_1()
                                    .overflow_hidden()
                                    .when(skel, |d| {
                                        d.opacity(pulse).children((0..6).map(|i| {
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .px(px(8.0))
                                                .h(px(24.0))
                                                .opacity(qubit_ui::row_fade(i, 6))
                                                .child(div().w(px(34.0)).flex_shrink_0().child(qubit_ui::bone(22.0, 7.0, obc)))
                                                .child(div().w(px(58.0)).flex_shrink_0().child(qubit_ui::bone(44.0, 7.0, obc)))
                                                .child(div().flex_1().min_w_0().child(qubit_ui::bone_rel(qubit_ui::bone_width(i + 2), 7.0, obc)))
                                        }))
                                    })
                                    .children(recent_events.into_iter().enumerate().map(
                                        |(i, ev)| {
                                            let is_warn = ev.status == "Warning";
                                            let badge_col =
                                                if is_warn { t.code_fn() } else { t.code_ok() };
                                            let uid = ev.uid.clone();
                                            div()
                                                .id(("obs-evt", i))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .px(px(8.0))
                                                .h(px(24.0))
                                                .line_height(px(16.0))
                                                .rounded(px(6.0))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.06)))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.active_kind = ResourceKind::Events;
                                                        this.select_resource_by_uid(
                                                            &uid, window, cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .font_family(FONT_MONO)
                                                        .text_size(px(11.0))
                                                        .text_color(t.obsidian_muted)
                                                        .w(px(34.0))
                                                        .flex_shrink_0()
                                                        .child(ev.age),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(FONT_MONO)
                                                        .text_size(px(11.0))
                                                        .text_color(badge_col)
                                                        .w(px(58.0))
                                                        .flex_shrink_0()
                                                        .child(ev.status),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(FONT_MONO)
                                                        .text_size(px(11.5))
                                                        .text_color(t.obsidian_ink)
                                                        .truncate()
                                                        .flex_1()
                                                        .child(ev.event_message.unwrap_or(ev.name)),
                                                )
                                        },
                                    )),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_gauge_panel(
        &self,
        id: &'static str,
        skel: Option<f32>,
        title: &'static str,
        ratio: f32,
        value: String,
        subtitle: String,
        color: Hsla,
        target_kind: ResourceKind,
        t: &QubitTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        qubit_pane(t)
            .id(id)
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(10.0))
            .flex()
            .flex_col()
            .cursor_pointer()
            .hover(|s| s.bg(t.card))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_kind(target_kind, cx);
            }))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.muted)
                    .child(title),
            )
            .when_some(skel, |d, pulse| {
                let bc = qubit_ui::bone_color(t);
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(9.0))
                        .pt(px(2.0))
                        .opacity(pulse)
                        .child(
                            div()
                                .size(px(54.0))
                                .flex_shrink_0()
                                .rounded(px(999.0))
                                .border(px(6.0))
                                .border_color(bc)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(qubit_ui::bone(18.0, 8.0, bc)),
                        )
                        .child(qubit_ui::bone(64.0, 7.0, bc)),
                )
            })
            .when(skel.is_none(), |d| d.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py(px(4.0))
                    .child(grafana_radial_gauge(
                        ratio,
                        value.into(),
                        color,
                        t.pill_secondary,
                        t.ok,
                        t.amber,
                        t.err,
                    )),
            ))
            .when(skel.is_none(), |d| d.child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .pt(px(2.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .line_height(px(12.0))
                            .text_color(t.muted)
                            .truncate()
                            .child(subtitle),
                    ),
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_spark_panel(
        &self,
        id: &'static str,
        skel: Option<f32>,
        title: &'static str,
        value: String,
        series: Vec<f32>,
        color: Hsla,
        target_kind: ResourceKind,
        t: &QubitTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        qubit_pane(t)
            .id(id)
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_col()
            .cursor_pointer()
            .hover(|s| s.bg(t.card))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_kind(target_kind, cx);
            }))
            // Background bottom-anchored sparkline
            .when(skel.is_none(), |d| d.child(div().absolute().inset_0().child(grafana_sparkline(series, color))))
            // Foreground title + big centered readout
            .child(
                div()
                    .relative()
                    .p(px(10.0))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .pb(px(6.0))
                            .when_some(skel, |d, pulse| d.child(qubit_ui::bone(56.0, 16.0, qubit_ui::bone_color(t)).opacity(pulse)))
                            .when(skel.is_none(), |d| {
                                d.child(
                                    div()
                                        .font_family(FONT_SANS)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(px(21.0))
                                        .line_height(px(24.0))
                                        .text_color(color)
                                        .child(value),
                                )
                            }),
                    ),
            )
    }
}

fn legend_item(label: &'static str, val: Option<String>, pulse: f32, color: Hsla, t: &QubitTheme) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(div().w(px(10.0)).h(px(2.5)).rounded(px(999.0)).bg(color))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(t.muted)
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.ink)
                .when_some(val.clone(), |d, v| d.child(v))
                .when(val.is_none(), |d| d.child(qubit_ui::bone(26.0, 8.0, qubit_ui::bone_color(t)).opacity(pulse))),
        )
}

trait FontSizeExt: Styled {
    fn font_size_12(self) -> Self {
        self.text_size(px(12.0))
    }
}
impl FontSizeExt for gpui::Stateful<gpui::Div> {}

/// Bars of a bar-gauge panel while it loads: a track per bar with a bone filling part of it, and
/// bones for its value and label.
fn bars_skeleton(n: usize, c: Hsla, track: Hsla) -> gpui::Div {
    const H: [f32; 8] = [0.46, 0.72, 0.34, 0.58, 0.81, 0.4, 0.64, 0.28];
    div().flex_1().min_h_0().flex().gap(px(10.0)).children((0..n).map(|i| {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(5.0))
            .child(qubit_ui::bone(26.0, 10.0, c))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .rounded(px(6.0))
                    .bg(track)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(div().w_full().h(gpui::relative(H[i % H.len()])).bg(c)),
            )
            .child(qubit_ui::bone(40.0, 7.0, c))
    }))
}
