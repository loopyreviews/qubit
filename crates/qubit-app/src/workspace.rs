//! Root Qubit Kubernetes IDE Workspace entity: manages async Kubernetes snapshots, live watch
//! refresh loop, pod log streaming, pod exec shell, CRD dynamic browsing, filtering, sorting,
//! keyboard shortcuts, and automated window snapshots for test runs.

use crate::snapshot;
use gpui::{
    App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight,
    MouseButton, MouseDownEvent, MouseMoveEvent, Render, ScrollStrategy,
    Subscription, Task, UniformListScrollHandle, Window, actions, div, prelude::*,
};
use qubit_kube::{
    ClusterSnapshot, ExecSessionEvent, ExecSessionHandle, KubeContextInfo, ResourceGroup,
    ResourceKind, ResourceRow, demo_snapshot, list_contexts,
};
use qubit_ui::{
    FONT_SANS, GhosttyTerminal, InputChanged, InputEscaped, InputSubmitted, QubitInput,
    QubitTheme, TerminalEvent, Transition, active_selected_text, alpha, clear_active_selection,
    qubit_icon, qubit_root, select_all_active_text, spx as px, tween, tween_from,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use crate::ssh::palette::SshPaletteItem;
use crate::ssh::{SshToast, SshWorkspace};

actions!(
    qubit_workspace,
    [
        Quit,
        OpenSettings,
        OpenPalette,
        ToggleSidebar,
        RefreshCluster,
        ToggleTheme,
        FocusFilter,
        EscapeAll,
        NavUp,
        NavDown,
        NavConfirm,
        JumpOverview,
        JumpPods,
        JumpDeployments,
        JumpNodes,
        JumpServices,
        JumpEvents,
        CopySelection,
        SelectAllText,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ToggleMode,
        ToggleDock,
        DockNewTab,
        DockCloseTab,
        DockNextTab,
        DockPrevTab,
        DockTab1,
        DockTab2,
        DockTab3,
        DockTab4,
        DockTab5,
        DockTab6,
        DockTab7,
        DockTab8,
        DockTab9,
        SshNewConnection,
        SshCloseTab,
        SshNextTab,
        SshPrevTab,
        SshNewHost,
        SshLock,
        SshTab1,
        SshTab2,
        SshTab3,
        SshTab4,
        SshTab5,
        SshTab6,
        SshTab7,
        SshTab8,
        SshTab9,
    ]
);

/// Every shortcut, from the keymap table (with this Mac's changes): see `crate::settings::keymap`.
pub fn bind_keys(cx: &mut App) {
    crate::settings::keymap::bind_all(cx, &crate::settings::AppSettings::load().keybindings);
}

/// Shared multi-threaded Tokio runtime for all Kubernetes HTTP/2, log stream, and exec tasks.
#[cfg(not(target_family = "wasm"))]
pub fn tokio_rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// `Send` on the desktop, where async work runs on Tokio's threads; nothing in the browser, where
/// it all runs on the page's one thread (and fetch's futures aren't `Send`).
#[cfg(not(target_family = "wasm"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_family = "wasm"))]
impl<T: Send> MaybeSend for T {}
#[cfg(target_family = "wasm")]
pub trait MaybeSend {}
#[cfg(target_family = "wasm")]
impl<T> MaybeSend for T {}

/// A task spawned on `tokio_rt()`.
#[cfg(not(target_family = "wasm"))]
pub type TaskHandle<T> = tokio::task::JoinHandle<T>;
#[cfg(target_family = "wasm")]
pub type TaskHandle<T> = crate::web::JoinHandle<T>;

/// In the browser: the page's event loop.
#[cfg(target_family = "wasm")]
pub fn tokio_rt() -> &'static crate::web::Rt {
    &crate::web::RT
}

#[derive(Copy, Clone, Debug, Default)]
pub struct TelemetrySample {
    pub cpu_pct: f32,
    pub disk_pct: f32,
    pub mem_pct: f32,
    pub pods_running: f32,
    pub pods_total: f32,
    pub warnings: f32,
    pub latency_ms: f32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PaneDivider {
    Sidebar,
    Inspector,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecStatus {
    Idle,
    Connecting,
    Connected,
    Disconnected(Option<String>),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ActivePopover {
    None,
    ContextPicker,
    NamespacePicker,
    GroupByPicker,
    InspectorActions,
    RowContextMenu,
    ProfileMenu,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InspectorTab {
    Overview,
    Yaml,
    Logs,
    Exec,
    CrdInstances,
    Events,
    Release,
    Describe,
}

/// A detached inspector panel: one resource in its own window — a native window on the desktop,
/// a browser window in the web build, reached through `?popout=` (see `crate::web`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopoutSpec {
    pub kind: ResourceKind,
    pub tab: InspectorTab,
    pub context: String,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: String,
}

impl PopoutSpec {
    pub fn from_row(row: &ResourceRow, tab: InspectorTab, context: String) -> Self {
        Self {
            kind: row.kind,
            tab,
            context,
            namespace: row.namespace.clone(),
            name: row.name.clone(),
            uid: row.uid.clone(),
        }
    }

    /// The window's title: the resource, then its kind.
    pub fn title(&self) -> String {
        format!("{} · {}", self.name, self.kind.label())
    }

    /// Names the panel for dedupe (context, kind, namespace/name): opening it again focuses the
    /// window that's open instead of stacking copies.
    pub fn key(&self) -> String {
        format!(
            "{}|{:?}|{}|{}",
            self.context,
            self.kind,
            self.namespace.as_deref().unwrap_or(""),
            self.name
        )
    }

    fn kind_slug(kind: ResourceKind) -> String {
        format!("{kind:?}").to_ascii_lowercase()
    }

    fn kind_from_slug(slug: &str) -> Option<ResourceKind> {
        Some(match slug {
            "overview" => ResourceKind::Overview,
            "nodes" => ResourceKind::Nodes,
            "namespaces" => ResourceKind::Namespaces,
            "events" => ResourceKind::Events,
            "pods" => ResourceKind::Pods,
            "deployments" => ResourceKind::Deployments,
            "daemonsets" => ResourceKind::DaemonSets,
            "statefulsets" => ResourceKind::StatefulSets,
            "replicasets" => ResourceKind::ReplicaSets,
            "jobs" => ResourceKind::Jobs,
            "cronjobs" => ResourceKind::CronJobs,
            "services" => ResourceKind::Services,
            "ingresses" => ResourceKind::Ingresses,
            "endpoints" => ResourceKind::Endpoints,
            "networkpolicies" => ResourceKind::NetworkPolicies,
            "configmaps" => ResourceKind::ConfigMaps,
            "secrets" => ResourceKind::Secrets,
            "hpas" => ResourceKind::Hpas,
            "pvcs" => ResourceKind::Pvcs,
            "pvs" => ResourceKind::Pvs,
            "storageclasses" => ResourceKind::StorageClasses,
            "serviceaccounts" => ResourceKind::ServiceAccounts,
            "roles" => ResourceKind::Roles,
            "clusterroles" => ResourceKind::ClusterRoles,
            "rolebindings" => ResourceKind::RoleBindings,
            "clusterrolebindings" => ResourceKind::ClusterRoleBindings,
            "helmreleases" => ResourceKind::HelmReleases,
            "crds" => ResourceKind::Crds,
            "argoapps" => ResourceKind::ArgoApps,
            "portforwards" => ResourceKind::PortForwards,
            "apiresources" => ResourceKind::ApiResources,
            "dynamic" => ResourceKind::Dynamic,
            "xray" => ResourceKind::Xray,
            "checks" => ResourceKind::Checks,
            "permissions" => ResourceKind::Permissions,
            "forwards" => ResourceKind::Forwards,
            _ => return None,
        })
    }

    fn tab_slug(tab: InspectorTab) -> &'static str {
        match tab {
            InspectorTab::Overview => "overview",
            InspectorTab::Yaml => "yaml",
            InspectorTab::Logs => "logs",
            InspectorTab::Exec => "exec",
            InspectorTab::CrdInstances => "instances",
            InspectorTab::Events => "events",
            InspectorTab::Release => "release",
            InspectorTab::Describe => "describe",
        }
    }

    fn tab_from_slug(slug: &str) -> InspectorTab {
        match slug {
            "yaml" => InspectorTab::Yaml,
            "logs" => InspectorTab::Logs,
            "exec" => InspectorTab::Exec,
            "instances" => InspectorTab::CrdInstances,
            "events" => InspectorTab::Events,
            "release" => InspectorTab::Release,
            "describe" => InspectorTab::Describe,
            _ => InspectorTab::Overview,
        }
    }

    /// `v1|kind|tab|context|namespace|name|uid`, `-` for no namespace. The fields are DNS names,
    /// context names and uids — none can contain `|`. (Browser popouts; unused natively.)
    #[allow(dead_code)]
    pub fn encode(&self) -> String {
        format!(
            "v1|{}|{}|{}|{}|{}|{}",
            Self::kind_slug(self.kind),
            Self::tab_slug(self.tab),
            self.context,
            self.namespace.as_deref().unwrap_or("-"),
            self.name,
            self.uid,
        )
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.trim().split('|');
        if parts.next()? != "v1" {
            return None;
        }
        let kind = Self::kind_from_slug(parts.next()?)?;
        let tab = Self::tab_from_slug(parts.next()?);
        let context = parts.next()?.to_string();
        let ns = parts.next()?;
        let namespace = if ns.is_empty() || ns == "-" { None } else { Some(ns.to_string()) };
        let name = parts.next()?.to_string();
        let uid = parts.next().unwrap_or("").to_string();
        if name.is_empty() || context.is_empty() {
            return None;
        }
        Some(Self { kind, tab, context, namespace, name, uid })
    }
}

/// Popout windows that are open, by `PopoutSpec::key` (pruned as windows close; see `main`).
pub struct PopoutWindows(pub HashMap<String, gpui::AnyWindowHandle>);

impl gpui::Global for PopoutWindows {}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Status,
    Age,
    Cell(usize, &'static str),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GroupBy {
    None,
    Deployment,
    Namespace,
    Status,
    /// A mesh's member (see `crate::mesh`).
    Cluster,
    Cell(usize, &'static str),
}

impl GroupBy {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Deployment => "Deployment",
            Self::Namespace => "Namespace",
            Self::Status => "Status",
            Self::Cluster => "Cluster",
            Self::Cell(_, label) => label,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::None => "layers",
            Self::Deployment => "box-multiple",
            Self::Namespace => "folder",
            Self::Status => "circle-dot",
            Self::Cluster => "cube",
            Self::Cell(_, "Node") => "server",
            Self::Cell(_, "Type") => "circle-dot",
            Self::Cell(_, _) => "layers",
        }
    }

    pub fn available_for(kind: ResourceKind) -> Vec<Self> {
        let mut opts = vec![Self::None];
        if matches!(
            kind,
            ResourceKind::Pods | ResourceKind::ReplicaSets | ResourceKind::Jobs
        ) {
            opts.push(Self::Deployment);
        }
        if kind.is_namespaced() {
            opts.push(Self::Namespace);
        }
        let mut added_status = false;
        for (ci, (col_name, _)) in kind.columns().iter().enumerate() {
            match *col_name {
                "Usage" | "Age" | "Updated" => continue,
                "Status" => {
                    if !added_status {
                        opts.push(Self::Status);
                        added_status = true;
                    }
                }
                other => opts.push(Self::Cell(ci, other)),
            }
        }
        opts
    }
}

#[derive(Clone, Debug)]
pub enum TableEntry {
    GroupHeader {
        key: String,
        subtitle: Option<&'static str>,
        count: usize,
        collapsed: bool,
    },
    Row {
        row: ResourceRow,
        flat_ix: usize,
        grouped: bool,
        is_last_in_group: bool,
        group_key: Option<String>,
        pos_in_group: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TableCacheKey {
    snapshot_gen: u64,
    kind: ResourceKind,
    namespace: Option<String>,
    filter_query: String,
    sort_col: SortColumn,
    sort_asc: bool,
    group_by: GroupBy,
    collapsed_gen: u64,
}

#[derive(Clone, Debug)]
enum CachedTableEntry {
    GroupHeader {
        key: String,
        subtitle: Option<&'static str>,
        count: usize,
        collapsed: bool,
    },
    Row {
        row_idx: usize,
        flat_ix: usize,
        grouped: bool,
        is_last_in_group: bool,
        group_key: Option<String>,
        pos_in_group: usize,
    },
}

/// Zero-clone cached view of the active table: filters & sorts indices once per state change
/// and materializes only the current page (e.g. 100 rows) as an `Arc<Vec<TableEntry>>`.
#[derive(Default)]
pub struct TableViewCache {
    key: Option<TableCacheKey>,
    entries_gen: u64,
    page_key: Option<(u64, usize, usize)>,
    pub filtered_count: usize,
    pub filtered_indices: Vec<usize>,
    entries: Vec<CachedTableEntry>,
    pub visible_row_indices: Vec<usize>,
    pub page_entries: Arc<Vec<TableEntry>>,
    pub total_entries: usize,
    pub total_pages: usize,
    pub current_page: usize,
    pub page_row_start: usize,
    pub page_row_end: usize,
}

pub const DEFAULT_TABLE_PAGE_SIZE: usize = 100;
pub const TABLE_PAGE_SIZES: [usize; 3] = [100, 250, 500];

/// Format integers with thousands commas (e.g. `13412` -> `"13,412"`).
pub fn format_count(n: usize) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Extract clean workload group key & kind subtitle from a resource's owner reference.
pub fn deployment_group_for(row: &ResourceRow) -> (String, Option<&'static str>) {
    let Some(raw) = row.owner.as_deref() else {
        return ("Standalone".into(), None);
    };
    let (owner_kind, owner_name) = match raw.split_once('/') {
        Some((k, n)) if !n.is_empty() => (k, n),
        _ => return (raw.to_string(), None),
    };
    match owner_kind {
        "ReplicaSet" => {
            if let Some((prefix, hash)) = owner_name.rsplit_once('-') {
                let is_pod_template_hash = (5..=12).contains(&hash.len())
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                    && hash.bytes().any(|b| b.is_ascii_digit());
                if is_pod_template_hash && !prefix.is_empty() {
                    return (prefix.to_string(), Some("Deployment"));
                }
            }
            (owner_name.to_string(), Some("ReplicaSet"))
        }
        "Deployment" => (owner_name.to_string(), Some("Deployment")),
        "StatefulSet" => (owner_name.to_string(), Some("StatefulSet")),
        "DaemonSet" => (owner_name.to_string(), Some("DaemonSet")),
        "Job" => (owner_name.to_string(), Some("Job")),
        "CronJob" => (owner_name.to_string(), Some("CronJob")),
        "Node" => (owner_name.to_string(), Some("Static Pod")),
        _ => (owner_name.to_string(), None),
    }
}

pub fn group_key_for(row: &ResourceRow, group_by: GroupBy) -> (String, Option<&'static str>) {
    match group_by {
        GroupBy::None | GroupBy::Cluster => (String::new(), None),
        GroupBy::Deployment => deployment_group_for(row),
        GroupBy::Namespace => (
            row.namespace
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Cluster".into()),
            None,
        ),
        GroupBy::Status => (
            if row.status.is_empty() {
                "Unknown".into()
            } else {
                row.status.clone()
            },
            None,
        ),
        GroupBy::Cell(ci, col_name) => {
            let raw = row.cells.get(ci).map(|s| s.as_str()).unwrap_or("").trim();
            let cleaned = if col_name == "Status" {
                raw.split_once(" | ").map(|(s, _)| s).unwrap_or(raw)
            } else {
                raw
            };
            let key = if cleaned.is_empty() || cleaned == "—" {
                "Unassigned".to_string()
            } else {
                cleaned.to_string()
            };
            (key, None)
        }
    }
}

#[derive(Clone, Debug)]
pub enum PaletteItem {
    SwitchContext(usize, String, String),
    SelectNamespace(Option<String>),
    OpenKind(ResourceKind),
    OpenResource(ResourceKind, String, String, Option<String>),
    PopoutResource(ResourceKind, String, String, Option<String>),
    ToggleTheme,
    RefreshCluster,
    ToggleSidebar,
    ToggleLiveWatch,
    SwitchMode(bool),
    CheckForUpdates,
    ShowTour,
    OpenSettings,
    OpenAgents,
    OpenTerminal,
    Ssh(SshPaletteItem),
    Kb(crate::views::kb::KbPaletteItem),
}

pub struct Workspace {
    pub focus_handle: FocusHandle,
    pub contexts: Vec<KubeContextInfo>,
    pub active_context_idx: usize,
    /// Several contexts shown as one (see `crate::mesh`).
    pub mesh: crate::mesh::MeshState,
    pub snapshot: ClusterSnapshot,
    pub telemetry_history: VecDeque<TelemetrySample>,
    pub loading: bool,
    /// A fetch is still streaming stages in; live watch waits for it rather than starting another.
    pub fetching: bool,
    pub error: Option<String>,
    /// Toasts stacked in the bottom-right corner, oldest first.
    toasts: Vec<Toast>,
    /// The pointer is on the toast stack: it fans out and holds still.
    pub(crate) toasts_hover: bool,
    pub live_watch: bool,

    // Navigation & Filtering
    pub sidebar_open: bool,
    /// The window is phone-narrow: the sidebar and the inspector slide over the content
    /// instead of sitting beside it, and picking a view closes the sidebar.
    pub narrow: bool,
    pub sidebar_width: f32,
    pub inspector_width: f32,
    pub dragging_divider: Option<PaneDivider>,
    pub drag_start_x: f32,
    pub drag_start_width: f32,
    pub zoom: f32,
    pub collapsed_groups: HashSet<ResourceGroup>,
    pub active_kind: ResourceKind,
    pub selected_namespace: Option<String>,
    pub filter_query: String,
    pub filter_input: Entity<QubitInput>,
    pub sort_col: SortColumn,
    pub sort_asc: bool,
    pub group_by: GroupBy,
    pub prev_group_by_label: &'static str,
    pub group_by_change_gen: usize,
    pub table_reorg_gen: usize,
    pub last_expanded_group: Option<(String, u64)>,
    pub collapsed_table_groups: HashSet<String>,
    pub collapsed_groups_gen: u64,
    pub table_page: usize,
    pub table_page_size: usize,
    pub snapshot_gen: u64,
    pub table_cache: TableViewCache,
    pub table_scroll: UniformListScrollHandle,
    pub selected_uids: HashSet<String>,
    pub selection_anchor: Option<usize>,
    pub row_drag_active: bool,
    pub row_drag_moved: bool,
    pub row_drag_anchor: Option<usize>,
    pub context_menu_pos: Option<(f32, f32)>,
    pub context_menu_uid: Option<String>,
    pub forwards: crate::views::forwards::ForwardState,
    pub usage: crate::views::usage::UsageState,
    pub hidden_columns: HashMap<ResourceKind, HashSet<&'static str>>,

    // Inspector State
    pub selected_uid: Option<String>,
    pub last_inspected_row: Option<ResourceRow>,
    /// Whole rows for ones that arrived slim (the browser build; see `qubit_kube::slim`), by
    /// `ResourceRow::version_key`, and the keys being fetched.
    pub full_rows: HashMap<String, ResourceRow>,
    pub full_rows_pending: HashSet<String>,
    /// Background refreshes since the last one that fetched every kind (the browser build).
    pub light_refreshes: u32,
    pub inspector_tab: InspectorTab,
    /// A popout panel: this window is a detached inspector for one resource (see `PopoutSpec`).
    pub popout: Option<PopoutSpec>,
    /// The row the panel was opened from, shown until this window's own snapshot resolves it.
    popout_seed: Option<ResourceRow>,
    /// The popout's target was looked up in a loaded snapshot (found, or gone for good).
    popout_resolved: bool,
    pub strip_managed_fields: bool,
    pub reveal_secrets: bool,
    pub active_container: Option<String>,

    // Streaming Pod Logs
    pub log_streaming: bool,
    pub log_timestamps: bool,
    pub log_previous: bool,
    pub log_search_open: bool,
    pub log_filter_query: String,
    pub log_filter_input: Entity<QubitInput>,
    pub(crate) log_task: Option<Task<()>>,

    // Persistent Interactive Pod Exec (Ghostty VT)
    pub exec_terminal: Entity<GhosttyTerminal>,
    pub exec_status: ExecStatus,
    pub(crate) exec_session: Option<ExecSessionHandle>,
    pub(crate) exec_task: Option<Task<()>>,
    pub(crate) exec_session_gen: u64,

    // Dynamic CRD Instances
    pub crd_instances: Vec<(String, Option<String>, String, serde_json::Value)>,
    pub crd_loading: bool,

    // Overlays
    pub popover: ActivePopover,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_query_gen: usize,
    pub palette_input: Entity<QubitInput>,
    pub palette_idx: usize,

    // SSH mode
    pub ssh: Entity<SshWorkspace>,
    pub ssh_mode: bool,
    /// Kubernetes-only: no SSH mode at all (no switch, no SSH palette items, `set_ssh_mode(true)`
    /// refused). Forced by the web host / env, or the `kube_only` setting.
    pub kube_only: bool,
    /// Kubernetes-only forced by this deployment (host or env), so Settings can't turn it off.
    pub kube_only_forced: bool,
    pub mode_gen: usize,
    toast_seq: u64,

    /// Acting on resources: port forwards, edit, drain, read-only mode… (views/ka).
    pub ka: crate::views::ka::KaState,

    // Background Tasks & Subscriptions
    pub(crate) fetch_gen: u64,
    pub(crate) fetch_task: Option<Task<()>>,
    _watch_task: Option<Task<()>>,
    /// The welcome tour, while it is open.
    pub tour: Option<crate::onboarding::Tour>,
    /// Keys go to the tour while it's open, over the app.
    pub tour_focus: FocusHandle,
    /// Coding agents: the `qubit` command's socket, its policy, approvals and the Agents page.
    pub agents: crate::agents::AgentsUi,
    pub updater: crate::updater::Updater,
    pub(crate) _update_loop: Option<Task<()>>,
    pub(crate) _update_on_quit: Option<Subscription>,
    /// API discovery, generic tables, Xray, Checks and Permissions (views/kb.rs).
    pub kb: crate::views::kb::KbState,
    _snapshot_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
    /// Logs, Helm, plugins and hotkeys (see `crate::kc`).
    pub kc: crate::kc::KcState,
    /// The settings modal and this Mac's settings.
    pub settings: crate::settings::SettingsUi,
}

impl Workspace {
    /// Kubernetes-only forced by this process: `QUBIT_KUBE_ONLY=1` or `QUBIT_APP_MODE=kube` on
    /// the desktop; `?kube-only=1` in the browser (a page can only lock itself further, never
    /// unlock a host that set `--kube-only`).
    fn env_kube_only() -> bool {
        #[cfg(target_family = "wasm")]
        {
            crate::web::kube_only_from_url()
        }
        #[cfg(not(target_family = "wasm"))]
        {
            matches!(
                std::env::var("QUBIT_KUBE_ONLY").ok().as_deref(),
                Some("1" | "true" | "yes")
            ) || std::env::var("QUBIT_APP_MODE").ok().as_deref() == Some("kube")
        }
    }

    /// The one toast for every refused trip into SSH mode.
    pub(crate) fn kube_only_toast(&mut self, cx: &mut Context<Self>) {
        self.show_toast_keyed(
            "kube-only",
            if self.kube_only_forced {
                "SSH is off: this Qubit is Kubernetes-only".into()
            } else {
                "SSH is off: Kubernetes-only is on in Settings".into()
            },
            cx,
        );
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(window, cx, None, None, true)
    }

    /// A secondary popout panel window: a detached inspector for one resource.
    pub fn new_popout(
        window: &mut Window,
        cx: &mut Context<Self>,
        spec: PopoutSpec,
        seed: Option<ResourceRow>,
    ) -> Self {
        Self::build(window, cx, Some(spec), seed, false)
    }

    /// The primary window opened as a popout panel (a `?popout=` link in the browser, or
    /// `QUBIT_POPOUT` on the desktop).
    pub fn new_popout_primary(window: &mut Window, cx: &mut Context<Self>, spec: PopoutSpec) -> Self {
        Self::build(window, cx, Some(spec), None, true)
    }

    fn build(
        window: &mut Window,
        cx: &mut Context<Self>,
        popout: Option<PopoutSpec>,
        seed: Option<ResourceRow>,
        primary: bool,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        qubit_ui::register_selection_focus(focus_handle.clone(), cx);
        crate::clusters::load_added_kubeconfigs(&crate::settings::AppSettings::load());
        let contexts = list_contexts();

        // Allow `QUBIT_CONTEXT=demo` or a named kubeconfig context for automated test runs!
        let requested_ctx = std::env::var("QUBIT_CONTEXT").ok();
        let active_context_idx = match requested_ctx.as_deref() {
            Some("demo") => contexts
                .iter()
                .position(|c| c.is_demo)
                .unwrap_or(0),
            Some(name) => contexts
                .iter()
                .position(|c| c.name == name)
                .unwrap_or(0),
            None => contexts
                .iter()
                .position(|c| c.is_current)
                .unwrap_or(0),
        };

        let active_kind = match std::env::var("QUBIT_VIEW").ok().as_deref() {
            Some("pods") => ResourceKind::Pods,
            Some("deployments") => ResourceKind::Deployments,
            Some("nodes") => ResourceKind::Nodes,
            Some("services") => ResourceKind::Services,
            Some("events") => ResourceKind::Events,
            Some("helm") => ResourceKind::HelmReleases,
            Some("crds") => ResourceKind::Crds,
            Some("argo") => ResourceKind::ArgoApps,
            Some("forwards") => ResourceKind::Forwards,
            Some("secrets") => ResourceKind::Secrets,
            Some("portforwards") => ResourceKind::PortForwards,
            _ => ResourceKind::Overview,
        };

        let filter_input = cx.new(|cx| QubitInput::new("Filter resources…", window, cx).bare());
        let palette_input =
            cx.new(|cx| QubitInput::new("Type a cluster, view, pod, or command…", window, cx).bare());
        let log_filter_input =
            cx.new(|cx| QubitInput::new("Filter logs…", window, cx).bare().obsidian());
        let exec_terminal = cx.new(GhosttyTerminal::new);

        let mut subs = Vec::new();
        subs.push(cx.subscribe(&filter_input, |this, _, ev: &InputChanged, cx| {
            this.filter_query = ev.0.clone();
            cx.notify();
        }));
        subs.push(cx.subscribe(&filter_input, |this, _, _: &InputEscaped, cx| {
            this.filter_query.clear();
            this.filter_input.update(cx, |i, cx| i.clear(cx));
            cx.notify();
        }));
        subs.push(cx.subscribe(&log_filter_input, |this, _, ev: &InputChanged, cx| {
            this.log_filter_query = ev.0.clone();
            cx.notify();
        }));
        subs.push(cx.subscribe(&log_filter_input, |this, _, _: &InputEscaped, cx| {
            this.log_filter_query.clear();
            this.log_filter_input.update(cx, |i, cx| i.clear(cx));
            this.log_search_open = false;
            cx.notify();
        }));
        subs.push(cx.subscribe(&palette_input, |this, _, ev: &InputChanged, cx| {
            this.palette_query = ev.0.clone();
            this.palette_query_gen = this.palette_query_gen.wrapping_add(1);
            this.palette_idx = 0;
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&palette_input, window, |this, _, _: &InputSubmitted, window, cx| {
            let items = this.palette_matches(cx);
            if let Some(item) = items.get(this.palette_idx).cloned() {
                this.execute_palette_item(item, window, cx);
            }
        }));
        subs.push(cx.subscribe(&palette_input, |this, _, _: &InputEscaped, cx| {
            this.palette_open = false;
            cx.notify();
        }));
        subs.push(cx.on_app_quit(|ws, _| {
            // Stop the forwards, then take their 127.77.0.x addresses off lo0.
            ws.forwards.list.clear();
            qubit_kube::loopback::release_all(std::time::Duration::from_secs(2));
            async {}
        }));
        subs.push(cx.subscribe(&exec_terminal, |this, _, ev: &TerminalEvent, cx| {
            match ev {
                TerminalEvent::Input(bytes) => {
                    if let Some(ref handle) = this.exec_session {
                        handle.write(bytes.clone());
                    }
                }
                TerminalEvent::Resize { cols, rows } => {
                    if let Some(ref handle) = this.exec_session {
                        handle.resize(*cols, *rows);
                    }
                }
                TerminalEvent::Copied => {
                    this.show_toast("Copied selection".into(), cx);
                }
            }
        }));

        // SSH workspace: its own entity; toasts land in the shared toast.
        let ssh = cx.new(|cx| SshWorkspace::new(window, cx));
        subs.push(cx.subscribe(&ssh, |this, _, ev: &SshToast, cx| {
            this.show_toast(ev.0.clone(), cx);
        }));
        subs.push(cx.observe(&ssh, |_, _, cx| cx.notify()));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.ssh.update(cx, |s, cx| s.sync_now(false, cx));
            }
        }));
        let agents = crate::agents::AgentsUi::new(ssh.read(cx).vault.clone(), ssh.read(cx).demo, cx);
        let settings = crate::settings::SettingsUi::new(window, cx);
        // Kubernetes-only: the web host's flag, this process's env (or `?kube-only=1` in the
        // browser), or the setting. It beats every SSH launch hint below.
        let kube_only_forced = qubit_kube::remote::kube_only() || Self::env_kube_only();
        let kube_only = kube_only_forced || settings.prefs.kube_only;
        // A popout panel never enters SSH mode, so it doesn't start the vault either.
        if !kube_only && popout.is_none() {
            ssh.update(cx, |s, cx| s.start(window, cx));
        }
        let ssh_mode = !kube_only
            && (std::env::var("QUBIT_SSH_DEMO").ok().as_deref() == Some("1")
                || std::env::var("QUBIT_SSH_VIEW").is_ok()
                || std::env::var("QUBIT_APP_MODE").ok().as_deref() == Some("ssh")
                || (std::env::var_os("QUBIT_APP_MODE").is_none() && Self::launch_in_ssh(&settings.prefs)));
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.prefs.theme == crate::settings::ThemePref::System {
                this.apply_theme(window, cx);
            }
        }));

        // Start with demo data already populated if demo is chosen so first frame is instantaneous!
        let initial_demo = contexts
            .get(active_context_idx)
            .map(|c| c.is_demo)
            .unwrap_or(true);
        let snapshot = if initial_demo {
            demo_snapshot()
        } else {
            ClusterSnapshot::default()
        };

        let group_by = match std::env::var("QUBIT_GROUP_BY").ok().as_deref() {
            Some("deployment") => GroupBy::Deployment,
            Some("namespace") => GroupBy::Namespace,
            Some("status") => GroupBy::Status,
            Some(col) => GroupBy::available_for(active_kind)
                .into_iter()
                .find(|g| g.label().eq_ignore_ascii_case(col))
                .unwrap_or(GroupBy::None),
            None => GroupBy::None,
        };

        let ka = crate::views::ka::KaState::new(window, cx);
        let mut ws = Self {
            ka,
            focus_handle,
            contexts,
            active_context_idx,
            mesh: crate::mesh::MeshState::default(),
            snapshot,
            telemetry_history: VecDeque::with_capacity(48),
            loading: !initial_demo,
            fetching: false,
            error: None,
            toasts: Vec::new(),
            toasts_hover: false,
            live_watch: true,
            sidebar_open: true,
            narrow: false,
            sidebar_width: 236.0,
            inspector_width: 520.0,
            dragging_divider: None,
            drag_start_x: 0.0,
            drag_start_width: 0.0,
            zoom: 1.0,
            collapsed_groups: HashSet::new(),
            active_kind,
            selected_namespace: None,
            filter_query: String::new(),
            filter_input,
            sort_col: if active_kind == ResourceKind::Events {
                SortColumn::Age
            } else {
                SortColumn::Name
            },
            sort_asc: true,
            group_by,
            prev_group_by_label: group_by.label(),
            group_by_change_gen: 0,
            table_reorg_gen: 0,
            last_expanded_group: None,
            collapsed_table_groups: HashSet::new(),
            collapsed_groups_gen: 0,
            table_page: 0,
            table_page_size: DEFAULT_TABLE_PAGE_SIZE,
            snapshot_gen: 1,
            table_cache: TableViewCache::default(),
            table_scroll: UniformListScrollHandle::new(),
            selected_uids: HashSet::new(),
            selection_anchor: None,
            row_drag_active: false,
            row_drag_moved: false,
            row_drag_anchor: None,
            context_menu_pos: None,
            context_menu_uid: None,
            forwards: Default::default(),
            usage: Default::default(),
            hidden_columns: HashMap::new(),
            selected_uid: None,
            last_inspected_row: None,
            full_rows: HashMap::new(),
            full_rows_pending: HashSet::new(),
            light_refreshes: 0,
            inspector_tab: InspectorTab::Overview,
            popout: None,
            popout_seed: None,
            popout_resolved: false,
            strip_managed_fields: true,
            reveal_secrets: false,
            active_container: None,
            log_streaming: false,
            log_timestamps: true,
            log_previous: false,
            log_search_open: false,
            log_filter_query: String::new(),
            log_filter_input,
            log_task: None,
            exec_terminal,
            exec_status: ExecStatus::Idle,
            exec_session: None,
            exec_task: None,
            exec_session_gen: 0,
            crd_instances: Vec::new(),
            crd_loading: false,
            popover: ActivePopover::None,
            palette_open: false,
            palette_query: String::new(),
            palette_query_gen: 0,
            palette_input,
            palette_idx: 0,
            ssh,
            ssh_mode,
            kube_only,
            kube_only_forced,
            mode_gen: 0,
            toast_seq: 0,
            fetch_gen: 0,
            fetch_task: None,
            _watch_task: None,
            tour_focus: cx.focus_handle(),
            agents,
            // The tour walks through SSH sign-in, so Kubernetes-only skips it.
            tour: (!kube_only
                && crate::onboarding::should_show(std::env::var_os("QUBIT_SNAPSHOT").is_some()))
            .then(crate::onboarding::Tour::start),
            updater: crate::updater::Updater::new(std::env::var_os("QUBIT_SNAPSHOT").is_some()),
            _update_loop: None,
            _update_on_quit: None,
            kb: crate::views::kb::KbState::new(window, cx),
            _snapshot_task: None,
            _subs: subs,
            kc: crate::kc::KcState::new(),
            settings,
        };
        ws.apply_launch_settings(window, cx);
        ws.mesh_restore(requested_ctx.is_some());
        if let Some(spec) = popout.clone() {
            ws.apply_popout_spec(spec, seed);
        }

        if initial_demo {
            ws.record_telemetry_sample(true);
        }
        // A popout panel has no Agents page to serve; the main window owns the socket.
        if ws.popout.is_none() {
            ws.agents_start(window, cx);
        }

        // Apply optional scripted selection immediately when initial snapshot is ready
        if ws.popout.is_none() && let Ok(ix_str) = std::env::var("QUBIT_INSPECT") {
            if let Ok(ix) = ix_str.parse::<usize>() {
                let rows = ws.filtered_rows();
                if let Some(r) = rows.get(ix) {
                    let uid = r.uid.clone();
                    let tab = match std::env::var("QUBIT_TAB").ok().as_deref() {
                        Some("yaml") => InspectorTab::Yaml,
                        Some("logs") => InspectorTab::Logs,
                        Some("exec") => InspectorTab::Exec,
                        Some("events") => InspectorTab::Events,
                        Some("release") => InspectorTab::Release,
                        Some("describe") => InspectorTab::Describe,
                        _ => InspectorTab::Overview,
                    };
                    ws.select_resource_by_uid(&uid, window, cx);
                    ws.set_inspector_tab(tab, window, cx);
                }
            }
        }
        if std::env::var("QUBIT_PALETTE").ok().as_deref() == Some("1") {
            ws.palette_open = true;
        }
        ws.ka_start_script(window, cx);
        ws.kb_apply_env(cx);

        // Optional scripted snapshot mode for automated GUI test runs on SSH MacBook!
        // (Only the primary window shoots: a secondary popout must not capture and quit.)
        if primary && let Ok(path) = std::env::var("QUBIT_SNAPSHOT") {
            let inspect_row: Option<usize> =
                std::env::var("QUBIT_INSPECT").ok().and_then(|s| s.parse().ok());
            let inspect_tab = match std::env::var("QUBIT_TAB").ok().as_deref() {
                Some("yaml") => InspectorTab::Yaml,
                Some("logs") => InspectorTab::Logs,
                Some("exec") => InspectorTab::Exec,
                Some("events") => InspectorTab::Events,
                Some("release") => InspectorTab::Release,
                Some("describe") => InspectorTab::Describe,
                _ => InspectorTab::Overview,
            };
            let open_pal = std::env::var("QUBIT_PALETTE").ok().as_deref() == Some("1");
            // Capture loading states: shoot at the delay whether or not the data has arrived.
            let shoot_loading = std::env::var_os("QUBIT_SNAPSHOT_LOADING").is_some();
            let wait_ms: u64 = std::env::var("QUBIT_SNAPSHOT_DELAY_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1400);

            ws._snapshot_task = Some(cx.spawn_in(window, async move |this, cx| {
                // Wait until the cluster fetch settles and at least wait_ms has passed (cap: 9s or wait_ms)
                let started = web_time::Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let ready = this
                        .update(cx, |ws, cx| {
                            // Snapshots of the Forwards view need something in it.
                            if !ws.loading && ws.active_kind == ResourceKind::Forwards && ws.forwards.list.is_empty() {
                                let services: Vec<serde_json::Value> = ws
                                    .snapshot
                                    .rows(ResourceKind::Services)
                                    .iter()
                                    .take(4)
                                    .map(|r| r.raw_json.clone())
                                    .collect();
                                for s in &services {
                                    ws.forward_object(ResourceKind::Services, s, cx);
                                }
                            }
                            if ws.ssh_mode {
                                ws.ssh.read(cx).settled
                            } else {
                                !ws.loading
                            }
                        })
                        .unwrap_or(true);
                    let elapsed_ms = started.elapsed().as_millis() as u64;
                    if ((ready || shoot_loading) && elapsed_ms >= wait_ms) || elapsed_ms >= wait_ms.max(9_000) {
                        break;
                    }
                }
                let _ = this.update_in(cx, |ws, window, cx| {
                    if let Some(ix) = inspect_row {
                        let rows = ws.filtered_rows();
                        if let Some(r) = rows.get(ix) {
                            let uid = r.uid.clone();
                            if ws.selected_uid.as_deref() != Some(uid.as_str()) {
                                ws.select_resource_by_uid(&uid, window, cx);
                            }
                            if ws.inspector_tab != inspect_tab {
                                ws.set_inspector_tab(inspect_tab, window, cx);
                            }
                        }
                    }
                    if open_pal && !ws.palette_open {
                        ws.open_palette(window, cx);
                    }
                    ws.kc_apply_env(window, cx);
                    if let Ok(script) = std::env::var("QUBIT_EXEC_INPUT") {
                        if let Some(ref handle) = ws.exec_session {
                            handle.write(script.replace("\\n", "\r").into_bytes());
                        }
                    }
                    window.refresh();
                    cx.notify();
                });
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                let _ = this.update_in(cx, |_ws, window, cx| {
                    window.refresh();
                    cx.refresh_windows();
                });
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let _ = this.update_in(cx, |_ws, window, cx| {
                    match snapshot::capture_window(window, &PathBuf::from(&path)) {
                        Ok(()) => eprintln!("QUBIT_SNAPSHOT saved: {path}"),
                        Err(e) => eprintln!("QUBIT_SNAPSHOT error: {e:#}"),
                    }
                    cx.quit();
                });
            }));
        }

        ws
    }

    /// Start initial cluster load & background live watch after the entity is registered in GPUI.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.popout.is_none() {
            self.start_updater(cx);
        }
        self.kb_start(cx);
        if !self.view_is_demo() {
            self.refresh_cluster(cx);
        }
        // Every `refresh_secs` (a setting; 0 = off, checked again every few seconds).
        self._watch_task = Some(cx.spawn(async move |this, cx| loop {
            let secs = this.update(cx, |ws, _| ws.settings.prefs.refresh_secs).unwrap_or(8);
            cx.background_executor().timer(Duration::from_secs(if secs == 0 { 3 } else { secs as u64 })).await;
            let should_refresh = this
                .update(cx, |ws, _| {
                    secs > 0
                        && ws.settings.prefs.refresh_secs > 0
                        && ws.live_watch
                        && !ws.loading
                        && !ws.fetching
                        && !ws.view_is_demo()
                })
                .unwrap_or(false);
            if should_refresh {
                let _ = this.update(cx, |ws, cx| ws.refresh_cluster_with(true, cx));
            }
        }));
    }

    /// The context actions go to: in a mesh, the cluster of the row last acted on (see
    /// `mesh_target`), else the one context in view.
    pub fn active_context_name(&self) -> String {
        self.contexts
            .get(self.mesh_target())
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "no-context".into())
    }

    /// The context in view, or a mesh's first member: what cluster-wide pages (API discovery,
    /// Xray, Checks, Permissions) read.
    pub fn primary_context_name(&self) -> String {
        self.contexts
            .get(self.active_context_idx)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "no-context".into())
    }

    pub fn is_demo_active(&self) -> bool {
        self.contexts
            .get(self.mesh_target())
            .map(|c| c.is_demo)
            .unwrap_or(true)
    }

    pub fn select_kind(&mut self, kind: ResourceKind, cx: &mut Context<Self>) {
        if self.narrow {
            self.sidebar_open = false;
        }
        if self.active_kind != kind {
            self.active_kind = kind;
            self.selected_uid = None;
            self.selected_uids.clear();
            self.selection_anchor = None;
            self.row_drag_active = false;
            self.row_drag_moved = false;
            self.log_task = None;
            self.log_streaming = false;
            self.stop_exec_session();
            if kind == ResourceKind::Events {
                self.sort_col = SortColumn::Age;
                self.sort_asc = true;
            } else if matches!(self.sort_col, SortColumn::Cell(..))
                || self.sort_col == SortColumn::Age
            {
                self.sort_col = SortColumn::Name;
                self.sort_asc = true;
            }
            if !(GroupBy::available_for(kind).contains(&self.group_by)
                || self.group_by == GroupBy::Cluster && self.mesh.active())
            {
                self.group_by = GroupBy::None;
                self.prev_group_by_label = self.group_by.label();
            }
            self.last_expanded_group = None;
            self.collapsed_table_groups.clear();
            self.collapsed_groups_gen = self.collapsed_groups_gen.wrapping_add(1);
            self.table_page = 0;
            self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.popover = ActivePopover::None;
            self.kb_on_select(kind, cx);
            cx.notify();
        }
    }

    pub fn switch_context(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.contexts.len() {
            return;
        }
        let was_mesh = self.mesh.active();
        self.mesh.clear();
        if was_mesh {
            self.settings_set(cx, |p| p.mesh_contexts.clear());
            if self.group_by == GroupBy::Cluster {
                self.group_by = GroupBy::None;
                self.prev_group_by_label = self.group_by.label();
            }
        }
        self.active_context_idx = idx;
        self.selected_namespace = None;
        self.selected_uid = None;
        self.selected_uids.clear();
        self.selection_anchor = None;
        self.error = None;
        self.telemetry_history.clear();
        self.log_task = None;
        self.stop_exec_session();
        self.dismiss_toast_key(CLUSTER_ERROR_TOAST, cx);
        // The last cluster's rows would show under the new context's name until its first
        // listing lands; start empty so every view draws its skeleton instead.
        if self.contexts.get(idx).is_some_and(|c| c.name != self.snapshot.overview.context_name) {
            self.snapshot = ClusterSnapshot::default();
            self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
            self.forget_cluster_views();
        }
        self.refresh_cluster(cx);
    }

    /// Drop what the views kept from the last cluster beside the snapshot, so none of it shows
    /// under the new one: the generic table's last listing (which would otherwise be put back),
    /// API discovery, the inspector's last row, CRD instances, permission lookups, an open
    /// action sheet, and the logs and Helm panes.
    pub(crate) fn forget_cluster_views(&mut self) {
        self.last_inspected_row = None;
        self.crd_instances.clear();
        self.kb.forget_cluster();
        self.ka.modal = None;
        self.kc.logs.generation = self.kc.logs.generation.wrapping_add(1);
        self.kc.logs.uid = None;
        self.kc.logs.clear();
        self.kc.helm.uid = None;
        self.kc.helm.history.clear();
        self.kc.helm.generation = self.kc.helm.generation.wrapping_add(1);
    }

    /// Nothing from the current cluster has arrived yet and a load is under way.
    pub(crate) fn cluster_cold_loading(&self) -> bool {
        self.loading && self.snapshot.rows(ResourceKind::Nodes).is_empty() && self.snapshot.rows(ResourceKind::Pods).is_empty()
    }

    pub fn refresh_cluster(&mut self, cx: &mut Context<Self>) {
        self.refresh_cluster_with(false, cx);
    }

    /// A refresh; `background` for the timer's. In the browser build most background refreshes
    /// fetch only the first stage (nodes, pods, deployments, services, events): the second
    /// (every Secret, ReplicaSet, CRD…) is most of the bytes and changes slowly, so it comes on
    /// every `WEB_FULL_EVERY`th one, and on every refresh someone asked for.
    pub fn refresh_cluster_with(&mut self, background: bool, cx: &mut Context<Self>) {
        const WEB_FULL_EVERY: u32 = 4;
        if self.mesh.active() {
            self.kb_on_refresh(cx);
            self.refresh_mesh(cx);
            return;
        }
        let Some(ctx_info) = self.contexts.get(self.active_context_idx).cloned() else {
            return;
        };
        let have_all = self.snapshot.resources.contains_key(&ResourceKind::Crds)
            && self.snapshot.overview.context_name == ctx_info.name;
        let full = cfg!(not(target_arch = "wasm32"))
            || !background
            || !have_all
            || self.light_refreshes + 1 >= WEB_FULL_EVERY;
        self.light_refreshes = if full { 0 } else { self.light_refreshes + 1 };
        self.kb_on_refresh(cx);
        if ctx_info.is_demo {
            self.snapshot = demo_snapshot();
            self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
            self.loading = false;
            self.error = None;
            self.record_telemetry_sample(true);
            cx.notify();
            return;
        }
        self.fetch_gen = self.fetch_gen.wrapping_add(1);
        let generation = self.fetch_gen;
        self.loading = true;
        self.fetching = true;
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio_rt().spawn(async move {
            qubit_kube::fetch_cluster_refresh(&ctx_info.name, ctx_info.is_demo, full, tx).await;
        });

        let mut pushed_this_fetch = false;
        self.fetch_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let mut latest = None;
                let mut closed = false;
                loop {
                    match rx.try_recv() {
                        Ok(item) => latest = Some(item),
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                            closed = true;
                            break;
                        }
                    }
                }
                if let Some(res) = latest {
                    let replace_last = pushed_this_fetch;
                    pushed_this_fetch = true;
                    let ok = this.update(cx, |ws, cx| {
                        if ws.fetch_gen != generation {
                            return;
                        }
                        ws.loading = false;
                        match res {
                            Ok(mut snap) => {
                                // An early stage carries only the core kinds. On a refresh of the
                                // same cluster, keep the last full rows for the rest until the
                                // later stage replaces them, instead of blanking those views.
                                let same_cluster = snap.overview.context_name
                                    == ws.snapshot.overview.context_name;
                                if same_cluster {
                                    let partial = !snap.resources.contains_key(&ResourceKind::Crds);
                                    for (kind, rows) in &ws.snapshot.resources {
                                        if !snap.resources.contains_key(kind) {
                                            snap.resources.insert(*kind, rows.clone());
                                        }
                                    }
                                    if partial {
                                        let (old, ov) = (&ws.snapshot.overview, &mut snap.overview);
                                        ov.daemonsets_ready = old.daemonsets_ready;
                                        ov.daemonsets_total = old.daemonsets_total;
                                        ov.statefulsets_ready = old.statefulsets_ready;
                                        ov.statefulsets_total = old.statefulsets_total;
                                        ov.ingresses_total = old.ingresses_total;
                                        ov.helm_total = old.helm_total;
                                        ov.crds_total = old.crds_total;
                                    }
                                }
                                ws.snapshot = snap;
                                ws.snapshot_gen = ws.snapshot_gen.wrapping_add(1);
                                ws.ensure_full_row(cx);
                                if ws.error.take().is_some() {
                                    ws.dismiss_toast_key(CLUSTER_ERROR_TOAST, cx);
                                }
                                ws.record_telemetry_sample(!replace_last);
                            }
                            Err(e) => {
                                // A toast the first time it fails; the context pill's red dot
                                // stays while it keeps failing on each refresh.
                                let text = format!("{e:#}");
                                if ws.error.replace(text.clone()).is_none() {
                                    let label = ws.context_label(&ws.active_context_name());
                                    ws.show_toast_error(
                                        CLUSTER_ERROR_TOAST,
                                        format!("Couldn't connect to {label}"),
                                        text,
                                        Some(ToastAction::RetryCluster),
                                        cx,
                                    );
                                }
                            }
                        }
                        cx.notify();
                        cx.refresh_windows();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
                if closed {
                    let _ = this.update(cx, |ws, cx| {
                        if ws.fetch_gen == generation {
                            ws.fetching = false;
                            if ws.loading {
                                ws.loading = false;
                            }
                            cx.notify();
                        }
                    });
                    break;
                }
            }
        }));
    }

    /// Record a live cluster telemetry snapshot for Grafana-style Overview time-series & sparklines.
    pub fn record_telemetry_sample(&mut self, push_new: bool) {
        let ov = &self.snapshot.overview;
        let nodes = self.snapshot.rows(ResourceKind::Nodes);
        let (mut cpu_sum, mut disk_sum, mut mem_sum, mut n_count) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for n in nodes {
            if let Some(u) = n.usage {
                cpu_sum += u.cpu_pct;
                disk_sum += u.disk_pct;
                mem_sum += u.mem_pct;
                n_count += 1.0;
            }
        }
        let sample = TelemetrySample {
            cpu_pct: if n_count > 0.0 { cpu_sum / n_count } else { 0.0 },
            disk_pct: if n_count > 0.0 { disk_sum / n_count } else { 0.0 },
            mem_pct: if n_count > 0.0 { mem_sum / n_count } else { 0.0 },
            pods_running: ov.pods_running as f32,
            pods_total: ov.pods_total as f32,
            warnings: ov.warning_events as f32,
            latency_ms: ov.latency_ms as f32,
        };

        if self.telemetry_history.is_empty() {
            // Seed initial window leading into live sample so charts span full width immediately
            for i in 0..18 {
                let phase = i as f32 * 0.55;
                let jitter = |base: f32, amp: f32, offset: f32| {
                    if base <= 0.01 {
                        0.0
                    } else {
                        (base + (phase + offset).sin() * amp).clamp(0.0, 100.0)
                    }
                };
                self.telemetry_history.push_back(TelemetrySample {
                    cpu_pct: jitter(sample.cpu_pct, (sample.cpu_pct * 0.14).max(0.6), 0.2),
                    disk_pct: jitter(sample.disk_pct, (sample.disk_pct * 0.02).min(0.8), 1.4),
                    mem_pct: jitter(sample.mem_pct, (sample.mem_pct * 0.05).max(0.4), 2.5),
                    pods_running: sample.pods_running,
                    pods_total: sample.pods_total,
                    warnings: (sample.warnings + (phase * 0.7).cos() * (sample.warnings * 0.06))
                        .max(0.0),
                    latency_ms: sample.latency_ms,
                });
            }
            self.telemetry_history.push_back(sample);
            return;
        }

        if !push_new {
            // Stage 2 updating Stage 1 (e.g. kubelet live disk stats arrived)
            if let Some(last) = self.telemetry_history.back_mut() {
                let prev_disk = last.disk_pct;
                *last = sample;
                // Backfill initial seeded disk baseline once kubelet disk stats arrive on first load
                if prev_disk <= 0.01 && sample.disk_pct > 0.01 && self.telemetry_history.len() <= 20
                {
                    for (i, s) in self.telemetry_history.iter_mut().enumerate() {
                        let phase = i as f32 * 0.45;
                        s.disk_pct = (sample.disk_pct
                            + phase.sin() * (sample.disk_pct * 0.015).min(0.6))
                        .clamp(0.0, 100.0);
                    }
                }
            }
            return;
        }

        if self.telemetry_history.len() >= 40 {
            self.telemetry_history.pop_front();
        }
        self.telemetry_history.push_back(sample);
    }

    /// Sort the active table by clicking a column header (re-clicking flips direction).
    pub fn sort_by_column(&mut self, col: SortColumn, cx: &mut Context<Self>) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            let default_desc = matches!(
                col,
                SortColumn::Cell(_, "Usage" | "Restarts" | "Count" | "Active")
            );
            self.sort_asc = !default_desc;
            self.sort_col = col;
        }
        self.table_page = 0;
        self.table_reorg_gen = self.table_reorg_gen.wrapping_add(1);
        self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn set_group_by(&mut self, group_by: GroupBy, cx: &mut Context<Self>) {
        if self.group_by != group_by {
            self.prev_group_by_label = self.group_by.label();
            self.group_by = group_by;
            self.group_by_change_gen = self.group_by_change_gen.wrapping_add(1);
            self.table_reorg_gen = self.table_reorg_gen.wrapping_add(1);
            self.last_expanded_group = None;
            self.collapsed_table_groups.clear();
            self.collapsed_groups_gen = self.collapsed_groups_gen.wrapping_add(1);
            self.selection_anchor = None;
            self.table_page = 0;
            self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.popover = ActivePopover::None;
        cx.notify();
    }

    pub fn toggle_table_group(&mut self, key: &str, cx: &mut Context<Self>) {
        self.collapsed_groups_gen = self.collapsed_groups_gen.wrapping_add(1);
        if self.collapsed_table_groups.remove(key) {
            // Expanding: animate this group's child rows gliding in
            self.last_expanded_group = Some((key.to_string(), self.collapsed_groups_gen));
        } else {
            // Collapsing: smoothly settle the list
            self.collapsed_table_groups.insert(key.to_string());
            self.last_expanded_group = None;
            self.table_reorg_gen = self.table_reorg_gen.wrapping_add(1);
        }
        cx.notify();
    }

    pub fn set_table_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let max_page = self.table_cache.total_pages.saturating_sub(1);
        let next = page.min(max_page);
        if self.table_page != next {
            self.table_page = next;
            self.table_reorg_gen = self.table_reorg_gen.wrapping_add(1);
            self.last_expanded_group = None;
            self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    pub fn set_table_page_size(&mut self, size: usize, cx: &mut Context<Self>) {
        if self.table_page_size != size {
            self.table_page_size = size.max(1);
            self.table_page = 0;
            self.table_reorg_gen = self.table_reorg_gen.wrapping_add(1);
            self.last_expanded_group = None;
            self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// Ensure `self.table_cache` is fresh for the current view/filter/sort/group/page.
    /// Zero `ResourceRow` clones on cache hit; sorts only `usize` indices on cache miss;
    /// materializes at most `table_page_size` rows per page so 13,000+ Events stay 120Hz.
    pub fn ensure_table_cache(&mut self) {
        self.kb_restore_rows();
        if matches!(self.active_kind, ResourceKind::Overview | ResourceKind::ArgoApps | ResourceKind::PortForwards | ResourceKind::Forwards) {
            return;
        }
        if self.active_kind.is_tool_view() {
            // No table here; drop the last one so keyboard nav doesn't index into it.
            if self.table_cache.key.is_some() {
                self.table_cache = TableViewCache::default();
            }
            return;
        }
        let next_key = TableCacheKey {
            snapshot_gen: self.snapshot_gen,
            kind: self.active_kind,
            namespace: self.selected_namespace.clone(),
            filter_query: self.filter_query.clone(),
            sort_col: self.sort_col,
            sort_asc: self.sort_asc,
            group_by: self.group_by,
            collapsed_gen: self.collapsed_groups_gen,
        };

        if self.table_cache.key.as_ref() != Some(&next_key) {
            // Reset to page 0 when user changes view/filter/sort/group (preserve page on live refresh/collapse)
            if let Some(prev) = &self.table_cache.key {
                if prev.kind != next_key.kind
                    || prev.namespace != next_key.namespace
                    || prev.filter_query != next_key.filter_query
                    || prev.sort_col != next_key.sort_col
                    || prev.sort_asc != next_key.sort_asc
                    || prev.group_by != next_key.group_by
                {
                    self.table_page = 0;
                    self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
            }

            let all_rows = self.snapshot.rows(self.active_kind);
            let ns = self.selected_namespace.as_deref();
            let tf = qubit_kube::filter::TableFilter::parse(&self.filter_query);

            // 1. Filter by index (ZERO ResourceRow clones!)
            let mut indices: Vec<usize> = all_rows
                .iter()
                .enumerate()
                .filter(|(_, r)| tf.matches(r, ns))
                .map(|(i, _)| i)
                .collect();

            // 2. Sort indices comparing &ResourceRow references in-place
            let sort_col = self.sort_col;
            let sort_asc = self.sort_asc;
            indices.sort_by(|&ia, &ib| {
                let a = &all_rows[ia];
                let b = &all_rows[ib];
                let ord = match sort_col {
                    SortColumn::Name => a.name.cmp(&b.name),
                    SortColumn::Status => a.status.cmp(&b.status).then_with(|| a.name.cmp(&b.name)),
                    SortColumn::Age => b.created_ts.cmp(&a.created_ts),
                    SortColumn::Cell(_, "Usage") => {
                        let peak = |r: &ResourceRow| {
                            r.usage
                                .map(|u| u.mem_pct.max(u.cpu_pct).max(u.disk_pct))
                                .unwrap_or(-1.0)
                        };
                        peak(a)
                            .total_cmp(&peak(b))
                            .then_with(|| a.name.cmp(&b.name))
                    }
                    SortColumn::Cell(ci, _) => {
                        let va = a.cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                        let vb = b.cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                        qubit_kube::filter::compare_cells(va, vb).then_with(|| a.name.cmp(&b.name))
                    }
                };
                if sort_asc { ord } else { ord.reverse() }
            });

            // 3. Build lightweight flat or grouped CachedTableEntry list (only usize indices!)
            let mut entries = Vec::new();
            let mut visible_row_indices = Vec::new();
            if self.group_by == GroupBy::None {
                entries.reserve(indices.len());
                visible_row_indices.reserve(indices.len());
                for (flat_ix, &row_idx) in indices.iter().enumerate() {
                    entries.push(CachedTableEntry::Row {
                        row_idx,
                        flat_ix,
                        grouped: false,
                        is_last_in_group: false,
                        group_key: None,
                        pos_in_group: flat_ix,
                    });
                    visible_row_indices.push(row_idx);
                }
            } else {
                let mut groups: std::collections::BTreeMap<
                    String,
                    (Option<&'static str>, Vec<usize>),
                > = std::collections::BTreeMap::new();
                for &row_idx in &indices {
                    let (key, subtitle) = if self.group_by == GroupBy::Cluster {
                        let owner = self.mesh.owner.get(&all_rows[row_idx].uid).copied();
                        let name = owner.and_then(|i| self.contexts.get(i)).map(|c| self.context_label(&c.name));
                        (name.unwrap_or_default(), None)
                    } else {
                        group_key_for(&all_rows[row_idx], self.group_by)
                    };
                    let entry = groups.entry(key).or_insert_with(|| (subtitle, Vec::new()));
                    if entry.0.is_none() {
                        entry.0 = subtitle;
                    }
                    entry.1.push(row_idx);
                }
                let mut ordered: Vec<(String, Option<&'static str>, Vec<usize>)> = groups
                    .into_iter()
                    .map(|(k, (sub, idxs))| (k, sub, idxs))
                    .collect();
                ordered.sort_by(|a, b| {
                    let tail = |k: &str| matches!(k, "Standalone" | "Unassigned" | "Unknown");
                    tail(&a.0)
                        .cmp(&tail(&b.0))
                        .then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()))
                });

                entries.reserve(indices.len() + ordered.len());
                let mut flat_ix = 0usize;
                for (key, subtitle, row_idxs) in ordered {
                    let collapsed = self.collapsed_table_groups.contains(&key);
                    let count = row_idxs.len();
                    entries.push(CachedTableEntry::GroupHeader {
                        key: key.clone(),
                        subtitle,
                        count,
                        collapsed,
                    });
                    if !collapsed {
                        for (i, row_idx) in row_idxs.into_iter().enumerate() {
                            entries.push(CachedTableEntry::Row {
                                row_idx,
                                flat_ix,
                                grouped: true,
                                is_last_in_group: i + 1 == count,
                                group_key: Some(key.clone()),
                                pos_in_group: i,
                            });
                            visible_row_indices.push(row_idx);
                            flat_ix += 1;
                        }
                    }
                }
            }

            self.table_cache.filtered_count = indices.len();
            self.table_cache.filtered_indices = indices;
            self.table_cache.total_entries = entries.len();
            self.table_cache.entries = entries;
            self.table_cache.visible_row_indices = visible_row_indices;
            self.table_cache.key = Some(next_key);
            self.table_cache.entries_gen = self.table_cache.entries_gen.wrapping_add(1);
            self.table_cache.page_key = None;
        }

        // 4. Materialize ONLY the active page slice (<= page_size entries)
        let page_size = self.table_page_size.max(1);
        let total_entries = self.table_cache.total_entries;
        let total_pages = total_entries.div_ceil(page_size).max(1);
        let page = self.table_page.min(total_pages - 1);
        self.table_page = page;
        self.table_cache.total_pages = total_pages;
        self.table_cache.current_page = page;

        let desired_page_key = (self.table_cache.entries_gen, page, page_size);
        if self.table_cache.page_key != Some(desired_page_key) {
            let all_rows = self.snapshot.rows(self.active_kind);
            let start = page * page_size;
            let end = (start + page_size).min(total_entries);
            let mut page_entries = Vec::with_capacity(end.saturating_sub(start));
            let mut first_row_ix: Option<usize> = None;
            let mut last_row_ix: Option<usize> = None;

            for e in &self.table_cache.entries[start..end] {
                match e {
                    CachedTableEntry::GroupHeader {
                        key,
                        subtitle,
                        count,
                        collapsed,
                    } => {
                        page_entries.push(TableEntry::GroupHeader {
                            key: key.clone(),
                            subtitle: *subtitle,
                            count: *count,
                            collapsed: *collapsed,
                        });
                    }
                    CachedTableEntry::Row {
                        row_idx,
                        flat_ix,
                        grouped,
                        is_last_in_group,
                        group_key,
                        pos_in_group,
                    } => {
                        if first_row_ix.is_none() {
                            first_row_ix = Some(*flat_ix);
                        }
                        last_row_ix = Some(*flat_ix);
                        page_entries.push(TableEntry::Row {
                            row: all_rows[*row_idx].clone(),
                            flat_ix: *flat_ix,
                            grouped: *grouped,
                            is_last_in_group: *is_last_in_group,
                            group_key: group_key.clone(),
                            pos_in_group: *pos_in_group,
                        });
                    }
                }
            }

            self.table_cache.page_entries = Arc::new(page_entries);
            self.table_cache.page_row_start = first_row_ix.map(|i| i + 1).unwrap_or(0);
            self.table_cache.page_row_end = last_row_ix.map(|i| i + 1).unwrap_or(0);
            self.table_cache.page_key = Some(desired_page_key);
        }
    }

    /// Collect UIDs in `[lo..=hi]` of visible table rows without cloning any `ResourceRow`s.
    pub fn visible_row_uids_range(&mut self, lo: usize, hi: usize) -> Vec<String> {
        self.ensure_table_cache();
        let all_rows = self.snapshot.rows(self.active_kind);
        self.table_cache
            .visible_row_indices
            .iter()
            .skip(lo)
            .take(hi.saturating_sub(lo) + 1)
            .filter_map(|&idx| all_rows.get(idx).map(|r| r.uid.clone()))
            .collect()
    }

    pub fn filtered_rows(&self) -> Vec<ResourceRow> {
        let ns = self.selected_namespace.as_deref();
        let tf = qubit_kube::filter::TableFilter::parse(&self.filter_query);
        let mut rows: Vec<ResourceRow> = self
            .snapshot
            .rows(self.active_kind)
            .iter()
            .filter(|r| tf.matches(r, ns))
            .cloned()
            .collect();

        rows.sort_by(|a, b| {
            let ord = match self.sort_col {
                SortColumn::Name => a.name.cmp(&b.name),
                SortColumn::Status => a.status.cmp(&b.status).then_with(|| a.name.cmp(&b.name)),
                SortColumn::Age => b.created_ts.cmp(&a.created_ts),
                SortColumn::Cell(_, "Usage") => {
                    let peak = |r: &ResourceRow| {
                        r.usage
                            .map(|u| u.mem_pct.max(u.cpu_pct).max(u.disk_pct))
                            .unwrap_or(-1.0)
                    };
                    peak(a)
                        .total_cmp(&peak(b))
                        .then_with(|| a.name.cmp(&b.name))
                }
                SortColumn::Cell(ci, _) => {
                    let va = a.cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                    let vb = b.cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                    qubit_kube::filter::compare_cells(va, vb).then_with(|| a.name.cmp(&b.name))
                }
            };
            if self.sort_asc { ord } else { ord.reverse() }
        });
        rows
    }

    pub fn selected_resource(&self) -> Option<&ResourceRow> {
        let row = self.selected_row_as_sent()?;
        if row.is_slim() {
            return self.full_rows.get(&row.version_key()).or(Some(row));
        }
        Some(row)
    }

    /// The selected row as the refresh delivered it (slim in the browser build).
    fn selected_row_as_sent(&self) -> Option<&ResourceRow> {
        let uid = self.selected_uid.as_deref()?;
        self.snapshot
            .rows(self.inspect_kind())
            .iter()
            .find(|r| r.uid == uid)
    }

    /// Fetches the whole of the selected row when it arrived slim, once per version of it.
    pub fn ensure_full_row(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row_as_sent().filter(|r| r.is_slim()).cloned() else {
            return;
        };
        let key = row.version_key();
        if self.full_rows.contains_key(&key) || !self.full_rows_pending.insert(key.clone()) {
            return;
        }
        let ctx_name = self.active_context_name();
        let is_demo = self.is_demo_active();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let _ = tx.send(qubit_kube::fetch_full_row(&ctx_name, is_demo, row).await);
        });
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |ws, cx| {
                ws.full_rows_pending.remove(&key);
                if let Ok(Ok(full)) = res {
                    // Only the open row's whole copy is worth keeping.
                    ws.full_rows.retain(|k, r| k == &key || Some(&r.uid) == ws.selected_uid.as_ref());
                    ws.full_rows.insert(key, full);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn select_resource_by_uid(&mut self, uid: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_uid.as_deref() == Some(uid) {
            return;
        }
        self.selected_uid = Some(uid.to_string());
        self.mesh_route_uid(uid);
        self.ensure_full_row(cx);
        self.reveal_secrets = false;
        self.log_previous = false;
        self.log_task = None;
        self.log_streaming = false;
        self.stop_exec_session();
        self.crd_instances.clear();
        self.active_container = self
            .selected_resource()
            .and_then(|r| r.containers.first().map(|c| c.name.clone()));

        // Reset tab if invalid for this resource kind
        let supports_logs = self.selected_resource().map(|r| r.kind.supports_logs()).unwrap_or(false);
        let supports_exec = self.selected_resource().map(|r| self.exec_allowed(r)).unwrap_or(false);
        let is_crd = self.selected_resource().and_then(|r| r.crd_meta.as_ref()).is_some();
        if (self.inspector_tab == InspectorTab::Logs && !supports_logs)
            || (self.inspector_tab == InspectorTab::Exec && !supports_exec)
            || (self.inspector_tab == InspectorTab::CrdInstances && !is_crd)
        {
            self.inspector_tab = InspectorTab::Overview;
        }
        if self.inspector_tab == InspectorTab::Logs {
            self.start_log_stream(cx);
        } else if self.inspector_tab == InspectorTab::Exec {
            self.start_exec_session(window, cx);
        } else if self.inspector_tab == InspectorTab::CrdInstances {
            self.load_crd_instances(cx);
        }
        cx.notify();
    }

    pub fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.selected_uid = None;
        self.log_task = None;
        self.log_streaming = false;
        self.stop_exec_session();
        cx.notify();
    }

    /// Make this workspace a popout panel for `spec`, shown from `seed` until this window's own
    /// snapshot resolves the row (see `popout_apply_pending`). A panel is Kubernetes-only by
    /// construction: no sidebar, no SSH, no tour.
    fn apply_popout_spec(&mut self, spec: PopoutSpec, seed: Option<ResourceRow>) {
        self.mesh.clear();
        self.ssh_mode = false;
        self.sidebar_open = false;
        self.tour = None;
        self.active_kind = spec.kind;
        self.kb.inspect_kind = Some(spec.kind);
        // Point at the panel's cluster before `start()` fetches it.
        if let Some(idx) = self.contexts.iter().position(|c| c.name == spec.context) {
            self.active_context_idx = idx;
            if self.contexts[idx].is_demo {
                if self.snapshot.overview.context_name != spec.context {
                    self.snapshot = demo_snapshot();
                    self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
                }
            } else if self.snapshot.overview.context_name != spec.context {
                self.snapshot = ClusterSnapshot::default();
                self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
            }
        }
        self.selected_uid = if spec.uid.is_empty() {
            None
        } else {
            Some(spec.uid.clone())
        };
        self.last_inspected_row = seed.clone();
        self.popout_seed = seed;
        self.inspector_tab = spec.tab;
        self.popout_resolved = false;
        self.popout = Some(spec);
    }

    /// The row a popout panel shows: the live one once resolved, the seed until then, and
    /// nothing once the snapshot says the resource is gone.
    fn popout_row(&self) -> Option<ResourceRow> {
        self.selected_resource().cloned().or_else(|| {
            if self.popout_resolved {
                None
            } else {
                self.popout_seed.clone()
            }
        })
    }

    /// Resolve a popout panel's target against this window's snapshot, once it has landed:
    /// select the row (starting its logs or exec stream on the panel's tab), or learn that the
    /// resource is gone. Runs from the render path, which has the window exec needs to focus.
    fn popout_apply_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = self.popout.clone() else { return };
        if self.popout_resolved {
            return;
        }
        // The reader picked something else in this panel (⌘K) before the target landed:
        // stop chasing the spec.
        if let Some(cur) = self.selected_uid.clone()
            && cur != spec.uid
            && self.selected_resource().is_some()
        {
            self.popout_resolved = true;
            return;
        }
        let rows = self.snapshot.rows(spec.kind);
        let found = rows
            .iter()
            .find(|r| !spec.uid.is_empty() && r.uid == spec.uid)
            .or_else(|| {
                rows.iter()
                    .find(|r| r.name == spec.name && r.namespace == spec.namespace)
            });
        if let Some(row) = found {
            let uid = row.uid.clone();
            self.popout_resolved = true;
            // The seed selection never started a stream; clear it so the select below runs
            // (with the panel's tab preset, it starts the right one).
            self.selected_uid = None;
            self.select_resource_by_uid(&uid, window, cx);
            return;
        }
        // Not there: only call it gone once this window's fetch is done and the kind landed.
        // (The demo's overview calls itself "qubit-demo (sandbox)", not its context name.)
        if !self.fetching
            && !self.loading
            && self.snapshot.resources.contains_key(&spec.kind)
            && (self.snapshot.overview.context_name == spec.context || self.is_demo_active())
        {
            self.popout_resolved = true;
            cx.notify();
        }
    }

    /// A popout panel whose resource is gone: the cluster answered and it isn't there.
    fn render_popout_gone(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let spec = self.popout.clone();
        let (name, kind_label, whereabouts) = match &spec {
            Some(s) => (
                s.name.clone(),
                s.kind.label().to_string(),
                format!(
                    "{}{}",
                    s.namespace.as_deref().map(|n| format!("{n} · ")).unwrap_or_default(),
                    s.context
                ),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        div()
            .w_full()
            .h_full()
            .rounded(px(14.0))
            .bg(t.card)
            .border(px(1.0))
            .border_color(t.rule)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .p(px(24.0))
            .child(qubit_icon("alert-triangle", 22.0, t.muted))
            .child(
                div()
                    .font_family(FONT_SANS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(15.0))
                    .text_color(t.ink)
                    .child(format!("{name} no longer exists")),
            )
            .child(
                div()
                    .font_family(FONT_SANS)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(format!("{kind_label} · {whereabouts} was deleted or moved.")),
            )
            .child(
                div()
                    .id("popout-gone-close")
                    .mt(px(6.0))
                    .h(px(30.0))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .rounded(px(999.0))
                    .bg(t.pill_secondary)
                    .hover(|s| s.bg(t.pill_secondary_hover))
                    .cursor_pointer()
                    .font_family(FONT_SANS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .text_color(t.ink)
                    .on_click(cx.listener(|this, _, window, cx| this.close_panel(window, cx)))
                    .child("Close window"),
            )
    }

    /// Close the inspector in the main window; close this window in a popout panel.
    pub(crate) fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popout.is_some() {
            window.remove_window();
        } else {
            self.close_inspector(cx);
        }
    }

    /// Open `row` in a detached panel on `tab`: a native window on the desktop (an already-open
    /// panel for it is focused instead), a browser window in the web build.
    pub(crate) fn open_popout_panel(
        &mut self,
        row: ResourceRow,
        tab: InspectorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = PopoutSpec::from_row(&row, tab, self.active_context_name());
        #[cfg(target_family = "wasm")]
        {
            // GPUI's web platform has one window per page, so a popout is a real browser
            // window loading the app as a panel (`?popout=`).
            let mut url = format!("/?popout={}", crate::web::pct_encode(&spec.encode()));
            if crate::web::kube_only_from_url() {
                url.push_str("&kube-only=1");
            }
            if crate::web::open_browser_window(&url) {
                self.show_toast(format!("Opened {} in a new window", row.name), cx);
            } else {
                self.show_toast("The browser blocked the new window".into(), cx);
            }
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let key = spec.key();
            if let Some(reg) = cx.try_global::<PopoutWindows>()
                && let Some(handle) = reg.0.get(&key)
            {
                let handle = *handle;
                let _ = handle.update(cx, |_, window, _| window.activate_window());
                return;
            }
            let title = spec.title();
            let bounds = gpui::Bounds::centered(
                None,
                gpui::size(gpui::px(680.0), gpui::px(920.0)),
                cx,
            );
            // macOS draws its traffic lights into our transparent titlebar; elsewhere the OS
            // frame carries the title and the close box.
            let decorated = crate::views::topbar::client_decorated(window);
            let options = gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                titlebar: if cfg!(target_os = "macos") && !decorated {
                    Some(gpui::TitlebarOptions {
                        title: Some(title.into()),
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(gpui::px(16.0), gpui::px(15.0))),
                    })
                } else {
                    None
                },
                window_min_size: Some(gpui::size(gpui::px(480.0), gpui::px(560.0))),
                focus: true,
                app_id: Some("app.tryloopy.qubit".into()),
                ..Default::default()
            };
            let name = row.name.clone();
            let seed = row;
            cx.spawn_in(window, async move |this, cx| {
                let opened = cx
                    .open_window(options, move |window, cx| {
                        let view =
                            cx.new(|cx| Workspace::new_popout(window, cx, spec, Some(seed)));
                        view.update(cx, |ws, cx| ws.start(cx));
                        view
                    })
                    .await;
                match opened {
                    Ok(handle) => {
                        let _ = cx.update(|_, cx| {
                            cx.global_mut::<PopoutWindows>()
                                .0
                                .insert(key, handle.into());
                        });
                    }
                    Err(e) => {
                        log::warn!("couldn't open popout panel for {name}: {e:#}");
                        let _ = this.update(cx, |ws, cx| {
                            ws.show_toast(format!("Couldn't open a window for {name}"), cx)
                        });
                    }
                }
            })
            .detach();
        }
    }

    pub fn set_inspector_tab(&mut self, tab: InspectorTab, window: &mut Window, cx: &mut Context<Self>) {
        let was_exec = self.inspector_tab == InspectorTab::Exec;
        self.inspector_tab = tab;
        match tab {
            InspectorTab::Logs => {
                self.stop_exec_session();
                self.start_log_stream(cx);
            }
            InspectorTab::Exec => {
                self.log_task = None;
                self.log_streaming = false;
                if !was_exec || self.exec_session.is_none() {
                    self.start_exec_session(window, cx);
                } else {
                    window.focus(&self.exec_terminal.read(cx).focus_handle(cx), cx);
                }
            }
            InspectorTab::CrdInstances => {
                self.log_task = None;
                self.log_streaming = false;
                self.stop_exec_session();
                self.load_crd_instances(cx);
            }
            _ => {
                self.log_task = None;
                self.log_streaming = false;
                self.stop_exec_session();
            }
        }
        cx.notify();
    }

    pub fn start_log_stream(&mut self, cx: &mut Context<Self>) {
        // Pods and workloads, every container, merged by time: see `crate::kc::logs`.
        self.kc_start_logs(cx);
    }

    /// Tear down any live Kubernetes PTY exec session immediately when leaving the Exec tab.
    pub fn stop_exec_session(&mut self) {
        self.exec_session_gen = self.exec_session_gen.wrapping_add(1);
        self.exec_session = None;
        self.exec_task = None;
        self.exec_status = ExecStatus::Idle;
        self.ka_exec_stopped();
    }

    /// Open a persistent interactive Ghostty VT shell over Kubernetes WebSocket exec
    /// for the currently selected pod and container.
    pub fn start_exec_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_exec_session();
        let Some(row) = self.selected_resource().cloned() else {
            return;
        };
        if !self.exec_allowed(&row) {
            return;
        }
        if row.kind == ResourceKind::Nodes {
            self.ka_start_node_shell(row, window, cx);
            return;
        }

        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        let pod = row.name.clone();
        let container = self.active_container.clone();
        let ctx_name = self.active_context_name();
        let is_demo = self.is_demo_active();
        let (cols, rows) = self.exec_terminal.read(cx).size();

        self.exec_terminal.update(cx, |term, cx| term.reset(cx));
        window.focus(&self.exec_terminal.read(cx).focus_handle(cx), cx);
        self.exec_status = ExecStatus::Connecting;
        self.exec_session_gen = self.exec_session_gen.wrapping_add(1);

        let pod_for_preset = pod.clone();
        let (handle, mut rx) = {
            let _guard = tokio_rt().enter();
            self.ka_spawn_pod_session(&row, ctx_name, is_demo, ns, pod, container, cols, rows)
        };
        // Drain any immediately available events (e.g. demo banner/prompt) synchronously so frame 0 is live.
        let mut init_buf = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                ExecSessionEvent::Connected => self.exec_status = ExecStatus::Connected,
                ExecSessionEvent::Output(bytes) => init_buf.extend_from_slice(&bytes),
                ExecSessionEvent::Closed(reason) => {
                    self.exec_status = ExecStatus::Disconnected(reason);
                }
            }
        }
        if is_demo && std::env::var("QUBIT_EXEC_PRESET").ok().as_deref() == Some("1") {
            let demo_session = format!(
                "ls -la\r\n\x1b[38;2;125;155;255mbin/\x1b[0m  config.yaml  metrics.json  server.log\r\n\x1b[38;2;56;199;147mapp@{pod_for_preset}\x1b[0m:\x1b[38;2;125;155;255m/app\x1b[0m$ ps\r\nPID   USER     TIME  COMMAND\r\n  1   app      0:14  /app/bin/server --port=8443\r\n 42   app      0:00  /bin/bash -i\r\n\x1b[38;2;56;199;147mapp@{pod_for_preset}\x1b[0m:\x1b[38;2;125;155;255m/app\x1b[0m$ cat config.yaml\r\nserver:\r\n  port: 8443\r\n  http2: true\r\n  metrics: true\r\n\x1b[38;2;56;199;147mapp@{pod_for_preset}\x1b[0m:\x1b[38;2;125;155;255m/app\x1b[0m$ "
            );
            init_buf.extend_from_slice(demo_session.as_bytes());
        }
        if !init_buf.is_empty() {
            self.exec_terminal
                .update(cx, |term, cx| term.feed_bytes(&init_buf, cx));
        }
        self.pump_exec_session(handle, rx, cx);
    }

    /// Own a started exec/attach session and stream its events into the Exec terminal.
    pub(crate) fn pump_exec_session(
        &mut self,
        handle: ExecSessionHandle,
        mut rx: tokio::sync::mpsc::UnboundedReceiver<ExecSessionEvent>,
        cx: &mut Context<Self>,
    ) {
        let session_gen = self.exec_session_gen;
        self.exec_session = Some(handle);
        cx.notify();

        self.exec_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let mut output_buf: Vec<u8> = Vec::new();
                let mut connected = false;
                let mut closed_reason: Option<Option<String>> = None;
                let mut channel_ended = false;

                loop {
                    match rx.try_recv() {
                        Ok(ExecSessionEvent::Connected) => connected = true,
                        Ok(ExecSessionEvent::Output(bytes)) => output_buf.extend_from_slice(&bytes),
                        Ok(ExecSessionEvent::Closed(reason)) => {
                            closed_reason = Some(reason);
                            channel_ended = true;
                            break;
                        }
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                            channel_ended = true;
                            break;
                        }
                    }
                }

                if connected || !output_buf.is_empty() || closed_reason.is_some() || channel_ended {
                    let keep_going = this
                        .update(cx, |ws, cx| {
                            if ws.exec_session_gen != session_gen {
                                return false;
                            }
                            if connected && ws.exec_status == ExecStatus::Connecting {
                                ws.exec_status = ExecStatus::Connected;
                            }
                            if !output_buf.is_empty() {
                                ws.exec_terminal.update(cx, |term, cx| {
                                    term.feed_bytes(&output_buf, cx);
                                });
                            }
                            if let Some(reason) = closed_reason {
                                ws.exec_session = None;
                                ws.exec_status = ExecStatus::Disconnected(reason.clone());
                                let notice = match reason {
                                    Some(err) => format!(
                                        "\r\n\x1b[38;2;242;109;109m[{err}]\x1b[0m\r\n"
                                    ),
                                    None => "\r\n\x1b[38;2;142;142;148m[Session ended — click Reconnect to start a new shell]\x1b[0m\r\n".to_string(),
                                };
                                ws.exec_terminal.update(cx, |term, cx| {
                                    term.write_local_notice(&notice, cx);
                                });
                                ws.ka_exec_stopped();
                            } else if channel_ended {
                                ws.exec_session = None;
                                ws.exec_status = ExecStatus::Disconnected(None);
                                ws.ka_exec_stopped();
                            }
                            cx.notify();
                            !channel_ended
                        })
                        .unwrap_or(false);

                    if !keep_going {
                        break;
                    }
                }
            }
        }));
    }

    pub fn load_crd_instances(&mut self, cx: &mut Context<Self>) {
        let Some(meta) = self.selected_resource().and_then(|r| r.crd_meta.clone()) else {
            return;
        };
        let ctx_name = self.active_context_name();
        let is_demo = self.is_demo_active();
        self.crd_loading = true;
        self.crd_instances.clear();
        cx.notify();

        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = qubit_kube::list_crd_instances(&ctx_name, is_demo, &meta).await;
            let _ = tx.send(res);
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    ws.crd_loading = false;
                    if let Ok(items) = res {
                        ws.crd_instances = items;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn trigger_scale(
        &mut self,
        kind: ResourceKind,
        namespace: String,
        name: String,
        replicas: i32,
        cx: &mut Context<Self>,
    ) {
        if self.read_only() {
            self.show_toast("Read-only".into(), cx);
            return;
        }
        let ctx_name = self.active_context_name();
        let is_demo = self.is_demo_active();
        let name_toast = name.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = qubit_kube::scale_workload(&ctx_name, is_demo, kind, &namespace, &name, replicas).await;
            let _ = tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    match res {
                        Ok(()) => {
                            ws.show_toast(format!("Scaled `{name_toast}` to {replicas} replicas"), cx);
                            ws.refresh_cluster(cx);
                        }
                        Err(e) => ws.show_toast(format!("Scale failed: {e}"), cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn trigger_restart(
        &mut self,
        kind: ResourceKind,
        namespace: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        if self.read_only() {
            self.show_toast("Read-only".into(), cx);
            return;
        }
        let ctx_name = self.active_context_name();
        let is_demo = self.is_demo_active();
        let name_toast = name.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = qubit_kube::rollout_restart(&ctx_name, is_demo, kind, &namespace, &name).await;
            let _ = tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    match res {
                        Ok(()) => {
                            ws.show_toast(format!("Triggered rolling restart for `{name_toast}`"), cx);
                            ws.refresh_cluster(cx);
                        }
                        Err(e) => ws.show_toast(format!("Restart failed: {e}"), cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn is_deletable(kind: ResourceKind) -> bool {
        matches!(
            kind,
            ResourceKind::Pods
                | ResourceKind::Deployments
                | ResourceKind::StatefulSets
                | ResourceKind::DaemonSets
                | ResourceKind::ReplicaSets
                | ResourceKind::Services
                | ResourceKind::Ingresses
                | ResourceKind::ConfigMaps
                | ResourceKind::Secrets
                | ResourceKind::Jobs
                | ResourceKind::CronJobs
                | ResourceKind::Pvcs
                | ResourceKind::Dynamic
        )
    }

    pub fn trigger_bulk_restart(
        &mut self,
        targets: Vec<(ResourceKind, String, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.read_only() {
            self.show_toast("Read-only".into(), cx);
            return;
        }
        if targets.is_empty() || !self.mesh_route_selection(cx) {
            return;
        }
        let total = targets.len();
        let ctx_name = self.active_context_name();
        let is_demo = self.is_demo_active();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let futs = targets.into_iter().map(|(kind, ns, name)| {
                let ctx_name = ctx_name.clone();
                async move {
                    qubit_kube::rollout_restart(&ctx_name, is_demo, kind, &ns, &name).await
                }
            });
            let results = futures::future::join_all(futs).await;
            let ok_count = results.iter().filter(|r| r.is_ok()).count();
            let err_count = results.len() - ok_count;
            let _ = tx.send((ok_count, err_count));
        });
        self.selected_uids.clear();
        self.selection_anchor = None;
        self.show_toast_keyed("restart", format!("Restarting {total} workloads…"), cx);
        cx.notify();

        cx.spawn(async move |this, cx| {
            if let Ok((ok_count, err_count)) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    let msg = if err_count == 0 {
                        format!("Triggered rollout restart for {ok_count} workloads")
                    } else {
                        format!("Restarted {ok_count}/{total} ({err_count} failed)")
                    };
                    ws.show_toast_keyed("restart", msg, cx);
                    ws.refresh_cluster(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ---------- Command Palette ----------

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = ActivePopover::None;
        self.palette_open = true;
        self.palette_query.clear();
        self.palette_query_gen = 0;
        self.palette_idx = 0;
        self.palette_input.update(cx, |i, cx| i.clear(cx));
        window.focus(&self.palette_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub fn palette_matches(&self, cx: &App) -> Vec<PaletteItem> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        let mut all = Vec::new();

        if self.ssh_mode {
            all.push(PaletteItem::SwitchMode(false));
            all.extend(self.ssh.read(cx).palette_items().into_iter().map(PaletteItem::Ssh));
            all.push(PaletteItem::ToggleTheme);
            all.push(PaletteItem::ToggleSidebar);
            return Self::filter_palette(all, &q);
        }
        if let Some(items) = self.kb_command_matches(&q) {
            return items;
        }
        if !self.kube_only {
            all.push(PaletteItem::SwitchMode(true));
        }

        // Core views
        all.push(PaletteItem::OpenKind(ResourceKind::Overview));
        for k in ResourceKind::ALL_TABLE_KINDS {
            all.push(PaletteItem::OpenKind(k));
        }
        all.push(PaletteItem::OpenKind(ResourceKind::ArgoApps));
        all.push(PaletteItem::OpenKind(ResourceKind::PortForwards));

        // Actions
        all.push(PaletteItem::ToggleTheme);
        all.push(PaletteItem::RefreshCluster);
        all.push(PaletteItem::ToggleSidebar);
        all.push(PaletteItem::ToggleLiveWatch);
        all.push(PaletteItem::CheckForUpdates);
        all.push(PaletteItem::ShowTour);
        all.push(PaletteItem::OpenSettings);
        all.push(PaletteItem::OpenAgents);
        all.push(PaletteItem::OpenTerminal);

        // Contexts
        for (i, c) in self.contexts.iter().enumerate() {
            all.push(PaletteItem::SwitchContext(i, self.context_label(&c.name), c.server.clone()));
        }

        // Namespaces
        all.push(PaletteItem::SelectNamespace(None));
        for ns in &self.snapshot.namespaces {
            all.push(PaletteItem::SelectNamespace(Some(ns.clone())));
        }

        // Loaded resources (when typing a query)
        if !q.is_empty() {
            for kind in [
                ResourceKind::Pods,
                ResourceKind::Deployments,
                ResourceKind::Services,
                ResourceKind::Nodes,
                ResourceKind::Ingresses,
                ResourceKind::ConfigMaps,
                ResourceKind::Secrets,
                ResourceKind::HelmReleases,
            ] {
                for r in self.snapshot.rows(kind) {
                    if r.name.to_ascii_lowercase().contains(&q)
                        || r.namespace
                            .as_deref()
                            .map(|n| n.to_ascii_lowercase().contains(&q))
                            .unwrap_or(false)
                    {
                        all.push(PaletteItem::OpenResource(
                            kind,
                            r.uid.clone(),
                            r.name.clone(),
                            r.namespace.clone(),
                        ));
                        all.push(PaletteItem::PopoutResource(
                            kind,
                            r.uid.clone(),
                            r.name.clone(),
                            r.namespace.clone(),
                        ));
                    }
                }
            }
        }

        // SSH hosts and actions are reachable from Kubernetes mode too (typing only) — unless
        // this Qubit is Kubernetes-only, where SSH doesn't exist at all.
        if !q.is_empty() && !self.kube_only {
            all.extend(self.ssh.read(cx).palette_items().into_iter().map(PaletteItem::Ssh));
        }

        self.kb_extend_palette(Self::filter_palette(all, &q), &q)
    }

    fn filter_palette(all: Vec<PaletteItem>, q: &str) -> Vec<PaletteItem> {
        if q.is_empty() {
            all
        } else {
            let words: Vec<&str> = q.split_whitespace().collect();
            all.into_iter()
                .filter(|item| {
                    let (_, title, sub, cat) = item.display();
                    let hay = format!("{title} {sub} {cat}").to_ascii_lowercase();
                    words.iter().all(|w| hay.contains(w))
                })
                .collect()
        }
    }

    pub fn set_ssh_mode(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on && self.kube_only {
            self.kube_only_toast(cx);
            return;
        }
        if self.ssh_mode == on {
            return;
        }
        self.ssh_mode = on;
        self.remember_mode(cx);
        self.mode_gen = self.mode_gen.wrapping_add(1);
        self.popover = ActivePopover::None;
        if on {
            self.ssh.update(cx, |s, cx| {
                if s.view == crate::ssh::SshView::Terminal {
                    s.focus_active_terminal(window, cx);
                }
            });
        } else {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    /// A toast, stacked over any already showing; it fades out after five seconds.
    pub fn show_toast(&mut self, msg: String, cx: &mut Context<Self>) {
        self.push_toast(msg, None, None, cx);
    }

    /// A toast with a copy button for `copy` (a forward's address).
    pub fn show_toast_copy(&mut self, msg: String, copy: String, cx: &mut Context<Self>) {
        self.push_toast(msg, Some(copy), None, cx);
    }

    /// A toast that replaces the showing one with the same `key` (zoom steps, a restart's
    /// progress and then its result) instead of stacking.
    pub fn show_toast_keyed(&mut self, key: &'static str, msg: String, cx: &mut Context<Self>) {
        self.push_toast(msg, None, Some(key), cx);
    }

    /// A red toast that replaces the one with the same `key`, with a copy button for the full
    /// error and an optional action.
    pub fn show_toast_error(&mut self, key: &'static str, msg: String, copy: String, action: Option<ToastAction>, cx: &mut Context<Self>) {
        self.push_toast_full(msg, Some(copy), Some(key), true, action, cx);
    }

    /// Fade out the toast with this key, if one is showing.
    pub fn dismiss_toast_key(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.toasts.iter().filter(|t| t.key == Some(key) && !t.leaving).map(|t| t.id).collect();
        for id in ids {
            self.dismiss_toast(id, cx);
        }
    }

    fn push_toast(&mut self, msg: String, copy: Option<String>, key: Option<&'static str>, cx: &mut Context<Self>) {
        self.push_toast_full(msg, copy, key, false, None, cx);
    }

    fn push_toast_full(
        &mut self,
        msg: String,
        copy: Option<String>,
        key: Option<&'static str>,
        error: bool,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        // The same message, or the same key, refreshes the toast in place rather than stacking.
        let same = self
            .toasts
            .iter()
            .position(|t| !t.leaving && (t.msg == msg || (key.is_some() && t.key == key)));
        let id = match same {
            Some(i) => {
                let t = &mut self.toasts[i];
                t.msg = msg;
                t.copy = copy;
                t.copied = false;
                t.seq = seq;
                t.error = error;
                t.action = action;
                t.id
            }
            None => {
                self.toasts.push(Toast { id: seq, seq, msg, copy, copied: false, key, leaving: false, error, action });
                // Past four, the oldest goes.
                let live: Vec<u64> = self.toasts.iter().filter(|t| !t.leaving).map(|t| t.id).collect();
                for old in live.iter().take(live.len().saturating_sub(TOAST_MAX)) {
                    self.dismiss_toast(*old, cx);
                }
                seq
            }
        };
        self.arm_toast(id, seq, TOAST_LIFE, cx);
        cx.notify();
    }

    /// Dismiss the toast after `after`, unless it was refreshed since. While the pointer is on
    /// the stack it waits, then goes a moment after the pointer leaves.
    fn arm_toast(&mut self, id: u64, seq: u64, after: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update(cx, |ws, cx| {
                if !ws.toasts.iter().any(|t| t.id == id && t.seq == seq) {
                    return;
                }
                if ws.toasts_hover {
                    ws.arm_toast(id, seq, Duration::from_secs(1), cx);
                } else {
                    ws.dismiss_toast(id, cx);
                }
            });
        })
        .detach();
    }

    /// Fade a toast out, then drop it.
    fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.toasts.iter_mut().find(|t| t.id == id && !t.leaving) else { return };
        t.leaving = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_FADE.duration + Duration::from_millis(40)).await;
            let _ = this.update(cx, |ws, cx| {
                ws.toasts.retain(|t| t.id != id);
                if ws.toasts.is_empty() {
                    ws.toasts_hover = false;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The toasts: raised pills like the terminal's tabs, the newest in front and older ones
    /// tucked behind it, peeking out above. Hovering fans them out into a column. Also returns
    /// how much height they take, so the SFTP transfer cards can sit above them.
    fn render_toasts(&self, window: &mut Window, cx: &mut Context<Self>) -> (Option<gpui::AnyElement>, f32) {
        if self.toasts.is_empty() {
            return (None, 0.0);
        }
        let t = cx.global::<QubitTheme>().clone();
        let fanned = self.toasts_hover;
        let scale = f32::from(window.rem_size()) / 16.0;
        let font = gpui::Font { weight: FontWeight::MEDIUM, ..gpui::font(FONT_SANS) };
        // Each pill's natural width: padding, badge, text, buttons and the gaps between.
        let width_of = |toast: &Toast, window: &mut Window| {
            let run = gpui::TextRun {
                len: toast.msg.len(),
                font: font.clone(),
                color: t.obsidian_ink,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(toast.msg.clone().into(), gpui::px(12.5 * scale), &[run], None);
            let text = f32::from(line.width) / scale;
            let action = toast.action.map_or(0.0, |a| {
                let run = gpui::TextRun { len: a.label().len(), font: font.clone(), color: t.obsidian_ink, background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(a.label().into(), gpui::px(12.0 * scale), &[run], None);
                (f32::from(line.width) / scale).ceil() + 20.0 + 10.0
            });
            9.0 + 20.0 + 10.0 + text.ceil() + 10.0 + action + if toast.copy.is_some() { 32.0 } else { 0.0 } + 22.0 + 7.0
        };
        let widths: Vec<f32> = self.toasts.iter().map(|toast| width_of(toast, window)).collect();
        // Newest first: its depth in the deck (0 = front) and, fanned out, its height off the bottom.
        let live: Vec<usize> = (0..self.toasts.len()).rev().filter(|&i| !self.toasts[i].leaving).collect();
        let front_w = live.first().map(|&i| widths[i]).unwrap_or(0.0);
        let slot = |i: usize| -> (f32, f32) {
            let newer = (i + 1..self.toasts.len()).filter(|&j| !self.toasts[j].leaving).count();
            (newer as f32, newer as f32 * TOAST_SLOT)
        };
        let stack_h = match (live.len(), fanned) {
            (0, _) => 0.0,
            (n, true) => n as f32 * TOAST_SLOT - 8.0,
            (n, false) => 36.0 + TOAST_PEEK * (n - 1).min(2) as f32,
        };
        let stack_target = stack_h;
        let stack_h = tween(("toast-stack-h", 0usize), stack_h, Transition::PANEL, window);
        let stack_w = widths.iter().copied().fold(0.0, f32::max);

        let mut pills = Vec::new();
        // Oldest first, so the newest paints on top.
        for (i, toast) in self.toasts.iter().enumerate() {
            let id = toast.id;
            let (depth, fan_y) = slot(i);
            let behind = !fanned && depth > 0.0;
            let (w, right, bottom, content, shown) = if fanned {
                (widths[i], 0.0, fan_y, 1.0, 1.0)
            } else {
                let inset = TOAST_INSET * depth;
                let w = if depth > 0.0 { (front_w - 2.0 * inset).max(60.0) } else { widths[i] };
                (w, if depth > 0.0 { inset } else { 0.0 }, TOAST_PEEK * depth, if behind { 0.0 } else { 1.0 }, if depth > 2.0 { 0.0 } else { 1.0 })
            };
            let w = tween(("toast-w", id as usize), w, Transition::PANEL, window);
            let right = tween(("toast-r", id as usize), right, Transition::PANEL, window);
            let bottom = tween(("toast-b", id as usize), bottom, Transition::PANEL, window);
            let content = tween(("toast-c", id as usize), content, Transition::PANEL, window);
            let shown = tween(("toast-s", id as usize), shown, Transition::PANEL, window);
            // Each layer back a shade darker, so the edges peeking out read as separate cards.
            let shade = tween(("toast-d", id as usize), if behind { 0.2 * depth.min(2.0) } else { 0.0 }, Transition::PANEL, window);
            let p = tween_from(("toast-in", id as usize), 0.0, if toast.leaving { 0.0 } else { 1.0 }, TOAST_FADE, window);

            let lower = toast.msg.to_ascii_lowercase();
            let is_err = toast.error || lower.contains("failed") || lower.contains("error");
            let is_warn = !is_err && lower.contains("warn");
            let (badge_bg, badge_icon, badge_fg) = if is_err {
                (t.err, "alert-triangle", t.obsidian)
            } else if is_warn {
                (t.amber, "alert-triangle", t.obsidian)
            } else {
                (t.obsidian_ink, "check", t.obsidian)
            };
            let round_btn = |name: String| {
                div()
                    .id(gpui::SharedString::from(name))
                    .size(px(22.0))
                    .rounded(px(999.0))
                    .bg(alpha(t.obsidian_ink, 0.10))
                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.18)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .cursor_pointer()
            };
            let row = div()
                .opacity(content)
                .pl(px(9.0))
                .pr(px(7.0))
                .py(px(7.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .size(px(20.0))
                        .rounded(px(999.0))
                        .bg(badge_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(qubit_icon(badge_icon, 12.0, badge_fg)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .font_family(FONT_SANS)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.5))
                        .text_color(t.obsidian_ink)
                        .child(toast.msg.clone()),
                )
                .when_some(toast.action, |d, action| {
                    d.child(
                        div()
                            .id(gpui::SharedString::from(format!("qubit-toast-act-{id}")))
                            .flex_shrink_0()
                            .h(px(22.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .rounded(px(999.0))
                            .bg(alpha(t.obsidian_ink, 0.16))
                            .hover(|s| s.bg(alpha(t.obsidian_ink, 0.24)))
                            .cursor_pointer()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.0))
                            .text_color(t.obsidian_ink)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dismiss_toast(id, cx);
                                match action {
                                    ToastAction::RetryCluster => this.refresh_cluster(cx),
                                }
                            }))
                            .child(action.label()),
                    )
                })
                // Copy what the toast names (a forward's address); a check once copied.
                .when_some(toast.copy.clone(), |d, copy| {
                    d.child(
                        round_btn(format!("qubit-toast-copy-{id}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                if let Some(t) = this.toasts.iter_mut().find(|t| t.id == id) {
                                    t.copied = true;
                                }
                                cx.notify();
                            }))
                            .child(qubit_icon(if toast.copied { "check" } else { "copy" }, 11.5, t.obsidian_ink)),
                    )
                })
                .child(
                    round_btn(format!("qubit-toast-close-{id}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.dismiss_toast(id, cx)))
                        .child(qubit_icon("x", 11.5, t.obsidian_ink)),
                );
            let pill = div()
                .id(gpui::SharedString::from(format!("qubit-toast-{id}")))
                .absolute()
                .right(px(right))
                // Rises into place on the way in, sinks a little on the way out.
                .bottom(px(bottom - 8.0 * (1.0 - p)))
                .w(px(w))
                .h(px(36.0))
                .overflow_hidden()
                .opacity(p * shown)
                .rounded(px(999.0))
                .flex()
                .justify_end()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(row)
                .when(shade > 0.001, |d| d.child(div().absolute().inset_0().rounded(px(999.0)).bg(alpha(gpui::black(), shade))));
            pills.push(crate::ssh::terminal::raised(pill, 1.0, 1.0, &t).into_any_element());
        }
        let stack = div()
            .id("qubit-toasts")
            .absolute()
            .bottom(px(18.0))
            .right(px(18.0))
            .w(px(stack_w))
            // Fanned out, the hover area is the whole fan at once rather than following it up, so
            // the pointer never falls out of it mid-animation. The pills don't block the pointer
            // themselves: the stack does, so it stays hovered over a pill and in the gaps between.
            .h(px(if fanned { stack_target.max(stack_h) } else { stack_h }.max(0.0)))
            .occlude()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.toasts_hover != *hovered {
                    this.toasts_hover = *hovered;
                    cx.notify();
                }
            }))
            .children(pills)
            .into_any_element();
        let lift = if stack_h > 0.5 { stack_h + 8.0 } else { 0.0 };
        (Some(stack), lift)
    }

    fn ssh_do(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut SshWorkspace, &mut Window, &mut Context<SshWorkspace>)) {
        if !self.ssh_mode {
            return;
        }
        self.ssh.update(cx, |s, cx| {
            if s.is_unlocked() {
                f(s, window, cx)
            }
        });
    }

    pub fn execute_palette_item(
        &mut self,
        item: PaletteItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        match item {
            PaletteItem::SwitchContext(idx, _, _) => self.switch_context(idx, cx),
            PaletteItem::SelectNamespace(ns) => {
                self.selected_namespace = ns;
                cx.notify();
            }
            PaletteItem::OpenKind(k) => self.select_kind(k, cx),
            PaletteItem::OpenResource(k, uid, _, _) => {
                self.active_kind = k;
                self.select_resource_by_uid(&uid, window, cx);
            }
            PaletteItem::PopoutResource(k, uid, name, _) => {
                match self.snapshot.rows(k).iter().find(|r| r.uid == uid).cloned() {
                    Some(row) => self.open_popout_panel(row, InspectorTab::Overview, window, cx),
                    None => self.show_toast(format!("Couldn't find {name}"), cx),
                }
            }
            PaletteItem::ToggleTheme => {
                let next = QubitTheme::of(cx).mode.toggled();
                qubit_ui::set_mode(cx, next);
            }
            PaletteItem::RefreshCluster => self.refresh_cluster(cx),
            PaletteItem::ToggleSidebar => {
                if !self.ssh_mode || self.ssh.read(cx).is_unlocked() {
                    self.sidebar_open = !self.sidebar_open;
                    cx.notify();
                }
            }
            PaletteItem::ToggleLiveWatch => {
                self.live_watch = !self.live_watch;
                cx.notify();
            }
            PaletteItem::SwitchMode(on) => {
                window.focus(&self.focus_handle, cx);
                self.set_ssh_mode(on, window, cx);
                return;
            }
            PaletteItem::CheckForUpdates => self.check_for_updates(true, cx),
            PaletteItem::ShowTour => self.open_tour(window, cx),
            PaletteItem::OpenSettings => {
                self.open_settings(Some(crate::settings::Page::General), window, cx);
                return;
            }
            PaletteItem::OpenAgents => self.agents_open(crate::agents::Tab::Access, cx),
            PaletteItem::OpenTerminal => self.kc_open_shell(window, cx),
            PaletteItem::Ssh(item) => {
                window.focus(&self.focus_handle, cx);
                if self.kube_only {
                    self.kube_only_toast(cx);
                    return;
                }
                self.set_ssh_mode(true, window, cx);
                self.ssh.update(cx, |s, cx| s.run_palette_item(item, window, cx));
                cx.notify();
                return;
            }
            PaletteItem::Kb(item) => self.kb_execute(item, cx),
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    // ---------- Key Action Handlers ----------

    fn on_open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(window, cx);
    }

    fn on_toggle_dock(&mut self, _: &ToggleDock, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ssh_mode {
            self.kc_toggle_dock(window, cx);
        }
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        // A popout panel is only the inspector: no sidebar to toggle.
        if self.popout.is_some() {
            return;
        }
        // The locked vault (sign in, unlock) has no sidebar, so there's nothing to toggle.
        if self.ssh_mode && !self.ssh.read(cx).is_unlocked() {
            return;
        }
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn on_refresh(&mut self, _: &RefreshCluster, _: &mut Window, cx: &mut Context<Self>) {
        if self.ssh_mode {
            self.ssh.update(cx, |s, cx| s.sync_now(true, cx));
            return;
        }
        self.refresh_cluster(cx);
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_theme(cx);
    }

    fn on_focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        if self.ssh_mode {
            self.ssh_do(window, cx, |s, window, cx| s.focus_filter(window, cx));
            return;
        }
        if self.selected_uid.is_some() && self.inspector_tab == InspectorTab::Logs {
            self.log_search_open = true;
            window.focus(&self.log_filter_input.read(cx).focus_handle(cx), cx);
            cx.notify();
            return;
        }
        if self.active_kind == ResourceKind::Overview {
            self.active_kind = ResourceKind::Pods;
        }
        window.focus(&self.filter_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn on_copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = active_selected_text(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
            self.show_toast("Copied selection".into(), cx);
        }
    }

    fn on_select_all_text(&mut self, _: &SelectAllText, window: &mut Window, cx: &mut Context<Self>) {
        if select_all_active_text(cx) {
            window.refresh();
        }
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = ((self.zoom + 0.1) * 10.0).round() / 10.0;
        self.zoom = self.zoom.clamp(0.7, 1.6);
        self.show_toast_keyed("zoom", format!("Zoom {}%", (self.zoom * 100.0).round() as i32), cx);
        self.remember_zoom(cx);
        cx.notify();
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = ((self.zoom - 0.1) * 10.0).round() / 10.0;
        self.zoom = self.zoom.clamp(0.7, 1.6);
        self.show_toast_keyed("zoom", format!("Zoom {}%", (self.zoom * 100.0).round() as i32), cx);
        self.remember_zoom(cx);
        cx.notify();
    }

    fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        self.show_toast_keyed("zoom", "Zoom 100%".into(), cx);
        self.remember_zoom(cx);
        cx.notify();
    }

    fn on_escape(&mut self, _: &EscapeAll, window: &mut Window, cx: &mut Context<Self>) {
        if self.ssh_mode && !self.palette_open {
            let handled = self.ssh.update(cx, |s, cx| s.escape(window, cx));
            if !handled && active_selected_text(cx).is_some() {
                clear_active_selection(cx);
            }
            cx.notify();
            return;
        }
        if self.kc_escape(cx) {
            return;
        }
        if self.palette_open {
            self.palette_open = false;
        } else if self.ka.modal.is_some() {
            if !self.ka.modal_busy {
                self.ka_close_modal(window, cx);
            }
        } else if self.popover != ActivePopover::None {
            self.popover = ActivePopover::None;
        } else if self.log_search_open {
            self.log_search_open = false;
            self.log_filter_query.clear();
            self.log_filter_input.update(cx, |i, cx| i.clear(cx));
            window.focus(&self.focus_handle, cx);
        } else if !self.selected_uids.is_empty() {
            self.selected_uids.clear();
            self.selection_anchor = None;
        } else if active_selected_text(cx).is_some() {
            clear_active_selection(cx);
        } else if self.selected_uid.is_some() {
            self.close_panel(window, cx);
        }
        cx.notify();
    }

    fn on_nav_up(&mut self, _: &NavUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette_open && self.ka.modal.is_some() {
            return;
        }
        if self.palette_open {
            self.palette_idx = self.palette_idx.saturating_sub(1);
            cx.notify();
            return;
        }
        if self.ssh_mode {
            self.ssh_do(window, cx, |s, _, cx| s.nav(-1, cx));
            return;
        }
        self.ensure_table_cache();
        let vis = &self.table_cache.visible_row_indices;
        if vis.is_empty() {
            return;
        }
        let all_rows = self.snapshot.rows(self.active_kind);
        let cur = self
            .selected_uid
            .as_deref()
            .and_then(|u| vis.iter().position(|&idx| all_rows[idx].uid == u))
            .unwrap_or(0);
        let next = cur.saturating_sub(1);
        if let Some(&idx) = vis.get(next) {
            let uid = all_rows[idx].uid.clone();
            self.select_resource_by_uid(&uid, window, cx);
        }
    }

    fn on_nav_down(&mut self, _: &NavDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette_open && self.ka.modal.is_some() {
            return;
        }
        if self.palette_open {
            let max = self.palette_matches(cx).len().saturating_sub(1);
            self.palette_idx = (self.palette_idx + 1).min(max);
            cx.notify();
            return;
        }
        if self.ssh_mode {
            self.ssh_do(window, cx, |s, _, cx| s.nav(1, cx));
            return;
        }
        self.ensure_table_cache();
        let vis = &self.table_cache.visible_row_indices;
        if vis.is_empty() {
            return;
        }
        let all_rows = self.snapshot.rows(self.active_kind);
        let cur = self
            .selected_uid
            .as_deref()
            .and_then(|u| vis.iter().position(|&idx| all_rows[idx].uid == u))
            .map(|i| (i + 1).min(vis.len() - 1))
            .unwrap_or(0);
        if let Some(&idx) = vis.get(cur) {
            let uid = all_rows[idx].uid.clone();
            self.select_resource_by_uid(&uid, window, cx);
        }
    }

    fn on_nav_confirm(&mut self, _: &NavConfirm, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette_open && self.ka.modal.is_some() {
            self.ka_modal_submit(window, cx);
            return;
        }
        if self.palette_open {
            let items = self.palette_matches(cx);
            if let Some(item) = items.get(self.palette_idx).cloned() {
                self.execute_palette_item(item, window, cx);
            }
            return;
        }
        if self.ssh_mode {
            self.ssh_do(window, cx, |s, window, cx| s.confirm_selection(window, cx));
        }
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Phone width, in layout units (zoom scales those).
/// A popover's left edge and width (in `spx`) moved and narrowed to stay 8 inside the window, so a
/// menu placed for the desktop layout doesn't run off a phone's edge.
pub(crate) fn fit_x(window: &Window, left: f32, w: f32) -> (f32, f32) {
    let vw = f32::from(window.viewport_size().width) / (f32::from(window.rem_size()) / 16.0);
    let w = w.min(vw - 16.0).max(0.0);
    (left.min(vw - w - 8.0).max(8.0), w)
}

fn is_narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) / (f32::from(window.rem_size()) / 16.0) < 720.0
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_table_cache();
        self.kc_prepare(window, cx);
        if self.popout.is_some() {
            self.popout_apply_pending(window, cx);
        }
        let anim_zoom = tween("app-zoom", self.zoom, Transition::MICRO, window);
        window.set_rem_size(gpui::px(16.0 * anim_zoom));

        let t = QubitTheme::of(cx);
        let narrow = is_narrow(window);
        // Narrowed to a phone's width (or opened on one): the sidebar gets out of the way.
        if narrow && !self.narrow {
            self.sidebar_open = false;
        }
        self.narrow = narrow;
        let selected_row = self.selected_resource().cloned();
        if let Some(ref row) = selected_row {
            self.last_inspected_row = Some(row.clone());
            if !self.ssh_mode && self.inspector_tab == InspectorTab::Overview {
                self.ensure_pod_usage(row, cx);
            }
        }
        let ssh_mode = self.ssh_mode;
        let ssh_unlocked = self.ssh.read(cx).is_unlocked();
        if ssh_mode {
            self.ssh.update(cx, |s, cx| s.demo_stage_in_window(window, cx));
        }
        let sidebar_p = tween(
            "sidebar-slide",
            if self.sidebar_open && (!ssh_mode || ssh_unlocked) { 1.0 } else { 0.0 },
            Transition::PANEL,
            window,
        );
        // A popout panel shows its seed row from the first frame, before its snapshot lands.
        let popout_seed_shown =
            self.popout.is_some() && !self.popout_resolved && self.popout_seed.is_some();
        let inspector_p = tween(
            "inspector-slide",
            if (selected_row.is_some() || popout_seed_shown) && !ssh_mode { 1.0 } else { 0.0 },
            Transition::PANEL,
            window,
        );
        if (selected_row.is_none() || ssh_mode) && inspector_p <= 0.005 && self.popout.is_none() {
            self.last_inspected_row = None;
        }
        let inspector_row = if inspector_p > 0.005 {
            selected_row.as_ref().filter(|_| !ssh_mode).or(self.last_inspected_row.as_ref())
        } else {
            None
        };
        let (toasts, toast_lift) = self.render_toasts(window, cx);
        let main_tab_op = tween_from(
            ("main-tab-op", self.active_kind as usize),
            0.0,
            1.0,
            Transition::MICRO,
            window,
        );
        // Mode switch: the new mode settles in (fade, small rise, motion blur on its header).
        let mode_p = tween_from(
            ("mode-in", self.mode_gen),
            if self.mode_gen == 0 { 1.0 } else { 0.0 },
            1.0,
            Transition::ms(260, qubit_ui::Ease::SWIFT),
            window,
        );
        let activity = self.ssh.read(cx).activity.clone();
        let activity_m = activity.clone();
        let dragging = self.dragging_divider;
        let sidebar_w = self.sidebar_width;
        let inspector_w = self.inspector_width;
        // On a phone the inspector covers the content rather than squeezing in beside it; a
        // popout panel is nothing but the inspector, so it always covers.
        let (inspector_row, inspector_over) = if narrow || self.popout.is_some() {
            (None, inspector_row)
        } else {
            (inspector_row, None)
        };
        // The panel's resource is gone (deleted, or never landed): say so instead of the seed.
        let popout_gone = self.popout.is_some() && self.popout_resolved && self.popout_row().is_none();
        let inspector_over = if popout_gone { None } else { inspector_over };

        qubit_root(cx)
            .relative()
            .flex()
            .flex_col()
            .key_context(if ssh_mode { "QubitWorkspace ssh_mode" } else { "QubitWorkspace" })
            .track_focus(&self.focus_handle)
            .capture_key_down(move |_, _, _| activity.set(web_time::Instant::now()))
            .on_key_down(cx.listener(Self::kc_on_key_down))
            .capture_any_mouse_down(move |_, _, _| activity_m.set(web_time::Instant::now()))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some(div) = this.dragging_divider else {
                    return;
                };
                let dx = (f32::from(ev.position.x) - this.drag_start_x) / this.zoom;
                match div {
                    PaneDivider::Sidebar => {
                        this.sidebar_width = (this.drag_start_width + dx).clamp(170.0, 420.0);
                    }
                    PaneDivider::Inspector => {
                        this.inspector_width = (this.drag_start_width - dx).clamp(320.0, 900.0);
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let mut changed = false;
                    if this.dragging_divider.is_some() {
                        this.dragging_divider = None;
                        changed = true;
                    }
                    if this.row_drag_active {
                        this.row_drag_active = false;
                        this.row_drag_moved = false;
                        this.row_drag_anchor = None;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let mut changed = false;
                    if this.dragging_divider.is_some() {
                        this.dragging_divider = None;
                        changed = true;
                    }
                    if this.row_drag_active {
                        this.row_drag_active = false;
                        this.row_drag_moved = false;
                        this.row_drag_anchor = None;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_dock))
            .on_action(cx.listener(|this, _: &DockNewTab, window, cx| {
                if !this.ssh_mode {
                    this.kc_open_shell(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DockCloseTab, window, cx| {
                if !this.ssh_mode {
                    this.kc_close_active_run(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DockNextTab, window, cx| this.kc_cycle_run(1, window, cx)))
            .on_action(cx.listener(|this, _: &DockPrevTab, window, cx| this.kc_cycle_run(-1, window, cx)))
            .on_action(cx.listener(|this, _: &DockTab1, w, cx| this.kc_select_run(0, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab2, w, cx| this.kc_select_run(1, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab3, w, cx| this.kc_select_run(2, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab4, w, cx| this.kc_select_run(3, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab5, w, cx| this.kc_select_run(4, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab6, w, cx| this.kc_select_run(5, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab7, w, cx| this.kc_select_run(6, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab8, w, cx| this.kc_select_run(7, w, cx)))
            .on_action(cx.listener(|this, _: &DockTab9, w, cx| this.kc_select_run(8, w, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(None, window, cx)))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_focus_filter))
            .on_action(cx.listener(Self::on_copy_selection))
            .on_action(cx.listener(Self::on_select_all_text))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_nav_up))
            .on_action(cx.listener(Self::on_nav_down))
            .on_action(cx.listener(Self::on_nav_confirm))
            .on_key_down(cx.listener(Self::kb_on_key_down))
            .on_action(cx.listener(|this, _: &JumpOverview, _, cx| {
                this.select_kind(ResourceKind::Overview, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpPods, _, cx| {
                this.select_kind(ResourceKind::Pods, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpDeployments, _, cx| {
                this.select_kind(ResourceKind::Deployments, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpNodes, _, cx| {
                this.select_kind(ResourceKind::Nodes, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpServices, _, cx| {
                this.select_kind(ResourceKind::Services, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpEvents, _, cx| {
                this.select_kind(ResourceKind::Events, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleMode, window, cx| {
                let on = !this.ssh_mode;
                this.set_ssh_mode(on, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SshNewConnection, window, cx| {
                this.ssh_do(window, cx, |s, window, cx| s.open_host_picker(window, cx));
            }))
            .on_action(cx.listener(|this, _: &SshCloseTab, window, cx| {
                this.ssh_do(window, cx, |s, window, cx| {
                    match s.view {
                        crate::ssh::SshView::Terminal => s.close_active_tab(window, cx),
                        crate::ssh::SshView::Sftp => s.sftp_close_active_file(window, cx),
                        _ => {}
                    }
                });
            }))
            .on_action(cx.listener(|this, _: &SshNextTab, window, cx| {
                this.ssh_do(window, cx, |s, window, cx| s.cycle_tab(1, window, cx));
            }))
            .on_action(cx.listener(|this, _: &SshPrevTab, window, cx| {
                this.ssh_do(window, cx, |s, window, cx| s.cycle_tab(-1, window, cx));
            }))
            .on_action(cx.listener(|this, _: &SshNewHost, window, cx| {
                this.ssh_do(window, cx, |s, window, cx| {
                    s.set_view(crate::ssh::SshView::Hosts, window, cx);
                    s.new_host(window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &SshLock, window, cx| {
                this.ssh_do(window, cx, |s, _, cx| s.lock(cx));
            }))
            .on_action(cx.listener(|this, _: &SshTab1, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(0, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab2, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(1, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab3, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(2, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab4, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(3, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab5, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(4, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab6, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(5, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab7, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(6, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab8, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(7, w, cx))))
            .on_action(cx.listener(|this, _: &SshTab9, w, cx| this.ssh_do(w, cx, |s, w, cx| s.select_tab_index(8, w, cx))))
            // Floating Top Header (a popout panel has none: the inspector is the window)
            .when(self.popout.is_none(), |d| d.child(self.render_topbar(window, cx)))
            // Main Bento Grid Body (resizable panes framed by draggable gutter handles)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(t.pane_gap)
                    .pb(t.pane_gap)
                    .flex()
                    // Smoothly animated & drag-resizable Left Bento Sidebar Rail
                    .when(sidebar_p > 0.005 && !narrow, |d| {
                        let is_active = dragging == Some(PaneDivider::Sidebar);
                        let handle_col = if is_active { t.accent } else { t.rule_strong };
                        d.child(
                            div()
                                .w(px(sidebar_w * sidebar_p))
                                .h_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .opacity(sidebar_p.powf(0.75))
                                .child(if ssh_mode {
                                    self.ssh
                                        .update(cx, |s, cx| s.render_sidebar(window, cx).into_any_element())
                                } else {
                                    self.render_sidebar(window, cx).into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .id("resize-sidebar-handle")
                                .w(px(8.0 * sidebar_p))
                                .h_full()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_col_resize()
                                .group("sb-resizer")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                        if ev.click_count >= 2 {
                                            this.sidebar_width = 236.0;
                                            this.dragging_divider = None;
                                        } else {
                                            this.dragging_divider = Some(PaneDivider::Sidebar);
                                            this.drag_start_x = f32::from(ev.position.x);
                                            this.drag_start_width = this.sidebar_width;
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(2.5))
                                        .h(px(44.0))
                                        .rounded(px(999.0))
                                        .bg(if is_active {
                                            handle_col
                                        } else {
                                            alpha(t.ink, 0.0)
                                        })
                                        .group_hover("sb-resizer", move |s| s.bg(handle_col)),
                                ),
                        )
                    })
                    // Center Bento Main Canvas (Overview OR Virtualized Resource Table)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .opacity(if ssh_mode { 1.0 } else { main_tab_op } * (0.3 + 0.7 * mode_p))
                            .pt(px((1.0 - mode_p) * 6.0))
                            .child(if ssh_mode {
                                self.ssh.clone().into_any_element()
                            } else if self.popout.is_some() {
                                // A panel is only the inspector (overlaid above); no table.
                                div().into_any_element()
                            } else if self.active_kind == ResourceKind::Overview {
                                self.render_overview(window, cx).into_any_element()
                            } else if self.active_kind == ResourceKind::ArgoApps {
                                self.render_argo(window, cx).into_any_element()
                            } else if self.active_kind == ResourceKind::PortForwards {
                                self.render_port_forwards(window, cx)
                            } else if self.active_kind.is_tool_view() {
                                self.render_kb_view(window, cx)
                            } else if self.active_kind == ResourceKind::Forwards {
                                self.render_forwards(window, cx).into_any_element()
                            } else {
                                self.render_resource_table(window, cx).into_any_element()
                            }),
                    )
                    // Smoothly animated & drag-resizable Right Bento Inspector Pane (slides cleanly in AND out!)
                    .when_some(inspector_row, |d, row| {
                        let is_active = dragging == Some(PaneDivider::Inspector);
                        let handle_col = if is_active { t.accent } else { t.rule_strong };
                        d.child(
                            div()
                                .id("resize-inspector-handle")
                                .w(px(8.0 * inspector_p))
                                .h_full()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_col_resize()
                                .group("insp-resizer")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                        if ev.click_count >= 2 {
                                            this.inspector_width = 520.0;
                                            this.dragging_divider = None;
                                        } else {
                                            this.dragging_divider = Some(PaneDivider::Inspector);
                                            this.drag_start_x = f32::from(ev.position.x);
                                            this.drag_start_width = this.inspector_width;
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(2.5))
                                        .h(px(44.0))
                                        .rounded(px(999.0))
                                        .bg(if is_active {
                                            handle_col
                                        } else {
                                            alpha(t.ink, 0.0)
                                        })
                                        .group_hover("insp-resizer", move |s| s.bg(handle_col)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(inspector_w * inspector_p))
                                .h_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .opacity(inspector_p.powf(0.75))
                                .child(
                                    div()
                                        .w(px(inspector_w))
                                        .h_full()
                                        .flex_shrink_0()
                                        .child(self.render_inspector(row, window, cx)),
                                ),
                        )
                    })
                    .when_some(inspector_over, |d, row| {
                        d.child(
                            div()
                                .id("inspector-over")
                                .absolute()
                                .top_0()
                                .bottom(t.pane_gap)
                                .left(t.pane_gap)
                                .right(t.pane_gap)
                                .occlude()
                                .opacity(inspector_p.powf(0.75))
                                .mt(px((1.0 - inspector_p) * 24.0))
                                .child(self.render_inspector(row, window, cx)),
                        )
                    })
                    .when(popout_gone, |d| {
                        d.child(
                            div()
                                .id("popout-gone")
                                .absolute()
                                .top_0()
                                .bottom(t.pane_gap)
                                .left(t.pane_gap)
                                .right(t.pane_gap)
                                .occlude()
                                .child(self.render_popout_gone(window, cx)),
                        )
                    })
                    .when(narrow && sidebar_p > 0.005, |d| {
                        d.child(
                            div()
                                .id("sidebar-scrim")
                                .absolute()
                                .inset_0()
                                .bg(gpui::black().opacity(0.32 * sidebar_p))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.sidebar_open = false;
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("sidebar-over")
                                .absolute()
                                .top_0()
                                .bottom(t.pane_gap)
                                .left(t.pane_gap)
                                .ml(px(-(1.0 - sidebar_p) * 280.0))
                                .w(px(sidebar_w.min(280.0)))
                                .occlude()
                                .child(if ssh_mode {
                                    self.ssh
                                        .update(cx, |s, cx| s.render_sidebar(window, cx).into_any_element())
                                } else {
                                    self.render_sidebar(window, cx).into_any_element()
                                }),
                        )
                    }),
            )
            // Plugin runs (terminals and captured output)
            .when(!ssh_mode, |d| d.child(self.kc_render_dock(window, cx)))
            // A touch only becomes a click when the finger lifts, and GPUI draws no hover or
            // active style for touch, so nothing would mark what's under the finger. Keep where
            // it went down (rows draw themselves pressed there, see `press_fill`) until it lifts
            // or turns into a scroll.
            .child(gpui::canvas(
                |_, _, _| (),
                |_, _, window, _| {
                    window.on_mouse_event(|e: &gpui::TouchDragEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Capture && e.phase == gpui::TouchPhase::Started {
                            qubit_ui::set_touch_press(Some(e.start_position));
                            window.refresh();
                            // A drag that becomes neither a tap nor a scroll sends nothing at the
                            // end; the press runs out (`touch_press`), so draw once it has.
                            let handle = window.window_handle();
                            cx.spawn(async move |cx| {
                                cx.background_executor().timer(qubit_ui::TOUCH_PRESS_FOR + std::time::Duration::from_millis(20)).await;
                                handle.update(cx, |_, window, _| window.refresh()).ok();
                            })
                            .detach();
                        }
                    });
                    let release = |window: &mut Window| {
                        if qubit_ui::touch_press().is_some() {
                            qubit_ui::set_touch_press(None);
                            window.refresh();
                        }
                    };
                    window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, window, _| {
                        if phase == gpui::DispatchPhase::Capture {
                            release(window);
                        }
                    });
                    window.on_mouse_event(move |_: &gpui::ScrollEvent, phase, window, _| {
                        if phase == gpui::DispatchPhase::Capture {
                            release(window);
                        }
                    });
                    window.on_mouse_event(move |e: &gpui::LongPressEvent, phase, window, _| {
                        if phase == gpui::DispatchPhase::Capture && e.phase != gpui::TouchPhase::Started {
                            release(window);
                        }
                    });
                },
            ).absolute().size_0())
            // Dropdown Popovers (Context & Namespace pickers)
            .child(self.render_popovers(window, cx))
            .child(self.kc_render_overlays(window, cx))
            // SSH sheets, host-key trust, prompts, context menus
            .when(ssh_mode, |d| {
                d.child(self.ssh.update(cx, |s, cx| s.render_overlays(window, cx)))
            })
            // Kubernetes action sheets (port forward, delete, drain…)
            .when(!ssh_mode, |d| d.child(self.render_ka_overlays(window, cx)))
            // Command Palette Modal (`⌘K`)
            .child(self.render_palette(window, cx))
            // The welcome tour, a modal over everything else
            .when_some(self.tour, |d, tour| d.child(self.render_tour(tour, window, cx)))
            .when(self.settings.open, |d| d.child(self.render_settings(window, cx)))
            .children(self.render_agents_layer(window, cx))
            // SFTP transfer cards, bottom right, above the toast while it shows
            .child(self.ssh.update(cx, |s, cx| s.render_transfers(toast_lift, window, cx)))
            .children(toasts)
            // Linux without server decorations: the frame's resize edges, above everything.
            .children(crate::views::topbar::linux_resize_handles(window))
            .into_any_element()
    }
}

/// One toast in the bottom-right stack.
struct Toast {
    id: u64,
    /// Bumped when the toast is refreshed in place, so an older timer leaves it alone.
    seq: u64,
    msg: String,
    /// What its copy button copies (a forward's address).
    copy: Option<String>,
    copied: bool,
    key: Option<&'static str>,
    /// Fading out; dropped once the fade ends.
    leaving: bool,
    /// Something went wrong: the red badge.
    error: bool,
    /// A button that acts on what the toast says (Retry).
    action: Option<ToastAction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastAction {
    RetryCluster,
}

impl ToastAction {
    fn label(self) -> &'static str {
        match self {
            ToastAction::RetryCluster => "Retry",
        }
    }
}

const TOAST_MAX: usize = 4;
pub(crate) const CLUSTER_ERROR_TOAST: &str = "cluster-error";
const TOAST_LIFE: Duration = Duration::from_secs(5);
const TOAST_FADE: Transition = Transition::ms(200, qubit_ui::Ease::OUT);
/// A toast's height (36) and the gap above it, fanned out.
const TOAST_SLOT: f32 = 44.0;
/// How much of each toast behind the front one shows above it, and how much narrower each
/// layer back is on either side.
const TOAST_PEEK: f32 = 8.0;
const TOAST_INSET: f32 = 9.0;

#[allow(dead_code)]
fn _assert_send<T: Send + Sync>() {}
#[allow(dead_code)]
fn _check_arc() {
    _assert_send::<Arc<ClusterSnapshot>>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployment_group_strips_replicaset_pod_template_hash() {
        let snap = demo_snapshot();
        let pods = snap.rows(ResourceKind::Pods);

        let api_pod = pods
            .iter()
            .find(|p| p.name.starts_with("api-gateway-"))
            .expect("api-gateway pod");
        assert_eq!(
            deployment_group_for(api_pod),
            ("api-gateway".to_string(), Some("Deployment"))
        );

        let sts_pod = pods
            .iter()
            .find(|p| p.name == "postgres-primary-0")
            .expect("postgres pod");
        assert_eq!(
            deployment_group_for(sts_pod),
            ("postgres-primary".to_string(), Some("StatefulSet"))
        );

        let ds_pod = pods
            .iter()
            .find(|p| p.name.starts_with("ingress-nginx-controller-"))
            .expect("ingress ds pod");
        assert_eq!(
            deployment_group_for(ds_pod),
            ("ingress-nginx-controller".to_string(), Some("DaemonSet"))
        );
    }

    #[test]
    fn group_by_options_cover_pods_and_cluster_scoped() {
        let pod_opts = GroupBy::available_for(ResourceKind::Pods);
        assert!(pod_opts.contains(&GroupBy::None));
        assert!(pod_opts.contains(&GroupBy::Deployment));
        assert!(pod_opts.contains(&GroupBy::Namespace));
        assert!(pod_opts.contains(&GroupBy::Status));
        assert!(pod_opts.iter().any(|g| g.label() == "Node"));
        assert!(!pod_opts.iter().any(|g| g.label() == "Usage"));

        let node_opts = GroupBy::available_for(ResourceKind::Nodes);
        assert!(!node_opts.contains(&GroupBy::Namespace));
        assert!(!node_opts.contains(&GroupBy::Deployment));
        assert!(node_opts.contains(&GroupBy::Status));
        assert!(node_opts.iter().any(|g| g.label() == "Roles"));
    }

    #[test]
    fn popout_spec_roundtrips_through_its_encoding() {
        let pod = PopoutSpec {
            kind: ResourceKind::Pods,
            tab: InspectorTab::Logs,
            context: "prod-eu".into(),
            namespace: Some("production".into()),
            name: "api-gateway-7d9f4c8b6-xk2lp".into(),
            uid: "9f3c1e".into(),
        };
        assert_eq!(PopoutSpec::parse(&pod.encode()), Some(pod.clone()));
        assert_eq!(pod.title(), "api-gateway-7d9f4c8b6-xk2lp · Pods");

        let node = PopoutSpec {
            kind: ResourceKind::Nodes,
            tab: InspectorTab::Yaml,
            context: "prod-eu".into(),
            namespace: None,
            name: "ip-10-78-132-156".into(),
            uid: String::new(),
        };
        assert_eq!(PopoutSpec::parse(&node.encode()), Some(node));

        let helm = PopoutSpec {
            kind: ResourceKind::HelmReleases,
            tab: InspectorTab::Release,
            context: "c".into(),
            namespace: Some("ns".into()),
            name: "app".into(),
            uid: "u".into(),
        };
        assert_eq!(PopoutSpec::parse(&helm.encode()), Some(helm));
    }

    #[test]
    fn popout_spec_rejects_garbage() {
        assert_eq!(PopoutSpec::parse(""), None);
        assert_eq!(PopoutSpec::parse("v2|pods|logs|c|ns|n|u"), None);
        assert_eq!(PopoutSpec::parse("v1|widgets|logs|c|ns|n|u"), None);
        assert_eq!(PopoutSpec::parse("v1|pods|logs|c|ns"), None);
        assert_eq!(PopoutSpec::parse("v1|pods|logs||ns|n|u"), None);
        // An unknown tab falls back to Overview rather than failing the link.
        let spec = PopoutSpec::parse("v1|pods|bogus|c|ns|n|u").unwrap();
        assert_eq!(spec.tab, InspectorTab::Overview);
    }

    #[test]
    fn popout_key_names_the_panel() {
        let a = PopoutSpec {
            kind: ResourceKind::Pods,
            tab: InspectorTab::Overview,
            context: "c".into(),
            namespace: Some("ns".into()),
            name: "p".into(),
            uid: "u1".into(),
        };
        let mut b = a.clone();
        b.uid = "u2".into();
        b.tab = InspectorTab::Logs;
        assert_eq!(a.key(), b.key(), "same panel, different tab/uid: one window");
        let mut c = a.clone();
        c.name = "q".into();
        assert_ne!(a.key(), c.key());
    }

    #[test]
    fn launch_mode_kubernetes_only_wins_over_ssh() {
        use crate::settings::{AppSettings, LaunchMode};
        let mut prefs = AppSettings::default();
        prefs.launch_mode = LaunchMode::Ssh;
        assert!(Workspace::launch_in_ssh(&prefs));
        prefs.kube_only = true;
        assert!(!Workspace::launch_in_ssh(&prefs));
        prefs.launch_mode = LaunchMode::Last;
        prefs.last_ssh = true;
        assert!(!Workspace::launch_in_ssh(&prefs));
    }

    #[test]
    fn formats_large_counts_with_commas() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(13_412), "13,412");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }
}
