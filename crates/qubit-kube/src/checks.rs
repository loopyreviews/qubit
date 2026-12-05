//! Checks: a cluster sanitizer in the spirit of k9s's Popeye. Pure lints over a snapshot
//! (plus PodDisruptionBudgets, which the snapshot doesn't carry), each finding tied to the
//! object it is about, with a 0–100 score and letter grade per section and overall.

use crate::types::*;
use crate::xray::{ingress_services, pod_refs, selected_pods};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warn,
    Error,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub severity: Severity,
    pub kind: ResourceKind,
    pub name: String,
    pub namespace: Option<String>,
    /// Row uid to open in the inspector.
    pub uid: String,
    /// The container or sub-object the finding is about, if any.
    pub subject: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub kind: ResourceKind,
    pub scanned: usize,
    pub findings: Vec<Finding>,
    pub score: u8,
}

impl Section {
    pub fn count(&self, s: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == s).count()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub sections: Vec<Section>,
    pub score: u8,
}

impl Report {
    pub fn grade(&self) -> char {
        grade(self.score)
    }
    pub fn count(&self, s: Severity) -> usize {
        self.sections.iter().map(|x| x.count(s)).sum()
    }
}

pub fn grade(score: u8) -> char {
    match score {
        90.. => 'A',
        80..=89 => 'B',
        70..=79 => 'C',
        60..=69 => 'D',
        50..=59 => 'E',
        _ => 'F',
    }
}

/// Run every check. `pdbs` are raw PodDisruptionBudget objects (empty when unknown: the
/// missing-PDB check is skipped then rather than flagging everything).
pub fn run(snap: &ClusterSnapshot, pdbs: Option<&[Value]>, namespace: Option<&str>) -> Report {
    let c = Ctx::new(snap, namespace);
    let mut sections = vec![
        c.section(ResourceKind::Pods, |r, out| c.pod(r, out)),
        c.section(ResourceKind::Deployments, |r, out| c.workload(r, pdbs, out)),
        c.section(ResourceKind::StatefulSets, |r, out| {
            c.workload(r, pdbs, out)
        }),
        c.section(ResourceKind::DaemonSets, |r, out| c.daemonset(r, out)),
        c.section(ResourceKind::Services, |r, out| c.service(r, out)),
        c.section(ResourceKind::Ingresses, |r, out| c.ingress(r, out)),
        c.section(ResourceKind::ConfigMaps, |r, out| c.configmap(r, out)),
        c.section(ResourceKind::Secrets, |r, out| c.secret(r, out)),
        c.section(ResourceKind::Pvcs, |r, out| c.pvc(r, out)),
        c.section(ResourceKind::ServiceAccounts, |r, out| {
            c.service_account(r, out)
        }),
        c.section(ResourceKind::Hpas, |r, out| c.hpa(r, out)),
    ];
    if namespace.is_none() {
        sections.insert(0, c.section(ResourceKind::Nodes, |r, out| c.node(r, out)));
    }
    sections.retain(|s| s.scanned > 0);
    let total: usize = sections.iter().map(|s| s.scanned).sum();
    let weighted: usize = sections.iter().map(|s| s.score as usize * s.scanned).sum();
    let score = weighted.checked_div(total).map_or(100, |v| v as u8);
    Report { sections, score }
}

struct Ctx<'a> {
    snap: &'a ClusterSnapshot,
    ns: Option<&'a str>,
    used_cms: BTreeSet<(String, String)>,
    used_secrets: BTreeSet<(String, String)>,
    used_pvcs: BTreeSet<(String, String)>,
    used_sas: BTreeSet<(String, String)>,
}

impl<'a> Ctx<'a> {
    fn new(snap: &'a ClusterSnapshot, ns: Option<&'a str>) -> Self {
        let mut c = Self {
            snap,
            ns,
            used_cms: BTreeSet::new(),
            used_secrets: BTreeSet::new(),
            used_pvcs: BTreeSet::new(),
            used_sas: BTreeSet::new(),
        };
        // Everything a pod, or a pod template that could start one, refers to.
        let mut templates: Vec<(String, Value)> = Vec::new();
        for p in snap.rows(ResourceKind::Pods) {
            templates.push((p.namespace.clone().unwrap_or_default(), p.raw_json.clone()));
        }
        for k in [
            ResourceKind::Deployments,
            ResourceKind::StatefulSets,
            ResourceKind::DaemonSets,
            ResourceKind::ReplicaSets,
            ResourceKind::Jobs,
        ] {
            for r in snap.rows(k) {
                if let Some(t) = r.raw_json.pointer("/spec/template") {
                    templates.push((r.namespace.clone().unwrap_or_default(), t.clone()));
                }
            }
        }
        for r in snap.rows(ResourceKind::CronJobs) {
            if let Some(t) = r.raw_json.pointer("/spec/jobTemplate/spec/template") {
                templates.push((r.namespace.clone().unwrap_or_default(), t.clone()));
            }
        }
        for (ns, t) in &templates {
            let refs = pod_refs(t);
            c.used_sas.insert((
                ns.clone(),
                refs.service_account.unwrap_or_else(|| "default".into()),
            ));
            c.used_cms
                .extend(refs.configmaps.into_iter().map(|n| (ns.clone(), n)));
            c.used_secrets
                .extend(refs.secrets.into_iter().map(|n| (ns.clone(), n)));
            c.used_pvcs
                .extend(refs.pvcs.into_iter().map(|n| (ns.clone(), n)));
        }
        // StatefulSet claim templates: `<template>-<sts>-<ordinal>`
        for s in snap.rows(ResourceKind::StatefulSets) {
            let ns = s.namespace.clone().unwrap_or_default();
            let n = s
                .raw_json
                .pointer("/spec/replicas")
                .and_then(|v| v.as_i64())
                .unwrap_or(1)
                .max(1);
            for t in s
                .raw_json
                .pointer("/spec/volumeClaimTemplates")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
            {
                if let Some(tn) = t.pointer("/metadata/name").and_then(|v| v.as_str()) {
                    for i in 0..n {
                        c.used_pvcs
                            .insert((ns.clone(), format!("{tn}-{}-{i}", s.name)));
                    }
                }
            }
        }
        for i in snap.rows(ResourceKind::Ingresses) {
            let ns = i.namespace.clone().unwrap_or_default();
            for t in i
                .raw_json
                .pointer("/spec/tls")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
            {
                if let Some(s) = t.get("secretName").and_then(|v| v.as_str()) {
                    c.used_secrets.insert((ns.clone(), s.to_string()));
                }
            }
        }
        for sa in snap.rows(ResourceKind::ServiceAccounts) {
            let ns = sa.namespace.clone().unwrap_or_default();
            for key in ["secrets", "imagePullSecrets"] {
                for s in sa
                    .raw_json
                    .get(key)
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
                {
                    if let Some(n) = s.get("name").and_then(|v| v.as_str()) {
                        c.used_secrets.insert((ns.clone(), n.to_string()));
                    }
                }
            }
        }
        c
    }

    fn section(
        &self,
        kind: ResourceKind,
        mut f: impl FnMut(&ResourceRow, &mut Vec<Finding>),
    ) -> Section {
        let mut findings = Vec::new();
        let mut scanned = 0;
        let mut points = 0.0;
        for r in self.snap.rows(kind) {
            if let Some(ns) = self.ns
                && kind.is_namespaced()
                && r.namespace.as_deref() != Some(ns)
            {
                continue;
            }
            scanned += 1;
            let before = findings.len();
            f(r, &mut findings);
            let worst = findings[before..]
                .iter()
                .map(|x: &Finding| x.severity)
                .max();
            points += match worst {
                None | Some(Severity::Info) => 1.0,
                Some(Severity::Warn) => 0.5,
                Some(Severity::Error) => 0.0,
            };
        }
        findings.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| a.namespace.cmp(&b.namespace))
                .then_with(|| a.name.cmp(&b.name))
        });
        let score = if scanned == 0 {
            100
        } else {
            ((points / scanned as f64) * 100.0).round() as u8
        };
        Section {
            kind,
            scanned,
            findings,
            score,
        }
    }

    fn push(
        out: &mut Vec<Finding>,
        r: &ResourceRow,
        sev: Severity,
        subject: Option<&str>,
        msg: impl Into<String>,
    ) {
        out.push(Finding {
            severity: sev,
            kind: r.kind,
            name: r.name.clone(),
            namespace: r.namespace.clone(),
            uid: r.uid.clone(),
            subject: subject.map(String::from),
            message: msg.into(),
        });
    }

    // ---------- Nodes ----------

    fn node(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let conds = conditions(r);
        match conds.get("Ready").map(String::as_str) {
            Some("True") => {}
            Some(_) => Self::push(out, r, Severity::Error, None, "Not ready"),
            None if r.status != "Ready" => Self::push(
                out,
                r,
                Severity::Error,
                None,
                format!("Status {}", r.status),
            ),
            None => {}
        }
        for p in [
            "MemoryPressure",
            "DiskPressure",
            "PIDPressure",
            "NetworkUnavailable",
        ] {
            if conds.get(p).map(String::as_str) == Some("True") {
                Self::push(out, r, Severity::Error, None, p.to_string());
            }
        }
        if r.raw_json
            .pointer("/spec/unschedulable")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            Self::push(out, r, Severity::Info, None, "Cordoned");
        }
        if let Some(u) = r.usage {
            if u.cpu_pct >= 90.0 {
                Self::push(
                    out,
                    r,
                    Severity::Warn,
                    None,
                    format!("CPU at {:.0}%", u.cpu_pct),
                );
            }
            if u.mem_pct >= 90.0 {
                Self::push(
                    out,
                    r,
                    Severity::Warn,
                    None,
                    format!("Memory at {:.0}%", u.mem_pct),
                );
            }
        }
    }

    // ---------- Pods ----------

    fn pod(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let o = &r.raw_json;
        let finished = matches!(r.status.as_str(), "Succeeded" | "Completed");
        match r.status.as_str() {
            "Running" => {
                let not_ready = r
                    .conditions
                    .iter()
                    .any(|c| c.type_ == "Ready" && c.status == "False")
                    || o.pointer("/status/containerStatuses")
                        .and_then(|v| v.as_array())
                        .is_some_and(|a| {
                            a.iter()
                                .any(|s| s.get("ready").and_then(|v| v.as_bool()) == Some(false))
                        });
                if not_ready {
                    Self::push(out, r, Severity::Error, None, "Running but not ready");
                }
            }
            "Pending" | "ContainerCreating" => {
                Self::push(out, r, Severity::Warn, None, r.status.to_string())
            }
            s if !finished => Self::push(out, r, Severity::Error, None, s.to_string()),
            _ => {}
        }
        let pod_sec = o
            .pointer("/spec/securityContext")
            .cloned()
            .unwrap_or(Value::Null);
        let spec_containers: Vec<Value> = ["initContainers", "containers"]
            .iter()
            .flat_map(|k| {
                o.pointer(&format!("/spec/{k}"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        let init_names: BTreeSet<String> = o
            .pointer("/spec/initContainers")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.get("name")?.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        for c in &spec_containers {
            let name = c
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("container");
            let is_init = init_names.contains(name);
            let image = c.get("image").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(msg) = image_tag_problem(image) {
                Self::push(out, r, Severity::Warn, Some(name), msg);
            }
            let sec = c.get("securityContext").cloned().unwrap_or(Value::Null);
            if sec.get("privileged").and_then(|v| v.as_bool()) == Some(true) {
                Self::push(out, r, Severity::Error, Some(name), "Privileged");
            }
            if may_run_as_root(&pod_sec, &sec) {
                Self::push(out, r, Severity::Warn, Some(name), "May run as root");
            }
            if is_init {
                continue;
            }
            let res = c.get("resources").cloned().unwrap_or(Value::Null);
            let has = |k: &str| {
                res.get(k).and_then(|v| v.as_object()).is_some_and(|m| {
                    m.values()
                        .any(|v| v.as_str().is_some_and(|s| !s.is_empty()) || v.is_number())
                })
            };
            if !has("requests") {
                Self::push(out, r, Severity::Warn, Some(name), "No resource requests");
            }
            if !has("limits") {
                Self::push(out, r, Severity::Info, Some(name), "No resource limits");
            }
            let live = c.get("livenessProbe").is_some();
            let ready = c.get("readinessProbe").is_some();
            match (live, ready) {
                (false, false) if !finished => {
                    Self::push(out, r, Severity::Warn, Some(name), "No probes")
                }
                (true, false) if !finished => {
                    Self::push(out, r, Severity::Info, Some(name), "No readiness probe")
                }
                (false, true) if !finished => {
                    Self::push(out, r, Severity::Info, Some(name), "No liveness probe")
                }
                _ => {}
            }
        }
        // Restarts, from container statuses or the row's summaries.
        let mut restarts: Vec<(String, i64)> = o
            .pointer("/status/containerStatuses")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|s| {
                        (
                            s.get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            s.get("restartCount").and_then(|v| v.as_i64()).unwrap_or(0),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if restarts.is_empty() {
            restarts = r
                .containers
                .iter()
                .map(|c| (c.name.clone(), c.restarts as i64))
                .collect();
        }
        for (name, n) in restarts {
            if n >= 10 {
                Self::push(
                    out,
                    r,
                    Severity::Error,
                    Some(&name),
                    format!("{n} restarts"),
                );
            } else if n >= 3 {
                Self::push(out, r, Severity::Warn, Some(&name), format!("{n} restarts"));
            }
        }
    }

    // ---------- Workloads ----------

    fn workload(&self, r: &ResourceRow, pdbs: Option<&[Value]>, out: &mut Vec<Finding>) {
        let o = &r.raw_json;
        let desired = r
            .replicas_desired
            .map(i64::from)
            .or_else(|| o.pointer("/spec/replicas").and_then(|v| v.as_i64()))
            .unwrap_or(1);
        let ready = r
            .replicas_ready
            .map(i64::from)
            .or_else(|| o.pointer("/status/readyReplicas").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        if desired > 0 && ready == 0 {
            Self::push(
                out,
                r,
                Severity::Error,
                None,
                format!("No replicas available (0/{desired})"),
            );
        } else if ready < desired {
            Self::push(
                out,
                r,
                Severity::Warn,
                None,
                format!("{} of {desired} replicas unavailable", desired - ready),
            );
        }
        if desired == 0 {
            Self::push(out, r, Severity::Info, None, "Scaled to zero");
        }
        if let Some(pdbs) = pdbs
            && desired > 1
            && !has_pdb(r, pdbs)
        {
            Self::push(out, r, Severity::Warn, None, "No PodDisruptionBudget");
        }
    }

    fn daemonset(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let o = &r.raw_json;
        let d = o
            .pointer("/status/desiredNumberScheduled")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let ready = o
            .pointer("/status/numberReady")
            .and_then(|v| v.as_i64())
            .unwrap_or(d);
        if d > 0 && ready == 0 {
            Self::push(
                out,
                r,
                Severity::Error,
                None,
                format!("No pods ready (0/{d})"),
            );
        } else if ready < d {
            Self::push(
                out,
                r,
                Severity::Warn,
                None,
                format!("{} of {d} pods not ready", d - ready),
            );
        }
        if o.pointer("/status/numberMisscheduled")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            > 0
        {
            Self::push(
                out,
                r,
                Severity::Warn,
                None,
                "Pods on nodes they shouldn't be on",
            );
        }
    }

    // ---------- Network ----------

    fn service(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let o = &r.raw_json;
        if o.pointer("/spec/type").and_then(|v| v.as_str()) == Some("ExternalName")
            || r.status == "ExternalName"
        {
            return;
        }
        let has_selector = o
            .pointer("/spec/selector")
            .and_then(|v| v.as_object())
            .is_some_and(|m| !m.is_empty());
        let ep_addrs = self
            .snap
            .rows(ResourceKind::Endpoints)
            .iter()
            .find(|e| e.name == r.name && e.namespace == r.namespace)
            .map(|e| {
                e.raw_json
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
                            .sum::<usize>()
                    })
                    .unwrap_or(0)
            });
        let pods = selected_pods(self.snap, r);
        if has_selector {
            if pods.is_empty() {
                Self::push(out, r, Severity::Error, None, "Selector matches no pods");
            } else if ep_addrs == Some(0) {
                Self::push(out, r, Severity::Warn, None, "No ready endpoints");
            }
        } else if ep_addrs.unwrap_or(0) == 0 {
            Self::push(out, r, Severity::Info, None, "No selector and no endpoints");
        }
    }

    fn ingress(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let ns = r.namespace.as_deref();
        let services_loaded = !self.snap.rows(ResourceKind::Services).is_empty();
        let mut seen = BTreeSet::new();
        for svc in ingress_services(&r.raw_json) {
            if !seen.insert(svc.clone()) {
                continue;
            }
            let exists = self
                .snap
                .rows(ResourceKind::Services)
                .iter()
                .any(|s| s.name == svc && s.namespace.as_deref() == ns);
            if services_loaded && !exists {
                Self::push(
                    out,
                    r,
                    Severity::Error,
                    Some(&svc),
                    format!("Service {svc} not found"),
                );
            }
        }
        let secrets_loaded = !self.snap.rows(ResourceKind::Secrets).is_empty();
        for t in r
            .raw_json
            .pointer("/spec/tls")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            if let Some(sec) = t.get("secretName").and_then(|v| v.as_str()) {
                let exists = self
                    .snap
                    .rows(ResourceKind::Secrets)
                    .iter()
                    .any(|s| s.name == sec && s.namespace.as_deref() == ns);
                if secrets_loaded && !exists {
                    Self::push(
                        out,
                        r,
                        Severity::Error,
                        Some(sec),
                        format!("TLS secret {sec} not found"),
                    );
                }
            }
        }
    }

    // ---------- Config ----------

    fn key(r: &ResourceRow) -> (String, String) {
        (r.namespace.clone().unwrap_or_default(), r.name.clone())
    }

    fn configmap(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        if r.name == "kube-root-ca.crt"
            || r.name.ends_with("-leader")
            || r.namespace.as_deref() == Some("kube-public")
        {
            return;
        }
        if !self.used_cms.contains(&Self::key(r)) {
            Self::push(out, r, Severity::Info, None, "Not used by any pod");
        }
    }

    fn secret(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let ty = r
            .raw_json
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or(&r.status);
        if ty.starts_with("helm.sh/")
            || ty == "kubernetes.io/service-account-token"
            || ty == "bootstrap.kubernetes.io/token"
        {
            return;
        }
        if r.raw_json
            .pointer("/metadata/ownerReferences")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
        {
            return;
        }
        if !self.used_secrets.contains(&Self::key(r)) {
            Self::push(
                out,
                r,
                Severity::Info,
                None,
                "Not used by any pod, ingress or service account",
            );
        }
    }

    // ---------- Storage ----------

    fn pvc(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let phase = r
            .raw_json
            .pointer("/status/phase")
            .and_then(|v| v.as_str())
            .unwrap_or(&r.status);
        match phase {
            "Bound" => {}
            "Lost" => Self::push(out, r, Severity::Error, None, "Lost its volume"),
            other => Self::push(out, r, Severity::Error, None, format!("Unbound ({other})")),
        }
        if !self.used_pvcs.contains(&Self::key(r)) {
            Self::push(out, r, Severity::Warn, None, "Not mounted by any pod");
        }
    }

    // ---------- Access ----------

    fn service_account(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        if r.name == "default" || r.namespace.as_deref() == Some("kube-system") {
            return;
        }
        if !self.used_sas.contains(&Self::key(r)) {
            Self::push(out, r, Severity::Info, None, "Not used by any pod");
        }
    }

    // ---------- Autoscaling ----------

    fn hpa(&self, r: &ResourceRow, out: &mut Vec<Finding>) {
        let o = &r.raw_json;
        let max = o.pointer("/spec/maxReplicas").and_then(|v| v.as_i64());
        let cur = o
            .pointer("/status/currentReplicas")
            .and_then(|v| v.as_i64());
        if let (Some(max), Some(cur)) = (max, cur)
            && cur >= max
        {
            Self::push(
                out,
                r,
                Severity::Warn,
                None,
                format!("At max replicas ({max})"),
            );
        }
        if let (Some(kind), Some(name)) = (
            o.pointer("/spec/scaleTargetRef/kind")
                .and_then(|v| v.as_str()),
            o.pointer("/spec/scaleTargetRef/name")
                .and_then(|v| v.as_str()),
        ) {
            let target_kind = match kind {
                "Deployment" => Some(ResourceKind::Deployments),
                "StatefulSet" => Some(ResourceKind::StatefulSets),
                "ReplicaSet" => Some(ResourceKind::ReplicaSets),
                _ => None,
            };
            if let Some(tk) = target_kind {
                let rows = self.snap.rows(tk);
                if !rows.is_empty()
                    && !rows
                        .iter()
                        .any(|w| w.name == name && w.namespace == r.namespace)
                {
                    Self::push(
                        out,
                        r,
                        Severity::Error,
                        Some(name),
                        format!("{kind} {name} not found"),
                    );
                }
            }
        }
    }
}

fn conditions(r: &ResourceRow) -> BTreeMap<String, String> {
    let mut m: BTreeMap<String, String> = r
        .conditions
        .iter()
        .map(|c| (c.type_.clone(), c.status.clone()))
        .collect();
    for c in r
        .raw_json
        .pointer("/status/conditions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        if let (Some(t), Some(s)) = (
            c.get("type").and_then(|v| v.as_str()),
            c.get("status").and_then(|v| v.as_str()),
        ) {
            m.insert(t.into(), s.into());
        }
    }
    m
}

/// `:latest` or no tag at all (digests are fine).
pub fn image_tag_problem(image: &str) -> Option<&'static str> {
    if image.is_empty() || image.contains('@') {
        return None;
    }
    let last = image.rsplit('/').next().unwrap_or(image);
    match last.split_once(':') {
        Some((_, "latest")) => Some("Uses the latest tag"),
        Some(_) => None,
        None => Some("No image tag"),
    }
}

fn may_run_as_root(pod: &Value, c: &Value) -> bool {
    let non_root = |v: &Value| v.get("runAsNonRoot").and_then(|x| x.as_bool());
    let user = |v: &Value| v.get("runAsUser").and_then(|x| x.as_i64());
    let nr = non_root(c).or(non_root(pod)).unwrap_or(false);
    let uid = user(c).or(user(pod));
    match uid {
        Some(0) => true,
        Some(_) => false,
        None => !nr,
    }
}

fn template_labels(r: &ResourceRow) -> BTreeMap<String, String> {
    let from = |p: &str| -> BTreeMap<String, String> {
        r.raw_json
            .pointer(p)
            .and_then(|v| v.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut l = from("/spec/template/metadata/labels");
    if l.is_empty() {
        l = from("/spec/selector/matchLabels");
    }
    l
}

fn has_pdb(r: &ResourceRow, pdbs: &[Value]) -> bool {
    let labels = template_labels(r);
    pdbs.iter().any(|p| {
        p.pointer("/metadata/namespace").and_then(|v| v.as_str()) == r.namespace.as_deref()
            && p.pointer("/spec/selector/matchLabels")
                .and_then(|v| v.as_object())
                .is_some_and(|sel| {
                    !sel.is_empty()
                        && sel
                            .iter()
                            .all(|(k, v)| labels.get(k).map(String::as_str) == v.as_str())
                })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_snapshot;
    use serde_json::json;

    fn row(kind: ResourceKind, status: &str, raw: Value) -> ResourceRow {
        let name = raw
            .pointer("/metadata/name")
            .and_then(|v| v.as_str())
            .unwrap_or("x")
            .to_string();
        let namespace = raw
            .pointer("/metadata/namespace")
            .and_then(|v| v.as_str())
            .map(String::from);
        let labels = raw
            .pointer("/metadata/labels")
            .and_then(|v| v.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                    .collect()
            })
            .unwrap_or_default();
        ResourceRow {
            uid: format!("{kind:?}-{name}"),
            kind,
            name,
            namespace,
            status: status.into(),
            subtitle: String::new(),
            age: "1d".into(),
            created_ts: 0,
            cells: vec![],
            usage: None,
            labels,
            annotations: vec![],
            containers: vec![],
            conditions: vec![],
            kv_data: vec![],
            is_secret: false,
            replicas_desired: raw
                .pointer("/spec/replicas")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32),
            replicas_ready: raw
                .pointer("/status/readyReplicas")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32),
            owner: None,
            event_message: None,
            crd_meta: None,
            raw_json: raw,
        }
    }

    fn fixture() -> ClusterSnapshot {
        let mut s = ClusterSnapshot::default();
        let good_container = json!({ "name": "web", "image": "nginx:1.27",
            "resources": { "requests": { "cpu": "10m" }, "limits": { "cpu": "100m" } },
            "readinessProbe": { "httpGet": { "port": 80 } }, "livenessProbe": { "httpGet": { "port": 80 } },
            "securityContext": { "runAsNonRoot": true },
            "envFrom": [{ "configMapRef": { "name": "web-config" } }] });
        s.resources.insert(ResourceKind::Pods, vec![
            row(ResourceKind::Pods, "Running", json!({ "metadata": { "name": "web-1", "namespace": "shop", "labels": { "app": "web" } },
                "spec": { "serviceAccountName": "web", "containers": [good_container.clone()], "volumes": [{ "name": "d", "persistentVolumeClaim": { "claimName": "data" } }] },
                "status": { "containerStatuses": [{ "name": "web", "ready": true, "restartCount": 0 }] } })),
            row(ResourceKind::Pods, "Running", json!({ "metadata": { "name": "bad-1", "namespace": "shop", "labels": { "app": "bad" } },
                "spec": { "containers": [{ "name": "app", "image": "busybox:latest", "securityContext": { "privileged": true } }, { "name": "side", "image": "envoy" }] },
                "status": { "containerStatuses": [{ "name": "app", "ready": false, "restartCount": 12 }, { "name": "side", "ready": true, "restartCount": 4 }] } })),
        ]);
        s.resources.insert(ResourceKind::Deployments, vec![
            row(ResourceKind::Deployments, "Available", json!({ "metadata": { "name": "web", "namespace": "shop" },
                "spec": { "replicas": 2, "selector": { "matchLabels": { "app": "web" } }, "template": { "metadata": { "labels": { "app": "web" } }, "spec": { "serviceAccountName": "web", "containers": [good_container] } } },
                "status": { "readyReplicas": 2 } })),
            row(ResourceKind::Deployments, "Degraded", json!({ "metadata": { "name": "bad", "namespace": "shop" },
                "spec": { "replicas": 3, "template": { "metadata": { "labels": { "app": "bad" } } } }, "status": { "readyReplicas": 0 } })),
        ]);
        s.resources.insert(ResourceKind::Services, vec![
            row(ResourceKind::Services, "ClusterIP", json!({ "metadata": { "name": "web", "namespace": "shop" }, "spec": { "selector": { "app": "web" } } })),
            row(ResourceKind::Services, "ClusterIP", json!({ "metadata": { "name": "ghost", "namespace": "shop" }, "spec": { "selector": { "app": "nothing" } } })),
        ]);
        s.resources.insert(ResourceKind::Ingresses, vec![
            row(ResourceKind::Ingresses, "Active", json!({ "metadata": { "name": "shop", "namespace": "shop" },
                "spec": { "rules": [{ "http": { "paths": [{ "backend": { "service": { "name": "web" } } }, { "backend": { "service": { "name": "missing-api" } } }] } }] } })),
        ]);
        s.resources.insert(
            ResourceKind::ConfigMaps,
            vec![
                row(
                    ResourceKind::ConfigMaps,
                    "Active",
                    json!({ "metadata": { "name": "web-config", "namespace": "shop" } }),
                ),
                row(
                    ResourceKind::ConfigMaps,
                    "Active",
                    json!({ "metadata": { "name": "orphan", "namespace": "shop" } }),
                ),
                row(
                    ResourceKind::ConfigMaps,
                    "Active",
                    json!({ "metadata": { "name": "kube-root-ca.crt", "namespace": "shop" } }),
                ),
            ],
        );
        s.resources.insert(ResourceKind::Pvcs, vec![
            row(ResourceKind::Pvcs, "Bound", json!({ "metadata": { "name": "data", "namespace": "shop" }, "status": { "phase": "Bound" } })),
            row(ResourceKind::Pvcs, "Pending", json!({ "metadata": { "name": "stuck", "namespace": "shop" }, "status": { "phase": "Pending" } })),
        ]);
        s.resources.insert(
            ResourceKind::ServiceAccounts,
            vec![
                row(
                    ResourceKind::ServiceAccounts,
                    "Active",
                    json!({ "metadata": { "name": "web", "namespace": "shop" } }),
                ),
                row(
                    ResourceKind::ServiceAccounts,
                    "Active",
                    json!({ "metadata": { "name": "unused", "namespace": "shop" } }),
                ),
                row(
                    ResourceKind::ServiceAccounts,
                    "Active",
                    json!({ "metadata": { "name": "default", "namespace": "shop" } }),
                ),
            ],
        );
        s.resources.insert(ResourceKind::Hpas, vec![
            row(ResourceKind::Hpas, "Active", json!({ "metadata": { "name": "web", "namespace": "shop" },
                "spec": { "maxReplicas": 2, "scaleTargetRef": { "kind": "Deployment", "name": "web" } }, "status": { "currentReplicas": 2 } })),
        ]);
        let mut node = row(
            ResourceKind::Nodes,
            "NotReady",
            json!({ "metadata": { "name": "n1" },
            "status": { "conditions": [{ "type": "Ready", "status": "False" }, { "type": "MemoryPressure", "status": "True" }] } }),
        );
        node.status = "NotReady".into();
        s.resources.insert(ResourceKind::Nodes, vec![node]);
        s
    }

    fn msgs(r: &Report, kind: ResourceKind, name: &str) -> Vec<(Severity, String)> {
        r.sections
            .iter()
            .filter(|s| s.kind == kind)
            .flat_map(|s| s.findings.iter())
            .filter(|f| f.name == name)
            .map(|f| {
                (
                    f.severity,
                    format!(
                        "{}{}",
                        f.subject
                            .as_deref()
                            .map(|s| format!("{s}: "))
                            .unwrap_or_default(),
                        f.message
                    ),
                )
            })
            .collect()
    }

    #[test]
    fn healthy_objects_have_no_findings() {
        let pdbs = vec![
            json!({ "metadata": { "name": "web", "namespace": "shop" }, "spec": { "selector": { "matchLabels": { "app": "web" } } } }),
        ];
        let r = run(&fixture(), Some(&pdbs), None);
        assert!(
            msgs(&r, ResourceKind::Pods, "web-1").is_empty(),
            "{:?}",
            msgs(&r, ResourceKind::Pods, "web-1")
        );
        assert!(msgs(&r, ResourceKind::Deployments, "web").is_empty());
        assert!(msgs(&r, ResourceKind::Services, "web").is_empty());
        assert!(msgs(&r, ResourceKind::ConfigMaps, "web-config").is_empty());
        assert!(msgs(&r, ResourceKind::ConfigMaps, "kube-root-ca.crt").is_empty());
        assert!(msgs(&r, ResourceKind::Pvcs, "data").is_empty());
        assert!(msgs(&r, ResourceKind::ServiceAccounts, "web").is_empty());
        assert!(msgs(&r, ResourceKind::ServiceAccounts, "default").is_empty());
    }

    #[test]
    fn flags_container_hygiene() {
        let r = run(&fixture(), Some(&[]), None);
        let m = msgs(&r, ResourceKind::Pods, "bad-1");
        let has = |s: Severity, t: &str| m.iter().any(|(sev, msg)| *sev == s && msg == t);
        assert!(has(Severity::Warn, "app: Uses the latest tag"), "{m:?}");
        assert!(has(Severity::Warn, "side: No image tag"), "{m:?}");
        assert!(has(Severity::Error, "app: Privileged"));
        assert!(has(Severity::Warn, "app: May run as root"));
        assert!(has(Severity::Warn, "app: No resource requests"));
        assert!(has(Severity::Info, "app: No resource limits"));
        assert!(has(Severity::Warn, "app: No probes"));
        assert!(has(Severity::Error, "app: 12 restarts"));
        assert!(has(Severity::Warn, "side: 4 restarts"));
        assert!(has(Severity::Error, "Running but not ready"));
    }

    #[test]
    fn flags_workloads_network_storage_and_access() {
        let r = run(&fixture(), Some(&[]), None);
        assert!(
            msgs(&r, ResourceKind::Deployments, "bad")
                .iter()
                .any(|(s, m)| *s == Severity::Error && m.starts_with("No replicas available"))
        );
        assert!(
            msgs(&r, ResourceKind::Deployments, "web")
                .iter()
                .any(|(s, m)| *s == Severity::Warn && m == "No PodDisruptionBudget")
        );
        assert!(
            msgs(&r, ResourceKind::Services, "ghost")
                .iter()
                .any(|(s, m)| *s == Severity::Error && m == "Selector matches no pods")
        );
        assert!(
            msgs(&r, ResourceKind::Ingresses, "shop")
                .iter()
                .any(|(s, m)| *s == Severity::Error && m.contains("missing-api"))
        );
        assert!(
            msgs(&r, ResourceKind::ConfigMaps, "orphan")
                .iter()
                .any(|(s, _)| *s == Severity::Info)
        );
        assert!(
            msgs(&r, ResourceKind::Pvcs, "stuck")
                .iter()
                .any(|(s, m)| *s == Severity::Error && m.starts_with("Unbound"))
        );
        assert!(
            msgs(&r, ResourceKind::Pvcs, "stuck")
                .iter()
                .any(|(s, m)| *s == Severity::Warn && m == "Not mounted by any pod")
        );
        assert!(
            msgs(&r, ResourceKind::ServiceAccounts, "unused")
                .iter()
                .any(|(s, _)| *s == Severity::Info)
        );
        assert!(
            msgs(&r, ResourceKind::Hpas, "web")
                .iter()
                .any(|(s, m)| *s == Severity::Warn && m.starts_with("At max"))
        );
        let node = msgs(&r, ResourceKind::Nodes, "n1");
        assert!(
            node.iter()
                .any(|(s, m)| *s == Severity::Error && m == "Not ready")
        );
        assert!(
            node.iter()
                .any(|(s, m)| *s == Severity::Error && m == "MemoryPressure")
        );
    }

    #[test]
    fn scores_and_namespace_scope() {
        let r = run(&fixture(), None, None);
        let pods = r
            .sections
            .iter()
            .find(|s| s.kind == ResourceKind::Pods)
            .unwrap();
        assert_eq!(pods.scanned, 2);
        assert_eq!(pods.score, 50, "one clean pod, one with errors");
        assert!(r.score < 100);
        // Without PDBs we don't guess.
        assert!(
            !msgs(&r, ResourceKind::Deployments, "web")
                .iter()
                .any(|(_, m)| m == "No PodDisruptionBudget")
        );
        let scoped = run(&fixture(), None, Some("elsewhere"));
        assert!(scoped.sections.is_empty());
        assert_eq!(scoped.score, 100);
        assert_eq!(grade(95), 'A');
        assert_eq!(grade(42), 'F');
    }

    #[test]
    fn demo_cluster_has_a_mixed_report() {
        let snap = demo_snapshot();
        let pdbs = crate::discovery::demo_objects(
            &crate::discovery::demo_api_kinds()
                .into_iter()
                .find(|k| k.plural == "poddisruptionbudgets")
                .unwrap(),
        );
        let r = run(&snap, Some(&pdbs), None);
        assert!(r.count(Severity::Error) > 0);
        assert!(r.count(Severity::Warn) > 0);
        assert!(r.score > 30 && r.score < 95, "score {}", r.score);
        assert!(
            msgs(&r, ResourceKind::Ingresses, "api-public")
                .iter()
                .any(|(_, m)| m.contains("console-web"))
        );
        assert!(
            msgs(&r, ResourceKind::Deployments, "api-gateway").is_empty(),
            "{:?}",
            msgs(&r, ResourceKind::Deployments, "api-gateway")
        );
    }
}
