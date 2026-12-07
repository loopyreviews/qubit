//! Unified Kubernetes resource models for blazing-fast virtualized GPUI rendering.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ResourceGroup {
    Cluster,
    Workloads,
    Network,
    Config,
    Storage,
    Access,
    Extensions,
    GitOps,
}

impl ResourceGroup {
    pub const ALL: [ResourceGroup; 8] = [
        ResourceGroup::Cluster,
        ResourceGroup::Workloads,
        ResourceGroup::Network,
        ResourceGroup::Config,
        ResourceGroup::Storage,
        ResourceGroup::Access,
        ResourceGroup::Extensions,
        ResourceGroup::GitOps,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cluster => "Cluster",
            Self::Workloads => "Workloads",
            Self::Network => "Network",
            Self::Config => "Config",
            Self::Storage => "Storage",
            Self::Access => "Access Control",
            Self::Extensions => "Helm & CRDs",
            Self::GitOps => "GitOps",
        }
    }

    pub fn kinds(self) -> &'static [ResourceKind] {
        match self {
            Self::Cluster => &[
                ResourceKind::Overview,
                ResourceKind::Nodes,
                ResourceKind::Namespaces,
                ResourceKind::Events,
                ResourceKind::Xray,
                ResourceKind::Checks,
            ],
            Self::Workloads => &[
                ResourceKind::Pods,
                ResourceKind::Deployments,
                ResourceKind::DaemonSets,
                ResourceKind::StatefulSets,
                ResourceKind::ReplicaSets,
                ResourceKind::Jobs,
                ResourceKind::CronJobs,
            ],
            Self::Network => &[
                ResourceKind::Services,
                ResourceKind::Forwards,
                ResourceKind::Ingresses,
                ResourceKind::Endpoints,
                ResourceKind::NetworkPolicies,
                ResourceKind::PortForwards,
            ],
            Self::Config => &[
                ResourceKind::ConfigMaps,
                ResourceKind::Secrets,
                ResourceKind::Hpas,
            ],
            Self::Storage => &[
                ResourceKind::Pvcs,
                ResourceKind::Pvs,
                ResourceKind::StorageClasses,
            ],
            Self::Access => &[
                ResourceKind::ServiceAccounts,
                ResourceKind::Roles,
                ResourceKind::ClusterRoles,
                ResourceKind::RoleBindings,
                ResourceKind::ClusterRoleBindings,
                ResourceKind::Permissions,
            ],
            Self::Extensions => &[
                ResourceKind::HelmReleases,
                ResourceKind::Crds,
                ResourceKind::ApiResources,
            ],
            Self::GitOps => &[ResourceKind::ArgoApps],
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ResourceKind {
    Overview,
    Nodes,
    Namespaces,
    Events,
    Pods,
    Deployments,
    DaemonSets,
    StatefulSets,
    ReplicaSets,
    Jobs,
    CronJobs,
    Services,
    Ingresses,
    Endpoints,
    NetworkPolicies,
    ConfigMaps,
    Secrets,
    Hpas,
    Pvcs,
    Pvs,
    StorageClasses,
    ServiceAccounts,
    Roles,
    ClusterRoles,
    RoleBindings,
    ClusterRoleBindings,
    HelmReleases,
    Crds,
    ArgoApps,
    /// Qubit's own list of active port forwards (not an API kind).
    PortForwards,
    /// Every kind the API server serves, grouped by API group (discovery).
    ApiResources,
    /// Instances of one discovered kind (the generic table; which kind lives in the app state).
    Dynamic,
    /// Tree of related resources.
    Xray,
    /// Cluster sanitizer report (k9s Popeye).
    Checks,
    /// Effective RBAC rules for a subject, and who is bound to a role.
    Permissions,
    /// Qubit's own port forwards (not a cluster resource).
    Forwards,
}

impl ResourceKind {
    pub const ALL_TABLE_KINDS: [ResourceKind; 27] = [
        ResourceKind::Nodes,
        ResourceKind::Namespaces,
        ResourceKind::Events,
        ResourceKind::Pods,
        ResourceKind::Deployments,
        ResourceKind::DaemonSets,
        ResourceKind::StatefulSets,
        ResourceKind::ReplicaSets,
        ResourceKind::Jobs,
        ResourceKind::CronJobs,
        ResourceKind::Services,
        ResourceKind::Ingresses,
        ResourceKind::Endpoints,
        ResourceKind::NetworkPolicies,
        ResourceKind::ConfigMaps,
        ResourceKind::Secrets,
        ResourceKind::Hpas,
        ResourceKind::Pvcs,
        ResourceKind::Pvs,
        ResourceKind::StorageClasses,
        ResourceKind::ServiceAccounts,
        ResourceKind::Roles,
        ResourceKind::ClusterRoles,
        ResourceKind::RoleBindings,
        ResourceKind::ClusterRoleBindings,
        ResourceKind::HelmReleases,
        ResourceKind::Crds,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Forwards => ".qubit Forwards",
            Self::Nodes => "Nodes",
            Self::Namespaces => "Namespaces",
            Self::Events => "Events",
            Self::Pods => "Pods",
            Self::Deployments => "Deployments",
            Self::DaemonSets => "DaemonSets",
            Self::StatefulSets => "StatefulSets",
            Self::ReplicaSets => "ReplicaSets",
            Self::Jobs => "Jobs",
            Self::CronJobs => "CronJobs",
            Self::Services => "Services",
            Self::Ingresses => "Ingresses",
            Self::Endpoints => "Endpoints",
            Self::NetworkPolicies => "Network Policies",
            Self::ConfigMaps => "ConfigMaps",
            Self::Secrets => "Secrets",
            Self::Hpas => "Autoscalers (HPA)",
            Self::Pvcs => "Volume Claims",
            Self::Pvs => "Persistent Volumes",
            Self::StorageClasses => "Storage Classes",
            Self::ServiceAccounts => "Service Accounts",
            Self::Roles => "Roles",
            Self::ClusterRoles => "Cluster Roles",
            Self::RoleBindings => "Role Bindings",
            Self::ClusterRoleBindings => "Cluster Role Bindings",
            Self::HelmReleases => "Helm Releases",
            Self::Crds => "Custom Resources",
            Self::ArgoApps => "Argo CD",
            Self::PortForwards => "Port Forwards",
            Self::ApiResources => "API Resources",
            Self::Dynamic => "Resources",
            Self::Xray => "Xray",
            Self::Checks => "Checks",
            Self::Permissions => "Permissions",
        }
    }

    pub fn kubectl_name(self) -> &'static str {
        match self {
            Self::Overview => "all",
            Self::Forwards => "portforward",
            Self::Nodes => "nodes",
            Self::Namespaces => "namespaces",
            Self::Events => "events",
            Self::Pods => "pods",
            Self::Deployments => "deployments",
            Self::DaemonSets => "daemonsets",
            Self::StatefulSets => "statefulsets",
            Self::ReplicaSets => "replicasets",
            Self::Jobs => "jobs",
            Self::CronJobs => "cronjobs",
            Self::Services => "services",
            Self::Ingresses => "ingresses",
            Self::Endpoints => "endpoints",
            Self::NetworkPolicies => "networkpolicies",
            Self::ConfigMaps => "configmaps",
            Self::Secrets => "secrets",
            Self::Hpas => "hpa",
            Self::Pvcs => "pvc",
            Self::Pvs => "pv",
            Self::StorageClasses => "storageclasses",
            Self::ServiceAccounts => "serviceaccounts",
            Self::Roles => "roles",
            Self::ClusterRoles => "clusterroles",
            Self::RoleBindings => "rolebindings",
            Self::ClusterRoleBindings => "clusterrolebindings",
            Self::HelmReleases => "secrets",
            Self::Crds => "crd",
            Self::ArgoApps => "applications.argoproj.io",
            Self::PortForwards => "portforwards",
            Self::ApiResources => "api-resources",
            Self::Dynamic => "dynamic",
            Self::Xray => "xray",
            Self::Checks => "checks",
            Self::Permissions => "rbac",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Overview => "gauge",
            Self::Forwards => "arrows-exchange",
            Self::Nodes => "server",
            Self::Namespaces => "folder",
            Self::Events => "activity",
            Self::Pods => "cube",
            Self::Deployments => "layers",
            Self::DaemonSets => "stack-2",
            Self::StatefulSets => "database",
            Self::ReplicaSets => "box-multiple",
            Self::Jobs => "bolt",
            Self::CronJobs => "clock",
            Self::Services => "network",
            Self::Ingresses => "route",
            Self::Endpoints => "plug-connected",
            Self::NetworkPolicies => "shield",
            Self::ConfigMaps => "file-text",
            Self::Secrets => "lock",
            Self::Hpas => "radar",
            Self::Pvcs => "database",
            Self::Pvs => "box",
            Self::StorageClasses => "package",
            Self::ServiceAccounts => "circle-dot",
            Self::Roles | Self::ClusterRoles => "shield",
            Self::RoleBindings | Self::ClusterRoleBindings => "link",
            Self::HelmReleases => "helm",
            Self::Crds => "grid-dots",
            Self::ArgoApps => "logo:argocd",
            Self::PortForwards => "arrows-exchange",
            Self::ApiResources => "layout-grid",
            Self::Dynamic => "table",
            Self::Xray => "hierarchy-2",
            Self::Checks => "shield-check",
            Self::Permissions => "key",
        }
    }

    pub fn is_namespaced(self) -> bool {
        !matches!(
            self,
            Self::Overview
                | Self::Forwards
                | Self::Nodes
                | Self::Namespaces
                | Self::Pvs
                | Self::StorageClasses
                | Self::ClusterRoles
                | Self::ClusterRoleBindings
                | Self::Crds
                | Self::PortForwards
                | Self::ApiResources
                | Self::Xray
                | Self::Checks
                | Self::Permissions
        )
    }

    /// Views drawn by their own page rather than the resource table (no row count in the sidebar).
    pub fn is_tool_view(self) -> bool {
        matches!(
            self,
            Self::ApiResources | Self::Xray | Self::Checks | Self::Permissions
        )
    }

    pub fn supports_scale(self) -> bool {
        matches!(self, Self::Deployments | Self::StatefulSets)
    }

    pub fn supports_restart(self) -> bool {
        matches!(self, Self::Deployments | Self::StatefulSets | Self::DaemonSets)
    }

    pub fn supports_logs(self) -> bool {
        crate::logs::kind_has_logs(self)
    }

    /// Whether right-click offers Port forward.
    pub fn supports_forward(self) -> bool {
        matches!(
            self,
            Self::Services | Self::Pods | Self::Deployments | Self::StatefulSets | Self::DaemonSets | Self::ReplicaSets
        )
    }

    pub fn supports_exec(self) -> bool {
        matches!(self, Self::Pods)
    }

    pub fn columns(self) -> &'static [(&'static str, f32)] {
        match self {
            Self::Pods => &[
                ("Restarts", 74.0),
                ("Node", 156.0),
                ("Usage", 162.0),
                ("Status", 156.0),
                ("Age", 64.0),
            ],
            Self::Deployments => &[
                ("Ready", 84.0),
                ("Up-to-date", 84.0),
                ("Available", 84.0),
                ("Strategy", 110.0),
                ("Status", 112.0),
                ("Age", 64.0),
            ],
            Self::DaemonSets => &[
                ("Desired", 78.0),
                ("Current", 78.0),
                ("Ready", 78.0),
                ("Status", 112.0),
                ("Age", 64.0),
            ],
            Self::StatefulSets => &[
                ("Ready", 90.0),
                ("Service", 160.0),
                ("Status", 112.0),
                ("Age", 64.0),
            ],
            Self::ReplicaSets => &[
                ("Desired", 80.0),
                ("Current", 80.0),
                ("Ready", 80.0),
                ("Status", 112.0),
                ("Age", 64.0),
            ],
            Self::Jobs => &[
                ("Completions", 104.0),
                ("Duration", 96.0),
                ("Status", 118.0),
                ("Age", 64.0),
            ],
            Self::CronJobs => &[
                ("Schedule", 130.0),
                ("Active", 72.0),
                ("Last Run", 96.0),
                ("Status", 112.0),
                ("Age", 64.0),
            ],
            Self::Nodes => &[
                ("Roles", 120.0),
                ("Version", 150.0),
                ("CPU", 80.0),
                ("Memory", 96.0),
                ("Usage", 162.0),
                ("Status", 110.0),
                ("Age", 64.0),
            ],
            Self::Namespaces => &[("Status", 112.0), ("Labels", 240.0), ("Age", 64.0)],
            Self::Events => &[
                ("Reason", 140.0),
                ("Object", 210.0),
                ("Count", 60.0),
                ("Type", 100.0),
                ("Age", 64.0),
            ],
            Self::Services => &[
                ("Type", 112.0),
                ("Cluster IP", 124.0),
                ("External IP", 140.0),
                ("Ports", 160.0),
                ("Age", 64.0),
            ],
            Self::Ingresses => &[
                ("Class", 110.0),
                ("Hosts", 220.0),
                ("Address", 140.0),
                ("Age", 64.0),
            ],
            Self::Endpoints => &[
                ("Addresses", 280.0),
                ("Status", 108.0),
                ("Age", 64.0),
            ],
            Self::NetworkPolicies => &[
                ("Pod Selector", 210.0),
                ("Policy Types", 140.0),
                ("Age", 64.0),
            ],
            Self::ConfigMaps => &[("Keys", 90.0), ("Age", 64.0)],
            Self::Secrets => &[
                ("Type", 230.0),
                ("Keys", 72.0),
                ("Age", 64.0),
            ],
            Self::Hpas => &[
                ("Target", 190.0),
                ("Min / Max", 96.0),
                ("Replicas", 86.0),
                ("Status", 108.0),
                ("Age", 64.0),
            ],
            Self::Pvcs => &[
                ("Volume", 170.0),
                ("Capacity", 90.0),
                ("StorageClass", 130.0),
                ("Status", 104.0),
                ("Age", 64.0),
            ],
            Self::Pvs => &[
                ("Capacity", 96.0),
                ("Access", 110.0),
                ("Reclaim", 96.0),
                ("Claim", 180.0),
                ("Status", 108.0),
                ("Age", 64.0),
            ],
            Self::StorageClasses => &[
                ("Provisioner", 230.0),
                ("Reclaim", 100.0),
                ("Binding", 160.0),
                ("Age", 64.0),
            ],
            Self::ServiceAccounts => &[
                ("Secrets", 86.0),
                ("Age", 64.0),
            ],
            Self::Roles | Self::ClusterRoles => &[
                ("Rules", 90.0),
                ("Age", 64.0),
            ],
            Self::RoleBindings | Self::ClusterRoleBindings => &[
                ("Role Ref", 200.0),
                ("Subjects", 100.0),
                ("Age", 64.0),
            ],
            Self::HelmReleases => &[
                ("Chart", 190.0),
                ("App Version", 112.0),
                ("Rev", 60.0),
                ("Status", 112.0),
                ("Updated", 96.0),
            ],
            Self::Crds => &[
                ("Group", 220.0),
                ("Kind", 150.0),
                ("Scope", 108.0),
                ("Version", 90.0),
                ("Age", 64.0),
            ],
            Self::ArgoApps => &[
                ("Project", 120.0),
                ("Sync", 96.0),
                ("Health", 104.0),
                ("Revision", 96.0),
                ("Destination", 170.0),
                ("Age", 64.0),
            ],
            Self::Overview
            | Self::PortForwards
            | Self::Forwards
            | Self::ApiResources
            | Self::Dynamic
            | Self::Xray
            | Self::Checks
            | Self::Permissions => &[],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KubeContextInfo {
    pub name: String,
    pub cluster: String,
    pub user: String,
    pub namespace: Option<String>,
    pub server: String,
    pub is_current: bool,
    pub is_demo: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ContainerSummary {
    pub name: String,
    pub image: String,
    pub ready: bool,
    pub restarts: i32,
    pub state: String,
    pub reason: String,
    pub cpu_req: String,
    pub mem_req: String,
    pub cpu_lim: String,
    pub mem_lim: String,
    pub ports: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConditionSummary {
    pub type_: String,
    pub status: String,
    pub reason: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrdMeta {
    pub group: String,
    pub version: String,
    pub plural: String,
    pub kind: String,
    pub namespaced: bool,
}

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResourceUsage {
    /// CPU utilization percentage (`0.0..=100.0`, or >100 if exceeding request with no limit).
    #[serde(deserialize_with = "crate::types::nan::f32")]
    pub cpu_pct: f32,
    /// Disk / ephemeral-storage utilization percentage.
    #[serde(deserialize_with = "crate::types::nan::f32")]
    pub disk_pct: f32,
    /// Memory utilization percentage.
    #[serde(deserialize_with = "crate::types::nan::f32")]
    pub mem_pct: f32,
    /// Live CPU cores used (e.g. `0.025` = `25m`).
    #[serde(deserialize_with = "crate::types::nan::f32")]
    pub cpu_cores: f32,
    /// Live Disk / ephemeral-storage used in GiB.
    #[serde(deserialize_with = "crate::types::nan::f32")]
    pub disk_gib: f32,
    /// Live Memory working set used in GiB.
    #[serde(deserialize_with = "crate::types::nan::f32")]
    pub mem_gib: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceRow {
    pub uid: String,
    pub kind: ResourceKind,
    pub name: String,
    pub namespace: Option<String>,
    pub status: String,
    pub subtitle: String,
    pub age: String,
    pub created_ts: i64,
    pub cells: Vec<String>,
    pub usage: Option<ResourceUsage>,
    pub labels: Vec<(String, String)>,
    pub annotations: Vec<(String, String)>,
    pub containers: Vec<ContainerSummary>,
    pub conditions: Vec<ConditionSummary>,
    pub kv_data: Vec<(String, String)>,
    pub is_secret: bool,
    pub replicas_desired: Option<i32>,
    pub replicas_ready: Option<i32>,
    pub owner: Option<String>,
    pub event_message: Option<String>,
    pub crd_meta: Option<CrdMeta>,
    pub raw_json: serde_json::Value,
}

impl ResourceRow {
    /// Whether the row lives in `ns`. An Argo CD app also counts as in the namespace it deploys to.
    pub fn in_namespace(&self, ns: &str) -> bool {
        self.namespace.as_deref() == Some(ns)
            || (self.kind == ResourceKind::ArgoApps
                && self.raw_json.pointer("/spec/destination/namespace").and_then(|v| v.as_str())
                    == Some(ns))
    }

    /// Namespace scope plus the k9s-style filter (`text`, `-f fuzzy`, `-l selector`, `!inverse`).
    pub fn matches_filter(&self, query: &str, namespace: Option<&str>) -> bool {
        crate::filter::TableFilter::parse(query).matches(self, namespace)
    }

    pub fn to_yaml(&self, strip_managed_fields: bool) -> String {
        let mut val = self.raw_json.clone();
        if let Some(obj) = val.as_object_mut() {
            obj.remove(crate::slim::SLIM_KEY);
        }
        if strip_managed_fields {
            if let Some(meta) = val.get_mut("metadata").and_then(|m| m.as_object_mut()) {
                meta.remove("managedFields");
            }
        }
        serde_yaml::to_string(&val).unwrap_or_else(|e| format!("# YAML serialization error: {e}"))
    }

    pub fn kubectl_get_cmd(&self) -> String {
        match &self.namespace {
            Some(ns) => format!(
                "$ kubectl get {} {} -n {} -o yaml",
                self.kind.kubectl_name(),
                self.name,
                ns
            ),
            None => format!(
                "$ kubectl get {} {} -o yaml",
                self.kind.kubectl_name(),
                self.name
            ),
        }
    }

    pub fn kubectl_logs_cmd(&self, container: Option<&str>) -> String {
        let ns = self.namespace.as_deref().unwrap_or("default");
        match container {
            Some(c) => format!("$ kubectl logs -f {} -n {} -c {}", self.name, ns, c),
            None => format!("$ kubectl logs -f {} -n {}", self.name, ns),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClusterOverview {
    pub context_name: String,
    pub api_server: String,
    pub k8s_version: String,
    pub latency_ms: u64,
    pub nodes_ready: usize,
    pub nodes_total: usize,
    pub pods_running: usize,
    pub pods_pending: usize,
    pub pods_failed: usize,
    pub pods_succeeded: usize,
    pub pods_total: usize,
    pub deployments_ready: usize,
    pub deployments_total: usize,
    pub daemonsets_ready: usize,
    pub daemonsets_total: usize,
    pub statefulsets_ready: usize,
    pub statefulsets_total: usize,
    pub services_total: usize,
    pub ingresses_total: usize,
    pub helm_total: usize,
    pub crds_total: usize,
    pub namespaces_total: usize,
    #[serde(deserialize_with = "crate::types::nan::f64")]
    pub cpu_capacity_cores: f64,
    #[serde(deserialize_with = "crate::types::nan::f64")]
    pub mem_capacity_gib: f64,
    pub warning_events: usize,
    pub is_demo: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClusterSnapshot {
    pub overview: ClusterOverview,
    pub namespaces: Vec<String>,
    pub resources: BTreeMap<ResourceKind, Vec<ResourceRow>>,
    pub fetched_at: Option<DateTime<Utc>>,
    pub warnings: Vec<String>,
}

impl ClusterSnapshot {
    pub fn rows(&self, kind: ResourceKind) -> &[ResourceRow] {
        self.resources.get(&kind).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn count(&self, kind: ResourceKind, namespace: Option<&str>) -> usize {
        if kind == ResourceKind::Overview {
            return 0;
        }
        let rows = self.rows(kind);
        match namespace {
            Some(ns) if kind.is_namespaced() => rows
                .iter()
                .filter(|r| r.in_namespace(ns))
                .count(),
            _ => rows.len(),
        }
    }
}

/// JSON has no NaN or infinity: serde_json writes them as `null`. Read `null` back as NaN, so a
/// stray NaN in a snapshot or a metrics series doesn't fail the browser build's whole decode.
pub(crate) mod nan {
    use serde::{Deserialize, Deserializer};

    pub fn f32<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
        Ok(Option::<f32>::deserialize(d)?.unwrap_or(f32::NAN))
    }

    pub fn f64<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
    }

    pub fn vec_f64<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f64>, D::Error> {
        Ok(Vec::<Option<f64>>::deserialize(d)?.into_iter().map(|v| v.unwrap_or(f64::NAN)).collect())
    }
}

/// Format a creation timestamp into compact Kubernetes age (`12s`, `4m`, `3h`, `14d`).
pub fn format_age(ts: Option<DateTime<Utc>>) -> (String, i64) {
    let Some(t) = ts else {
        return ("—".into(), 0);
    };
    let secs = (Utc::now() - t).num_seconds().max(0);
    let label = if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    };
    (label, t.timestamp())
}

/// Parse Kubernetes CPU quantity strings (`4`, `8000m`, `500u`, `123456n`) into cores.
pub fn parse_cpu_cores(s: &str) -> f64 {
    let s = s.trim();
    if let Some(m) = s.strip_suffix('m') {
        m.parse::<f64>().unwrap_or(0.0) / 1000.0
    } else if let Some(u) = s.strip_suffix('u') {
        u.parse::<f64>().unwrap_or(0.0) / 1_000_000.0
    } else if let Some(n) = s.strip_suffix('n') {
        n.parse::<f64>().unwrap_or(0.0) / 1_000_000_000.0
    } else {
        s.parse::<f64>().unwrap_or(0.0)
    }
}

/// Parse Kubernetes Memory quantity strings (`16384Mi`, `32Gi`, `16400000Ki`) into GiB.
pub fn parse_memory_gib(s: &str) -> f64 {
    let s = s.trim();
    if let Some(v) = s.strip_suffix("Ki") {
        v.parse::<f64>().unwrap_or(0.0) / (1024.0 * 1024.0)
    } else if let Some(v) = s.strip_suffix("Mi") {
        v.parse::<f64>().unwrap_or(0.0) / 1024.0
    } else if let Some(v) = s.strip_suffix("Gi") {
        v.parse::<f64>().unwrap_or(0.0)
    } else if let Some(v) = s.strip_suffix("Ti") {
        v.parse::<f64>().unwrap_or(0.0) * 1024.0
    } else if let Some(v) = s.strip_suffix('K') {
        v.parse::<f64>().unwrap_or(0.0) / 1_000_000.0
    } else if let Some(v) = s.strip_suffix('M') {
        v.parse::<f64>().unwrap_or(0.0) / 1_000.0
    } else if let Some(v) = s.strip_suffix('G') {
        v.parse::<f64>().unwrap_or(0.0)
    } else {
        s.parse::<f64>().unwrap_or(0.0) / (1024.0 * 1024.0 * 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_k8s_quantities_accurately() {
        assert!((parse_cpu_cores("8") - 8.0).abs() < 0.001);
        assert!((parse_cpu_cores("2500m") - 2.5).abs() < 0.001);
        assert!((parse_memory_gib("16Gi") - 16.0).abs() < 0.01);
        assert!((parse_memory_gib("16384Mi") - 16.0).abs() < 0.01);
        assert!((parse_memory_gib("16777216Ki") - 16.0).abs() < 0.01);
    }
}
