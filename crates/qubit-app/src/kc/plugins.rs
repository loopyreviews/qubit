//! Running k9s-format plugins. Foreground plugins get a real local PTY rendered by the Ghostty
//! terminal; background plugins have their stdout and stderr captured. Both show in a dock under
//! the panes, one tab per run. Every run targets Qubit's active context through a tiny
//! kubeconfig that only sets `current-context`, listed first in `KUBECONFIG`.

use super::Confirm;
use super::pty::{LocalPty, PtyEvent};
use crate::workspace::Workspace;
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window, div, prelude::*,
};
use qubit_kube::plugins::{Plugin, PluginVars, column_var_name, context_kubeconfig, display_command, kind_gvr};
use qubit_kube::ResourceRow;
use qubit_ui::{
    FONT_MONO, FONT_SANS, GhosttyTerminal, QubitTheme, Spring, TerminalEvent, alpha, hex, qubit_icon,
    qubit_obsidian_pane, qubit_spinner, selectable_text, spring, spring_from, spring_track, spx as px,
};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Output kept per background run.
const MAX_OUTPUT: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Running,
    Exited(Option<i32>),
    Failed(String),
}

pub enum RunBody {
    Terminal { term: Entity<GhosttyTerminal>, pty: Option<LocalPty>, _sub: Subscription },
    Output { text: String },
}

pub struct Run {
    pub id: u64,
    pub plugin: String,
    pub title: String,
    pub command_line: String,
    pub body: RunBody,
    pub status: RunStatus,
}

#[derive(Default)]
pub struct Dock {
    pub runs: Vec<Run>,
    pub active: usize,
    pub collapsed: bool,
    /// Tabs shrinking away after Close, drawn where they were.
    closing: Vec<ClosingRun>,
    /// The tab being dragged to a new place in the strip.
    drag: Option<TabDrag>,
    next_id: u64,
}

struct ClosingRun {
    id: u64,
    title: String,
    terminal: bool,
    width: f32,
    x: f32,
}

#[derive(Clone, Copy)]
struct TabDrag {
    id: u64,
    /// Where in the tab the pointer took hold.
    grab: f32,
    /// The tab's left edge, following the pointer.
    x: f32,
}

/// GPUI drag payload for a dock tab; the strip draws the tab itself, so the drag view is empty.
struct DraggedDockTab;

/// `Run::plugin` for the dock's own shells.
const SHELL_RUN: &str = "qubit:shell";

/// What to start in a dock tab.
struct Launch {
    name: String,
    title: String,
    command_line: String,
    program: String,
    args: Vec<String>,
    env: Vec<(String, OsString)>,
    background: bool,
    overwrite: bool,
}

/// Space between tabs in the strip.
const TAB_GAP: f32 = 2.0;
/// Strip height.
const TAB_H: f32 = 30.0;

fn tab_width(title: &str) -> f32 {
    (title.chars().count() as f32 * 6.6 + 74.0).clamp(112.0, 240.0)
}

impl Dock {
    fn index_of(&self, id: u64) -> Option<usize> {
        self.runs.iter().position(|r| r.id == id)
    }

    /// Left edge of the tab at `ix` when every tab sits in its slot.
    fn slot_x(&self, ix: usize) -> f32 {
        self.runs[..ix].iter().map(|r| tab_width(&r.title) + TAB_GAP).sum()
    }
}

/// A PATH that finds Homebrew tools even when the app was started from Finder. On Windows, the
/// machine's and user's PATH as they are now, as a new Windows Terminal tab gets them.
fn plugin_path() -> OsString {
    if cfg!(target_family = "wasm") {
        return OsString::new();
    }
    #[cfg(windows)]
    let cur = super::pty::fresh_path().map(OsString::from).or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    #[cfg(not(windows))]
    let cur = std::env::var_os("PATH").unwrap_or_default();
    let mut parts: Vec<std::path::PathBuf> = std::env::split_paths(&cur).collect();
    let extras: &[&str] = if cfg!(windows) { &[] } else { &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin", "/snap/bin"] };
    for extra in extras {
        let p = std::path::PathBuf::from(extra);
        if !parts.contains(&p) {
            parts.push(p);
        }
    }
    std::env::join_paths(parts).unwrap_or(cur)
}

impl Workspace {
    /// Plugin variables for a row in the active context.
    pub fn kc_plugin_vars(&self, row: &ResourceRow) -> PluginVars {
        let ctx = self.contexts.get(self.active_context_idx);
        let context = self.active_context_name();
        let container = self
            .active_container
            .clone()
            .filter(|c| row.containers.iter().any(|x| &x.name == c))
            .or_else(|| row.containers.first().map(|c| c.name.clone()))
            .unwrap_or_default();
        let (group, version, plural) = kind_gvr(row.kind);
        let ns = row.namespace.clone().unwrap_or_default();
        let mut columns = vec![("NAME".to_string(), row.name.clone())];
        if row.namespace.is_some() {
            columns.push(("NAMESPACE".to_string(), ns.clone()));
        }
        for ((h, _), v) in row.kind.columns().iter().zip(row.cells.iter()) {
            if !columns.iter().any(|(c, _)| column_var_name(c) == column_var_name(h)) {
                columns.push((h.to_string(), v.clone()));
            }
        }
        let kubeconfig = context_kubeconfig(&context, &crate::platform::temp_dir().join("qubit-plugins")).unwrap_or_else(|_| {
            qubit_kube::kubeconfig_env()
        });
        PluginVars {
            namespace: ns,
            name: row.name.clone(),
            pod: if row.kind == qubit_kube::ResourceKind::Pods { row.name.clone() } else { String::new() },
            container,
            context,
            cluster: ctx.map(|c| c.cluster.clone()).unwrap_or_default(),
            user: ctx.map(|c| c.user.clone()).unwrap_or_default(),
            groups: Vec::new(),
            kubeconfig,
            filter: self.filter_query.clone(),
            resource_group: group.to_string(),
            resource_version: version.to_string(),
            resource_name: plural.to_string(),
            columns,
        }
    }

    /// Run a plugin on a row: checks read-only mode and asks first when the plugin says so.
    pub fn kc_run_plugin(&mut self, plugin: Plugin, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.kc_desktop_only(cx) {
            return;
        }
        if plugin.dangerous && self.kc_read_only() {
            self.show_toast(format!("{} is off in read-only mode", plugin.title()), cx);
            return;
        }
        let vars = self.kc_plugin_vars(row);
        if plugin.confirm || plugin.dangerous {
            self.kc_open_confirm(Confirm::Plugin { plugin: Box::new(plugin), vars: Box::new(vars) }, cx);
        } else {
            self.kc_execute_plugin(plugin, vars, window, cx);
        }
    }

    pub fn kc_execute_plugin(&mut self, plugin: Plugin, vars: PluginVars, window: &mut Window, cx: &mut Context<Self>) {
        if self.kc_desktop_only(cx) {
            return;
        }
        let args: Vec<String> = plugin.args.iter().map(|a| vars.substitute(a)).collect();
        let program = vars.substitute(&plugin.command);
        let command_line = display_command(&program, &args);
        let mut env: Vec<(String, OsString)> = vars.env().into_iter().map(|(k, v)| (k, OsString::from(v))).collect();
        env.push(("PATH".into(), plugin_path()));
        let title = if vars.name.is_empty() { plugin.title().to_string() } else { format!("{} · {}", plugin.title(), vars.name) };
        let launch = Launch {
            name: plugin.name.clone(),
            title,
            command_line,
            program,
            args,
            env,
            background: plugin.background,
            overwrite: plugin.overwrite_output,
        };
        self.kc_launch(launch, window, cx);
    }

    /// A login shell in the dock for the active context: `kubectl`, `helm` and friends talk to
    /// the cluster Qubit is showing, without touching the kubeconfig's own current context.
    pub fn kc_open_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kc_desktop_only(cx) {
            return;
        }
        let context = self.active_context_name();
        let kubeconfig = context_kubeconfig(&context, &crate::platform::temp_dir().join("qubit-plugins"))
            .unwrap_or_else(|_| qubit_kube::kubeconfig_env());
        // The Shell setting, else the login shell.
        let shell = self
            .settings
            .prefs
            .shell
            .clone()
            .filter(|s| std::path::Path::new(s).exists())
            .unwrap_or_else(crate::settings::default_shell);
        let mut env = vec![("PATH".to_string(), plugin_path())];
        if !kubeconfig.is_empty() {
            env.push(("KUBECONFIG".to_string(), OsString::from(kubeconfig)));
        }
        let launch = Launch {
            name: SHELL_RUN.into(),
            title: if context.is_empty() { "Terminal".into() } else { context.clone() },
            command_line: if context.is_empty() { shell.clone() } else { format!("{shell}  ·  kubectl context {context}") },
            args: crate::settings::shell_args(&shell),
            program: shell,
            env,
            background: false,
            overwrite: false,
        };
        self.kc_launch(launch, window, cx);
    }

    /// The dock's toggle (top bar button, ⌃`): opens a shell when the dock is empty, otherwise
    /// shows or hides it.
    pub fn kc_toggle_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dock = &mut self.kc.dock;
        if dock.runs.is_empty() {
            self.kc_open_shell(window, cx);
            return;
        }
        dock.collapsed = !dock.collapsed;
        if !dock.collapsed {
            self.kc_focus_active_run(window, cx);
        }
        cx.notify();
    }

    /// Puts keyboard focus in the active tab's terminal, if it has one.
    fn kc_focus_active_run(&self, window: &mut Window, cx: &mut Context<Self>) {
        let dock = &self.kc.dock;
        if let Some(RunBody::Terminal { term, .. }) = dock.runs.get(dock.active).map(|r| &r.body) {
            window.focus(&term.read(cx).focus_handle(cx), cx);
        }
    }

    /// ⌘W: closes the dock's active tab while the dock is showing.
    pub fn kc_close_active_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dock = &self.kc.dock;
        if dock.collapsed {
            return;
        }
        let Some(id) = dock.runs.get(dock.active).map(|r| r.id) else { return };
        self.kc_close_run(id, cx);
        self.kc_focus_active_run(window, cx);
    }

    /// ⌘⇧] / ⌘⇧[ and ⌃Tab: the next or previous tab, wrapping, showing the dock.
    pub fn kc_cycle_run(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.ssh_mode || self.kc.dock.runs.is_empty() {
            return;
        }
        let n = self.kc.dock.runs.len() as isize;
        let next = (self.kc.dock.active as isize + delta).rem_euclid(n) as usize;
        self.kc_select_run(next, window, cx);
    }

    /// ⌘1–9 in the dock: that tab.
    pub fn kc_select_run(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let dock = &mut self.kc.dock;
        if ix >= dock.runs.len() {
            return;
        }
        dock.active = ix;
        dock.collapsed = false;
        self.kc_focus_active_run(window, cx);
        cx.notify();
    }

    /// Shells and plugins run on the machine the app runs on. The browser can't start them (and
    /// the PATH and temp-folder lookups before a launch panic there), so it says so instead.
    fn kc_desktop_only(&mut self, cx: &mut Context<Self>) -> bool {
        if cfg!(target_family = "wasm") {
            self.show_toast("The terminal and plugins run in the Qubit desktop app".into(), cx);
            return true;
        }
        false
    }

    fn kc_launch(&mut self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) {
        if self.kc_desktop_only(cx) {
            return;
        }
        let Launch { name, title, command_line, program, args, env, background, overwrite } = launch;
        let cwd = Some(qubit_agent::proto::home_dir()).filter(|h| !h.as_os_str().is_empty());

        // overwriteOutput: reuse this plugin's previous tab instead of opening another.
        if let Some(i) = self.kc.dock.runs.iter().position(|r| overwrite && r.plugin == name) {
            self.kc.dock.runs.remove(i);
        }
        self.kc.dock.next_id += 1;
        let id = self.kc.dock.next_id;
        self.kc.dock.collapsed = false;

        if background {
            let spawned = Command::new(&program)
                .args(&args)
                .envs(env.iter().map(|(k, v)| (k, v)))
                .current_dir(cwd.unwrap_or_else(|| "/".into()))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            let (status, text) = match &spawned {
                Ok(_) => (RunStatus::Running, String::new()),
                Err(e) => (RunStatus::Failed(e.to_string()), String::new()),
            };
            self.kc.dock.runs.push(Run {
                id,
                plugin: name.clone(),
                title,
                command_line,
                body: RunBody::Output { text },
                status,
            });
            self.kc.dock.active = self.kc.dock.runs.len() - 1;
            cx.notify();
            let Ok(mut child) = spawned else { return };
            let (tx, rx) = mpsc::channel::<String>();
            for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
                .into_iter()
                .flatten()
            {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    for line in BufReader::new(stream).lines() {
                        let Ok(line) = line else { break };
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let mut lines = Vec::new();
                    let mut done = false;
                    loop {
                        match rx.try_recv() {
                            Ok(l) => lines.push(l),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                done = true;
                                break;
                            }
                        }
                    }
                    let exit = if done { child.wait().ok().map(|s| s.code()) } else { None };
                    let alive = this
                        .update(cx, |ws, cx| {
                            let Some(i) = ws.kc.dock.index_of(id) else { return false };
                            let run = &mut ws.kc.dock.runs[i];
                            if let RunBody::Output { text } = &mut run.body {
                                for l in lines {
                                    if text.len() < MAX_OUTPUT {
                                        text.push_str(&l);
                                        text.push('\n');
                                    }
                                }
                            }
                            if let Some(code) = exit {
                                run.status = RunStatus::Exited(code);
                                let name = run.title.clone();
                                if code != Some(0) {
                                    ws.show_toast(format!("{name} exited with {}", code.map(|c| c.to_string()).unwrap_or("a signal".into())), cx);
                                }
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        let _ = child.kill();
                        break;
                    }
                    if done {
                        break;
                    }
                }
            })
            .detach();
            return;
        }

        // Foreground: a local PTY in a terminal tab.
        let term = cx.new(GhosttyTerminal::new);
        let font = self.ssh.read(cx).prefs.terminal_font_px;
        term.update(cx, |t, cx| t.set_font_size(font, cx));
        let sub = cx.subscribe(&term, move |this, _, ev: &TerminalEvent, cx| {
            let Some(i) = this.kc.dock.index_of(id) else { return };
            let RunBody::Terminal { pty: Some(pty), .. } = &mut this.kc.dock.runs[i].body else { return };
            match ev {
                TerminalEvent::Input(bytes) => pty.write(bytes),
                TerminalEvent::Resize { cols, rows } => pty.resize(*cols, *rows),
                TerminalEvent::Copied => this.show_toast("Copied selection".into(), cx),
            }
        });
        let (cols, rows) = term.read(cx).size();
        let (tx, rx) = mpsc::channel::<PtyEvent>();
        let spawned = LocalPty::spawn(&program, &args, &env, cwd.as_deref(), cols.max(40), rows.max(8), tx);
        let status = match &spawned {
            Ok(_) => RunStatus::Running,
            Err(e) => RunStatus::Failed(e.to_string()),
        };
        if let Err(e) = &spawned {
            term.update(cx, |t, cx| t.write_local_notice(&format!("Could not start {program}: {e}"), cx));
        }
        window.focus(&term.read(cx).focus_handle(cx), cx);
        self.kc.dock.runs.push(Run {
            id,
            plugin: name,
            title,
            command_line,
            body: RunBody::Terminal { term: term.clone(), pty: spawned.ok(), _sub: sub },
            status,
        });
        self.kc.dock.active = self.kc.dock.runs.len() - 1;
        cx.notify();

        cx.spawn(async move |this, cx| {
            // Once the child exits, keep draining for a few ticks so trailing output lands
            // before the exit line.
            let mut exit: Option<Option<i32>> = None;
            let mut quiet_ticks = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let mut buf = Vec::new();
                while let Ok(PtyEvent::Output(b)) = rx.try_recv() {
                    buf.extend_from_slice(&b);
                    if buf.len() > 512 * 1024 {
                        break;
                    }
                }
                if exit.is_some() {
                    quiet_ticks = if buf.is_empty() { quiet_ticks + 1 } else { 0 };
                }
                let finish = exit.is_some() && quiet_ticks >= 3;
                let alive = this
                    .update(cx, |ws, cx| {
                        let Some(i) = ws.kc.dock.index_of(id) else { return false };
                        let run = &mut ws.kc.dock.runs[i];
                        let RunBody::Terminal { term, pty, .. } = &mut run.body else { return false };
                        if !buf.is_empty() {
                            term.update(cx, |t, cx| t.feed_bytes(&buf, cx));
                            cx.notify();
                        }
                        if exit.is_none() {
                            exit = pty.as_mut().and_then(|p| p.try_wait());
                        }
                        if finish {
                            let code = exit.flatten();
                            run.status = RunStatus::Exited(exit.unwrap_or(None));
                            let msg = match (exit, code) {
                                (_, Some(0)) => "\r\n[process exited]".to_string(),
                                (_, Some(c)) => format!("\r\n[process exited with {c}]"),
                                _ => "\r\n[process killed]".to_string(),
                            };
                            term.update(cx, |t, cx| t.feed_bytes(msg.as_bytes(), cx));
                            cx.notify();
                            return false;
                        }
                        pty.is_some()
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    fn kc_close_run(&mut self, id: u64, cx: &mut Context<Self>) {
        let dock = &mut self.kc.dock;
        if let Some(i) = dock.index_of(id) {
            let x = dock.slot_x(i);
            let run = dock.runs.remove(i);
            dock.closing.push(ClosingRun {
                id,
                width: tab_width(&run.title),
                terminal: matches!(run.body, RunBody::Terminal { .. }),
                title: run.title,
                x,
            });
            if dock.drag.is_some_and(|d| d.id == id) {
                dock.drag = None;
            }
            if dock.active >= dock.runs.len() {
                dock.active = dock.runs.len().saturating_sub(1);
            } else if dock.active > i {
                dock.active -= 1;
            }
        }
        cx.notify();
    }

    fn kc_begin_tab_drag(&mut self, id: u64, grab: f32, cx: &mut Context<Self>) {
        let dock = &mut self.kc.dock;
        let Some(ix) = dock.index_of(id) else { return };
        dock.drag = Some(TabDrag { id, grab, x: dock.slot_x(ix) });
        cx.notify();
    }

    /// Moves the dragged tab's left edge to `x` and reorders once its centre passes a neighbour's.
    fn kc_drag_tab_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let dock = &mut self.kc.dock;
        let Some(mut drag) = dock.drag else { return };
        let Some(ix) = dock.index_of(drag.id) else {
            dock.drag = None;
            return;
        };
        let active_id = dock.runs.get(dock.active).map(|r| r.id);
        let w = tab_width(&dock.runs[ix].title);
        let total = dock.slot_x(dock.runs.len()) - TAB_GAP;
        drag.x = x.clamp(0.0, (total - w).max(0.0));
        let centre = drag.x + w / 2.0;
        let run = dock.runs.remove(ix);
        let (mut slot, mut edge) = (0, 0.0);
        for r in &dock.runs {
            let tw = tab_width(&r.title);
            if centre > edge + tw / 2.0 {
                slot += 1;
            }
            edge += tw + TAB_GAP;
        }
        dock.runs.insert(slot, run);
        if let Some(i) = active_id.and_then(|a| dock.index_of(a)) {
            dock.active = i;
        }
        dock.drag = Some(drag);
        cx.notify();
    }

    fn kc_end_tab_drag(&mut self, cx: &mut Context<Self>) {
        if self.kc.dock.drag.take().is_some() {
            cx.notify();
        }
    }

    /// The plugin dock under the panes (nothing when no plugin has run). Its tabs match the SSH
    /// terminal's: raised pills in an inset strip, sliding on springs, with one highlight that
    /// springs to the active tab, and drag to reorder.
    pub fn kc_render_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.kc.dock.runs.is_empty() {
            self.kc.dock.closing.clear();
            self.kc.dock.drag = None;
            return div().into_any_element();
        }
        let t = QubitTheme::of(cx);
        let zoom = window.rem_size() / gpui::px(16.0);

        // Closing tabs shrink away in place, then drop.
        let mut finished = Vec::new();
        let closing: Vec<AnyElement> = self
            .kc
            .dock
            .closing
            .iter()
            .map(|c| {
                let p = spring_from(("kc-dock-tab-close", c.id as usize), 1.0, 0.0, Spring::SNAPPY, window).max(0.0);
                if p <= 0.02 {
                    finished.push(c.id);
                }
                div()
                    .absolute()
                    .top_0()
                    .left(px(c.x))
                    .w(px(c.width * p))
                    .h(px(TAB_H))
                    .overflow_hidden()
                    .opacity(p.min(1.0))
                    .child(
                        div()
                            .w(px(c.width))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .pl(px(5.0))
                            .child(run_icon(c.terminal, None, &t))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.0))
                                    .text_color(t.obsidian_muted)
                                    .child(c.title.clone()),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        self.kc.dock.closing.retain(|c| !finished.contains(&c.id));

        let dock = &self.kc.dock;
        let collapsed = dock.collapsed;
        let active = dock.active.min(dock.runs.len() - 1);
        let drag = dock.drag;
        let weak = cx.entity().downgrade();

        let mut slot_x = 0.0;
        let mut active_slot: Option<(f32, f32)> = None;
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(dock.runs.len());
        let mut dragged: Option<AnyElement> = None;
        for (i, run) in dock.runs.iter().enumerate() {
            let id = run.id;
            let on = i == active && !collapsed;
            let w = tab_width(&run.title);
            let my_slot = slot_x;
            slot_x += w + TAB_GAP;
            let held = drag.filter(|d| d.id == id);
            let x_key = ("kc-dock-tab-x", id as usize);
            let x = match held {
                Some(d) => {
                    spring_track(x_key, d.x, window);
                    d.x
                }
                None => spring_from(x_key, my_slot, my_slot, Spring::BOUNCY, window),
            };
            if on {
                active_slot = Some((x, w));
            }
            // Grows in from nothing with a small overshoot.
            let open = spring_from(("kc-dock-tab-open", id as usize), 0.0, 1.0, Spring::BOUNCY, window).max(0.0);
            let dot = match &run.status {
                RunStatus::Running => t.ok,
                RunStatus::Exited(Some(0)) => alpha(t.obsidian_ink, 0.35),
                RunStatus::Exited(_) | RunStatus::Failed(_) => t.err,
            };
            let weak = weak.clone();
            let el = div()
                .id(("kc-dock-tab", id as usize))
                .absolute()
                .top_0()
                .left(px(x))
                .w(px(w * open))
                .h(px(TAB_H))
                .overflow_hidden()
                .opacity(open.min(1.0))
                .rounded(px(999.0))
                .when(held.is_some(), |d| raised(d, 1.6, zoom, &t))
                .when(held.is_none() && !on, |d| d.hover(|s| s.bg(alpha(t.obsidian_ink, 0.06))))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(i) = this.kc.dock.index_of(id) {
                            this.kc.dock.active = i;
                            this.kc.dock.collapsed = false;
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_up(gpui::MouseButton::Middle, cx.listener(move |this, _, _, cx| this.kc_close_run(id, cx)))
                .on_drag(DraggedDockTab, move |_, offset, _window, cx| {
                    let grab = offset.x / gpui::px(1.0) / zoom;
                    let _ = weak.update(cx, |s, cx| s.kc_begin_tab_drag(id, grab, cx));
                    cx.new(|_| gpui::EmptyView)
                })
                .child(
                    div()
                        .w(px(w))
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .pl(px(5.0))
                        .pr(px(5.0))
                        .child(run_icon(matches!(run.body, RunBody::Terminal { .. }), Some(dot), &t))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(FONT_SANS)
                                .text_size(px(12.0))
                                .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                .text_color(if on { t.obsidian_ink } else { t.obsidian_muted })
                                .child(run.title.clone()),
                        )
                        .child(
                            div()
                                .id(("kc-dock-close", id as usize))
                                .size(px(20.0))
                                .rounded(px(999.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.14)))
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.kc_close_run(id, cx);
                                }))
                                .child(qubit_icon("x", 11.0, t.obsidian_muted)),
                        ),
                )
                .into_any_element();
            // The held tab paints last, above the ones sliding under it.
            if held.is_some() {
                dragged = Some(el);
            } else {
                tabs.push(el);
            }
        }
        let strip_w = spring("kc-dock-strip-w", (slot_x - TAB_GAP).max(0.0), Spring::BOUNCY, window);
        // While the active tab is held it draws its own raised pill, glued to the pointer; the
        // highlight just tracks it and takes over on release.
        let held_active = drag.is_some_and(|d| dock.runs.get(active).is_some_and(|r| r.id == d.id));
        let indicator = active_slot.and_then(|(x, w)| {
            if held_active {
                spring_track("kc-dock-ind-x", x, window);
                spring_track("kc-dock-ind-w", w, window);
                return None;
            }
            let ix = spring("kc-dock-ind-x", x, Spring::BOUNCY, window);
            let iw = spring("kc-dock-ind-w", w, Spring::BOUNCY, window);
            Some(
                div()
                    .absolute()
                    .top_0()
                    .left(px(ix))
                    .w(px(iw.max(0.0)))
                    .h(px(TAB_H))
                    .rounded(px(999.0))
                    .map(|d| raised(d, 1.0, zoom, &t))
                    .into_any_element(),
            )
        });

        let header = div()
            .mx(px(10.0))
            .mt(px(10.0))
            .mb(px(if collapsed { 10.0 } else { 0.0 }))
            .p(px(3.0))
            .rounded(px(999.0))
            // Pressed into the pane: darkest under the top lip, a faint lit edge along the bottom.
            .bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(hex(0x060607), 0.0),
                gpui::linear_color_stop(t.obsidian_code, 0.55),
            ))
            .border_b_1()
            .border_color(alpha(t.obsidian_ink, 0.07))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .id("kc-dock-tabs")
                    .flex_1()
                    .min_w_0()
                    .h(px(TAB_H))
                    .overflow_x_scroll()
                    .child(
                        div()
                            .relative()
                            .h(px(TAB_H))
                            .w(px(strip_w + TAB_GAP + 30.0))
                            // Positions come from the strip's own bounds, which move with its
                            // scroll, so a scrolled strip needs no correction.
                            .on_drag_move(cx.listener(move |this, e: &gpui::DragMoveEvent<DraggedDockTab>, _, cx| {
                                let Some(d) = this.kc.dock.drag else { return };
                                let local = (e.event.position.x - e.bounds.origin.x) / gpui::px(1.0) / zoom;
                                this.kc_drag_tab_to(local - d.grab, cx);
                            }))
                            .on_drop(cx.listener(|this, _: &DraggedDockTab, _, cx| this.kc_end_tab_drag(cx)))
                            .children(indicator)
                            .children(closing)
                            .children(tabs)
                            .children(dragged)
                            .child(
                                div().absolute().top_0().left(px(strip_w + TAB_GAP)).h(px(TAB_H)).flex().items_center().child(
                                    div()
                                        .id("kc-dock-new")
                                        .size(px(26.0))
                                        .rounded(px(999.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(alpha(t.obsidian_ink, 0.12)))
                                        .on_click(cx.listener(|this, _, window, cx| this.kc_open_shell(window, cx)))
                                        .child(qubit_icon("plus", 13.0, alpha(t.obsidian_ink, 0.7))),
                                ),
                            ),
                    ),
            )
            .child(
                div()
                    .id("kc-dock-collapse")
                    .size(px(26.0))
                    .rounded(px(999.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.12)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.kc.dock.collapsed = !this.kc.dock.collapsed;
                        cx.notify();
                    }))
                    .child(qubit_icon(if collapsed { "chevron-up" } else { "chevron-down" }, 13.0, alpha(t.obsidian_ink, 0.7))),
            );

        let run = &dock.runs[active];
        let body = (!collapsed).then(|| {
            let cmd_bar = div()
                .mx(px(10.0))
                .px(px(10.0))
                .h(px(26.0))
                .rounded(px(8.0))
                .bg(t.obsidian_code)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .whitespace_nowrap()
                        .text_color(alpha(t.obsidian_ink, 0.75))
                        .child(run.command_line.replace(['\n', '\r'], " ")),
                )
                .child(match &run.status {
                    RunStatus::Running if matches!(run.body, RunBody::Output { .. }) => {
                        qubit_spinner(11.0, t.obsidian_muted, window, cx).into_any_element()
                    }
                    RunStatus::Running => div().into_any_element(),
                    RunStatus::Exited(Some(0)) => status_text("Exited 0", t.obsidian_muted),
                    RunStatus::Exited(Some(c)) => status_text(&format!("Exited {c}"), t.err),
                    RunStatus::Exited(None) => status_text("Killed", t.err),
                    RunStatus::Failed(e) => status_text(&format!("Failed: {e}"), t.err),
                });
            let content: AnyElement = match &run.body {
                RunBody::Terminal { term, .. } => div().flex_1().min_h_0().px(px(6.0)).pb(px(6.0)).child(term.clone()).into_any_element(),
                RunBody::Output { text } => {
                    let shown = if text.is_empty() {
                        match run.status {
                            RunStatus::Running => String::new(),
                            _ => "(no output)".into(),
                        }
                    } else {
                        text.trim_end().to_string()
                    };
                    div()
                        .id(SharedString::from(format!("kc-dock-out-{}", run.id)))
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .px(px(14.0))
                        .py(px(8.0))
                        .font_family(FONT_MONO)
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .text_color(t.obsidian_ink)
                        .child(selectable_text(format!("kc-dock-text-{}", run.id), shown, alpha(t.accent, 0.38)))
                        .into_any_element()
                }
            };
            div().h(px(250.0)).pt(px(8.0)).flex().flex_col().gap(px(6.0)).child(cmd_bar).child(content)
        });

        div()
            .flex_shrink_0()
            .px(t.pane_gap)
            .pb(t.pane_gap)
            .child(
                qubit_obsidian_pane(&t)
                    .key_context("QubitDock")
                    .flex()
                    .flex_col()
                    // A drag let go outside the strip still ends (and the tab springs home).
                    .when(drag.is_some(), |d| d.capture_any_mouse_up(cx.listener(|this, _, _, cx| this.kc_end_tab_drag(cx))))
                    .child(header)
                    .children(body),
            )
            .into_any_element()
    }
}

/// A pill that pops up out of the inset strip: lit from above, with a soft shadow. `lift` scales
/// the shadow (the held tab floats higher than the active one). Same as the SSH terminal's tabs.
fn raised<E: Styled>(d: E, lift: f32, zoom: f32, t: &QubitTheme) -> E {
    let z = |v: f32| gpui::px(v * zoom);
    // Solid, pre-mixed onto the strip: a tab held over another must hide it, not show it through.
    d.bg(gpui::linear_gradient(
        180.0,
        gpui::linear_color_stop(qubit_ui::mix(t.obsidian_code, t.obsidian_ink, 0.20), 0.0),
        gpui::linear_color_stop(qubit_ui::mix(t.obsidian_code, t.obsidian_ink, 0.09), 1.0),
    ))
    .shadow(vec![
        gpui::BoxShadow {
            inset: false,
            color: alpha(hex(0x000000), 0.5),
            offset: gpui::point(z(0.0), z(1.0)),
            blur_radius: z(2.0),
            spread_radius: z(0.0),
        },
        gpui::BoxShadow {
            inset: false,
            color: alpha(hex(0x000000), 0.32 * lift.min(1.3)),
            offset: gpui::point(z(0.0), z(3.0 * lift)),
            blur_radius: z(8.0 * lift),
            spread_radius: z(-1.0),
        },
    ])
}

/// A run's squircle in its tab (a terminal or a bolt), the status dot tucked on its corner.
fn run_icon(terminal: bool, status: Option<gpui::Hsla>, t: &QubitTheme) -> gpui::Div {
    div()
        .relative()
        .flex_shrink_0()
        .child(
            div()
                .size(px(20.0))
                .rounded(px(6.0))
                .bg(alpha(t.obsidian_ink, 0.13))
                .flex()
                .items_center()
                .justify_center()
                .child(qubit_icon(if terminal { "terminal" } else { "bolt" }, 12.0, t.obsidian_ink)),
        )
        .when_some(status, |d, c| {
            d.child(
                div()
                    .absolute()
                    .right(px(-2.5))
                    .bottom(px(-2.5))
                    .size(px(9.0))
                    .rounded(px(999.0))
                    .border_2()
                    .border_color(hex(0x1b1b1e))
                    .bg(c),
            )
        })
}

fn status_text(s: &str, color: gpui::Hsla) -> AnyElement {
    div()
        .flex_shrink_0()
        .font_family(FONT_SANS)
        .text_size(px(11.0))
        .text_color(color)
        .child(s.to_string())
        .into_any_element()
}
