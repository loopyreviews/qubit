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
    qubit_pane, qubit_pill_primary, qubit_pill_secondary, qubit_spinner, qubit_status_pill,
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
        let recent_events: Vec<_> = events.iter().take(6).cloned().collect();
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
                color: t.violet,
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
                let palette = [t.blue, t.violet, t.ok, t.amber, t.rose];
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
                                                    alpha(t.violet, 0.28),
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
                    .px(px(20.0))
                    .py(px(14.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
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
                                        alpha(t.violet, 0.28),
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
                            .child(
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
                                        "overview-api-srv",
                                        if ov.api_server.is_empty() {
                                            "~/.kube/config".to_string()
                                        } else {
                                            ov.api_server.clone()
                                        },
                                        alpha(t.violet, 0.28),
                                    )),
                            )
                            .child(qubit_status_pill(
                                format!("{}/{} Nodes Ready", ov.nodes_ready, ov.nodes_total),
                                if ov.nodes_ready == ov.nodes_total && ov.nodes_total > 0 {
                                    t.ok
                                } else {
                                    t.warn
                                },
                                &t,
                            ))
                            .child(qubit_status_pill(
                                format!("{} Namespaces", ov.namespaces_total),
                                t.violet,
                                &t,
                            )),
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
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(13.5))
                                            .text_color(t.ink)
                                            .child("Memory / Disk / CPU"),
                                    )
                                    .child(
                                        div()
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
                                            .child(grafana_area_chart(
                                                chart_series,
                                                t.rule,
                                                100.0,
                                            )),
                                    ),
                            )
                            // Bottom Grafana Series Legend
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(16.0))
                                    .pl(px(38.0))
                                    .child(legend_item("Memory", format!("{:.1}%", avg_mem_pct), t.violet, &t))
                                    .child(legend_item("Disk", format!("{:.1}%", avg_disk_pct), t.amber, &t))
                                    .child(legend_item("CPU", format!("{:.1}%", avg_cpu_pct), t.blue, &t)),
                            ),
                    )
                    // Right: 2×2 Grafana Radial Gauges (top) + Sparkline Stat Cards (bottom)
                    .child(
                        div()
                            .w(px(390.0))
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
                                        "gauge-mem",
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
                                        "gauge-cpu",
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
                                        "spark-pods",
                                        "Pods Running",
                                        format!("{} / {}", ov.pods_running, ov.pods_total),
                                        pods_series,
                                        if ov.pods_failed > 0 { t.amber } else { t.ok },
                                        ResourceKind::Pods,
                                        &t,
                                        cx,
                                    ))
                                    .child(self.render_spark_panel(
                                        "spark-warn",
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
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(13.5))
                                            .text_color(t.ink)
                                            .child("Node Utilization"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(t.muted)
                                            .child(format!("{} nodes · peak mem/cpu", nodes.len())),
                                    ),
                            )
                            .child(if node_bars.is_empty() {
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child("Waiting for node metrics…")
                                    .into_any_element()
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
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(13.5))
                                            .text_color(t.ink)
                                            .child("Pods by Namespace"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(t.muted)
                                            .child(format!("{} total pods", ov.pods_total)),
                                    ),
                            )
                            .child(if ns_sorted.is_empty() {
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child("No pod namespaces loaded yet.")
                                    .into_any_element()
                            } else {
                                let palette = [t.blue, t.violet, t.ok, t.amber, t.rose, t.blue];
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
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(14.0))
                                            .text_color(t.ink)
                                            .child("Workloads Needing Attention"),
                                    )
                                    .child(qubit_status_pill(
                                        if self.loading && ov.pods_total == 0 {
                                            "Syncing…".to_string()
                                        } else if unhealthy_pods.is_empty() {
                                            "All Healthy".to_string()
                                        } else {
                                            format!("{} Alerts", unhealthy_pods.len())
                                        },
                                        if self.loading && ov.pods_total == 0 {
                                            t.violet
                                        } else if unhealthy_pods.is_empty() {
                                            t.ok
                                        } else {
                                            t.err
                                        },
                                        &t,
                                    )),
                            )
                            .child(if self.loading && ov.pods_total == 0 {
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(6.0))
                                    .py(px(18.0))
                                    .child(qubit_spinner(22.0, t.violet, window, cx))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.ink)
                                            .child(format!("Connecting to `{ctx_name}`…")),
                                    )
                                    .into_any_element()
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
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(qubit_icon("terminal", 14.0, t.code_ok()))
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_size(px(14.0))
                                                    .text_color(t.obsidian_ink)
                                                    .child("Live Cluster Stream"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("obs-events-link")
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
                                    .gap(px(4.0))
                                    .flex_1()
                                    .overflow_hidden()
                                    .children(recent_events.into_iter().enumerate().map(
                                        |(i, ev)| {
                                            let is_warn = ev.status == "Warning";
                                            let badge_col =
                                                if is_warn { t.code_fn() } else { t.code_ok() };
                                            let uid = ev.uid.clone();
                                            div()
                                                .id(("obs-evt", i))
                                                .flex()
                                                .items_baseline()
                                                .gap(px(8.0))
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(px(7.0))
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
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(grafana_radial_gauge(
                        ratio,
                        color,
                        t.pill_secondary,
                        t.ok,
                        t.amber,
                        t.err,
                    ))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .pt(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(18.0))
                                    .line_height(px(20.0))
                                    .text_color(color)
                                    .child(value),
                            ),
                    ),
            )
            .child(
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
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_spark_panel(
        &self,
        id: &'static str,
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
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(grafana_sparkline(series, color)),
            )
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
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(21.0))
                                    .line_height(px(24.0))
                                    .text_color(color)
                                    .child(value),
                            ),
                    ),
            )
    }
}

fn legend_item(label: &'static str, val: String, color: Hsla, t: &QubitTheme) -> impl IntoElement {
    div()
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
                .child(val),
        )
}

trait FontSizeExt: Styled {
    fn font_size_12(self) -> Self {
        self.text_size(px(12.0))
    }
}
impl FontSizeExt for gpui::Stateful<gpui::Div> {}
