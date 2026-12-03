//! 1:1 Qubit design system Website Overview Dashboard:
//! - Editorial `Meet Rex.` two-tone Suisse Intl hero card with rainbow app tile + pill CTAs
//! - 4x2 `.features-card` style crisp metric bento tiles with thin-stroke monochrome icons
//! - Split bottom bento row: Workload Health Breakdown + Obsidian `.scripting-card` Live Events & CLI

use crate::workspace::Workspace;
use gpui::{Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_kube::ResourceKind;
use qubit_ui::{
    FONT_MONO, FONT_SANS, QubitTheme, alpha, qubit_card, qubit_icon, qubit_meter_bar,
    qubit_obsidian_pane, qubit_orb, qubit_pane, qubit_pill_primary, qubit_pill_secondary,
    qubit_spinner, qubit_status_pill, selectable_text, spx as px, status_color,
};

impl Workspace {
    pub(crate) fn render_overview(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let ov = &self.snapshot.overview;
        let ctx_name = self.active_context_name();
        let node_ratio = if ov.nodes_total > 0 {
            ov.nodes_ready as f32 / ov.nodes_total as f32
        } else {
            0.0
        };
        let pod_ratio = if ov.pods_total > 0 {
            ov.pods_running as f32 / ov.pods_total as f32
        } else {
            0.0
        };
        let deploy_ratio = if ov.deployments_total > 0 {
            ov.deployments_ready as f32 / ov.deployments_total as f32
        } else {
            0.0
        };

        let events = self.snapshot.rows(ResourceKind::Events);
        let recent_events: Vec<_> = events.iter().take(6).cloned().collect();
        let unhealthy_pods: Vec<_> = self
            .snapshot
            .rows(ResourceKind::Pods)
            .iter()
            .filter(|p| p.status != "Running" && p.status != "Succeeded" && p.status != "Completed")
            .take(5)
            .cloned()
            .collect();

        div()
            .id("overview-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(t.pane_gap)
            // Error banner if cluster failed to connect (with quick switch to Demo or Retry)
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
            // 1:1 Editorial Hero Bento Card (`Meet Rex.` layout from Qubit design system!)
            .child(
                qubit_pane(&t)
                    .px(px(28.0))
                    .py(px(26.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(24.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(20.0))
                            .min_w_0()
                            .child(qubit_orb(58.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .flex_wrap()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .font_family(FONT_SANS)
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_size(px(28.0))
                                                    .line_height(px(32.0))
                                                    .text_color(t.ink)
                                                    .child(selectable_text(
                                                        "overview-ctx-name",
                                                        SharedString::from(ctx_name.clone()),
                                                        alpha(t.violet, 0.28),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .font_family(FONT_SANS)
                                                    .font_weight(FontWeight::NORMAL)
                                                    .text_size(px(22.0))
                                                    .line_height(px(28.0))
                                                    .text_color(t.muted)
                                                    .child(if ov.k8s_version.is_empty() {
                                                        String::new()
                                                    } else {
                                                        format!(
                                                            "{} · {}ms",
                                                            ov.k8s_version, ov.latency_ms
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap(px(8.0))
                                            .mt(px(4.0))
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
                                                format!(
                                                    "{}/{} Nodes Ready",
                                                    ov.nodes_ready, ov.nodes_total
                                                ),
                                                if ov.nodes_ready == ov.nodes_total
                                                    && ov.nodes_total > 0
                                                {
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
                                    ),
                            ),
                    )
                    // Hero Pill CTAs matching `Download` + `Docs` on Qubit design system
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .child(
                                qubit_pill_primary("hero-pods-btn", "Inspect Pods", &t).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.select_kind(ResourceKind::Pods, cx);
                                    }),
                                ),
                            )
                            .child(
                                qubit_pill_secondary("hero-deploys-btn", "Deployments", &t).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.select_kind(ResourceKind::Deployments, cx);
                                    }),
                                ),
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
            // 4x2 Feature / Metric Bento Grid (flat clean tiles, zero filler captions)
            .child(
                qubit_pane(&t)
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    // Row 1 (4 cards)
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(self.metric_tile(
                                "m-nodes",
                                "server",
                                "Nodes Ready",
                                format!("{} / {}", ov.nodes_ready, ov.nodes_total),
                                node_ratio,
                                t.ok,
                                ResourceKind::Nodes,
                                &t,
                                cx,
                            ))
                            .child(self.metric_tile(
                                "m-pods",
                                "cube",
                                "Pods Running",
                                format!("{} / {}", ov.pods_running, ov.pods_total),
                                pod_ratio,
                                if ov.pods_failed > 0 { t.warn } else { t.ok },
                                ResourceKind::Pods,
                                &t,
                                cx,
                            ))
                            .child(self.metric_tile(
                                "m-deploys",
                                "layers",
                                "Deployments",
                                format!("{} / {}", ov.deployments_ready, ov.deployments_total),
                                deploy_ratio,
                                t.violet,
                                ResourceKind::Deployments,
                                &t,
                                cx,
                            ))
                            .child(self.metric_tile(
                                "m-events",
                                "activity",
                                "Warnings",
                                ov.warning_events.to_string(),
                                if ov.warning_events == 0 { 1.0 } else { 0.35 },
                                if ov.warning_events > 0 { t.warn } else { t.ok },
                                ResourceKind::Events,
                                &t,
                                cx,
                            )),
                    )
                    // Row 2 (4 cards)
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(self.metric_tile(
                                "m-cpu",
                                "cpu",
                                "Compute",
                                format!("{:.0} vCPU", ov.cpu_capacity_cores),
                                if ov.cpu_capacity_cores > 0.0 { 0.72 } else { 0.0 },
                                t.blue,
                                ResourceKind::Nodes,
                                &t,
                                cx,
                            ))
                            .child(self.metric_tile(
                                "m-mem",
                                "database",
                                "Memory",
                                format!("{:.0} GiB", ov.mem_capacity_gib),
                                if ov.mem_capacity_gib > 0.0 { 0.64 } else { 0.0 },
                                t.rose,
                                ResourceKind::Nodes,
                                &t,
                                cx,
                            ))
                            .child(self.metric_tile(
                                "m-net",
                                "network",
                                "Services & Ingress",
                                format!("{} / {}", ov.services_total, ov.ingresses_total),
                                if ov.services_total > 0 { 1.0 } else { 0.0 },
                                t.ok,
                                ResourceKind::Services,
                                &t,
                                cx,
                            ))
                            .child(self.metric_tile(
                                "m-helm",
                                "helm",
                                "Helm & CRDs",
                                format!("{} / {}", ov.helm_total, ov.crds_total),
                                if ov.helm_total + ov.crds_total > 0 { 1.0 } else { 0.0 },
                                t.violet,
                                ResourceKind::HelmReleases,
                                &t,
                                cx,
                            )),
                    ),
            )
            // Bottom Split Row: Attention / Pod Breakdown (Light Pane) + Obsidian Live Events & CLI (`.scripting-card` Dark Pane!)
            .child(
                div()
                    .flex()
                    .gap(t.pane_gap)
                    .flex_1()
                    .min_h(px(280.0))
                    // Left: Workload Attention & Quick Namespace Jump
                    .child(
                        qubit_pane(&t)
                            .flex_1()
                            .p(px(20.0))
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(15.0))
                                            .text_color(t.ink)
                                            .child("Workloads Needing Attention"),
                                    )
                                    .child(
                                        qubit_status_pill(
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
                                        ),
                                    ),
                            )
                            .child(if self.loading && ov.pods_total == 0 {
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(6.0))
                                    .py(px(24.0))
                                    .child(qubit_spinner(24.0, t.violet, window, cx))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.ink)
                                            .child(format!("Connecting to `{ctx_name}`…")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(t.muted)
                                            .child("Fetching nodes, workloads, services, Helm releases, and events in parallel."),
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
                                    .py(px(24.0))
                                    .child(qubit_icon("circle-check", 24.0, t.ok))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.ink)
                                            .child("Every pod in this cluster is healthy."),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(t.muted)
                                            .child("No CrashLoopBackOff, Failed, or Pending pods detected."),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .children(unhealthy_pods.into_iter().enumerate().map(|(i, pod)| {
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
                                            .hover(|s| s.border_color(t.rule_strong))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.active_kind = ResourceKind::Pods;
                                                this.select_resource_by_uid(&uid, window, cx);
                                            }))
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
                                    }))
                                    .into_any_element()
                            }),
                    )
                    // Right: Obsidian Showcase Card (`.scripting-card` 1:1 from Qubit design system!)
                    .child(
                        qubit_obsidian_pane(&t)
                            .flex_1()
                            .p(px(20.0))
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
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(qubit_icon("terminal", 15.0, t.code_ok()))
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_size(px(14.5))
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
                            // Recent events feed in obsidian monospace
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .flex_1()
                                    .overflow_hidden()
                                    .children(recent_events.into_iter().enumerate().map(|(i, ev)| {
                                        let is_warn = ev.status == "Warning";
                                        let badge_col = if is_warn { t.code_fn() } else { t.code_ok() };
                                        let uid = ev.uid.clone();
                                        div()
                                            .id(("obs-evt", i))
                                            .flex()
                                            .items_baseline()
                                            .gap(px(8.0))
                                            .px(px(8.0))
                                            .py(px(5.0))
                                            .rounded(px(7.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(alpha(t.obsidian_ink, 0.06)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.active_kind = ResourceKind::Events;
                                                this.select_resource_by_uid(&uid, window, cx);
                                            }))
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
                                    })),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn metric_tile(
        &self,
        id: &'static str,
        icon: &'static str,
        title: &'static str,
        value: String,
        ratio: f32,
        accent: gpui::Hsla,
        target_kind: ResourceKind,
        t: &QubitTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        qubit_card(t)
            .id(id)
            .flex_1()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(|s| s.bg(t.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_kind(target_kind, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(qubit_icon(icon, 17.0, t.ink_soft))
                    .child(div().size(px(6.5)).rounded(px(999.0)).bg(accent)),
            )
            .child(
                div()
                    .font_family(FONT_SANS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(22.0))
                    .line_height(px(26.0))
                    .text_color(t.ink)
                    .child(value),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.muted)
                    .child(title),
            )
            .child(qubit_meter_bar(ratio, accent, t))
    }
}

trait FontSizeExt: Styled {
    fn font_size_12(self) -> Self {
        self.text_size(px(12.0))
    }
}
impl FontSizeExt for gpui::Stateful<gpui::Div> {}
