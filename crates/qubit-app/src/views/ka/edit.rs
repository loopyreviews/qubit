//! Editing a resource's YAML: in the inspector's YAML tab (our code editor) or in the user's own
//! editor (temp file, applied on every save).

use crate::ssh::widgets::{Tone, btn, red};
use crate::workspace::{InspectorTab, Workspace};
use gpui::{AnyElement, Context, Focusable, FontWeight, SharedString, Task, Window, div, prelude::*};
use qubit_kube::actions::{self, ApplyError, ApplyOutcome, EditTarget};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{QubitTheme, alpha, qubit_icon, qubit_obsidian_pill, qubit_spinner, spx as px};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

pub struct EditSession {
    pub uid: String,
    pub kind: ResourceKind,
    pub namespace: Option<String>,
    pub name: String,
    pub target: Option<EditTarget>,
    pub loading: bool,
    pub applying: bool,
    pub error: Option<ApplyError>,
    /// Editor version right after loading (anything else means unsaved changes).
    pub loaded_version: u64,
    pub load_error: Option<String>,
    /// Focus the editor on its next frame (set once the YAML arrives).
    pub focus_pending: std::cell::Cell<bool>,
}

pub struct ExternalEdit {
    pub uid: String,
    pub kind: ResourceKind,
    pub namespace: Option<String>,
    pub name: String,
    pub path: PathBuf,
    pub target: Option<EditTarget>,
    pub applying: bool,
    /// Last save's outcome: Ok(message) or Err(message).
    pub last: Option<Result<String, String>>,
    _watch: Task<()>,
}

/// 0-based line a YAML/API error points at ("… at line 12 column 3").
pub fn error_line_of(msg: &str) -> Option<usize> {
    let i = msg.find("line ")?;
    let digits: String = msg[i + 5..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<usize>().ok().filter(|n| *n > 0).map(|n| n - 1)
}

fn temp_path(kind: ResourceKind, ns: Option<&str>, name: &str) -> PathBuf {
    let dir = crate::platform::temp_dir().join("qubit-edit");
    let safe = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect::<String>();
    let file = match ns {
        Some(ns) => format!("{}-{}-{}.yaml", safe(kind.kubectl_name()), safe(ns), safe(name)),
        None => format!("{}-{}.yaml", safe(kind.kubectl_name()), safe(name)),
    };
    dir.join(file)
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Open a file in the user's default app for it, falling back to the default text editor.
fn open_in_editor(path: &std::path::Path) -> std::io::Result<()> {
    if !cfg!(target_os = "macos") {
        return crate::platform::open_file(path);
    }
    let ok = std::process::Command::new("open").arg(path).status().map(|s| s.success()).unwrap_or(false);
    if ok {
        return Ok(());
    }
    let st = std::process::Command::new("open").arg("-t").arg(path).status()?;
    if st.success() { Ok(()) } else { Err(std::io::Error::other("couldn't open an editor")) }
}

impl Workspace {
    pub(crate) fn ka_editing(&self, row: &ResourceRow) -> bool {
        self.ka.edit.as_ref().is_some_and(|e| e.uid == row.uid)
    }

    pub(crate) fn ka_begin_edit(&mut self, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            self.show_toast("Read-only".into(), cx);
            return;
        }
        if !actions::supports_edit(row.kind) {
            self.show_toast(format!("{} can't be edited", row.kind.label()), cx);
            return;
        }
        if self.selected_uid.as_deref() != Some(row.uid.as_str()) {
            self.select_resource_by_uid(&row.uid, window, cx);
        }
        self.set_inspector_tab(InspectorTab::Yaml, window, cx);
        self.ka.edit = Some(EditSession {
            uid: row.uid.clone(),
            kind: row.kind,
            namespace: row.namespace.clone(),
            name: row.name.clone(),
            target: None,
            loading: true,
            applying: false,
            error: None,
            loaded_version: 0,
            load_error: None,
            focus_pending: std::cell::Cell::new(false),
        });
        self.ka_load_edit(row.raw_json.clone(), cx);
    }

    fn ka_load_edit(&mut self, fallback: serde_json::Value, cx: &mut Context<Self>) {
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        let Some(e) = self.ka.edit.as_mut() else { return };
        e.loading = true;
        let (kind, ns, name, uid) = (e.kind, e.namespace.clone(), e.name.clone(), e.uid.clone());
        self.ka_spawn(
            async move { actions::fetch_for_edit(&ctx, demo, kind, ns.as_deref(), &name, &fallback).await },
            cx,
            move |ws, res, cx| {
                let editor = ws.ka.editor.clone();
                let Some(e) = ws.ka.edit.as_mut().filter(|e| e.uid == uid) else { return };
                e.loading = false;
                match res {
                    Ok(yaml) => {
                        e.target = actions::parse_edited_yaml(&yaml, None).ok().map(|(_, t)| t);
                        e.error = None;
                        e.load_error = None;
                        editor.update(cx, |ed, cx| ed.set_text(&yaml, cx));
                        e.loaded_version = editor.read(cx).version;
                        e.focus_pending.set(true);
                    }
                    Err(err) => e.load_error = Some(format!("{err:#}")),
                }
            },
        );
        cx.notify();
    }

    pub(crate) fn ka_cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ka.edit = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn ka_apply_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.ka.edit.as_mut() else { return };
        if e.loading || e.applying {
            return;
        }
        if self.ka.ro_forced || self.ka.ro.is_on(&self.active_context_name()) {
            return;
        }
        let Some(e) = self.ka.edit.as_mut() else { return };
        e.applying = true;
        e.error = None;
        let yaml = self.ka.editor.read(cx).text();
        let target = e.target.clone();
        let (uid, name) = (e.uid.clone(), e.name.clone());
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        self.ka_spawn(
            async move { actions::apply_edited_yaml(&ctx, demo, &yaml, target.as_ref()).await },
            cx,
            move |ws, res, cx| {
                let editor = ws.ka.editor.clone();
                let Some(e) = ws.ka.edit.as_mut().filter(|e| e.uid == uid) else { return };
                e.applying = false;
                match res {
                    Ok(outcome) => {
                        ws.ka.edit = None;
                        let msg = match outcome {
                            ApplyOutcome::Applied => format!("Applied `{name}`"),
                            ApplyOutcome::Unchanged => "No changes".to_string(),
                            ApplyOutcome::Demo => "Valid YAML. The demo cluster doesn't change".to_string(),
                        };
                        ws.show_toast(msg, cx);
                        ws.refresh_cluster(cx);
                    }
                    Err(err) => {
                        let line = match &err {
                            ApplyError::Invalid(m) => error_line_of(m),
                            _ => None,
                        };
                        editor.update(cx, |ed, cx| ed.show_error_line(line, cx));
                        e.error = Some(err);
                    }
                }
            },
        );
        cx.notify();
    }

    /// Reload after a conflict (loses the edits, like `kubectl edit` would).
    fn ka_reload_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.ka.edit.as_ref() else { return };
        let fallback = self.snapshot.rows(e.kind).iter().find(|r| r.uid == e.uid).map(|r| r.raw_json.clone()).unwrap_or_default();
        self.ka_load_edit(fallback, cx);
    }

    // ----- External editor -----

    pub(crate) fn ka_open_external(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.ka.edit.take() else { return };
        let yaml = self.ka.editor.read(cx).text();
        let path = temp_path(e.kind, e.namespace.as_deref(), &e.name);
        let write = path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&path, &yaml));
        if let Err(err) = write.and_then(|_| open_in_editor(&path)) {
            self.ka.edit = Some(e);
            self.show_toast(format!("Couldn't open an editor: {err}"), cx);
            return;
        }
        let watch_path = path.clone();
        let uid = e.uid.clone();
        let watch = cx.spawn(async move |this, cx| {
            let mut last = mtime(&watch_path);
            loop {
                cx.background_executor().timer(Duration::from_millis(600)).await;
                let now = mtime(&watch_path);
                if now == last || now.is_none() {
                    continue;
                }
                last = now;
                let Ok(text) = std::fs::read_to_string(&watch_path) else { continue };
                let alive = this.update(cx, |ws, cx| {
                    if ws.ka.external.as_ref().is_some_and(|x| x.uid == uid) {
                        ws.ka_apply_external(text, cx);
                        true
                    } else {
                        false
                    }
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.ka.external = Some(ExternalEdit {
            uid: e.uid,
            kind: e.kind,
            namespace: e.namespace,
            name: e.name,
            path,
            target: e.target,
            applying: false,
            last: None,
            _watch: watch,
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn ka_apply_external(&mut self, yaml: String, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        let Some(x) = self.ka.external.as_mut() else { return };
        x.applying = true;
        let target = x.target.clone();
        let (uid, kind, ns, name, path) = (x.uid.clone(), x.kind, x.namespace.clone(), x.name.clone(), x.path.clone());
        let (ctx, demo) = (self.active_context_name(), self.is_demo_active());
        self.ka_spawn(
            async move {
                let res = actions::apply_edited_yaml(&ctx, demo, &yaml, target.as_ref()).await;
                // After a write, refresh the file so the next save carries the new resourceVersion.
                let fresh = match &res {
                    Ok(ApplyOutcome::Applied) => {
                        actions::fetch_for_edit(&ctx, demo, kind, ns.as_deref(), &name, &serde_json::Value::Null).await.ok()
                    }
                    _ => None,
                };
                (res, fresh)
            },
            cx,
            move |ws, (res, fresh), cx| {
                let Some(x) = ws.ka.external.as_mut().filter(|x| x.uid == uid) else { return };
                x.applying = false;
                let at = chrono::Local::now().format("%H:%M:%S");
                x.last = Some(match res {
                    Ok(ApplyOutcome::Applied) => Ok(format!("Applied at {at}")),
                    Ok(ApplyOutcome::Unchanged) => Ok(format!("No changes at {at}")),
                    Ok(ApplyOutcome::Demo) => Ok("Valid. The demo cluster doesn't change".into()),
                    Err(e) => Err(e.to_string()),
                });
                if let Some(y) = fresh {
                    let _ = std::fs::write(&path, y);
                }
                ws.refresh_cluster(cx);
            },
        );
        cx.notify();
    }

    pub(crate) fn ka_stop_external(&mut self, cx: &mut Context<Self>) {
        if let Some(x) = self.ka.external.take() {
            let _ = std::fs::remove_file(&x.path);
        }
        cx.notify();
    }

    // ----- Rendering (YAML tab) -----

    /// The Edit pill for the YAML tab's toolbar (none in read-only mode or for kinds we can't edit).
    pub(crate) fn ka_yaml_toolbar_pills(&self, row: &ResourceRow, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.read_only() || !actions::supports_edit(row.kind) || row.crd_meta.is_some() {
            return Vec::new();
        }
        if self.ka.external.as_ref().is_some_and(|x| x.uid == row.uid) {
            return Vec::new();
        }
        let t = QubitTheme::of(cx);
        let row = row.clone();
        vec![qubit_obsidian_pill("ka-yaml-edit", "Edit", false, &t)
            .on_click(cx.listener(move |this, _, window, cx| this.ka_begin_edit(&row, window, cx)))
            .into_any_element()]
    }

    /// Strip under the YAML toolbar while the resource is open in an external editor.
    pub(crate) fn ka_yaml_banner(&self, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let x = self.ka.external.as_ref().filter(|x| x.uid == row.uid)?;
        let t = QubitTheme::of(cx);
        let (text, color) = match &x.last {
            _ if x.applying => ("Applying…".to_string(), t.obsidian_muted),
            Some(Ok(m)) => (m.clone(), qubit_ui::hex(0x34c759)),
            Some(Err(m)) => (m.clone(), red()),
            None => ("Saving the file applies it".to_string(), t.obsidian_muted),
        };
        let file = x.path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let path = x.path.clone();
        Some(
            div()
                .mx(px(10.0))
                .mt(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(t.obsidian_code)
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(if x.applying {
                    qubit_spinner(12.0, t.obsidian_muted, window, cx).into_any_element()
                } else {
                    qubit_icon("pencil", 13.0, t.obsidian_ink).into_any_element()
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.obsidian_ink).child(file))
                        .child(div().text_size(px(11.5)).text_color(color).child(text)),
                )
                .child(
                    qubit_obsidian_pill("ka-ext-reopen", "Open", false, &t).on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = open_in_editor(&path) {
                            this.show_toast(format!("Couldn't open an editor: {e}"), cx);
                        }
                    })),
                )
                .child(qubit_obsidian_pill("ka-ext-stop", "Done", true, &t).on_click(cx.listener(|this, _, _, cx| this.ka_stop_external(cx))))
                .into_any_element(),
        )
    }

    /// The YAML tab while editing: toolbar, inline error, and the editor.
    pub(crate) fn render_ka_yaml_editor(&self, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        if let Some(e) = self.ka.edit.as_ref().filter(|e| e.focus_pending.get() && !e.loading) {
            e.focus_pending.set(false);
            self.ka_focus_editor(window, cx);
        }
        let Some(e) = self.ka.edit.as_ref() else { return div().into_any_element() };
        let dirty = !e.loading && self.ka.editor.read(cx).version != e.loaded_version;
        let can_apply = !e.loading && !e.applying && e.load_error.is_none();
        let applying = e.applying;
        let error = e.error.clone();
        let load_error = e.load_error.clone();
        let loading = e.loading;
        let editor = self.ka.editor.clone();
        let _ = row;
        let toolbar = div()
            .mx(px(10.0))
            .mt(px(10.0))
            .pl(px(12.0))
            .pr(px(6.0))
            .py(px(5.0))
            .rounded(px(999.0))
            .bg(t.obsidian_code)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.obsidian_ink).child("Editing"))
                    .when(dirty, |d| d.child(div().size(px(6.0)).rounded(px(999.0)).bg(qubit_ui::hex(0xf5c518))))
                    .child(div().text_size(px(11.5)).text_color(alpha(t.obsidian_muted, 0.8)).child(qubit_ui::keys("⌘S applies", "Ctrl+S applies"))),
            )
            .child(
                qubit_obsidian_pill("ka-edit-external", "Open in Editor", false, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.ka_open_external(window, cx))),
            )
            .child(qubit_obsidian_pill("ka-edit-cancel", "Cancel", false, &t).on_click(cx.listener(|this, _, window, cx| this.ka_cancel_edit(window, cx))))
            .child(
                btn("ka-edit-apply", if applying { "Applying…" } else { "Apply" }, None, Tone::Create, can_apply, &t)
                    .h(px(26.0))
                    .when(can_apply, |b| b.on_click(cx.listener(|this, _, window, cx| this.ka_apply_edit(window, cx)))),
            );
        let err_strip = |id: &'static str, title: SharedString, msg: String, reload: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .mx(px(10.0))
                .mt(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(alpha(red(), 0.16))
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(div().pt(px(1.0)).child(qubit_icon("alert-triangle", 13.0, red())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.obsidian_ink).child(title))
                        .child(div().max_h(px(96.0)).overflow_hidden().text_size(px(11.5)).line_height(px(16.0)).text_color(alpha(t.obsidian_ink, 0.8)).child(msg)),
                )
                .when(reload, |d| {
                    d.child(qubit_obsidian_pill("ka-edit-reload", "Reload", true, &t).on_click(cx.listener(|this, _, _, cx| this.ka_reload_edit(cx))))
                })
        };
        let strip = match (&load_error, &error) {
            (Some(m), _) => Some(err_strip("ka-edit-err", "Couldn't load".into(), m.clone(), false, cx)),
            (_, Some(ApplyError::Conflict(m))) => Some(err_strip("ka-edit-err", "Changed on the cluster".into(), m.clone(), true, cx)),
            (_, Some(ApplyError::Invalid(m))) => Some(err_strip("ka-edit-err", "Invalid".into(), m.clone(), false, cx)),
            (_, Some(ApplyError::Other(m))) => Some(err_strip("ka-edit-err", "Not applied".into(), m.clone(), false, cx)),
            _ => None,
        };
        qubit_ui::qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .when_some(strip, |d, s| d.child(s))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(6.0))
                    .when(loading, |d| {
                        d.overflow_hidden().child(
                            qubit_ui::skeleton(window, cx).child(qubit_ui::skeleton_lines(24, true, qubit_ui::obsidian_bone_color(&t))),
                        )
                    })
                    .when(!loading, |d| d.child(editor)),
            )
            .into_any_element()
    }

    /// Focus the editor once it's on screen (after Edit is chosen from a menu).
    pub(crate) fn ka_focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        let fh = self.ka.editor.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_line_an_error_points_at() {
        assert_eq!(error_line_of("YAML: did not find expected key at line 12 column 3"), Some(11));
        assert_eq!(error_line_of("spec.replicas: Invalid value"), None);
        assert_eq!(error_line_of("at line 0"), None);
    }

    #[test]
    fn temp_files_are_named_after_the_resource() {
        let p = temp_path(ResourceKind::Deployments, Some("default"), "web/1");
        assert!(p.ends_with("qubit-edit/deployments-default-web_1.yaml"), "{p:?}");
    }
}
