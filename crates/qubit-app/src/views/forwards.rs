//! Kubernetes port forwards: right-click a service, workload or pod → Port forward, and it is
//! reachable at `<name>.<namespace>.qubit` on its own loopback address (127.77.0.x) once the
//! one-time macOS helper is set up, or on 127.0.0.1 until then. On macOS the address is added to
//! lo0 when the forward starts and removed when it stops. Forwards follow their pods
//! (see `qubit_kube::forward`), so a rollout never breaks one.

use crate::workspace::{Workspace, tokio_rt};
use gpui::{ClipboardItem, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_kube::ResourceKind;
use qubit_kube::dns::{DnsTable, serve_dns};
use qubit_kube::forward::{ForwardHandle, ForwardPlan, plan_forward, start_forward};
use qubit_kube::loopback;
use qubit_ui::{FONT_MONO, FONT_SANS, QubitTheme, alpha, hex, qubit_icon, qubit_pane, spx as px};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub struct KubeForward {
    pub id: u64,
    pub context: String,
    pub plan: ForwardPlan,
    pub ip: Ipv4Addr,
    pub handle: Option<ForwardHandle>,
    pub error: Option<String>,
}

impl KubeForward {
    /// `host:port` for each port as clients should dial it: the `.qubit` name when the port is
    /// on this forward's own address, else the loopback address it fell back to.
    pub fn addresses(&self) -> Vec<(u16, String)> {
        let Some(h) = &self.handle else { return Vec::new() };
        h.bound
            .iter()
            .map(|(remote, local)| {
                let host = match local.ip() {
                    IpAddr::V4(ip) if ip == self.ip && ip != Ipv4Addr::LOCALHOST => self.plan.host(),
                    ip => ip.to_string(),
                };
                (*remote, format!("{host}:{}", local.port()))
            })
            .collect()
    }

    /// A browser URL for the first port that speaks HTTP; databases and caches get none.
    pub fn url(&self) -> Option<String> {
        const NOT_HTTP: [u16; 9] = [22, 3306, 5432, 6379, 9042, 11211, 27017, 2181, 9092];
        let (remote, addr) = self.addresses().into_iter().find(|(p, _)| !NOT_HTTP.contains(p))?;
        let scheme = if remote == 443 || remote == 8443 { "https" } else { "http" };
        Some(format!("{scheme}://{addr}"))
    }
}

/// State shared by every forward: the `.qubit` resolver and whether the helper is installed.
#[derive(Default)]
pub struct ForwardState {
    pub list: Vec<KubeForward>,
    pub dns: DnsTable,
    pub dns_task: Option<crate::workspace::TaskHandle<()>>,
    pub next_id: u64,
    pub helper_ready: bool,
    pub helper_busy: bool,
    pub ticker: Option<gpui::Task<()>>,
}

impl Workspace {
    /// Forward the row's object; quietly skips ones already forwarded.
    pub fn forward_object(&mut self, kind: ResourceKind, obj: &serde_json::Value, cx: &mut Context<Self>) -> bool {
        let plan = match plan_forward(kind, obj) {
            Ok(p) => p,
            Err(e) => {
                self.show_toast(format!("{e}"), cx);
                return false;
            }
        };
        let context = self.active_context_name();
        let host = plan.host();
        if self.forwards.list.iter().any(|f| f.context == context && f.plan.host() == host) {
            self.show_toast(format!("Already forwarding {host}"), cx);
            return false;
        }
        self.forwards.helper_ready = loopback::ready();
        self.launch_forward(plan, context, true, cx);
        true
    }

    /// Forward every service in `ns` that has pods behind it.
    pub fn forward_namespace(&mut self, ns: &str, cx: &mut Context<Self>) {
        let services: Vec<serde_json::Value> = self
            .snapshot
            .rows(ResourceKind::Services)
            .iter()
            .filter(|r| r.namespace.as_deref() == Some(ns))
            .map(|r| r.raw_json.clone())
            .collect();
        let started = services
            .iter()
            .filter(|s| plan_forward(ResourceKind::Services, s).is_ok())
            .filter(|s| self.forward_object(ResourceKind::Services, s, cx))
            .count();
        let msg = match started {
            0 => format!("No services to forward in {ns}"),
            1 => format!("Forwarding 1 service in {ns}"),
            n => format!("Forwarding {n} services in {ns}"),
        };
        self.show_toast(msg, cx);
    }

    pub fn stop_forward(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(ix) = self.forwards.list.iter().position(|f| f.id == id) {
            let f = self.forwards.list.remove(ix);
            self.forwards.dns.remove(&f.plan.host());
            let ip = f.ip;
            // Stop listening first, then take the address off lo0.
            drop(f);
            loopback::release(ip);
        }
        cx.notify();
    }

    fn ensure_forward_dns(&mut self) {
        if self.forwards.dns_task.is_none() {
            let table = self.forwards.dns.clone();
            self.forwards.dns_task = Some(tokio_rt().spawn(async move {
                let _ = serve_dns(table).await;
            }));
        }
    }

    /// While forwards run, repaint once a second so their counters stay current.
    fn ensure_forward_ticker(&mut self, cx: &mut Context<Self>) {
        if self.forwards.ticker.is_some() {
            return;
        }
        self.forwards.ticker = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let alive = this
                .update(cx, |ws, cx| {
                    if ws.forwards.list.is_empty() {
                        ws.forwards.ticker = None;
                        return false;
                    }
                    if ws.active_kind == ResourceKind::Forwards {
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        }));
    }

    /// The one-time admin prompt; afterwards every forward is restarted on its own address.
    pub fn install_forward_helper(&mut self, cx: &mut Context<Self>) {
        if self.forwards.helper_busy {
            return;
        }
        self.forwards.helper_busy = true;
        cx.notify();
        let task = cx.background_executor().spawn(async move { loopback::install() });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |ws, cx| {
                ws.forwards.helper_busy = false;
                match res {
                    Ok(()) => {
                        ws.forwards.helper_ready = loopback::ready();
                        // Move forwards that fell back to 127.0.0.1 onto their own addresses.
                        let moved: Vec<(u64, ForwardPlan, String)> = ws
                            .forwards
                            .list
                            .iter()
                            .filter(|f| f.ip == Ipv4Addr::LOCALHOST)
                            .map(|f| (f.id, f.plan.clone(), f.context.clone()))
                            .collect();
                        for (id, plan, context) in moved {
                            ws.stop_forward(id, cx);
                            ws.launch_forward(plan, context, false, cx);
                        }
                        ws.show_toast("Forwards now have .qubit names".into(), cx);
                    }
                    Err(e) if e.to_string() == "cancelled" => {}
                    Err(e) => ws.show_toast(format!("Setup failed: {e}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Start `plan` on the next free 127.77.0.x address (127.0.0.1 without the helper).
    fn launch_forward(&mut self, plan: ForwardPlan, context: String, announce: bool, cx: &mut Context<Self>) {
        let ip = if self.forwards.helper_ready {
            let used: Vec<Ipv4Addr> = self.forwards.list.iter().map(|f| f.ip).collect();
            (1..=254u8).map(loopback::address).find(|a| !used.contains(a)).unwrap_or(Ipv4Addr::LOCALHOST)
        } else {
            Ipv4Addr::LOCALHOST
        };
        let id = self.forwards.next_id;
        self.forwards.next_id += 1;
        if ip != Ipv4Addr::LOCALHOST {
            self.forwards.dns.set(&plan.host(), ip);
            self.ensure_forward_dns();
        }
        self.forwards.list.push(KubeForward { id, context: context.clone(), plan: plan.clone(), ip, handle: None, error: None });
        self.ensure_forward_ticker(cx);
        let is_demo = self.is_demo_active();
        let (tx, rx) = futures::channel::oneshot::channel();
        // Queued now, so a stop that comes before the task runs is handled after it.
        let claim = loopback::claim(ip);
        tokio_rt().spawn(async move {
            // Without its alias the forward listens on 127.0.0.1 and has no .qubit name.
            #[cfg(target_os = "macos")]
            let ip = match tokio::task::spawn_blocking(move || claim.wait()).await {
                Ok(Ok(())) => ip,
                Ok(Err(e)) => {
                    log::warn!("loopback alias {ip}: {e:#}");
                    Ipv4Addr::LOCALHOST
                }
                Err(e) => {
                    log::warn!("loopback alias {ip}: {e}");
                    Ipv4Addr::LOCALHOST
                }
            };
            #[cfg(not(target_os = "macos"))]
            let _ = claim;
            let _ = tx.send((ip, start_forward(&context, is_demo, plan, ip).await));
        });
        cx.spawn(async move |this, cx| {
            let Ok((ip, res)) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| {
                let Some(f) = ws.forwards.list.iter_mut().find(|f| f.id == id) else { return };
                if f.ip != ip {
                    // Its alias couldn't be added: drop the name, so setup moves it later.
                    ws.forwards.dns.remove(&f.plan.host());
                    f.ip = ip;
                }
                match res {
                    Ok(h) => {
                        f.handle = Some(h);
                        if announce {
                            // The web address when there is one, else the first port (a database).
                            let addr = f
                                .url()
                                .map(|u| u.split("://").nth(1).unwrap_or(&u).to_string())
                                .or_else(|| f.addresses().into_iter().next().map(|(_, a)| a));
                            if let Some(addr) = addr {
                                ws.show_toast_copy(format!("Forwarding {addr}"), addr, cx);
                            }
                        }
                    }
                    Err(e) => f.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn render_forwards(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let count = self.forwards.list.len();
        let ns = self.selected_namespace.clone();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(10.0))
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(21.0))
                            .line_height(px(26.0))
                            .text_color(t.ink)
                            .child(ResourceKind::Forwards.label()),
                    )
                    .when(count > 0, |d| {
                        d.child(div().font_family(FONT_SANS).text_size(px(12.5)).text_color(t.muted).child(count.to_string()))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(!self.forwards.helper_ready, |d| {
                        d.child(
                            solid_button("fwd-helper", "world", if self.forwards.helper_busy { "Waiting…" } else { "Enable .qubit names" }, t.pill_secondary, t.ink, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.install_forward_helper(cx))),
                        )
                    })
                    .when_some(ns, |d, ns| {
                        let label = format!("Forward {ns}");
                        d.child(
                            solid_button("fwd-ns", "plus", label, t.ok, hex(0xffffff), &t)
                                .on_click(cx.listener(move |this, _, _, cx| this.forward_namespace(&ns, cx))),
                        )
                    }),
            );

        let body = if count == 0 {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(qubit_icon("arrows-exchange", 28.0, t.muted))
                .child(div().font_family(FONT_SANS).font_weight(FontWeight::MEDIUM).text_size(px(15.0)).text_color(t.ink).child("No forwards"))
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .text_size(px(12.5))
                        .text_color(t.muted)
                        .child("Right-click a service, deployment or pod to forward it."),
                )
                .into_any_element()
        } else {
            div()
                .id("fwd-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(self.forwards.list.iter().map(|f| self.forward_row(f, &t, cx)))
                .into_any_element()
        };

        qubit_pane(&t).size_full().flex().flex_col().p(px(14.0)).gap(px(12.0)).child(header).child(body)
    }

    fn forward_row(&self, f: &KubeForward, t: &QubitTheme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = f.id;
        let stats = f.handle.as_ref().map(|h| h.stats.clone());
        let live_err = stats.as_ref().and_then(|s| s.error.lock().unwrap().clone());
        let error = f.error.clone().or(live_err);
        let (dot, starting) = match (&f.handle, &error) {
            (_, Some(_)) => (t.err, false),
            (None, None) => (t.amber, true),
            (Some(_), None) => (t.ok, false),
        };
        let pod = stats.as_ref().and_then(|s| s.pod.lock().unwrap().clone());
        let open = stats.as_ref().map_or(0, |s| s.active.load(Ordering::Relaxed));
        let url = f.url();
        // Copy gives the URL, or for a database the plain address.
        let copy = url.clone().or_else(|| f.addresses().into_iter().next().map(|(_, a)| a));
        let named = f.ip != Ipv4Addr::LOCALHOST;
        let title: SharedString = if named { f.plan.host().into() } else { format!("{}.{}", f.plan.name, f.plan.namespace).into() };

        div()
            .id(("fwd-row", id as usize))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(12.0))
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().size(px(7.0)).rounded(px(999.0)).bg(dot).flex_shrink_0())
                    .child(qubit_icon(f.plan.kind.icon(), 14.0, t.muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.0))
                            .text_color(t.ink)
                            .child(title),
                    )
                    .children(f.addresses().into_iter().map(|(remote, addr)| {
                        let local = addr.rsplit(':').next().unwrap_or("").to_string();
                        let label = if local == remote.to_string() { format!(":{local}") } else { format!(":{local} → {remote}") };
                        div()
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded(px(999.0))
                            .bg(t.card)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(t.ink_soft)
                            .flex_shrink_0()
                            .child(label)
                    }))
                    .child(div().flex_1())
                    .when(open > 0, |d| {
                        d.child(div().font_family(FONT_SANS).text_size(px(11.5)).text_color(t.muted).flex_shrink_0().child(format!("{open} open")))
                    })
                    .when_some(pod.filter(|_| f.plan.kind != ResourceKind::Pods), |d, p| {
                        d.child(
                            div()
                                .max_w(px(220.0))
                                .truncate()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(t.muted)
                                .child(p),
                        )
                    })
                    .when(starting, |d| d.child(div().text_size(px(11.5)).text_color(t.muted).child("Starting…")))
                    .when_some(url, |d, u| {
                        d.child(
                            solid_button(("fwd-open", id as usize), "arrow-up-right", "Open", t.pill_secondary, t.ink, t)
                                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&u))),
                        )
                    })
                    .when_some(copy, |d, u2| {
                        d.child(
                            icon_button(("fwd-copy", id as usize), "copy", t).on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(u2.clone()));
                                this.show_toast("Copied".into(), cx);
                            })),
                        )
                    })
                    .child(
                        icon_button(("fwd-stop", id as usize), "x", t)
                            .on_click(cx.listener(move |this, _, _, cx| this.stop_forward(id, cx))),
                    ),
            )
            .when_some(error, |d, e| {
                d.child(
                    div()
                        .pl(px(41.0))
                        .truncate()
                        .font_family(FONT_SANS)
                        .text_size(px(11.5))
                        .text_color(t.err)
                        .child(e),
                )
            })
            .into_any_element()
    }
}

fn solid_button(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    _t: &QubitTheme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .px(px(11.0))
        .rounded(px(999.0))
        .bg(bg)
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(alpha(bg, 0.85)))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.5))
        .text_color(fg)
        .child(qubit_icon(icon, 13.0, fg))
        .child(label.into())
}

fn icon_button(id: impl Into<gpui::ElementId>, icon: &'static str, t: &QubitTheme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(999.0))
        .cursor_pointer()
        .hover(|s| s.bg(t.pill_secondary))
        .child(qubit_icon(icon, 13.0, t.muted))
}
