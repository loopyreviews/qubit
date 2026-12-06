//! Per-container usage in the pod inspector: CPU, memory and disk against each container's
//! request and limit, sparklines over 1h / 6h / 24h, CFS throttling, OOM risk and volume fill.
//! Data comes from `qubit_kube::metrics` (Prometheus or VictoriaMetrics when the cluster runs
//! one, metrics-server otherwise, with the history kept here).

use crate::workspace::{Workspace, tokio_rt};
use gpui::{AnyElement, Context, FontWeight, Hsla, SharedString, div, prelude::*};
use qubit_kube::metrics::{self, ContainerUsage, MetricsSource, PodUsage, Range, SourceKind};
use qubit_kube::{ContainerSummary, ResourceKind, ResourceRow, parse_cpu_cores, parse_memory_gib};
use qubit_ui::{FONT_MONO, FONT_SANS, QubitTheme, alpha, hex, qubit_card, spx as px};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const REFRESH: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct UsageState {
    pub current: Option<(String, Range, Instant, PodUsage)>,
    inflight: Option<(String, Range)>,
    /// Detection result per kube context (`None` inside = looked, found nothing).
    sources: HashMap<String, Option<MetricsSource>>,
    pub range: Range,
    /// metrics-server has no history; keep the last hour of samples per container here.
    history: HashMap<(String, String), VecDeque<(f64, f64)>>,
}

impl Workspace {
    /// Fetch usage for the inspected pod when it changes, the range changes, or it is 15s old.
    pub(crate) fn ensure_pod_usage(&mut self, row: &ResourceRow, cx: &mut Context<Self>) {
        if row.kind != ResourceKind::Pods {
            return;
        }
        let range = self.usage.range;
        let fresh = self
            .usage
            .current
            .as_ref()
            .is_some_and(|(uid, r, at, _)| *uid == row.uid && *r == range && at.elapsed() < REFRESH);
        let busy = self.usage.inflight.as_ref().is_some_and(|(uid, r)| *uid == row.uid && *r == range);
        if fresh || busy {
            return;
        }
        let context = self.active_context_name();
        let is_demo = self.is_demo_active();
        let source = self.usage.sources.get(&context).cloned();
        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        let pod = row.name.clone();
        let node = row.raw_json.pointer("/spec/nodeName").and_then(|v| v.as_str()).map(String::from);
        let containers: Vec<String> = row.containers.iter().map(|c| c.name.clone()).collect();
        let uid = row.uid.clone();
        self.usage.inflight = Some((uid.clone(), range));

        let (tx, rx) = futures::channel::oneshot::channel();
        let ctx2 = context.clone();
        tokio_rt().spawn(async move {
            let res = metrics::pod_usage(&ctx2, is_demo, &ns, &pod, node.as_deref(), &containers, range, source).await;
            let _ = tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| {
                ws.usage.inflight = None;
                if let Ok((mut usage, src)) = res {
                    let fallback = src.as_ref().is_some_and(|s| s.kind == SourceKind::MetricsServer);
                    ws.usage.sources.insert(context, src);
                    if fallback {
                        for c in &mut usage.containers {
                            let h = ws.usage.history.entry((uid.clone(), c.name.clone())).or_default();
                            if let (Some(cpu), Some(mem)) = (c.cpu_cores, c.mem_bytes) {
                                h.push_back((cpu, mem));
                                while h.len() > 240 {
                                    h.pop_front();
                                }
                            }
                            c.cpu_series = h.iter().map(|x| x.0).collect();
                            c.mem_series = h.iter().map(|x| x.1).collect();
                        }
                    }
                    ws.usage.current = Some((uid, range, Instant::now(), usage));
                } else {
                    // Try again on the next refresh rather than hammering a failing cluster.
                    ws.usage.current = Some((uid, range, Instant::now(), PodUsage::default()));
                }
                cx.notify();
            });
            // Wake up to refresh while the pod stays open.
            cx.background_executor().timer(REFRESH).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn usage_for(&self, row: &ResourceRow) -> Option<&PodUsage> {
        self.usage
            .current
            .as_ref()
            .filter(|(uid, _, _, u)| *uid == row.uid && !u.containers.is_empty())
            .map(|(_, _, _, u)| u)
    }

    /// This pod's first usage fetch is in flight on a cluster known to report usage, so its
    /// containers hold a place for the bars instead of growing them in a moment later.
    pub(crate) fn usage_pending(&self, row: &ResourceRow) -> bool {
        self.usage_for(row).is_none()
            && self.usage.inflight.as_ref().is_some_and(|(uid, _)| *uid == row.uid)
            && self.usage.sources.get(&self.active_context_name()).is_some_and(|s| s.is_some())
    }

    /// The 1h / 6h / 24h switch beside the Containers title.
    pub(crate) fn usage_range_switch(&self, t: &QubitTheme, cx: &mut Context<Self>) -> AnyElement {
        let current = self.usage.range;
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(999.0))
            .bg(t.pill_secondary)
            .children(Range::ALL.into_iter().map(|r| {
                let on = r == current;
                div()
                    .id(SharedString::from(format!("usage-range-{}", r.label())))
                    .px(px(8.0))
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .rounded(px(999.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.card))
                    .font_family(FONT_SANS)
                    .text_size(px(11.0))
                    .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                    .text_color(if on { t.ink } else { t.muted })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.usage.range = r;
                        cx.notify();
                    }))
                    .child(r.label())
            }))
            .into_any_element()
    }
}

/// CPU, memory and disk for one container, each against its request and limit.
/// CPU and memory meters in outline while their numbers load.
pub(crate) fn usage_skeleton(t: &QubitTheme) -> AnyElement {
    let c = qubit_ui::bone_color(t);
    let meter = |label: &'static str, w: f32| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(label)
                    .child(qubit_ui::bone(w, 8.0, c)),
            )
            .child(div().h(px(6.0)).w_full().rounded(px(999.0)).bg(c))
    };
    div().flex().flex_col().gap(px(8.0)).pt(px(2.0)).child(meter("CPU", 84.0)).child(meter("Memory", 104.0)).into_any_element()
}

pub(crate) fn container_usage(c: &ContainerSummary, u: &ContainerUsage, row: &ResourceRow, t: &QubitTheme) -> AnyElement {
    let spec = container_spec(row, &c.name);
    let cpu_req = quantity(&c.cpu_req).map(parse_cpu_cores).filter(|v| *v > 0.0);
    let cpu_lim = quantity(&c.cpu_lim).map(parse_cpu_cores).filter(|v| *v > 0.0);
    let mem_req = quantity(&c.mem_req).map(|s| parse_memory_gib(s) * GIB).filter(|v| *v > 0.0);
    let mem_lim = quantity(&c.mem_lim).map(|s| parse_memory_gib(s) * GIB).filter(|v| *v > 0.0);
    let eph = |k: &str| {
        spec.and_then(|s| s.pointer(&format!("/resources/{k}/ephemeral-storage")))
            .and_then(|v| v.as_str())
            .map(|s| parse_memory_gib(s) * GIB)
            .filter(|v| *v > 0.0)
    };

    let mem_ratio = match (u.mem_bytes, mem_lim) {
        (Some(m), Some(l)) => Some(m / l),
        _ => None,
    };
    let throttled = u.throttled.filter(|v| *v >= 0.01);
    let oom = last_oom(row, &c.name);

    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .pt(px(2.0))
        .when(throttled.is_some() || mem_ratio.is_some_and(|r| r >= 0.9) || oom.is_some(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.0))
                    .when_some(throttled, |d, v| {
                        let col = if v >= 0.25 { t.err } else if v >= 0.05 { hex(0xff7a1a) } else { t.muted };
                        d.child(badge(format!("Throttled {:.0}%", v * 100.0), col))
                    })
                    .when(mem_ratio.is_some_and(|r| r >= 0.9), |d| d.child(badge("OOM risk", t.err)))
                    .when_some(oom, |d, ago| d.child(badge(format!("OOMKilled {ago}"), hex(0x9b1c1c)))),
            )
        })
        .child(meter(
            "CPU",
            u.cpu_cores,
            cpu_req,
            cpu_lim,
            fmt_cpu,
            &u.cpu_series,
            t.blue,
            t,
        ))
        .child(meter(
            "Memory",
            u.mem_bytes,
            mem_req,
            mem_lim,
            fmt_bytes,
            &u.mem_series,
            t.accent,
            t,
        ))
        .when(u.disk_bytes.is_some(), |d| {
            d.child(meter("Disk", u.disk_bytes, eph("requests"), eph("limits"), fmt_bytes, &[], t.amber, t))
        })
        .into_any_element()
}

/// Volume fill and network for the pod, under the containers.
pub(crate) fn pod_extras(u: &PodUsage, t: &QubitTheme) -> Option<AnyElement> {
    if u.volumes.is_empty() && u.net_rx.is_none() {
        return None;
    }
    Some(
        qubit_card(t)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            .when_some(u.net_rx.zip(u.net_tx), |d, (rx, tx)| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.0))
                        .child(div().text_color(t.muted).child("Network"))
                        .child(
                            div()
                                .flex()
                                .gap(px(10.0))
                                .font_family(FONT_MONO)
                                .text_size(px(11.5))
                                .text_color(t.ink)
                                .child(format!("↓ {}/s", fmt_bytes(rx)))
                                .child(format!("↑ {}/s", fmt_bytes(tx))),
                        ),
                )
            })
            .children(u.volumes.iter().map(|v| {
                let label = v.pvc.clone().unwrap_or_else(|| v.name.clone());
                meter_owned(label, Some(v.used_bytes), None, Some(v.capacity_bytes).filter(|c| *c > 0.0), fmt_bytes, &[], t.amber, t)
            }))
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn meter(
    label: &'static str,
    used: Option<f64>,
    request: Option<f64>,
    limit: Option<f64>,
    fmt: fn(f64) -> String,
    series: &[f64],
    color: Hsla,
    t: &QubitTheme,
) -> gpui::Div {
    meter_owned(label.to_string(), used, request, limit, fmt, series, color, t)
}

/// One labelled bar: used against the limit (or the request when there is no limit), a tick at
/// the request, and a sparkline of the range underneath.
#[allow(clippy::too_many_arguments)]
fn meter_owned(
    label: String,
    used: Option<f64>,
    request: Option<f64>,
    limit: Option<f64>,
    fmt: fn(f64) -> String,
    series: &[f64],
    color: Hsla,
    t: &QubitTheme,
) -> gpui::Div {
    let scale = limit.or(request);
    let ratio = match (used, scale) {
        (Some(u), Some(s)) if s > 0.0 => Some((u / s) as f32),
        _ => None,
    };
    let bar_col = if ratio.is_some_and(|r| r >= 0.9) { t.err } else { color };
    let value = match (used, request, limit) {
        (None, ..) => "—".to_string(),
        (Some(u), _, Some(l)) => format!("{} of {}", fmt(u), fmt(l)),
        (Some(u), Some(r), None) => format!("{} of {} req", fmt(u), fmt(r)),
        (Some(u), None, None) => fmt(u),
    };
    let req_tick = match (request, limit) {
        (Some(r), Some(l)) if l > 0.0 && r < l => Some((r / l) as f32),
        _ => None,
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
                .gap(px(8.0))
                .text_size(px(12.0))
                .child(div().min_w_0().truncate().text_color(t.muted).child(label))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(div().text_color(t.ink).child(value))
                        .when_some(ratio, |d, r| d.child(div().text_color(t.muted).child(format!("{:.0}%", r * 100.0)))),
                ),
        )
        .when(scale.is_some(), |d| {
            d.child(
                div()
                    .relative()
                    .w_full()
                    .h(px(5.0))
                    .rounded(px(999.0))
                    .bg(t.pill_secondary)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(gpui::relative(ratio.unwrap_or(0.0).clamp(0.0, 1.0).max(if ratio.unwrap_or(0.0) > 0.0 { 0.02 } else { 0.0 })))
                            .rounded(px(999.0))
                            .bg(bar_col),
                    )
                    .when_some(req_tick, |d, r| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(-2.0))
                                .left(gpui::relative(r.clamp(0.0, 1.0)))
                                .w(px(2.0))
                                .h(px(9.0))
                                .rounded(px(1.0))
                                .bg(t.ink_soft),
                        )
                    }),
            )
        })
        .when(series.len() >= 2, |d| d.child(sparkline(series, color)))
}

/// Thin columns, one per sample, scaled to the range's own peak so the shape reads; the bar
/// above already shows headroom against the limit.
fn sparkline(series: &[f64], color: Hsla) -> gpui::Div {
    let peak = series.iter().cloned().fold(0.0f64, f64::max);
    let top = (peak * 1.1).max(1e-9);
    let n = series.len().min(60);
    let step = series.len() as f64 / n as f64;
    div()
        .h(px(22.0))
        .w_full()
        .flex()
        .items_end()
        .gap(px(1.0))
        .children((0..n).map(|i| {
            let v = series[((i as f64) * step) as usize];
            let h = ((v / top) as f32).clamp(0.0, 1.0);
            div()
                .flex_1()
                .h(gpui::relative(h.max(0.04)))
                .rounded_t(px(1.5))
                .bg(alpha(color, if i + 1 == n { 0.95 } else { 0.45 }))
        }))
}

/// A request or limit as written, or `None` when unset.
fn quantity(s: &str) -> Option<&str> {
    (s != "—" && !s.is_empty()).then_some(s)
}

fn badge(label: impl Into<SharedString>, bg: Hsla) -> gpui::Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(bg)
        .font_family(FONT_SANS)
        .font_weight(FontWeight::BOLD)
        .text_size(px(10.5))
        .text_color(hex(0xffffff))
        .child(label.into())
}

fn container_spec<'a>(row: &'a ResourceRow, name: &str) -> Option<&'a serde_json::Value> {
    row.raw_json
        .pointer("/spec/containers")?
        .as_array()?
        .iter()
        .find(|c| c.get("name").and_then(|v| v.as_str()) == Some(name))
}

/// "2h ago" when the container's previous run was OOMKilled.
fn last_oom(row: &ResourceRow, name: &str) -> Option<String> {
    let st = row
        .raw_json
        .pointer("/status/containerStatuses")?
        .as_array()?
        .iter()
        .find(|c| c.get("name").and_then(|v| v.as_str()) == Some(name))?;
    let term = st.pointer("/lastState/terminated")?;
    if term.get("reason").and_then(|v| v.as_str()) != Some("OOMKilled") {
        return None;
    }
    let at = term.get("finishedAt").and_then(|v| v.as_str())?;
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    let secs = (chrono::Utc::now() - at.with_timezone(&chrono::Utc)).num_seconds().max(0);
    Some(match secs {
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    })
}

fn fmt_cpu(cores: f64) -> String {
    if cores < 0.001 {
        format!("{:.1}m", cores * 1000.0)
    } else if cores < 1.0 {
        format!("{:.0}m", cores * 1000.0)
    } else {
        format!("{cores:.2}")
    }
}

fn fmt_bytes(b: f64) -> String {
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.0} MiB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KiB", b / 1024.0)
    } else {
        format!("{b:.0} B")
    }
}
