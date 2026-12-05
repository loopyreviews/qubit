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
    FONT_MONO, FONT_SANS, GhosttyTerminal, QubitTheme, TerminalEvent, alpha, qubit_icon,
    qubit_obsidian_pane, qubit_spinner, selectable_text, spx as px,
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
    next_id: u64,
}

impl Dock {
    fn index_of(&self, id: u64) -> Option<usize> {
        self.runs.iter().position(|r| r.id == id)
    }
}

/// A PATH that finds Homebrew tools even when the app was started from Finder.
fn plugin_path() -> OsString {
    let cur = std::env::var_os("PATH").unwrap_or_default();
    let mut parts: Vec<std::path::PathBuf> = std::env::split_paths(&cur).collect();
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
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
        let kubeconfig = context_kubeconfig(&context, &std::env::temp_dir().join("qubit-plugins")).unwrap_or_else(|_| {
            std::env::var("KUBECONFIG").unwrap_or_default()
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
        let args: Vec<String> = plugin.args.iter().map(|a| vars.substitute(a)).collect();
        let program = vars.substitute(&plugin.command);
        let command_line = display_command(&program, &args);
        let mut env: Vec<(String, OsString)> = vars.env().into_iter().map(|(k, v)| (k, OsString::from(v))).collect();
        env.push(("PATH".into(), plugin_path()));
        let title = if vars.name.is_empty() { plugin.title().to_string() } else { format!("{} · {}", plugin.title(), vars.name) };
        let cwd = std::env::var_os("HOME").map(std::path::PathBuf::from);

        // overwriteOutput: reuse this plugin's previous tab instead of opening another.
        if let Some(i) = self.kc.dock.runs.iter().position(|r| plugin.overwrite_output && r.plugin == plugin.name) {
            self.kc.dock.runs.remove(i);
        }
        self.kc.dock.next_id += 1;
        let id = self.kc.dock.next_id;
        self.kc.dock.collapsed = false;

        if plugin.background {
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
                plugin: plugin.name.clone(),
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
        window.focus(&term.read(cx).focus_handle(cx));
        self.kc.dock.runs.push(Run {
            id,
            plugin: plugin.name.clone(),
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
            dock.runs.remove(i);
            if dock.active >= dock.runs.len() {
                dock.active = dock.runs.len().saturating_sub(1);
            } else if dock.active > i {
                dock.active -= 1;
            }
        }
        cx.notify();
    }

    /// The plugin dock under the panes (nothing when no plugin has run).
    pub fn kc_render_dock(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let dock = &self.kc.dock;
        if dock.runs.is_empty() {
            return div().into_any_element();
        }
        let t = QubitTheme::of(cx);
        let collapsed = dock.collapsed;
        let active = dock.active.min(dock.runs.len() - 1);

        let tabs = div()
            .id("kc-dock-tabs")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_x_scroll()
            .children(dock.runs.iter().enumerate().map(|(i, run)| {
                let on = i == active && !collapsed;
                let dot = match &run.status {
                    RunStatus::Running => t.ok,
                    RunStatus::Exited(Some(0)) => alpha(t.obsidian_ink, 0.35),
                    RunStatus::Exited(_) | RunStatus::Failed(_) => t.err,
                };
                let id = run.id;
                div()
                    .id(("kc-dock-tab", run.id as usize))
                    .h(px(26.0))
                    .pl(px(10.0))
                    .pr(px(4.0))
                    .rounded(px(999.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .bg(if on { alpha(t.obsidian_ink, 0.14) } else { gpui::transparent_black() })
                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(i) = this.kc.dock.index_of(id) {
                            this.kc.dock.active = i;
                            this.kc.dock.collapsed = false;
                        }
                        cx.notify();
                    }))
                    .child(div().size(px(7.0)).rounded(px(999.0)).bg(dot))
                    .child(qubit_icon(
                        if matches!(run.body, RunBody::Terminal { .. }) { "terminal" } else { "bolt" },
                        12.0,
                        alpha(t.obsidian_ink, 0.6),
                    ))
                    .child(
                        div()
                            .max_w(px(220.0))
                            .truncate()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.0))
                            .text_color(if on { t.obsidian_ink } else { alpha(t.obsidian_ink, 0.7) })
                            .child(run.title.clone()),
                    )
                    .child(
                        div()
                            .id(("kc-dock-close", run.id as usize))
                            .size(px(18.0))
                            .rounded(px(999.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(alpha(t.obsidian_ink, 0.16)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.kc_close_run(id, cx);
                            }))
                            .child(qubit_icon("x", 10.5, t.obsidian_muted)),
                    )
            }));

        let header = div()
            .h(px(36.0))
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(tabs)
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
                        .text_color(alpha(t.obsidian_ink, 0.75))
                        .child(run.command_line.clone()),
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
            div().h(px(250.0)).flex().flex_col().gap(px(6.0)).child(cmd_bar).child(content)
        });

        div()
            .flex_shrink_0()
            .px(t.pane_gap)
            .pb(t.pane_gap)
            .child(qubit_obsidian_pane(&t).flex().flex_col().child(header).children(body))
            .into_any_element()
    }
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
