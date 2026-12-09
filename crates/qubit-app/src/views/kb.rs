//! k9s parity glue (agent KB): API discovery and generic tables for any kind, k9s-style command
//! entry in ⌘K (`:po`, `ns shop`, `ctx kind-dev`, user aliases), the Describe tab, table filter
//! badges, and the state behind the API Resources, Xray, Checks and Permissions views.
//!
//! All of it hangs off one field, `Workspace::kb`, plus small hook calls in the shared files.

use crate::ssh::widgets::{self, Tone};
use crate::workspace::{InspectorTab, PaletteItem, SortColumn, Workspace, tokio_rt};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, KeyDownEvent, ScrollStrategy,
    SharedString, Subscription, Window, div, prelude::*,
};
use qubit_kube::checks::Report;
use qubit_kube::discovery::{self, ApiKind, KindRef};
use qubit_kube::filter::{FilterMode, TableFilter};
use qubit_kube::rbac::{AccessQuery, Subject};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    FONT_MONO, InputChanged, InputSubmitted, QubitInput, QubitTheme, alpha, qubit_icon,
    qubit_obsidian_pane, qubit_obsidian_pill, selectable_text, spx as px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

/// Which list the Permissions view shows on its left.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PermMode {
    Subjects,
    Roles,
}

/// What the Permissions view has open.
#[derive(Clone, Debug, PartialEq)]
pub enum PermTarget {
    /// The current kubeconfig user (can-i only).
    You,
    Subject(Subject),
    /// `(Role | ClusterRole, name, namespace)`.
    Role(String, String, Option<String>),
}

/// A can-i answer: local evaluation from the bindings, plus the API server's when it's live.
#[derive(Clone, Debug)]
pub struct CanI {
    pub query: AccessQuery,
    /// `Some((binding, role))` when a local rule allows it.
    pub local: Option<(String, String)>,
    pub server: Option<Result<(bool, String), String>>,
    pub checking: bool,
}

/// Cache keys: (snapshot generation, root kind, namespace) and (snapshot generation, namespace, PDBs loaded).
pub(crate) type XrayKey = (u64, ResourceKind, Option<String>);
/// The tree's key plus the filter text and the collapsed set's generation.
pub(crate) type XrayFlatKey = (u64, ResourceKind, Option<String>, String, u64);
pub(crate) type ChecksKey = (u64, Option<String>, bool);
/// The report's key plus the severity floor and the filter text.
pub(crate) type ChecksFlatKey = (ChecksKey, qubit_kube::checks::Severity, String);

pub struct KbState {
    // Discovery
    pub kinds: Vec<ApiKind>,
    pub warnings: Vec<String>,
    pub discovering: bool,
    discovering_ctx: String,
    pub discovered_for: Option<String>,
    pub discovery_error: Option<String>,
    pub aliases: BTreeMap<String, String>,
    /// A command word to open once discovery finishes (`QUBIT_VIEW=api:pdb`, ⌘K before discovery).
    pending_open: Option<String>,
    discovery_gen: u64,

    // Generic table (`ResourceKind::Dynamic`)
    pub active: Option<ApiKind>,
    pub columns: Vec<(&'static str, f32)>,
    pub listing: bool,
    list_gen: u64,
    /// Last listing of the active kind; put back when a cluster fetch replaces the snapshot.
    rows: Vec<ResourceRow>,

    /// The kind whose row the inspector shows while a tool view (Xray, Checks, Permissions) is open.
    pub inspect_kind: Option<ResourceKind>,

    // Xray
    pub xray_root: ResourceKind,
    pub xray_collapsed: HashSet<String>,
    pub(crate) xray_cache: RefCell<Option<(XrayKey, Rc<Vec<qubit_kube::xray::XrayNode>>)>>,
    /// Bumped whenever `xray_collapsed` changes, so the flattened rows know to rebuild.
    pub(crate) xray_collapsed_gen: u64,
    pub(crate) xray_flat: RefCell<Option<(XrayFlatKey, Rc<super::xray::XrayFlat>)>>,
    pub(crate) xray_list: gpui::ListState,

    // Checks
    pub checks_min: qubit_kube::checks::Severity,
    pub pdbs: Option<(String, Vec<Value>)>,
    pdbs_loading: bool,
    pub(crate) checks_cache: RefCell<Option<(ChecksKey, Rc<Report>)>>,
    pub(crate) checks_flat: RefCell<Option<(ChecksFlatKey, Rc<super::checks::ChecksFlat>)>>,
    pub(crate) checks_list: gpui::ListState,

    // Permissions
    pub perm_mode: PermMode,
    pub perm: Option<PermTarget>,
    pub cani_input: Entity<QubitInput>,
    pub cani_query: String,
    pub cani: Option<CanI>,
    cani_gen: u64,
    _subs: Vec<Subscription>,
}

impl KbState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let cani_input = cx.new(|cx| QubitInput::new("get pods -n default", window, cx).bare());
        let subs = vec![
            cx.subscribe(
                &cani_input,
                |this: &mut Workspace, _, ev: &InputChanged, cx| {
                    this.kb.cani_query = ev.0.clone();
                    cx.notify();
                },
            ),
            cx.subscribe(
                &cani_input,
                |this: &mut Workspace, _, _: &InputSubmitted, cx| {
                    this.kb_run_can_i(cx);
                },
            ),
        ];
        Self {
            kinds: Vec::new(),
            warnings: Vec::new(),
            discovering: false,
            discovering_ctx: String::new(),
            discovered_for: None,
            discovery_error: None,
            aliases: BTreeMap::new(),
            pending_open: None,
            discovery_gen: 0,
            active: None,
            columns: Vec::new(),
            listing: false,
            list_gen: 0,
            rows: Vec::new(),
            inspect_kind: None,
            xray_root: ResourceKind::Deployments,
            xray_collapsed: HashSet::new(),
            xray_cache: RefCell::new(None),
            xray_collapsed_gen: 0,
            xray_flat: RefCell::new(None),
            xray_list: gpui::ListState::new(0, gpui::ListAlignment::Top, gpui::px(800.0)),
            checks_min: qubit_kube::checks::Severity::Info,
            pdbs: None,
            pdbs_loading: false,
            checks_cache: RefCell::new(None),
            checks_flat: RefCell::new(None),
            checks_list: gpui::ListState::new(0, gpui::ListAlignment::Top, gpui::px(800.0)),
            perm_mode: PermMode::Subjects,
            perm: None,
            cani_input,
            cani_query: String::new(),
            cani: None,
            cani_gen: 0,
            _subs: subs,
        }
    }
}

/// Column names of generic tables live as long as the app (the table keys columns by `&'static str`).
fn intern(s: &str) -> &'static str {
    static POOL: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut pool = POOL
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(x) = pool.get(s) {
        return x;
    }
    let leaked: &'static str = Box::leak(s.to_string().into_boxed_str());
    pool.insert(leaked);
    leaked
}

/// `PodDisruptionBudget` → `PodDisruptionBudgets`, `Ingress` → `Ingresses`, `Policy` → `Policies`.
pub fn plural_title(kind: &str) -> String {
    let lower = kind.to_ascii_lowercase();
    if lower.ends_with("ss")
        || lower.ends_with('x')
        || lower.ends_with("ch")
        || lower.ends_with("sh")
    {
        format!("{kind}es")
    } else if lower.ends_with('y')
        && !lower.ends_with("ay")
        && !lower.ends_with("ey")
        && !lower.ends_with("oy")
    {
        format!("{}ies", &kind[..kind.len() - 1])
    } else if lower.ends_with('s') {
        kind.to_string()
    } else {
        format!("{kind}s")
    }
}

/// Palette entries this slice adds.
#[derive(Clone, Debug)]
pub enum KbPaletteItem {
    /// Any discovered kind without a hand-made view.
    OpenApiKind(ApiKind),
    /// Xray from a root kind (`:xray deploy`).
    Xray(ResourceKind),
}

impl KbPaletteItem {
    pub fn stable_key(&self, h: &mut impl Hasher) {
        match self {
            Self::OpenApiKind(k) => {
                (200u8, k.key()).hash(h);
            }
            Self::Xray(k) => {
                (201u8, k.kubectl_name()).hash(h);
            }
        }
    }

    pub fn display(&self) -> (&'static str, String, String, &'static str) {
        match self {
            Self::OpenApiKind(k) => {
                let mut sub = k.kubectl_resource();
                if !k.short_names.is_empty() {
                    sub.push_str(&format!(" · {}", k.short_names.join(", ")));
                }
                ("table", plural_title(&k.kind), sub, "KIND")
            }
            Self::Xray(k) => (
                "hierarchy-2",
                format!("Xray {}", k.label()),
                format!("xray {}", k.kubectl_name()),
                "VIEW",
            ),
        }
    }
}

const TOOL_VIEWS: [ResourceKind; 4] = [
    ResourceKind::ApiResources,
    ResourceKind::Xray,
    ResourceKind::Checks,
    ResourceKind::Permissions,
];

impl KbState {
    /// A different cluster is now active: nothing listed or discovered for the last one applies.
    pub(crate) fn forget_cluster(&mut self) {
        self.rows.clear();
        self.kinds.clear();
        self.warnings.clear();
        self.discovered_for = None;
        self.discovery_error = None;
        self.cani = None;
        self.perm = None;
        self.xray_collapsed.clear();
        self.xray_collapsed_gen += 1;
        *self.checks_cache.borrow_mut() = None;
        *self.checks_flat.borrow_mut() = None;
    }
}

impl Workspace {
    // ---------- lifecycle hooks ----------

    /// Hook: `Workspace::start`. Loads aliases and discovers the cluster's kinds.
    pub(crate) fn kb_start(&mut self, cx: &mut Context<Self>) {
        self.kb.aliases = discovery::load_user_aliases();
        self.kb_discover(cx);
    }

    /// Hook: top of `refresh_cluster`. Re-discovers after a context switch and re-lists the open
    /// generic table / Checks inputs.
    pub(crate) fn kb_on_refresh(&mut self, cx: &mut Context<Self>) {
        let ctx = self.primary_context_name();
        let in_flight = self.kb.discovering && self.kb.discovering_ctx == ctx;
        if self.kb.discovered_for.as_deref() != Some(ctx.as_str()) && !in_flight {
            self.kb_discover(cx);
        }
        match self.active_kind {
            ResourceKind::Dynamic => self.kb_list_dynamic(cx),
            ResourceKind::Checks => self.kb_load_pdbs(true, cx),
            _ => {}
        }
    }

    /// Hook: `select_kind`, after the switch.
    pub(crate) fn kb_on_select(&mut self, kind: ResourceKind, cx: &mut Context<Self>) {
        self.kb.inspect_kind = None;
        match kind {
            ResourceKind::ApiResources => {
                let ctx = self.primary_context_name();
                if self.kb.discovered_for.as_deref() != Some(ctx.as_str()) {
                    self.kb_discover(cx);
                }
            }
            ResourceKind::Checks => self.kb_load_pdbs(false, cx),
            _ => {}
        }
    }

    /// Hook: end of `Workspace::new`. Env switches for scripted snapshots:
    /// `QUBIT_VIEW=api|xray|checks|rbac|api:<kind>`, `QUBIT_XRAY=<root>`, `QUBIT_FILTER`,
    /// `QUBIT_PALETTE_QUERY`, `QUBIT_RBAC=<sa:ns/name|user:x|group:x|role:ns/name|clusterrole:x|you>`,
    /// `QUBIT_CANI="get pods -n x"`, `QUBIT_CHECKS=warn|error`.
    pub(crate) fn kb_apply_env(&mut self, cx: &mut Context<Self>) {
        let ctx = self.primary_context_name();
        if self.primary_is_demo() {
            self.kb.kinds = discovery::demo_api_kinds();
            self.kb.discovered_for = Some(ctx);
        }
        if let Ok(view) = std::env::var("QUBIT_VIEW") {
            let tool = match view.as_str() {
                "api" | "api-resources" => Some(ResourceKind::ApiResources),
                "xray" => Some(ResourceKind::Xray),
                "checks" | "popeye" => Some(ResourceKind::Checks),
                "rbac" | "permissions" => Some(ResourceKind::Permissions),
                _ => None,
            };
            if let Some(k) = tool {
                self.active_kind = k;
                self.kb_on_select(k, cx);
            } else if let Some(word) = view.strip_prefix("api:") {
                self.kb_open_word(word, cx);
            } else if let Some(word) = view.strip_prefix(':') {
                self.kb_open_word(word, cx);
            }
        }
        if let Ok(root) = std::env::var("QUBIT_XRAY")
            && let Some(KindRef::Builtin(k)) = discovery::resolve_kind(&root, &[], &BTreeMap::new())
        {
            self.kb.xray_root = k;
        }
        if let Ok(f) = std::env::var("QUBIT_FILTER") {
            self.filter_query = f.clone();
            self.filter_input.update(cx, |i, cx| i.set_text(&f, cx));
        }
        if let Ok(q) = std::env::var("QUBIT_PALETTE_QUERY") {
            self.palette_query = q.clone();
            self.palette_query_gen = 1;
            self.palette_input.update(cx, |i, cx| i.set_text(&q, cx));
        }
        if let Ok(target) = std::env::var("QUBIT_RBAC") {
            let (kind, rest) = target.split_once(':').unwrap_or((target.as_str(), ""));
            let split = |s: &str| match s.split_once('/') {
                Some((ns, n)) => (Some(ns.to_string()), n.to_string()),
                None => (None, s.to_string()),
            };
            use qubit_kube::rbac::SubjectKind as S;
            self.kb.perm = match kind {
                "you" => Some(PermTarget::You),
                "sa" => {
                    let (ns, name) = split(rest);
                    Some(PermTarget::Subject(Subject {
                        kind: S::ServiceAccount,
                        name,
                        namespace: ns,
                    }))
                }
                "user" => Some(PermTarget::Subject(Subject {
                    kind: S::User,
                    name: rest.into(),
                    namespace: None,
                })),
                "group" => Some(PermTarget::Subject(Subject {
                    kind: S::Group,
                    name: rest.into(),
                    namespace: None,
                })),
                "role" => {
                    let (ns, name) = split(rest);
                    self.kb.perm_mode = PermMode::Roles;
                    Some(PermTarget::Role("Role".into(), name, ns))
                }
                "clusterrole" => {
                    self.kb.perm_mode = PermMode::Roles;
                    Some(PermTarget::Role("ClusterRole".into(), rest.into(), None))
                }
                _ => None,
            };
        }
        if let Ok(q) = std::env::var("QUBIT_CANI") {
            self.kb.cani_query = q.clone();
            self.kb.cani_input.update(cx, |i, cx| i.set_text(&q, cx));
            self.kb_run_can_i(cx);
        }
        match std::env::var("QUBIT_CHECKS").ok().as_deref() {
            Some("warn") => self.kb.checks_min = qubit_kube::checks::Severity::Warn,
            Some("error") => self.kb.checks_min = qubit_kube::checks::Severity::Error,
            _ => {}
        }
    }

    /// Local stand-in for KA's `Workspace::read_only()` until the branches merge.
    pub(crate) fn kb_read_only(&self) -> bool {
        self.read_only()
    }


    // ---------- discovery ----------

    pub(crate) fn kb_discover(&mut self, cx: &mut Context<Self>) {
        let ctx = self.primary_context_name();
        let is_demo = self.primary_is_demo();
        if is_demo {
            self.kb.kinds = discovery::demo_api_kinds();
            self.kb.warnings.clear();
            self.kb.discovery_error = None;
            self.kb.discovered_for = Some(ctx);
            self.kb_open_pending(cx);
            return;
        }
        self.kb.discovery_gen = self.kb.discovery_gen.wrapping_add(1);
        let generation = self.kb.discovery_gen;
        self.kb.discovering = true;
        self.kb.discovering_ctx = ctx.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        let ctx_task = ctx.clone();
        tokio_rt().spawn(async move {
            let _ = tx.send(discovery::discover_api_kinds(&ctx_task, false).await);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    if ws.kb.discovery_gen != generation {
                        return;
                    }
                    ws.kb.discovering = false;
                    match res {
                        Ok((kinds, warnings)) => {
                            ws.kb.kinds = kinds;
                            ws.kb.warnings = warnings;
                            ws.kb.discovery_error = None;
                        }
                        Err(e) => ws.kb.discovery_error = Some(format!("{e:#}")),
                    }
                    ws.kb.discovered_for = Some(ctx);
                    ws.kb_open_pending(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn kb_open_pending(&mut self, cx: &mut Context<Self>) {
        if let Some(word) = self.kb.pending_open.take()
            && !self.kb_open_word(&word, cx)
        {
            self.show_toast(format!("No kind named `{word}` on this cluster"), cx);
        }
    }

    /// Open a view for a command word (`po`, `pdb`, `widgets.demo.qubit.dev`, a user alias).
    /// Returns false when nothing matches (after discovery).
    pub(crate) fn kb_open_word(&mut self, word: &str, cx: &mut Context<Self>) -> bool {
        match discovery::resolve_kind(word, &self.kb.kinds, &self.kb.aliases) {
            Some(KindRef::Builtin(k)) => {
                self.select_kind(k, cx);
                true
            }
            Some(KindRef::Api(k)) => {
                self.kb_open_api_kind(k, cx);
                true
            }
            None => {
                let ready =
                    self.kb.discovered_for.as_deref() == Some(self.primary_context_name().as_str());
                if !ready {
                    self.kb.pending_open = Some(word.to_string());
                    return true;
                }
                false
            }
        }
    }

    /// Show any discovered kind in the main table (hand-made views win when one exists).
    pub(crate) fn kb_open_api_kind(&mut self, kind: ApiKind, cx: &mut Context<Self>) {
        if let Some(b) = kind.builtin_view() {
            self.select_kind(b, cx);
            return;
        }
        self.kb.active = Some(kind);
        self.kb.columns.clear();
        self.kb.rows.clear();
        self.hidden_columns.remove(&ResourceKind::Dynamic);
        self.snapshot
            .resources
            .insert(ResourceKind::Dynamic, Vec::new());
        self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
        if self.active_kind == ResourceKind::Dynamic {
            // Same view, new kind: reset what `select_kind` would.
            self.selected_uid = None;
            self.selected_uids.clear();
            self.selection_anchor = None;
            if matches!(self.sort_col, SortColumn::Cell(..)) {
                self.sort_col = SortColumn::Name;
                self.sort_asc = true;
            }
            self.table_page = 0;
            self.table_scroll.scroll_to_item(0, ScrollStrategy::Top);
        } else {
            self.select_kind(ResourceKind::Dynamic, cx);
        }
        self.kb_list_dynamic(cx);
        cx.notify();
    }

    fn kb_list_dynamic(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.kb.active.clone() else {
            return;
        };
        let ctx = self.primary_context_name();
        let is_demo = self.primary_is_demo();
        self.kb.list_gen = self.kb.list_gen.wrapping_add(1);
        let generation = self.kb.list_gen;
        self.kb.listing = true;
        let (tx, rx) = futures::channel::oneshot::channel();
        let kind_task = kind.clone();
        tokio_rt().spawn(async move {
            let _ = tx.send(discovery::list_api_objects(&ctx, is_demo, &kind_task, None).await);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    if ws.kb.list_gen != generation || ws.kb.active.as_ref() != Some(&kind) {
                        return;
                    }
                    ws.kb.listing = false;
                    match res {
                        Ok(table) => {
                            let first_load = ws.kb.columns.is_empty();
                            ws.kb.columns = table
                                .columns
                                .iter()
                                .enumerate()
                                .map(|(ci, c)| {
                                    let w = if c.name == "Age" {
                                        64.0
                                    } else {
                                        let longest = table
                                            .rows
                                            .iter()
                                            .take(300)
                                            .filter_map(|r| r.cells.get(ci))
                                            .map(|s| s.chars().count())
                                            .max()
                                            .unwrap_or(0)
                                            .max(c.name.chars().count());
                                        (longest as f32 * 7.0 + 26.0).clamp(70.0, 260.0)
                                    };
                                    (intern(&c.name), w)
                                })
                                .collect();
                            if first_load {
                                // Wide (`-o wide`) columns start hidden; the "N hidden" pill brings them back.
                                let wide: HashSet<&'static str> = table
                                    .columns
                                    .iter()
                                    .filter(|c| c.priority > 0)
                                    .map(|c| intern(&c.name))
                                    .collect();
                                if !wide.is_empty() {
                                    ws.hidden_columns.insert(ResourceKind::Dynamic, wide);
                                }
                            }
                            ws.kb.rows = table.rows.clone();
                            ws.snapshot
                                .resources
                                .insert(ResourceKind::Dynamic, table.rows);
                            ws.snapshot_gen = ws.snapshot_gen.wrapping_add(1);
                        }
                        Err(e) => {
                            ws.show_toast(
                                format!("Listing {} failed: {e:#}", kind.kubectl_resource()),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn kb_load_pdbs(&mut self, force: bool, cx: &mut Context<Self>) {
        let ctx = self.primary_context_name();
        if self.kb.pdbs_loading || (!force && self.kb.pdbs.as_ref().is_some_and(|(c, _)| *c == ctx))
        {
            return;
        }
        let Some(kind) = self
            .kb_known_kinds()
            .into_iter()
            .find(|k| k.group == "policy" && k.plural == "poddisruptionbudgets")
        else {
            return;
        };
        let is_demo = self.primary_is_demo();
        self.kb.pdbs_loading = true;
        let (tx, rx) = futures::channel::oneshot::channel();
        let ctx_task = ctx.clone();
        tokio_rt().spawn(async move {
            let _ = tx.send(discovery::list_api_objects(&ctx_task, is_demo, &kind, None).await);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    ws.kb.pdbs_loading = false;
                    if let Ok(table) = res {
                        ws.kb.pdbs =
                            Some((ctx, table.rows.into_iter().map(|r| r.raw_json).collect()));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Discovered kinds, or the standard ones before discovery answers (enough for PDBs).
    fn kb_known_kinds(&self) -> Vec<ApiKind> {
        if self.kb.kinds.is_empty() {
            vec![ApiKind {
                group: "policy".into(),
                version: "v1".into(),
                kind: "PodDisruptionBudget".into(),
                plural: "poddisruptionbudgets".into(),
                singular: "poddisruptionbudget".into(),
                short_names: vec!["pdb".into()],
                namespaced: true,
                verbs: vec!["list".into(), "get".into(), "delete".into()],
            }]
        } else {
            self.kb.kinds.clone()
        }
    }

    // ---------- table hooks ----------

    /// Hook: top of `ensure_table_cache`. A fetch from a new cluster replaces the whole snapshot;
    /// keep the generic table's rows.
    pub(crate) fn kb_restore_rows(&mut self) {
        if self.active_kind == ResourceKind::Dynamic
            && !self.kb.rows.is_empty()
            && !self.snapshot.resources.contains_key(&ResourceKind::Dynamic)
        {
            self.snapshot
                .resources
                .insert(ResourceKind::Dynamic, self.kb.rows.clone());
            self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
        }
    }

    /// Columns of the active table (generic kinds carry the server's printer columns).
    pub(crate) fn table_columns(&self) -> &[(&'static str, f32)] {
        if self.active_kind == ResourceKind::Dynamic {
            &self.kb.columns
        } else {
            self.active_kind.columns()
        }
    }

    pub(crate) fn table_title(&self) -> String {
        match (&self.kb.active, self.active_kind) {
            (Some(k), ResourceKind::Dynamic) => plural_title(&k.kind),
            _ => self.active_kind.label().to_string(),
        }
    }

    pub(crate) fn kb_table_loading(&self) -> bool {
        self.active_kind == ResourceKind::Dynamic && self.kb.listing
    }

    /// What `kubectl get` takes for a row of this kind.
    pub(crate) fn kubectl_resource_name(&self, kind: ResourceKind) -> String {
        match (&self.kb.active, kind) {
            (Some(k), ResourceKind::Dynamic) => k.kubectl_resource(),
            _ => kind.kubectl_name().to_string(),
        }
    }

    /// Kind whose rows the inspector looks in.
    pub(crate) fn inspect_kind(&self) -> ResourceKind {
        if self.active_kind.is_tool_view() {
            self.kb.inspect_kind.unwrap_or(self.active_kind)
        } else {
            self.active_kind
        }
    }

    /// Open a row of any kind in the inspector without leaving the current tool view.
    pub(crate) fn kb_inspect(
        &mut self,
        kind: ResourceKind,
        uid: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_kind.is_tool_view() {
            if self.kb.inspect_kind != Some(kind) {
                self.selected_uid = None;
            }
            self.kb.inspect_kind = Some(kind);
            self.select_resource_by_uid(uid, window, cx);
        } else {
            if self.active_kind != kind {
                self.select_kind(kind, cx);
            }
            self.select_resource_by_uid(uid, window, cx);
        }
        cx.notify();
    }

    /// The sidebar entry that stands for the active view.
    pub(crate) fn kb_sidebar_kind(&self) -> ResourceKind {
        if self.active_kind == ResourceKind::Dynamic {
            ResourceKind::ApiResources
        } else {
            self.active_kind
        }
    }

    /// Hook: table header, after the count. The API version of a generic table.
    pub(crate) fn kb_table_header_extra(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = QubitTheme::of(cx);
        let k = self
            .kb
            .active
            .as_ref()
            .filter(|_| self.active_kind == ResourceKind::Dynamic)?;
        Some(widgets::mono_pill(k.api_version(), &t).into_any_element())
    }

    /// Hook: filter field. A badge naming the active filter mode.
    pub(crate) fn kb_filter_badge(&self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = TableFilter::parse(&self.filter_query);
        if f.invalid {
            return Some(
                widgets::badge("INVALID", widgets::red(), gpui::white(), None).into_any_element(),
            );
        }
        let (bg, fg) = match f.mode {
            FilterMode::Substring => return None,
            FilterMode::Fuzzy => (qubit_ui::hex(0x3b6ff5), gpui::white()),
            FilterMode::Labels => (widgets::green(), gpui::white()),
            FilterMode::Inverse => (widgets::yellow(), qubit_ui::hex(0x111111)),
        };
        Some(widgets::badge(f.mode.badge(), bg, fg, None).into_any_element())
    }

    // ---------- deletes ----------

    /// Deletes generic rows of the active discovered kind (after the delete confirmation).
    pub(crate) fn kb_bulk_delete_dynamic(
        &mut self,
        targets: Vec<(Option<String>, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.kb_read_only() {
            self.show_toast("Read-only: delete is off".into(), cx);
            return;
        }
        let Some(kind) = self.kb.active.clone() else {
            return;
        };
        if !kind.can("delete") {
            self.show_toast(format!("{} can't be deleted", plural_title(&kind.kind)), cx);
            return;
        }
        let ctx = self.primary_context_name();
        let is_demo = self.primary_is_demo();
        let total = targets.len();
        let single = targets.first().map(|t| t.1.clone()).filter(|_| total == 1);
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let futs = targets.into_iter().map(|(ns, name)| {
                let (ctx, kind) = (ctx.clone(), kind.clone());
                async move {
                    discovery::delete_api_object(&ctx, is_demo, &kind, ns.as_deref(), &name).await
                }
            });
            let results = futures::future::join_all(futs).await;
            let ok = results.iter().filter(|r| r.is_ok()).count();
            let first_err = results
                .into_iter()
                .find_map(|r| r.err())
                .map(|e| format!("{e:#}"));
            let _ = tx.send((ok, first_err));
        });
        self.selected_uids.clear();
        self.selection_anchor = None;
        cx.spawn(async move |this, cx| {
            if let Ok((ok, first_err)) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    let msg = match (first_err, single) {
                        (None, Some(name)) => format!("Deleted `{name}`"),
                        (None, None) => format!("Deleted {ok} resources"),
                        (Some(e), _) => format!("Delete failed ({ok}/{total} done): {e}"),
                    };
                    ws.show_toast(msg, cx);
                    ws.close_inspector(cx);
                    ws.kb_list_dynamic(cx);
                });
            }
        })
        .detach();
    }

    // ---------- context menu ----------

    /// Hook: row context menu (single row). Xray, Describe and Permissions entries.
    pub(crate) fn kb_row_actions(
        &self,
        row: &ResourceRow,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = QubitTheme::of(cx);
        let mut out = Vec::new();
        let uid = row.uid.clone();
        out.push(
            widgets::menu_row("ctx-kb-describe", "file-text", "Describe", false, &t)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.popover = crate::workspace::ActivePopover::None;
                    this.select_resource_by_uid(&uid, window, cx);
                    this.set_inspector_tab(InspectorTab::Describe, window, cx);
                }))
                .into_any_element(),
        );
        if qubit_kube::xray::XRAY_ROOTS.contains(&row.kind) {
            let kind = row.kind;
            let name = row.name.clone();
            out.push(
                widgets::menu_row("ctx-kb-xray", "hierarchy-2", "Xray", false, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.popover = crate::workspace::ActivePopover::None;
                        this.kb.xray_root = kind;
                        this.select_kind(ResourceKind::Xray, cx);
                        this.filter_query = name.clone();
                        let n = name.clone();
                        this.filter_input.update(cx, |i, cx| i.set_text(&n, cx));
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let perm = match row.kind {
            ResourceKind::ServiceAccounts => Some(PermTarget::Subject(Subject {
                kind: qubit_kube::rbac::SubjectKind::ServiceAccount,
                name: row.name.clone(),
                namespace: row.namespace.clone(),
            })),
            ResourceKind::Roles => Some(PermTarget::Role(
                "Role".into(),
                row.name.clone(),
                row.namespace.clone(),
            )),
            ResourceKind::ClusterRoles => Some(PermTarget::Role(
                "ClusterRole".into(),
                row.name.clone(),
                None,
            )),
            _ => None,
        };
        if let Some(target) = perm {
            let label = if matches!(target, PermTarget::Role(..)) {
                "Who's Bound"
            } else {
                "Permissions"
            };
            out.push(
                widgets::menu_row("ctx-kb-perm", "key", label, false, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.popover = crate::workspace::ActivePopover::None;
                        this.kb_open_permissions(target.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    pub(crate) fn kb_open_permissions(&mut self, target: PermTarget, cx: &mut Context<Self>) {
        self.kb.perm_mode = if matches!(target, PermTarget::Role(..)) {
            PermMode::Roles
        } else {
            PermMode::Subjects
        };
        self.kb.perm = Some(target);
        self.kb.cani = None;
        self.select_kind(ResourceKind::Permissions, cx);
        cx.notify();
    }

    // ---------- `:` command entry and ⌘K ----------

    /// Hook: root `on_key_down`. `:` anywhere outside a text field opens ⌘K in command mode.
    pub(crate) fn kb_on_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ssh_mode || self.palette_open || self.tour.is_some() {
            return;
        }
        let is_colon = ev.keystroke.key_char.as_deref() == Some(":")
            || (ev.keystroke.key == ";" && ev.keystroke.modifiers.shift);
        if !is_colon || ev.keystroke.modifiers.secondary(cx) || ev.keystroke.modifiers.control {
            return;
        }
        // Only when no text field has focus.
        if window.focused(cx).is_some_and(|f| f != self.focus_handle) {
            return;
        }
        self.open_palette(window, cx);
        self.palette_query = ":".into();
        self.palette_query_gen = 1;
        self.palette_input.update(cx, |i, cx| i.set_text(":", cx));
        cx.stop_propagation();
    }

    /// Hook: `palette_matches`. Commands: `:kind`, `ns <name>`, `ctx <name>`, `xray <kind>`.
    pub(crate) fn kb_command_matches(&self, q: &str) -> Option<Vec<PaletteItem>> {
        let colon = q.starts_with(':');
        let body = q.trim_start_matches(':').trim();
        let (head, rest) = match body.split_once(char::is_whitespace) {
            Some((h, r)) => (h, Some(r.trim())),
            None => (body, None),
        };
        let command = colon || rest.is_some();
        match head {
            "ns" | "namespace" | "namespaces" if command => {
                let want = rest.unwrap_or("");
                let mut out = Vec::new();
                if want.is_empty() || "all".starts_with(want) || want == "-" {
                    out.push(PaletteItem::SelectNamespace(None));
                }
                let mut names: Vec<&String> = self
                    .snapshot
                    .namespaces
                    .iter()
                    .filter(|n| n.to_ascii_lowercase().contains(want))
                    .collect();
                names.sort_by_key(|n| (!n.to_ascii_lowercase().starts_with(want), n.len()));
                out.extend(
                    names
                        .into_iter()
                        .map(|n| PaletteItem::SelectNamespace(Some(n.clone()))),
                );
                Some(out)
            }
            "ctx" | "context" | "contexts" if command => {
                let want = rest.unwrap_or("");
                Some(
                    self.contexts
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.name.to_ascii_lowercase().contains(want))
                        .map(|(i, c)| {
                            PaletteItem::SwitchContext(i, c.name.clone(), c.server.clone())
                        })
                        .collect(),
                )
            }
            "xray" | "x" if command => {
                let want = rest.unwrap_or("");
                let target = discovery::resolve_kind(want, &[], &self.kb.aliases);
                Some(
                    qubit_kube::xray::XRAY_ROOTS
                        .iter()
                        .copied()
                        .filter(|k| match &target {
                            Some(KindRef::Builtin(t)) => t == k,
                            _ => want.is_empty() || k.kubectl_name().contains(want),
                        })
                        .map(|k| PaletteItem::Kb(KbPaletteItem::Xray(k)))
                        .collect(),
                )
            }
            _ if colon => Some(self.kb_kind_matches(body)),
            _ => None,
        }
    }

    /// Views and kinds for a `:word` command: exact alias first, then prefix matches.
    fn kb_kind_matches(&self, word: &str) -> Vec<PaletteItem> {
        let mut out: Vec<PaletteItem> = Vec::new();
        let mut seen_views: HashSet<ResourceKind> = HashSet::new();
        let mut seen_api: HashSet<String> = HashSet::new();
        let mut push_ref = |r: KindRef, out: &mut Vec<PaletteItem>| match r {
            KindRef::Builtin(k) => {
                if seen_views.insert(k) {
                    out.push(PaletteItem::OpenKind(k));
                }
            }
            KindRef::Api(k) => {
                if seen_api.insert(k.key()) {
                    out.push(PaletteItem::Kb(KbPaletteItem::OpenApiKind(k)));
                }
            }
        };
        if let Some(r) = discovery::resolve_kind(word, &self.kb.kinds, &self.kb.aliases) {
            push_ref(r, &mut out);
        }
        for alias in self.kb.aliases.keys().filter(|a| a.starts_with(word)) {
            if let Some(r) = discovery::resolve_kind(alias, &self.kb.kinds, &self.kb.aliases) {
                push_ref(r, &mut out);
            }
        }
        for (alias, k) in discovery::BUILTIN_ALIASES {
            if alias.starts_with(word) {
                push_ref(KindRef::Builtin(*k), &mut out);
            }
        }
        for k in &self.kb.kinds {
            let hit = word.is_empty()
                || k.plural.starts_with(word)
                || k.kind.to_ascii_lowercase().starts_with(word)
                || k.short_names.iter().any(|s| s.starts_with(word))
                || k.group.starts_with(word);
            if hit {
                push_ref(
                    match k.builtin_view() {
                        Some(b) => KindRef::Builtin(b),
                        None => KindRef::Api(k.clone()),
                    },
                    &mut out,
                );
            }
        }
        out
    }

    /// Hook: end of `palette_matches`. Alias hits on top, tool views and discovered kinds added.
    pub(crate) fn kb_extend_palette(
        &self,
        mut items: Vec<PaletteItem>,
        q: &str,
    ) -> Vec<PaletteItem> {
        if q.is_empty() {
            let at = items
                .iter()
                .position(|i| matches!(i, PaletteItem::OpenKind(ResourceKind::ArgoApps)))
                .map(|p| p + 1)
                .unwrap_or(items.len().min(1));
            for (n, k) in TOOL_VIEWS.into_iter().enumerate() {
                items.insert(at + n, PaletteItem::OpenKind(k));
            }
            return items;
        }
        let key = |i: &PaletteItem| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            i.stable_key_into(&mut h);
            h.finish()
        };
        let mut extra: Vec<PaletteItem> = Vec::new();
        for k in TOOL_VIEWS {
            let (_, title, sub, _) = PaletteItem::OpenKind(k).display();
            if title.to_ascii_lowercase().contains(q) || sub.contains(q) {
                extra.push(PaletteItem::OpenKind(k));
            }
        }
        for k in &self.kb.kinds {
            if k.builtin_view().is_some() {
                continue;
            }
            let hit = k.kind.to_ascii_lowercase().contains(q)
                || k.plural.contains(q)
                || k.short_names.iter().any(|s| s == q)
                || k.group.contains(q);
            if hit && extra.len() < 24 {
                extra.push(PaletteItem::Kb(KbPaletteItem::OpenApiKind(k.clone())));
            }
        }
        // An exact kind name or alias (`svc`, `pdb`, `popeye`) goes first.
        let first = q.split_whitespace().next().unwrap_or(q);
        let top = if first == q {
            discovery::resolve_kind(q, &self.kb.kinds, &self.kb.aliases).map(|r| match r {
                KindRef::Builtin(k) => PaletteItem::OpenKind(k),
                KindRef::Api(k) => PaletteItem::Kb(KbPaletteItem::OpenApiKind(k)),
            })
        } else {
            None
        };
        let mut seen: HashSet<u64> = HashSet::new();
        let mut out = Vec::with_capacity(items.len() + extra.len() + 1);
        for i in top.into_iter().chain(items).chain(extra) {
            if seen.insert(key(&i)) {
                out.push(i);
            }
        }
        out
    }

    /// Hook: `execute_palette_item`.
    pub(crate) fn kb_execute(&mut self, item: KbPaletteItem, cx: &mut Context<Self>) {
        match item {
            KbPaletteItem::OpenApiKind(k) => self.kb_open_api_kind(k, cx),
            KbPaletteItem::Xray(root) => {
                self.kb.xray_root = root;
                self.select_kind(ResourceKind::Xray, cx);
            }
        }
    }

    // ---------- Permissions: can-i ----------

    pub(crate) fn kb_run_can_i(&mut self, cx: &mut Context<Self>) {
        let Some(query) = AccessQuery::parse(&self.kb.cani_query) else {
            self.kb.cani = None;
            cx.notify();
            return;
        };
        let subject = match self
            .kb
            .perm
            .clone()
            .or_else(|| self.perm_default())
            .as_ref()
        {
            Some(PermTarget::Subject(s)) => Some(s.clone()),
            Some(PermTarget::You) | None => None,
            Some(PermTarget::Role(..)) => return,
        };
        let local = subject.as_ref().and_then(|s| {
            let rules = qubit_kube::rbac::effective_rules(&self.snapshot, s);
            qubit_kube::rbac::local_can_i(&rules, &query).map(|r| {
                let binding = match &r.binding_namespace {
                    Some(ns) => format!("{} {ns}/{}", kind_word(r.binding_kind), r.binding_name),
                    None => format!("{} {}", kind_word(r.binding_kind), r.binding_name),
                };
                (binding, format!("{} {}", r.role_kind, r.role_name))
            })
        });
        let is_demo = self.primary_is_demo();
        self.kb.cani_gen = self.kb.cani_gen.wrapping_add(1);
        let generation = self.kb.cani_gen;
        self.kb.cani = Some(CanI {
            query: query.clone(),
            local,
            server: None,
            checking: !is_demo,
        });
        cx.notify();
        if is_demo {
            if subject.is_none() {
                // The demo user is the cluster admin.
                if let Some(c) = &mut self.kb.cani {
                    c.server = Some(Ok((true, "demo cluster admin".into())));
                }
            }
            return;
        }
        let ctx = self.primary_context_name();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = qubit_kube::rbac::server_can_i(&ctx, false, subject.as_ref(), &query).await;
            let _ = tx.send(res.map_err(|e| format!("{e:#}")));
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    if ws.kb.cani_gen != generation {
                        return;
                    }
                    if let Some(c) = &mut ws.kb.cani {
                        c.checking = false;
                        c.server = Some(res);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ---------- Describe tab ----------

    pub(crate) fn render_inspector_describe(
        &self,
        row: &ResourceRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let text = qubit_kube::describe::describe(row, &self.snapshot);
        let copy = text.clone();
        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .mx(px(10.0))
                    .mt(px(10.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(999.0))
                    .bg(t.obsidian_code)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        qubit_obsidian_pill("copy-describe-btn", "Copy", false, &t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                this.show_toast("Copied describe output".into(), cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("describe-scroll")
                    .flex_1()
                    .overflow_scroll()
                    .p(px(14.0))
                    .font_family(FONT_MONO)
                    .text_size(px(11.5))
                    .line_height(px(18.0))
                    .whitespace_nowrap()
                    .text_color(t.obsidian_ink)
                    .child(selectable_text(
                        format!("describe-{}", row.uid),
                        SharedString::from(text),
                        alpha(t.accent, 0.38),
                    )),
            )
    }

    // ---------- tool views ----------

    /// Hook: main canvas for API Resources, Xray, Checks and Permissions.
    pub(crate) fn render_kb_view(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.active_kind {
            ResourceKind::ApiResources => self.render_api_resources(window, cx).into_any_element(),
            ResourceKind::Xray => self.render_xray(window, cx).into_any_element(),
            ResourceKind::Checks => self.render_checks(window, cx).into_any_element(),
            _ => self.render_permissions(window, cx).into_any_element(),
        }
    }

    /// Shared pieces of the tool views' headers.
    pub(crate) fn kb_search_field(&self, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        widgets::search_field(&self.filter_input, w, &t)
            .when(!self.filter_query.is_empty(), |d| {
                d.child(
                    div()
                        .id("kb-clear-filter")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.filter_query.clear();
                            this.filter_input.update(cx, |i, cx| i.clear(cx));
                            cx.notify();
                        }))
                        .child(qubit_icon("x", 12.0, t.muted)),
                )
            })
            .into_any_element()
    }

    pub(crate) fn kb_ns_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = QubitTheme::of(cx);
        let ns = self.selected_namespace.clone()?;
        Some(
            div()
                .id("kb-clear-ns")
                .flex()
                .items_center()
                .gap(px(5.0))
                .px(px(9.0))
                .py(px(2.5))
                .rounded(px(999.0))
                .bg(t.card)
                .text_size(px(11.5))
                .text_color(t.ink)
                .cursor_pointer()
                .hover(|s| s.bg(t.pill_secondary_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_namespace = None;
                    cx.notify();
                }))
                .child(format!("ns:{ns}"))
                .child(qubit_icon("x", 11.0, t.muted))
                .into_any_element(),
        )
    }

    /// Segmented pill control (like the inspector tabs) for small mode switches.
    pub(crate) fn kb_segmented<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: &[(T, &'static str)],
        current: T,
        on_pick: impl Fn(&mut Workspace, T, &mut Context<Workspace>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(3.0))
            .h(px(32.0))
            .rounded(px(999.0))
            .bg(t.pill_secondary)
            .children(options.iter().enumerate().map(|(ix, &(value, label))| {
                let active = value == current;
                let pick = on_pick.clone();
                div()
                    .id((id, ix))
                    .h_full()
                    .px(px(11.0))
                    .flex()
                    .items_center()
                    .rounded(px(999.0))
                    .text_size(px(12.0))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active { t.ink } else { t.muted })
                    .when(active, |d| d.bg(t.card))
                    .when(!active, |d| {
                        d.cursor_pointer().hover(|s| s.text_color(t.ink))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        pick(this, value, cx);
                        cx.notify();
                    }))
                    .child(label)
            }))
            .into_any_element()
    }

    pub(crate) fn kb_primary_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = QubitTheme::of(cx);
        widgets::btn(id, label, None, Tone::Primary, true, &t)
    }
}

/// `RoleBinding` / `ClusterRoleBinding` for rule provenance.
pub fn kind_word(k: ResourceKind) -> &'static str {
    match k {
        ResourceKind::ClusterRoleBindings => "ClusterRoleBinding",
        ResourceKind::RoleBindings => "RoleBinding",
        ResourceKind::ClusterRoles => "ClusterRole",
        ResourceKind::Roles => "Role",
        _ => k.label(),
    }
}

impl PaletteItem {
    /// `stable_key` with a caller-supplied hasher (for de-duplicating merged lists).
    pub(crate) fn stable_key_into(&self, h: &mut impl Hasher) {
        h.write_u64(self.stable_key());
    }
}

#[cfg(test)]
mod tests {
    use super::plural_title;

    #[test]
    fn plural_titles() {
        assert_eq!(plural_title("PodDisruptionBudget"), "PodDisruptionBudgets");
        assert_eq!(plural_title("Ingress"), "Ingresses");
        assert_eq!(plural_title("PriorityClass"), "PriorityClasses");
        assert_eq!(plural_title("NetworkPolicy"), "NetworkPolicies");
        assert_eq!(plural_title("Gateway"), "Gateways");
        assert_eq!(plural_title("Endpoints"), "Endpoints");
    }
}
