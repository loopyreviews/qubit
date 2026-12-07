//! Scripted steps for snapshots: `QUBIT_KA="kind:cronjobs;find:report;action:trigger"`.
//! Runs once the cluster has loaded, one step every ~350 ms (set QUBIT_SNAPSHOT_DELAY_MS long
//! enough for the script to finish before the capture). Steps:
//! `kind:<kubectl name>`, `view:pf`, `find:<name part>`, `inspect:<row>`, `tab:<overview|yaml|exec|logs>`,
//! `action:<pf|attach|edit|image|trigger|suspend|resume|cordon|uncordon|drain|node-shell>`,
//! `delete`, `submit`, `close`, `apply` (the YAML editor), `replace:<from>=><to>` (editor text), `menu` (row context menu), `actions` (inspector Actions menu),
//! `bench` (first forward), `type:<image|local|remote|requests|concurrency|path|grace|timeout>=<text>`,
//! `toggle:<n>` (nth switch in the open sheet), `ro` (toggle read-only), `ctx` (context picker),
//! `toast:<text>`, `fan` (spread the toast stack as if hovered), `hscroll:<px>` (slide the log lines sideways), `zoom:<factor>`, `switch:<context>`,
//! `shot:<png path>` (capture the window as it is now), `wait:<ms>`, `profile` (the profile menu),
//! `addkc:<kubeconfig path>`, `look:<context>|<name>|<glyph>|<#color>`, `editctx:<context>` (its editor in Settings),
//! `mouse:<x>,<y>` (move the pointer there, in window points, through the real hit test).

use super::KaAction;
use super::modals::KaModal;
use crate::workspace::{ActivePopover, InspectorTab, Workspace};
use gpui::{Context, Window};
use qubit_kube::ResourceKind;
use std::time::Duration;

fn action_of(s: &str) -> Option<KaAction> {
    Some(match s {
        "pf" => KaAction::PortForward,
        "attach" => KaAction::Attach,
        "edit" => KaAction::Edit,
        "image" => KaAction::SetImage,
        "trigger" => KaAction::Trigger,
        "suspend" => KaAction::Suspend,
        "resume" => KaAction::Resume,
        "cordon" => KaAction::Cordon,
        "uncordon" => KaAction::Uncordon,
        "drain" => KaAction::Drain,
        "node-shell" => KaAction::NodeShell,
        _ => return None,
    })
}

impl Workspace {
    /// Start the QUBIT_KA script as soon as the workspace exists.
    pub(crate) fn ka_start_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(script) = std::env::var("QUBIT_KA") else { return };
        let steps: Vec<String> = script.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        self.ka.script = Some(cx.spawn_in(window, async move |this, cx| {
            // Wait for the first load.
            for _ in 0..80 {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if matches!(this.update(cx, |ws, _| !ws.loading), Ok(true)) {
                    break;
                }
            }
            cx.background_executor().timer(Duration::from_millis(300)).await;
            for step in steps {
                if let Some(ms) = step.strip_prefix("wait:").and_then(|m| m.parse::<u64>().ok()) {
                    cx.background_executor().timer(Duration::from_millis(ms)).await;
                    continue;
                }
                let ok = this.update_in(cx, |ws, window, cx| {
                    ws.ka_script_step(&step, window, cx);
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(350)).await;
            }
        }));
    }

    fn ka_script_step(&mut self, step: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (cmd, arg) = step.split_once(':').unwrap_or((step, ""));
        match cmd {
            "kind" => {
                if let Some(k) = ResourceKind::ALL_TABLE_KINDS.iter().find(|k| k.kubectl_name() == arg) {
                    self.select_kind(*k, cx);
                }
            }
            "view" if arg == "pf" => self.select_kind(ResourceKind::PortForwards, cx),
            "find" => {
                if let Some(uid) = self.filtered_rows().iter().find(|r| r.name.contains(arg)).map(|r| r.uid.clone()) {
                    self.select_resource_by_uid(&uid, window, cx);
                }
            }
            "inspect" => {
                let ix = arg.parse::<usize>().unwrap_or(0);
                if let Some(uid) = self.filtered_rows().get(ix).map(|r| r.uid.clone()) {
                    self.select_resource_by_uid(&uid, window, cx);
                }
            }
            "tab" => {
                let tab = match arg {
                    "yaml" => InspectorTab::Yaml,
                    "exec" => InspectorTab::Exec,
                    "logs" => InspectorTab::Logs,
                    _ => InspectorTab::Overview,
                };
                self.set_inspector_tab(tab, window, cx);
            }
            "action" => {
                if let (Some(a), Some(uid)) = (action_of(arg), self.selected_uid.clone()) {
                    self.run_ka_action(a, &uid, window, cx);
                }
            }
            "delete" => {
                if let Some(r) = self.selected_resource().cloned() {
                    self.ka_confirm_delete(vec![(r.kind, r.namespace.clone(), r.name.clone())], window, cx);
                }
            }
            "submit" => self.ka_modal_submit(window, cx),
            "apply" => self.ka_apply_edit(window, cx),
            "replace" => {
                if let Some((from, to)) = arg.split_once("=>") {
                    let editor = self.ka.editor.clone();
                    let t = editor.read(cx).text().replacen(from, to, 1);
                    editor.update(cx, |e, cx| e.set_text(&t, cx));
                }
            }
            "close" => self.ka_close_modal(window, cx),
            "menu" => {
                if let Some(uid) = self.selected_uid.clone() {
                    self.context_menu_uid = Some(uid);
                    self.context_menu_pos = Some((640.0, 220.0));
                    self.popover = ActivePopover::RowContextMenu;
                }
            }
            "actions" => self.popover = ActivePopover::InspectorActions,
            "ctx" => self.popover = ActivePopover::ContextPicker,
            "profile" => self.popover = ActivePopover::ProfileMenu,
            "addkc" => self.add_kubeconfig_paths(vec![std::path::PathBuf::from(arg)], cx),
            // look:<context>|<display name>|<glyph>|<#color>; empty parts stay unset.
            "look" => {
                let mut parts = arg.split('|');
                let ctx = parts.next().unwrap_or_default().to_string();
                let opt = |s: Option<&str>| s.filter(|v| !v.is_empty()).map(str::to_string);
                let (name, icon, color) = (opt(parts.next()), opt(parts.next()), opt(parts.next()));
                self.set_cluster_look(&ctx, cx, |l| {
                    l.name = name;
                    l.icon = icon;
                    l.color = color;
                });
            }
            "editctx" => self.open_cluster_editor(arg.to_string(), window, cx),
            "toast" => self.show_toast(arg.to_string(), cx),
            "fan" => self.toasts_hover = true,
            "mouse" => {
                let mut xy = arg.split(',').filter_map(|v| v.trim().parse::<f32>().ok());
                if let (Some(x), Some(y)) = (xy.next(), xy.next()) {
                    // After this update returns: the event reaches this view's own listeners.
                    window.defer(cx, move |window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: gpui::point(gpui::px(x), gpui::px(y)),
                                pressed_button: None,
                                modifiers: gpui::Modifiers::default(),
                            }),
                            cx,
                        );
                    });
                }
            }
            "switch" => {
                if let Some(i) = self.contexts.iter().position(|c| c.name == arg) {
                    self.switch_context(i, cx);
                }
            }
            "shot" => {
                if let Err(e) = crate::snapshot::capture_window(window, std::path::Path::new(arg)) {
                    eprintln!("shot {arg}: {e:#}");
                }
            }
            "zoom" => self.zoom = arg.parse().unwrap_or(1.0),
            "hscroll" => self.kc.logs.h_scroll = arg.parse().unwrap_or(0.0),
            "ro" => self.toggle_read_only_context(cx),
            "bench" => {
                if let Some(id) = self.ka.forwards.first().map(|f| f.id) {
                    self.ka_open_bench(id, window, cx);
                }
            }
            "toggle" => {
                let n = arg.parse::<usize>().unwrap_or(0);
                if let Some(m) = self.ka.modal.as_mut() {
                    match m {
                        KaModal::Delete { opts, .. } => match n {
                            0 => opts.force = !opts.force,
                            1 => opts.cascade = qubit_kube::actions::Cascade::Orphan,
                            _ => opts.cascade = qubit_kube::actions::Cascade::Foreground,
                        },
                        KaModal::Drain { opts, .. } => match n {
                            0 => opts.ignore_daemonsets = !opts.ignore_daemonsets,
                            1 => opts.delete_emptydir_data = !opts.delete_emptydir_data,
                            _ => opts.force = !opts.force,
                        },
                        _ => {}
                    }
                }
            }
            "type" => {
                let (field, text) = arg.split_once('=').unwrap_or((arg, ""));
                let i = &self.ka.inputs;
                let input = match field {
                    "image" => Some(i.image.clone()),
                    "local" => Some(i.local_port.clone()),
                    "remote" => Some(i.remote_port.clone()),
                    "requests" => Some(i.bench_requests.clone()),
                    "concurrency" => Some(i.bench_concurrency.clone()),
                    "path" => Some(i.bench_path.clone()),
                    "grace" => Some(i.drain_grace.clone()),
                    "timeout" => Some(i.drain_timeout.clone()),
                    _ => None,
                };
                if let Some(input) = input {
                    input.update(cx, |x, cx| x.set_text(text, cx));
                }
                if field == "editor" {
                    // Append a line to the YAML editor (shows the unsaved dot / an invalid apply).
                    let editor = self.ka.editor.clone();
                    let t = format!("{}{}\n", editor.read(cx).text(), text.replace("\\n", "\n"));
                    editor.update(cx, |e, cx| e.set_text(&t, cx));
                }
            }
            _ => eprintln!("QUBIT_KA: unknown step `{step}`"),
        }
    }
}
