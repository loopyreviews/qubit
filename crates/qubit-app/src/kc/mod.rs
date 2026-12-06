//! Logs, Helm and extensibility (the "KC" slice): workload and multi-container logs, Helm
//! release values/manifest/notes/history with rollback and uninstall, k9s plugins and hotkeys.
//!
//! Everything hangs off one `Workspace::kc` field; the hooks into shared files are:
//! `kc_prepare` (top of render), `kc_on_key_down` (root key handler), `kc_render_overlays`
//! (above popovers), `kc_render_dock` (below the panes), `kc_menu_rows` (row context menu and
//! inspector Actions menu), `kc_escape`, `kc_apply_env` (snapshot switches) and the Logs and
//! Release inspector tabs.

pub mod helm;
pub mod logs;
pub mod plugins;
pub mod pty;

use crate::ssh::widgets::{Tone, btn};
use crate::workspace::{ActivePopover, InspectorTab, Workspace};
use gpui::{
    AnyElement, Context, FontWeight, KeyDownEvent, MouseButton, SharedString, Window, div,
    prelude::*,
};
use qubit_kube::plugins::{ExtensionConfig, HotkeyTarget, Plugin, PluginVars, resolve_hotkey_command};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    FONT_MONO, FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_kbd, qubit_spinner,
    spx as px, tween_from,
};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

/// A confirmation the user must accept before something changes in the cluster or runs locally.
#[derive(Clone, Debug)]
pub enum Confirm {
    HelmRollback { namespace: String, name: String, to: i64, next: i64, hooks: Option<String> },
    HelmUninstall { namespace: String, name: String, hooks: Option<String> },
    Plugin { plugin: Box<Plugin>, vars: Box<PluginVars> },
}

/// Which dropdown of the logs toolbar is open.
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KcMenu {
    LogContainer,
    LogRange,
    LogMore,
}

pub struct KcState {
    pub logs: logs::LogView,
    pub helm: helm::HelmView,
    pub ext: ExtensionConfig,
    ext_stamp: Vec<(PathBuf, Option<SystemTime>)>,
    ext_checked: Option<Instant>,
    pub dock: plugins::Dock,
    pub confirm: Option<Confirm>,
    pub confirm_busy: bool,
    pub confirm_gen: u64,
    pub menu: Option<KcMenu>,
    pub menu_gen: u64,
    /// The menu a click-outside just closed, so the click on its own button doesn't reopen it.
    pub menu_closed: Option<(KcMenu, Instant)>,
}

impl KcState {
    pub fn new() -> Self {
        let ext = qubit_kube::plugins::load_extensions();
        Self {
            logs: logs::LogView::new(),
            helm: helm::HelmView::default(),
            ext_stamp: ext_stamps(),
            ext,
            ext_checked: Some(Instant::now()),
            dock: plugins::Dock::default(),
            confirm: None,
            confirm_busy: false,
            confirm_gen: 0,
            menu: None,
            menu_gen: 0,
            menu_closed: None,
        }
    }

    /// Re-read plugins.yaml / hotkeys.yaml when any of them changed (checked at most every 2s).
    fn maybe_reload_ext(&mut self) {
        if self.ext_checked.is_some_and(|t| t.elapsed().as_secs_f32() < 2.0) {
            return;
        }
        self.ext_checked = Some(Instant::now());
        let stamps = ext_stamps();
        if stamps != self.ext_stamp {
            self.ext_stamp = stamps;
            self.ext = qubit_kube::plugins::load_extensions();
        }
    }
}

/// Modification times of every file plugins/hotkeys could come from.
fn ext_stamps() -> Vec<(PathBuf, Option<SystemTime>)> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let k9s = std::env::var_os("K9S_CONFIG_DIR").map(PathBuf::from);
    let mut dirs = qubit_kube::plugins::k9s_config_dirs(&home, xdg.as_deref(), k9s.as_deref());
    dirs.push(qubit_kube::plugins::qubit_config_dir(&home));
    let mut out = Vec::new();
    for d in dirs {
        for f in ["plugins.yaml", "plugins.yml", "hotkeys.yaml", "hotkeys.yml"] {
            let p = d.join(f);
            let m = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            out.push((p, m));
        }
        let pd = d.join("plugins");
        let m = std::fs::metadata(&pd).and_then(|m| m.modified()).ok();
        out.push((pd.clone(), m));
        if let Ok(rd) = std::fs::read_dir(&pd) {
            for e in rd.flatten() {
                let m = e.metadata().and_then(|m| m.modified()).ok();
                out.push((e.path(), m));
            }
        }
    }
    out
}

/// Where a menu built by [`Workspace::kc_menu_rows`] sits (row heights differ slightly).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuPlace {
    RowContextMenu,
    InspectorActions,
}

impl Workspace {
    /// Read-only mode, for this context or every context.
    pub fn kc_read_only(&self) -> bool {
        self.read_only()
    }

    /// Called at the top of `Workspace::render`: reload changed config, keep the Release tab
    /// valid for the selection, and lazily load the selected release's history.
    pub fn kc_prepare(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.kc.maybe_reload_ext();
        let q = self.log_filter_query.clone();
        self.kc.logs.sync_filter(&q);
        let sel = self.selected_resource().cloned();
        if self.inspector_tab == InspectorTab::Release {
            match sel {
                Some(r) if r.kind == ResourceKind::HelmReleases => {
                    if self.kc.helm.uid.as_deref() != Some(r.uid.as_str()) {
                        self.kc_load_helm(&r, cx);
                    }
                }
                Some(_) => self.inspector_tab = InspectorTab::Overview,
                None => {}
            }
        }
    }

    /// Escape closes our menus and modal first. Returns whether it handled the key.
    pub fn kc_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.kc.menu.is_some() {
            self.kc.menu = None;
            cx.notify();
            return true;
        }
        if self.kc.confirm.is_some() && !self.kc.confirm_busy {
            self.kc.confirm = None;
            cx.notify();
            return true;
        }
        false
    }

    pub fn kc_toggle_menu(&mut self, menu: KcMenu, cx: &mut Context<Self>) {
        let just_closed = self.kc.menu_closed.take().is_some_and(|(m, at)| m == menu && at.elapsed().as_millis() < 250);
        if self.kc.menu == Some(menu) || just_closed {
            self.kc.menu = None;
        } else {
            self.kc.menu = Some(menu);
            self.kc.menu_gen = self.kc.menu_gen.wrapping_add(1);
        }
        cx.notify();
    }

    pub fn kc_open_confirm(&mut self, c: Confirm, cx: &mut Context<Self>) {
        self.popover = ActivePopover::None;
        self.kc.menu = None;
        self.kc.confirm = Some(c);
        self.kc.confirm_busy = false;
        self.kc.confirm_gen = self.kc.confirm_gen.wrapping_add(1);
        cx.notify();
    }

    fn kc_submit_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.kc.confirm.clone() else { return };
        match c {
            Confirm::HelmRollback { namespace, name, to, .. } => {
                self.kc.confirm_busy = true;
                self.kc_helm_rollback(namespace, name, to, cx);
            }
            Confirm::HelmUninstall { namespace, name, .. } => {
                self.kc.confirm_busy = true;
                self.kc_helm_uninstall(namespace, name, cx);
            }
            Confirm::Plugin { plugin, vars } => {
                self.kc.confirm = None;
                self.kc_execute_plugin(*plugin, *vars, window, cx);
            }
        }
        cx.notify();
    }

    /// Plugins and hotkeys while the table (the workspace itself) has focus.
    pub fn kc_on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.ssh_mode
            || self.palette_open
            || self.tour.is_some()
            || self.kc.confirm.is_some()
            || self.popover != ActivePopover::None
            || !self.focus_handle.is_focused(window)
        {
            return;
        }
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let key = k.key.as_str();
        let hit = |sc: &Option<qubit_kube::plugins::Shortcut>| {
            sc.as_ref().is_some_and(|s| s.matches(key, m.control, m.shift, m.alt, m.platform))
        };

        // Plugins for the active view (need a selected row), then hotkeys.
        let kind = self.active_kind;
        let read_only = self.kc_read_only();
        let plugin = self
            .kc
            .ext
            .plugins_for(kind, false, read_only)
            .into_iter()
            .find(|p| hit(&p.shortcut))
            .cloned();
        if let Some(p) = plugin {
            cx.stop_propagation();
            match self.selected_resource().cloned() {
                Some(row) => self.kc_run_plugin(p, &row, window, cx),
                None => self.show_toast(format!("Select a resource for {}", p.title()), cx),
            }
            return;
        }
        let hotkey = self.kc.ext.hotkeys.iter().find(|h| hit(&h.shortcut)).cloned();
        if let Some(h) = hotkey {
            cx.stop_propagation();
            match resolve_hotkey_command(&h.command) {
                HotkeyTarget::View { kind, namespace } => {
                    if let Some(ns) = namespace {
                        self.selected_namespace = ns;
                    }
                    self.select_kind(kind, cx);
                }
                HotkeyTarget::Context(name) => match self.contexts.iter().position(|c| c.name == name) {
                    Some(idx) => self.switch_context(idx, cx),
                    None => self.show_toast(format!("Context {name} not found"), cx),
                },
                HotkeyTarget::Unknown(cmd) => self.show_toast(format!("Unknown hotkey command: {cmd}"), cx),
            }
        }
    }

    /// Extra rows for a row's context menu or the inspector's Actions menu: Helm release
    /// actions and every plugin scoped to the row's kind.
    pub fn kc_menu_rows(&self, row: &ResourceRow, place: MenuPlace, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = QubitTheme::of(cx);
        let read_only = self.kc_read_only();
        let h = if place == MenuPlace::RowContextMenu { 30.0 } else { 32.0 };
        let item = |id: SharedString, icon: &'static str, label: String, danger: bool, kbd: Option<String>| {
            let fg = if danger { t.err } else { t.ink };
            let icon_col = if danger { t.err } else { t.muted };
            let hover_bg = if danger { alpha(t.err, 0.12) } else { qubit_ui::menu_hover(&t) };
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(9.0))
                .h(px(h))
                .px(px(10.0))
                .rounded(px(qubit_ui::MENU_ROW_RADIUS))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .child(qubit_icon(icon, 13.5, icon_col))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(FONT_SANS)
                        .text_size(px(12.5))
                        .font_weight(if danger { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(fg)
                        .truncate()
                        .child(label),
                )
                .when_some(kbd, |d, k| d.child(qubit_kbd(k, &t)))
        };
        let sep = || div().h(px(1.0)).mx(px(6.0)).my(px(3.0)).bg(t.rule).into_any_element();
        let mut out: Vec<AnyElement> = Vec::new();

        let plugins = self.kc.ext.plugins_for(row.kind, false, read_only);
        if !plugins.is_empty() {
            out.push(sep());
            for (i, p) in plugins.into_iter().enumerate() {
                let plugin = p.clone();
                let row_c = row.clone();
                out.push(
                    item(
                        SharedString::from(format!("kc-plugin-{i}-{}", p.name)),
                        if p.background { "bolt" } else { "terminal" },
                        p.title().to_string(),
                        p.dangerous,
                        p.shortcut.as_ref().map(|s| s.display()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.popover = ActivePopover::None;
                        this.kc_run_plugin(plugin.clone(), &row_c, window, cx);
                    }))
                    .into_any_element(),
                );
            }
        }

        if row.kind == ResourceKind::HelmReleases {
            let uid = row.uid.clone();
            out.push(sep());
            out.push(
                item("kc-helm-history".into(), "history", "History".into(), false, None)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.popover = ActivePopover::None;
                        this.select_resource_by_uid(&uid, window, cx);
                        this.kc.helm.section = helm::HelmSection::History;
                        this.set_inspector_tab(InspectorTab::Release, window, cx);
                    }))
                    .into_any_element(),
            );
            if !read_only {
                let row_c = row.clone();
                out.push(
                    item("kc-helm-uninstall".into(), "trash", "Uninstall".into(), true, None)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.popover = ActivePopover::None;
                            this.kc_ask_uninstall(&row_c, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        out
    }

    /// How many rows `kc_menu_rows` adds (for menu height clamping).
    pub fn kc_menu_row_count(&self, row: &ResourceRow) -> usize {
        let n = self.kc.ext.plugins_for(row.kind, false, self.kc_read_only()).len();
        let plugins = if n > 0 { n + 1 } else { 0 };
        let helm = if row.kind == ResourceKind::HelmReleases { 3 } else { 0 };
        plugins + helm
    }

    /// Modal confirmation and anything else that paints over the whole window.
    pub fn kc_render_overlays(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(confirm) = self.kc.confirm.clone() else {
            return div().into_any_element();
        };
        let t = QubitTheme::of(cx);
        let p = tween_from(("kc-confirm-in", self.kc.confirm_gen), 0.0, 1.0, Transition::OVERLAY, window);
        let busy = self.kc.confirm_busy;
        let (title, line, mono, action, tone, enabled) = match &confirm {
            Confirm::HelmRollback { name, to, next, hooks, .. } => {
                // The history may finish loading after the modal opened.
                let next = self.kc.helm.history.first().map(|r| r.version + 1).unwrap_or(*next);
                let hooks = hooks.clone().or_else(|| {
                    self.kc_loaded_revision(name, Some(*to)).and_then(|r| helm::hooks_for(r, &["pre-rollback", "post-rollback"]))
                });
                let hooks = &hooks;
                let helm_ok = qubit_kube::helm_ops::helm_binary().is_some();
                let line = match hooks {
                    Some(h) if helm_ok => format!("Has {h}, so this runs helm rollback."),
                    Some(h) => format!("Has {h}; install helm to run them."),
                    None => format!("Revision {next} re-applies revision {to}'s chart, values and manifest."),
                };
                (format!("Roll back {name} to revision {to}?"), line, None, "Roll back", Tone::Warn, hooks.is_none() || helm_ok)
            }
            Confirm::HelmUninstall { name, hooks, .. } => {
                let hooks = hooks
                    .clone()
                    .or_else(|| self.kc_loaded_revision(name, None).and_then(|r| helm::hooks_for(r, &["pre-delete", "post-delete"])));
                let hooks = &hooks;
                let helm_ok = qubit_kube::helm_ops::helm_binary().is_some();
                let line = match hooks {
                    Some(h) if helm_ok => format!("Has {h}, so this runs helm uninstall."),
                    Some(h) => format!("Has {h}; install helm to run them."),
                    None => "Deletes its resources and release history.".to_string(),
                };
                (format!("Uninstall {name}?"), line, None, "Uninstall", Tone::Danger, hooks.is_none() || helm_ok)
            }
            Confirm::Plugin { plugin, vars } => {
                let args: Vec<String> = plugin.args.iter().map(|a| vars.substitute(a)).collect();
                (
                    format!("Run {}?", plugin.title()),
                    String::new(),
                    Some(qubit_kube::plugins::display_command(&plugin.command, &args)),
                    "Run",
                    if plugin.dangerous { Tone::Danger } else { Tone::Primary },
                    true,
                )
            }
        };
        let enabled = enabled && !busy;
        div()
            .id("kc-confirm-layer")
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.36 * p))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(140.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if !this.kc.confirm_busy {
                        this.kc.confirm = None;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("kc-confirm-card")
                    .w(px(440.0))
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
                                    .child(title),
                            )
                            .when(!line.is_empty(), |d| {
                                d.child(div().text_size(px(12.5)).text_color(t.muted).child(line))
                            }),
                    )
                    .when_some(mono, |d, cmd| {
                        d.child(
                            div()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(8.0))
                                .bg(t.obsidian_code)
                                .text_color(t.obsidian_ink)
                                .font_family(FONT_MONO)
                                .text_size(px(11.5))
                                .line_height(px(16.0))
                                .child(cmd),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                btn("kc-confirm-cancel", "Cancel", None, Tone::Secondary, !busy, &t)
                                    .flex_1()
                                    .when(!busy, |b| {
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.kc.confirm = None;
                                            cx.notify();
                                        }))
                                    }),
                            )
                            .child(
                                btn("kc-confirm-ok", action, None, tone, enabled, &t)
                                    .flex_1()
                                    .when(busy, |b| {
                                        let fg = if tone == Tone::Warn { qubit_ui::hex(0x111111) } else { gpui::white() };
                                        b.child(qubit_spinner(12.0, fg, window, cx))
                                    })
                                    .when(enabled, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| {
                                            this.kc_submit_confirm(window, cx);
                                        }))
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// A loaded revision of release `name` (the current one when `version` is `None`).
    fn kc_loaded_revision(&self, name: &str, version: Option<i64>) -> Option<&qubit_kube::helm_ops::HelmRevision> {
        let h = &self.kc.helm.history;
        let rev = match version {
            Some(v) => h.iter().find(|r| r.version == v),
            None => h.first(),
        }?;
        (rev.release.get("name").and_then(|v| v.as_str()) == Some(name)).then_some(rev)
    }

    /// Scripted switches for screenshots (`QUBIT_KC_*`), applied once the snapshot row is selected.
    pub fn kc_apply_env(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        if let Some(tab) = var("QUBIT_KC_TAB") {
            let section = match tab.as_str() {
                "values" => Some(helm::HelmSection::Values),
                "manifest" => Some(helm::HelmSection::Manifest),
                "notes" => Some(helm::HelmSection::Notes),
                "history" => Some(helm::HelmSection::History),
                _ => None,
            };
            if let Some(s) = section {
                self.kc.helm.section = s;
                if var("QUBIT_KC_ALL_VALUES").is_some() {
                    self.kc.helm.all_values = true;
                }
                self.set_inspector_tab(InspectorTab::Release, window, cx);
            }
        }
        if let Some(v) = var("QUBIT_KC_LOGS") {
            for opt in v.split(',') {
                match opt {
                    "all" => {
                        self.kc.logs.all_containers = true;
                        self.start_log_stream(cx);
                    }
                    "tailall" => {
                        self.kc.logs.tail = logs::Tail::All;
                        self.start_log_stream(cx);
                    }
                    "wrap" => self.kc.logs.wrap = true,
                    "regex" => self.kc.logs.use_regex = true,
                    "highlight" => self.kc.logs.only_matching = false,
                    "notimestamps" => self.log_timestamps = false,
                    _ => {}
                }
            }
        }
        if let Some(q) = var("QUBIT_KC_LOG_FILTER") {
            self.log_search_open = true;
            self.log_filter_query = q.clone();
            self.log_filter_input.update(cx, |i, cx| i.set_text(&q, cx));
        }
        if let Some(m) = var("QUBIT_KC_MENU") {
            self.kc.menu = match m.as_str() {
                "container" => Some(KcMenu::LogContainer),
                "range" => Some(KcMenu::LogRange),
                "more" => Some(KcMenu::LogMore),
                _ => None,
            };
        }
        if let (Some(c), Some(row)) = (var("QUBIT_KC_CONFIRM"), self.selected_resource().cloned()) {
            {
                match c.as_str() {
                    "uninstall" => self.kc_ask_uninstall(&row, cx),
                    "rollback" => {
                        let ns = row.namespace.clone().unwrap_or_default();
                        let to = self.kc.helm.history.get(1).map(|r| r.version).unwrap_or(1);
                        let next = self.kc.helm.history.first().map(|r| r.version + 1).unwrap_or(2);
                        self.kc_open_confirm(Confirm::HelmRollback { namespace: ns, name: row.name.clone(), to, next, hooks: None }, cx);
                    }
                    name => {
                        if let Some(p) = self.kc.ext.plugins.iter().find(|p| p.name == name).cloned() {
                            let vars = self.kc_plugin_vars(&row);
                            self.kc_open_confirm(Confirm::Plugin { plugin: Box::new(p), vars: Box::new(vars) }, cx);
                        }
                    }
                }
            }
        }
        if var("QUBIT_KC_SHELL").is_some() {
            self.kc_open_shell(window, cx);
        }
        if let (Some(name), Some(row)) = (var("QUBIT_KC_RUN"), self.selected_resource().cloned()) {
            {
                for n in name.split(',') {
                    if let Some(p) = self.kc.ext.plugins.iter().find(|p| p.name == n).cloned() {
                        let vars = self.kc_plugin_vars(&row);
                        self.kc_execute_plugin(p, vars, window, cx);
                    }
                }
            }
        }
        match var("QUBIT_POPOVER").as_deref() {
            Some("context") => self.popover = ActivePopover::ContextPicker,
            Some("namespace") => self.popover = ActivePopover::NamespacePicker,
            Some("group") => self.popover = ActivePopover::GroupByPicker,
            _ => {}
        }
        if let (Some(_), Some(row)) = (var("QUBIT_KC_ROW_MENU"), self.selected_resource().cloned()) {
            {
                self.context_menu_uid = Some(row.uid.clone());
                self.context_menu_pos = Some((520.0, 210.0));
                self.popover = ActivePopover::RowContextMenu;
            }
        }
        if var("QUBIT_KC_ACTIONS").is_some() {
            self.popover = ActivePopover::InspectorActions;
        }
        cx.notify();
    }
}
