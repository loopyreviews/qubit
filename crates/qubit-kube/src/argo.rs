//! Argo CD Applications (`argoproj.io/v1alpha1`).
//!
//! Turns Application objects into rows, and lays them out as a left-to-right graph for the Argo CD
//! view: every app sits in one enclosing group (its ApplicationSet, its app-of-apps parent's
//! children, or its project), and a parent app points at the groups of the apps it manages.

use crate::types::{ConditionSummary, ResourceKind, ResourceRow, format_age};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Name of the CRD whose presence means Argo CD is installed.
pub const APPLICATIONS_CRD: &str = "applications.argoproj.io";

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ArgoHealth {
    Healthy,
    Progressing,
    Degraded,
    Suspended,
    Missing,
    Unknown,
}

impl ArgoHealth {
    pub fn parse(s: &str) -> Self {
        match s {
            "Healthy" => Self::Healthy,
            "Progressing" => Self::Progressing,
            "Degraded" => Self::Degraded,
            "Suspended" => Self::Suspended,
            "Missing" => Self::Missing,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Healthy => "Healthy",
            Self::Progressing => "Progressing",
            Self::Degraded => "Degraded",
            Self::Suspended => "Suspended",
            Self::Missing => "Missing",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ArgoSync {
    Synced,
    OutOfSync,
    Unknown,
}

impl ArgoSync {
    pub fn parse(s: &str) -> Self {
        match s {
            "Synced" => Self::Synced,
            "OutOfSync" => Self::OutOfSync,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Synced => "Synced",
            Self::OutOfSync => "OutOfSync",
            Self::Unknown => "Unknown",
        }
    }
}

/// What an app deploys from, which picks its icon.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArgoSourceKind {
    Helm,
    Kustomize,
    Directory,
}

/// The one colour an app's block takes, from the state that most needs attention.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArgoTone {
    /// Healthy and synced.
    Mint,
    /// Progressing, or a sync operation is running.
    Blue,
    /// Healthy but out of sync.
    Peach,
    /// Degraded, or the last sync failed.
    Rose,
    /// Missing.
    Violet,
    /// Suspended or unknown.
    Glass,
}

#[derive(Clone, Debug)]
pub struct ArgoApp {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub project: String,
    pub health: ArgoHealth,
    pub sync: ArgoSync,
    pub source_kind: ArgoSourceKind,
    /// `owner/repo` (or the chart repository host) without the scheme and `.git`.
    pub repo: String,
    /// Path inside the repo, or the Helm chart name.
    pub path: String,
    pub target_revision: String,
    /// Deployed revision: a 7-character commit, or the chart version.
    pub revision: String,
    pub dest_namespace: String,
    /// `in-cluster` for the cluster Argo CD runs in, else the destination's name or host.
    pub dest_cluster: String,
    pub auto_sync: bool,
    /// Phase of the current or last operation when it is not `Succeeded` (Running, Failed, Error).
    pub operation: Option<String>,
    pub resource_count: usize,
    pub synced_ago: Option<String>,
    pub app_set: Option<String>,
    /// Name of the app-of-apps parent, resolved by [`build_graph`].
    pub parent: Option<String>,
    /// Applications this app manages (from `status.resources`).
    pub child_apps: Vec<String>,
    /// ApplicationSets this app manages (from `status.resources`).
    pub child_app_sets: Vec<String>,
    /// Argo CD's own tracking hint: the `app.kubernetes.io/instance` label or tracking-id annotation.
    pub tracked_by: Option<String>,
    pub message: Option<String>,
}

impl ArgoApp {
    pub fn tone(&self) -> ArgoTone {
        let op_failed = matches!(self.operation.as_deref(), Some("Failed" | "Error"));
        let op_running = matches!(self.operation.as_deref(), Some("Running" | "Terminating"));
        if self.health == ArgoHealth::Degraded || op_failed {
            ArgoTone::Rose
        } else if self.health == ArgoHealth::Missing {
            ArgoTone::Violet
        } else if self.health == ArgoHealth::Progressing || op_running {
            ArgoTone::Blue
        } else if self.sync == ArgoSync::OutOfSync {
            ArgoTone::Peach
        } else if self.health == ArgoHealth::Healthy {
            ArgoTone::Mint
        } else {
            ArgoTone::Glass
        }
    }
}

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or("")
}

fn short_repo(url: &str) -> String {
    let u = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("ssh://")
        .trim_start_matches("git@")
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let u = u.replacen(':', "/", 1);
    let parts: Vec<&str> = u.split('/').filter(|p| !p.is_empty()).collect();
    match parts.len() {
        0 => String::new(),
        1 => parts[0].to_string(),
        n if n >= 3 => format!("{}/{}", parts[n - 2], parts[n - 1]),
        _ => parts.join("/"),
    }
}

fn short_revision(rev: &str) -> String {
    let is_sha = rev.len() >= 12 && rev.chars().all(|c| c.is_ascii_hexdigit());
    if is_sha { rev[..7].to_string() } else { rev.to_string() }
}

fn short_cluster(server: &str, name: &str) -> String {
    if server == "https://kubernetes.default.svc" || name == "in-cluster" {
        "in-cluster".into()
    } else if !name.is_empty() {
        name.to_string()
    } else {
        server
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split(['/', ':'])
            .next()
            .unwrap_or("")
            .to_string()
    }
}

/// Reads one Application object. Missing fields come back empty rather than failing.
pub fn parse_app(v: &Value) -> ArgoApp {
    // Multi-source apps keep their sources in `spec.sources`; the first one names the app's origin.
    let source = v
        .pointer("/spec/source")
        .filter(|s| !s.is_null())
        .or_else(|| v.pointer("/spec/sources/0"))
        .cloned()
        .unwrap_or(Value::Null);
    let chart = s(&source, "/chart");
    let source_kind = if !chart.is_empty() || source.get("helm").is_some() {
        ArgoSourceKind::Helm
    } else if source.get("kustomize").is_some() {
        ArgoSourceKind::Kustomize
    } else {
        ArgoSourceKind::Directory
    };
    let path = if chart.is_empty() { s(&source, "/path") } else { chart };

    let revision = {
        let r = s(v, "/status/sync/revision");
        let r = if r.is_empty() { s(v, "/status/sync/revisions/0") } else { r };
        short_revision(r)
    };

    let operation = {
        let phase = s(v, "/status/operationState/phase");
        let running = v.pointer("/operation").is_some_and(|o| !o.is_null());
        if running && (phase.is_empty() || phase == "Succeeded") {
            Some("Running".to_string())
        } else if phase.is_empty() || phase == "Succeeded" {
            None
        } else {
            Some(phase.to_string())
        }
    };

    let synced_ago = {
        let at = s(v, "/status/operationState/finishedAt");
        let at = if at.is_empty() { s(v, "/status/reconciledAt") } else { at };
        at.parse::<DateTime<Utc>>().ok().map(|t| format_age(Some(t)).0)
    };

    let resources = v.pointer("/status/resources").and_then(Value::as_array);
    let managed = |kind: &str| -> Vec<String> {
        resources
            .map(|rs| {
                rs.iter()
                    .filter(|r| s(r, "/kind") == kind && s(r, "/group") == "argoproj.io")
                    .map(|r| s(r, "/name").to_string())
                    .collect()
            })
            .unwrap_or_default()
    };

    let app_set = v
        .pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .and_then(|refs| refs.iter().find(|r| s(r, "/kind") == "ApplicationSet"))
        .map(|r| s(r, "/name").to_string());

    let tracked_by = {
        let id = s(v, "/metadata/annotations/argocd.argoproj.io~1tracking-id");
        let from_id = id.split(':').next().filter(|p| !p.is_empty() && id.contains(':'));
        let label = s(v, "/metadata/labels/app.kubernetes.io~1instance");
        from_id
            .or(Some(label).filter(|l| !l.is_empty()))
            .map(str::to_string)
    };

    let message = v
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .map(|c| s(c, "/message").to_string())
        .or_else(|| {
            let m = s(v, "/status/health/message");
            (!m.is_empty()).then(|| m.to_string())
        })
        .filter(|m| !m.is_empty());

    ArgoApp {
        uid: {
            let uid = s(v, "/metadata/uid");
            if uid.is_empty() {
                format!("argo-{}-{}", s(v, "/metadata/namespace"), s(v, "/metadata/name"))
            } else {
                uid.to_string()
            }
        },
        name: s(v, "/metadata/name").to_string(),
        namespace: s(v, "/metadata/namespace").to_string(),
        project: {
            let p = s(v, "/spec/project");
            if p.is_empty() { "default".into() } else { p.to_string() }
        },
        health: ArgoHealth::parse(s(v, "/status/health/status")),
        sync: ArgoSync::parse(s(v, "/status/sync/status")),
        source_kind,
        repo: short_repo(s(&source, "/repoURL")),
        path: path.to_string(),
        target_revision: {
            let t = s(&source, "/targetRevision");
            if t.is_empty() { "HEAD".into() } else { t.to_string() }
        },
        revision,
        dest_namespace: s(v, "/spec/destination/namespace").to_string(),
        dest_cluster: short_cluster(
            s(v, "/spec/destination/server"),
            s(v, "/spec/destination/name"),
        ),
        auto_sync: v
            .pointer("/spec/syncPolicy/automated")
            .is_some_and(|a| !a.is_null()),
        operation,
        resource_count: resources.map(|r| r.len()).unwrap_or(0),
        synced_ago,
        app_set,
        parent: None,
        child_apps: managed("Application"),
        child_app_sets: managed("ApplicationSet"),
        tracked_by,
        message,
    }
}

/// A table/inspector row for one Application. The graph re-reads `raw_json` with [`parse_app`].
pub fn row_from_app(v: Value) -> ResourceRow {
    let app = parse_app(&v);
    let created = s(&v, "/metadata/creationTimestamp")
        .parse::<DateTime<Utc>>()
        .ok();
    let (age, ts) = format_age(created);
    let pairs = |ptr: &str| -> Vec<(String, String)> {
        v.pointer(ptr)
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, val)| (k.clone(), val.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut conditions = vec![
        ConditionSummary {
            type_: "Sync".into(),
            status: app.sync.label().into(),
            reason: app.revision.clone(),
            message: String::new(),
        },
        ConditionSummary {
            type_: "Health".into(),
            status: app.health.label().into(),
            reason: String::new(),
            message: s(&v, "/status/health/message").to_string(),
        },
    ];
    if let Some(cs) = v.pointer("/status/conditions").and_then(Value::as_array) {
        conditions.extend(cs.iter().map(|c| ConditionSummary {
            type_: s(c, "/type").to_string(),
            status: "True".into(),
            reason: String::new(),
            message: s(c, "/message").to_string(),
        }));
    }
    let destination = if app.dest_cluster == "in-cluster" {
        app.dest_namespace.clone()
    } else {
        format!("{}/{}", app.dest_cluster, app.dest_namespace)
    };

    ResourceRow {
        uid: app.uid.clone(),
        kind: ResourceKind::ArgoApps,
        name: app.name.clone(),
        namespace: Some(app.namespace.clone()).filter(|n| !n.is_empty()),
        status: app.health.label().into(),
        subtitle: format!("{} · {}", app.repo, app.path),
        age: age.clone(),
        created_ts: ts,
        cells: vec![
            app.project.clone(),
            app.sync.label().into(),
            app.health.label().into(),
            app.revision.clone(),
            destination,
            age,
        ],
        usage: None,
        labels: pairs("/metadata/labels"),
        annotations: pairs("/metadata/annotations"),
        containers: vec![],
        conditions,
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: app.app_set.clone(),
        event_message: app.message.clone(),
        crd_meta: None,
        raw_json: v,
    }
}

/// What a group rectangle encloses.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ArgoGroupKey {
    /// Apps an ApplicationSet generated.
    AppSet(String),
    /// Apps another app manages (app of apps).
    Children(String),
    /// Everything else, by project.
    Project(String),
}

impl ArgoGroupKey {
    pub fn name(&self) -> &str {
        match self {
            Self::AppSet(n) | Self::Children(n) | Self::Project(n) => n,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ArgoGroup {
    pub key: ArgoGroupKey,
    pub apps: Vec<ArgoApp>,
    /// Name of the app whose block points at this group.
    pub parent: Option<String>,
    pub depth: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ArgoGraph {
    pub groups: Vec<ArgoGroup>,
}

impl ArgoGraph {
    pub fn app_count(&self) -> usize {
        self.groups.iter().map(|g| g.apps.len()).sum()
    }

    pub fn apps(&self) -> impl Iterator<Item = &ArgoApp> {
        self.groups.iter().flat_map(|g| g.apps.iter())
    }
}

/// Groups apps and resolves parents. A child is linked to the app that lists it in
/// `status.resources`, or failing that to the app its tracking label names.
pub fn build_graph(mut apps: Vec<ArgoApp>) -> ArgoGraph {
    let names: HashSet<String> = apps.iter().map(|a| a.name.clone()).collect();
    let mut parent_of: HashMap<String, String> = HashMap::new();
    let mut app_set_parent: HashMap<String, String> = HashMap::new();
    for a in &apps {
        for c in &a.child_apps {
            if c != &a.name {
                parent_of.entry(c.clone()).or_insert_with(|| a.name.clone());
            }
        }
        for set in &a.child_app_sets {
            app_set_parent.entry(set.clone()).or_insert_with(|| a.name.clone());
        }
    }
    for a in apps.iter_mut() {
        a.parent = parent_of.get(&a.name).cloned().or_else(|| {
            a.tracked_by
                .clone()
                .filter(|p| p != &a.name && names.contains(p))
        });
    }

    let mut by_key: BTreeMap<ArgoGroupKey, Vec<ArgoApp>> = BTreeMap::new();
    for a in apps {
        let key = if let Some(set) = &a.app_set {
            ArgoGroupKey::AppSet(set.clone())
        } else if let Some(p) = &a.parent {
            ArgoGroupKey::Children(p.clone())
        } else {
            ArgoGroupKey::Project(a.project.clone())
        };
        by_key.entry(key).or_default().push(a);
    }

    let mut groups: Vec<ArgoGroup> = by_key
        .into_iter()
        .map(|(key, mut apps)| {
            apps.sort_by(|a, b| a.name.cmp(&b.name));
            let parent = match &key {
                ArgoGroupKey::Children(p) => Some(p.clone()),
                ArgoGroupKey::AppSet(set) => app_set_parent
                    .get(set)
                    .cloned()
                    .or_else(|| apps.iter().find_map(|a| a.parent.clone())),
                ArgoGroupKey::Project(_) => None,
            };
            ArgoGroup { key, apps, parent, depth: 0 }
        })
        .collect();

    // Depth = one more than the group holding the parent app; capped so a cycle cannot spin.
    let group_of: HashMap<String, usize> = groups
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.apps.iter().map(move |a| (a.name.clone(), i)))
        .collect();
    for i in 0..groups.len() {
        let mut depth = 0;
        let mut at = i;
        let mut seen = HashSet::new();
        while let Some(p) = groups[at].parent.as_ref() {
            let Some(&next) = group_of.get(p) else { break };
            if !seen.insert(next) || depth > 8 {
                break;
            }
            depth += 1;
            at = next;
        }
        groups[i].depth = depth;
    }
    ArgoGraph { groups }
}

// ---- Layout -------------------------------------------------------------------------------------

pub const BLOCK_W: f32 = 212.0;
pub const BLOCK_H: f32 = 120.0;
/// Space between blocks; leaves room for each keycap's lip.
pub const BLOCK_GAP: f32 = 20.0;
pub const GROUP_PAD: f32 = 14.0;
pub const GROUP_HEADER: f32 = 34.0;
pub const GROUP_GAP: f32 = 22.0;
pub const COLUMN_GAP: f32 = 76.0;
pub const MARGIN: f32 = 20.0;

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug)]
pub struct GroupLayout {
    /// Index into [`ArgoGraph::groups`].
    pub group: usize,
    pub rect: Rect,
    /// One rect per app, in the group's app order.
    pub blocks: Vec<Rect>,
}

#[derive(Clone, Debug)]
pub struct Edge {
    /// Right edge, vertical middle of the parent block.
    pub from: (f32, f32),
    /// Left edge of the child group, level with its header.
    pub to: (f32, f32),
}

#[derive(Clone, Debug, Default)]
pub struct GraphLayout {
    pub groups: Vec<GroupLayout>,
    pub edges: Vec<Edge>,
    pub width: f32,
    pub height: f32,
}

fn grid_cols(n: usize, single_column: bool) -> usize {
    let max = if single_column { 4 } else { 2 };
    ((n as f32).sqrt().ceil() as usize).clamp(1, max)
}

/// Lays the graph out as a tree, left to right: roots in the first column, each group's child
/// groups in the next column starting level with their parent block, and the next root placed
/// below the whole subtree before it. Blocks sit in a small grid inside their group.
pub fn layout(graph: &ArgoGraph) -> GraphLayout {
    let n = graph.groups.len();
    let max_depth = graph.groups.iter().map(|g| g.depth).max().unwrap_or(0);
    let single_column = max_depth == 0;

    // Group sizes depend only on app count and depth, so columns can be sized up front.
    let sizes: Vec<(usize, f32, f32)> = graph
        .groups
        .iter()
        .map(|g| {
            let cols = grid_cols(g.apps.len(), single_column);
            let rows = g.apps.len().div_ceil(cols).max(1);
            let w = GROUP_PAD * 2.0 + cols as f32 * BLOCK_W + (cols - 1) as f32 * BLOCK_GAP;
            let h = GROUP_HEADER + rows as f32 * BLOCK_H + (rows - 1) as f32 * BLOCK_GAP + GROUP_PAD;
            (cols, w, h)
        })
        .collect();
    let mut col_x = vec![MARGIN; max_depth + 1];
    for d in 1..=max_depth {
        let prev_w = (0..n)
            .filter(|&i| graph.groups[i].depth == d - 1)
            .map(|i| sizes[i].1)
            .fold(0.0, f32::max);
        col_x[d] = col_x[d - 1] + prev_w + COLUMN_GAP;
    }

    // Which group each app is in, and which groups hang off each app.
    let mut group_of_app: HashMap<&str, usize> = HashMap::new();
    for (i, g) in graph.groups.iter().enumerate() {
        for a in &g.apps {
            group_of_app.insert(a.name.as_str(), i);
        }
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut is_child = vec![false; n];
    for (i, g) in graph.groups.iter().enumerate() {
        if let Some(&p) = g.parent.as_deref().and_then(|p| group_of_app.get(p)) {
            if p != i && g.depth == graph.groups[p].depth + 1 {
                children[p].push(i);
                is_child[i] = true;
            }
        }
    }
    // Children in the order of the parent blocks they hang off.
    for (p, kids) in children.iter_mut().enumerate() {
        let pos = |i: usize| {
            graph.groups[i]
                .parent
                .as_deref()
                .and_then(|name| graph.groups[p].apps.iter().position(|a| a.name == name))
                .unwrap_or(usize::MAX)
        };
        kids.sort_by(|&a, &b| pos(a).cmp(&pos(b)).then(graph.groups[a].key.cmp(&graph.groups[b].key)));
    }

    struct Ctx<'a> {
        graph: &'a ArgoGraph,
        sizes: &'a [(usize, f32, f32)],
        col_x: &'a [f32],
        children: &'a [Vec<usize>],
        placed: Vec<bool>,
        out: GraphLayout,
        block_at: HashMap<String, Rect>,
    }

    /// Places group `gi` at `y` and its subtree beside it; returns the subtree's bottom.
    fn place(cx: &mut Ctx, gi: usize, y: f32) -> f32 {
        cx.placed[gi] = true;
        let g = &cx.graph.groups[gi];
        let (cols, w, h) = cx.sizes[gi];
        let x = cx.col_x[g.depth.min(cx.col_x.len() - 1)];
        let blocks: Vec<Rect> = (0..g.apps.len())
            .map(|i| Rect {
                x: x + GROUP_PAD + (i % cols) as f32 * (BLOCK_W + BLOCK_GAP),
                y: y + GROUP_HEADER + (i / cols) as f32 * (BLOCK_H + BLOCK_GAP),
                w: BLOCK_W,
                h: BLOCK_H,
            })
            .collect();
        for (a, r) in g.apps.iter().zip(&blocks) {
            cx.block_at.insert(a.name.clone(), *r);
        }
        if let Some(r) = g.parent.as_ref().and_then(|p| cx.block_at.get(p)) {
            cx.out.edges.push(Edge {
                from: (r.x + r.w, r.y + r.h / 2.0),
                to: (x, y + GROUP_HEADER / 2.0),
            });
        }
        cx.out.groups.push(GroupLayout { group: gi, rect: Rect { x, y, w, h }, blocks });
        cx.out.width = cx.out.width.max(x + w + MARGIN);

        let mut bottom = y + h;
        let mut next_y = y;
        for &child in cx.children[gi].clone().iter() {
            if cx.placed[child] {
                continue;
            }
            // Start level with the parent block, never above the previous sibling.
            let parent_y = cx.graph.groups[child]
                .parent
                .as_ref()
                .and_then(|p| cx.block_at.get(p))
                .map(|r| r.y - GROUP_HEADER)
                .unwrap_or(y);
            let child_bottom = place(cx, child, next_y.max(parent_y));
            next_y = child_bottom + GROUP_GAP;
            bottom = bottom.max(child_bottom);
        }
        bottom
    }

    let mut cx = Ctx {
        graph,
        sizes: &sizes,
        col_x: &col_x,
        children: &children,
        placed: vec![false; n],
        out: GraphLayout::default(),
        block_at: HashMap::new(),
    };

    // Roots with children first so the graph reads from the top; then lone groups. Anything left
    // over (a parent cycle) goes last, below everything.
    let mut roots: Vec<usize> = (0..n).filter(|&i| !is_child[i]).collect();
    roots.sort_by_key(|&i| (children[i].is_empty(), graph.groups[i].key.clone()));
    let mut y = MARGIN;
    for gi in roots.into_iter().chain(0..n) {
        if !cx.placed[gi] {
            y = place(&mut cx, gi, y) + GROUP_GAP;
        }
    }
    cx.out.height = y - GROUP_GAP + MARGIN;
    cx.out
}

// ---- Demo ---------------------------------------------------------------------------------------

/// Argo CD apps for the demo cluster: two app-of-apps roots, an ApplicationSet, and a project of
/// standalone apps, covering every health and sync state.
pub fn demo_rows() -> Vec<ResourceRow> {
    let now = Utc::now();
    let ago = |mins: i64| (now - chrono::Duration::minutes(mins)).to_rfc3339();
    struct D<'a> {
        name: &'a str,
        project: &'a str,
        repo: &'a str,
        path: &'a str,
        chart: Option<&'a str>,
        rev: &'a str,
        dest: &'a str,
        health: &'a str,
        sync: &'a str,
        op: Option<&'a str>,
        resources: usize,
        app_set: Option<&'a str>,
        children: &'a [&'a str],
        child_sets: &'a [&'a str],
        synced_mins: i64,
    }
    let apps = [
        D { name: "platform", project: "platform", repo: "https://github.com/acme/gitops.git", path: "clusters/prod/platform", chart: None, rev: "9f2c1e4a77b0d3e5f6a1b2c3d4e5f6a7b8c9d0e1", dest: "argocd", health: "Healthy", sync: "Synced", op: None, resources: 5, app_set: None, children: &["cert-manager", "ingress-nginx", "external-dns", "monitoring", "sealed-secrets"], child_sets: &[], synced_mins: 4 },
        D { name: "cert-manager", project: "platform", repo: "https://charts.jetstack.io", path: "", chart: Some("cert-manager"), rev: "v1.16.2", dest: "cert-manager", health: "Healthy", sync: "Synced", op: None, resources: 38, app_set: None, children: &[], child_sets: &[], synced_mins: 4 },
        D { name: "ingress-nginx", project: "platform", repo: "https://kubernetes.github.io/ingress-nginx", path: "", chart: Some("ingress-nginx"), rev: "4.11.3", dest: "ingress-nginx", health: "Healthy", sync: "OutOfSync", op: None, resources: 17, app_set: None, children: &[], child_sets: &[], synced_mins: 52 },
        D { name: "external-dns", project: "platform", repo: "https://github.com/acme/gitops.git", path: "platform/external-dns", chart: None, rev: "9f2c1e4a77b0d3e5f6a1b2c3d4e5f6a7b8c9d0e1", dest: "external-dns", health: "Healthy", sync: "Synced", op: None, resources: 6, app_set: None, children: &[], child_sets: &[], synced_mins: 4 },
        D { name: "monitoring", project: "platform", repo: "https://prometheus-community.github.io/helm-charts", path: "", chart: Some("kube-prometheus-stack"), rev: "65.1.0", dest: "monitoring", health: "Progressing", sync: "Synced", op: Some("Running"), resources: 112, app_set: None, children: &[], child_sets: &[], synced_mins: 1 },
        D { name: "sealed-secrets", project: "platform", repo: "https://github.com/acme/gitops.git", path: "platform/sealed-secrets", chart: None, rev: "9f2c1e4a77b0d3e5f6a1b2c3d4e5f6a7b8c9d0e1", dest: "kube-system", health: "Healthy", sync: "Synced", op: None, resources: 9, app_set: None, children: &[], child_sets: &[], synced_mins: 4 },
        D { name: "apps", project: "default", repo: "https://github.com/acme/gitops.git", path: "clusters/prod/apps", chart: None, rev: "2b7d9c0e11f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8", dest: "argocd", health: "Healthy", sync: "Synced", op: None, resources: 4, app_set: None, children: &["payments-api", "search", "docs"], child_sets: &["storefront"], synced_mins: 9 },
        D { name: "payments-api", project: "default", repo: "https://github.com/acme/payments.git", path: "deploy/overlays/prod", chart: None, rev: "c41a8e2f90b1d2e3f4a5b6c7d8e9f0a1b2c3d4e5", dest: "payments", health: "Healthy", sync: "Synced", op: None, resources: 14, app_set: None, children: &[], child_sets: &[], synced_mins: 9 },
        D { name: "search", project: "default", repo: "https://github.com/acme/search.git", path: "k8s", chart: None, rev: "77e0b5d3a1c2e4f6a8b0c1d2e3f4a5b6c7d8e9f0", dest: "search", health: "Missing", sync: "OutOfSync", op: None, resources: 0, app_set: None, children: &[], child_sets: &[], synced_mins: 180 },
        D { name: "docs", project: "default", repo: "https://github.com/acme/docs.git", path: "deploy", chart: None, rev: "e5d4c3b2a1f0e9d8c7b6a5f4e3d2c1b0a9f8e7d6", dest: "docs", health: "Suspended", sync: "Synced", op: None, resources: 5, app_set: None, children: &[], child_sets: &[], synced_mins: 1440 },
        D { name: "storefront-dev", project: "default", repo: "https://github.com/acme/storefront.git", path: "deploy/overlays/dev", chart: None, rev: "a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0", dest: "storefront-dev", health: "Healthy", sync: "Synced", op: None, resources: 11, app_set: Some("storefront"), children: &[], child_sets: &[], synced_mins: 2 },
        D { name: "storefront-staging", project: "default", repo: "https://github.com/acme/storefront.git", path: "deploy/overlays/staging", chart: None, rev: "a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0", dest: "storefront-staging", health: "Degraded", sync: "Synced", op: Some("Failed"), resources: 11, app_set: Some("storefront"), children: &[], child_sets: &[], synced_mins: 6 },
        D { name: "storefront-prod", project: "default", repo: "https://github.com/acme/storefront.git", path: "deploy/overlays/prod", chart: None, rev: "1f2e3d4c5b6a79880716a5b4c3d2e1f0a9b8c7d6", dest: "storefront", health: "Healthy", sync: "OutOfSync", op: None, resources: 13, app_set: Some("storefront"), children: &[], child_sets: &[], synced_mins: 35 },
        D { name: "kafka", project: "data", repo: "https://github.com/acme/data-platform.git", path: "kafka", chart: None, rev: "0a1b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3", dest: "kafka", health: "Healthy", sync: "Synced", op: None, resources: 24, app_set: None, children: &[], child_sets: &[], synced_mins: 18 },
        D { name: "clickhouse", project: "data", repo: "https://github.com/acme/data-platform.git", path: "clickhouse", chart: None, rev: "0a1b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3", dest: "analytics", health: "Progressing", sync: "OutOfSync", op: None, resources: 19, app_set: None, children: &[], child_sets: &[], synced_mins: 3 },
    ];

    apps.iter()
        .enumerate()
        .map(|(i, d)| {
            let mut resources: Vec<Value> = d
                .children
                .iter()
                .map(|c| json!({ "group": "argoproj.io", "kind": "Application", "namespace": "argocd", "name": c }))
                .chain(d.child_sets.iter().map(|c| {
                    json!({ "group": "argoproj.io", "kind": "ApplicationSet", "namespace": "argocd", "name": c })
                }))
                .collect();
            while resources.len() < d.resources {
                resources.push(json!({ "group": "", "kind": "ConfigMap", "name": format!("{}-{}", d.name, resources.len()) }));
            }
            let mut source = json!({ "repoURL": d.repo, "targetRevision": if d.chart.is_some() { d.rev } else { "main" } });
            match d.chart {
                Some(chart) => source["chart"] = json!(chart),
                None => source["path"] = json!(d.path),
            }
            let mut meta = json!({
                "name": d.name,
                "namespace": "argocd",
                "uid": format!("demo-argo-{i:02}"),
                "creationTimestamp": (now - chrono::Duration::days(40 - i as i64)).to_rfc3339(),
                "labels": {},
            });
            if let Some(set) = d.app_set {
                meta["ownerReferences"] = json!([{ "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet", "name": set, "uid": format!("demo-appset-{set}") }]);
            }
            let phase = match d.op {
                Some("Running") => "Running",
                Some(p) => p,
                None => "Succeeded",
            };
            let mut app = json!({
                "apiVersion": "argoproj.io/v1alpha1",
                "kind": "Application",
                "metadata": meta,
                "spec": {
                    "project": d.project,
                    "source": source,
                    "destination": { "server": "https://kubernetes.default.svc", "namespace": d.dest },
                    "syncPolicy": if d.name == "docs" { Value::Null } else { json!({ "automated": { "prune": true, "selfHeal": true } }) },
                },
                "status": {
                    "health": { "status": d.health },
                    "sync": { "status": d.sync, "revision": d.rev },
                    "resources": resources,
                    "operationState": { "phase": phase, "finishedAt": ago(d.synced_mins) },
                    "reconciledAt": ago(d.synced_mins.min(3)),
                },
            });
            if d.op == Some("Running") {
                app["operation"] = json!({ "sync": { "revision": d.rev } });
            }
            if d.op == Some("Failed") {
                app["status"]["conditions"] = json!([{ "type": "SyncError", "message": "Deployment storefront-web: readiness probe failed" }]);
            }
            row_from_app(app)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> ArgoGraph {
        let apps = demo_rows().iter().map(|r| parse_app(&r.raw_json)).collect();
        build_graph(apps)
    }

    #[test]
    fn parses_status_source_and_destination() {
        let rows = demo_rows();
        let monitoring = rows.iter().find(|r| r.name == "monitoring").unwrap();
        let app = parse_app(&monitoring.raw_json);
        assert_eq!(app.health, ArgoHealth::Progressing);
        assert_eq!(app.sync, ArgoSync::Synced);
        assert_eq!(app.source_kind, ArgoSourceKind::Helm);
        assert_eq!(app.path, "kube-prometheus-stack");
        assert_eq!(app.repo, "prometheus-community.github.io/helm-charts");
        assert_eq!(app.revision, "65.1.0");
        assert_eq!(app.dest_cluster, "in-cluster");
        assert_eq!(app.operation.as_deref(), Some("Running"));
        assert_eq!(app.resource_count, 112);
        assert_eq!(app.tone(), ArgoTone::Blue);

        let ext = parse_app(&rows.iter().find(|r| r.name == "external-dns").unwrap().raw_json);
        assert_eq!(ext.repo, "acme/gitops");
        assert_eq!(ext.revision, "9f2c1e4");
        assert_eq!(ext.source_kind, ArgoSourceKind::Directory);
        assert!(ext.auto_sync);
        assert_eq!(ext.tone(), ArgoTone::Mint);
    }

    #[test]
    fn tone_puts_failures_first() {
        let rows = demo_rows();
        let tone = |n: &str| parse_app(&rows.iter().find(|r| r.name == n).unwrap().raw_json).tone();
        assert_eq!(tone("storefront-staging"), ArgoTone::Rose);
        assert_eq!(tone("search"), ArgoTone::Violet);
        assert_eq!(tone("ingress-nginx"), ArgoTone::Peach);
        assert_eq!(tone("docs"), ArgoTone::Glass);
    }

    #[test]
    fn groups_by_app_set_parent_and_project() {
        let g = graph();
        let key_of = |name: &str| {
            g.groups
                .iter()
                .find(|gr| gr.apps.iter().any(|a| a.name == name))
                .map(|gr| (gr.key.clone(), gr.parent.clone(), gr.depth))
                .unwrap()
        };
        assert_eq!(key_of("platform"), (ArgoGroupKey::Project("platform".into()), None, 0));
        assert_eq!(
            key_of("cert-manager"),
            (ArgoGroupKey::Children("platform".into()), Some("platform".into()), 1)
        );
        assert_eq!(
            key_of("storefront-prod"),
            (ArgoGroupKey::AppSet("storefront".into()), Some("apps".into()), 1)
        );
        assert_eq!(key_of("kafka"), (ArgoGroupKey::Project("data".into()), None, 0));
        assert_eq!(g.app_count(), 15);
    }

    #[test]
    fn tracking_label_links_child_when_parent_lists_nothing() {
        let parent = json!({ "metadata": { "name": "root", "namespace": "argocd" } });
        let child = json!({ "metadata": { "name": "leaf", "namespace": "argocd",
            "labels": { "app.kubernetes.io/instance": "root" } } });
        let lonely = json!({ "metadata": { "name": "solo", "namespace": "argocd",
            "labels": { "app.kubernetes.io/instance": "solo" } } });
        let g = build_graph(vec![parse_app(&parent), parse_app(&child), parse_app(&lonely)]);
        let leaf = g.apps().find(|a| a.name == "leaf").unwrap();
        assert_eq!(leaf.parent.as_deref(), Some("root"));
        assert!(g.apps().find(|a| a.name == "solo").unwrap().parent.is_none());
    }

    #[test]
    fn cycles_do_not_hang() {
        let a = json!({ "metadata": { "name": "a" }, "status": { "resources": [{ "group": "argoproj.io", "kind": "Application", "name": "b" }] } });
        let b = json!({ "metadata": { "name": "b" }, "status": { "resources": [{ "group": "argoproj.io", "kind": "Application", "name": "a" }] } });
        let g = build_graph(vec![parse_app(&a), parse_app(&b)]);
        assert_eq!(g.app_count(), 2);
        let _ = layout(&g);
    }

    #[test]
    fn layout_puts_children_right_of_parents_without_overlap() {
        let g = graph();
        let l = layout(&g);
        assert_eq!(l.groups.len(), g.groups.len());
        assert_eq!(l.edges.len(), 3);
        for e in &l.edges {
            assert!(e.to.0 > e.from.0, "edge runs left to right");
        }
        for (i, a) in l.groups.iter().enumerate() {
            for b in &l.groups[i + 1..] {
                let (ra, rb) = (a.rect, b.rect);
                let apart = ra.x + ra.w <= rb.x
                    || rb.x + rb.w <= ra.x
                    || ra.y + ra.h <= rb.y
                    || rb.y + rb.h <= ra.y;
                assert!(apart, "groups overlap: {ra:?} {rb:?}");
            }
            for blk in &a.blocks {
                assert!(blk.x >= a.rect.x && blk.x + blk.w <= a.rect.x + a.rect.w);
                assert!(blk.y >= a.rect.y && blk.y + blk.h <= a.rect.y + a.rect.h);
            }
            assert!(a.rect.x + a.rect.w <= l.width && a.rect.y + a.rect.h <= l.height);
        }
    }

    #[test]
    fn short_names() {
        assert_eq!(short_repo("git@github.com:acme/gitops.git"), "acme/gitops");
        assert_eq!(short_repo("https://gitlab.com/group/sub/repo"), "sub/repo");
        assert_eq!(short_cluster("https://10.0.0.5:6443", ""), "10.0.0.5");
        assert_eq!(short_cluster("", "staging"), "staging");
    }
}
