//! App settings: a modal over the app (⌘,) with a page per area and every keyboard shortcut.
//! Device-local, kept under `settings` in the app's prefs file beside the tour's and read-only
//! mode's keys. SSH's own preferences (font size, keepalive, auto-lock, layout) stay in its prefs
//! file; these pages edit them in place.

mod clusters;
pub mod keymap;
mod view;

use crate::workspace::Workspace;
use gpui::{AppContext, Context, Entity, FocusHandle, Subscription, Window};
use qubit_kube::ResourceKind;
use qubit_ui::{InputChanged, InputEscaped, Mode, QubitInput, QubitTheme};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use web_time::Instant;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchMode {
    #[default]
    Last,
    Kubernetes,
    Ssh,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartView {
    #[default]
    Overview,
    Pods,
    Deployments,
    Nodes,
    Services,
    Events,
}

impl StartView {
    pub const ALL: [StartView; 6] =
        [Self::Overview, Self::Pods, Self::Deployments, Self::Nodes, Self::Services, Self::Events];

    pub fn kind(self) -> ResourceKind {
        match self {
            Self::Overview => ResourceKind::Overview,
            Self::Pods => ResourceKind::Pods,
            Self::Deployments => ResourceKind::Deployments,
            Self::Nodes => ResourceKind::Nodes,
            Self::Services => ResourceKind::Services,
            Self::Events => ResourceKind::Events,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Pods => "Pods",
            Self::Deployments => "Deployments",
            Self::Nodes => "Nodes",
            Self::Services => "Services",
            Self::Events => "Events",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemePref,
    /// Colour theme (`qubit_ui::Tint::key`): graphite, blue, purple…
    pub tint: String,
    pub zoom: f32,
    pub reduce_motion: bool,
    pub sidebar_at_launch: bool,
    pub launch_mode: LaunchMode,
    /// The mode the app was last in, for `LaunchMode::Last`.
    pub last_ssh: bool,
    /// Kubernetes-only: SSH mode is hidden and can't be entered (the host or env can force it).
    pub kube_only: bool,
    pub auto_update: bool,
    pub start_view: StartView,
    /// Seconds between live refreshes; 0 = only on ⌘R.
    pub refresh_secs: u32,
    pub page_size: usize,
    pub hide_managed_fields: bool,
    /// Log lines loaded on open; 0 = all.
    pub log_tail: u32,
    pub log_timestamps: bool,
    pub log_wrap: bool,
    /// The dock's shell; None = the login shell ($SHELL).
    pub shell: Option<String>,
    /// Command id → keystroke ("" = no shortcut). Only changed commands are kept.
    pub keybindings: BTreeMap<String, String>,
    /// Kubeconfig files added in Settings, read after `$KUBECONFIG` / `~/.kube/config`.
    pub kubeconfigs: Vec<String>,
    /// Each context's display name and icon, by context name.
    pub cluster_looks: BTreeMap<String, crate::clusters::ClusterLook>,
    /// Contexts shown together as one (the cluster mesh), the primary first; empty = one cluster.
    pub mesh_contexts: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePref::System,
            tint: "graphite".into(),
            zoom: 1.0,
            reduce_motion: false,
            sidebar_at_launch: true,
            launch_mode: LaunchMode::Last,
            last_ssh: false,
            kube_only: false,
            auto_update: true,
            start_view: StartView::Overview,
            refresh_secs: 8,
            page_size: crate::workspace::DEFAULT_TABLE_PAGE_SIZE,
            hide_managed_fields: true,
            log_tail: 500,
            log_timestamps: true,
            log_wrap: false,
            shell: None,
            keybindings: BTreeMap::new(),
            kubeconfigs: Vec::new(),
            cluster_looks: BTreeMap::new(),
            mesh_contexts: Vec::new(),
        }
    }
}

fn prefs_path() -> PathBuf {
    qubit_vault::QubitVault::default_data_dir().join("app-prefs.json")
}

fn read_prefs_file() -> serde_json::Value {
    std::fs::read(prefs_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// One top-level key of the prefs file (beside `settings`).
pub fn read_pref(key: &str) -> Option<serde_json::Value> {
    read_prefs_file().get(key).cloned()
}

/// Set one top-level key of the prefs file, keeping the others. Best effort.
pub fn write_pref(key: &str, value: serde_json::Value) {
    let mut prefs = read_prefs_file();
    prefs[key] = value;
    let path = prefs_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&prefs) {
        let _ = std::fs::write(path, bytes);
    }
}

impl AppSettings {
    /// Snapshot runs (QUBIT_SNAPSHOT) start from the defaults, so screenshots don't depend on
    /// this Mac's choices.
    pub fn load() -> Self {
        if std::env::var_os("QUBIT_SNAPSHOT").is_some() {
            return Self::default();
        }
        read_prefs_file()
            .get("settings")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Merged into the prefs file; other keys are kept. Best effort.
    pub fn save(&self) {
        if std::env::var_os("QUBIT_SNAPSHOT").is_some() {
            return;
        }
        let mut prefs = read_prefs_file();
        prefs["settings"] = serde_json::to_value(self).unwrap_or_default();
        let path = prefs_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&prefs) {
            let _ = std::fs::write(path, bytes);
        }
    }
}

pub const ZOOMS: [f32; 8] = [0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5];
pub const REFRESHES: [u32; 6] = [0, 5, 8, 15, 30, 60];
pub const TAILS: [u32; 5] = [100, 500, 1000, 5000, 0];

/// Shells offered for the dock, when installed.
pub fn shells() -> Vec<Option<String>> {
    let mut out = vec![None];
    if cfg!(windows) {
        for s in windows_shells() {
            out.push(Some(s));
        }
        return out;
    }
    for s in ["/bin/zsh", "/bin/bash", "/opt/homebrew/bin/fish", "/usr/local/bin/fish", "/usr/bin/fish", "/opt/homebrew/bin/nu", "/usr/local/bin/nu"] {
        if std::path::Path::new(s).exists() {
            out.push(Some(s.to_string()));
        }
    }
    out
}

/// `name` on `PATH`, as a full path.
fn on_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

/// Windows' shells, when installed: PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, WSL.
fn windows_shells() -> Vec<String> {
    let mut out = Vec::new();
    for name in ["pwsh.exe", "powershell.exe", "cmd.exe"] {
        if let Some(p) = on_path(name) {
            out.push(p);
        }
    }
    let git_bash = std::env::var_os("ProgramFiles")
        .map(|p| std::path::PathBuf::from(p).join("Git").join("bin").join("bash.exe"))
        .filter(|p| p.is_file());
    if let Some(p) = git_bash {
        out.push(p.to_string_lossy().into_owned());
    }
    if let Some(p) = on_path("wsl.exe") {
        out.push(p);
    }
    out
}

/// The dock's shell when the Shell setting is the default: `$SHELL` (zsh when unset) on macOS
/// and Linux; PowerShell 7, else Windows PowerShell, on Windows.
pub fn default_shell() -> String {
    if cfg!(windows) {
        return windows_shells().into_iter().next().unwrap_or_else(|| "powershell.exe".into());
    }
    std::env::var("SHELL").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "/bin/zsh".into())
}

/// How the dock starts `shell`: a login shell on macOS and Linux (and Git Bash); no banner for
/// PowerShell.
pub fn shell_args(shell: &str) -> Vec<String> {
    let name = std::path::Path::new(shell)
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match name.as_str() {
        "pwsh" | "powershell" => vec!["-NoLogo".into()],
        "cmd" | "wsl" => Vec::new(),
        "bash" if cfg!(windows) => vec!["--login".into(), "-i".into()],
        _ => vec!["-l".into()],
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Appearance,
    Keybindings,
    Clusters,
    Logs,
    Terminal,
    Ssh,
    Account,
    About,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Appearance => "Appearance",
            Page::Keybindings => "Keybindings",
            Page::Clusters => "Clusters",
            Page::Logs => "Logs",
            Page::Terminal => "Terminal",
            Page::Ssh => "Connections",
            Page::Account => "Account",
            Page::About => "About",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Page::General => "settings",
            Page::Appearance => "sun",
            Page::Keybindings => "command",
            Page::Clusters => "brand-kubernetes",
            Page::Logs => "file-text",
            Page::Terminal => "terminal",
            Page::Ssh => "server",
            Page::Account => "user",
            Page::About => "info-circle",
        }
    }
}

/// The sidebar: groups of pages, each under an optional label.
pub const NAV: [(Option<&str>, &[Page]); 4] = [
    (None, &[Page::General, Page::Appearance, Page::Keybindings]),
    (Some("Kubernetes"), &[Page::Clusters, Page::Logs, Page::Terminal]),
    (Some("SSH"), &[Page::Ssh, Page::Account]),
    (None, &[Page::About]),
];

pub struct SettingsUi {
    pub prefs: AppSettings,
    pub open: bool,
    pub page: Page,
    /// On a phone, Settings opens on its list of pages and a page covers it: whether one does.
    pub page_open: bool,
    pub open_gen: u64,
    pub page_gen: u64,
    pub focus: FocusHandle,
    pub search: Entity<QubitInput>,
    pub query: String,
    /// The open dropdown, by id, and the one a click outside just closed (so the click on its own
    /// trigger doesn't reopen it).
    pub dropdown: Option<&'static str>,
    pub dropdown_closed: Option<(&'static str, Instant)>,
    pub dropdown_gen: u64,
    /// The command whose shortcut is being recorded, and the interceptor that takes the keys.
    pub recording: Option<&'static str>,
    /// The context whose name and icon are being edited, and the name field.
    pub cluster_edit: Option<String>,
    pub cluster_edit_gen: u64,
    pub cluster_edit_closed: Option<(String, Instant)>,
    pub cluster_name: Entity<QubitInput>,
    /// The kubeconfig files and how many contexts each defines (`None`: can't be read), read
    /// when Settings opens and when a file is added or removed.
    pub kube_files: Vec<(PathBuf, Option<usize>)>,
    pub(crate) _intercept: Option<Subscription>,
    _subs: Vec<Subscription>,
}

impl SettingsUi {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| QubitInput::new("Search", window, cx).bare());
        let cluster_name = cx.new(|cx| QubitInput::new("Name", window, cx).bare());
        let subs = vec![
            cx.subscribe(&cluster_name, |this, _, ev: &InputChanged, cx| {
                if let Some(name) = this.settings.cluster_edit.clone() {
                    let v = ev.0.trim().to_string();
                    this.set_cluster_look(&name, cx, |l| l.name = (!v.is_empty()).then_some(v));
                }
            }),
            cx.subscribe_in(&cluster_name, window, |this, _, _: &InputEscaped, window, cx| {
                this.close_cluster_editor(window, cx);
            }),
            cx.subscribe_in(&cluster_name, window, |this, _, _: &qubit_ui::InputSubmitted, window, cx| {
                this.close_cluster_editor(window, cx);
            }),
            cx.subscribe(&search, |this, _, ev: &InputChanged, cx| {
                this.settings.query = ev.0.clone();
                this.settings.dropdown = None;
                cx.notify();
            }),
            cx.subscribe_in(&search, window, |this, _, _: &InputEscaped, window, cx| {
                if this.settings.query.is_empty() {
                    this.close_settings(window, cx);
                } else {
                    this.settings.query.clear();
                    this.settings.search.update(cx, |i, cx| i.clear(cx));
                    window.focus(&this.settings.focus, cx);
                    cx.notify();
                }
            }),
        ];
        Self {
            prefs: AppSettings::load(),
            open: false,
            page: Page::General,
            page_open: false,
            open_gen: 0,
            page_gen: 0,
            focus: cx.focus_handle(),
            search,
            query: String::new(),
            dropdown: None,
            dropdown_closed: None,
            dropdown_gen: 0,
            recording: None,
            cluster_edit: None,
            cluster_edit_gen: 0,
            cluster_edit_closed: None,
            cluster_name,
            kube_files: Vec::new(),
            _intercept: None,
            _subs: subs,
        }
    }
}

impl Workspace {
    pub fn open_settings(&mut self, page: Option<Page>, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.open && page.is_none() {
            self.close_settings(window, cx);
            return;
        }
        self.palette_open = false;
        self.popover = crate::workspace::ActivePopover::None;
        if !self.settings.open {
            self.settings.open_gen += 1;
            self.settings.page_open = false;
        }
        self.settings.open = true;
        self.refresh_kube_files();
        if let Some(p) = page {
            let p = if self.kube_only && matches!(p, Page::Ssh | Page::Account) {
                Page::General
            } else {
                p
            };
            self.settings_go(p, cx);
        }
        window.focus(&self.settings.focus, cx);
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_stop_recording(cx);
        self.settings.cluster_edit = None;
        self.settings.open = false;
        self.settings.dropdown = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn settings_go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.settings.page_open = true;
        if self.settings.page != page {
            self.settings.page = page;
            self.settings.page_gen += 1;
        }
        self.settings.dropdown = None;
        self.settings_stop_recording(cx);
        if !self.settings.query.is_empty() {
            self.settings.query.clear();
            self.settings.search.update(cx, |i, cx| i.clear(cx));
        }
        cx.notify();
    }

    /// Back from a page to the list of pages (the phone layout).
    pub(crate) fn settings_back(&mut self, cx: &mut Context<Self>) {
        self.settings.page_open = false;
        self.settings.dropdown = None;
        self.settings.page_gen += 1;
        self.settings_stop_recording(cx);
        cx.notify();
    }

    /// Change a setting, save, and repaint.
    pub(crate) fn settings_set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AppSettings)) {
        f(&mut self.settings.prefs);
        self.settings.dropdown = None;
        self.settings.prefs.save();
        cx.notify();
    }

    /// Settings that act at launch and on the live app: theme, motion, zoom, views, logs.
    pub(crate) fn apply_launch_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.settings.prefs.clone();
        qubit_ui::set_reduce_motion(p.reduce_motion);
        self.apply_theme(window, cx);
        self.zoom = p.zoom.clamp(0.7, 1.6);
        self.sidebar_open = p.sidebar_at_launch;
        if std::env::var_os("QUBIT_VIEW").is_none() {
            self.active_kind = p.start_view.kind();
        }
        self.table_page_size = p.page_size;
        self.strip_managed_fields = p.hide_managed_fields;
        self.log_timestamps = p.log_timestamps;
        self.kc.logs.wrap = p.log_wrap;
        self.kc.logs.tail = tail_of(p.log_tail);
        let font = self.ssh.read(cx).prefs.terminal_font_px;
        self.exec_terminal.update(cx, |t, cx| t.set_font_size(font, cx));

        // Snapshots: QUBIT_SETTINGS=<page> opens the modal there (QUBIT_SETTINGS_QUERY searches,
        // QUBIT_SETTINGS_RECORD=<command id> shows a shortcut being recorded).
        if let Ok(name) = std::env::var("QUBIT_SETTINGS") {
            let page = [Page::General, Page::Appearance, Page::Keybindings, Page::Clusters, Page::Logs, Page::Terminal, Page::Ssh, Page::Account, Page::About]
                .into_iter()
                .find(|p| p.title().eq_ignore_ascii_case(&name) || format!("{p:?}").eq_ignore_ascii_case(&name))
                .unwrap_or(Page::General);
            self.settings.open = true;
            self.settings.page = page;
            self.settings.open_gen = 1;
            if let Ok(q) = std::env::var("QUBIT_SETTINGS_QUERY") {
                self.settings.query = q.clone();
                self.settings.search.update(cx, |i, cx| i.set_text(&q, cx));
            }
            if let Ok(d) = std::env::var("QUBIT_SETTINGS_DROPDOWN") {
                self.settings.dropdown = Some(Box::leak(d.into_boxed_str()));
            }
            if let Ok(id) = std::env::var("QUBIT_SETTINGS_RECORD") {
                self.settings.recording = keymap::commands().into_iter().find(|c| c.id == id).map(|c| c.id);
            }
            self.refresh_kube_files();
            window.focus(&self.settings.focus, cx);
            // QUBIT_SETTINGS_CLUSTER=<context> opens that context's name and icon editor.
            if let Ok(ctx) = std::env::var("QUBIT_SETTINGS_CLUSTER") {
                self.open_cluster_editor(ctx, window, cx);
            }
        }
    }

    /// Light or dark from the theme setting (System follows macOS). QUBIT_MODE wins for snapshots.
    pub(crate) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tint = qubit_ui::Tint::from_key(&std::env::var("QUBIT_TINT").unwrap_or_else(|_| self.settings.prefs.tint.clone()));
        if QubitTheme::of(cx).tint != tint {
            qubit_ui::set_tint(cx, tint);
        }
        if std::env::var_os("QUBIT_MODE").is_some() {
            return;
        }
        let mode = match self.settings.prefs.theme {
            ThemePref::System => Mode::from_appearance(window.appearance()),
            ThemePref::Light => Mode::Light,
            ThemePref::Dark => Mode::Dark,
        };
        if QubitTheme::of(cx).mode != mode {
            qubit_ui::set_mode(cx, mode);
        }
    }

    /// The light/dark toggle (topbar, ⇧⌘L): picks that theme for good.
    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let next = QubitTheme::of(cx).mode.toggled();
        qubit_ui::set_mode(cx, next);
        self.settings_set(cx, |p| p.theme = if next == Mode::Dark { ThemePref::Dark } else { ThemePref::Light });
    }

    pub(crate) fn remember_zoom(&mut self, cx: &mut Context<Self>) {
        let z = self.zoom;
        if (self.settings.prefs.zoom - z).abs() > 1e-3 {
            self.settings_set(cx, |p| p.zoom = z);
        }
    }

    /// Turn Kubernetes-only on or off (Settings ▸ General). A deployment that forces it (the
    /// web host's `--kube-only`, `QUBIT_KUBE_ONLY=1`, `?kube-only=1`) can't be turned off here.
    pub(crate) fn set_kube_only(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.kube_only_forced && !on {
            self.kube_only_toast(cx);
            return;
        }
        if self.settings.prefs.kube_only != on {
            self.settings_set(cx, |p| p.kube_only = on);
        }
        self.kube_only = self.kube_only_forced || on;
        if self.kube_only {
            if self.ssh_mode {
                self.set_ssh_mode(false, window, cx);
            }
            if matches!(self.settings.page, Page::Ssh | Page::Account) {
                self.settings.page = Page::General;
            }
        }
        cx.notify();
    }

    pub(crate) fn remember_mode(&mut self, cx: &mut Context<Self>) {
        let ssh = self.ssh_mode;
        if self.settings.prefs.last_ssh != ssh {
            self.settings_set(cx, |p| p.last_ssh = ssh);
        }
    }

    /// The mode to open in: QUBIT_* snapshot variables first, then the setting. Kubernetes-only
    /// wins over every launch choice.
    pub fn launch_in_ssh(prefs: &AppSettings) -> bool {
        if prefs.kube_only {
            return false;
        }
        match prefs.launch_mode {
            LaunchMode::Last => prefs.last_ssh,
            LaunchMode::Kubernetes => false,
            LaunchMode::Ssh => true,
        }
    }

    /// Terminal font size, everywhere: SSH tabs (and its prefs, the one place it's kept), the
    /// dock's tabs and the pod shell.
    pub(crate) fn set_terminal_font(&mut self, size: f32, cx: &mut Context<Self>) {
        self.settings.dropdown = None;
        self.ssh.update(cx, |s, cx| s.set_font_px(size, cx));
        self.exec_terminal.update(cx, |t, cx| t.set_font_size(size, cx));
        for run in &self.kc.dock.runs {
            if let crate::kc::plugins::RunBody::Terminal { term, .. } = &run.body {
                term.update(cx, |t, cx| t.set_font_size(size, cx));
            }
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ keybindings

    pub(crate) fn settings_start_recording(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.settings.dropdown = None;
        self.settings.recording = Some(id);
        let this = cx.entity().downgrade();
        // Interceptors run before the keymap, so the shortcut being replaced doesn't fire.
        self.settings._intercept = Some(cx.intercept_keystrokes(move |ev, _window, cx| {
            let ks = ev.keystroke.clone();
            let Some(this) = this.upgrade() else { return };
            let Some(recorded) = keymap::record(&ks) else { return };
            cx.stop_propagation();
            this.update(cx, |ws, cx| ws.settings_recorded(recorded, cx));
        }));
        cx.notify();
    }

    pub(crate) fn settings_stop_recording(&mut self, cx: &mut Context<Self>) {
        if self.settings.recording.take().is_some() {
            self.settings._intercept = None;
            cx.notify();
        }
    }

    /// A key while recording: Escape cancels, Delete clears the shortcut, anything else is it.
    fn settings_recorded(&mut self, ks: String, cx: &mut Context<Self>) {
        let Some(id) = self.settings.recording else { return };
        match ks.as_str() {
            "escape" => {}
            "backspace" | "delete" => self.settings_set_key(id, Some(String::new()), cx),
            _ => self.settings_set_key(id, Some(ks), cx),
        }
        self.settings_stop_recording(cx);
    }

    /// Set (Some) or reset to default (None) one command's shortcut, and rebind.
    pub(crate) fn settings_set_key(&mut self, id: &'static str, key: Option<String>, cx: &mut Context<Self>) {
        let default: Vec<String> = keymap::commands()
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.defaults.iter().map(|s| s.to_string()).collect())
            .unwrap_or_default();
        self.settings_set(cx, |p| match key {
            Some(k) if default.len() == 1 && default[0] == k => {
                p.keybindings.remove(id);
            }
            Some(k) => {
                p.keybindings.insert(id.to_string(), k);
            }
            None => {
                p.keybindings.remove(id);
            }
        });
        keymap::rebind(cx, &self.settings.prefs.keybindings);
    }

    /// Restore defaults for the page in view.
    pub(crate) fn settings_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = AppSettings::default();
        match self.settings.page {
            Page::General => {
                self.settings_set(cx, |p| {
                    p.launch_mode = d.launch_mode;
                    p.auto_update = d.auto_update;
                    p.kube_only = d.kube_only;
                });
                self.kube_only = self.kube_only_forced || self.settings.prefs.kube_only;
                if self.kube_only && self.ssh_mode {
                    self.set_ssh_mode(false, window, cx);
                }
            }
            Page::Appearance => {
                self.settings_set(cx, |p| {
                    p.theme = d.theme;
                    p.tint = d.tint.clone();
                    p.zoom = d.zoom;
                    p.reduce_motion = d.reduce_motion;
                    p.sidebar_at_launch = d.sidebar_at_launch;
                });
                qubit_ui::set_reduce_motion(false);
                self.zoom = 1.0;
                self.apply_theme(window, cx);
            }
            Page::Keybindings => {
                self.settings_set(cx, |p| p.keybindings.clear());
                keymap::rebind(cx, &self.settings.prefs.keybindings);
            }
            Page::Clusters => {
                self.settings_set(cx, |p| {
                    p.start_view = d.start_view;
                    p.refresh_secs = d.refresh_secs;
                    p.page_size = d.page_size;
                    p.hide_managed_fields = d.hide_managed_fields;
                });
                self.table_page_size = d.page_size;
                self.table_page = 0;
                self.strip_managed_fields = d.hide_managed_fields;
                self.set_read_only_default(false, cx);
            }
            Page::Logs => {
                self.settings_set(cx, |p| {
                    p.log_tail = d.log_tail;
                    p.log_timestamps = d.log_timestamps;
                    p.log_wrap = d.log_wrap;
                });
                self.log_timestamps = d.log_timestamps;
                self.kc.logs.wrap = d.log_wrap;
                self.kc.logs.tail = tail_of(d.log_tail);
            }
            Page::Terminal => {
                self.settings_set(cx, |p| p.shell = None);
                self.set_terminal_font(crate::ssh::prefs::SshPrefs::default().terminal_font_px, cx);
            }
            Page::Ssh => {
                let def = crate::ssh::prefs::SshPrefs::default();
                self.ssh.update(cx, |s, cx| {
                    s.prefs.default_keepalive_secs = def.default_keepalive_secs;
                    s.prefs.grid_layout = def.grid_layout;
                    s.save_prefs(cx);
                });
            }
            Page::Account => {
                let def = crate::ssh::prefs::SshPrefs::default();
                self.ssh.update(cx, |s, cx| {
                    s.prefs.auto_lock_mins = def.auto_lock_mins;
                    s.save_prefs(cx);
                });
            }
            Page::About => {}
        }
        self.show_toast(format!("{} restored to defaults", self.settings.page.title()), cx);
    }
}

pub fn tail_of(lines: u32) -> crate::kc::logs::Tail {
    use crate::kc::logs::Tail;
    match lines {
        100 => Tail::L100,
        1000 => Tail::L1k,
        5000 => Tail::L5k,
        0 => Tail::All,
        _ => Tail::L500,
    }
}

pub fn tail_label(lines: u32) -> String {
    match lines {
        0 => "All".into(),
        n if n >= 1000 => format!("{}k lines", n / 1000),
        n => format!("{n} lines"),
    }
}

pub fn refresh_label(secs: u32) -> String {
    match secs {
        0 => "Off".into(),
        60 => "1 min".into(),
        s => format!("{s} s"),
    }
}

pub fn shell_label(s: &Option<String>) -> String {
    match s {
        None if cfg!(windows) => "Default".into(),
        None => "Login shell".into(),
        Some(p) => match std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).as_deref() {
            Some("pwsh") => "PowerShell 7".into(),
            Some("powershell") => "Windows PowerShell".into(),
            Some("cmd") => "Command Prompt".into(),
            Some("bash") if cfg!(windows) => "Git Bash".into(),
            Some("wsl") => "WSL".into(),
            _ => p.rsplit(['/', '\\']).next().unwrap_or(p).to_string(),
        },
    }
}
