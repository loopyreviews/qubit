//! Acting on resources: edit and apply, set image, CronJob trigger and suspend, node cordon and
//! drain (Eviction API, PDB-aware), node shell debug pods, attach, and delete with options.
//!
//! Every entry point takes the context name and `is_demo`; on the built-in demo cluster nothing is
//! sent anywhere and the call either succeeds as a no-op or says it isn't available there.

use crate::client::{ExecSessionEvent, ExecSessionHandle};
#[cfg(not(target_arch = "wasm32"))]
use crate::client::{connect_context, connect_context_streaming};
use crate::types::ResourceKind;
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use k8s_openapi::api::batch::v1::{CronJob, Job, JobSpec};
use k8s_openapi::api::core::v1::{Node, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{AttachParams, DynamicObject, EvictParams, ListParams, Patch, PatchParams, PostParams, TerminalSize};
use kube::core::params::{DeleteParams, PropagationPolicy};
use kube::core::{ApiResource, GroupVersionKind};
#[cfg(not(target_arch = "wasm32"))]
use kube::{Api, Client};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::actions::*;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(not(target_arch = "wasm32"))]
const FIELD_MANAGER: &str = "qubit-ide";

// ---------------------------------------------------------------------------------------------
// Kinds
// ---------------------------------------------------------------------------------------------

/// The API resource behind one of Qubit's table kinds, for dynamic get/replace/patch/delete.
pub fn api_resource_for(kind: ResourceKind) -> Option<ApiResource> {
    use ResourceKind as K;
    let (group, version, k, plural) = match kind {
        K::Pods => ("", "v1", "Pod", "pods"),
        K::Nodes => ("", "v1", "Node", "nodes"),
        K::Namespaces => ("", "v1", "Namespace", "namespaces"),
        K::Events => ("", "v1", "Event", "events"),
        K::Services => ("", "v1", "Service", "services"),
        K::Endpoints => ("", "v1", "Endpoints", "endpoints"),
        K::ConfigMaps => ("", "v1", "ConfigMap", "configmaps"),
        K::Secrets => ("", "v1", "Secret", "secrets"),
        K::Pvcs => ("", "v1", "PersistentVolumeClaim", "persistentvolumeclaims"),
        K::Pvs => ("", "v1", "PersistentVolume", "persistentvolumes"),
        K::ServiceAccounts => ("", "v1", "ServiceAccount", "serviceaccounts"),
        K::Deployments => ("apps", "v1", "Deployment", "deployments"),
        K::DaemonSets => ("apps", "v1", "DaemonSet", "daemonsets"),
        K::StatefulSets => ("apps", "v1", "StatefulSet", "statefulsets"),
        K::ReplicaSets => ("apps", "v1", "ReplicaSet", "replicasets"),
        K::Jobs => ("batch", "v1", "Job", "jobs"),
        K::CronJobs => ("batch", "v1", "CronJob", "cronjobs"),
        K::Ingresses => ("networking.k8s.io", "v1", "Ingress", "ingresses"),
        K::NetworkPolicies => ("networking.k8s.io", "v1", "NetworkPolicy", "networkpolicies"),
        K::Hpas => ("autoscaling", "v2", "HorizontalPodAutoscaler", "horizontalpodautoscalers"),
        K::StorageClasses => ("storage.k8s.io", "v1", "StorageClass", "storageclasses"),
        K::Roles => ("rbac.authorization.k8s.io", "v1", "Role", "roles"),
        K::ClusterRoles => ("rbac.authorization.k8s.io", "v1", "ClusterRole", "clusterroles"),
        K::RoleBindings => ("rbac.authorization.k8s.io", "v1", "RoleBinding", "rolebindings"),
        K::ClusterRoleBindings => {
            ("rbac.authorization.k8s.io", "v1", "ClusterRoleBinding", "clusterrolebindings")
        }
        K::Crds => (
            "apiextensions.k8s.io",
            "v1",
            "CustomResourceDefinition",
            "customresourcedefinitions",
        ),
        K::ArgoApps => ("argoproj.io", "v1alpha1", "Application", "applications"),
        _ => return None,
    };
    Some(ApiResource {
        group: group.into(),
        version: version.into(),
        api_version: if group.is_empty() { version.into() } else { format!("{group}/{version}") },
        kind: k.into(),
        plural: plural.into(),
    })
}

/// Whether the YAML of this kind can be edited and applied.
pub fn supports_edit(kind: ResourceKind) -> bool {
    api_resource_for(kind).is_some() && !matches!(kind, ResourceKind::Events)
}

/// Kinds whose containers' images can be set.
pub fn supports_set_image(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::Pods
            | ResourceKind::Deployments
            | ResourceKind::StatefulSets
            | ResourceKind::DaemonSets
            | ResourceKind::CronJobs
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn dyn_api(client: Client, ar: &ApiResource, namespace: Option<&str>) -> Api<DynamicObject> {
    match namespace {
        Some(ns) => Api::namespaced_with(client, ns, ar),
        None => Api::all_with(client, ar),
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Short, readable text for a kube error: the API's own message where there is one.
pub fn kube_error_text(e: &kube::Error) -> String {
    match e {
        kube::Error::Api(ae) => ae.message.clone(),
        other => other.to_string(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn api_code(e: &kube::Error) -> Option<u16> {
    match e {
        kube::Error::Api(ae) => Some(ae.code),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Edit and apply
// ---------------------------------------------------------------------------------------------

/// The object as YAML for editing: without `managedFields` and `status`, which the API server owns.
pub fn editable_yaml(obj: &Value) -> String {
    let mut v = obj.clone();
    if let Some(map) = v.as_object_mut() {
        map.remove("status");
        if let Some(meta) = map.get_mut("metadata").and_then(|m| m.as_object_mut()) {
            meta.remove("managedFields");
        }
    }
    serde_yaml::to_string(&v).unwrap_or_else(|e| format!("# YAML serialization error: {e}"))
}

#[cfg(not(target_arch = "wasm32"))]
/// Fresh copy of the object from the API server (for its current resourceVersion), as editable
/// YAML. On the demo cluster the row's own JSON is used.
pub async fn fetch_for_edit(
    context_name: &str,
    is_demo: bool,
    kind: ResourceKind,
    namespace: Option<&str>,
    name: &str,
    fallback: &Value,
) -> Result<String> {
    if is_demo {
        return Ok(editable_yaml(fallback));
    }
    let ar = api_resource_for(kind).ok_or_else(|| anyhow!("{} can't be edited", kind.label()))?;
    let (client, _) = connect_context(context_name).await?;
    let ns = if kind.is_namespaced() { namespace } else { None };
    let obj = dyn_api(client, &ar, ns)
        .get(name)
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    let mut v = serde_json::to_value(&obj)?;
    // DynamicObject drops nothing, but make sure apiVersion/kind are present for a later replace.
    if let Some(map) = v.as_object_mut() {
        map.entry("apiVersion").or_insert_with(|| Value::String(ar.api_version.clone()));
        map.entry("kind").or_insert_with(|| Value::String(ar.kind.clone()));
    }
    Ok(editable_yaml(&v))
}

/// Why an apply didn't go through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApplyError {
    /// Someone changed the object since it was opened (409); reload and edit again.
    Conflict(String),
    /// The YAML or the object is invalid (parse error or the API's 422/400 message).
    Invalid(String),
    /// Anything else (connection, permission).
    Other(String),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(m) | Self::Invalid(m) | Self::Other(m) => f.write_str(m),
        }
    }
}

/// What the edited YAML names, checked against what was opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditTarget {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub namespace: Option<String>,
}

/// Parse edited YAML into an object and check it still names the same resource.
pub fn parse_edited_yaml(yaml: &str, opened: Option<&EditTarget>) -> Result<(Value, EditTarget), ApplyError> {
    let v: Value = serde_yaml::from_str::<serde_yaml::Value>(yaml)
        .map_err(|e| ApplyError::Invalid(format!("YAML: {e}")))
        .and_then(|y| serde_json::to_value(y).map_err(|e| ApplyError::Invalid(format!("YAML: {e}"))))?;
    if !v.is_object() {
        return Err(ApplyError::Invalid("YAML must be a single object".into()));
    }
    let s = |p: &str| v.pointer(p).and_then(|x| x.as_str()).map(str::to_string);
    let target = EditTarget {
        api_version: s("/apiVersion").ok_or_else(|| ApplyError::Invalid("apiVersion is missing".into()))?,
        kind: s("/kind").ok_or_else(|| ApplyError::Invalid("kind is missing".into()))?,
        name: s("/metadata/name").ok_or_else(|| ApplyError::Invalid("metadata.name is missing".into()))?,
        namespace: s("/metadata/namespace"),
    };
    if let Some(o) = opened {
        if o.kind != target.kind || o.name != target.name {
            return Err(ApplyError::Invalid(format!(
                "Kind and name can't change while editing (expected {} {})",
                o.kind, o.name
            )));
        }
        if o.namespace.is_some() && target.namespace.is_some() && o.namespace != target.namespace {
            return Err(ApplyError::Invalid("Namespace can't change while editing".into()));
        }
    }
    Ok((v, target))
}

/// Outcome of a successful apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApplyOutcome {
    Applied,
    Unchanged,
    /// Demo cluster: validated locally, nothing sent.
    Demo,
}

#[cfg(not(target_arch = "wasm32"))]
/// Replace the object with the edited YAML. The YAML's `resourceVersion` makes the API server
/// refuse the write (409) if the object changed since it was opened.
pub async fn apply_edited_yaml(
    context_name: &str,
    is_demo: bool,
    yaml: &str,
    opened: Option<&EditTarget>,
) -> std::result::Result<ApplyOutcome, ApplyError> {
    let (v, target) = parse_edited_yaml(yaml, opened)?;
    if is_demo {
        return Ok(ApplyOutcome::Demo);
    }
    let (client, _) = connect_context(context_name)
        .await
        .map_err(|e| ApplyError::Other(format!("{e:#}")))?;
    let (group, version) = match target.api_version.split_once('/') {
        Some((g, v)) => (g.to_string(), v.to_string()),
        None => (String::new(), target.api_version.clone()),
    };
    let gvk = GroupVersionKind::gvk(&group, &version, &target.kind);
    let (ar, caps) = kube::discovery::pinned_kind(&client, &gvk)
        .await
        .map_err(|e| ApplyError::Other(kube_error_text(&e)))?;
    let namespaced = caps.scope == kube::discovery::Scope::Namespaced;
    let ns = if namespaced {
        Some(target.namespace.clone().or_else(|| opened.and_then(|o| o.namespace.clone())).unwrap_or_else(|| "default".into()))
    } else {
        None
    };
    let before = v.pointer("/metadata/resourceVersion").and_then(|x| x.as_str()).map(str::to_string);
    let obj: DynamicObject =
        serde_json::from_value(v).map_err(|e| ApplyError::Invalid(format!("{e}")))?;
    let pp = PostParams { dry_run: false, field_manager: Some(FIELD_MANAGER.into()) };
    match dyn_api(client, &ar, ns.as_deref()).replace(&target.name, &pp, &obj).await {
        Ok(after) => {
            if before.is_some() && after.metadata.resource_version == before {
                Ok(ApplyOutcome::Unchanged)
            } else {
                Ok(ApplyOutcome::Applied)
            }
        }
        Err(e) => Err(match api_code(&e) {
            Some(409) => ApplyError::Conflict(kube_error_text(&e)),
            Some(400) | Some(422) => ApplyError::Invalid(kube_error_text(&e)),
            _ => ApplyError::Other(kube_error_text(&e)),
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// Set image
// ---------------------------------------------------------------------------------------------

/// Strategic-merge patch that sets one container's image (containers merge by name).
pub fn set_image_patch(kind: ResourceKind, container: &str, image: &str, init: bool) -> Result<Value> {
    let list = if init { "initContainers" } else { "containers" };
    let entry = json!([{ "name": container, "image": image }]);
    let pod_spec = json!({ list: entry });
    Ok(match kind {
        ResourceKind::Pods => json!({ "spec": pod_spec }),
        ResourceKind::Deployments | ResourceKind::StatefulSets | ResourceKind::DaemonSets => {
            json!({ "spec": { "template": { "spec": pod_spec } } })
        }
        ResourceKind::CronJobs => {
            json!({ "spec": { "jobTemplate": { "spec": { "template": { "spec": pod_spec } } } } })
        }
        other => bail!("set image isn't supported for {}", other.label()),
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// Set a container's image on a Pod, Deployment, StatefulSet, DaemonSet or CronJob.
#[allow(clippy::too_many_arguments)]
pub async fn set_image(
    context_name: &str,
    is_demo: bool,
    kind: ResourceKind,
    namespace: &str,
    name: &str,
    container: &str,
    image: &str,
    init: bool,
) -> Result<()> {
    let image = image.trim();
    if image.is_empty() {
        bail!("image is empty");
    }
    let patch = set_image_patch(kind, container, image, init)?;
    if is_demo {
        return Ok(());
    }
    let ar = api_resource_for(kind).ok_or_else(|| anyhow!("unsupported kind"))?;
    let (client, _) = connect_context(context_name).await?;
    dyn_api(client, &ar, Some(namespace))
        .patch(name, &PatchParams::default(), &Patch::Strategic(patch))
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// CronJobs
// ---------------------------------------------------------------------------------------------

/// `<cronjob>-manual-<suffix>`, kept within the 63-character name limit.
pub fn manual_job_name(cronjob: &str, suffix: &str) -> String {
    let tail = format!("-manual-{suffix}");
    let keep = 63usize.saturating_sub(tail.len());
    let head: String = cronjob.chars().take(keep).collect();
    format!("{}{tail}", head.trim_end_matches('-'))
}

#[cfg(not(target_arch = "wasm32"))]
fn random_suffix(len: usize) -> String {
    const ALPHABET: &[u8] = b"bcdfghjklmnpqrstvwxz2456789";
    let mut seed = Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64 ^ (std::process::id() as u64) << 17;
    (0..len)
        .map(|_| {
            // xorshift64*
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            let v = seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
            ALPHABET[(v % ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

/// The Job `kubectl create job --from=cronjob/<name>` makes: the CronJob's job template, its
/// labels and annotations plus `cronjob.kubernetes.io/instantiate: manual` and the scheduled
/// timestamp annotation, owned by the CronJob.
pub fn job_from_cronjob(cj: &CronJob, job_name: &str, now: DateTime<Utc>) -> Result<Job> {
    let spec = cj.spec.as_ref().ok_or_else(|| anyhow!("CronJob has no spec"))?;
    let tmpl = &spec.job_template;
    let tmeta = tmpl.metadata.clone().unwrap_or_default();
    let mut annotations: BTreeMap<String, String> = tmeta.annotations.unwrap_or_default();
    annotations.insert("cronjob.kubernetes.io/instantiate".into(), "manual".into());
    annotations.insert(
        "batch.kubernetes.io/cronjob-scheduled-timestamp".into(),
        now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    );
    let owner = match (&cj.metadata.name, &cj.metadata.uid) {
        (Some(n), Some(uid)) => Some(vec![OwnerReference {
            api_version: "batch/v1".into(),
            kind: "CronJob".into(),
            name: n.clone(),
            uid: uid.clone(),
            controller: Some(true),
            block_owner_deletion: Some(true),
        }]),
        _ => None,
    };
    Ok(Job {
        metadata: ObjectMeta {
            name: Some(job_name.into()),
            namespace: cj.metadata.namespace.clone(),
            labels: tmeta.labels,
            annotations: Some(annotations),
            owner_references: owner,
            ..Default::default()
        },
        spec: Some(tmpl.spec.clone().unwrap_or_else(JobSpec::default)),
        status: None,
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// Run a CronJob now. Returns the new Job's name.
pub async fn trigger_cronjob(context_name: &str, is_demo: bool, namespace: &str, name: &str) -> Result<String> {
    let job_name = manual_job_name(name, &random_suffix(5));
    if is_demo {
        return Ok(job_name);
    }
    let (client, _) = connect_context(context_name).await?;
    let cj = Api::<CronJob>::namespaced(client.clone(), namespace)
        .get(name)
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    let job = job_from_cronjob(&cj, &job_name, Utc::now())?;
    let pp = PostParams { dry_run: false, field_manager: Some(FIELD_MANAGER.into()) };
    Api::<Job>::namespaced(client, namespace)
        .create(&pp, &job)
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    Ok(job_name)
}

#[cfg(not(target_arch = "wasm32"))]
/// Suspend or resume a CronJob.
pub async fn set_cronjob_suspend(
    context_name: &str,
    is_demo: bool,
    namespace: &str,
    name: &str,
    suspend: bool,
) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    Api::<CronJob>::namespaced(client, namespace)
        .patch(name, &PatchParams::default(), &Patch::Merge(json!({ "spec": { "suspend": suspend } })))
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Delete with options
// ---------------------------------------------------------------------------------------------

/// What happens to the objects a deleted object owns.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Cascade {
    /// Delete now, dependents in the background (kubectl's default).
    #[default]
    Background,
    /// Wait for dependents to be deleted first.
    Foreground,
    /// Leave dependents behind.
    Orphan,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeleteOptions {
    /// Delete immediately (grace period 0), like `kubectl delete --force --grace-period=0`.
    pub force: bool,
    pub cascade: Cascade,
}

pub fn delete_params(opts: DeleteOptions) -> DeleteParams {
    DeleteParams {
        propagation_policy: Some(match opts.cascade {
            Cascade::Background => PropagationPolicy::Background,
            Cascade::Foreground => PropagationPolicy::Foreground,
            Cascade::Orphan => PropagationPolicy::Orphan,
        }),
        grace_period_seconds: opts.force.then_some(0),
        ..DeleteParams::default()
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Delete any table kind with a cascade policy and optional force.
pub async fn delete_with_options(
    context_name: &str,
    is_demo: bool,
    kind: ResourceKind,
    namespace: Option<&str>,
    name: &str,
    opts: DeleteOptions,
) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let ar = api_resource_for(kind).ok_or_else(|| anyhow!("{} can't be deleted here", kind.label()))?;
    let (client, _) = connect_context(context_name).await?;
    let ns = if kind.is_namespaced() { Some(namespace.unwrap_or("default")) } else { None };
    dyn_api(client, &ar, ns)
        .delete(name, &delete_params(opts))
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Nodes: cordon, drain
// ---------------------------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
/// Mark a node unschedulable (cordon) or schedulable again (uncordon).
pub async fn set_node_unschedulable(context_name: &str, is_demo: bool, node: &str, on: bool) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    Api::<Node>::all(client)
        .patch(node, &PatchParams::default(), &Patch::Merge(json!({ "spec": { "unschedulable": on } })))
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrainOptions {
    /// Skip DaemonSet-managed pods instead of refusing to drain.
    pub ignore_daemonsets: bool,
    /// Evict pods using emptyDir volumes (their data is lost).
    pub delete_emptydir_data: bool,
    /// Also evict pods no controller manages (they won't come back).
    pub force: bool,
    /// Seconds each pod gets to terminate; `None` uses the pod's own.
    pub grace_period: Option<u32>,
    /// Give up after this long.
    pub timeout: Duration,
}

impl Default for DrainOptions {
    fn default() -> Self {
        Self {
            ignore_daemonsets: true,
            delete_emptydir_data: false,
            force: false,
            grace_period: None,
            timeout: Duration::from_secs(300),
        }
    }
}

/// Which pods a drain evicts, which it skips, and which stop it (kubectl's drain filters).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrainPlan {
    /// `namespace/name`.
    pub evict: Vec<String>,
    /// Left on the node, with why (DaemonSet pods, mirror pods).
    pub skipped: Vec<(String, String)>,
    /// Pods that stop the drain unless an option allows them.
    pub blocked: Vec<(String, String)>,
}

fn pod_key(p: &Pod) -> String {
    format!(
        "{}/{}",
        p.metadata.namespace.as_deref().unwrap_or("default"),
        p.metadata.name.as_deref().unwrap_or("")
    )
}

fn pod_finished(p: &Pod) -> bool {
    matches!(
        p.status.as_ref().and_then(|s| s.phase.as_deref()),
        Some("Succeeded") | Some("Failed")
    )
}

fn controller_kind(p: &Pod) -> Option<&str> {
    p.metadata
        .owner_references
        .as_ref()?
        .iter()
        .find(|o| o.controller == Some(true))
        .map(|o| o.kind.as_str())
}

fn has_local_storage(p: &Pod) -> bool {
    p.spec
        .as_ref()
        .and_then(|s| s.volumes.as_ref())
        .is_some_and(|vs| vs.iter().any(|v| v.empty_dir.is_some()))
}

/// Sort a node's pods the way `kubectl drain` does.
pub fn plan_drain(pods: &[Pod], opts: &DrainOptions) -> DrainPlan {
    let mut plan = DrainPlan::default();
    for p in pods {
        let key = pod_key(p);
        let finished = pod_finished(p);
        // Mirror (static) pods belong to the kubelet; the API can't remove them.
        if p.metadata
            .annotations
            .as_ref()
            .is_some_and(|a| a.contains_key("kubernetes.io/config.mirror"))
        {
            plan.skipped.push((key, "Static pod".into()));
            continue;
        }
        let ctrl = controller_kind(p);
        if ctrl == Some("DaemonSet") && !finished {
            if opts.ignore_daemonsets {
                plan.skipped.push((key, "DaemonSet".into()));
            } else {
                plan.blocked.push((key, "Managed by a DaemonSet".into()));
            }
            continue;
        }
        if has_local_storage(p) && !finished && !opts.delete_emptydir_data {
            plan.blocked.push((key, "Uses emptyDir data".into()));
            continue;
        }
        if ctrl.is_none() && !finished && !opts.force {
            plan.blocked.push((key, "Not managed by a controller".into()));
            continue;
        }
        plan.evict.push(key);
    }
    plan
}

/// Progress of a drain, streamed to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrainEvent {
    Cordoned,
    Planned(DrainPlan),
    /// The drain can't start: these pods need an option.
    Blocked(Vec<(String, String)>),
    Evicting(String),
    /// A disruption budget refused the eviction for now; retrying.
    Waiting(String, String),
    Gone(String),
    Failed(String, String),
    Done { evicted: usize, failed: usize },
    Error(String),
}

#[cfg(not(target_arch = "wasm32"))]
/// Cordon, then evict every pod the plan allows (honouring PodDisruptionBudgets: a 429 is retried
/// every few seconds until the timeout), then wait for them to be gone.
pub async fn drain_node(
    context_name: String,
    is_demo: bool,
    node: String,
    opts: DrainOptions,
    tx: tokio::sync::mpsc::UnboundedSender<DrainEvent>,
) {
    if is_demo {
        let _ = tx.send(DrainEvent::Cordoned);
        let plan = DrainPlan {
            evict: vec!["production/checkout-api-7d9f8b6c5-x2k4p".into(), "production/cart-6c9d7f5b8-q8v2n".into()],
            skipped: vec![("kube-system/kube-proxy-demo".into(), "DaemonSet".into())],
            blocked: vec![],
        };
        let _ = tx.send(DrainEvent::Planned(plan.clone()));
        for p in &plan.evict {
            let _ = tx.send(DrainEvent::Evicting(p.clone()));
            tokio::time::sleep(Duration::from_millis(350)).await;
            let _ = tx.send(DrainEvent::Gone(p.clone()));
        }
        let _ = tx.send(DrainEvent::Done { evicted: plan.evict.len(), failed: 0 });
        return;
    }
    if let Err(e) = drain_live(&context_name, &node, &opts, &tx).await {
        let _ = tx.send(DrainEvent::Error(format!("{e:#}")));
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn drain_live(
    context_name: &str,
    node: &str,
    opts: &DrainOptions,
    tx: &tokio::sync::mpsc::UnboundedSender<DrainEvent>,
) -> Result<()> {
    let started = Instant::now();
    let (client, _) = connect_context(context_name).await?;
    Api::<Node>::all(client.clone())
        .patch(node, &PatchParams::default(), &Patch::Merge(json!({ "spec": { "unschedulable": true } })))
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?;
    let _ = tx.send(DrainEvent::Cordoned);

    let lp = ListParams::default().fields(&format!("spec.nodeName={node}"));
    let pods = Api::<Pod>::all(client.clone())
        .list(&lp)
        .await
        .map_err(|e| anyhow!(kube_error_text(&e)))?
        .items;
    let plan = plan_drain(&pods, opts);
    if !plan.blocked.is_empty() {
        let _ = tx.send(DrainEvent::Blocked(plan.blocked.clone()));
        return Ok(());
    }
    let _ = tx.send(DrainEvent::Planned(plan.clone()));

    let uids: BTreeMap<String, Option<String>> =
        pods.iter().map(|p| (pod_key(p), p.metadata.uid.clone())).collect();
    let deadline = started + opts.timeout;
    let futs = plan.evict.iter().cloned().map(|key| {
        let client = client.clone();
        let tx = tx.clone();
        let uid = uids.get(&key).cloned().flatten();
        let grace = opts.grace_period;
        async move {
            let (ns, name) = key.split_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
            let api: Api<Pod> = Api::namespaced(client, &ns);
            let _ = tx.send(DrainEvent::Evicting(key.clone()));
            let ep = EvictParams {
                delete_options: Some(DeleteParams { grace_period_seconds: grace, ..DeleteParams::default() }),
                ..EvictParams::default()
            };
            loop {
                match api.evict(&name, &ep).await {
                    Ok(_) => break,
                    Err(e) if api_code(&e) == Some(404) => break,
                    Err(e) if api_code(&e) == Some(429) => {
                        if Instant::now() >= deadline {
                            let _ = tx.send(DrainEvent::Failed(key.clone(), "Timed out waiting for a disruption budget".into()));
                            return false;
                        }
                        let _ = tx.send(DrainEvent::Waiting(key.clone(), kube_error_text(&e)));
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    Err(e) => {
                        let _ = tx.send(DrainEvent::Failed(key.clone(), kube_error_text(&e)));
                        return false;
                    }
                }
            }
            // Wait until it's gone (or replaced by a pod with the same name but a new uid).
            loop {
                match api.get_opt(&name).await {
                    Ok(None) => break,
                    Ok(Some(p)) if p.metadata.uid != uid => break,
                    Ok(Some(_)) => {}
                    Err(e) => {
                        let _ = tx.send(DrainEvent::Failed(key.clone(), kube_error_text(&e)));
                        return false;
                    }
                }
                if Instant::now() >= deadline {
                    let _ = tx.send(DrainEvent::Failed(key.clone(), "Timed out waiting for it to terminate".into()));
                    return false;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            let _ = tx.send(DrainEvent::Gone(key.clone()));
            true
        }
    });
    let results = futures::future::join_all(futs).await;
    let evicted = results.iter().filter(|ok| **ok).count();
    let _ = tx.send(DrainEvent::Done { evicted, failed: results.len() - evicted });
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Node shell
// ---------------------------------------------------------------------------------------------

pub const NODE_SHELL_IMAGE: &str = "busybox:1.37";
pub const NODE_SHELL_NAMESPACE: &str = "default";

/// Command run in the node shell pod to enter the host's namespaces with a login-ish shell.
pub fn node_shell_command() -> Vec<String> {
    [
        "nsenter", "--target", "1", "--mount", "--uts", "--ipc", "--net", "--pid", "--", "sh", "-c",
        "export TERM=xterm-256color; if command -v bash >/dev/null 2>&1; then exec bash -l; else exec sh -l; fi",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// A privileged pod pinned to `node`, sharing the host's PID, network and IPC namespaces, that
/// sleeps until it's deleted. The shell enters PID 1's namespaces with `nsenter`.
pub fn node_shell_pod(node: &str, pod_name: &str, namespace: &str, image: &str) -> Pod {
    let v = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {
            "name": pod_name,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/managed-by": "qubit",
                "qubit.dev/node-shell": "true",
            },
            "annotations": { "qubit.dev/node": node },
        },
        "spec": {
            "nodeName": node,
            "hostPID": true,
            "hostNetwork": true,
            "hostIPC": true,
            "restartPolicy": "Never",
            "terminationGracePeriodSeconds": 0,
            "tolerations": [{ "operator": "Exists" }],
            "containers": [{
                "name": "shell",
                "image": image,
                "command": ["sleep", "86400"],
                "stdin": true,
                "tty": true,
                "securityContext": { "privileged": true },
            }],
        },
    });
    serde_json::from_value(v).expect("node shell pod spec is valid")
}

/// Name for a node shell pod: `qubit-shell-<node>-<suffix>`, within 63 characters.
pub fn node_shell_pod_name(node: &str, suffix: &str) -> String {
    let tail = format!("-{suffix}");
    let base: String = format!("qubit-shell-{node}")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' })
        .take(63 - tail.len())
        .collect();
    format!("{}{tail}", base.trim_end_matches('-'))
}

#[cfg(not(target_arch = "wasm32"))]
/// Start a node shell pod and wait until it runs. Returns `(namespace, pod)`.
pub async fn create_node_shell(
    context_name: &str,
    is_demo: bool,
    node: &str,
    progress: impl Fn(String),
) -> Result<(String, String)> {
    if is_demo {
        bail!("Node shells aren't available on the demo cluster");
    }
    let (client, _) = connect_context(context_name).await?;
    let ns = NODE_SHELL_NAMESPACE.to_string();
    let name = node_shell_pod_name(node, &random_suffix(5));
    let api: Api<Pod> = Api::namespaced(client, &ns);
    let pod = node_shell_pod(node, &name, &ns, NODE_SHELL_IMAGE);
    let pp = PostParams { dry_run: false, field_manager: Some(FIELD_MANAGER.into()) };
    api.create(&pp, &pod).await.map_err(|e| anyhow!(kube_error_text(&e)))?;
    progress(format!("Created pod {ns}/{name}, waiting for it to start…"));
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut last = String::new();
    loop {
        let p = api.get(&name).await.map_err(|e| anyhow!(kube_error_text(&e)))?;
        let status = p.status.clone().unwrap_or_default();
        if status.phase.as_deref() == Some("Running") {
            return Ok((ns, name));
        }
        if matches!(status.phase.as_deref(), Some("Failed") | Some("Succeeded")) {
            let _ = api.delete(&name, &DeleteParams { grace_period_seconds: Some(0), ..Default::default() }).await;
            bail!("node shell pod stopped ({})", status.phase.unwrap_or_default());
        }
        let waiting = status
            .container_statuses
            .unwrap_or_default()
            .into_iter()
            .find_map(|c| c.state.and_then(|s| s.waiting))
            .map(|w| w.reason.unwrap_or_default())
            .unwrap_or_default();
        if !waiting.is_empty() && waiting != last {
            if matches!(waiting.as_str(), "ErrImagePull" | "ImagePullBackOff" | "InvalidImageName") {
                let _ = api.delete(&name, &DeleteParams { grace_period_seconds: Some(0), ..Default::default() }).await;
                bail!("couldn't pull {NODE_SHELL_IMAGE} ({waiting})");
            }
            progress(format!("{waiting}…"));
            last = waiting;
        }
        if Instant::now() >= deadline {
            let _ = api.delete(&name, &DeleteParams { grace_period_seconds: Some(0), ..Default::default() }).await;
            bail!("node shell pod didn't start within 2 minutes");
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Delete a pod immediately (grace period 0). Used to clean up node shell pods.
pub async fn delete_pod_now(context_name: &str, is_demo: bool, namespace: &str, name: &str) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    match Api::<Pod>::namespaced(client, namespace)
        .delete(name, &DeleteParams { grace_period_seconds: Some(0), ..Default::default() })
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if api_code(&e) == Some(404) => Ok(()),
        Err(e) => Err(anyhow!(kube_error_text(&e))),
    }
}

// ---------------------------------------------------------------------------------------------
// Interactive sessions: exec with a command, attach
// ---------------------------------------------------------------------------------------------

/// What an interactive session runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TtyMode {
    /// `exec` this command with a TTY.
    Exec(Vec<String>),
    /// Attach to the container's main process. `tty`/`stdin` follow the container spec.
    Attach { tty: bool, stdin: bool },
}

/// Whether a container was started with a TTY and stdin (so attach can be interactive).
pub fn container_tty_stdin(pod_json: &Value, container: &str) -> (bool, bool) {
    let find = |list: &str| {
        pod_json
            .pointer(&format!("/spec/{list}"))
            .and_then(|v| v.as_array())
            .and_then(|a| a.iter().find(|c| c.get("name").and_then(|n| n.as_str()) == Some(container)))
            .cloned()
    };
    let c = find("containers").or_else(|| find("ephemeralContainers"));
    let flag = |k: &str| c.as_ref().and_then(|c| c.get(k)).and_then(|v| v.as_bool()).unwrap_or(false);
    (flag("tty"), flag("stdin"))
}

#[cfg(not(target_arch = "wasm32"))]
/// Open an interactive session (exec with a command, or attach) and stream it like
/// `spawn_pod_exec_session`, so it drops into the same terminal.
#[allow(clippy::too_many_arguments)]
pub fn spawn_pod_tty_session(
    context_name: String,
    is_demo: bool,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    mode: TtyMode,
    cols: u16,
    rows: u16,
) -> (ExecSessionHandle, tokio::sync::mpsc::UnboundedReceiver<ExecSessionEvent>) {
    let (stdin_tx, stdin_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (resize_tx, resize_rx) = tokio::sync::mpsc::unbounded_channel::<(u16, u16)>();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel::<ExecSessionEvent>();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    if is_demo {
        let what = match mode {
            TtyMode::Attach { .. } => "Attach",
            TtyMode::Exec(_) => "This session",
        };
        let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!(
            "{what} isn't available on the demo cluster"
        ))));
    } else {
        tokio::spawn(run_tty_session(
            context_name, namespace, pod_name, container, mode, cols, rows, stdin_rx, resize_rx,
            shutdown_rx, event_tx,
        ));
    }
    (ExecSessionHandle::from_channels(stdin_tx, resize_tx, shutdown_tx), event_rx)
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
async fn run_tty_session(
    context_name: String,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    mode: TtyMode,
    cols: u16,
    rows: u16,
    mut stdin_rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    mut resize_rx: tokio::sync::mpsc::UnboundedReceiver<(u16, u16)>,
    mut shutdown_rx: tokio::sync::oneshot::Receiver<()>,
    event_tx: tokio::sync::mpsc::UnboundedSender<ExecSessionEvent>,
) {
    let client = match connect_context_streaming(&context_name).await {
        Ok((c, _)) => c,
        Err(e) => {
            let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!("{e:#}"))));
            return;
        }
    };
    let pods: Api<Pod> = Api::namespaced(client, &namespace);
    let (tty, stdin) = match &mode {
        TtyMode::Exec(_) => (true, true),
        TtyMode::Attach { tty, stdin } => (*tty, *stdin),
    };
    let mut ap = AttachParams::default().stdin(stdin).stdout(true).stderr(!tty).tty(tty);
    if let Some(c) = container {
        ap = ap.container(c);
    }
    let res = match &mode {
        TtyMode::Exec(cmd) => pods.exec(&pod_name, cmd.clone(), &ap).await,
        TtyMode::Attach { .. } => pods.attach(&pod_name, &ap).await,
    };
    let mut attached = match res {
        Ok(a) => a,
        Err(e) => {
            let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!(
                "{namespace}/{pod_name}: {}",
                kube_error_text(&e)
            ))));
            return;
        }
    };
    let mut pty_in = attached.stdin();
    let Some(mut out) = attached.stdout() else {
        let _ = event_tx.send(ExecSessionEvent::Closed(Some("no output stream".into())));
        return;
    };
    let mut err = attached.stderr();
    let mut size_tx = attached.terminal_size();
    if let Some(ref mut tx) = size_tx {
        use futures::SinkExt;
        let _ = tx.send(TerminalSize { width: cols.max(2), height: rows.max(2) }).await;
    }
    let _ = event_tx.send(ExecSessionEvent::Connected);
    if matches!(mode, TtyMode::Attach { .. }) {
        let note = if stdin {
            "\x1b[38;2;142;142;148m[Attached. Output from now on; press Enter if the prompt doesn't show]\x1b[0m\r\n"
        } else {
            "\x1b[38;2;142;142;148m[Attached read-only: the container wasn't started with stdin]\x1b[0m\r\n"
        };
        let _ = event_tx.send(ExecSessionEvent::Output(note.as_bytes().to_vec()));
    }

    let mut buf = [0u8; 8192];
    let mut ebuf = [0u8; 4096];
    let mut err_open = err.is_some();
    loop {
        tokio::select! {
            _ = &mut shutdown_rx => {
                if let Some(ref mut i) = pty_in { let _ = i.shutdown().await; }
                break;
            }
            r = out.read(&mut buf) => match r {
                Ok(0) => { let _ = event_tx.send(ExecSessionEvent::Closed(None)); break; }
                Ok(n) => { if event_tx.send(ExecSessionEvent::Output(buf[..n].to_vec())).is_err() { break; } }
                Err(e) => { let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!("stream read error: {e}")))); break; }
            },
            r = async { match err.as_mut() { Some(e) => e.read(&mut ebuf).await, None => std::future::pending().await } }, if err_open => match r {
                Ok(0) | Err(_) => err_open = false,
                Ok(n) => {
                    // Without a TTY, stderr needs its own CRLFs.
                    let text = String::from_utf8_lossy(&ebuf[..n]).replace('\n', "\r\n");
                    let _ = event_tx.send(ExecSessionEvent::Output(text.into_bytes()));
                }
            },
            m = stdin_rx.recv() => match m {
                Some(bytes) => {
                    if let Some(ref mut i) = pty_in {
                        if let Err(e) = i.write_all(&bytes).await {
                            let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!("stream write error: {e}"))));
                            break;
                        }
                        let _ = i.flush().await;
                    }
                }
                None => { if let Some(ref mut i) = pty_in { let _ = i.shutdown().await; } break; }
            },
            s = resize_rx.recv() => {
                if let (Some((w, h)), Some(tx)) = (s, size_tx.as_mut()) {
                    use futures::SinkExt;
                    let _ = tx.send(TerminalSize { width: w, height: h }).await;
                }
            }
        }
    }
    drop(pty_in);
    drop(out);
    drop(size_tx);
    let _ = tokio::time::timeout(Duration::from_millis(500), attached.join()).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pod(v: Value) -> Pod {
        serde_json::from_value(v).unwrap()
    }

    fn owned(kind: &str, name: &str, extra: Value) -> Pod {
        let mut v = json!({
            "metadata": { "name": name, "namespace": "ns",
                "ownerReferences": [{ "apiVersion": "apps/v1", "kind": kind, "name": "o", "uid": "u", "controller": true }] },
            "spec": { "containers": [{ "name": "c" }] },
            "status": { "phase": "Running" }
        });
        if let Some(obj) = extra.as_object() {
            for (k, val) in obj {
                v.as_object_mut().unwrap().insert(k.clone(), val.clone());
            }
        }
        pod(v)
    }

    #[test]
    fn drain_plan_follows_kubectl_filters() {
        let rs = owned("ReplicaSet", "web", json!({}));
        let ds = owned("DaemonSet", "agent", json!({}));
        let bare = pod(json!({ "metadata": { "name": "bare", "namespace": "ns" }, "spec": { "containers": [] }, "status": { "phase": "Running" } }));
        let done = pod(json!({ "metadata": { "name": "done", "namespace": "ns" }, "spec": { "containers": [] }, "status": { "phase": "Succeeded" } }));
        let mirror = pod(json!({ "metadata": { "name": "etcd", "namespace": "kube-system", "annotations": { "kubernetes.io/config.mirror": "x" } }, "spec": { "containers": [] } }));
        let mut scratch = owned("ReplicaSet", "scratch", json!({}));
        scratch.spec.as_mut().unwrap().volumes = Some(vec![serde_json::from_value(json!({ "name": "t", "emptyDir": {} })).unwrap()]);
        let pods = vec![rs, ds, bare, done, mirror, scratch];

        let plan = plan_drain(&pods, &DrainOptions::default());
        assert_eq!(plan.evict, vec!["ns/web", "ns/done"]);
        assert_eq!(plan.skipped, vec![("ns/agent".into(), "DaemonSet".into()), ("kube-system/etcd".into(), "Static pod".into())]);
        assert_eq!(
            plan.blocked,
            vec![("ns/bare".into(), "Not managed by a controller".into()), ("ns/scratch".into(), "Uses emptyDir data".into())]
        );

        let all = DrainOptions { ignore_daemonsets: false, delete_emptydir_data: true, force: true, ..Default::default() };
        let plan = plan_drain(&pods, &all);
        assert_eq!(plan.evict, vec!["ns/web", "ns/bare", "ns/done", "ns/scratch"]);
        assert_eq!(plan.blocked, vec![("ns/agent".into(), "Managed by a DaemonSet".into())]);
    }

    #[test]
    fn job_from_cronjob_matches_kubectl_create_job_from() {
        let cj: CronJob = serde_json::from_value(json!({
            "metadata": { "name": "report", "namespace": "shop", "uid": "cj-uid" },
            "spec": {
                "schedule": "0 3 * * *",
                "jobTemplate": {
                    "metadata": { "labels": { "job": "report" }, "annotations": { "team": "data" } },
                    "spec": { "backoffLimit": 2, "template": { "spec": { "restartPolicy": "Never", "containers": [{ "name": "r", "image": "busybox" }] } } }
                }
            }
        }))
        .unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-05T10:00:00Z").unwrap().with_timezone(&Utc);
        let job = job_from_cronjob(&cj, "report-manual-abcde", now).unwrap();
        assert_eq!(job.metadata.name.as_deref(), Some("report-manual-abcde"));
        assert_eq!(job.metadata.namespace.as_deref(), Some("shop"));
        assert_eq!(job.metadata.labels.unwrap()["job"], "report");
        let ann = job.metadata.annotations.unwrap();
        assert_eq!(ann["cronjob.kubernetes.io/instantiate"], "manual");
        assert_eq!(ann["batch.kubernetes.io/cronjob-scheduled-timestamp"], "2026-12-05T10:00:00Z");
        assert_eq!(ann["team"], "data");
        let owner = &job.metadata.owner_references.unwrap()[0];
        assert_eq!((owner.kind.as_str(), owner.name.as_str(), owner.uid.as_str()), ("CronJob", "report", "cj-uid"));
        assert_eq!(owner.controller, Some(true));
        let spec = job.spec.unwrap();
        assert_eq!(spec.backoff_limit, Some(2));
        assert_eq!(spec.template.spec.unwrap().containers[0].image.as_deref(), Some("busybox"));
    }

    #[test]
    fn manual_job_names_fit_the_limit() {
        assert_eq!(manual_job_name("report", "abcde"), "report-manual-abcde");
        let long = "a".repeat(80);
        let n = manual_job_name(&long, "abcde");
        assert_eq!(n.len(), 63);
        assert!(n.ends_with("-manual-abcde"));
        assert_eq!(random_suffix(5).len(), 5);
    }

    #[test]
    fn set_image_patches_the_right_path() {
        let p = set_image_patch(ResourceKind::Deployments, "web", "nginx:1.27", false).unwrap();
        assert_eq!(p, json!({ "spec": { "template": { "spec": { "containers": [{ "name": "web", "image": "nginx:1.27" }] } } } }));
        let p = set_image_patch(ResourceKind::CronJobs, "r", "busybox", true).unwrap();
        assert_eq!(p.pointer("/spec/jobTemplate/spec/template/spec/initContainers/0/image"), Some(&json!("busybox")));
        let p = set_image_patch(ResourceKind::Pods, "c", "x", false).unwrap();
        assert_eq!(p.pointer("/spec/containers/0/name"), Some(&json!("c")));
        assert!(set_image_patch(ResourceKind::Services, "c", "x", false).is_err());
    }

    #[test]
    fn editable_yaml_strips_server_fields() {
        let v = json!({ "apiVersion": "v1", "kind": "ConfigMap",
            "metadata": { "name": "x", "resourceVersion": "12", "managedFields": [{ "manager": "kubectl" }] },
            "data": { "a": "b" }, "status": { "x": 1 } });
        let y = editable_yaml(&v);
        assert!(y.contains("resourceVersion"));
        assert!(!y.contains("managedFields"));
        assert!(!y.contains("status"));
    }

    #[test]
    fn edited_yaml_must_name_the_same_object() {
        let opened = EditTarget { api_version: "v1".into(), kind: "ConfigMap".into(), name: "x".into(), namespace: Some("a".into()) };
        let ok = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: x\n  namespace: a\n";
        assert!(parse_edited_yaml(ok, Some(&opened)).is_ok());
        let renamed = ok.replace("name: x", "name: y");
        assert!(matches!(parse_edited_yaml(&renamed, Some(&opened)), Err(ApplyError::Invalid(_))));
        assert!(matches!(parse_edited_yaml("a: [", None), Err(ApplyError::Invalid(m)) if m.starts_with("YAML")));
        assert!(matches!(parse_edited_yaml("- a\n- b\n", None), Err(ApplyError::Invalid(_))));
    }

    #[test]
    fn node_shell_pod_is_privileged_and_pinned() {
        let p = node_shell_pod("worker-1", "qubit-shell-worker-1-abcde", "default", NODE_SHELL_IMAGE);
        let spec = p.spec.unwrap();
        assert_eq!(spec.node_name.as_deref(), Some("worker-1"));
        assert_eq!(spec.host_pid, Some(true));
        assert_eq!(spec.containers[0].security_context.as_ref().unwrap().privileged, Some(true));
        assert_eq!(node_shell_pod_name("Worker_1.example.com", "abcde"), "qubit-shell-worker-1-example-com-abcde");
        assert!(node_shell_pod_name(&"n".repeat(90), "abcde").len() <= 63);
        assert_eq!(node_shell_command()[0], "nsenter");
    }

    #[test]
    fn attach_follows_container_tty_flags() {
        let v = json!({ "spec": { "containers": [{ "name": "a", "tty": true, "stdin": true }, { "name": "b" }] } });
        assert_eq!(container_tty_stdin(&v, "a"), (true, true));
        assert_eq!(container_tty_stdin(&v, "b"), (false, false));
    }

    #[test]
    fn delete_options_map_to_params() {
        let dp = delete_params(DeleteOptions { force: true, cascade: Cascade::Orphan });
        assert_eq!(dp.grace_period_seconds, Some(0));
        assert!(matches!(dp.propagation_policy, Some(PropagationPolicy::Orphan)));
        let dp = delete_params(DeleteOptions::default());
        assert_eq!(dp.grace_period_seconds, None);
    }

    #[test]
    fn every_editable_kind_has_an_api_resource() {
        for k in ResourceKind::ALL_TABLE_KINDS {
            if k != ResourceKind::HelmReleases {
                assert!(api_resource_for(k).is_some(), "{k:?}");
            }
        }
        assert_eq!(api_resource_for(ResourceKind::Ingresses).unwrap().api_version, "networking.k8s.io/v1");
    }
}
