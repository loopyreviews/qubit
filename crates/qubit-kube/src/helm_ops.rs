//! Helm v3 release operations without the `helm` binary: history, values (user-supplied and
//! computed), manifest, notes, rollback and uninstall, reading and writing the same
//! `sh.helm.release.v1.<name>.v<N>` Secrets Helm uses.
//!
//! Rollback follows Helm's `action.Rollback`: a new revision (latest + 1) is recorded as
//! `pending-rollback` with the target revision's chart, values, manifest and hooks; the target
//! manifest is applied with a three-way merge against the current revision's manifest and the
//! live objects (resources only in the current manifest are deleted unless they carry
//! `helm.sh/resource-policy: keep`); every `deployed` revision becomes `superseded`; the new
//! revision becomes `deployed` ("Rollback to N"). Uninstall follows `action.Uninstall`: mark
//! `uninstalling`, delete the manifest's resources in Helm's uninstall order (honouring
//! `keep`), then delete every revision Secret.
//!
//! Releases with rollback or delete hooks are not run natively ([`HelmOpError::NeedsHelm`]); the
//! caller shells out to `helm` when it is installed.

#[cfg(not(target_arch = "wasm32"))]
use crate::client::connect_context;
use crate::helm::decode_release_bytes;
use anyhow::{Context, Result, anyhow};
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::Compression;
use flate2::write::GzEncoder;
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{ApiResource, DeleteParams, DynamicObject, ListParams, Patch, PatchParams, PostParams, PropagationPolicy};
use kube::core::GroupVersionKind;
#[cfg(not(target_arch = "wasm32"))]
use kube::discovery::{Scope, pinned_kind};
#[cfg(not(target_arch = "wasm32"))]
use kube::{Api, Client};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::helm_ops::*;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::PathBuf;

pub const RELEASE_SECRET_TYPE: &str = "helm.sh/release.v1";
const FIELD_MANAGER: &str = "helm";

/// One revision of a release, decoded from its Secret.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HelmRevision {
    pub version: i64,
    pub status: String,
    pub chart: String,
    pub app_version: String,
    pub updated: Option<DateTime<Utc>>,
    pub description: String,
    /// The full release JSON as Helm stored it.
    pub release: Value,
    /// The Secret holding it (empty for demo data).
    pub secret_name: String,
}

impl HelmRevision {
    pub fn from_release(release: Value, secret_name: String) -> Self {
        let s = |p: &str| release.pointer(p).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let chart = match (s("/chart/metadata/name"), s("/chart/metadata/version")) {
            (n, v) if !n.is_empty() && !v.is_empty() => format!("{n}-{v}"),
            (n, _) => n,
        };
        let updated = DateTime::parse_from_rfc3339(&s("/info/last_deployed")).ok().map(|d| d.with_timezone(&Utc));
        Self {
            version: release.get("version").and_then(|v| v.as_i64()).unwrap_or(0),
            status: s("/info/status"),
            chart,
            app_version: s("/chart/metadata/appVersion"),
            updated,
            description: s("/info/description"),
            secret_name,
            release,
        }
    }

    /// Values the user supplied (`helm get values`).
    pub fn user_values(&self) -> Value {
        match self.release.get("config") {
            Some(Value::Null) | None => Value::Object(Map::new()),
            Some(v) => v.clone(),
        }
    }

    /// Chart defaults coalesced with the user's values (`helm get values --all`).
    pub fn computed_values(&self) -> Value {
        let defaults = self.release.pointer("/chart/values").cloned().unwrap_or(Value::Null);
        coalesce_values(&self.user_values(), &defaults)
    }

    pub fn manifest(&self) -> &str {
        self.release.get("manifest").and_then(|v| v.as_str()).unwrap_or("")
    }

    pub fn notes(&self) -> &str {
        self.release.pointer("/info/notes").and_then(|v| v.as_str()).unwrap_or("")
    }

    /// Hook events (`pre-rollback`, `post-delete`…) declared by this revision's hooks.
    pub fn hook_events(&self) -> Vec<String> {
        self.release
            .get("hooks")
            .and_then(|h| h.as_array())
            .into_iter()
            .flatten()
            .flat_map(|h| h.get("events").and_then(|e| e.as_array()).cloned().unwrap_or_default())
            .filter_map(|e| e.as_str().map(String::from))
            .collect()
    }
}

/// Render values as YAML (`{}` stays `{}`).
pub fn values_yaml(v: &Value) -> String {
    match v {
        Value::Object(m) if m.is_empty() => "{}\n".into(),
        Value::Null => "{}\n".into(),
        other => serde_yaml::to_string(other).unwrap_or_else(|e| format!("# {e}\n")),
    }
}

/// Helm's `CoalesceValues`: user values over chart defaults, recursing into maps; a `null` in the
/// user's values removes the default key.
pub fn coalesce_values(user: &Value, defaults: &Value) -> Value {
    match (user, defaults) {
        (Value::Object(u), Value::Object(d)) => {
            let mut out = Map::new();
            for (k, dv) in d {
                match u.get(k) {
                    Some(Value::Null) => {}
                    Some(uv) => {
                        out.insert(k.clone(), coalesce_values(uv, dv));
                    }
                    None => {
                        out.insert(k.clone(), dv.clone());
                    }
                }
            }
            for (k, uv) in u {
                if !d.contains_key(k) {
                    out.insert(k.clone(), uv.clone());
                }
            }
            Value::Object(out)
        }
        (Value::Null, d) => d.clone(),
        (u, _) => u.clone(),
    }
}

// ---------- Encoding ----------

/// Helm's `encodeRelease`: JSON → gzip → base64. The result is the Secret's `data.release` value.
pub fn encode_release(release: &Value) -> Result<String> {
    let json = serde_json::to_vec(release)?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(&json)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(gz.finish()?))
}

pub fn release_secret_name(name: &str, version: i64) -> String {
    format!("sh.helm.release.v1.{name}.v{version}")
}

/// Helm's `newSecretsObject`: the Secret for a release, with its labels.
pub fn release_secret(release: &Value, extra_labels: &[(&str, String)]) -> Result<Secret> {
    let name = release.get("name").and_then(|v| v.as_str()).ok_or_else(|| anyhow!("release has no name"))?;
    let version = release.get("version").and_then(|v| v.as_i64()).ok_or_else(|| anyhow!("release has no version"))?;
    let status = release.pointer("/info/status").and_then(|v| v.as_str()).unwrap_or("unknown");
    let mut labels: BTreeMap<String, String> = release
        .get("labels")
        .and_then(|l| l.as_object())
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default();
    for (k, v) in extra_labels {
        labels.insert((*k).to_string(), v.clone());
    }
    labels.insert("name".into(), name.to_string());
    labels.insert("owner".into(), "helm".into());
    labels.insert("status".into(), status.to_string());
    labels.insert("version".into(), version.to_string());
    let mut data = BTreeMap::new();
    data.insert("release".to_string(), ByteString(encode_release(release)?.into_bytes()));
    Ok(Secret {
        metadata: kube::core::ObjectMeta {
            name: Some(release_secret_name(name, version)),
            namespace: release.get("namespace").and_then(|v| v.as_str()).map(String::from),
            labels: Some(labels),
            ..Default::default()
        },
        type_: Some(RELEASE_SECRET_TYPE.into()),
        data: Some(data),
        ..Default::default()
    })
}

fn now_rfc3339() -> String {
    chrono::Local::now().to_rfc3339_opts(SecondsFormat::Nanos, false)
}

/// The record Helm writes for `helm rollback <name> <target>` (status `pending-rollback`).
pub fn build_rollback_release(current: &Value, target: &Value, now: &str) -> Value {
    let target_version = target.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut rel = Map::new();
    for key in ["name", "namespace"] {
        if let Some(v) = current.get(key) {
            rel.insert(key.into(), v.clone());
        }
    }
    for key in ["chart", "config", "manifest", "hooks", "labels"] {
        if let Some(v) = target.get(key) {
            rel.insert(key.into(), v.clone());
        }
    }
    rel.insert(
        "info".into(),
        json!({
            "first_deployed": current.pointer("/info/first_deployed").cloned().unwrap_or(json!("")),
            "last_deployed": now,
            "deleted": "",
            "description": format!("Rollback to {target_version}"),
            "status": "pending-rollback",
            "notes": target.pointer("/info/notes").cloned().unwrap_or(json!("")),
        }),
    );
    rel.insert(
        "version".into(),
        json!(current.get("version").and_then(|v| v.as_i64()).unwrap_or(0) + 1),
    );
    Value::Object(rel)
}

pub fn set_status(release: &mut Value, status: &str, description: Option<&str>) {
    if let Some(info) = release.get_mut("info").and_then(|i| i.as_object_mut()) {
        info.insert("status".into(), json!(status));
        if let Some(d) = description {
            info.insert("description".into(), json!(d));
        }
    }
}

// ---------- Manifests ----------

/// A resource from a rendered manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestObject {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub namespace: Option<String>,
    pub body: Value,
}

impl ManifestObject {
    pub fn gvk(&self) -> GroupVersionKind {
        let (group, version) = match self.api_version.split_once('/') {
            Some((g, v)) => (g.to_string(), v.to_string()),
            None => (String::new(), self.api_version.clone()),
        };
        GroupVersionKind { group, version, kind: self.kind.clone() }
    }

    /// `helm.sh/resource-policy: keep`
    pub fn keep(&self) -> bool {
        self.body
            .pointer("/metadata/annotations/helm.sh~1resource-policy")
            .and_then(|v| v.as_str())
            .map(|v| v.trim().eq_ignore_ascii_case("keep"))
            .unwrap_or(false)
    }

    fn key(&self, default_ns: &str, namespaced: bool) -> (String, String, String, String) {
        let gvk = self.gvk();
        (
            gvk.group,
            gvk.kind,
            if namespaced { self.namespace.clone().unwrap_or_else(|| default_ns.to_string()) } else { String::new() },
            self.name.clone(),
        )
    }
}

/// Split a Helm manifest into objects (`---` separated, `List` kinds flattened, empty docs skipped).
pub fn parse_manifest(manifest: &str) -> Result<Vec<ManifestObject>> {
    let mut out = Vec::new();
    for doc in serde_yaml::Deserializer::from_str(manifest) {
        let v: serde_yaml::Value = serde::Deserialize::deserialize(doc).context("manifest is not valid YAML")?;
        if v.is_null() {
            continue;
        }
        let json: Value = serde_json::to_value(&v)?;
        push_object(json, &mut out)?;
    }
    Ok(out)
}

fn push_object(json: Value, out: &mut Vec<ManifestObject>) -> Result<()> {
    let kind = json.get("kind").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if kind.is_empty() {
        return Ok(());
    }
    if kind.ends_with("List")
        && let Some(items) = json.get("items").and_then(|i| i.as_array()) {
            for it in items.clone() {
                push_object(it, out)?;
            }
            return Ok(());
        }
    let api_version = json.get("apiVersion").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = json.pointer("/metadata/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if api_version.is_empty() || name.is_empty() {
        return Err(anyhow!("manifest object {kind} is missing apiVersion or metadata.name"));
    }
    let namespace = json.pointer("/metadata/namespace").and_then(|v| v.as_str()).map(String::from);
    out.push(ManifestObject { api_version, kind, name, namespace, body: json });
    Ok(())
}

/// Helm's `releaseutil.UninstallOrder`; unknown kinds go last.
pub fn uninstall_rank(kind: &str) -> usize {
    const ORDER: [&str; 36] = [
        "APIService", "Ingress", "IngressClass", "Service", "CronJob", "Job", "StatefulSet",
        "HorizontalPodAutoscaler", "Deployment", "ReplicaSet", "ReplicationController", "Pod",
        "DaemonSet", "RoleBindingList", "RoleBinding", "RoleList", "Role",
        "ClusterRoleBindingList", "ClusterRoleBinding", "ClusterRoleList", "ClusterRole",
        "CustomResourceDefinition", "PersistentVolumeClaim", "PersistentVolume", "StorageClass",
        "ConfigMap", "SecretList", "Secret", "ServiceAccount", "PodDisruptionBudget",
        "PodSecurityPolicy", "LimitRange", "ResourceQuota", "NetworkPolicy", "Namespace",
        "PriorityClass",
    ];
    ORDER.iter().position(|k| *k == kind).unwrap_or(ORDER.len())
}

/// Helm's `setMetadataVisitor`: ownership label and annotations on every rendered object.
pub fn set_release_metadata(body: &mut Value, release: &str, namespace: &str) {
    let Some(meta) = body.get_mut("metadata").and_then(|m| m.as_object_mut()) else { return };
    let labels = meta.entry("labels").or_insert_with(|| json!({}));
    if !labels.is_object() {
        *labels = json!({});
    }
    labels.as_object_mut().unwrap().insert("app.kubernetes.io/managed-by".into(), json!("Helm"));
    let ann = meta.entry("annotations").or_insert_with(|| json!({}));
    if !ann.is_object() {
        *ann = json!({});
    }
    let ann = ann.as_object_mut().unwrap();
    ann.insert("meta.helm.sh/release-name".into(), json!(release));
    ann.insert("meta.helm.sh/release-namespace".into(), json!(namespace));
}

/// Helm's three-way JSON merge patch: deletions from `original → modified`, plus every value in
/// `modified` that differs from `current` (so drift in live objects is corrected). Lists are
/// replaced whole, as in a JSON merge patch.
pub fn three_way_merge_patch(original: Option<&Value>, modified: &Value, current: &Value) -> Value {
    fn walk(original: Option<&Map<String, Value>>, modified: &Map<String, Value>, current: Option<&Map<String, Value>>) -> Map<String, Value> {
        let mut patch = Map::new();
        for (k, mv) in modified {
            let cv = current.and_then(|c| c.get(k));
            let ov = original.and_then(|o| o.get(k)).and_then(|v| v.as_object());
            match (mv, cv) {
                (Value::Object(m), Some(Value::Object(c))) => {
                    let sub = walk(ov, m, Some(c));
                    if !sub.is_empty() {
                        patch.insert(k.clone(), Value::Object(sub));
                    }
                }
                _ => {
                    if cv != Some(mv) {
                        patch.insert(k.clone(), mv.clone());
                    }
                }
            }
        }
        if let Some(o) = original {
            for k in o.keys() {
                if !modified.contains_key(k) && current.is_some_and(|c| c.contains_key(k)) {
                    patch.insert(k.clone(), Value::Null);
                }
            }
        }
        patch
    }
    match (modified.as_object(), current.as_object()) {
        (Some(m), c) => Value::Object(walk(original.and_then(|o| o.as_object()), m, c)),
        _ => modified.clone(),
    }
}

// ---------- Cluster I/O ----------

/// Error from a native operation.
#[derive(Debug)]
pub enum HelmOpError {
    /// The release has hooks for this operation; run it with the `helm` binary instead.
    NeedsHelm(String),
    Failed(anyhow::Error),
}

impl std::fmt::Display for HelmOpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsHelm(why) => write!(f, "{why}"),
            Self::Failed(e) => write!(f, "{e:#}"),
        }
    }
}

impl From<anyhow::Error> for HelmOpError {
    fn from(e: anyhow::Error) -> Self {
        Self::Failed(e)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<kube::Error> for HelmOpError {
    fn from(e: kube::Error) -> Self {
        Self::Failed(e.into())
    }
}

/// What an operation did.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct HelmOpOutcome {
    pub summary: String,
    pub via_helm: bool,
    pub applied: usize,
    pub deleted: usize,
    pub kept: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
async fn list_revisions(client: Client, namespace: &str, name: &str) -> Result<Vec<(Secret, HelmRevision)>> {
    let api: Api<Secret> = Api::namespaced(client, namespace);
    let lp = ListParams::default().labels(&format!("owner=helm,name={name}"));
    let mut out = Vec::new();
    for sec in api.list(&lp).await?.items {
        if sec.type_.as_deref() != Some(RELEASE_SECRET_TYPE) {
            continue;
        }
        let Some(raw) = sec.data.as_ref().and_then(|d| d.get("release")) else { continue };
        let Some(json) = decode_release_bytes(&raw.0) else { continue };
        if json.get("name").and_then(|v| v.as_str()) != Some(name) {
            continue;
        }
        let rev = HelmRevision::from_release(json, sec.metadata.name.clone().unwrap_or_default());
        out.push((sec, rev));
    }
    out.sort_by_key(|(_, r)| std::cmp::Reverse(r.version));
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
/// Every revision of a release, newest first.
pub async fn release_history(context: &str, namespace: &str, name: &str) -> Result<Vec<HelmRevision>> {
    let (client, _) = connect_context(context).await?;
    Ok(list_revisions(client, namespace, name).await?.into_iter().map(|(_, r)| r).collect())
}

#[cfg(not(target_arch = "wasm32"))]
/// Helm's `Secrets.Update`: rewrite a revision's Secret with the new release body and labels.
async fn update_revision(api: &Api<Secret>, existing: &Secret, release: &Value) -> Result<()> {
    let mut fresh = release_secret(release, &[("modifiedAt", Utc::now().timestamp().to_string())])?;
    fresh.metadata.resource_version = existing.metadata.resource_version.clone();
    let name = fresh.metadata.name.clone().unwrap_or_default();
    api.replace(&name, &PostParams { field_manager: Some(FIELD_MANAGER.into()), ..Default::default() }, &fresh)
        .await
        .with_context(|| format!("updating release record {name}"))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
async fn create_revision(api: &Api<Secret>, release: &Value) -> Result<Secret> {
    let fresh = release_secret(release, &[("createdAt", Utc::now().timestamp().to_string())])?;
    api
        .create(&PostParams { field_manager: Some(FIELD_MANAGER.into()), ..Default::default() }, &fresh)
        .await
        .context("recording the new release revision")
}

#[cfg(not(target_arch = "wasm32"))]
struct Resolver {
    client: Client,
    cache: HashMap<(String, String, String), (ApiResource, bool)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Resolver {
    async fn resolve(&mut self, obj: &ManifestObject) -> Result<(ApiResource, bool)> {
        let gvk = obj.gvk();
        let key = (gvk.group.clone(), gvk.version.clone(), gvk.kind.clone());
        if let Some(hit) = self.cache.get(&key) {
            return Ok(hit.clone());
        }
        let (ar, caps) = pinned_kind(&self.client, &gvk)
            .await
            .with_context(|| format!("{} {} is not served by this cluster", obj.api_version, obj.kind))?;
        let namespaced = caps.scope == Scope::Namespaced;
        self.cache.insert(key, (ar.clone(), namespaced));
        Ok((ar, namespaced))
    }

    fn api(&self, ar: &ApiResource, namespaced: bool, ns: &str) -> Api<DynamicObject> {
        if namespaced {
            Api::namespaced_with(self.client.clone(), ns, ar)
        } else {
            Api::all_with(self.client.clone(), ar)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_not_found(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(a) if a.code == 404)
}

#[cfg(not(target_arch = "wasm32"))]
/// Apply `target` over `current` like Helm's `kube.Client.Update`.
async fn apply_manifests(
    client: Client,
    release: &str,
    namespace: &str,
    current: &[ManifestObject],
    target: &[ManifestObject],
    outcome: &mut HelmOpOutcome,
) -> Result<()> {
    let mut r = Resolver { client, cache: HashMap::new() };
    let mut current_index: HashMap<(String, String, String, String), &ManifestObject> = HashMap::new();
    for obj in current {
        let (_, namespaced) = r.resolve(obj).await?;
        current_index.insert(obj.key(namespace, namespaced), obj);
    }
    let mut target_keys = Vec::new();
    for obj in target {
        let (ar, namespaced) = r.resolve(obj).await?;
        let key = obj.key(namespace, namespaced);
        let ns = key.2.clone();
        let api = r.api(&ar, namespaced, &ns);
        let mut desired = obj.body.clone();
        set_release_metadata(&mut desired, release, namespace);
        if namespaced {
            desired["metadata"]["namespace"] = json!(ns);
        }
        match api.get_opt(&obj.name).await? {
            None => {
                let dynobj: DynamicObject = serde_json::from_value(desired)?;
                api.create(&PostParams { field_manager: Some(FIELD_MANAGER.into()), ..Default::default() }, &dynobj)
                    .await
                    .with_context(|| format!("creating {} {}", obj.kind, obj.name))?;
                outcome.applied += 1;
            }
            Some(live) => {
                let live = serde_json::to_value(&live)?;
                let original = current_index.get(&key).map(|o| {
                    let mut b = o.body.clone();
                    set_release_metadata(&mut b, release, namespace);
                    if namespaced {
                        b["metadata"]["namespace"] = json!(ns);
                    }
                    b
                });
                let patch = three_way_merge_patch(original.as_ref(), &desired, &live);
                if patch.as_object().is_some_and(|m| !m.is_empty()) {
                    api.patch(
                        &obj.name,
                        &PatchParams { field_manager: Some(FIELD_MANAGER.into()), ..Default::default() },
                        &Patch::Merge(&patch),
                    )
                    .await
                    .with_context(|| format!("updating {} {}", obj.kind, obj.name))?;
                    outcome.applied += 1;
                }
            }
        }
        target_keys.push(key);
    }
    // Resources the target no longer renders.
    for (key, obj) in &current_index {
        if target_keys.contains(key) {
            continue;
        }
        if obj.keep() {
            outcome.kept.push(format!("{} {}", obj.kind, obj.name));
            continue;
        }
        let (ar, namespaced) = r.resolve(obj).await?;
        let api = r.api(&ar, namespaced, &key.2);
        match api.delete(&obj.name, &DeleteParams::default()).await {
            Ok(_) => outcome.deleted += 1,
            Err(e) if is_not_found(&e) => {}
            Err(e) => return Err(anyhow::Error::from(e).context(format!("deleting {} {}", obj.kind, obj.name))),
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Roll a release back to `to_version` natively (see the module docs).
pub async fn rollback(context: &str, namespace: &str, name: &str, to_version: i64) -> std::result::Result<HelmOpOutcome, HelmOpError> {
    let (client, _) = connect_context(context).await?;
    let secrets: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let revs = list_revisions(client.clone(), namespace, name).await?;
    let (_, current) = revs.first().cloned().ok_or_else(|| anyhow!("release {name} not found"))?;
    if current.status.starts_with("pending") {
        return Err(anyhow!("another operation ({}) is in progress for {name}", current.status).into());
    }
    let (_, target) = revs
        .iter()
        .find(|(_, r)| r.version == to_version)
        .cloned()
        .ok_or_else(|| anyhow!("revision {to_version} of {name} not found"))?;
    let hooked: Vec<String> = target
        .hook_events()
        .into_iter()
        .chain(current.hook_events())
        .filter(|e| e == "pre-rollback" || e == "post-rollback")
        .collect();
    if !hooked.is_empty() {
        return Err(HelmOpError::NeedsHelm(format!("{name} has {} hooks", hooked[0])));
    }
    let current_objs = parse_manifest(current.manifest())?;
    let target_objs = parse_manifest(target.manifest())?;

    let mut new_rel = build_rollback_release(&current.release, &target.release, &now_rfc3339());
    let new_secret = create_revision(&secrets, &new_rel).await?;

    let mut outcome = HelmOpOutcome::default();
    if let Err(e) = apply_manifests(client.clone(), name, namespace, &current_objs, &target_objs, &mut outcome).await {
        let msg = format!("Rollback \"{name}\" failed: {e:#}");
        set_status(&mut new_rel, "failed", Some(&msg));
        let fresh = secrets.get(new_secret.metadata.name.as_deref().unwrap_or_default()).await?;
        update_revision(&secrets, &fresh, &new_rel).await?;
        return Err(anyhow!(msg).into());
    }

    // Supersede every deployed revision (Helm issue #2941), then mark the new one deployed.
    for (sec, rev) in list_revisions(client.clone(), namespace, name).await? {
        if rev.status == "deployed" && rev.version != new_rel["version"].as_i64().unwrap_or(-1) {
            let mut body = rev.release.clone();
            set_status(&mut body, "superseded", None);
            update_revision(&secrets, &sec, &body).await?;
        }
    }
    set_status(&mut new_rel, "deployed", None);
    let fresh = secrets.get(new_secret.metadata.name.as_deref().unwrap_or_default()).await?;
    update_revision(&secrets, &fresh, &new_rel).await?;

    outcome.summary = format!("Rolled back {name} to revision {to_version}");
    Ok(outcome)
}

#[cfg(not(target_arch = "wasm32"))]
/// Uninstall a release natively (see the module docs). History is not kept, as with `helm uninstall`.
pub async fn uninstall(context: &str, namespace: &str, name: &str) -> std::result::Result<HelmOpOutcome, HelmOpError> {
    let (client, _) = connect_context(context).await?;
    let secrets: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let revs = list_revisions(client.clone(), namespace, name).await?;
    let (latest_sec, latest) = revs.first().cloned().ok_or_else(|| anyhow!("release {name} not found"))?;
    if let Some(e) = latest.hook_events().into_iter().find(|e| e == "pre-delete" || e == "post-delete") {
        return Err(HelmOpError::NeedsHelm(format!("{name} has {e} hooks")));
    }
    let mut objs = parse_manifest(latest.manifest())?;
    objs.sort_by_key(|o| uninstall_rank(&o.kind));

    let mut body = latest.release.clone();
    if let Some(info) = body.get_mut("info").and_then(|i| i.as_object_mut()) {
        info.insert("status".into(), json!("uninstalling"));
        info.insert("deleted".into(), json!(now_rfc3339()));
        info.insert("description".into(), json!("Deletion in progress (or silently failed)"));
    }
    update_revision(&secrets, &latest_sec, &body).await?;

    let mut outcome = HelmOpOutcome::default();
    let mut r = Resolver { client: client.clone(), cache: HashMap::new() };
    let mut errors = Vec::new();
    let dp = DeleteParams { propagation_policy: Some(PropagationPolicy::Background), ..Default::default() };
    for obj in &objs {
        if obj.keep() {
            outcome.kept.push(format!("{} {}", obj.kind, obj.name));
            continue;
        }
        let (ar, namespaced) = match r.resolve(obj).await {
            Ok(x) => x,
            Err(e) => {
                errors.push(format!("{e:#}"));
                continue;
            }
        };
        let ns = obj.namespace.clone().unwrap_or_else(|| namespace.to_string());
        match r.api(&ar, namespaced, &ns).delete(&obj.name, &dp).await {
            Ok(_) => outcome.deleted += 1,
            Err(e) if is_not_found(&e) => {}
            Err(e) => errors.push(format!("{} {}: {e}", obj.kind, obj.name)),
        }
    }
    if !errors.is_empty() {
        // As Helm does, stop here: the release stays `uninstalling` so it can be retried.
        return Err(anyhow!("failed to delete release {name}: {}", errors.join("; ")).into());
    }
    for (sec, _) in list_revisions(client, namespace, name).await? {
        let sname = sec.metadata.name.clone().unwrap_or_default();
        match secrets.delete(&sname, &DeleteParams::default()).await {
            Ok(_) => {}
            Err(e) if is_not_found(&e) => {}
            Err(e) => return Err(anyhow::Error::from(e).context(format!("deleting release record {sname}")).into()),
        }
    }
    outcome.summary = format!("Uninstalled {name}");
    Ok(outcome)
}

// ---------- helm binary fallback ----------

/// `helm` on PATH (or Homebrew's), if installed. In the browser build, the host's (from bootstrap).
#[cfg(not(target_arch = "wasm32"))]
pub fn helm_binary() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let exe = if cfg!(windows) { "helm.exe" } else { "helm" };
    std::env::split_paths(&path)
        .map(|d| d.join(exe))
        .chain([PathBuf::from("/opt/homebrew/bin/helm"), PathBuf::from("/usr/local/bin/helm")])
        .find(|p| p.is_file())
}

#[cfg(not(target_arch = "wasm32"))]
async fn run_helm(args: &[String]) -> Result<String> {
    let bin = helm_binary().ok_or_else(|| anyhow!("helm is not installed"))?;
    let args = args.to_vec();
    let out = tokio::task::spawn_blocking(move || std::process::Command::new(bin).args(args).output())
        .await
        .context("running helm")?
        .context("running helm")?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(text)
    } else {
        Err(anyhow!("{}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn rollback_with_helm(context: &str, namespace: &str, name: &str, to_version: i64) -> Result<HelmOpOutcome> {
    run_helm(&[
        "rollback".into(), name.into(), to_version.to_string(), "-n".into(), namespace.into(),
        "--kube-context".into(), context.into(),
    ])
    .await?;
    Ok(HelmOpOutcome { summary: format!("Rolled back {name} to revision {to_version} with helm"), via_helm: true, ..Default::default() })
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn uninstall_with_helm(context: &str, namespace: &str, name: &str) -> Result<HelmOpOutcome> {
    run_helm(&["uninstall".into(), name.into(), "-n".into(), namespace.into(), "--kube-context".into(), context.into()]).await?;
    Ok(HelmOpOutcome { summary: format!("Uninstalled {name} with helm"), via_helm: true, ..Default::default() })
}

// ---------- Demo ----------

/// A believable history for the demo cluster's releases.
pub fn demo_history(name: &str, namespace: &str, chart: &str, app_version: &str, revision: i64) -> Vec<HelmRevision> {
    let (chart_name, chart_ver) = chart.rsplit_once('-').unwrap_or((chart, ""));
    let base = Utc::now() - chrono::Duration::days(30);
    (1..=revision.max(1))
        .rev()
        .map(|v| {
            let status = if v == revision { "deployed" } else { "superseded" };
            let replicas = 1 + (v % 3);
            let release = json!({
                "name": name,
                "namespace": namespace,
                "version": v,
                "info": {
                    "first_deployed": base.to_rfc3339(),
                    "last_deployed": (base + chrono::Duration::hours(v * 61)).to_rfc3339(),
                    "status": status,
                    "description": if v == 1 { "Install complete".to_string() } else { "Upgrade complete".to_string() },
                    "notes": format!("{name} is running in {namespace}.\n\nGet the application URL:\n  kubectl -n {namespace} port-forward svc/{name} 8080:80\n"),
                },
                "chart": {
                    "metadata": { "name": chart_name, "version": chart_ver, "appVersion": app_version },
                    "values": {
                        "replicaCount": 1,
                        "image": { "repository": format!("registry.k8s.io/{chart_name}"), "tag": app_version, "pullPolicy": "IfNotPresent" },
                        "service": { "type": "ClusterIP", "port": 80 },
                        "resources": {},
                    }
                },
                "config": { "replicaCount": replicas, "service": { "type": "LoadBalancer" } },
                "manifest": format!(
                    "---\n# Source: {chart_name}/templates/service.yaml\napiVersion: v1\nkind: Service\nmetadata:\n  name: {name}\n  labels:\n    app.kubernetes.io/name: {chart_name}\nspec:\n  type: LoadBalancer\n  ports:\n    - port: 80\n      targetPort: http\n---\n# Source: {chart_name}/templates/deployment.yaml\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: {name}\nspec:\n  replicas: {replicas}\n  template:\n    spec:\n      containers:\n        - name: {chart_name}\n          image: registry.k8s.io/{chart_name}:{app_version}\n"
                ),
            });
            HelmRevision::from_release(release, String::new())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helm::extract_helm_releases;

    fn sample_release(version: i64, status: &str) -> Value {
        json!({
            "name": "web",
            "namespace": "apps",
            "version": version,
            "info": {"first_deployed": "2026-01-01T00:00:00Z", "last_deployed": "2026-01-02T00:00:00Z", "deleted": "", "description": "Install complete", "status": status, "notes": format!("notes v{version}")},
            "chart": {"metadata": {"name": "web", "version": "1.2.3", "appVersion": "4.5"}, "values": {"replicaCount": 1, "image": {"tag": "a", "repo": "x"}, "gone": 1}},
            "config": {"replicaCount": version, "image": {"tag": "b"}, "gone": null},
            "manifest": "---\n# Source: web/templates/svc.yaml\napiVersion: v1\nkind: Service\nmetadata:\n  name: web\nspec:\n  ports: [{port: 80}]\n",
            "hooks": [],
            "labels": {"team": "core"}
        })
    }

    #[test]
    fn encodes_release_like_helm_and_decodes_back() {
        let rel = sample_release(3, "deployed");
        let secret = release_secret(&rel, &[("createdAt", "1".into())]).unwrap();
        assert_eq!(secret.metadata.name.as_deref(), Some("sh.helm.release.v1.web.v3"));
        assert_eq!(secret.type_.as_deref(), Some(RELEASE_SECRET_TYPE));
        let labels = secret.metadata.labels.clone().unwrap();
        assert_eq!(labels["owner"], "helm");
        assert_eq!(labels["status"], "deployed");
        assert_eq!(labels["version"], "3");
        assert_eq!(labels["name"], "web");
        assert_eq!(labels["team"], "core", "custom release labels are carried");
        let raw = &secret.data.as_ref().unwrap()["release"].0;
        // gzip magic after base64-decoding, exactly what Helm writes.
        let gz = base64::engine::general_purpose::STANDARD.decode(raw).unwrap();
        assert_eq!(&gz[..2], &[0x1f, 0x8b]);
        assert_eq!(decode_release_bytes(raw).unwrap(), rel);
        // And the table decoder reads it as a release row.
        let rows = extract_helm_releases(&[secret]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cells[2], "3");
    }

    #[test]
    fn computes_values_like_helm() {
        let rev = HelmRevision::from_release(sample_release(2, "deployed"), String::new());
        assert_eq!(rev.chart, "web-1.2.3");
        assert_eq!(rev.app_version, "4.5");
        assert_eq!(rev.user_values()["replicaCount"], 2);
        let all = rev.computed_values();
        assert_eq!(all, json!({"replicaCount": 2, "image": {"tag": "b", "repo": "x"}}), "null in user values removes the default");
        assert_eq!(values_yaml(&json!({})), "{}\n");
        assert!(values_yaml(&all).contains("replicaCount: 2"));
    }

    #[test]
    fn builds_rollback_record_like_helm() {
        let current = sample_release(4, "deployed");
        let target = sample_release(2, "superseded");
        let rel = build_rollback_release(&current, &target, "2026-02-01T00:00:00Z");
        assert_eq!(rel["version"], 5);
        assert_eq!(rel["info"]["status"], "pending-rollback");
        assert_eq!(rel["info"]["description"], "Rollback to 2");
        assert_eq!(rel["info"]["notes"], "notes v2");
        assert_eq!(rel["info"]["first_deployed"], "2026-01-01T00:00:00Z");
        assert_eq!(rel["config"]["replicaCount"], 2);
        assert_eq!(rel["manifest"], target["manifest"]);
        let mut rel = rel;
        set_status(&mut rel, "deployed", None);
        assert_eq!(rel["info"]["status"], "deployed");
        assert_eq!(release_secret(&rel, &[]).unwrap().metadata.name.as_deref(), Some("sh.helm.release.v1.web.v5"));
    }

    #[test]
    fn parses_manifests_and_orders_uninstall() {
        let m = "---\n# Source: a.yaml\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: d\n---\n# only a comment\n---\napiVersion: v1\nkind: ConfigMapList\nitems:\n- apiVersion: v1\n  kind: ConfigMap\n  metadata:\n    name: c1\n    namespace: other\n    annotations:\n      helm.sh/resource-policy: Keep\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: s\n";
        let mut objs = parse_manifest(m).unwrap();
        assert_eq!(objs.len(), 3);
        assert_eq!(objs[1].namespace.as_deref(), Some("other"));
        assert!(objs[1].keep());
        assert!(!objs[0].keep());
        assert_eq!(objs[0].gvk().group, "apps");
        assert_eq!(objs[2].gvk().group, "");
        objs.sort_by_key(|o| uninstall_rank(&o.kind));
        let kinds: Vec<_> = objs.iter().map(|o| o.kind.as_str()).collect();
        assert_eq!(kinds, ["Service", "Deployment", "ConfigMap"]);
        assert!(parse_manifest("apiVersion: v1\nkind: Service\nmetadata: {}\n").is_err());
    }

    #[test]
    fn three_way_patch_deletes_removed_and_fixes_drift() {
        let original = json!({"metadata": {"name": "x", "labels": {"a": "1", "old": "y"}}, "spec": {"replicas": 3, "removed": true}});
        let modified = json!({"metadata": {"name": "x", "labels": {"a": "1"}}, "spec": {"replicas": 2}});
        let live = json!({"metadata": {"name": "x", "uid": "u", "labels": {"a": "drifted", "old": "y", "other": "z"}}, "spec": {"replicas": 3, "removed": true, "paused": false}, "status": {"ok": true}});
        let patch = three_way_merge_patch(Some(&original), &modified, &live);
        assert_eq!(patch, json!({"metadata": {"labels": {"a": "1", "old": null}}, "spec": {"replicas": 2, "removed": null}}));
        // Nothing to do when live already matches.
        let same = three_way_merge_patch(Some(&modified), &modified, &modified);
        assert_eq!(same, json!({}));
        // Without an original (resource new in the target), only additions/changes.
        let p = three_way_merge_patch(None, &modified, &live);
        assert!(p["spec"].get("removed").is_none());
    }

    #[test]
    fn sets_helm_ownership_metadata() {
        let mut body = json!({"metadata": {"name": "x"}});
        set_release_metadata(&mut body, "web", "apps");
        assert_eq!(body["metadata"]["labels"]["app.kubernetes.io/managed-by"], "Helm");
        assert_eq!(body["metadata"]["annotations"]["meta.helm.sh/release-name"], "web");
        assert_eq!(body["metadata"]["annotations"]["meta.helm.sh/release-namespace"], "apps");
    }

    #[test]
    fn demo_history_is_newest_first() {
        let h = demo_history("nginx", "web", "ingress-nginx-4.11.3", "1.11.3", 3);
        assert_eq!(h.iter().map(|r| r.version).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(h[0].status, "deployed");
        assert_eq!(h[0].chart, "ingress-nginx-4.11.3");
        assert!(!h[0].manifest().is_empty());
    }

    /// Against a real cluster with real Helm releases:
    /// `QUBIT_HELM_E2E=<context>:<namespace>:<release>:<rollback-to> cargo test -p qubit-kube helm_e2e -- --ignored`
    #[test]
    #[ignore]
    fn helm_e2e_rollback() {
        let spec = std::env::var("QUBIT_HELM_E2E").expect("QUBIT_HELM_E2E");
        let parts: Vec<&str> = spec.split(':').collect();
        let (ctx, ns, name, to) = (parts[0], parts[1], parts[2], parts[3].parse::<i64>().unwrap());
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let rt = tokio::runtime::Runtime::new().unwrap();
        // Same flow as the app: native first, the helm binary when the release has hooks.
        let out = rt
            .block_on(async {
                match rollback(ctx, ns, name, to).await {
                    Err(HelmOpError::NeedsHelm(_)) => rollback_with_helm(ctx, ns, name, to).await.map_err(|e| e.to_string()),
                    other => other.map_err(|e| e.to_string()),
                }
            })
            .unwrap();
        eprintln!("{out:?}");
    }

    /// `QUBIT_HELM_E2E_UNINSTALL=<context>:<namespace>:<release> cargo test -p qubit-kube helm_e2e -- --ignored`
    #[test]
    #[ignore]
    fn helm_e2e_uninstall() {
        let spec = std::env::var("QUBIT_HELM_E2E_UNINSTALL").expect("QUBIT_HELM_E2E_UNINSTALL");
        let parts: Vec<&str> = spec.split(':').collect();
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (ctx, ns, name) = (parts[0], parts[1], parts[2]);
        let out = rt
            .block_on(async {
                match uninstall(ctx, ns, name).await {
                    Err(HelmOpError::NeedsHelm(_)) => uninstall_with_helm(ctx, ns, name).await.map_err(|e| e.to_string()),
                    other => other.map_err(|e| e.to_string()),
                }
            })
            .unwrap();
        eprintln!("{out:?}");
    }
}
