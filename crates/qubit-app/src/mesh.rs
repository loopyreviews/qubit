//! Cluster mesh: several kubeconfig contexts shown as one. Each member is fetched on its own and
//! the latest listing of each is merged into one `ClusterSnapshot`, so every view (Overview, the
//! tables, the sidebar counts, the palette) reads the combined clusters without knowing about it.
//! Every row remembers which context it came from, so acting on it (logs, exec, edit, scale,
//! delete…) goes to that cluster.

use qubit_kube::{ClusterOverview, ClusterSnapshot, ResourceKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// `overview.context_name` of a merged snapshot starts with this, so it never equals a real
/// context's name (switching to a single context then starts from a clean slate).
pub const MESH_PREFIX: &str = "mesh:";

#[derive(Default)]
pub struct MeshState {
    /// Context indices in the mesh, the primary first. Under two members the mesh is off.
    pub members: Vec<usize>,
    /// The latest listing of each member.
    pub parts: HashMap<usize, ClusterSnapshot>,
    /// Members whose last fetch failed, with the error.
    pub errors: BTreeMap<usize, String>,
    /// Row uid → the member it came from.
    pub owner: Arc<HashMap<String, usize>>,
    /// The member the last row acted on belongs to: actions go there.
    pub route: Option<usize>,
}

impl MeshState {
    pub fn active(&self) -> bool {
        self.members.len() > 1
    }

    pub fn contains(&self, idx: usize) -> bool {
        self.members.contains(&idx)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Merge members' listings, in member order. Returns the combined snapshot and which member
/// each row came from. A uid seen twice (two copies of one cluster, synthesised uids) gets the
/// context name in front, so every row keeps a unique key.
pub fn merge(parts: &[(usize, &str, &ClusterSnapshot)]) -> (ClusterSnapshot, HashMap<String, usize>) {
    let mut out = ClusterSnapshot::default();
    let mut owner: HashMap<String, usize> = HashMap::new();
    let mut namespaces = BTreeSet::new();
    let mut versions: Vec<String> = Vec::new();
    let ov = &mut out.overview;
    ov.context_name = format!("{MESH_PREFIX}{}", parts.iter().map(|p| p.1).collect::<Vec<_>>().join("+"));
    ov.api_server = format!("{} clusters", parts.len());
    ov.is_demo = !parts.is_empty() && parts.iter().all(|p| p.2.overview.is_demo);

    for &(idx, name, snap) in parts {
        let o = &snap.overview;
        if !o.k8s_version.is_empty() && !versions.contains(&o.k8s_version) {
            versions.push(o.k8s_version.clone());
        }
        add_overview(ov, o);
        namespaces.extend(snap.namespaces.iter().cloned());
        out.fetched_at = match (out.fetched_at, snap.fetched_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        out.warnings.extend(snap.warnings.iter().map(|w| format!("{name}: {w}")));
        for (kind, rows) in &snap.resources {
            let dst = out.resources.entry(*kind).or_default();
            dst.reserve(rows.len());
            for row in rows {
                let mut row = row.clone();
                if owner.contains_key(&row.uid) {
                    row.uid = format!("{name}/{}", row.uid);
                }
                owner.insert(row.uid.clone(), idx);
                dst.push(row);
            }
        }
    }
    // Two versions at most, then a count: a mesh of many clusters would run the header long.
    out.overview.k8s_version = match versions.len() {
        0..=2 => versions.join(", "),
        n => format!("{}, {} +{}", versions[0], versions[1], n - 2),
    };
    out.overview.namespaces_total = namespaces.len();
    out.namespaces = namespaces.into_iter().collect();
    // The Overview's recent events read the list's head: newest first across every member.
    if let Some(evts) = out.resources.get_mut(&ResourceKind::Events) {
        evts.sort_by_key(|a| std::cmp::Reverse(a.created_ts));
    }
    (out, owner)
}

fn add_overview(sum: &mut ClusterOverview, o: &ClusterOverview) {
    sum.latency_ms = sum.latency_ms.max(o.latency_ms);
    sum.nodes_ready += o.nodes_ready;
    sum.nodes_total += o.nodes_total;
    sum.pods_running += o.pods_running;
    sum.pods_pending += o.pods_pending;
    sum.pods_failed += o.pods_failed;
    sum.pods_succeeded += o.pods_succeeded;
    sum.pods_total += o.pods_total;
    sum.deployments_ready += o.deployments_ready;
    sum.deployments_total += o.deployments_total;
    sum.daemonsets_ready += o.daemonsets_ready;
    sum.daemonsets_total += o.daemonsets_total;
    sum.statefulsets_ready += o.statefulsets_ready;
    sum.statefulsets_total += o.statefulsets_total;
    sum.services_total += o.services_total;
    sum.ingresses_total += o.ingresses_total;
    sum.helm_total += o.helm_total;
    sum.crds_total += o.crds_total;
    let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
    sum.cpu_capacity_cores = finite(sum.cpu_capacity_cores) + finite(o.cpu_capacity_cores);
    sum.mem_capacity_gib = finite(sum.mem_capacity_gib) + finite(o.mem_capacity_gib);
    sum.warning_events += o.warning_events;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(name: &str, pods: &[(&str, i64)], ns: &[&str]) -> ClusterSnapshot {
        let mut s = qubit_kube::demo_snapshot();
        s.overview.context_name = name.into();
        s.overview.pods_total = pods.len();
        s.overview.k8s_version = "v1.30".into();
        s.namespaces = ns.iter().map(|n| n.to_string()).collect();
        let template = s.rows(ResourceKind::Pods)[0].clone();
        let rows = pods
            .iter()
            .map(|(uid, ts)| {
                let mut r = template.clone();
                r.uid = uid.to_string();
                r.created_ts = *ts;
                r
            })
            .collect();
        s.resources.clear();
        s.resources.insert(ResourceKind::Pods, rows);
        s
    }

    #[test]
    fn merges_rows_counts_and_namespaces() {
        let a = snap("a", &[("p1", 1), ("p2", 2)], &["default", "x"]);
        let b = snap("b", &[("p3", 3)], &["default", "y"]);
        let (m, owner) = merge(&[(0, "a", &a), (4, "b", &b)]);
        assert_eq!(m.rows(ResourceKind::Pods).len(), 3);
        assert_eq!(m.overview.pods_total, 3);
        assert_eq!(m.namespaces, vec!["default", "x", "y"]);
        assert_eq!(m.overview.k8s_version, "v1.30");
        assert_eq!(owner["p1"], 0);
        assert_eq!(owner["p3"], 4);
        assert!(m.overview.context_name.starts_with(MESH_PREFIX));
    }

    #[test]
    fn duplicate_uids_stay_unique() {
        let a = snap("a", &[("same", 1)], &[]);
        let b = snap("b", &[("same", 1)], &[]);
        let (m, owner) = merge(&[(0, "a", &a), (1, "b", &b)]);
        let uids: Vec<_> = m.rows(ResourceKind::Pods).iter().map(|r| r.uid.as_str()).collect();
        assert_eq!(uids, vec!["same", "b/same"]);
        assert_eq!(owner["same"], 0);
        assert_eq!(owner["b/same"], 1);
    }
}

#[derive(Clone)]
pub struct MeshMarks {
    owner: Arc<HashMap<String, usize>>,
    looks: Arc<Vec<(qubit_kube::KubeContextInfo, Option<crate::clusters::ClusterLook>)>>,
}

impl MeshMarks {
    /// The squircle of the cluster `uid` came from.
    pub fn mark(&self, uid: &str, size: f32, t: &qubit_ui::QubitTheme) -> Option<gpui::AnyElement> {
        let (info, look) = self.looks.get(*self.owner.get(uid)?)?;
        Some(crate::clusters::squircle(info, look.as_ref(), size, t))
    }
}

// ---------- The workspace side: picking members, fetching, routing actions ----------

use crate::workspace::{CLUSTER_ERROR_TOAST, ToastAction, Workspace, tokio_rt};
use gpui::Context;
use std::time::Duration;

impl Workspace {
    /// Where actions go: the member the last row acted on belongs to, else the primary.
    pub(crate) fn mesh_target(&self) -> usize {
        match self.mesh.route {
            Some(i) if self.mesh.active() && self.mesh.contains(i) => i,
            _ => self.active_context_idx,
        }
    }

    /// The primary (or only) context is the demo cluster.
    pub(crate) fn primary_is_demo(&self) -> bool {
        self.contexts.get(self.active_context_idx).map(|c| c.is_demo).unwrap_or(true)
    }

    /// Everything in view is the demo cluster (no fetching needed).
    pub(crate) fn view_is_demo(&self) -> bool {
        if self.mesh.active() {
            return self.mesh.members.iter().all(|&i| self.contexts.get(i).is_some_and(|c| c.is_demo));
        }
        self.contexts.get(self.active_context_idx).map(|c| c.is_demo).unwrap_or(true)
    }

    /// What the view is called: the context; a mesh of two by both names; a bigger one by its
    /// size (the names don't fit in a title, the icons beside it show which).
    pub(crate) fn view_title(&self) -> String {
        if !self.mesh.active() {
            return self.primary_context_name();
        }
        if self.mesh.members.len() > 2 {
            return format!("{} clusters", self.mesh.members.len());
        }
        self.mesh
            .members
            .iter()
            .filter_map(|&i| self.contexts.get(i))
            .map(|c| self.context_label(&c.name))
            .collect::<Vec<_>>()
            .join(" + ")
    }

    /// For tables in a mesh: which member each row came from, and how each context looks, so
    /// every row can wear its cluster's squircle.
    pub(crate) fn mesh_marks(&self) -> Option<MeshMarks> {
        self.mesh.active().then(|| MeshMarks {
            owner: self.mesh.owner.clone(),
            looks: Arc::new(
                self.contexts.iter().map(|c| (c.clone(), self.cluster_look(&c.name).cloned())).collect(),
            ),
        })
    }

    /// Point actions at the cluster `uid` came from. A row from outside the merged snapshot
    /// (API discovery's generic tables read the primary) points them back at the primary.
    pub(crate) fn mesh_route_uid(&mut self, uid: &str) {
        if self.mesh.active() {
            self.mesh.route = self.mesh.owner.get(uid).copied();
        }
    }

    /// Point actions at the cluster of the selected rows. Rows from several clusters can't be
    /// acted on together: says so and returns false.
    pub(crate) fn mesh_route_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.mesh.active() {
            return true;
        }
        let mut owners: Vec<Option<usize>> = self
            .selected_uids
            .iter()
            .chain(self.selected_uid.iter().filter(|_| self.selected_uids.is_empty()))
            .map(|u| self.mesh.owner.get(u).copied())
            .collect();
        owners.sort();
        owners.dedup();
        if owners.len() > 1 {
            self.show_toast("Select rows from one cluster".into(), cx);
            return false;
        }
        if let Some(o) = owners.first() {
            self.mesh.route = *o;
        }
        true
    }

    /// Put back the mesh saved last time (or `QUBIT_MESH=a,b` for test runs), unless a context
    /// was asked for by name.
    pub(crate) fn mesh_restore(&mut self, context_requested: bool) {
        let names: Vec<String> = match std::env::var("QUBIT_MESH") {
            Ok(v) => v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            Err(_) if context_requested => return,
            Err(_) => self.settings.prefs.mesh_contexts.clone(),
        };
        let mut members: Vec<usize> = Vec::new();
        for n in &names {
            let found = if n == "demo" {
                self.contexts.iter().position(|c| c.is_demo)
            } else {
                self.contexts.iter().position(|c| &c.name == n)
            };
            if let Some(i) = found.filter(|i| !members.contains(i)) {
                members.push(i);
            }
        }
        if members.len() < 2 {
            return;
        }
        self.active_context_idx = members[0];
        self.mesh.members = members;
        self.snapshot = Default::default();
        self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
        self.loading = true;
    }

    /// Add a context to the view, or take it out. Taking out all but one leaves that one alone.
    pub(crate) fn toggle_mesh_member(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.contexts.len() {
            return;
        }
        let mut members = if self.mesh.active() { self.mesh.members.clone() } else { vec![self.active_context_idx] };
        if let Some(pos) = members.iter().position(|&m| m == idx) {
            if members.len() == 1 {
                return;
            }
            members.remove(pos);
        } else {
            members.push(idx);
        }
        if members.len() == 1 {
            self.switch_context(members[0], cx);
            return;
        }
        self.set_mesh(members, cx);
    }

    fn set_mesh(&mut self, members: Vec<usize>, cx: &mut Context<Self>) {
        let was_active = self.mesh.active();
        // Keep what's already listed: the single cluster in view, or the members staying.
        let mut parts = std::mem::take(&mut self.mesh.parts);
        if !was_active {
            let name = self.contexts.get(self.active_context_idx).map(|c| c.name.as_str());
            if name == Some(self.snapshot.overview.context_name.as_str()) {
                parts.insert(self.active_context_idx, std::mem::take(&mut self.snapshot));
            }
        }
        parts.retain(|i, _| members.contains(i));
        let mut errors = std::mem::take(&mut self.mesh.errors);
        errors.retain(|i, _| members.contains(i));
        self.mesh = MeshState { members, parts, errors, ..Default::default() };
        self.active_context_idx = self.mesh.members[0];
        self.selected_uid = None;
        self.selected_uids.clear();
        self.selection_anchor = None;
        self.log_task = None;
        self.stop_exec_session();
        self.telemetry_history.clear();
        self.forget_cluster_views();
        self.dismiss_toast_key(CLUSTER_ERROR_TOAST, cx);
        self.rebuild_mesh_snapshot();
        let names: Vec<String> =
            self.mesh.members.iter().filter_map(|&i| self.contexts.get(i)).map(|c| c.name.clone()).collect();
        self.settings_set(cx, move |p| p.mesh_contexts = names);
        self.refresh_cluster(cx);
    }

    /// The merged snapshot from each member's latest listing.
    fn rebuild_mesh_snapshot(&mut self) {
        let parts: Vec<(usize, &str, &qubit_kube::ClusterSnapshot)> = self
            .mesh
            .members
            .iter()
            .filter_map(|&i| Some((i, self.contexts.get(i)?.name.as_str(), self.mesh.parts.get(&i)?)))
            .collect();
        let (snap, owner) = merge(&parts);
        self.snapshot = snap;
        self.mesh.owner = Arc::new(owner);
        self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
        self.error = (!self.mesh.errors.is_empty()).then(|| {
            self.mesh
                .errors
                .iter()
                .map(|(i, e)| format!("{}: {e}", self.contexts.get(*i).map(|c| c.name.as_str()).unwrap_or("?")))
                .collect::<Vec<_>>()
                .join("\n")
        });
    }

    /// Fetch every member at once; each listing is merged in as it lands.
    pub(crate) fn refresh_mesh(&mut self, cx: &mut Context<Self>) {
        self.fetch_gen = self.fetch_gen.wrapping_add(1);
        let generation = self.fetch_gen;
        self.loading = self.mesh.parts.is_empty();
        self.fetching = true;
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(usize, anyhow::Result<qubit_kube::ClusterSnapshot>)>();
        for &idx in &self.mesh.members {
            let Some(info) = self.contexts.get(idx).cloned() else { continue };
            let tx = tx.clone();
            tokio_rt().spawn(async move {
                let (one_tx, mut one_rx) = tokio::sync::mpsc::unbounded_channel();
                let fetch = qubit_kube::fetch_cluster_refresh(&info.name, info.is_demo, true, one_tx);
                let forward = async {
                    while let Some(res) = one_rx.recv().await {
                        let _ = tx.send((idx, res));
                    }
                };
                futures::join!(fetch, forward);
            });
        }
        drop(tx);

        let mut pushed = false;
        self.fetch_task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let mut batch = Vec::new();
            let mut closed = false;
            loop {
                match rx.try_recv() {
                    Ok(item) => batch.push(item),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            if !batch.is_empty() {
                let replace_last = pushed;
                pushed = true;
                let ok = this.update(cx, |ws, cx| {
                    if ws.fetch_gen != generation {
                        return;
                    }
                    ws.loading = false;
                    for (idx, res) in batch {
                        ws.mesh_take_listing(idx, res, cx);
                    }
                    ws.rebuild_mesh_snapshot();
                    ws.ensure_full_row(cx);
                    ws.record_telemetry_sample(!replace_last);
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
                        ws.loading = false;
                        cx.notify();
                    }
                });
                break;
            }
        }));
    }

    /// One member's listing (or failure) arrived.
    fn mesh_take_listing(&mut self, idx: usize, res: anyhow::Result<qubit_kube::ClusterSnapshot>, cx: &mut Context<Self>) {
        match res {
            Ok(mut snap) => {
                // An early stage carries only the core kinds: keep the member's last rows for
                // the rest until its later stage lands, as a single cluster's refresh does.
                if let Some(old) = self.mesh.parts.get(&idx) {
                    let partial = !snap.resources.contains_key(&ResourceKind::Crds);
                    for (kind, rows) in &old.resources {
                        snap.resources.entry(*kind).or_insert_with(|| rows.clone());
                    }
                    if partial {
                        let (o, ov) = (&old.overview, &mut snap.overview);
                        ov.daemonsets_ready = o.daemonsets_ready;
                        ov.daemonsets_total = o.daemonsets_total;
                        ov.statefulsets_ready = o.statefulsets_ready;
                        ov.statefulsets_total = o.statefulsets_total;
                        ov.ingresses_total = o.ingresses_total;
                        ov.helm_total = o.helm_total;
                        ov.crds_total = o.crds_total;
                    }
                }
                self.mesh.parts.insert(idx, snap);
                if self.mesh.errors.remove(&idx).is_some() && self.mesh.errors.is_empty() {
                    self.dismiss_toast_key(CLUSTER_ERROR_TOAST, cx);
                }
            }
            Err(e) => {
                let text = format!("{e:#}");
                // A toast the first time a member fails; the pill's red dot stays while it does.
                if self.mesh.errors.insert(idx, text.clone()).is_none() {
                    let label = self.contexts.get(idx).map(|c| self.context_label(&c.name)).unwrap_or_default();
                    self.show_toast_error(
                        CLUSTER_ERROR_TOAST,
                        format!("Couldn't connect to {label}"),
                        text,
                        Some(ToastAction::RetryCluster),
                        cx,
                    );
                }
            }
        }
    }

    /// After the context list was read again: find the members by name, drop the gone ones.
    pub(crate) fn mesh_remap(&mut self, old: &[qubit_kube::KubeContextInfo]) {
        if !self.mesh.active() {
            return;
        }
        let map = |i: usize| old.get(i).and_then(|c| self.contexts.iter().position(|n| n.name == c.name));
        let members: Vec<usize> = self.mesh.members.iter().filter_map(|&i| map(i)).collect();
        let parts = std::mem::take(&mut self.mesh.parts).into_iter().filter_map(|(i, s)| Some((map(i)?, s))).collect();
        let errors = std::mem::take(&mut self.mesh.errors).into_iter().filter_map(|(i, e)| Some((map(i)?, e))).collect();
        let route = self.mesh.route.and_then(map);
        self.mesh = MeshState { members, parts, errors, route, ..Default::default() };
        if self.mesh.active() {
            self.active_context_idx = self.mesh.members[0];
            self.rebuild_mesh_snapshot();
        } else {
            if let Some(&only) = self.mesh.members.first() {
                self.active_context_idx = only;
            }
            self.mesh.clear();
        }
    }
}

// ---------- Drawing ----------

use gpui::{AnyElement, Hsla, IntoElement, ParentElement, Styled, div, prelude::*};
use qubit_ui::{QubitTheme, alpha, qubit_icon, spx as px};

impl Workspace {
    /// The context's squircle in the bar; a mesh's members overlap, the first on top, with a
    /// "+N" tile past three. `ring` is the surface behind, drawn around each to part them.
    pub(crate) fn render_view_squircles(&self, size: f32, ring: Hsla, t: &QubitTheme) -> AnyElement {
        if !self.mesh.active() {
            return self.context_squircle(self.active_context_idx, size, t);
        }
        const SHOWN: usize = 3;
        let step = size * 0.58;
        let n = self.mesh.members.len();
        let tiles = n.min(SHOWN) + usize::from(n > SHOWN);
        let border = 1.5;
        let tile = |i: usize, child: AnyElement| {
            div()
                .absolute()
                .top(px(-border))
                .left(px(i as f32 * step - border))
                .p(px(border))
                .rounded(px((size + border * 2.0) * 0.3))
                .bg(ring)
                .child(child)
        };
        let mut layers: Vec<AnyElement> = Vec::new();
        if n > SHOWN {
            layers.push(
                tile(
                    SHOWN,
                    div()
                        .size(px(size))
                        .rounded(px(size * 0.3))
                        .bg(alpha(t.ink, 0.12))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(size * 0.45))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.ink_soft)
                        .child(format!("+{}", n - SHOWN))
                        .into_any_element(),
                )
                .into_any_element(),
            );
        }
        // Painted last to first, so the first member sits on top.
        for (i, &idx) in self.mesh.members.iter().take(SHOWN).enumerate().rev() {
            layers.push(tile(i, self.context_squircle(idx, size, t)).into_any_element());
        }
        div()
            .relative()
            .flex_shrink_0()
            .h(px(size))
            .w(px(size + (tiles - 1) as f32 * step))
            .children(layers)
            .into_any_element()
    }

    /// A context's box in the picker: ticked while it's in view. Clicking it adds the context
    /// to the view or takes it out, leaving the picker open; clicking the row shows it alone.
    pub(crate) fn render_mesh_check(&self, idx: usize, on: bool, t: &QubitTheme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(("ctx-mesh", idx))
            .size(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(alpha(t.ink, 0.06)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_mesh_member(idx, cx);
                cx.notify();
            }))
            .child(
                div()
                    .size(px(15.0))
                    .rounded(px(4.5))
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|d| if on { d.bg(t.accent) } else { d.border(px(1.5)).border_color(alpha(t.ink, 0.3)) })
                    .when(on, |d| d.child(qubit_icon("check", 11.0, gpui::white()))),
            )
            .into_any_element()
    }
}
