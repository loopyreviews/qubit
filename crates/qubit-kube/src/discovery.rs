//! API discovery: every kind the API server serves (core, built-in groups, aggregated APIs and
//! CRDs), with short names, scope and verbs; generic listing through the server's own table
//! format (`as=Table`, the same columns `kubectl get` prints), dynamic delete, and k9s-style
//! kind aliases (`po`, `deploy`, `svc`, user aliases from `~/.config/qubit/aliases.yaml`).

#[cfg(not(target_arch = "wasm32"))]
use crate::client::connect_context;
use crate::types::*;
use anyhow::{Context, Result};
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{Api, DeleteParams, DynamicObject};
use kube::core::ApiResource;
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::discovery::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// One kind the cluster serves, at its preferred version.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ApiKind {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub singular: String,
    pub short_names: Vec<String>,
    pub namespaced: bool,
    pub verbs: Vec<String>,
}

impl ApiKind {
    pub fn api_version(&self) -> String {
        if self.group.is_empty() {
            self.version.clone()
        } else {
            format!("{}/{}", self.group, self.version)
        }
    }

    /// `core` for the legacy group, else the group name.
    pub fn group_label(&self) -> &str {
        if self.group.is_empty() {
            "core"
        } else {
            &self.group
        }
    }

    /// What `kubectl get` takes: `pods`, `deployments.apps`, `widgets.demo.qubit.dev`.
    pub fn kubectl_resource(&self) -> String {
        if self.group.is_empty() {
            self.plural.clone()
        } else {
            format!("{}.{}", self.plural, self.group)
        }
    }

    /// Stable identity across versions (`plural.group`).
    pub fn key(&self) -> String {
        self.kubectl_resource()
    }

    pub fn can(&self, verb: &str) -> bool {
        self.verbs.iter().any(|v| v == verb)
    }

    /// A hand-made Qubit view that already shows this kind, if any.
    pub fn builtin_view(&self) -> Option<ResourceKind> {
        builtin_view_for(&self.group, &self.plural)
    }

    pub fn crd_meta(&self) -> CrdMeta {
        CrdMeta {
            group: self.group.clone(),
            version: self.version.clone(),
            plural: self.plural.clone(),
            kind: self.kind.clone(),
            namespaced: self.namespaced,
        }
    }

    fn api_resource(&self) -> ApiResource {
        ApiResource {
            group: self.group.clone(),
            version: self.version.clone(),
            api_version: self.api_version(),
            kind: self.kind.clone(),
            plural: self.plural.clone(),
        }
    }

    fn list_path(&self, namespace: Option<&str>) -> String {
        let base = if self.group.is_empty() {
            format!("/api/{}", self.version)
        } else {
            format!("/apis/{}/{}", self.group, self.version)
        };
        match namespace {
            Some(ns) if self.namespaced => format!("{base}/namespaces/{ns}/{}", self.plural),
            _ => format!("{base}/{}", self.plural),
        }
    }
}

/// Map an API group + plural to Qubit's hand-made views.
pub fn builtin_view_for(group: &str, plural: &str) -> Option<ResourceKind> {
    use ResourceKind as K;
    Some(match (group, plural) {
        ("", "nodes") => K::Nodes,
        ("", "namespaces") => K::Namespaces,
        ("", "events") | ("events.k8s.io", "events") => K::Events,
        ("", "pods") => K::Pods,
        ("apps", "deployments") => K::Deployments,
        ("apps", "daemonsets") => K::DaemonSets,
        ("apps", "statefulsets") => K::StatefulSets,
        ("apps", "replicasets") => K::ReplicaSets,
        ("batch", "jobs") => K::Jobs,
        ("batch", "cronjobs") => K::CronJobs,
        ("", "services") => K::Services,
        ("networking.k8s.io", "ingresses") => K::Ingresses,
        ("", "endpoints") => K::Endpoints,
        ("networking.k8s.io", "networkpolicies") => K::NetworkPolicies,
        ("", "configmaps") => K::ConfigMaps,
        ("", "secrets") => K::Secrets,
        ("autoscaling", "horizontalpodautoscalers") => K::Hpas,
        ("", "persistentvolumeclaims") => K::Pvcs,
        ("", "persistentvolumes") => K::Pvs,
        ("storage.k8s.io", "storageclasses") => K::StorageClasses,
        ("", "serviceaccounts") => K::ServiceAccounts,
        ("rbac.authorization.k8s.io", "roles") => K::Roles,
        ("rbac.authorization.k8s.io", "clusterroles") => K::ClusterRoles,
        ("rbac.authorization.k8s.io", "rolebindings") => K::RoleBindings,
        ("rbac.authorization.k8s.io", "clusterrolebindings") => K::ClusterRoleBindings,
        ("apiextensions.k8s.io", "customresourcedefinitions") => K::Crds,
        ("argoproj.io", "applications") => K::ArgoApps,
        _ => return None,
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// Discover every listable kind the cluster serves (preferred version per group). Groups whose
/// discovery fails (an aggregated API that is down) are skipped and named in the warnings.
pub async fn discover_api_kinds(
    context_name: &str,
    is_demo: bool,
) -> Result<(Vec<ApiKind>, Vec<String>)> {
    if is_demo {
        return Ok((demo_api_kinds(), Vec::new()));
    }
    let (client, _) = connect_context(context_name).await?;
    let mut warnings = Vec::new();
    let mut lists: Vec<(
        String,
        k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResourceList,
    )> = Vec::new();

    let core = client
        .list_core_api_versions()
        .await
        .context("could not list core API versions")?;
    for v in core.versions {
        match client.list_core_api_resources(&v).await {
            Ok(list) => lists.push((String::new(), list)),
            Err(e) => warnings.push(format!("core/{v}: {e}")),
        }
    }

    let groups = client
        .list_api_groups()
        .await
        .context("could not list API groups")?;
    let futs = groups.groups.into_iter().filter_map(|g| {
        let gv = g
            .preferred_version
            .clone()
            .or_else(|| g.versions.first().cloned())?
            .group_version;
        let client = client.clone();
        Some(async move {
            let res = client.list_api_group_resources(&gv).await;
            (g.name, gv, res)
        })
    });
    for (group, gv, res) in futures::future::join_all(futs).await {
        match res {
            Ok(list) => lists.push((group, list)),
            Err(e) => warnings.push(format!("{gv}: {e}")),
        }
    }

    let mut out = Vec::new();
    for (group, list) in lists {
        let version = list
            .group_version
            .rsplit('/')
            .next()
            .unwrap_or(&list.group_version)
            .to_string();
        for r in list.resources {
            if r.name.contains('/') || !r.verbs.iter().any(|v| v == "list") {
                continue;
            }
            out.push(ApiKind {
                group: group.clone(),
                version: r.version.clone().unwrap_or_else(|| version.clone()),
                kind: r.kind.clone(),
                singular: if r.singular_name.is_empty() {
                    r.kind.to_ascii_lowercase()
                } else {
                    r.singular_name.clone()
                },
                plural: r.name.clone(),
                short_names: r.short_names.clone().unwrap_or_default(),
                namespaced: r.namespaced,
                verbs: r.verbs.clone(),
            });
        }
    }
    sort_kinds(&mut out);
    Ok((out, warnings))
}

/// Core first, then built-in `*.k8s.io` groups, then everything else; kinds by name.
pub fn sort_kinds(kinds: &mut [ApiKind]) {
    fn rank(g: &str) -> u8 {
        if g.is_empty() {
            0
        } else if !g.contains('.') || g.ends_with(".k8s.io") {
            1
        } else {
            2
        }
    }
    kinds.sort_by(|a, b| {
        rank(&a.group)
            .cmp(&rank(&b.group))
            .then_with(|| a.group.cmp(&b.group))
            .then_with(|| a.kind.cmp(&b.kind))
    });
}

/// A column of a generic table, as the API server prints it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApiColumn {
    pub name: String,
    pub type_: String,
    /// `> 0` means "wide": `kubectl get -o wide` shows it, the default view doesn't.
    pub priority: i32,
    /// For CRD printer columns evaluated client-side (demo cluster, fallbacks).
    pub json_path: String,
}

/// Rows of one discovered kind plus the columns to show beside Name and Age.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ApiTable {
    pub columns: Vec<ApiColumn>,
    pub rows: Vec<ResourceRow>,
}

#[cfg(not(target_arch = "wasm32"))]
/// List every object of a kind as rows, with the server's printer columns
/// (`Accept: application/json;as=Table`), falling back to a plain list.
pub async fn list_api_objects(
    context_name: &str,
    is_demo: bool,
    kind: &ApiKind,
    namespace: Option<&str>,
) -> Result<ApiTable> {
    if is_demo {
        return Ok(demo_table(kind));
    }
    let (client, _) = connect_context(context_name).await?;
    let path = format!("{}?includeObject=Object", kind.list_path(namespace));
    let req = http::Request::get(&path)
        .header(
            http::header::ACCEPT,
            "application/json;as=Table;v=v1;g=meta.k8s.io,application/json",
        )
        .body(Vec::new())
        .context("bad request")?;
    let text = client
        .request_text(req)
        .await
        .with_context(|| format!("could not list {}", kind.kubectl_resource()))?;
    let val: Value = serde_json::from_str(&text).context("unexpected response")?;
    Ok(table_from_response(kind, &val))
}

/// Parse a `meta.k8s.io/v1 Table` (or a plain `List`) into rows.
pub fn table_from_response(kind: &ApiKind, val: &Value) -> ApiTable {
    if val.get("kind").and_then(|k| k.as_str()) == Some("Table") {
        let defs: Vec<ApiColumn> = val
            .get("columnDefinitions")
            .and_then(|c| c.as_array())
            .map(|a| {
                a.iter()
                    .map(|c| ApiColumn {
                        name: c
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        type_: c
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("string")
                            .to_string(),
                        priority: c.get("priority").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                        json_path: String::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Name, Namespace and Age have their own slots in Qubit's table.
        let keep: Vec<usize> = defs
            .iter()
            .enumerate()
            .filter(|(_, c)| !is_slot_column(&c.name))
            .map(|(i, _)| i)
            .collect();
        let columns: Vec<ApiColumn> = keep.iter().map(|&i| defs[i].clone()).collect();
        let rows = val
            .get("rows")
            .and_then(|r| r.as_array())
            .map(|rows| {
                rows.iter()
                    .filter_map(|r| {
                        let obj = r.get("object")?.clone();
                        let cells = r.get("cells").and_then(|c| c.as_array());
                        let cells: Vec<String> = keep
                            .iter()
                            .map(|&i| {
                                cells
                                    .and_then(|c| c.get(i))
                                    .map(cell_text)
                                    .unwrap_or_else(|| "—".into())
                            })
                            .collect();
                        Some(row_from_object(kind, obj, cells))
                    })
                    .collect()
            })
            .unwrap_or_default();
        return finish_table(columns, rows);
    }
    let items = val
        .get("items")
        .and_then(|i| i.as_array())
        .cloned()
        .unwrap_or_default();
    let rows = items
        .into_iter()
        .map(|mut obj| {
            // A plain list drops apiVersion/kind from each item; put them back for YAML.
            if let Some(m) = obj.as_object_mut() {
                m.entry("apiVersion")
                    .or_insert_with(|| json!(kind.api_version()));
                m.entry("kind").or_insert_with(|| json!(kind.kind));
            }
            row_from_object(kind, obj, Vec::new())
        })
        .collect();
    finish_table(Vec::new(), rows)
}

fn is_slot_column(name: &str) -> bool {
    matches!(name, "Name" | "Namespace" | "Age" | "Created At")
}

/// Every table ends with Age, so the existing Age sorting applies.
fn finish_table(mut columns: Vec<ApiColumn>, mut rows: Vec<ResourceRow>) -> ApiTable {
    columns.push(ApiColumn {
        name: "Age".into(),
        type_: "date".into(),
        priority: 0,
        json_path: ".metadata.creationTimestamp".into(),
    });
    for r in &mut rows {
        r.cells.push(r.age.clone());
    }
    ApiTable { columns, rows }
}

fn cell_text(v: &Value) -> String {
    match v {
        Value::Null => "—".into(),
        Value::String(s) if s.is_empty() || s == "<none>" => "—".into(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(cell_text).collect::<Vec<_>>().join(", "),
        Value::Object(_) => v.to_string(),
    }
}

/// Build a generic table row (`ResourceKind::Dynamic`) from a raw object.
pub fn row_from_object(kind: &ApiKind, mut obj: Value, cells: Vec<String>) -> ResourceRow {
    if let Some(m) = obj.as_object_mut() {
        m.entry("apiVersion")
            .or_insert_with(|| json!(kind.api_version()));
        m.entry("kind").or_insert_with(|| json!(kind.kind));
    }
    let meta = obj.get("metadata").cloned().unwrap_or(Value::Null);
    let name = meta
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("unnamed")
        .to_string();
    let namespace = meta
        .get("namespace")
        .and_then(|v| v.as_str())
        .map(String::from);
    let ts = meta
        .get("creationTimestamp")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&chrono::Utc));
    let (age, created_ts) = format_age(ts);
    let str_map = |key: &str| -> Vec<(String, String)> {
        meta.get(key)
            .and_then(|v| v.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let conditions: Vec<ConditionSummary> = obj
        .pointer("/status/conditions")
        .and_then(|c| c.as_array())
        .map(|a| {
            a.iter()
                .map(|c| ConditionSummary {
                    type_: c.get("type").and_then(|v| v.as_str()).unwrap_or("").into(),
                    status: c
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    reason: c
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    message: c
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                })
                .collect()
        })
        .unwrap_or_default();
    let owner = meta
        .get("ownerReferences")
        .and_then(|o| o.as_array())
        .and_then(|a| a.first())
        .map(|o| {
            format!(
                "{}/{}",
                o.get("kind").and_then(|v| v.as_str()).unwrap_or(""),
                o.get("name").and_then(|v| v.as_str()).unwrap_or("")
            )
        });
    let uid = meta
        .get("uid")
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| {
            format!(
                "dyn-{}-{}-{}",
                kind.key(),
                namespace.as_deref().unwrap_or(""),
                name
            )
        });
    let status = derive_status(&obj, &conditions);
    ResourceRow {
        uid,
        kind: ResourceKind::Dynamic,
        name,
        namespace,
        status,
        subtitle: kind.kind.clone(),
        age,
        created_ts,
        cells,
        usage: None,
        labels: str_map("labels"),
        annotations: str_map("annotations"),
        containers: Vec::new(),
        conditions,
        kv_data: Vec::new(),
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner,
        event_message: None,
        // No `crd_meta`: that marks CRD definitions (Instances tab); the active ApiKind names this kind.
        crd_meta: None,
        raw_json: obj,
    }
}

/// A one-word state for any object: its phase, its Ready/Available condition, or Active.
pub fn derive_status(obj: &Value, conditions: &[ConditionSummary]) -> String {
    if let Some(p) = obj.pointer("/status/phase").and_then(|v| v.as_str()) {
        return p.to_string();
    }
    if let Some(h) = obj
        .pointer("/status/health/status")
        .and_then(|v| v.as_str())
    {
        return h.to_string();
    }
    for t in ["Ready", "Available", "Established", "Synced"] {
        if let Some(c) = conditions.iter().find(|c| c.type_ == t) {
            return match c.status.as_str() {
                "True" => t.to_string(),
                "False" => format!("Not{t}"),
                _ => "Unknown".into(),
            };
        }
    }
    "Active".into()
}

#[cfg(not(target_arch = "wasm32"))]
/// Delete one object of a discovered kind.
pub async fn delete_api_object(
    context_name: &str,
    is_demo: bool,
    kind: &ApiKind,
    namespace: Option<&str>,
    name: &str,
) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    let ar = kind.api_resource();
    let api: Api<DynamicObject> = match namespace {
        Some(ns) if kind.namespaced => Api::namespaced_with(client, ns, &ar),
        _ => Api::all_with(client, &ar),
    };
    api.delete(name, &DeleteParams::default()).await?;
    Ok(())
}

/// Evaluate a CRD printer-column JSONPath (`.spec.size`, `.status.conditions[?(@.type=="Ready")].status`,
/// `.spec.items[*].name`, `.a[0].b`) against an object.
pub fn eval_json_path(obj: &Value, path: &str) -> Vec<Value> {
    let path = path
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim_start_matches('$');
    let mut cur: Vec<Value> = vec![obj.clone()];
    let mut rest = path;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            let end = r.find(['.', '[']).unwrap_or(r.len());
            let key = &r[..end];
            rest = &r[end..];
            if key.is_empty() {
                continue;
            }
            cur = cur.iter().filter_map(|v| v.get(key).cloned()).collect();
        } else if let Some(r) = rest.strip_prefix('[') {
            let Some(end) = r.find(']') else { break };
            let sel = &r[..end];
            rest = &r[end + 1..];
            let mut next = Vec::new();
            for v in &cur {
                let Some(arr) = v.as_array() else { continue };
                if sel == "*" {
                    next.extend(arr.iter().cloned());
                } else if let Ok(i) = sel.parse::<usize>() {
                    next.extend(arr.get(i).cloned());
                } else if let Some(f) = sel.strip_prefix("?(@.").and_then(|f| f.strip_suffix(')')) {
                    let (k, want) = match f.split_once("==") {
                        Some((k, w)) => (k.trim(), w.trim().trim_matches(['"', '\''])),
                        None => (f.trim(), ""),
                    };
                    next.extend(
                        arr.iter()
                            .filter(|e| {
                                let got = e.get(k);
                                if want.is_empty() {
                                    got.is_some()
                                } else {
                                    got.map(|g| {
                                        g.as_str()
                                            .map(String::from)
                                            .unwrap_or_else(|| g.to_string())
                                    })
                                    .as_deref()
                                        == Some(want)
                                }
                            })
                            .cloned(),
                    );
                }
            }
            cur = next;
        } else {
            break;
        }
    }
    cur
}

pub fn eval_json_path_text(obj: &Value, path: &str) -> String {
    let vals = eval_json_path(obj, path);
    if vals.is_empty() {
        return "—".into();
    }
    vals.iter().map(cell_text).collect::<Vec<_>>().join(", ")
}

// ---------- Aliases (k9s command entry) ----------

/// What a command word names: one of Qubit's views, or a discovered kind.
#[derive(Clone, Debug, PartialEq)]
pub enum KindRef {
    Builtin(ResourceKind),
    Api(ApiKind),
}

/// k9s / kubectl names and short names for Qubit's own views.
pub const BUILTIN_ALIASES: &[(&str, ResourceKind)] = &[
    ("po", ResourceKind::Pods),
    ("pod", ResourceKind::Pods),
    ("pods", ResourceKind::Pods),
    ("deploy", ResourceKind::Deployments),
    ("deployment", ResourceKind::Deployments),
    ("deployments", ResourceKind::Deployments),
    ("dp", ResourceKind::Deployments),
    ("ds", ResourceKind::DaemonSets),
    ("daemonset", ResourceKind::DaemonSets),
    ("daemonsets", ResourceKind::DaemonSets),
    ("sts", ResourceKind::StatefulSets),
    ("statefulset", ResourceKind::StatefulSets),
    ("statefulsets", ResourceKind::StatefulSets),
    ("rs", ResourceKind::ReplicaSets),
    ("replicaset", ResourceKind::ReplicaSets),
    ("replicasets", ResourceKind::ReplicaSets),
    ("job", ResourceKind::Jobs),
    ("jobs", ResourceKind::Jobs),
    ("cj", ResourceKind::CronJobs),
    ("cronjob", ResourceKind::CronJobs),
    ("cronjobs", ResourceKind::CronJobs),
    ("svc", ResourceKind::Services),
    ("service", ResourceKind::Services),
    ("services", ResourceKind::Services),
    ("ing", ResourceKind::Ingresses),
    ("ingress", ResourceKind::Ingresses),
    ("ingresses", ResourceKind::Ingresses),
    ("ep", ResourceKind::Endpoints),
    ("endpoints", ResourceKind::Endpoints),
    ("netpol", ResourceKind::NetworkPolicies),
    ("networkpolicy", ResourceKind::NetworkPolicies),
    ("networkpolicies", ResourceKind::NetworkPolicies),
    ("np", ResourceKind::NetworkPolicies),
    ("cm", ResourceKind::ConfigMaps),
    ("configmap", ResourceKind::ConfigMaps),
    ("configmaps", ResourceKind::ConfigMaps),
    ("sec", ResourceKind::Secrets),
    ("secret", ResourceKind::Secrets),
    ("secrets", ResourceKind::Secrets),
    ("hpa", ResourceKind::Hpas),
    ("horizontalpodautoscaler", ResourceKind::Hpas),
    ("horizontalpodautoscalers", ResourceKind::Hpas),
    ("pvc", ResourceKind::Pvcs),
    ("persistentvolumeclaim", ResourceKind::Pvcs),
    ("persistentvolumeclaims", ResourceKind::Pvcs),
    ("pv", ResourceKind::Pvs),
    ("persistentvolume", ResourceKind::Pvs),
    ("persistentvolumes", ResourceKind::Pvs),
    ("sc", ResourceKind::StorageClasses),
    ("storageclass", ResourceKind::StorageClasses),
    ("storageclasses", ResourceKind::StorageClasses),
    ("sa", ResourceKind::ServiceAccounts),
    ("serviceaccount", ResourceKind::ServiceAccounts),
    ("serviceaccounts", ResourceKind::ServiceAccounts),
    ("ro", ResourceKind::Roles),
    ("role", ResourceKind::Roles),
    ("roles", ResourceKind::Roles),
    ("cr", ResourceKind::ClusterRoles),
    ("clusterrole", ResourceKind::ClusterRoles),
    ("clusterroles", ResourceKind::ClusterRoles),
    ("rb", ResourceKind::RoleBindings),
    ("rolebinding", ResourceKind::RoleBindings),
    ("rolebindings", ResourceKind::RoleBindings),
    ("crb", ResourceKind::ClusterRoleBindings),
    ("clusterrolebinding", ResourceKind::ClusterRoleBindings),
    ("clusterrolebindings", ResourceKind::ClusterRoleBindings),
    ("no", ResourceKind::Nodes),
    ("node", ResourceKind::Nodes),
    ("nodes", ResourceKind::Nodes),
    ("ns", ResourceKind::Namespaces),
    ("namespace", ResourceKind::Namespaces),
    ("namespaces", ResourceKind::Namespaces),
    ("ev", ResourceKind::Events),
    ("event", ResourceKind::Events),
    ("events", ResourceKind::Events),
    ("crd", ResourceKind::Crds),
    ("crds", ResourceKind::Crds),
    ("customresourcedefinition", ResourceKind::Crds),
    ("customresourcedefinitions", ResourceKind::Crds),
    ("helm", ResourceKind::HelmReleases),
    ("hr", ResourceKind::HelmReleases),
    ("charts", ResourceKind::HelmReleases),
    ("app", ResourceKind::ArgoApps),
    ("apps", ResourceKind::ArgoApps),
    ("argo", ResourceKind::ArgoApps),
    ("applications", ResourceKind::ArgoApps),
    ("overview", ResourceKind::Overview),
    ("pulse", ResourceKind::Overview),
    ("pulses", ResourceKind::Overview),
    ("xray", ResourceKind::Xray),
    ("x", ResourceKind::Xray),
    ("popeye", ResourceKind::Checks),
    ("pop", ResourceKind::Checks),
    ("checks", ResourceKind::Checks),
    ("lint", ResourceKind::Checks),
    ("rbac", ResourceKind::Permissions),
    ("policy", ResourceKind::Permissions),
    ("permissions", ResourceKind::Permissions),
    ("can-i", ResourceKind::Permissions),
    ("api", ResourceKind::ApiResources),
    ("api-resources", ResourceKind::ApiResources),
    ("apiresources", ResourceKind::ApiResources),
    ("aliases", ResourceKind::ApiResources),
    ("a", ResourceKind::ApiResources),
];

/// Resolve a command word (`po`, `deploy`, `pdb`, `widgets.demo.qubit.dev`, a user alias) to a view.
pub fn resolve_kind(
    word: &str,
    discovered: &[ApiKind],
    user_aliases: &BTreeMap<String, String>,
) -> Option<KindRef> {
    resolve_kind_inner(word, discovered, user_aliases, 0)
}

fn resolve_kind_inner(
    word: &str,
    discovered: &[ApiKind],
    user_aliases: &BTreeMap<String, String>,
    depth: u8,
) -> Option<KindRef> {
    let w = word.trim().to_ascii_lowercase();
    if w.is_empty() {
        return None;
    }
    if depth < 3
        && let Some(target) = user_aliases.get(&w)
        && let Some(r) = resolve_kind_inner(
            &alias_target_word(target),
            discovered,
            user_aliases,
            depth + 1,
        )
    {
        return Some(r);
    }
    if let Some((_, k)) = BUILTIN_ALIASES.iter().find(|(a, _)| *a == w) {
        return Some(KindRef::Builtin(*k));
    }
    // `plural.group` / `kind.group`
    let (head, group) = match w.split_once('.') {
        Some((h, g)) => (h.to_string(), Some(g.to_string())),
        None => (w.clone(), None),
    };
    let hit = discovered.iter().find(|k| {
        let group_ok = group
            .as_deref()
            .is_none_or(|g| k.group.eq_ignore_ascii_case(g));
        group_ok
            && (k.plural == head
                || k.singular == head
                || k.kind.eq_ignore_ascii_case(&head)
                || k.short_names.iter().any(|s| s.eq_ignore_ascii_case(&head)))
    })?;
    Some(match hit.builtin_view() {
        Some(b) => KindRef::Builtin(b),
        None => KindRef::Api(hit.clone()),
    })
}

/// k9s alias targets are `pods`, `v1/pods`, `apps/v1/deployments`; keep `plural[.group]`.
fn alias_target_word(target: &str) -> String {
    let first = target.split_whitespace().next().unwrap_or("");
    let parts: Vec<&str> = first.split('/').collect();
    match parts.as_slice() {
        [g, _v, plural] => format!("{plural}.{g}"),
        [_v, plural] => (*plural).to_string(),
        _ => first.to_string(),
    }
}

/// Read `~/.config/qubit/aliases.yaml` (k9s `aliases.yaml` format: `aliases: { dp: deployments }`).
/// In the browser build, what the host read at bootstrap.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_user_aliases() -> BTreeMap<String, String> {
    let Some(home) = std::env::var_os("HOME") else {
        return BTreeMap::new();
    };
    let path = std::path::Path::new(&home).join(".config/qubit/aliases.yaml");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| parse_aliases(&s))
        .unwrap_or_default()
}

pub fn parse_aliases(yaml: &str) -> BTreeMap<String, String> {
    let val: serde_yaml::Value = match serde_yaml::from_str(yaml) {
        Ok(v) => v,
        Err(_) => return BTreeMap::new(),
    };
    let map = val.get("aliases").unwrap_or(&val);
    map.as_mapping()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| {
                    Some((k.as_str()?.to_ascii_lowercase(), v.as_str()?.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------- Demo cluster ----------

fn k(
    group: &str,
    version: &str,
    kind: &str,
    plural: &str,
    short: &[&str],
    namespaced: bool,
) -> ApiKind {
    ApiKind {
        group: group.into(),
        version: version.into(),
        kind: kind.into(),
        plural: plural.into(),
        singular: kind.to_ascii_lowercase(),
        short_names: short.iter().map(|s| s.to_string()).collect(),
        namespaced,
        verbs: [
            "get", "list", "watch", "create", "update", "patch", "delete",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
    }
}

/// What a typical EKS cluster with cert-manager, Argo CD and Prometheus serves.
pub fn demo_api_kinds() -> Vec<ApiKind> {
    let mut v = vec![
        k("", "v1", "Binding", "bindings", &[], true),
        k(
            "",
            "v1",
            "ComponentStatus",
            "componentstatuses",
            &["cs"],
            false,
        ),
        k("", "v1", "ConfigMap", "configmaps", &["cm"], true),
        k("", "v1", "Endpoints", "endpoints", &["ep"], true),
        k("", "v1", "Event", "events", &["ev"], true),
        k("", "v1", "LimitRange", "limitranges", &["limits"], true),
        k("", "v1", "Namespace", "namespaces", &["ns"], false),
        k("", "v1", "Node", "nodes", &["no"], false),
        k(
            "",
            "v1",
            "PersistentVolumeClaim",
            "persistentvolumeclaims",
            &["pvc"],
            true,
        ),
        k(
            "",
            "v1",
            "PersistentVolume",
            "persistentvolumes",
            &["pv"],
            false,
        ),
        k("", "v1", "Pod", "pods", &["po"], true),
        k("", "v1", "PodTemplate", "podtemplates", &[], true),
        k(
            "",
            "v1",
            "ReplicationController",
            "replicationcontrollers",
            &["rc"],
            true,
        ),
        k(
            "",
            "v1",
            "ResourceQuota",
            "resourcequotas",
            &["quota"],
            true,
        ),
        k("", "v1", "Secret", "secrets", &[], true),
        k("", "v1", "ServiceAccount", "serviceaccounts", &["sa"], true),
        k("", "v1", "Service", "services", &["svc"], true),
        k(
            "admissionregistration.k8s.io",
            "v1",
            "MutatingWebhookConfiguration",
            "mutatingwebhookconfigurations",
            &[],
            false,
        ),
        k(
            "admissionregistration.k8s.io",
            "v1",
            "ValidatingAdmissionPolicy",
            "validatingadmissionpolicies",
            &[],
            false,
        ),
        k(
            "admissionregistration.k8s.io",
            "v1",
            "ValidatingWebhookConfiguration",
            "validatingwebhookconfigurations",
            &[],
            false,
        ),
        k(
            "apiextensions.k8s.io",
            "v1",
            "CustomResourceDefinition",
            "customresourcedefinitions",
            &["crd", "crds"],
            false,
        ),
        k(
            "apiregistration.k8s.io",
            "v1",
            "APIService",
            "apiservices",
            &[],
            false,
        ),
        k(
            "apps",
            "v1",
            "ControllerRevision",
            "controllerrevisions",
            &[],
            true,
        ),
        k("apps", "v1", "DaemonSet", "daemonsets", &["ds"], true),
        k("apps", "v1", "Deployment", "deployments", &["deploy"], true),
        k("apps", "v1", "ReplicaSet", "replicasets", &["rs"], true),
        k("apps", "v1", "StatefulSet", "statefulsets", &["sts"], true),
        k(
            "autoscaling",
            "v2",
            "HorizontalPodAutoscaler",
            "horizontalpodautoscalers",
            &["hpa"],
            true,
        ),
        k("batch", "v1", "CronJob", "cronjobs", &["cj"], true),
        k("batch", "v1", "Job", "jobs", &[], true),
        k(
            "certificates.k8s.io",
            "v1",
            "CertificateSigningRequest",
            "certificatesigningrequests",
            &["csr"],
            false,
        ),
        k("coordination.k8s.io", "v1", "Lease", "leases", &[], true),
        k(
            "discovery.k8s.io",
            "v1",
            "EndpointSlice",
            "endpointslices",
            &[],
            true,
        ),
        k("events.k8s.io", "v1", "Event", "events", &["ev"], true),
        k(
            "flowcontrol.apiserver.k8s.io",
            "v1",
            "FlowSchema",
            "flowschemas",
            &[],
            false,
        ),
        k(
            "flowcontrol.apiserver.k8s.io",
            "v1",
            "PriorityLevelConfiguration",
            "prioritylevelconfigurations",
            &[],
            false,
        ),
        k(
            "metrics.k8s.io",
            "v1beta1",
            "NodeMetrics",
            "nodes",
            &[],
            false,
        ),
        k("metrics.k8s.io", "v1beta1", "PodMetrics", "pods", &[], true),
        k(
            "networking.k8s.io",
            "v1",
            "IngressClass",
            "ingressclasses",
            &[],
            false,
        ),
        k(
            "networking.k8s.io",
            "v1",
            "Ingress",
            "ingresses",
            &["ing"],
            true,
        ),
        k(
            "networking.k8s.io",
            "v1",
            "NetworkPolicy",
            "networkpolicies",
            &["netpol"],
            true,
        ),
        k(
            "node.k8s.io",
            "v1",
            "RuntimeClass",
            "runtimeclasses",
            &[],
            false,
        ),
        k(
            "policy",
            "v1",
            "PodDisruptionBudget",
            "poddisruptionbudgets",
            &["pdb"],
            true,
        ),
        k(
            "rbac.authorization.k8s.io",
            "v1",
            "ClusterRoleBinding",
            "clusterrolebindings",
            &[],
            false,
        ),
        k(
            "rbac.authorization.k8s.io",
            "v1",
            "ClusterRole",
            "clusterroles",
            &[],
            false,
        ),
        k(
            "rbac.authorization.k8s.io",
            "v1",
            "RoleBinding",
            "rolebindings",
            &[],
            true,
        ),
        k(
            "rbac.authorization.k8s.io",
            "v1",
            "Role",
            "roles",
            &[],
            true,
        ),
        k(
            "scheduling.k8s.io",
            "v1",
            "PriorityClass",
            "priorityclasses",
            &["pc"],
            false,
        ),
        k(
            "storage.k8s.io",
            "v1",
            "CSIDriver",
            "csidrivers",
            &[],
            false,
        ),
        k("storage.k8s.io", "v1", "CSINode", "csinodes", &[], false),
        k(
            "storage.k8s.io",
            "v1",
            "StorageClass",
            "storageclasses",
            &["sc"],
            false,
        ),
        k(
            "storage.k8s.io",
            "v1",
            "VolumeAttachment",
            "volumeattachments",
            &[],
            false,
        ),
    ];
    // The demo's CRDs.
    for crd in crate::demo::demo_snapshot().rows(ResourceKind::Crds) {
        if let Some(m) = &crd.crd_meta {
            let short: Vec<&str> = match m.kind.as_str() {
                "Certificate" => vec!["cert", "certs"],
                "Application" => vec!["app", "apps"],
                "ServiceMonitor" => vec!["smon"],
                _ => vec![],
            };
            v.push(k(
                &m.group,
                &m.version,
                &m.kind,
                &m.plural,
                &short,
                m.namespaced,
            ));
        }
    }
    sort_kinds(&mut v);
    v.dedup_by(|a, b| a.group == b.group && a.plural == b.plural);
    v
}

/// Columns `kubectl get` prints for the demo's generic kinds.
fn demo_columns(kind: &ApiKind) -> Vec<ApiColumn> {
    let c = |name: &str, path: &str, priority: i32| ApiColumn {
        name: name.into(),
        type_: "string".into(),
        priority,
        json_path: path.into(),
    };
    match (kind.group.as_str(), kind.plural.as_str()) {
        ("policy", "poddisruptionbudgets") => vec![
            c("Min Available", ".spec.minAvailable", 0),
            c("Max Unavailable", ".spec.maxUnavailable", 0),
            c("Allowed Disruptions", ".status.disruptionsAllowed", 0),
        ],
        ("", "resourcequotas") => vec![c("Request", ".spec.hard", 0)],
        ("", "limitranges") => vec![c("Type", ".spec.limits[*].type", 0)],
        ("scheduling.k8s.io", "priorityclasses") => vec![
            c("Value", ".value", 0),
            c("Global Default", ".globalDefault", 0),
            c("Preemption Policy", ".preemptionPolicy", 1),
        ],
        ("networking.k8s.io", "ingressclasses") => vec![
            c("Controller", ".spec.controller", 0),
            c("Parameters", ".spec.parameters.name", 0),
        ],
        ("coordination.k8s.io", "leases") => vec![c("Holder", ".spec.holderIdentity", 0)],
        ("discovery.k8s.io", "endpointslices") => vec![
            c("Address Type", ".addressType", 0),
            c("Ports", ".ports[*].port", 0),
            c("Endpoints", ".endpoints[*].addresses[0]", 0),
        ],
        ("storage.k8s.io", "csidrivers") => vec![
            c("Attach Required", ".spec.attachRequired", 0),
            c("Pod Info On Mount", ".spec.podInfoOnMount", 0),
            c("Modes", ".spec.volumeLifecycleModes", 1),
        ],
        ("apiregistration.k8s.io", "apiservices") => vec![
            c("Service", ".spec.service.name", 0),
            c(
                "Available",
                ".status.conditions[?(@.type==\"Available\")].status",
                0,
            ),
        ],
        ("admissionregistration.k8s.io", "validatingwebhookconfigurations")
        | ("admissionregistration.k8s.io", "mutatingwebhookconfigurations") => {
            vec![c("Webhooks", ".webhooks[*].name", 0)]
        }
        ("node.k8s.io", "runtimeclasses") => vec![c("Handler", ".handler", 0)],
        ("", "replicationcontrollers") => vec![
            c("Desired", ".spec.replicas", 0),
            c("Current", ".status.replicas", 0),
            c("Ready", ".status.readyReplicas", 0),
        ],
        ("cert-manager.io", "certificates") => vec![
            c(
                "Ready",
                ".status.conditions[?(@.type==\"Ready\")].status",
                0,
            ),
            c("Secret", ".spec.secretName", 0),
            c("Issuer", ".spec.issuerRef.name", 1),
        ],
        ("cert-manager.io", "clusterissuers") => vec![c(
            "Ready",
            ".status.conditions[?(@.type==\"Ready\")].status",
            0,
        )],
        ("monitoring.coreos.com", "servicemonitors") => {
            vec![c("Endpoints", ".spec.endpoints[*].port", 0)]
        }
        _ => Vec::new(),
    }
}

/// Demo objects of the generic kinds, as a table.
pub fn demo_table(kind: &ApiKind) -> ApiTable {
    let objs = demo_objects(kind);
    let cols = demo_columns(kind);
    let rows = objs
        .into_iter()
        .map(|o| {
            let cells = cols
                .iter()
                .map(|c| eval_json_path_text(&o, &c.json_path))
                .collect();
            row_from_object(kind, o, cells)
        })
        .collect();
    finish_table(cols, rows)
}

/// Objects the demo serves for kinds Qubit has no hand-made view for.
pub fn demo_objects(kind: &ApiKind) -> Vec<Value> {
    let ts = |days: i64| (chrono::Utc::now() - chrono::Duration::days(days)).to_rfc3339();
    let meta = |name: &str, ns: Option<&str>, days: i64| {
        let mut m = json!({ "name": name, "creationTimestamp": ts(days), "uid": format!("demo-{}-{}", kind.plural, name) });
        if let Some(ns) = ns {
            m["namespace"] = json!(ns);
        }
        m
    };
    match (kind.group.as_str(), kind.plural.as_str()) {
        ("policy", "poddisruptionbudgets") => vec![
            json!({ "metadata": meta("api-gateway", Some("production"), 30), "spec": { "minAvailable": 2, "selector": { "matchLabels": { "app": "api-gateway" } } }, "status": { "disruptionsAllowed": 1, "currentHealthy": 3, "desiredHealthy": 2, "expectedPods": 3 } }),
            json!({ "metadata": meta("coredns", Some("kube-system"), 30), "spec": { "maxUnavailable": 1, "selector": { "matchLabels": { "k8s-app": "kube-dns" } } }, "status": { "disruptionsAllowed": 1, "currentHealthy": 2, "desiredHealthy": 1, "expectedPods": 2 } }),
            json!({ "metadata": meta("postgres-cluster", Some("data-platform"), 21), "spec": { "maxUnavailable": 1, "selector": { "matchLabels": { "app": "postgres-cluster" } } }, "status": { "disruptionsAllowed": 0, "currentHealthy": 2, "desiredHealthy": 2, "expectedPods": 2 } }),
        ],
        ("", "resourcequotas") => vec![
            json!({ "metadata": meta("compute", Some("production"), 40), "spec": { "hard": { "requests.cpu": "40", "requests.memory": "160Gi", "pods": "200" } }, "status": { "used": { "requests.cpu": "6750m", "requests.memory": "18Gi", "pods": "6" } } }),
            json!({ "metadata": meta("compute", Some("staging"), 40), "spec": { "hard": { "requests.cpu": "8", "pods": "50" } }, "status": { "used": { "requests.cpu": "250m", "pods": "1" } } }),
        ],
        ("", "limitranges") => vec![
            json!({ "metadata": meta("defaults", Some("staging"), 40), "spec": { "limits": [{ "type": "Container", "default": { "cpu": "500m", "memory": "512Mi" }, "defaultRequest": { "cpu": "100m", "memory": "128Mi" } }] } }),
        ],
        ("scheduling.k8s.io", "priorityclasses") => vec![
            json!({ "metadata": meta("system-cluster-critical", None, 42), "value": 2000000000, "globalDefault": false, "preemptionPolicy": "PreemptLowerPriority", "description": "Used for system critical pods that must run in the cluster." }),
            json!({ "metadata": meta("system-node-critical", None, 42), "value": 2000001000, "globalDefault": false, "preemptionPolicy": "PreemptLowerPriority" }),
            json!({ "metadata": meta("production-high", None, 30), "value": 100000, "globalDefault": false, "preemptionPolicy": "PreemptLowerPriority", "description": "Customer-facing services." }),
        ],
        ("networking.k8s.io", "ingressclasses") => vec![
            json!({ "metadata": meta("nginx", None, 19), "spec": { "controller": "k8s.io/ingress-nginx" } }),
        ],
        ("coordination.k8s.io", "leases") => vec![
            json!({ "metadata": meta("kube-controller-manager", Some("kube-system"), 30), "spec": { "holderIdentity": "ip-10-78-104-37_8c1f4a2e", "leaseDurationSeconds": 15 } }),
            json!({ "metadata": meta("kube-scheduler", Some("kube-system"), 30), "spec": { "holderIdentity": "ip-10-78-104-37_41d0b9c7", "leaseDurationSeconds": 15 } }),
            json!({ "metadata": meta("cert-manager-controller", Some("cert-manager"), 25), "spec": { "holderIdentity": "cert-manager-6c8f9b4d-x2q9w", "leaseDurationSeconds": 60 } }),
        ],
        ("discovery.k8s.io", "endpointslices") => vec![
            json!({ "metadata": meta("api-gateway-7xk2p", Some("production"), 30), "addressType": "IPv4", "ports": [{ "name": "https", "port": 8443 }], "endpoints": [{ "addresses": ["10.78.14.21"] }, { "addresses": ["10.78.18.92"] }, { "addresses": ["10.78.11.44"] }] }),
            json!({ "metadata": meta("postgres-primary-q8d2m", Some("data-platform"), 21), "addressType": "IPv4", "ports": [{ "port": 5432 }], "endpoints": [{ "addresses": ["10.78.24.10"] }] }),
        ],
        ("storage.k8s.io", "csidrivers") => vec![
            json!({ "metadata": meta("ebs.csi.aws.com", None, 42), "spec": { "attachRequired": true, "podInfoOnMount": false, "volumeLifecycleModes": ["Persistent"] } }),
            json!({ "metadata": meta("efs.csi.aws.com", None, 42), "spec": { "attachRequired": false, "podInfoOnMount": false, "volumeLifecycleModes": ["Persistent"] } }),
        ],
        ("apiregistration.k8s.io", "apiservices") => vec![
            json!({ "metadata": meta("v1.apps", None, 42), "spec": { "group": "apps", "version": "v1" }, "status": { "conditions": [{ "type": "Available", "status": "True", "reason": "Local" }] } }),
            json!({ "metadata": meta("v1beta1.metrics.k8s.io", None, 30), "spec": { "group": "metrics.k8s.io", "version": "v1beta1", "service": { "name": "metrics-server", "namespace": "kube-system" } }, "status": { "conditions": [{ "type": "Available", "status": "True", "reason": "Passed" }] } }),
        ],
        ("admissionregistration.k8s.io", "validatingwebhookconfigurations") => vec![
            json!({ "metadata": meta("cert-manager-webhook", None, 25), "webhooks": [{ "name": "webhook.cert-manager.io" }] }),
            json!({ "metadata": meta("ingress-nginx-admission", None, 19), "webhooks": [{ "name": "validate.nginx.ingress.kubernetes.io" }] }),
        ],
        ("admissionregistration.k8s.io", "mutatingwebhookconfigurations") => vec![
            json!({ "metadata": meta("cert-manager-webhook", None, 25), "webhooks": [{ "name": "webhook.cert-manager.io" }] }),
        ],
        ("node.k8s.io", "runtimeclasses") => {
            vec![json!({ "metadata": meta("nvidia", None, 14), "handler": "nvidia" })]
        }
        ("cert-manager.io", "certificates") => vec![
            json!({ "metadata": meta("api-qubit-dev", Some("production"), 28), "spec": { "secretName": "api-qubit-dev-tls", "dnsNames": ["api.qubit.dev"], "issuerRef": { "name": "letsencrypt", "kind": "ClusterIssuer" } }, "status": { "conditions": [{ "type": "Ready", "status": "True", "reason": "Ready", "message": "Certificate is up to date and has not expired" }] } }),
            json!({ "metadata": meta("console-qubit-dev", Some("production"), 28), "spec": { "secretName": "console-qubit-dev-tls", "dnsNames": ["console.qubit.dev"], "issuerRef": { "name": "letsencrypt", "kind": "ClusterIssuer" } }, "status": { "conditions": [{ "type": "Ready", "status": "False", "reason": "Issuing", "message": "Issuing certificate as Secret does not exist" }] } }),
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_path_handles_filters_and_wildcards() {
        let obj = json!({
            "spec": { "size": 3, "items": [{ "name": "a" }, { "name": "b" }] },
            "status": { "conditions": [{ "type": "Synced", "status": "False" }, { "type": "Ready", "status": "True" }] }
        });
        assert_eq!(eval_json_path_text(&obj, ".spec.size"), "3");
        assert_eq!(eval_json_path_text(&obj, ".spec.items[*].name"), "a, b");
        assert_eq!(eval_json_path_text(&obj, ".spec.items[1].name"), "b");
        assert_eq!(
            eval_json_path_text(&obj, ".status.conditions[?(@.type==\"Ready\")].status"),
            "True"
        );
        assert_eq!(eval_json_path_text(&obj, ".spec.missing"), "—");
    }

    #[test]
    fn resolves_short_names_and_groups() {
        let kinds = demo_api_kinds();
        let none = BTreeMap::new();
        assert_eq!(
            resolve_kind("po", &kinds, &none),
            Some(KindRef::Builtin(ResourceKind::Pods))
        );
        assert_eq!(
            resolve_kind("Deploy", &kinds, &none),
            Some(KindRef::Builtin(ResourceKind::Deployments))
        );
        match resolve_kind("pdb", &kinds, &none) {
            Some(KindRef::Api(k)) => assert_eq!(k.plural, "poddisruptionbudgets"),
            other => panic!("pdb resolved to {other:?}"),
        }
        match resolve_kind("PodDisruptionBudget", &kinds, &none) {
            Some(KindRef::Api(k)) => assert_eq!(k.group, "policy"),
            other => panic!("kind name resolved to {other:?}"),
        }
        match resolve_kind("leases.coordination.k8s.io", &kinds, &none) {
            Some(KindRef::Api(k)) => assert_eq!(k.kind, "Lease"),
            other => panic!("plural.group resolved to {other:?}"),
        }
        assert_eq!(resolve_kind("nope", &kinds, &none), None);
    }

    #[test]
    fn user_aliases_use_k9s_format() {
        let aliases =
            parse_aliases("aliases:\n  dp: apps/v1/deployments\n  pp: v1/pods\n  q: quota\n");
        let kinds = demo_api_kinds();
        assert_eq!(
            resolve_kind("dp", &kinds, &aliases),
            Some(KindRef::Builtin(ResourceKind::Deployments))
        );
        assert_eq!(
            resolve_kind("pp", &kinds, &aliases),
            Some(KindRef::Builtin(ResourceKind::Pods))
        );
        match resolve_kind("q", &kinds, &aliases) {
            Some(KindRef::Api(k)) => assert_eq!(k.kind, "ResourceQuota"),
            other => panic!("alias resolved to {other:?}"),
        }
    }

    #[test]
    fn parses_server_tables() {
        let kind = k("demo.qubit.dev", "v1", "Widget", "widgets", &["wg"], true);
        let resp = json!({
            "kind": "Table",
            "apiVersion": "meta.k8s.io/v1",
            "columnDefinitions": [
                { "name": "Name", "type": "string", "priority": 0 },
                { "name": "Color", "type": "string", "priority": 0 },
                { "name": "Phase", "type": "string", "priority": 1 },
                { "name": "Age", "type": "date", "priority": 0 }
            ],
            "rows": [
                { "cells": ["blue", "blue", "Ready", "5m"], "object": { "metadata": { "name": "blue", "namespace": "shop", "uid": "u1", "creationTimestamp": "2026-01-01T00:00:00Z" }, "status": { "phase": "Ready" } } },
                { "cells": ["red", "red", null, "5m"], "object": { "metadata": { "name": "red", "namespace": "shop", "uid": "u2" } } }
            ]
        });
        let t = table_from_response(&kind, &resp);
        let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Color", "Phase", "Age"]);
        assert_eq!(t.columns[1].priority, 1);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[0].cells.len(), 3);
        assert_eq!(t.rows[0].status, "Ready");
        assert_eq!(t.rows[1].cells[1], "—");
        assert_eq!(t.rows[0].raw_json["kind"], "Widget");
        assert_eq!(t.rows[0].kind, ResourceKind::Dynamic);
    }

    #[test]
    fn demo_tables_have_one_cell_per_column() {
        for kind in demo_api_kinds() {
            let t = demo_table(&kind);
            for r in &t.rows {
                assert_eq!(r.cells.len(), t.columns.len(), "{}", kind.kind);
            }
        }
    }
}
