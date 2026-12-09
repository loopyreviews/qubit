//! KA's sheets: port forward, benchmark, set image, delete with options, CronJob run/suspend,
//! cordon, drain (options, then live progress) and node shell, drawn like SSH mode's sheets.

use super::{KaState, PodDrain};
use crate::ssh::modal::Sheet;
use crate::ssh::widgets::{Tone, badge, btn, error_line, field, green, choice_option, red, switch, yellow};
use crate::workspace::{InspectorTab, Workspace};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, MouseButton, SharedString, Window, div, prelude::*,
};
use qubit_kube::actions::{self, Cascade, DeleteOptions, DrainOptions};
use qubit_kube::portforward::{self, PortOption};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    FONT_MONO, QubitInput, QubitTheme, Transition, alpha, qubit_icon, qubit_spinner, spx as px, tween,
};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum KaModal {
    PortForward { kind: ResourceKind, ns: String, name: String, ports: Vec<PortOption>, sel: usize },
    Bench { id: u64 },
    SetImage { kind: ResourceKind, ns: String, name: String, containers: Vec<(String, String, bool)>, sel: usize },
    Delete { targets: Vec<(ResourceKind, Option<String>, String)>, opts: DeleteOptions },
    Trigger { ns: String, name: String },
    Suspend { ns: String, name: String },
    Cordon { node: String },
    Drain { node: String, opts: DrainOptions },
    DrainProgress,
    NodeShell { uid: String, node: String },
}

/// `(name, image, init)` for every container a pod template declares.
pub fn template_containers(kind: ResourceKind, obj: &serde_json::Value) -> Vec<(String, String, bool)> {
    let spec = match kind {
        ResourceKind::Pods => obj.get("spec"),
        ResourceKind::CronJobs => obj.pointer("/spec/jobTemplate/spec/template/spec"),
        _ => obj.pointer("/spec/template/spec"),
    };
    let Some(spec) = spec else { return Vec::new() };
    let mut out = Vec::new();
    for (list, init) in [("containers", false), ("initContainers", true)] {
        for c in spec.get(list).and_then(|v| v.as_array()).into_iter().flatten() {
            let name = c.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let image = c.get("image").and_then(|v| v.as_str()).unwrap_or_default().to_string();
            out.push((name, image, init));
        }
    }
    out
}

/// Blank, or a port number 1..=65535.
pub fn parse_port(s: &str, required: bool) -> Result<Option<u16>, String> {
    let s = s.trim();
    if s.is_empty() {
        return if required { Err("Enter a port".into()) } else { Ok(None) };
    }
    match s.parse::<u32>() {
        Ok(n) if (1..=65535).contains(&n) => Ok(Some(n as u16)),
        _ => Err("Use a port from 1 to 65535".into()),
    }
}

/// A whole number in `range`, or `default` when blank.
pub fn parse_count(s: &str, default: u64, range: std::ops::RangeInclusive<u64>) -> Result<u64, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(default);
    }
    match s.parse::<u64>() {
        Ok(n) if range.contains(&n) => Ok(n),
        _ => Err(format!("Use a number from {} to {}", range.start(), range.end())),
    }
}

/// An image reference: no spaces, not empty.
pub fn validate_image(s: &str) -> Result<(), String> {
    let s = s.trim();
    if s.is_empty() {
        Err("Enter an image".into())
    } else if s.chars().any(char::is_whitespace) {
        Err("Images can't contain spaces".into())
    } else {
        Ok(())
    }
}

fn val(input: &Entity<QubitInput>, cx: &gpui::App) -> String {
    input.read(cx).text().to_string()
}

fn focus_input(input: &Entity<QubitInput>, window: &mut Window, cx: &mut Context<Workspace>) {
    let fh = input.read(cx).focus_handle(cx);
    window.focus(&fh, cx);
}

fn set_input(input: &Entity<QubitInput>, text: &str, cx: &mut Context<Workspace>) {
    input.update(cx, |i, cx| i.set_text(text, cx));
}

fn has_dependents(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::Deployments
            | ResourceKind::StatefulSets
            | ResourceKind::DaemonSets
            | ResourceKind::ReplicaSets
            | ResourceKind::Jobs
            | ResourceKind::CronJobs
    )
}

impl Workspace {
    pub fn ka_open_modal(&mut self, m: KaModal, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = crate::workspace::ActivePopover::None;
        let ka: &mut KaState = &mut self.ka;
        ka.modal_error = None;
        ka.modal_busy = false;
        ka.attempted = false;
        ka.dropdown = false;
        ka.modal_gen = ka.modal_gen.wrapping_add(1);
        let inputs = &ka.inputs;
        let focus = match &m {
            KaModal::PortForward { ports, .. } => {
                let (lp, rp) = (inputs.local_port.clone(), inputs.remote_port.clone());
                set_input(&lp, "", cx);
                set_input(&rp, "", cx);
                Some(if ports.is_empty() { rp } else { lp })
            }
            KaModal::Bench { .. } => Some(self.ka.inputs.bench_requests.clone()),
            KaModal::SetImage { containers, sel, .. } => {
                let img = self.ka.inputs.image.clone();
                let cur = containers.get(*sel).map(|c| c.1.clone()).unwrap_or_default();
                set_input(&img, &cur, cx);
                Some(img)
            }
            KaModal::Drain { .. } => {
                let (g, t) = (self.ka.inputs.drain_grace.clone(), self.ka.inputs.drain_timeout.clone());
                set_input(&g, "", cx);
                set_input(&t, "", cx);
                None
            }
            _ => None,
        };
        self.ka.modal = Some(m);
        match focus {
            Some(f) => focus_input(&f, window, cx),
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    pub fn ka_close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.ka.modal.take() {
            self.ka.last_modal = Some(m);
        }
        self.ka.dropdown = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn ka_open_port_forward(&mut self, row: &ResourceRow, container: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let mut ports = portforward::forwardable_ports(row.kind, &row.raw_json);
        if let Some(c) = container {
            ports.retain(|p| p.container.as_deref() == Some(c));
        }
        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        self.ka_open_modal(KaModal::PortForward { kind: row.kind, ns, name: row.name.clone(), ports, sel: 0 }, window, cx);
    }

    pub fn ka_open_set_image(&mut self, row: &ResourceRow, container: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let containers = template_containers(row.kind, &row.raw_json);
        if containers.is_empty() {
            self.show_toast("No containers to update".into(), cx);
            return;
        }
        let sel = container.and_then(|c| containers.iter().position(|x| x.0 == c)).unwrap_or(0);
        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        self.ka_open_modal(KaModal::SetImage { kind: row.kind, ns, name: row.name.clone(), containers, sel }, window, cx);
    }

    pub fn ka_open_drain(&mut self, node: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.ka.drain.as_ref().is_some_and(|d| d.node == node && d.done.is_none() && d.error.is_none() && d.blocked.is_empty()) {
            self.ka_open_modal(KaModal::DrainProgress, window, cx);
            return;
        }
        self.ka_open_modal(KaModal::Drain { node, opts: DrainOptions::default() }, window, cx);
    }

    /// Confirm before deleting (replaces the old one-click Delete / Kill Pod).
    pub fn ka_confirm_delete(&mut self, targets: Vec<(ResourceKind, Option<String>, String)>, window: &mut Window, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        if targets.len() > 1 && !self.mesh_route_selection(cx) {
            return;
        }
        if self.read_only() {
            self.show_toast("Read-only".into(), cx);
            return;
        }
        self.ka_open_modal(KaModal::Delete { targets, opts: DeleteOptions::default() }, window, cx);
    }

    fn ka_update_modal(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut KaModal)) {
        if let Some(m) = self.ka.modal.as_mut() {
            f(m);
        }
        self.ka.modal_error = None;
        cx.notify();
    }

    pub fn ka_modal_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.ka.modal.clone() else { return };
        if self.ka.modal_busy {
            return;
        }
        self.ka.attempted = true;
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        match m {
            KaModal::PortForward { kind, ns, name, ports, sel } => {
                let local = parse_port(&val(&self.ka.inputs.local_port, cx), false);
                let remote = if ports.is_empty() {
                    parse_port(&val(&self.ka.inputs.remote_port, cx), true)
                } else {
                    Ok(ports.get(sel).map(|p| p.port))
                };
                let (Ok(local), Ok(Some(remote))) = (local, remote) else {
                    cx.notify();
                    return;
                };
                self.ka_start_forward(kind, ns, name, remote, local.unwrap_or(0), window, cx);
            }
            KaModal::Bench { id } => self.ka_run_bench(id, cx),
            KaModal::SetImage { kind, ns, name, containers, sel } => {
                let image = val(&self.ka.inputs.image, cx).trim().to_string();
                if validate_image(&image).is_err() {
                    cx.notify();
                    return;
                }
                let Some((cname, _, init)) = containers.get(sel).cloned() else { return };
                self.ka.modal_busy = true;
                let n = name.clone();
                let img = image.clone();
                self.ka_spawn(
                    async move { actions::set_image(&ctx, demo, kind, &ns, &n, &cname, &img, init).await },
                    cx,
                    move |ws, res, cx| {
                        ws.ka.modal_busy = false;
                        match res {
                            Ok(()) => {
                                ws.ka.modal = None;
                                ws.show_toast(format!("Set `{name}` to {image}"), cx);
                                ws.refresh_cluster(cx);
                            }
                            Err(e) => ws.ka.modal_error = Some(format!("{e:#}")),
                        }
                    },
                );
            }
            KaModal::Delete { targets, opts } => {
                self.ka_close_modal(window, cx);
                self.ka_run_delete(targets, opts, cx);
            }
            KaModal::Trigger { ns, name } => {
                self.ka_close_modal(window, cx);
                self.ka_trigger(ns, name, cx);
            }
            KaModal::Suspend { ns, name } => {
                self.ka_close_modal(window, cx);
                self.ka_set_suspend(ns, name, true, cx);
            }
            KaModal::Cordon { node } => {
                self.ka_close_modal(window, cx);
                self.ka_set_cordon(node, true, cx);
            }
            KaModal::Drain { node, mut opts } => {
                let grace = val(&self.ka.inputs.drain_grace, cx);
                let timeout = val(&self.ka.inputs.drain_timeout, cx);
                let g = parse_count(&grace, u64::MAX, 0..=3600);
                let to = parse_count(&timeout, 300, 1..=86_400);
                let (Ok(g), Ok(to)) = (g, to) else {
                    cx.notify();
                    return;
                };
                opts.grace_period = (g != u64::MAX).then_some(g as u32);
                opts.timeout = Duration::from_secs(to);
                self.ka_start_drain(node, opts, cx);
                self.ka_open_modal(KaModal::DrainProgress, window, cx);
            }
            KaModal::DrainProgress => {
                // "Change options" after a blocked drain.
                if let Some(node) = self.ka.drain.as_ref().filter(|d| !d.blocked.is_empty()).map(|d| d.node.clone()) {
                    self.ka.drain = None;
                    let opts = DrainOptions { force: true, delete_emptydir_data: true, ..Default::default() };
                    self.ka_open_modal(KaModal::Drain { node, opts }, window, cx);
                } else {
                    self.ka_close_modal(window, cx);
                }
            }
            KaModal::NodeShell { uid, .. } => {
                self.ka_close_modal(window, cx);
                self.ka.node_shell_uid = Some(uid.clone());
                if self.selected_uid.as_deref() != Some(uid.as_str()) {
                    self.select_resource_by_uid(&uid, window, cx);
                }
                self.set_inspector_tab(InspectorTab::Exec, window, cx);
            }
        }
        cx.notify();
    }

    fn ka_run_delete(&mut self, targets: Vec<(ResourceKind, Option<String>, String)>, opts: DeleteOptions, cx: &mut Context<Self>) {
        // Rows of a discovered kind go through discovery's dynamic API (default cascade, no force).
        if targets.iter().any(|(k, _, _)| *k == ResourceKind::Dynamic) {
            let generic = targets.into_iter().map(|(_, ns, name)| (ns, name)).collect();
            return self.kb_bulk_delete_dynamic(generic, cx);
        }
        let total = targets.len();
        let all_pods = targets.iter().all(|(k, _, _)| *k == ResourceKind::Pods);
        let single = (total == 1).then(|| targets[0].2.clone());
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        self.selected_uids.clear();
        self.selection_anchor = None;
        if total > 1 {
            self.show_toast(if all_pods { format!("Killing {total} pods…") } else { format!("Deleting {total} resources…") }, cx);
        }
        let selected_name = self.selected_resource().map(|r| r.name.clone());
        self.ka_spawn(
            async move {
                let futs = targets.into_iter().map(|(kind, ns, name)| {
                    let ctx = ctx.clone();
                    async move { actions::delete_with_options(&ctx, demo, kind, ns.as_deref(), &name, opts).await }
                });
                futures::future::join_all(futs).await
            },
            cx,
            move |ws, results, cx| {
                let ok = results.iter().filter(|r| r.is_ok()).count();
                let first_err = results.iter().find_map(|r| r.as_ref().err()).map(|e| format!("{e:#}"));
                let msg = match (&single, first_err) {
                    (Some(n), None) => {
                        if selected_name.as_deref() == Some(n.as_str()) {
                            ws.close_inspector(cx);
                        }
                        format!("{} `{n}`", if all_pods { "Killed" } else { "Deleted" })
                    }
                    (Some(_), Some(e)) => format!("Delete failed: {e}"),
                    (None, None) => format!("{} {ok} {}", if all_pods { "Killed" } else { "Deleted" }, if all_pods { "pods" } else { "resources" }),
                    (None, Some(e)) => format!("Deleted {ok}/{total} ({} failed: {e})", total - ok),
                };
                ws.show_toast(msg, cx);
                ws.refresh_cluster(cx);
            },
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Rendering
    // ---------------------------------------------------------------------------------------------

    /// KA's overlay layer: the open sheet, fading in and out.
    pub(crate) fn render_ka_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.ka.modal.is_some();
        let p = tween("ka-modal-p", if open { 1.0 } else { 0.0 }, Transition::OVERLAY, window);
        if !open && p <= 0.01 {
            self.ka.last_modal = None;
            return div().into_any_element();
        }
        let Some(m) = self.ka.modal.clone().or_else(|| self.ka.last_modal.clone()) else {
            return div().into_any_element();
        };
        let sheet = self.ka_sheet_for(&m, window, cx);
        self.ka_sheet_frame(sheet, p, open, cx)
    }

    fn ka_sheet_frame(&mut self, sheet: Sheet, p: f32, interactive: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let primary_enabled = sheet.primary.as_ref().is_some_and(|(_, _, e)| *e) && !sheet.busy;
        let busy = sheet.busy;
        div()
            .id("ka-modal")
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.36 * p))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(96.0))
            .when(interactive, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        if !this.ka.modal_busy {
                            this.ka_close_modal(window, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
            })
            .child(
                div()
                    .id("ka-modal-card")
                    .w(px(sheet.width))
                    .opacity(p)
                    .mt(px((1.0 - p) * 8.0))
                    .bg(t.popover)
                    .border_1()
                    .border_color(t.rule)
                    .rounded(t.pane_radius)
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .line_height(px(21.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(sheet.title.clone()),
                            )
                            .when_some(sheet.line.clone(), |d, l| d.child(div().text_size(px(12.5)).text_color(t.muted).child(l))),
                    )
                    .when_some(sheet.body, |d, b| d.child(b))
                    .when(sheet.footer, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(
                                    btn("ka-modal-cancel", sheet.cancel.clone(), None, Tone::Secondary, true, &t)
                                        .flex_1()
                                        .on_click(cx.listener(|this, _, window, cx| this.ka_close_modal(window, cx))),
                                )
                                .when_some(sheet.primary.clone(), |d, (label, tone, _)| {
                                    let label: SharedString = if busy { "Working…".into() } else { label };
                                    d.child(
                                        btn("ka-modal-primary", label, None, tone, primary_enabled, &t)
                                            .flex_1()
                                            .when(primary_enabled, |b| {
                                                b.on_click(cx.listener(|this, _, window, cx| this.ka_modal_submit(window, cx)))
                                            }),
                                    )
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn ka_is_focused(&self, input: &Entity<QubitInput>, window: &Window, cx: &gpui::App) -> bool {
        input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn ka_field(&self, input: &Entity<QubitInput>, icon: Option<&'static str>, err: Option<String>, window: &Window, cx: &gpui::App) -> gpui::Div {
        let t = QubitTheme::of(cx);
        field(input, icon, err, self.ka_is_focused(input, window, cx), &t)
    }

    fn ka_sheet_for(&mut self, m: &KaModal, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let busy = self.ka.modal_busy;
        let server_err = self.ka.modal_error.clone();
        let attempted = self.ka.attempted;
        let sheet = match m.clone() {
            KaModal::PortForward { kind, name, ports, sel, .. } => {
                let local_raw = val(&self.ka.inputs.local_port, cx);
                let local_err = parse_port(&local_raw, false).err();
                let remote_raw = val(&self.ka.inputs.remote_port, cx);
                let remote_err = if ports.is_empty() {
                    parse_port(&remote_raw, true).err().filter(|_| attempted || !remote_raw.trim().is_empty())
                } else {
                    None
                };
                let ok = local_err.is_none() && (!ports.is_empty() || parse_port(&remote_raw, true).is_ok());
                let mut body = div().flex().flex_col().gap(px(12.0));
                if ports.is_empty() {
                    body = body.child(crate::ssh::widgets::form_field(
                        "Remote port",
                        self.ka_field(&self.ka.inputs.remote_port, Some("plug-connected"), remote_err, window, cx),
                        &t,
                    ));
                } else {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .max_h(px(220.0))
                            .children(ports.iter().enumerate().map(|(i, p)| {
                                let title = match &p.name {
                                    Some(n) => format!("{} · {n}", p.port),
                                    None => p.port.to_string(),
                                };
                                let desc: Option<SharedString> = p.container.clone().map(Into::into);
                                choice_option(("ka-pf-port", i), "plug-connected", None, title, desc, i == sel, &t).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.ka_update_modal(cx, |m| {
                                            if let KaModal::PortForward { sel, .. } = m {
                                                *sel = i;
                                            }
                                        })
                                    }),
                                )
                            })),
                    );
                }
                body = body.child(crate::ssh::widgets::form_field(
                    "Local port",
                    self.ka_field(&self.ka.inputs.local_port, Some("device-desktop"), local_err, window, cx),
                    &t,
                ));
                if let Some(e) = server_err {
                    body = body.child(error_line(e));
                }
                Sheet::new(format!("Forward {}", name))
                    .line(format!("{} on 127.0.0.1", kind_word(kind)))
                    .body(body)
                    .primary("Forward", Tone::Create, ok)
                    .width(400.0)
            }
            KaModal::Bench { id } => self.ka_bench_sheet(id, window, cx),
            KaModal::SetImage { name, containers, sel, .. } => {
                let raw = val(&self.ka.inputs.image, cx);
                let current = containers.get(sel).map(|c| c.1.clone()).unwrap_or_default();
                let err = validate_image(&raw).err().filter(|_| attempted || !raw.is_empty());
                let ok = validate_image(&raw).is_ok() && raw.trim() != current;
                let mut body = div().flex().flex_col().gap(px(12.0));
                if containers.len() > 1 {
                    body = body.child(div().flex().flex_col().gap(px(2.0)).children(containers.iter().enumerate().map(|(i, (cname, image, init))| {
                        let image_now = image.clone();
                        choice_option(
                            ("ka-img-ctr", i),
                            if *init { "bolt" } else { "cube" },
                            None,
                            cname.clone(),
                            Some(image.clone().into()),
                            i == sel,
                            &t,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let img = this.ka.inputs.image.clone();
                            set_input(&img, &image_now, cx);
                            this.ka_update_modal(cx, |m| {
                                if let KaModal::SetImage { sel, .. } = m {
                                    *sel = i;
                                }
                            })
                        }))
                    })));
                }
                body = body.child(self.ka_field(&self.ka.inputs.image, Some("package"), err, window, cx));
                if let Some(e) = server_err {
                    body = body.child(error_line(e));
                }
                Sheet::new(format!("Set image on {name}"))
                    .line(match containers.get(sel) {
                        Some((c, _, true)) => format!("Init container {c}"),
                        Some((c, _, false)) => format!("Container {c}"),
                        None => String::new(),
                    })
                    .body(body)
                    .primary("Update", Tone::Primary, ok)
                    .width(440.0)
            }
            KaModal::Delete { targets, opts } => self.ka_delete_sheet(targets, opts, window, cx),
            KaModal::Trigger { name, .. } => Sheet::new(format!("Run {name} now?"))
                .line("Starts a job from its template, outside the schedule.")
                .primary("Run", Tone::Create, true)
                .width(400.0),
            KaModal::Suspend { name, .. } => Sheet::new(format!("Suspend {name}?"))
                .line("No new jobs start until it's resumed. Running jobs continue.")
                .primary("Suspend", Tone::Warn, true)
                .width(400.0),
            KaModal::Cordon { node } => Sheet::new(format!("Cordon {node}?"))
                .line("New pods won't be scheduled on it. Running pods stay.")
                .primary("Cordon", Tone::Warn, true)
                .width(400.0),
            KaModal::Drain { node, opts } => self.ka_drain_sheet(node, opts, window, cx),
            KaModal::DrainProgress => self.ka_drain_progress_sheet(window, cx),
            KaModal::NodeShell { node, .. } => Sheet::new(format!("Open a shell on {node}?"))
                .line("Runs a privileged pod on the node. It's deleted when the shell ends.")
                .body(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(qubit_icon("package", 13.0, t.muted))
                        .child(div().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.ink_soft).child(format!(
                            "{} in {}",
                            actions::NODE_SHELL_IMAGE,
                            actions::NODE_SHELL_NAMESPACE
                        ))),
                )
                .primary("Open", Tone::Primary, true)
                .width(420.0),
        };
        let mut sheet = sheet;
        sheet.busy = busy;
        sheet
    }

    #[allow(clippy::too_many_arguments)]
    fn ka_toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        why: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl Fn(&mut KaModal) + 'static,
    ) -> gpui::Div {
        let t = QubitTheme::of(cx);
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .py(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(label))
                    .child(div().text_size(px(11.5)).text_color(t.muted).child(why)),
            )
            .child(switch(id, on, window, &t).on_click(cx.listener(move |this, _, _, cx| this.ka_update_modal(cx, |m| f(m)))))
    }

    fn ka_delete_sheet(&mut self, targets: Vec<(ResourceKind, Option<String>, String)>, opts: DeleteOptions, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let n = targets.len();
        let kind = targets[0].0;
        let all_pods = targets.iter().all(|(k, _, _)| *k == ResourceKind::Pods);
        let cascade_ok = targets.iter().all(|(k, _, _)| has_dependents(*k));
        let title = match (n, all_pods) {
            (1, true) => format!("Kill {}?", targets[0].2),
            (1, false) => format!("Delete {}?", targets[0].2),
            (_, true) => format!("Kill {n} pods?"),
            (_, false) => format!("Delete {n} {}?", kind.label().to_ascii_lowercase()),
        };
        let owned = all_pods
            && self
                .snapshot
                .rows(ResourceKind::Pods)
                .iter()
                .filter(|r| targets.iter().any(|(_, ns, name)| *name == r.name && *ns == r.namespace))
                .all(|r| r.owner.is_some());
        let line = if all_pods {
            if owned { "Their controller starts replacements." } else { "Pods without a controller don't come back." }
        } else if cascade_ok {
            match opts.cascade {
                Cascade::Orphan => "Its pods and replica sets are left running.",
                _ => "Its pods go with it. This can't be undone.",
            }
        } else {
            "This can't be undone."
        };
        let seg_w = 96.0f32;
        let idx = match opts.cascade {
            Cascade::Background => 0.0,
            Cascade::Foreground => 1.0,
            Cascade::Orphan => 2.0,
        };
        let x = tween("ka-cascade-x", idx * seg_w, Transition::PANEL, window);
        let mut body = div().flex().flex_col().gap(px(8.0));
        if cascade_ok {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child("Cascade"))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .p(px(2.0))
                            .rounded(px(999.0))
                            .bg(t.pill_secondary)
                            .child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .left(px(2.0 + x))
                                    .w(px(seg_w))
                                    .h(px(24.0))
                                    .rounded(px(999.0))
                                    .bg(if t.is_dark() { qubit_ui::hex(0x34343a) } else { t.card }),
                            )
                            .children([(Cascade::Background, "Background"), (Cascade::Foreground, "Foreground"), (Cascade::Orphan, "Orphan")].into_iter().enumerate().map(
                                |(i, (c, label))| {
                                    let active = c == opts.cascade;
                                    div()
                                        .id(("ka-cascade", i))
                                        .relative()
                                        .w(px(seg_w))
                                        .h(px(24.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(999.0))
                                        .cursor_pointer()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if active { t.ink } else { t.muted })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.ka_update_modal(cx, |m| {
                                                if let KaModal::Delete { opts, .. } = m {
                                                    opts.cascade = c;
                                                }
                                            })
                                        }))
                                        .child(label)
                                },
                            )),
                    ),
            );
        }
        body = body.child(self.ka_toggle_row("ka-del-force", "Force", "Skip graceful shutdown (grace period 0).", opts.force, window, cx, |m| {
            if let KaModal::Delete { opts, .. } = m {
                opts.force = !opts.force;
            }
        }));
        Sheet::new(title)
            .line(line)
            .body(body)
            .primary(if all_pods { "Kill" } else { "Delete" }, Tone::Danger, true)
            .width(420.0)
    }

    fn ka_drain_sheet(&mut self, node: String, opts: DrainOptions, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let grace_raw = val(&self.ka.inputs.drain_grace, cx);
        let timeout_raw = val(&self.ka.inputs.drain_timeout, cx);
        let grace_err = parse_count(&grace_raw, 0, 0..=3600).err();
        let timeout_err = parse_count(&timeout_raw, 300, 1..=86_400).err();
        let ok = grace_err.is_none() && timeout_err.is_none();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(self.ka_toggle_row("ka-drain-ds", "Ignore DaemonSets", "Leave DaemonSet pods on the node.", opts.ignore_daemonsets, window, cx, |m| {
                if let KaModal::Drain { opts, .. } = m {
                    opts.ignore_daemonsets = !opts.ignore_daemonsets;
                }
            }))
            .child(self.ka_toggle_row("ka-drain-empty", "Delete emptyDir data", "Evict pods with local scratch volumes.", opts.delete_emptydir_data, window, cx, |m| {
                if let KaModal::Drain { opts, .. } = m {
                    opts.delete_emptydir_data = !opts.delete_emptydir_data;
                }
            }))
            .child(self.ka_toggle_row("ka-drain-force", "Force", "Also evict pods no controller will recreate.", opts.force, window, cx, |m| {
                if let KaModal::Drain { opts, .. } = m {
                    opts.force = !opts.force;
                }
            }))
            .child(
                div()
                    .pt(px(6.0))
                    .flex()
                    .gap(px(10.0))
                    .child(div().flex_1().child(crate::ssh::widgets::form_field(
                        "Grace period (s)",
                        self.ka_field(&self.ka.inputs.drain_grace, Some("clock"), grace_err, window, cx),
                        &t,
                    )))
                    .child(div().flex_1().child(crate::ssh::widgets::form_field(
                        "Timeout (s)",
                        self.ka_field(&self.ka.inputs.drain_timeout, Some("history"), timeout_err, window, cx),
                        &t,
                    ))),
            );
        Sheet::new(format!("Drain {node}?"))
            .line("Cordons it, then evicts its pods. Disruption budgets are respected.")
            .body(body)
            .primary("Drain", Tone::Danger, ok)
            .width(440.0)
    }

    fn ka_drain_progress_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let Some(run) = self.ka.drain.as_ref() else {
            return Sheet::new("Drain").width(440.0);
        };
        let node = run.node.clone();
        let total = run.pods.len();
        let gone = run.pods.values().filter(|s| matches!(s, PodDrain::Gone)).count();
        let failed = run.pods.values().filter(|s| matches!(s, PodDrain::Failed(_))).count();
        let finished = run.done.is_some() || run.error.is_some() || !run.blocked.is_empty();
        let title = if !run.blocked.is_empty() {
            format!("Can't drain {node}")
        } else if let Some(e) = &run.error {
            let _ = e;
            format!("Drain of {node} failed")
        } else if run.done.is_some() && failed == 0 {
            format!("Drained {node}")
        } else if run.done.is_some() {
            format!("Drained {node} with errors")
        } else {
            format!("Draining {node}")
        };
        let line = if !run.blocked.is_empty() {
            "These pods need an option. The node stays cordoned.".to_string()
        } else if let Some(e) = &run.error {
            e.clone()
        } else if total == 0 && run.plan.is_some() {
            "No pods to evict.".to_string()
        } else if run.plan.is_none() {
            "Cordoning…".to_string()
        } else {
            format!("{gone} of {total} evicted")
        };
        let ratio = if total == 0 { if finished { 1.0 } else { 0.0 } } else { (gone + failed) as f32 / total as f32 };
        let bar_p = tween("ka-drain-bar", ratio, Transition::PANEL, window);
        let mut list = div().id("ka-drain-list").flex().flex_col().gap(px(1.0)).max_h(px(300.0)).overflow_y_scroll();
        if !run.blocked.is_empty() {
            for (i, (pod, why)) in run.blocked.iter().enumerate() {
                list = list.child(drain_row(("ka-drain-b", i), pod, why.clone(), red(), Some("circle-x"), &t, window, cx));
            }
        } else {
            for (i, (pod, st)) in run.pods.iter().enumerate() {
                let (text, color, icon): (String, gpui::Hsla, Option<&'static str>) = match st {
                    PodDrain::Pending => ("Queued".into(), t.muted, Some("clock")),
                    PodDrain::Evicting => ("Evicting".into(), t.ink_soft, None),
                    PodDrain::Waiting(m) => (format!("Budget: {}", short_reason(m)), qubit_ui::hex(0xb7791f), None),
                    PodDrain::Gone => ("Evicted".into(), green(), Some("circle-check")),
                    PodDrain::Failed(m) => (short_reason(m), red(), Some("circle-x")),
                };
                list = list.child(drain_row(("ka-drain-p", i), pod, text, color, icon, &t, window, cx));
            }
            if let Some(plan) = &run.plan {
                for (i, (pod, why)) in plan.skipped.iter().enumerate() {
                    list = list.child(drain_row(("ka-drain-s", i), pod, format!("Skipped · {why}"), t.muted, Some("minus"), &t, window, cx));
                }
            }
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .when(run.blocked.is_empty(), |d| {
                d.child(
                    div()
                        .h(px(5.0))
                        .rounded(px(999.0))
                        .bg(t.pill_secondary)
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(bar_p.clamp(0.0, 1.0))).rounded(px(999.0)).bg(if failed > 0 { red() } else { green() })),
                )
            })
            .child(list);
        let mut sheet = Sheet::new(title).line(line).body(body).width(480.0);
        sheet.cancel = if finished { "Close".into() } else { "Hide".into() };
        if !run.blocked.is_empty() {
            sheet = sheet.primary("Change options", Tone::Primary, true);
        }
        sheet
    }
}

fn short_reason(m: &str) -> String {
    let first = m.lines().next().unwrap_or(m);
    if first.chars().count() > 70 { format!("{}…", first.chars().take(69).collect::<String>()) } else { first.to_string() }
}

#[allow(clippy::too_many_arguments)]
fn drain_row(
    id: impl Into<gpui::ElementId>,
    pod: &str,
    status: String,
    color: gpui::Hsla,
    icon: Option<&'static str>,
    t: &QubitTheme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .hover(|s| s.bg(t.hover))
        .child(match icon {
            Some(i) => qubit_icon(i, 12.5, color).into_any_element(),
            None => qubit_spinner(12.0, color, window, cx).into_any_element(),
        })
        .child(div().flex_1().min_w_0().truncate().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.ink).child(pod.to_string()))
        .child(div().flex_shrink_0().max_w(px(220.0)).truncate().text_size(px(11.5)).text_color(color).child(status))
}

/// "Pod", "Service", "Deployment"… for a sheet's one line.
pub fn kind_word(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Pods => "Pod",
        ResourceKind::Services => "Service",
        ResourceKind::Deployments => "Deployment",
        ResourceKind::StatefulSets => "StatefulSet",
        ResourceKind::DaemonSets => "DaemonSet",
        ResourceKind::ReplicaSets => "ReplicaSet",
        _ => "Resource",
    }
}

/// Solid status badge colour for an HTTP status class (yellow takes black text).
pub fn status_badge(code: u16) -> gpui::Div {
    let (bg, fg) = match code {
        200..=299 => (green(), gpui::white()),
        300..=399 => (qubit_ui::hex(0x3b6ff5), gpui::white()),
        400..=499 => (yellow(), qubit_ui::hex(0x111111)),
        _ => (red(), gpui::white()),
    };
    badge(code.to_string(), bg, fg, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_ports_counts_and_images() {
        assert_eq!(parse_port("", false), Ok(None));
        assert!(parse_port("", true).is_err());
        assert_eq!(parse_port(" 8080 ", true), Ok(Some(8080)));
        assert!(parse_port("70000", false).is_err());
        assert!(parse_port("http", false).is_err());
        assert_eq!(parse_count("", 300, 1..=10), Ok(300));
        assert!(parse_count("0", 300, 1..=10).is_err());
        assert!(validate_image("nginx:1.27").is_ok());
        assert!(validate_image("nginx 1").is_err());
        assert!(validate_image("  ").is_err());
    }

    #[test]
    fn lists_template_containers_per_kind() {
        let cj = json!({ "spec": { "jobTemplate": { "spec": { "template": { "spec": {
            "containers": [{ "name": "r", "image": "busybox" }],
            "initContainers": [{ "name": "i", "image": "alpine" }] } } } } } });
        assert_eq!(
            template_containers(ResourceKind::CronJobs, &cj),
            vec![("r".into(), "busybox".into(), false), ("i".into(), "alpine".into(), true)]
        );
        let pod = json!({ "spec": { "containers": [{ "name": "a", "image": "x" }] } });
        assert_eq!(template_containers(ResourceKind::Pods, &pod).len(), 1);
        assert!(template_containers(ResourceKind::Deployments, &pod).is_empty());
    }
}
