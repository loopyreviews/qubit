//! Port forwards started from Qubit: the "Port Forwards" view (Network group) and an HTTP
//! benchmark against a forward.

use super::modals::{KaModal, kind_word, parse_count, status_badge};
use crate::ssh::modal::Sheet;
use crate::ssh::widgets::{
    Tone, badge, btn, bytes, empty_state, error_line, form_field, green, icon_btn, list_page, list_row,
    page_header, red, row_settle, status_dot, yellow,
};
use crate::workspace::Workspace;
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_kube::ResourceKind;
use qubit_kube::portforward::{self, ForwardHandle, ForwardRequest, ForwardState};
use qubit_ui::{Ease, FONT_MONO, QubitTheme, Transition, qubit_icon, qubit_spinner, spx as px, tween, tween_from};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use web_time::{Duration, Instant};

pub struct Forward {
    pub id: u64,
    pub context: String,
    pub kind: ResourceKind,
    pub namespace: String,
    pub name: String,
    pub remote_port: u16,
    pub handle: ForwardHandle,
    pub bench: Option<Bench>,
}

impl Forward {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.handle.local_port)
    }
}

// ---------------------------------------------------------------------------------------------
// Benchmark
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct BenchConfig {
    pub requests: u64,
    pub concurrency: u64,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BenchResult {
    pub total: usize,
    /// Requests that got no HTTP response (refused, reset, timed out).
    pub errors: usize,
    pub elapsed: Duration,
    pub rps: f64,
    pub p50: Duration,
    pub p90: Duration,
    pub p99: Duration,
    pub codes: BTreeMap<u16, usize>,
    pub first_error: Option<String>,
}

pub struct Bench {
    pub config: BenchConfig,
    pub done: Arc<AtomicU64>,
    pub running: bool,
    pub result: Option<BenchResult>,
    pub error: Option<String>,
}

/// Nearest-rank percentile of sorted samples (`q` in 0..=100).
pub fn percentile(sorted: &[Duration], q: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = ((q / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// One sample per request: its status code (None when it failed before a response) and latency.
pub fn summarize(samples: &[(Result<u16, String>, Duration)], elapsed: Duration) -> BenchResult {
    let mut codes = BTreeMap::new();
    let mut lat: Vec<Duration> = Vec::with_capacity(samples.len());
    let mut errors = 0;
    let mut first_error = None;
    for (res, d) in samples {
        match res {
            Ok(code) => {
                *codes.entry(*code).or_insert(0) += 1;
                lat.push(*d);
            }
            Err(e) => {
                errors += 1;
                first_error.get_or_insert_with(|| e.clone());
            }
        }
    }
    lat.sort();
    let secs = elapsed.as_secs_f64();
    BenchResult {
        total: samples.len(),
        errors,
        elapsed,
        rps: if secs > 0.0 { lat.len() as f64 / secs } else { 0.0 },
        p50: percentile(&lat, 50.0),
        p90: percentile(&lat, 90.0),
        p99: percentile(&lat, 99.0),
        codes,
        first_error,
    }
}

/// `/x`, `x` and `` all become a path on the forward's URL.
pub fn bench_url(port: u16, path: &str) -> String {
    let p = path.trim();
    let p = if p.starts_with('/') { p.to_string() } else { format!("/{p}") };
    format!("http://127.0.0.1:{port}{p}")
}

#[cfg(not(target_family = "wasm"))]
fn is_connect(e: &reqwest::Error) -> bool {
    e.is_connect()
}

#[cfg(target_family = "wasm")]
fn is_connect(_: &reqwest::Error) -> bool {
    false
}

fn short_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "Timed out".into()
    } else if cfg!(not(target_family = "wasm")) && is_connect(e) {
        "Connection refused".into()
    } else {
        let mut s = e.to_string();
        let mut src = std::error::Error::source(e);
        while let Some(inner) = src {
            s = inner.to_string();
            src = inner.source();
        }
        s
    }
}

async fn run_bench(url: String, cfg: BenchConfig, done: Arc<AtomicU64>) -> Result<BenchResult, String> {
    let builder = reqwest::Client::builder();
    // The browser's fetch has neither (and can't reach a forward on this Mac anyway).
    #[cfg(not(target_family = "wasm"))]
    let builder = builder.timeout(Duration::from_secs(10)).pool_max_idle_per_host(cfg.concurrency as usize);
    let client = builder
        .build()
        .map_err(|e| e.to_string())?;
    let next = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let workers = (0..cfg.concurrency.min(cfg.requests)).map(|_| {
        let (client, url, next, done) = (client.clone(), url.clone(), next.clone(), done.clone());
        let n = cfg.requests;
        crate::workspace::tokio_rt().spawn(async move {
            let mut out = Vec::new();
            while next.fetch_add(1, Ordering::Relaxed) < n {
                let t0 = Instant::now();
                let res = match client.get(&url).send().await {
                    Ok(resp) => {
                        let code = resp.status().as_u16();
                        // Read the body so the connection is reused and latency is end to end.
                        let _ = resp.bytes().await;
                        Ok(code)
                    }
                    Err(e) => Err(short_error(&e)),
                };
                out.push((res, t0.elapsed()));
                done.fetch_add(1, Ordering::Relaxed);
            }
            out
        })
    });
    let mut samples = Vec::new();
    for w in futures::future::join_all(workers).await {
        samples.extend(w.map_err(|e| e.to_string())?);
    }
    Ok(summarize(&samples, started.elapsed()))
}

fn ms(d: Duration) -> String {
    let v = d.as_secs_f64() * 1000.0;
    if v < 10.0 { format!("{v:.1} ms") } else { format!("{v:.0} ms") }
}

impl Workspace {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ka_start_forward(
        &mut self,
        kind: ResourceKind,
        namespace: String,
        name: String,
        remote_port: u16,
        local_port: u16,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (context, is_demo) = (self.active_context_name(), self.is_demo_active());
        let req = ForwardRequest { context: context.clone(), is_demo, kind, namespace: namespace.clone(), name: name.clone(), remote_port, local_port };
        self.ka.modal_busy = true;
        self.ka_spawn(portforward::start_forward(req), cx, move |ws, res, cx| {
            ws.ka.modal_busy = false;
            match res {
                Ok(handle) => {
                    let id = ws.ka.next_forward_id;
                    ws.ka.next_forward_id += 1;
                    let port = handle.local_port;
                    ws.ka.forwards.push(Forward { id, context, kind, namespace, name, remote_port, handle, bench: None });
                    if matches!(ws.ka.modal, Some(KaModal::PortForward { .. })) {
                        ws.ka.last_modal = ws.ka.modal.take();
                    }
                    ws.show_toast_copy(format!("Forwarding 127.0.0.1:{port} → {remote_port}"), format!("127.0.0.1:{port}"), cx);
                    ws.ka_ensure_tick(cx);
                }
                Err(e) => ws.ka.modal_error = Some(format!("{e:#}")),
            }
        });
        cx.notify();
    }

    /// Repaint once a second while forwards exist so stats and states stay current.
    fn ka_ensure_tick(&mut self, cx: &mut Context<Self>) {
        if self.ka.tick.is_some() {
            return;
        }
        self.ka.tick = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let keep = this.update(cx, |ws, cx| {
                if ws.ka.forwards.is_empty() {
                    ws.ka.tick = None;
                    return false;
                }
                let bench_open = matches!(ws.ka.modal, Some(KaModal::Bench { .. }));
                if ws.active_kind == ResourceKind::PortForwards || bench_open {
                    cx.notify();
                }
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        }));
    }

    pub(crate) fn ka_stop_forward(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.ka.forwards.iter().position(|f| f.id == id) {
            let f = self.ka.forwards.remove(i);
            if matches!(self.ka.modal, Some(KaModal::Bench { id: b }) if b == id) {
                self.ka.modal = None;
            }
            drop(f);
        }
        cx.notify();
    }

    fn ka_copy_url(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(f) = self.ka.forwards.iter().find(|f| f.id == id) else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(f.url()));
        self.ka.copied = Some((id, Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1400)).await;
            let _ = this.update(cx, |ws, cx| {
                if ws.ka.copied.is_some_and(|(c, _)| c == id) {
                    ws.ka.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn ka_open_bench(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.ka.forwards.iter().find(|f| f.id == id).and_then(|f| f.bench.as_ref()).map(|b| b.config.clone());
        self.ka_open_modal(KaModal::Bench { id }, window, cx);
        let i = &self.ka.inputs;
        let (r, c, p) = (i.bench_requests.clone(), i.bench_concurrency.clone(), i.bench_path.clone());
        let (rv, cv, pv) = match cfg {
            Some(c) => (c.requests.to_string(), c.concurrency.to_string(), c.path),
            None => (String::new(), String::new(), String::new()),
        };
        r.update(cx, |x, cx| x.set_text(&rv, cx));
        c.update(cx, |x, cx| x.set_text(&cv, cx));
        p.update(cx, |x, cx| x.set_text(&pv, cx));
    }

    fn bench_inputs(&self, cx: &gpui::App) -> (Result<u64, String>, Result<u64, String>, String) {
        let i = &self.ka.inputs;
        (
            parse_count(i.bench_requests.read(cx).text(), 200, 1..=100_000),
            parse_count(i.bench_concurrency.read(cx).text(), 10, 1..=256),
            i.bench_path.read(cx).text().trim().to_string(),
        )
    }

    pub(crate) fn ka_run_bench(&mut self, id: u64, cx: &mut Context<Self>) {
        let (Ok(requests), Ok(concurrency), path) = self.bench_inputs(cx) else {
            cx.notify();
            return;
        };
        let Some(f) = self.ka.forwards.iter_mut().find(|f| f.id == id) else { return };
        if f.bench.as_ref().is_some_and(|b| b.running) {
            return;
        }
        let config = BenchConfig { requests, concurrency, path: if path.is_empty() { "/".into() } else { path } };
        let done = Arc::new(AtomicU64::new(0));
        let url = bench_url(f.handle.local_port, &config.path);
        f.bench = Some(Bench { config: config.clone(), done: done.clone(), running: true, result: None, error: None });
        self.ka_spawn(run_bench(url, config, done), cx, move |ws, res, cx| {
            if let Some(b) = ws.ka.forwards.iter_mut().find(|f| f.id == id).and_then(|f| f.bench.as_mut()) {
                b.running = false;
                match res {
                    Ok(r) => b.result = Some(r),
                    Err(e) => b.error = Some(e),
                }
            }
            cx.notify();
        });
        self.ka_ensure_tick(cx);
        cx.notify();
    }

    pub(crate) fn ka_bench_sheet(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let Some(f) = self.ka.forwards.iter().find(|f| f.id == id) else {
            return Sheet::new("Benchmark").line("This forward was stopped.").width(460.0);
        };
        let title = format!("Benchmark {}", f.name);
        let route = format!("127.0.0.1:{} → {}", f.handle.local_port, f.remote_port);
        let (req, conc, _) = self.bench_inputs(cx);
        let ok = req.is_ok() && conc.is_ok();
        let attempted = self.ka.attempted;
        let inputs = &self.ka.inputs;
        let fields = div()
            .flex()
            .gap(px(10.0))
            .child(div().w(px(110.0)).child(form_field(
                "Requests",
                self.ka_field(&inputs.bench_requests, None, req.clone().err().filter(|_| attempted), window, cx),
                &t,
            )))
            .child(div().w(px(110.0)).child(form_field(
                "Concurrency",
                self.ka_field(&inputs.bench_concurrency, None, conc.clone().err().filter(|_| attempted), window, cx),
                &t,
            )))
            .child(div().flex_1().min_w_0().child(form_field(
                "Path",
                self.ka_field(&inputs.bench_path, None, None, window, cx),
                &t,
            )));
        let bench = f.bench.as_ref();
        let running = bench.is_some_and(|b| b.running);
        let mut body = div().flex().flex_col().gap(px(14.0)).child(fields);
        if let Some(b) = bench {
            if b.running {
                let n = b.done.load(Ordering::Relaxed);
                let p = tween("ka-bench-bar", n as f32 / b.config.requests.max(1) as f32, Transition::MICRO, window);
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(qubit_spinner(12.0, t.muted, window, cx))
                                .child(div().text_size(px(12.0)).text_color(t.ink_soft).child(format!("{n} of {}", b.config.requests))),
                        )
                        .child(
                            div()
                                .h(px(5.0))
                                .rounded(px(999.0))
                                .bg(t.pill_secondary)
                                .overflow_hidden()
                                .child(div().h_full().w(gpui::relative(p.clamp(0.0, 1.0))).rounded(px(999.0)).bg(green())),
                        ),
                );
            } else if let Some(r) = &b.result {
                body = body.child(bench_results(r, &t, window));
            } else if let Some(e) = &b.error {
                body = body.child(error_line(e.clone()));
            }
        }
        let has_result = bench.is_some_and(|b| b.result.is_some() || b.error.is_some());
        let mut sheet = Sheet::new(title)
            .line(route)
            .body(body)
            .primary(if has_result { "Run again" } else { "Run" }, Tone::Primary, ok && !running)
            .width(500.0);
        sheet.cancel = "Close".into();
        if running {
            sheet.busy = false;
        }
        sheet
    }

    // ---------------------------------------------------------------------------------------------
    // View
    // ---------------------------------------------------------------------------------------------

    pub(crate) fn render_port_forwards(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let enter = tween_from("ka-pf-enter", 0.0, 1.0, Transition::ms(260, Ease::SWIFT), window);
        let settle = enter;
        let active_ctx = self.active_context_name();
        let q = self.filter_query.trim().to_ascii_lowercase();
        let live = self.ka.forwards.iter().filter(|f| f.handle.stats.state() == ForwardState::Active).count();
        let header = page_header(
            "Port Forwards",
            Some(if live > 0 { format!("{live} active") } else { self.ka.forwards.len().to_string() }),
            enter,
            vec![],
            &t,
        );
        if self.ka.forwards.is_empty() {
            return list_page(
                header,
                empty_state(
                    "arrows-exchange",
                    "No port forwards",
                    Some("Start one from a pod, service or workload's menu.".into()),
                    None,
                    &t,
                ),
                &t,
            )
            .into_any_element();
        }
        let copied = self.ka.copied.map(|(id, _)| id);
        let items: Vec<AnyElement> = self
            .ka
            .forwards
            .iter()
            .filter(|f| {
                let hay = format!("{} {} {} {}", f.name, f.namespace, f.handle.local_port, f.remote_port).to_ascii_lowercase();
                q.is_empty() || q.split_whitespace().all(|w| hay.contains(w))
            })
            .enumerate()
            .map(|(ix, f)| {
                let id = f.id;
                let st = f.handle.stats.state();
                let s = &f.handle.stats;
                let (active, total) = (s.active.load(Ordering::Relaxed), s.total.load(Ordering::Relaxed));
                let (down, up) = (s.bytes_in.load(Ordering::Relaxed), s.bytes_out.load(Ordering::Relaxed));
                let target = s.target();
                let busy = matches!(st, ForwardState::Starting | ForwardState::Reconnecting(_));
                let dot = match &st {
                    ForwardState::Active => green(),
                    ForwardState::Failed(_) => red(),
                    _ => t.muted,
                };
                let problem = match &st {
                    ForwardState::Reconnecting(m) => Some((m.clone(), qubit_ui::hex(0xb7791f))),
                    ForwardState::Failed(m) => Some((m.clone(), red())),
                    _ => None,
                };
                let route = match &target {
                    Some((pod, port)) => format!("127.0.0.1:{} → {pod}:{port}", f.handle.local_port),
                    None => format!("127.0.0.1:{} → {}", f.handle.local_port, f.remote_port),
                };
                let other_ctx = (f.context != active_ctx).then(|| f.context.clone());
                let running = f.bench.as_ref().is_some_and(|b| b.running);
                let row = list_row(SharedString::from(format!("ka-pf-{id}")), &t)
                    .h(px(52.0))
                    .child(if busy {
                        qubit_spinner(10.0, t.muted, window, cx).into_any_element()
                    } else {
                        status_dot(dot, 8.0).into_any_element()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(f.name.clone()))
                                    .child(badge(kind_word(f.kind).to_uppercase(), kind_color(f.kind, &t), gpui::white(), None))
                                    .child(div().flex_shrink_0().text_size(px(11.5)).text_color(t.muted).child(f.namespace.clone()))
                                    .when_some(other_ctx, |d, c| d.child(div().flex_shrink_0().text_size(px(11.5)).text_color(t.muted).child(format!("· {c}")))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(div().flex_shrink_0().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.ink_soft).child(route))
                                    .when_some(problem, |d, (m, c)| d.child(div().min_w_0().truncate().text_size(px(11.5)).text_color(c).child(m))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .text_size(px(11.5))
                            .text_color(t.ink_soft)
                            .child(stat("plug-connected", format!("{active}/{total}"), &t))
                            .child(stat("arrow-up", bytes(up), &t))
                            .child(stat("arrow-down", bytes(down), &t)),
                    )
                    .child(
                        icon_btn(SharedString::from(format!("ka-pf-copy-{id}")), if copied == Some(id) { "check" } else { "copy" }, &t)
                            .on_click(cx.listener(move |this, _, _, cx| this.ka_copy_url(id, cx))),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                icon_btn(SharedString::from(format!("ka-pf-bench-{id}")), "gauge", &t)
                                    .on_click(cx.listener(move |this, _, window, cx| this.ka_open_bench(id, window, cx))),
                            )
                            .when(running, |d| d.child(div().absolute().top(px(3.0)).right(px(3.0)).child(status_dot(yellow(), 6.0)))),
                    )
                    .child(
                        btn(SharedString::from(format!("ka-pf-open-{id}")), "Open", Some("world"), Tone::Secondary, true, &t).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(f) = this.ka.forwards.iter().find(|f| f.id == id) {
                                    cx.open_url(&f.url());
                                }
                            },
                        )),
                    )
                    .child(
                        btn(SharedString::from(format!("ka-pf-stop-{id}")), "Stop", Some("player-stop"), Tone::Danger, true, &t)
                            .on_click(cx.listener(move |this, _, _, cx| this.ka_stop_forward(id, cx))),
                    );
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        if items.is_empty() {
            return list_page(header, empty_state("search", "No forwards match", None, None, &t), &t).into_any_element();
        }
        list_page(header, div().id("ka-pf-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(items), &t).into_any_element()
    }
}

fn stat(icon: &'static str, v: String, t: &QubitTheme) -> gpui::Div {
    div().flex().items_center().gap(px(4.0)).child(qubit_icon(icon, 11.0, t.muted)).child(v)
}

fn kind_color(kind: ResourceKind, t: &QubitTheme) -> gpui::Hsla {
    match kind {
        ResourceKind::Pods => t.blue,
        ResourceKind::Services => t.accent,
        _ => t.amber,
    }
}

fn bench_results(r: &BenchResult, t: &QubitTheme, window: &mut Window) -> gpui::Div {
    let p = tween_from("ka-bench-res", 0.0, 1.0, Transition::PANEL, window);
    let tile = |label: &'static str, value: String| {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(t.pane)
            .child(div().text_size(px(11.5)).text_color(t.muted).child(label))
            .child(div().font_family(FONT_MONO).text_size(px(16.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(value))
    };
    let rps = if r.rps >= 100.0 { format!("{:.0}", r.rps) } else { format!("{:.1}", r.rps) };
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .opacity(p)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(tile("Req/s", rps))
                .child(tile("p50", ms(r.p50)))
                .child(tile("p90", ms(r.p90)))
                .child(tile("p99", ms(r.p99))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .children(r.codes.iter().map(|(code, n)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(status_badge(*code))
                        .child(div().text_size(px(12.0)).text_color(t.ink_soft).child(format!("× {n}")))
                }))
                .when(r.errors > 0, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(badge("ERROR", red(), gpui::white(), None))
                            .child(div().text_size(px(12.0)).text_color(t.ink_soft).child(format!("× {}", r.errors))),
                    )
                })
                .child(div().flex_1())
                .child(div().text_size(px(11.5)).text_color(t.muted).child(format!("{} in {:.2}s", r.total, r.elapsed.as_secs_f64()))),
        )
        .when_some(r.first_error.clone(), |d, e| d.child(error_line(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let v: Vec<Duration> = (1..=100).map(d).collect();
        assert_eq!(percentile(&v, 50.0), d(50));
        assert_eq!(percentile(&v, 90.0), d(90));
        assert_eq!(percentile(&v, 99.0), d(99));
        assert_eq!(percentile(&[d(7)], 99.0), d(7));
        assert_eq!(percentile(&[], 50.0), Duration::ZERO);
    }

    #[test]
    fn summary_counts_codes_and_errors() {
        let samples = vec![
            (Ok(200), d(10)),
            (Ok(200), d(20)),
            (Ok(503), d(30)),
            (Err("Connection refused".to_string()), d(1)),
        ];
        let r = summarize(&samples, Duration::from_secs(1));
        assert_eq!(r.total, 4);
        assert_eq!(r.errors, 1);
        assert_eq!(r.codes.get(&200), Some(&2));
        assert_eq!(r.codes.get(&503), Some(&1));
        assert_eq!(r.p50, d(20));
        assert_eq!(r.p99, d(30));
        assert!((r.rps - 3.0).abs() < 1e-9, "failed requests don't count towards throughput");
        assert_eq!(r.first_error.as_deref(), Some("Connection refused"));
    }

    #[test]
    fn bench_urls_always_have_a_leading_slash() {
        assert_eq!(bench_url(8080, ""), "http://127.0.0.1:8080/");
        assert_eq!(bench_url(8080, "healthz"), "http://127.0.0.1:8080/healthz");
        assert_eq!(bench_url(8080, " /api?x=1 "), "http://127.0.0.1:8080/api?x=1");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn benchmarks_the_demo_forward() {
        let handle = portforward::start_forward(ForwardRequest {
            context: "demo".into(),
            is_demo: true,
            kind: ResourceKind::Services,
            namespace: "default".into(),
            name: "web".into(),
            remote_port: 80,
            local_port: 0,
        })
        .await
        .unwrap();
        let done = Arc::new(AtomicU64::new(0));
        let cfg = BenchConfig { requests: 40, concurrency: 4, path: "/".into() };
        let r = run_bench(bench_url(handle.local_port, "/"), cfg, done.clone()).await.unwrap();
        assert_eq!(done.load(Ordering::Relaxed), 40);
        assert_eq!(r.codes.get(&200), Some(&40), "{r:?}");
        assert_eq!(r.errors, 0);
    }
}
