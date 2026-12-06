//! Port forwarding: saved `-L` / `-R` / `-D` tunnels with start / stop, live status, open
//! connections and bytes moved.

use super::modal::{Modal, Sheet};
use super::resolve::{self, Defaults, ItemIndex};
use super::terminal::{KeySource, PendingHostKey};
use super::widgets::{
    Tone, badge, btn, bytes, empty_state, field, form_field, green, icon_btn, list_page, list_row,
    choice_option, page_header, parse_color, red, row_settle, search_field, status_dot, switch,
};
use super::{Dropdown, F, SshWorkspace, validate};
use gpui::{AnyElement, Context, FontWeight, SharedString, Task, Window, div, prelude::*};
use qubit_model::{ForwardKind, ItemId, ItemKind, PortForward, SshStatus, VaultItem};
use qubit_ssh::{ForwardEvent, ForwardHandle, ForwardSpec, SshConfig};
use qubit_ui::{Ease, FONT_MONO, QubitTheme, Transition, qubit_icon, qubit_spinner, spx as px, tween_from};

pub struct ForwardRuntime {
    pub handle: Option<ForwardHandle>,
    pub status: SshStatus,
    pub listening: Option<String>,
    pub connections: u32,
    pub up: u64,
    pub down: u64,
    pub error: Option<String>,
    pub _task: Option<Task<()>>,
}

impl ForwardRuntime {
    pub fn running(&self) -> bool {
        !matches!(self.status, SshStatus::Disconnected(_))
    }
}

pub fn kind_label(k: ForwardKind) -> &'static str {
    match k {
        ForwardKind::Local => "Local",
        ForwardKind::Remote => "Remote",
        ForwardKind::Dynamic => "SOCKS",
    }
}

fn kind_desc(k: ForwardKind) -> &'static str {
    match k {
        ForwardKind::Local => qubit_ui::keys("A port on this Mac reaches a service behind the host", "A port on this PC reaches a service behind the host"),
        ForwardKind::Remote => qubit_ui::keys("A port on the host reaches a service on this Mac", "A port on the host reaches a service on this PC"),
        ForwardKind::Dynamic => qubit_ui::keys("A SOCKS proxy on this Mac exits through the host", "A SOCKS proxy on this PC exits through the host"),
    }
}

/// `127.0.0.1:5432 → db.internal:5432`
pub fn route(p: &PortForward) -> String {
    let bind = if p.bind_address.is_empty() { "127.0.0.1" } else { &p.bind_address };
    match p.kind {
        ForwardKind::Dynamic => format!("{bind}:{} → SOCKS", p.bind_port),
        _ => format!("{bind}:{} → {}:{}", p.bind_port, p.remote_host, p.remote_port),
    }
}

impl SshWorkspace {
    fn forward(&self, id: ItemId) -> Option<PortForward> {
        match self.item(id).map(|i| &i.item) {
            Some(VaultItem::PortForward(p)) => Some(p.clone()),
            _ => None,
        }
    }

    /// Resolve a host to a dialable config, fetching org certificates when it needs them.
    pub fn resolve_config(
        &mut self,
        host_id: ItemId,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, anyhow::Result<SshConfig>, &mut Context<Self>) + 'static,
    ) {
        let fallback_org = self.org.active.or_else(|| self.org.orgs.first().map(|o| o.id));
        let resolved = {
            let ix = ItemIndex::new(&self.items, &self.vaults);
            resolve::resolve(host_id, &ix, &Defaults { cols: 80, rows: 24, fallback_org })
        };
        let r = match resolved {
            Ok(r) => r,
            Err(e) => return done(self, Err(e), cx),
        };
        if r.certs.is_empty() {
            return done(self, Ok(r.config), cx);
        }
        let certs = r.certs;
        let mut config = r.config;
        self.with_vault(
            cx,
            move |v| async move {
                let mut issued = Vec::new();
                for c in certs {
                    let cert = v.request_certificate(c.org_id, &c.public_key, &c.principal, &c.host).await?;
                    issued.push((c.depth, cert.certificate));
                }
                Ok(issued)
            },
            move |s, res, cx| match res {
                Ok(issued) => {
                    for (depth, cert) in issued {
                        resolve::attach_certificate(&mut config, depth, cert);
                    }
                    done(s, Ok(config), cx)
                }
                Err(e) => done(s, Err(e.context("certificate request")), cx),
            },
        );
    }

    pub fn start_forward(&mut self, id: ItemId, cx: &mut Context<Self>) {
        let Some(p) = self.forward(id) else { return };
        let Some(host) = p.host else {
            self.toast("Starting the tunnel failed: pick a host first".into(), cx);
            return;
        };
        self.forwards.insert(
            id,
            ForwardRuntime {
                handle: None,
                status: SshStatus::Resolving,
                listening: None,
                connections: 0,
                up: 0,
                down: 0,
                error: None,
                _task: None,
            },
        );
        cx.notify();
        self.resolve_config(host, cx, move |s, res, cx| {
            let config = match res {
                Ok(c) => c,
                Err(e) => {
                    if let Some(rt) = s.forwards.get_mut(&id) {
                        rt.status = SshStatus::Disconnected(format!("{e:#}"));
                        rt.error = Some(format!("{e:#}"));
                    }
                    s.toast(format!("Starting {} failed: {e:#}", p.label), cx);
                    return;
                }
            };
            let spec = ForwardSpec {
                kind: p.kind,
                bind_address: p.bind_address.clone(),
                bind_port: p.bind_port,
                remote_host: p.remote_host.clone(),
                remote_port: p.remote_port,
            };
            let (handle, mut rx) = {
                let _g = crate::workspace::tokio_rt().enter();
                qubit_ssh::spawn_port_forward(config, spec)
            };
            let label = p.label.clone();
            let task = cx.spawn(async move |this, cx| {
                while let Some(ev) = rx.recv().await {
                    let stop = matches!(ev, ForwardEvent::Stopped(_));
                    if this.update(cx, |s, cx| s.apply_forward_event(id, &label, ev, cx)).is_err() || stop {
                        break;
                    }
                }
            });
            if let Some(rt) = s.forwards.get_mut(&id) {
                rt.handle = Some(handle);
                rt.status = SshStatus::Connecting;
                rt._task = Some(task);
            }
        });
    }

    fn apply_forward_event(&mut self, id: ItemId, label: &str, ev: ForwardEvent, cx: &mut Context<Self>) {
        let Some(rt) = self.forwards.get_mut(&id) else { return };
        match ev {
            ForwardEvent::Status(s) => rt.status = s,
            ForwardEvent::HostKey { info, reply } => {
                rt.status = SshStatus::VerifyingHostKey;
                self.host_keys.push_back(PendingHostKey {
                    source: KeySource::Forward(id),
                    label: label.to_string(),
                    info,
                    reply,
                });
            }
            ForwardEvent::Listening(addr) => {
                rt.listening = Some(addr);
                rt.status = SshStatus::Connected;
            }
            ForwardEvent::ActiveConnections(n) => rt.connections = n,
            ForwardEvent::BytesTransferred { up, down } => {
                rt.up = up;
                rt.down = down;
            }
            ForwardEvent::Stopped(err) => {
                rt.handle = None;
                rt.connections = 0;
                rt.status = SshStatus::Disconnected(err.clone().unwrap_or_default());
                if let Some(e) = err {
                    rt.error = Some(e.clone());
                    self.toast(format!("Tunnel {label} failed: {e}"), cx);
                }
            }
        }
        cx.notify();
    }

    pub fn stop_forward(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if let Some(mut rt) = self.forwards.remove(&id) {
            if let Some(h) = rt.handle.as_mut() {
                h.stop();
            }
        }
        let mut keep = std::collections::VecDeque::new();
        for p in self.host_keys.drain(..) {
            if p.source == KeySource::Forward(id) {
                p.reply.reject();
            } else {
                keep.push_back(p);
            }
        }
        self.host_keys = keep;
        cx.notify();
    }

    pub fn auto_start_forwards(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            return;
        }
        let ids: Vec<ItemId> = self
            .all_of(ItemKind::PortForward)
            .filter(|i| matches!(&i.item, VaultItem::PortForward(p) if p.auto_start && p.host.is_some()))
            .map(|i| i.id)
            .collect();
        for id in ids {
            if !self.forwards.contains_key(&id) {
                self.start_forward(id, cx);
            }
        }
    }

    pub fn prefill_forward(&mut self, id: Option<ItemId>, cx: &mut Context<Self>) {
        let p = id.and_then(|i| self.forward(i)).unwrap_or_default();
        self.set_val(F::FLabel, &p.label, cx);
        self.set_val(F::FBindAddr, &p.bind_address, cx);
        self.set_val(F::FBindPort, &if p.bind_port == 0 { String::new() } else { p.bind_port.to_string() }, cx);
        self.set_val(F::FRemoteHost, &p.remote_host, cx);
        self.set_val(F::FRemotePort, &if p.remote_port == 0 { String::new() } else { p.remote_port.to_string() }, cx);
    }

    fn forward_errors(&self, kind: ForwardKind, host: Option<ItemId>, cx: &gpui::App) -> bool {
        let label = self.val(F::FLabel, cx);
        let bind = self.val(F::FBindPort, cx);
        let rh = self.val(F::FRemoteHost, cx);
        let rp = self.val(F::FRemotePort, cx);
        let remote_ok = kind == ForwardKind::Dynamic
            || (validate::hostname(&rh).is_none() && !rh.trim().is_empty() && validate::port(&rp, false).is_none());
        label.trim().is_empty() || host.is_none() || validate::port(&bind, false).is_some() || !remote_ok
    }

    pub fn submit_forward(
        &mut self,
        id: Option<ItemId>,
        kind: ForwardKind,
        host: Option<ItemId>,
        auto_start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.forward_errors(kind, host, cx) {
            cx.notify();
            return;
        }
        let p = PortForward {
            label: self.val(F::FLabel, cx).trim().to_string(),
            kind,
            host,
            bind_address: self.val(F::FBindAddr, cx).trim().to_string(),
            bind_port: self.val(F::FBindPort, cx).trim().parse().unwrap_or(0),
            remote_host: if kind == ForwardKind::Dynamic { String::new() } else { self.val(F::FRemoteHost, cx).trim().to_string() },
            remote_port: if kind == ForwardKind::Dynamic { 0 } else { self.val(F::FRemotePort, cx).trim().parse().unwrap_or(0) },
            auto_start,
        };
        let vault_id = id.and_then(|i| self.item(i).map(|x| x.vault_id)).or_else(|| self.target_vault());
        let Some(vault_id) = vault_id else { return };
        self.close_modal(window, cx);
        self.vault_op(
            cx,
            "Saving the tunnel",
            move |v| async move { v.save_item(vault_id, id, VaultItem::PortForward(p)).await },
            |_, _, _| {},
        );
    }

    fn set_forward_modal(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ForwardKind, &mut Option<ItemId>, &mut bool)) {
        self.dropdown = None;
        if let Some(Modal::Forward { kind, host, auto_start, .. }) = self.modal.as_mut() {
            f(kind, host, auto_start);
        }
        cx.notify();
    }

    pub fn sheet_forward(
        &mut self,
        id: Option<ItemId>,
        kind: ForwardKind,
        host: Option<ItemId>,
        auto_start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Sheet {
        let t = QubitTheme::of(cx);
        let ok = !self.forward_errors(kind, host, cx);
        let kind_opts: Vec<AnyElement> = [ForwardKind::Local, ForwardKind::Remote, ForwardKind::Dynamic]
            .into_iter()
            .map(|k| {
                choice_option(SharedString::from(format!("fk-{k:?}")), "arrows-exchange", None, kind_label(k), Some(kind_desc(k).into()), k == kind, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_forward_modal(cx, |kd, _, _| *kd = k)))
                    .into_any_element()
            })
            .collect();
        let hosts: Vec<(ItemId, String, String, &'static str, Option<String>)> = self
            .all_of(ItemKind::Host)
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => Some((i.id, resolve::display_name(h), super::hosts::target_of(h), super::widgets::host_glyph(h.icon.as_deref(), h.os.as_deref()), h.color.clone())),
                _ => None,
            })
            .collect();
        let host_opts: Vec<AnyElement> = hosts
            .into_iter()
            .map(|(hid, name, target, os, color)| {
                choice_option(SharedString::from(format!("fh-{hid}")), os, parse_color(color.as_deref()), name, Some(target.into()), host == Some(hid), &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_forward_modal(cx, |_, h, _| *h = Some(hid))))
                    .into_any_element()
            })
            .collect();
        let kind_picker = self.picker(Dropdown::ForwardKind, "arrows-exchange", kind_label(kind).into(), false, kind_opts, window, cx);
        let host_label = host.and_then(|h| self.label_of(h)).unwrap_or_else(|| "Pick a host".into());
        let host_picker = self.picker(Dropdown::ForwardHost, "server", host_label, host.is_none(), host_opts, window, cx);
        let host_err = (self.attempted && host.is_none()).then(|| "Pick a host".to_string());

        let fld = |s: &Self, f: F, err: Option<String>, window: &Window, cx: &gpui::App| {
            field(s.input(f), None, err, s.is_focused(f, window, cx), &t)
        };
        let bind_err = self.err(F::FBindPort, |v| validate::port(v, false), cx);
        let rh_err = self.err(F::FRemoteHost, |v| validate::required(v, "a host").or_else(|| validate::hostname(v)), cx);
        let rp_err = self.err(F::FRemotePort, |v| validate::port(v, false), cx);
        let label_err = self.err(F::FLabel, |v| validate::required(v, "a label"), cx);

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(form_field("Label", fld(self, F::FLabel, label_err, window, cx), &t))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(form_field("Type", kind_picker, &t).flex_1())
                    .child(
                        form_field(
                            "Through",
                            div().flex().flex_col().gap(px(4.0)).child(host_picker).when_some(host_err, |d, e| d.child(super::widgets::error_line(e))),
                            &t,
                        )
                        .flex_1(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(form_field("Bind address", fld(self, F::FBindAddr, None, window, cx), &t).flex_1())
                    .child(form_field("Port", fld(self, F::FBindPort, bind_err, window, cx), &t).w(px(110.0))),
            )
            .when(kind != ForwardKind::Dynamic, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.0))
                        .child(form_field("Destination", fld(self, F::FRemoteHost, rh_err, window, cx), &t).flex_1())
                        .child(form_field("Port", fld(self, F::FRemotePort, rp_err, window, cx), &t).w(px(110.0))),
                )
            })
            .child(
                div()
                    .id("fwd-auto")
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.set_forward_modal(cx, |_, _, a| *a = !*a)))
                    .child(div().text_size(px(12.5)).text_color(t.ink).child("Start on unlock"))
                    .child(switch("fwd-auto-switch", auto_start, window, &t)),
            );
        Sheet::new(if id.is_some() { "Edit tunnel" } else { "New tunnel" })
            .body(body)
            .primary(if id.is_some() { "Save" } else { "Create" }, Tone::Create, ok)
            .width(480.0)
    }

    pub(crate) fn render_forwarding(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let settle = tween_from(("ssh-fw-settle", self.reorg_gen + self.view_gen * 7919), 0.0, 1.0, Transition::ms(260, Ease::SWIFT), window);
        let q = self.filter.trim().to_ascii_lowercase();
        let rows: Vec<(ItemId, PortForward)> = self
            .scoped(ItemKind::PortForward)
            .filter_map(|i| match &i.item {
                VaultItem::PortForward(p) => Some((i.id, p.clone())),
                _ => None,
            })
            .filter(|(_, p)| {
                let hay = format!("{} {} {}", p.label, route(p), kind_label(p.kind)).to_ascii_lowercase();
                q.is_empty() || q.split_whitespace().all(|w| hay.contains(w))
            })
            .collect();
        let total = self.scoped(ItemKind::PortForward).count();
        let running = self.forwards.values().filter(|r| r.running()).count();
        let new_modal = || Modal::Forward { id: None, kind: ForwardKind::Local, host: None, auto_start: false };
        let header = page_header(
            "Port forwarding",
            Some(if running > 0 { format!("{running} running") } else { total.to_string() }),
            enter,
            vec![
                search_field(self.input(F::Filter), 220.0, &t).into_any_element(),
                btn("fw-new", "New tunnel", Some("plus"), Tone::Create, true, &t)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_modal(new_modal(), window, cx)))
                    .into_any_element(),
            ],
            &t,
        );
        if total == 0 && self.first_sync_pending() {
            return list_page(header, self.sync_skeleton(qubit_ui::SkelRow::LIST, window, cx), &t);
        }
        if total == 0 {
            return list_page(
                header,
                empty_state(
                    "arrows-exchange",
                    "No tunnels yet",
                    Some("Reach databases and dashboards behind your hosts.".into()),
                    Some(
                        btn("fw-empty", "New tunnel", Some("plus"), Tone::Create, true, &t)
                            .on_click(cx.listener(move |this, _, window, cx| this.open_modal(new_modal(), window, cx)))
                            .into_any_element(),
                    ),
                    &t,
                ),
                &t,
            );
        }
        if rows.is_empty() {
            return list_page(header, empty_state("search", "No tunnels match", None, None, &t), &t);
        }
        let items: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, (id, p))| {
                let rt = self.forwards.get(&id);
                let on = rt.is_some_and(|r| r.running());
                let status = rt.map(|r| r.status.clone());
                let busy = matches!(status, Some(SshStatus::Resolving | SshStatus::Connecting | SshStatus::Authenticating | SshStatus::VerifyingHostKey));
                let live = matches!(status, Some(SshStatus::Connected));
                let failed = rt.and_then(|r| r.error.clone()).filter(|_| !on);
                let host_name = p.host.and_then(|h| self.label_of(h)).unwrap_or_else(|| "No host".into());
                let (kind, auto, title) = (p.kind, p.auto_start, p.label.clone());
                let host = p.host;
                let dot = if live { green() } else if failed.is_some() { red() } else { t.muted };
                let stats = rt.filter(|_| live).map(|r| (r.connections, r.up, r.down, r.listening.clone()));
                let row = list_row(SharedString::from(format!("fw-{id}")), &t)
                    .h(px(52.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_modal(Modal::Forward { id: Some(id), kind, host, auto_start: auto }, window, cx)
                    }))
                    .child(if busy { qubit_spinner(10.0, t.muted, window, cx).into_any_element() } else { status_dot(dot, 8.0).into_any_element() })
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
                                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(p.label.clone()))
                                    .child(badge(kind_label(kind).to_uppercase(), match kind {
                                        ForwardKind::Local => t.blue,
                                        ForwardKind::Remote => t.accent,
                                        ForwardKind::Dynamic => t.amber,
                                    }, gpui::white(), None))
                                    .when(auto, |d| d.child(qubit_icon("bolt", 11.0, t.muted))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(div().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.ink_soft).child(route(&p)))
                                    .child(div().text_size(px(11.5)).text_color(t.muted).child(format!("via {host_name}")))
                                    .when_some(failed, |d, e| d.child(div().min_w_0().truncate().text_size(px(11.5)).text_color(red()).child(e))),
                            ),
                    )
                    .when_some(stats, |d, (conns, up, down, _)| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .text_size(px(11.5))
                                .text_color(t.ink_soft)
                                .child(div().flex().items_center().gap(px(4.0)).child(qubit_icon("plug-connected", 11.0, t.muted)).child(conns.to_string()))
                                .child(div().flex().items_center().gap(px(4.0)).child(qubit_icon("arrow-up", 11.0, t.muted)).child(bytes(up)))
                                .child(div().flex().items_center().gap(px(4.0)).child(qubit_icon("arrow-down", 11.0, t.muted)).child(bytes(down))),
                        )
                    })
                    .child(if on || busy {
                        btn(SharedString::from(format!("fw-stop-{id}")), "Stop", Some("player-stop"), Tone::Secondary, true, &t)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_forward(id, cx);
                            }))
                    } else {
                        btn(SharedString::from(format!("fw-start-{id}")), "Start", Some("player-play"), Tone::Create, true, &t)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.start_forward(id, cx);
                            }))
                    })
                    .child(
                        icon_btn(SharedString::from(format!("fw-del-{id}")), "trash", &t).on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.stop_forward(id, cx);
                            this.open_modal(Modal::ConfirmDelete { id, title: title.clone() }, window, cx)
                        })),
                    );
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        list_page(header, div().id("fw-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(items), &t)
    }
}
