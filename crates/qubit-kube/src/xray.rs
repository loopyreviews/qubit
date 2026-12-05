//! Xray: trees of related resources, built from a snapshot.
//! Deployment → ReplicaSets → Pods → containers + the ServiceAccount, ConfigMaps, Secrets and
//! PVCs each pod uses; StatefulSet / DaemonSet / Job → Pods; CronJob → Jobs → Pods;
//! Service → Endpoints + matching Pods; Ingress → Services (+ TLS Secrets).
//! References that point at nothing show up as missing (red).

use crate::types::*;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Ok,
    Warn,
    Error,
    Neutral,
}

#[derive(Clone, Debug)]
pub struct XrayNode {
    /// The view that holds this object (to open it in the inspector).
    pub kind: ResourceKind,
    /// `Deployment`, `Container`, `ConfigMap`, …
    pub kind_label: &'static str,
    pub name: String,
    pub namespace: Option<String>,
    /// Row uid in the snapshot; `None` for containers and missing references.
    pub uid: Option<String>,
    pub status: String,
    pub health: Health,
    pub missing: bool,
    pub children: Vec<XrayNode>,
}

impl XrayNode {
    /// Worst health in this subtree.
    pub fn worst(&self) -> Health {
        let mut h = self.health;
        for c in &self.children {
            let w = c.worst();
            if rank(w) > rank(h) {
                h = w;
            }
        }
        h
    }

    pub fn count(&self) -> usize {
        1 + self.children.iter().map(|c| c.count()).sum::<usize>()
    }

    /// Stable key for collapse state: `Kind/ns/name` joined down the path.
    pub fn key(&self) -> String {
        format!(
            "{}/{}/{}",
            self.kind_label,
            self.namespace.as_deref().unwrap_or(""),
            self.name
        )
    }
}

fn rank(h: Health) -> u8 {
    match h {
        Health::Neutral => 0,
        Health::Ok => 1,
        Health::Warn => 2,
        Health::Error => 3,
    }
}

/// Kinds Xray can start from.
pub const XRAY_ROOTS: [ResourceKind; 8] = [
    ResourceKind::Deployments,
    ResourceKind::StatefulSets,
    ResourceKind::DaemonSets,
    ResourceKind::CronJobs,
    ResourceKind::Jobs,
    ResourceKind::Pods,
    ResourceKind::Services,
    ResourceKind::Ingresses,
];

/// Build the forest for `root` kinds, optionally in one namespace.
pub fn build(snap: &ClusterSnapshot, root: ResourceKind, namespace: Option<&str>) -> Vec<XrayNode> {
    let mut rows: Vec<&ResourceRow> = snap
        .rows(root)
        .iter()
        .filter(|r| namespace.is_none_or(|ns| r.namespace.as_deref() == Some(ns)))
        .collect();
    rows.sort_by(|a, b| {
        a.namespace
            .cmp(&b.namespace)
            .then_with(|| a.name.cmp(&b.name))
    });
    let x = Xray { snap };
    rows.into_iter()
        .map(|r| match root {
            ResourceKind::Deployments => x.deployment(r),
            ResourceKind::StatefulSets
            | ResourceKind::DaemonSets
            | ResourceKind::ReplicaSets
            | ResourceKind::Jobs => x.controller(r),
            ResourceKind::CronJobs => x.cronjob(r),
            ResourceKind::Pods => x.pod(r),
            ResourceKind::Services => x.service(r),
            ResourceKind::Ingresses => x.ingress(r),
            _ => leaf(r),
        })
        .collect()
}

/// The tree rooted at one object (for an inspector-launched Xray).
pub fn build_one(snap: &ClusterSnapshot, row: &ResourceRow) -> XrayNode {
    let x = Xray { snap };
    match row.kind {
        ResourceKind::Deployments => x.deployment(row),
        ResourceKind::StatefulSets
        | ResourceKind::DaemonSets
        | ResourceKind::ReplicaSets
        | ResourceKind::Jobs => x.controller(row),
        ResourceKind::CronJobs => x.cronjob(row),
        ResourceKind::Pods => x.pod(row),
        ResourceKind::Services => x.service(row),
        ResourceKind::Ingresses => x.ingress(row),
        _ => leaf(row),
    }
}

struct Xray<'a> {
    snap: &'a ClusterSnapshot,
}

impl Xray<'_> {
    fn deployment(&self, d: &ResourceRow) -> XrayNode {
        let mut node = leaf(d);
        let rses: Vec<&ResourceRow> = self
            .snap
            .rows(ResourceKind::ReplicaSets)
            .iter()
            .filter(|rs| rs.namespace == d.namespace && owned_by(rs, "Deployment", &d.name))
            .collect();
        if rses.is_empty() {
            // No ReplicaSets loaded: hang pods straight off the deployment.
            node.children = self
                .snap
                .rows(ResourceKind::Pods)
                .iter()
                .filter(|p| {
                    p.namespace == d.namespace
                        && pod_deployment(p).as_deref() == Some(d.name.as_str())
                })
                .map(|p| self.pod(p))
                .collect();
        } else {
            let mut rses = rses;
            rses.sort_by_key(|rs| std::cmp::Reverse(rs.created_ts));
            for rs in rses {
                let child = self.controller(rs);
                let scaled_down = rs.replicas_desired.unwrap_or(0) == 0
                    && rs
                        .raw_json
                        .pointer("/spec/replicas")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0)
                        == 0;
                if scaled_down && child.children.is_empty() {
                    continue;
                }
                node.children.push(child);
            }
        }
        node
    }

    /// StatefulSet, DaemonSet, ReplicaSet, Job → its pods.
    fn controller(&self, w: &ResourceRow) -> XrayNode {
        let mut node = leaf(w);
        let owner_kind = kind_name(w.kind);
        node.children = self
            .snap
            .rows(ResourceKind::Pods)
            .iter()
            .filter(|p| p.namespace == w.namespace && owned_by(p, owner_kind, &w.name))
            .map(|p| self.pod(p))
            .collect();
        node
    }

    fn cronjob(&self, c: &ResourceRow) -> XrayNode {
        let mut node = leaf(c);
        node.children = self
            .snap
            .rows(ResourceKind::Jobs)
            .iter()
            .filter(|j| j.namespace == c.namespace && owned_by(j, "CronJob", &c.name))
            .map(|j| self.controller(j))
            .collect();
        node
    }

    fn pod(&self, p: &ResourceRow) -> XrayNode {
        let mut node = leaf(p);
        let o = &p.raw_json;
        let ns = p.namespace.clone();
        // Containers
        let statuses = o
            .pointer("/status/containerStatuses")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let specs = o
            .pointer("/spec/containers")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut containers: Vec<XrayNode> = specs
            .iter()
            .map(|c| {
                let name = c
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("container")
                    .to_string();
                let st = statuses
                    .iter()
                    .find(|s| s.get("name").and_then(|v| v.as_str()) == Some(name.as_str()));
                let summary = p.containers.iter().find(|s| s.name == name);
                let (status, health) = container_state(st, summary);
                XrayNode {
                    kind: ResourceKind::Pods,
                    kind_label: "Container",
                    name,
                    namespace: ns.clone(),
                    uid: Some(p.uid.clone()),
                    status: status.clone(),
                    health,
                    missing: false,
                    children: Vec::new(),
                }
            })
            .collect();
        if containers.is_empty() {
            containers = p
                .containers
                .iter()
                .map(|c| {
                    let (status, health) = container_state(None, Some(c));
                    XrayNode {
                        kind: ResourceKind::Pods,
                        kind_label: "Container",
                        name: c.name.clone(),
                        namespace: ns.clone(),
                        uid: Some(p.uid.clone()),
                        status,
                        health,
                        missing: false,
                        children: Vec::new(),
                    }
                })
                .collect();
        }
        node.children.extend(containers);
        // References
        let refs = pod_refs(o);
        if let Some(sa) = refs.service_account {
            node.children.push(self.reference(
                ResourceKind::ServiceAccounts,
                "ServiceAccount",
                &sa,
                ns.as_deref(),
            ));
        }
        for cm in refs.configmaps {
            node.children.push(self.reference(
                ResourceKind::ConfigMaps,
                "ConfigMap",
                &cm,
                ns.as_deref(),
            ));
        }
        for s in refs.secrets {
            node.children
                .push(self.reference(ResourceKind::Secrets, "Secret", &s, ns.as_deref()));
        }
        for c in refs.pvcs {
            node.children.push(self.reference(
                ResourceKind::Pvcs,
                "PersistentVolumeClaim",
                &c,
                ns.as_deref(),
            ));
        }
        node
    }

    fn service(&self, s: &ResourceRow) -> XrayNode {
        let mut node = leaf(s);
        if let Some(ep) = self
            .snap
            .rows(ResourceKind::Endpoints)
            .iter()
            .find(|e| e.name == s.name && e.namespace == s.namespace)
        {
            node.children.push(leaf(ep));
        }
        let pods = selected_pods(self.snap, s);
        let has_selector = s
            .raw_json
            .pointer("/spec/selector")
            .and_then(|v| v.as_object())
            .is_some_and(|m| !m.is_empty());
        node.children.extend(pods.into_iter().map(|p| {
            let mut pn = leaf(p);
            pn.children = self
                .pod(p)
                .children
                .into_iter()
                .filter(|c| c.kind_label == "Container")
                .collect();
            pn
        }));
        if has_selector
            && node.children.iter().all(|c| c.kind != ResourceKind::Pods)
            && s.status != "ExternalName"
        {
            node.health = Health::Warn;
            node.status = "No pods".into();
        }
        node
    }

    fn ingress(&self, i: &ResourceRow) -> XrayNode {
        let mut node = leaf(i);
        let ns = i.namespace.as_deref();
        let mut seen = BTreeSet::new();
        for svc in ingress_services(&i.raw_json) {
            if !seen.insert(svc.clone()) {
                continue;
            }
            match self
                .snap
                .rows(ResourceKind::Services)
                .iter()
                .find(|s| s.name == svc && s.namespace.as_deref() == ns)
            {
                Some(s) => node.children.push(self.service(s)),
                None => node
                    .children
                    .push(missing(ResourceKind::Services, "Service", &svc, ns)),
            }
        }
        for t in i
            .raw_json
            .pointer("/spec/tls")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            if let Some(sec) = t.get("secretName").and_then(|v| v.as_str()) {
                node.children
                    .push(self.reference(ResourceKind::Secrets, "Secret", sec, ns));
            }
        }
        if node.children.iter().any(|c| c.missing) {
            node.health = Health::Error;
        }
        node
    }

    fn reference(
        &self,
        kind: ResourceKind,
        label: &'static str,
        name: &str,
        ns: Option<&str>,
    ) -> XrayNode {
        match self
            .snap
            .rows(kind)
            .iter()
            .find(|r| r.name == name && (r.namespace.as_deref() == ns || !kind.is_namespaced()))
        {
            Some(r) => {
                let mut n = leaf(r);
                n.kind_label = label;
                n
            }
            None => {
                // Only call it missing when that kind was actually loaded.
                if self
                    .snap
                    .resources
                    .get(&kind)
                    .is_some_and(|v| !v.is_empty())
                {
                    missing(kind, label, name, ns)
                } else {
                    XrayNode {
                        kind,
                        kind_label: label,
                        name: name.into(),
                        namespace: ns.map(String::from),
                        uid: None,
                        status: String::new(),
                        health: Health::Neutral,
                        missing: false,
                        children: Vec::new(),
                    }
                }
            }
        }
    }
}

fn missing(kind: ResourceKind, label: &'static str, name: &str, ns: Option<&str>) -> XrayNode {
    XrayNode {
        kind,
        kind_label: label,
        name: name.into(),
        namespace: ns.map(String::from),
        uid: None,
        status: "Missing".into(),
        health: Health::Error,
        missing: true,
        children: Vec::new(),
    }
}

fn leaf(r: &ResourceRow) -> XrayNode {
    let (status, health) = row_health(r);
    XrayNode {
        kind: r.kind,
        kind_label: kind_name(r.kind),
        name: r.name.clone(),
        namespace: r.namespace.clone(),
        uid: Some(r.uid.clone()),
        status,
        health,
        missing: false,
        children: Vec::new(),
    }
}

pub fn kind_name(k: ResourceKind) -> &'static str {
    match k {
        ResourceKind::Pods => "Pod",
        ResourceKind::Deployments => "Deployment",
        ResourceKind::StatefulSets => "StatefulSet",
        ResourceKind::DaemonSets => "DaemonSet",
        ResourceKind::ReplicaSets => "ReplicaSet",
        ResourceKind::Jobs => "Job",
        ResourceKind::CronJobs => "CronJob",
        ResourceKind::Services => "Service",
        ResourceKind::Ingresses => "Ingress",
        ResourceKind::Endpoints => "Endpoints",
        ResourceKind::ConfigMaps => "ConfigMap",
        ResourceKind::Secrets => "Secret",
        ResourceKind::Pvcs => "PersistentVolumeClaim",
        ResourceKind::Pvs => "PersistentVolume",
        ResourceKind::ServiceAccounts => "ServiceAccount",
        ResourceKind::Nodes => "Node",
        ResourceKind::Namespaces => "Namespace",
        ResourceKind::Hpas => "HorizontalPodAutoscaler",
        ResourceKind::Roles => "Role",
        ResourceKind::ClusterRoles => "ClusterRole",
        ResourceKind::RoleBindings => "RoleBinding",
        ResourceKind::ClusterRoleBindings => "ClusterRoleBinding",
        ResourceKind::NetworkPolicies => "NetworkPolicy",
        ResourceKind::StorageClasses => "StorageClass",
        ResourceKind::Events => "Event",
        _ => "Object",
    }
}

/// Status text and colour for any row.
pub fn row_health(r: &ResourceRow) -> (String, Health) {
    match r.kind {
        ResourceKind::Pods => {
            let s = r.status.as_str();
            let h = match s {
                "Running" => {
                    let not_ready = r.containers.iter().any(|c| !c.ready)
                        || r.conditions
                            .iter()
                            .any(|c| c.type_ == "Ready" && c.status == "False");
                    if not_ready { Health::Warn } else { Health::Ok }
                }
                "Succeeded" | "Completed" => Health::Ok,
                "Pending" | "ContainerCreating" | "Terminating" | "PodInitializing" => Health::Warn,
                _ => Health::Error,
            };
            (s.to_string(), h)
        }
        ResourceKind::Deployments | ResourceKind::StatefulSets | ResourceKind::ReplicaSets => {
            let desired = r
                .replicas_desired
                .map(i64::from)
                .or_else(|| {
                    r.raw_json
                        .pointer("/spec/replicas")
                        .and_then(|v| v.as_i64())
                })
                .unwrap_or(1);
            let ready = r
                .replicas_ready
                .map(i64::from)
                .or_else(|| {
                    r.raw_json
                        .pointer("/status/readyReplicas")
                        .and_then(|v| v.as_i64())
                })
                .unwrap_or(0);
            let h = if ready >= desired {
                Health::Ok
            } else if ready == 0 {
                Health::Error
            } else {
                Health::Warn
            };
            (format!("{ready}/{desired}"), h)
        }
        ResourceKind::DaemonSets => {
            let d = r
                .raw_json
                .pointer("/status/desiredNumberScheduled")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let ready = r
                .raw_json
                .pointer("/status/numberReady")
                .and_then(|v| v.as_i64())
                .unwrap_or(d);
            (
                format!("{ready}/{d}"),
                if ready >= d {
                    Health::Ok
                } else if ready == 0 {
                    Health::Error
                } else {
                    Health::Warn
                },
            )
        }
        ResourceKind::Jobs => {
            let failed = r
                .raw_json
                .pointer("/status/failed")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let h = if failed > 0 || r.status.contains("Fail") {
                Health::Error
            } else {
                Health::Ok
            };
            (r.status.clone(), h)
        }
        ResourceKind::Endpoints => {
            let n: usize = r
                .raw_json
                .get("subsets")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|s| {
                            s.get("addresses")
                                .and_then(|v| v.as_array())
                                .map(|x| x.len())
                                .unwrap_or(0)
                        })
                        .sum()
                })
                .unwrap_or(0);
            if n == 0 {
                ("No addresses".into(), Health::Warn)
            } else {
                (
                    format!("{n} address{}", if n == 1 { "" } else { "es" }),
                    Health::Ok,
                )
            }
        }
        ResourceKind::Pvcs => {
            let h = if r.status == "Bound" {
                Health::Ok
            } else if r.status == "Lost" {
                Health::Error
            } else {
                Health::Warn
            };
            (r.status.clone(), h)
        }
        _ => (r.status.clone(), Health::Neutral),
    }
}

fn container_state(st: Option<&Value>, summary: Option<&ContainerSummary>) -> (String, Health) {
    if let Some(st) = st {
        let ready = st.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
        if let Some(state) = st
            .get("state")
            .and_then(|v| v.as_object())
            .and_then(|m| m.iter().next())
        {
            let reason = state.1.get("reason").and_then(|v| v.as_str());
            return match state.0.as_str() {
                "running" => (
                    "Running".into(),
                    if ready { Health::Ok } else { Health::Warn },
                ),
                "terminated" => {
                    let r = reason.unwrap_or("Terminated").to_string();
                    let h = if r == "Completed" {
                        Health::Ok
                    } else {
                        Health::Error
                    };
                    (r, h)
                }
                _ => {
                    let r = reason.unwrap_or("Waiting").to_string();
                    let h = if matches!(r.as_str(), "ContainerCreating" | "PodInitializing") {
                        Health::Warn
                    } else {
                        Health::Error
                    };
                    (r, h)
                }
            };
        }
    }
    match summary {
        Some(c) => {
            let h = if c.ready || c.state == "Completed" {
                Health::Ok
            } else if c.state == "Pending" || c.state == "ContainerCreating" {
                Health::Warn
            } else {
                Health::Error
            };
            (c.state.clone(), h)
        }
        None => ("Unknown".into(), Health::Neutral),
    }
}

/// Whether `r` is controlled by `kind/name` (owner references, or the row's owner summary).
pub fn owned_by(r: &ResourceRow, kind: &str, name: &str) -> bool {
    if let Some(refs) = r
        .raw_json
        .pointer("/metadata/ownerReferences")
        .and_then(|v| v.as_array())
        && !refs.is_empty()
    {
        return refs.iter().any(|o| {
            o.get("kind").and_then(|v| v.as_str()) == Some(kind)
                && o.get("name").and_then(|v| v.as_str()) == Some(name)
        });
    }
    r.owner.as_deref() == Some(&format!("{kind}/{name}"))
}

/// The Deployment a pod belongs to, through its ReplicaSet's pod-template-hash suffix.
fn pod_deployment(p: &ResourceRow) -> Option<String> {
    let owner = p
        .raw_json
        .pointer("/metadata/ownerReferences/0")
        .and_then(|o| {
            Some(format!(
                "{}/{}",
                o.get("kind")?.as_str()?,
                o.get("name")?.as_str()?
            ))
        })
        .or_else(|| p.owner.clone())?;
    let rs = owner.strip_prefix("ReplicaSet/")?;
    rs.rsplit_once('-').map(|(d, _)| d.to_string())
}

#[derive(Default, Debug)]
pub struct PodRefs {
    pub service_account: Option<String>,
    pub configmaps: Vec<String>,
    pub secrets: Vec<String>,
    pub pvcs: Vec<String>,
}

/// Every ConfigMap, Secret, PVC and ServiceAccount a pod (or pod template) spec names.
pub fn pod_refs(pod: &Value) -> PodRefs {
    let spec = pod.get("spec").unwrap_or(&Value::Null);
    let mut cms = BTreeSet::new();
    let mut secrets = BTreeSet::new();
    let mut pvcs = BTreeSet::new();
    let str_at = |v: &Value, p: &str| v.pointer(p).and_then(|x| x.as_str()).map(String::from);
    for v in spec
        .get("volumes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        if let Some(n) = str_at(&v, "/configMap/name") {
            cms.insert(n);
        }
        if let Some(n) = str_at(&v, "/secret/secretName") {
            secrets.insert(n);
        }
        if let Some(n) = str_at(&v, "/persistentVolumeClaim/claimName") {
            pvcs.insert(n);
        }
        for src in v
            .pointer("/projected/sources")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default()
        {
            if let Some(n) = str_at(&src, "/configMap/name") {
                cms.insert(n);
            }
            if let Some(n) = str_at(&src, "/secret/name") {
                secrets.insert(n);
            }
        }
    }
    let containers = ["containers", "initContainers", "ephemeralContainers"]
        .iter()
        .flat_map(|k| {
            spec.get(*k)
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
        });
    for c in containers {
        for e in c
            .get("envFrom")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            if let Some(n) = str_at(&e, "/configMapRef/name") {
                cms.insert(n);
            }
            if let Some(n) = str_at(&e, "/secretRef/name") {
                secrets.insert(n);
            }
        }
        for e in c
            .get("env")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            if let Some(n) = str_at(&e, "/valueFrom/configMapKeyRef/name") {
                cms.insert(n);
            }
            if let Some(n) = str_at(&e, "/valueFrom/secretKeyRef/name") {
                secrets.insert(n);
            }
        }
    }
    for s in spec
        .get("imagePullSecrets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        if let Some(n) = str_at(&s, "/name") {
            secrets.insert(n);
        }
    }
    PodRefs {
        service_account: str_at(spec, "/serviceAccountName")
            .or_else(|| str_at(spec, "/serviceAccount")),
        configmaps: cms.into_iter().collect(),
        secrets: secrets.into_iter().collect(),
        pvcs: pvcs.into_iter().collect(),
    }
}

/// Pods a Service's selector matches.
pub fn selected_pods<'a>(snap: &'a ClusterSnapshot, svc: &ResourceRow) -> Vec<&'a ResourceRow> {
    let Some(sel) = svc
        .raw_json
        .pointer("/spec/selector")
        .and_then(|v| v.as_object())
    else {
        return Vec::new();
    };
    if sel.is_empty() {
        return Vec::new();
    }
    snap.rows(ResourceKind::Pods)
        .iter()
        .filter(|p| p.namespace == svc.namespace)
        .filter(|p| {
            sel.iter().all(|(k, v)| {
                let want = v.as_str().unwrap_or_default();
                p.labels.iter().any(|(lk, lv)| lk == k && lv == want)
                    || p.raw_json
                        .pointer("/metadata/labels")
                        .and_then(|l| l.get(k))
                        .and_then(|x| x.as_str())
                        == Some(want)
            })
        })
        .collect()
}

/// Service names an Ingress routes to.
pub fn ingress_services(ing: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(n) = ing
        .pointer("/spec/defaultBackend/service/name")
        .and_then(|v| v.as_str())
    {
        out.push(n.to_string());
    }
    for r in ing
        .pointer("/spec/rules")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        for p in r
            .pointer("/http/paths")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            if let Some(n) = p.pointer("/backend/service/name").and_then(|v| v.as_str()) {
                out.push(n.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_snapshot;

    fn find<'a>(nodes: &'a [XrayNode], label: &str, name: &str) -> &'a XrayNode {
        nodes
            .iter()
            .find(|n| n.kind_label == label && n.name == name)
            .unwrap_or_else(|| {
                panic!(
                    "no {label} {name} in {:?}",
                    nodes
                        .iter()
                        .map(|n| (&n.kind_label, &n.name))
                        .collect::<Vec<_>>()
                )
            })
    }

    #[test]
    fn deployment_tree_reaches_pods_containers_and_config() {
        let snap = demo_snapshot();
        let forest = build(&snap, ResourceKind::Deployments, Some("production"));
        let gw = find(&forest, "Deployment", "api-gateway");
        let rs = find(&gw.children, "ReplicaSet", "api-gateway-7d9f4c8b6");
        assert_eq!(rs.children.len(), 3, "three pods");
        let pod = &rs.children[0];
        assert_eq!(pod.kind_label, "Pod");
        assert!(pod.children.iter().any(|c| c.kind_label == "Container"));
        find(&pod.children, "ServiceAccount", "api-gateway");
        find(&pod.children, "ConfigMap", "api-gateway-config");
        find(&pod.children, "Secret", "api-gateway-tls");
        // The scaled-down old ReplicaSet with no pods is left out.
        assert!(
            !gw.children
                .iter()
                .any(|c| c.name == "api-gateway-5c47b9d8f")
        );
        let checkout = find(&forest, "Deployment", "checkout-worker");
        assert_eq!(checkout.worst(), Health::Error);
    }

    #[test]
    fn ingress_flags_missing_services() {
        let snap = demo_snapshot();
        let forest = build(&snap, ResourceKind::Ingresses, None);
        let ing = find(&forest, "Ingress", "api-public");
        let svc = find(&ing.children, "Service", "api-gateway");
        assert!(
            svc.children
                .iter()
                .filter(|c| c.kind_label == "Pod")
                .count()
                == 3
        );
        let gone = find(&ing.children, "Service", "console-web");
        assert!(gone.missing);
        assert_eq!(ing.health, Health::Error);
    }

    #[test]
    fn cronjob_reaches_job_and_pod() {
        let snap = demo_snapshot();
        let forest = build(&snap, ResourceKind::CronJobs, None);
        let cj = find(&forest, "CronJob", "billing-reconciler");
        let job = find(&cj.children, "Job", "billing-reconciler-289102");
        assert_eq!(job.children.len(), 1);
    }

    #[test]
    fn services_without_pods_warn() {
        let snap = demo_snapshot();
        let forest = build(&snap, ResourceKind::Services, Some("production"));
        let legacy = find(&forest, "Service", "legacy-billing");
        assert_eq!(legacy.health, Health::Warn);
    }

    #[test]
    fn statefulset_pods_mount_their_claims() {
        let snap = demo_snapshot();
        let forest = build(&snap, ResourceKind::StatefulSets, Some("data-platform"));
        let pg = find(&forest, "StatefulSet", "postgres-cluster");
        assert_eq!(pg.children.len(), 2);
        assert!(pg.children.iter().any(|p| {
            p.children
                .iter()
                .any(|c| c.name == "data-postgres-cluster-1" && !c.missing)
        }));
    }
}
