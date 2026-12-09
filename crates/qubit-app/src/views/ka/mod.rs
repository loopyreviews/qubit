//! Acting on Kubernetes resources (k9s parity, slice "KA"): port forwards and benchmarks, YAML
//! editing, set image, CronJob trigger and suspend, node cordon/drain/shell, attach, the
//! per-pod container list, delete options, and read-only mode.
//!
//! Everything lives in `Workspace::ka` (`KaState`); the shared views call in through a handful of
//! hooks: `ka_menu_actions` / `run_ka_action` for menus, `read_only`, `exec_allowed`,
//! `ka_spawn_pod_session` / `ka_start_node_shell` for the Exec tab, `render_ka_overlays`.

pub mod code_editor;
pub mod containers;
pub mod edit;
pub mod modals;
pub mod menus;
pub mod portforwards;
mod script;

use crate::workspace::{ActivePopover, InspectorTab, Workspace, tokio_rt};
use code_editor::{CodeEditor, CodeEditorEvent};
use gpui::{AppContext, Context, Entity, Focusable, Subscription, Task, Window};
use modals::KaModal;
use portforwards::Forward;
use qubit_kube::actions::{self, DrainEvent, DrainPlan};
use qubit_kube::{ExecSessionEvent, ExecSessionHandle, ResourceKind, ResourceRow};
use qubit_ui::{InputEscaped, InputSubmitted, QubitInput};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use web_time::{Duration, Instant};

// ---------------------------------------------------------------------------------------------
// Read-only mode
// ---------------------------------------------------------------------------------------------

/// Read-only settings, kept in the app's prefs file under `kubernetes_read_only`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadOnlyPrefs {
    /// Read-only for every context without its own setting.
    #[serde(default)]
    pub default_on: bool,
    /// Per-context overrides.
    #[serde(default)]
    pub contexts: BTreeMap<String, bool>,
}

impl ReadOnlyPrefs {
    pub fn is_on(&self, context: &str) -> bool {
        self.contexts.get(context).copied().unwrap_or(self.default_on)
    }

    /// Flip one context; an override equal to the default is dropped.
    pub fn toggle(&mut self, context: &str) {
        let next = !self.is_on(context);
        if next == self.default_on {
            self.contexts.remove(context);
        } else {
            self.contexts.insert(context.to_string(), next);
        }
    }

    pub fn set_default(&mut self, on: bool) {
        self.default_on = on;
        self.contexts.retain(|_, v| *v != on);
    }
}

fn prefs_path() -> PathBuf {
    qubit_vault::QubitVault::default_data_dir().join("app-prefs.json")
}

pub(crate) fn load_read_only() -> ReadOnlyPrefs {
    std::fs::read(prefs_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("kubernetes_read_only").cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Merge into the prefs file (other keys, like the tour's, are kept). Best effort.
fn save_read_only(p: &ReadOnlyPrefs) {
    let path = prefs_path();
    let mut prefs = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    prefs["kubernetes_read_only"] = serde_json::to_value(p).unwrap_or_default();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&prefs) {
        let _ = std::fs::write(path, bytes);
    }
}

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

/// Text fields used by the modals.
pub struct KaInputs {
    pub local_port: Entity<QubitInput>,
    pub remote_port: Entity<QubitInput>,
    pub image: Entity<QubitInput>,
    pub bench_requests: Entity<QubitInput>,
    pub bench_concurrency: Entity<QubitInput>,
    pub bench_path: Entity<QubitInput>,
    pub drain_grace: Entity<QubitInput>,
    pub drain_timeout: Entity<QubitInput>,
}

impl KaInputs {
    fn all(&self) -> [&Entity<QubitInput>; 8] {
        [
            &self.local_port,
            &self.remote_port,
            &self.image,
            &self.bench_requests,
            &self.bench_concurrency,
            &self.bench_path,
            &self.drain_grace,
            &self.drain_timeout,
        ]
    }
}

/// Per-pod state of a running drain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PodDrain {
    Pending,
    Evicting,
    Waiting(String),
    Gone,
    Failed(String),
}

pub struct DrainRun {
    pub node: String,
    pub cordoned: bool,
    pub plan: Option<DrainPlan>,
    pub pods: BTreeMap<String, PodDrain>,
    pub blocked: Vec<(String, String)>,
    pub done: Option<(usize, usize)>,
    pub error: Option<String>,
    _task: Option<Task<()>>,
}

/// The privileged pod behind a node shell, deleted when the shell ends.
#[derive(Clone, Debug)]
pub struct NodeShellPod {
    pub context: String,
    pub is_demo: bool,
    pub namespace: String,
    pub pod: String,
}

pub struct KaState {
    pub ro: ReadOnlyPrefs,
    /// QUBIT_READ_ONLY=1 forces it on (snapshots, demos).
    pub ro_forced: bool,
    pub modal: Option<KaModal>,
    pub last_modal: Option<KaModal>,
    pub modal_gen: u64,
    pub modal_busy: bool,
    pub modal_error: Option<String>,
    pub attempted: bool,
    pub dropdown: bool,
    pub inputs: KaInputs,
    pub forwards: Vec<Forward>,
    pub next_forward_id: u64,
    pub copied: Option<(u64, Instant)>,
    pub edit: Option<edit::EditSession>,
    pub editor: Entity<CodeEditor>,
    pub external: Option<edit::ExternalEdit>,
    /// The pod (uid) whose Exec tab attaches instead of starting a shell.
    pub attach_uid: Option<String>,
    /// The node (uid) the user asked a shell for; its inspector shows the Shell tab.
    pub node_shell_uid: Option<String>,
    pub node_shell: Option<NodeShellPod>,
    pub node_shell_gen: u64,
    pub drain: Option<DrainRun>,
    pub(crate) tick: Option<Task<()>>,
    pub(crate) script: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl KaState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let mk = |ph: &str, window: &mut Window, cx: &mut Context<Workspace>| {
            cx.new(|cx| QubitInput::new(ph, window, cx).bare())
        };
        let inputs = KaInputs {
            local_port: mk("Auto", window, cx),
            remote_port: mk("Port", window, cx),
            image: cx.new(|cx| QubitInput::new("registry/image:tag", window, cx).bare().mono()),
            bench_requests: mk("200", window, cx),
            bench_concurrency: mk("10", window, cx),
            bench_path: cx.new(|cx| QubitInput::new("/", window, cx).bare().mono()),
            drain_grace: mk("Pod default", window, cx),
            drain_timeout: mk("300", window, cx),
        };
        let editor = cx.new(CodeEditor::new);
        let mut subs = Vec::new();
        for input in inputs.all() {
            subs.push(cx.subscribe_in(input, window, |this, _, _: &InputSubmitted, window, cx| {
                this.ka_modal_submit(window, cx);
            }));
            subs.push(cx.subscribe_in(input, window, |this, _, _: &InputEscaped, window, cx| {
                this.ka_close_modal(window, cx);
            }));
            subs.push(cx.observe(input, |this, _, cx| {
                if this.ka.modal_error.is_some() && !this.ka.modal_busy {
                    this.ka.modal_error = None;
                }
                cx.notify();
            }));
        }
        subs.push(cx.subscribe_in(&editor, window, |this, _, ev: &CodeEditorEvent, window, cx| match ev {
            CodeEditorEvent::Save => this.ka_apply_edit(window, cx),
            CodeEditorEvent::Changed => {
                if let Some(e) = this.ka.edit.as_mut() {
                    e.error = None;
                }
                cx.notify();
            }
            CodeEditorEvent::Escape => window.focus(&this.focus_handle, cx),
        }));
        subs.push(cx.on_app_quit(|ws, _| {
            ws.ka_shutdown();
            async {}
        }));
        let ro_forced = std::env::var("QUBIT_READ_ONLY").as_deref() == Ok("1");
        Self {
            ro: load_read_only(),
            ro_forced,
            modal: None,
            last_modal: None,
            modal_gen: 0,
            modal_busy: false,
            modal_error: None,
            attempted: false,
            dropdown: false,
            inputs,
            forwards: Vec::new(),
            next_forward_id: 1,
            copied: None,
            edit: None,
            editor,
            external: None,
            attach_uid: None,
            node_shell_uid: None,
            node_shell: None,
            node_shell_gen: 0,
            drain: None,
            tick: None,
            script: None,
            _subs: subs,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Menu actions
// ---------------------------------------------------------------------------------------------

/// Actions this slice adds to the row context menu and the inspector's Actions menu.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum KaAction {
    PortForward,
    Attach,
    Edit,
    SetImage,
    Trigger,
    Suspend,
    Resume,
    Cordon,
    Uncordon,
    Drain,
    NodeShell,
}

impl KaAction {
    pub fn id(self) -> &'static str {
        match self {
            Self::PortForward => "ka-act-pf",
            Self::Attach => "ka-act-attach",
            Self::Edit => "ka-act-edit",
            Self::SetImage => "ka-act-image",
            Self::Trigger => "ka-act-trigger",
            Self::Suspend => "ka-act-suspend",
            Self::Resume => "ka-act-resume",
            Self::Cordon => "ka-act-cordon",
            Self::Uncordon => "ka-act-uncordon",
            Self::Drain => "ka-act-drain",
            Self::NodeShell => "ka-act-node-shell",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::PortForward => "arrows-exchange",
            Self::Attach => "plug-connected",
            Self::Edit => "pencil",
            Self::SetImage => "package",
            Self::Trigger => "player-play",
            Self::Suspend => "player-pause",
            Self::Resume => "player-play",
            Self::Cordon => "lock",
            Self::Uncordon => "lock-open",
            Self::Drain => "logout",
            Self::NodeShell => "terminal",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::PortForward => "Port Forward",
            Self::Attach => "Attach",
            Self::Edit => "Edit YAML",
            Self::SetImage => "Set Image",
            Self::Trigger => "Run Now",
            Self::Suspend => "Suspend",
            Self::Resume => "Resume",
            Self::Cordon => "Cordon",
            Self::Uncordon => "Uncordon",
            Self::Drain => "Drain",
            Self::NodeShell => "Node Shell",
        }
    }
    /// Changes the cluster (hidden in read-only mode).
    pub fn mutates(self) -> bool {
        !matches!(self, Self::PortForward)
    }
}

fn cronjob_suspended(row: &ResourceRow) -> bool {
    row.raw_json.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false)
}

fn node_unschedulable(row: &ResourceRow) -> bool {
    row.raw_json.pointer("/spec/unschedulable").and_then(|v| v.as_bool()).unwrap_or(false)
}

impl Workspace {
    /// Read-only mode for the active context: every mutating action is hidden.
    pub fn read_only(&self) -> bool {
        self.ka.ro_forced || self.ka.ro.is_on(&self.active_context_name())
    }

    pub fn toggle_read_only_context(&mut self, cx: &mut Context<Self>) {
        let ctx = self.active_context_name();
        self.ka.ro.toggle(&ctx);
        save_read_only(&self.ka.ro);
        if self.read_only() {
            self.ka.edit = None;
            self.ka.external = None;
            self.ka.modal = None;
            if self.inspector_tab == InspectorTab::Exec {
                self.stop_exec_session();
                self.inspector_tab = InspectorTab::Overview;
            }
        }
        let msg = if self.read_only() { format!("{ctx} is read-only") } else { format!("{ctx} can be changed") };
        self.show_toast(msg, cx);
    }

    pub fn set_read_only_default(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ka.ro.set_default(on);
        save_read_only(&self.ka.ro);
        cx.notify();
    }

    /// Whether the Exec tab is offered for this row: pods (shell/attach) and nodes with a
    /// requested node shell, never in read-only mode.
    pub fn exec_allowed(&self, row: &ResourceRow) -> bool {
        if self.read_only() {
            return false;
        }
        match row.kind {
            ResourceKind::Pods => true,
            ResourceKind::Nodes => self.ka.node_shell_uid.as_deref() == Some(row.uid.as_str()),
            _ => false,
        }
    }

    /// The KA actions for a row, in menu order; read-only mode keeps only Port Forward.
    pub fn ka_menu_actions(&self, row: &ResourceRow) -> Vec<KaAction> {
        let mut out = Vec::new();
        if qubit_kube::portforward::supports_port_forward(row.kind) {
            out.push(KaAction::PortForward);
        }
        match row.kind {
            ResourceKind::Pods => out.push(KaAction::Attach),
            ResourceKind::CronJobs => {
                out.push(KaAction::Trigger);
                out.push(if cronjob_suspended(row) { KaAction::Resume } else { KaAction::Suspend });
            }
            ResourceKind::Nodes => {
                out.push(KaAction::NodeShell);
                out.push(if node_unschedulable(row) { KaAction::Uncordon } else { KaAction::Cordon });
                out.push(KaAction::Drain);
            }
            _ => {}
        }
        if actions::supports_set_image(row.kind) && !row.containers.is_empty() {
            out.push(KaAction::SetImage);
        }
        if actions::supports_edit(row.kind) && row.crd_meta.is_none() {
            out.push(KaAction::Edit);
        }
        if self.read_only() {
            out.retain(|a| !a.mutates());
        }
        out
    }

    pub fn run_ka_action(&mut self, action: KaAction, uid: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = ActivePopover::None;
        let Some(row) = self.snapshot.rows(self.active_kind).iter().find(|r| r.uid == uid).cloned() else {
            return;
        };
        self.mesh_route_uid(uid);
        if action.mutates() && self.read_only() {
            self.show_toast("Read-only".into(), cx);
            return;
        }
        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        match action {
            KaAction::PortForward => self.ka_open_port_forward(&row, None, window, cx),
            KaAction::Attach => {
                self.select_resource_by_uid(uid, window, cx);
                self.ka.attach_uid = Some(row.uid.clone());
                self.set_inspector_tab(InspectorTab::Exec, window, cx);
                if self.inspector_tab == InspectorTab::Exec {
                    self.start_exec_session(window, cx);
                }
            }
            KaAction::Edit => self.ka_begin_edit(&row, window, cx),
            KaAction::SetImage => self.ka_open_set_image(&row, None, window, cx),
            KaAction::Trigger => self.ka_open_modal(KaModal::Trigger { ns, name: row.name.clone() }, window, cx),
            KaAction::Suspend => self.ka_open_modal(KaModal::Suspend { ns, name: row.name.clone() }, window, cx),
            KaAction::Resume => self.ka_set_suspend(ns, row.name.clone(), false, cx),
            KaAction::Cordon => self.ka_open_modal(KaModal::Cordon { node: row.name.clone() }, window, cx),
            KaAction::Uncordon => self.ka_set_cordon(row.name.clone(), false, cx),
            KaAction::Drain => self.ka_open_drain(row.name.clone(), window, cx),
            KaAction::NodeShell => {
                if self.is_demo_active() {
                    self.show_toast("Node shells aren't available on the demo cluster".into(), cx);
                } else {
                    self.ka_open_modal(KaModal::NodeShell { uid: row.uid.clone(), node: row.name.clone() }, window, cx);
                }
            }
        }
    }

    /// Run a cluster call on the shared runtime and hand its result back on the UI thread.
    pub(crate) fn ka_spawn<T: crate::workspace::MaybeSend + 'static>(
        &mut self,
        fut: impl std::future::Future<Output = T> + crate::workspace::MaybeSend + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Workspace, T, &mut Context<Workspace>) + 'static,
    ) {
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let _ = tx.send(fut.await);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    done(ws, res, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn ka_set_suspend(&mut self, ns: String, name: String, suspend: bool, cx: &mut Context<Self>) {
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        let n = name.clone();
        self.ka_spawn(
            async move { actions::set_cronjob_suspend(&ctx, demo, &ns, &n, suspend).await },
            cx,
            move |ws, res, cx| match res {
                Ok(()) => {
                    ws.show_toast(format!("{} `{name}`", if suspend { "Suspended" } else { "Resumed" }), cx);
                    ws.refresh_cluster(cx);
                }
                Err(e) => ws.show_toast(format!("Suspend failed: {e:#}"), cx),
            },
        );
    }

    pub(crate) fn ka_set_cordon(&mut self, node: String, on: bool, cx: &mut Context<Self>) {
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        let n = node.clone();
        self.ka_spawn(
            async move { actions::set_node_unschedulable(&ctx, demo, &n, on).await },
            cx,
            move |ws, res, cx| match res {
                Ok(()) => {
                    ws.show_toast(format!("{} `{node}`", if on { "Cordoned" } else { "Uncordoned" }), cx);
                    ws.refresh_cluster(cx);
                }
                Err(e) => ws.show_toast(format!("Cordon failed: {e:#}"), cx),
            },
        );
    }

    pub(crate) fn ka_trigger(&mut self, ns: String, name: String, cx: &mut Context<Self>) {
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        self.ka_spawn(
            async move { actions::trigger_cronjob(&ctx, demo, &ns, &name).await },
            cx,
            move |ws, res, cx| match res {
                Ok(job) => {
                    ws.show_toast(format!("Started job `{job}`"), cx);
                    ws.refresh_cluster(cx);
                }
                Err(e) => ws.show_toast(format!("Run failed: {e:#}"), cx),
            },
        );
    }

    // ----- Drain -----

    pub(crate) fn ka_start_drain(&mut self, node: String, opts: actions::DrainOptions, cx: &mut Context<Self>) {
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DrainEvent>();
        tokio_rt().spawn(actions::drain_node(ctx, demo, node.clone(), opts, tx));
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let mut batch = Vec::new();
            let mut closed = false;
            loop {
                match rx.try_recv() {
                    Ok(e) => batch.push(e),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            if batch.is_empty() && !closed {
                continue;
            }
            let ok = this.update(cx, |ws, cx| {
                for e in batch {
                    ws.ka_apply_drain_event(e, cx);
                }
                cx.notify();
            });
            if ok.is_err() || closed {
                break;
            }
        });
        self.ka.drain = Some(DrainRun {
            node,
            cordoned: false,
            plan: None,
            pods: BTreeMap::new(),
            blocked: Vec::new(),
            done: None,
            error: None,
            _task: Some(task),
        });
        cx.notify();
    }

    fn ka_apply_drain_event(&mut self, e: DrainEvent, cx: &mut Context<Self>) {
        let modal_open = matches!(self.ka.modal, Some(KaModal::DrainProgress));
        let Some(run) = self.ka.drain.as_mut() else { return };
        let node = run.node.clone();
        let mut finished: Option<String> = None;
        match e {
            DrainEvent::Cordoned => run.cordoned = true,
            DrainEvent::Planned(plan) => {
                for p in &plan.evict {
                    run.pods.insert(p.clone(), PodDrain::Pending);
                }
                run.plan = Some(plan);
            }
            DrainEvent::Blocked(b) => {
                run.blocked = b;
                finished = Some(format!("Drain of `{node}` stopped: some pods need an option"));
            }
            DrainEvent::Evicting(p) => {
                run.pods.insert(p, PodDrain::Evicting);
            }
            DrainEvent::Waiting(p, msg) => {
                run.pods.insert(p, PodDrain::Waiting(msg));
            }
            DrainEvent::Gone(p) => {
                run.pods.insert(p, PodDrain::Gone);
            }
            DrainEvent::Failed(p, msg) => {
                run.pods.insert(p, PodDrain::Failed(msg));
            }
            DrainEvent::Done { evicted, failed } => {
                run.done = Some((evicted, failed));
                finished = Some(if failed == 0 {
                    format!("Drained `{node}`")
                } else {
                    format!("Drain of `{node}` failed for {failed} pods")
                });
            }
            DrainEvent::Error(msg) => {
                run.error = Some(msg.clone());
                finished = Some(format!("Drain failed: {msg}"));
            }
        }
        if let Some(msg) = finished {
            if !modal_open {
                self.show_toast(msg, cx);
            }
            self.refresh_cluster(cx);
        }
    }

    // ----- Exec tab: attach and node shell -----

    /// Start the pod session the Exec tab should show: attach when asked for this pod, else a shell.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ka_spawn_pod_session(
        &self,
        row: &ResourceRow,
        ctx_name: String,
        is_demo: bool,
        ns: String,
        pod: String,
        container: Option<String>,
        cols: u16,
        rows: u16,
    ) -> (ExecSessionHandle, tokio::sync::mpsc::UnboundedReceiver<ExecSessionEvent>) {
        if self.ka.attach_uid.as_deref() == Some(row.uid.as_str()) {
            let cname = container.clone().or_else(|| row.containers.first().map(|c| c.name.clone())).unwrap_or_default();
            let (tty, stdin) = actions::container_tty_stdin(&row.raw_json, &cname);
            actions::spawn_pod_tty_session(
                ctx_name,
                is_demo,
                ns,
                pod,
                container,
                actions::TtyMode::Attach { tty, stdin },
                cols,
                rows,
            )
        } else {
            qubit_kube::spawn_pod_exec_session(ctx_name, is_demo, ns, pod, container, cols, rows)
        }
    }

    /// Node shell: start a privileged pod on the node, then exec into the host's namespaces.
    pub(crate) fn ka_start_node_shell(&mut self, row: ResourceRow, window: &mut Window, cx: &mut Context<Self>) {
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        self.exec_terminal.update(cx, |term, cx| term.reset(cx));
        window.focus(&self.exec_terminal.read(cx).focus_handle(cx), cx);
        self.exec_status = crate::workspace::ExecStatus::Connecting;
        self.exec_session_gen = self.exec_session_gen.wrapping_add(1);
        let session_gen = self.exec_session_gen;
        self.ka.node_shell_gen = session_gen;
        let note = |s: &str| format!("\x1b[38;2;142;142;148m{s}\x1b[0m\r\n");
        self.exec_terminal.update(cx, |term, cx| {
            term.write_local_notice(&note(&format!("Starting a debug pod on {}…", row.name)), cx)
        });
        let (ptx, mut prx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let node = row.name.clone();
        let c2 = ctx.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = actions::create_node_shell(&c2, demo, &node, move |m| {
                let _ = ptx.send(m);
            })
            .await;
            let _ = tx.send(res);
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut rx = rx;
            let res = loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let mut lines = Vec::new();
                while let Ok(l) = prx.try_recv() {
                    lines.push(l);
                }
                if !lines.is_empty() {
                    let _ = this.update(cx, |ws, cx| {
                        if ws.ka.node_shell_gen == session_gen {
                            for l in lines {
                                ws.exec_terminal.update(cx, |term, cx| term.write_local_notice(&note(&l), cx));
                            }
                        }
                    });
                }
                match rx.try_recv() {
                    Ok(Some(r)) => break r,
                    Ok(None) => {}
                    Err(_) => break Err(anyhow::anyhow!("Node shell setup stopped")),
                }
            };
            let _ = this.update(cx, |ws, cx| {
                match res {
                    Ok((ns, pod)) => {
                        let shell = NodeShellPod { context: ctx.clone(), is_demo: demo, namespace: ns.clone(), pod: pod.clone() };
                        if ws.ka.node_shell_gen != session_gen || ws.exec_session_gen != session_gen {
                            // The user left the tab while the pod started.
                            ws.ka_delete_node_shell_pod(shell);
                            return;
                        }
                        ws.ka.node_shell = Some(shell);
                        let (cols, rows) = ws.exec_terminal.read(cx).size();
                        let (handle, rx) = {
                            let _guard = tokio_rt().enter();
                            actions::spawn_pod_tty_session(
                                ctx.clone(),
                                demo,
                                ns,
                                pod,
                                Some("shell".into()),
                                actions::TtyMode::Exec(actions::node_shell_command()),
                                cols,
                                rows,
                            )
                        };
                        ws.pump_exec_session(handle, rx, cx);
                    }
                    Err(e) => {
                        if ws.ka.node_shell_gen == session_gen {
                            ws.exec_status = crate::workspace::ExecStatus::Disconnected(Some(format!("{e:#}")));
                            let msg = format!("\r\n\x1b[38;2;242;109;109m[{e:#}]\x1b[0m\r\n");
                            ws.exec_terminal.update(cx, |term, cx| term.write_local_notice(&msg, cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ka_delete_node_shell_pod(&mut self, shell: NodeShellPod) {
        tokio_rt().spawn(async move {
            let _ = actions::delete_pod_now(&shell.context, shell.is_demo, &shell.namespace, &shell.pod).await;
        });
    }

    /// The Exec session ended or was torn down: remove a node shell's pod.
    pub(crate) fn ka_exec_stopped(&mut self) {
        self.ka.node_shell_gen = self.ka.node_shell_gen.wrapping_add(1);
        if let Some(shell) = self.ka.node_shell.take() {
            self.ka_delete_node_shell_pod(shell);
        }
    }

    /// Before quitting: stop forwards and remove node shell pods.
    pub fn ka_shutdown(&mut self) {
        self.ka.forwards.clear();
        #[cfg(not(target_family = "wasm"))]
        if let Some(shell) = self.ka.node_shell.take() {
            let _ = tokio_rt().block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    actions::delete_pod_now(&shell.context, shell.is_demo, &shell.namespace, &shell.pod),
                )
                .await
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_overrides_fall_back_to_the_default() {
        let mut p = ReadOnlyPrefs::default();
        assert!(!p.is_on("prod"));
        p.toggle("prod");
        assert!(p.is_on("prod"));
        assert!(!p.is_on("dev"));
        p.set_default(true);
        assert!(p.is_on("dev"));
        assert!(p.contexts.is_empty(), "an override equal to the default is dropped");
        p.toggle("dev");
        assert!(!p.is_on("dev"));
        assert!(p.is_on("prod"));
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(serde_json::from_value::<ReadOnlyPrefs>(json).unwrap(), p);
    }
}
