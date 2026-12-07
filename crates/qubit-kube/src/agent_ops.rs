//! Kubernetes for the `qubit` command, run inside the app with the owner's kubeconfig: dynamic
//! discovery (plural, singular, kind and short names, CRDs included), get with the API server's
//! own table columns, describe, logs, exec, events, server-side apply, delete, scale and restart.
//!
//! Self-contained on purpose (the UI has its own discovery module). Secrets never leave here in
//! clear unless the caller asked for `show_secrets` and the app's policy allowed it.

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use futures::future::join_all;
use k8s_openapi::api::core::v1::Pod;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{AttachParams, DeleteParams, DynamicObject, LogParams, Patch, PatchParams};
#[cfg(not(target_arch = "wasm32"))]
use kube::config::KubeConfigOptions;
use kube::core::ApiResource;
#[cfg(not(target_arch = "wasm32"))]
use kube::{Api, Client, Config};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::agent_ops::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What a read returns: the object(s) for `--json`, and the text to print.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AgentOut {
    pub data: Value,
    pub text: String,
}

/// A resource, a context or a pod that isn't there.
#[derive(Debug)]
pub struct NotFound(pub String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

pub fn is_not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NotFound>().is_some()
}

#[cfg(not(target_arch = "wasm32"))]
fn api_err(e: kube::Error, what: &str) -> anyhow::Error {
    match e {
        // The server says what is missing (`namespaces "prod" not found`), which may not be `what`.
        kube::Error::Api(r) if r.code == 404 && !r.message.is_empty() => anyhow::Error::new(NotFound(r.message)),
        kube::Error::Api(r) if r.code == 404 => anyhow::Error::new(NotFound(format!("{what} not found"))),
        kube::Error::Api(r) => anyhow!("{} ({})", r.message, r.reason),
        other => anyhow!("{other}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Contexts and clients
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AgentContext {
    pub name: String,
    pub cluster: String,
    pub server: String,
    pub namespace: Option<String>,
    pub current: bool,
}

/// The kubeconfig's contexts (not the built-in demo).
pub fn agent_contexts() -> Vec<AgentContext> {
    crate::list_contexts()
        .into_iter()
        .filter(|c| !c.is_demo)
        .map(|c| AgentContext {
            name: c.name,
            cluster: c.cluster,
            server: c.server,
            namespace: c.namespace,
            current: c.is_current,
        })
        .collect()
}

/// The named context, or the kubeconfig's current one.
pub fn resolve_context(name: Option<&str>) -> Result<String> {
    let contexts = agent_contexts();
    match name.filter(|n| !n.is_empty()) {
        Some(n) => contexts
            .iter()
            .find(|c| c.name == n)
            .map(|c| c.name.clone())
            .ok_or_else(|| anyhow::Error::new(NotFound(format!("no context named `{n}` in the kubeconfig")))),
        None => contexts
            .iter()
            .find(|c| c.current)
            .map(|c| c.name.clone())
            .ok_or_else(|| anyhow!("the kubeconfig has no current context; pass --context")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// A client for a context. `streaming` drops the read timeout (exec, long logs).
pub async fn agent_client(context: &str, streaming: bool) -> Result<Client> {
    let kubeconfig = crate::kubeconfig::load_kubeconfig().context("could not read the kubeconfig")?;
    let opts = KubeConfigOptions { context: Some(context.to_string()), ..Default::default() };
    let mut cfg = Config::from_custom_kubeconfig(kubeconfig, &opts)
        .await
        .with_context(|| format!("failed to load kubeconfig context `{context}`"))?;
    cfg.connect_timeout = Some(Duration::from_secs(8));
    cfg.read_timeout = if streaming { None } else { Some(Duration::from_secs(30)) };
    cfg.write_timeout = Some(Duration::from_secs(30));
    Client::try_from(cfg).context("failed to initialise the kube client")
}

// ---------------------------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Res {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub singular: String,
    pub short: Vec<String>,
    pub namespaced: bool,
    pub verbs: Vec<String>,
    pub scale: bool,
}

impl Res {
    pub fn api_resource(&self) -> ApiResource {
        ApiResource {
            group: self.group.clone(),
            version: self.version.clone(),
            api_version: self.api_version(),
            kind: self.kind.clone(),
            plural: self.plural.clone(),
        }
    }

    pub fn api_version(&self) -> String {
        if self.group.is_empty() { self.version.clone() } else { format!("{}/{}", self.group, self.version) }
    }

    /// `deployment.apps`, `pod`: how kubectl names the type in its messages.
    pub fn type_name(&self) -> String {
        let s = if self.singular.is_empty() { self.kind.to_ascii_lowercase() } else { self.singular.clone() };
        if self.group.is_empty() { s } else { format!("{s}.{}", self.group) }
    }

    fn prefix(&self) -> String {
        if self.group.is_empty() {
            format!("/api/{}", self.version)
        } else {
            format!("/apis/{}/{}", self.group, self.version)
        }
    }

    /// The collection URL, in `ns` when the kind is namespaced and `ns` is given.
    pub fn url(&self, ns: Option<&str>) -> String {
        match ns.filter(|_| self.namespaced) {
            Some(ns) => format!("{}/namespaces/{}/{}", self.prefix(), enc(ns), self.plural),
            None => format!("{}/{}", self.prefix(), self.plural),
        }
    }
}

/// Earlier groups win when a name is ambiguous (core `events` over `events.k8s.io`).
const GROUP_ORDER: &[&str] = &["", "apps", "batch", "autoscaling", "networking.k8s.io", "policy", "rbac.authorization.k8s.io", "storage.k8s.io"];

fn group_rank(g: &str) -> usize {
    GROUP_ORDER.iter().position(|x| *x == g).unwrap_or(GROUP_ORDER.len())
}

fn to_res(group: &str, version: &str, list: &k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResourceList) -> Vec<Res> {
    let scaled: Vec<String> = list
        .resources
        .iter()
        .filter_map(|r| r.name.strip_suffix("/scale").map(String::from))
        .collect();
    list.resources
        .iter()
        .filter(|r| !r.name.contains('/'))
        .map(|r| Res {
            group: r.group.clone().unwrap_or_else(|| group.to_string()),
            version: r.version.clone().unwrap_or_else(|| version.to_string()),
            kind: r.kind.clone(),
            plural: r.name.clone(),
            singular: r.singular_name.clone(),
            short: r.short_names.clone().unwrap_or_default(),
            namespaced: r.namespaced,
            verbs: r.verbs.clone(),
            scale: scaled.contains(&r.name),
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
type Cache = Mutex<HashMap<String, (Instant, Arc<Vec<Res>>)>>;

#[cfg(not(target_arch = "wasm32"))]
fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Default::default)
}

#[cfg(not(target_arch = "wasm32"))]
/// Every resource type the cluster serves at its preferred versions. Cached per context for
/// five minutes (a new CRD shows up after that, or at once on a miss).
pub async fn discover(client: &Client, context: &str, fresh: bool) -> Result<Arc<Vec<Res>>> {
    if !fresh
        && let Some((at, r)) = cache().lock().unwrap().get(context)
        && at.elapsed() < Duration::from_secs(300)
    {
        return Ok(r.clone());
    }
    let core = client.list_core_api_resources("v1").await.map_err(|e| api_err(e, "the core API"))?;
    let mut all = to_res("", "v1", &core);
    let groups = client.list_api_groups().await.map_err(|e| api_err(e, "API groups"))?;
    let wanted: Vec<(String, String)> = groups
        .groups
        .iter()
        .filter_map(|g| {
            let v = g.preferred_version.as_ref().or(g.versions.first())?;
            Some((g.name.clone(), v.version.clone()))
        })
        .collect();
    let lists = join_all(wanted.iter().map(|(g, v)| {
        let client = client.clone();
        let gv = format!("{g}/{v}");
        async move { client.list_api_group_resources(&gv).await }
    }))
    .await;
    for ((g, v), list) in wanted.iter().zip(lists) {
        // An aggregated API that is down (metrics-server) shouldn't hide the rest.
        if let Ok(list) = list {
            all.extend(to_res(g, v, &list));
        }
    }
    all.sort_by_key(|r| group_rank(&r.group));
    let all = Arc::new(all);
    cache().lock().unwrap().insert(context.to_string(), (Instant::now(), all.clone()));
    Ok(all)
}

/// Finds a type by plural, singular, kind or short name, optionally `name.group`.
pub fn find_kind(all: &[Res], input: &str) -> Option<Res> {
    let q = input.trim().to_ascii_lowercase();
    let matches = |r: &Res, name: &str| {
        r.plural == name || r.singular == name || r.kind.to_ascii_lowercase() == name || r.short.iter().any(|s| s == name)
    };
    if let Some(r) = all.iter().find(|r| matches(r, &q)) {
        return Some(r.clone());
    }
    let (name, group) = q.split_once('.')?;
    all.iter()
        .find(|r| matches(r, name) && (r.group == group || r.group.starts_with(&format!("{group}."))))
        .cloned()
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn resolve_kind(client: &Client, context: &str, input: &str) -> Result<Res> {
    let all = discover(client, context, false).await?;
    if let Some(r) = find_kind(&all, input) {
        return Ok(r);
    }
    let all = discover(client, context, true).await?;
    find_kind(&all, input).ok_or_else(|| {
        anyhow::Error::new(NotFound(format!(
            "the server doesn't have a resource type `{input}` (try `qubit kube get crd` or a plural like `pods`)"
        )))
    })
}

/// By `apiVersion` + `kind`, as a manifest names it.
fn find_gvk(all: &[Res], api_version: &str, kind: &str) -> Option<Res> {
    let (group, version) = match api_version.split_once('/') {
        Some((g, v)) => (g, v),
        None => ("", api_version),
    };
    all.iter().find(|r| r.group == group && r.kind == kind).map(|r| Res { version: version.to_string(), ..r.clone() })
}

// ---------------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------------

/// Percent-encodes a query or path value.
fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
async fn get_json(client: &Client, url: &str, table: bool, what: &str) -> Result<Value> {
    let mut req = http::Request::get(url);
    if table {
        req = req.header(http::header::ACCEPT, "application/json;as=Table;v=v1;g=meta.k8s.io,application/json");
    }
    let req = req.body(Vec::new()).map_err(|e| anyhow!("{e}"))?;
    client.request::<Value>(req).await.map_err(|e| api_err(e, what))
}

/// Left-aligned columns, three spaces apart, like kubectl.
pub fn render_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(c.chars().count());
            }
        }
    }
    let line = |cells: &[String]| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                s.push_str(c);
            } else {
                s.push_str(c);
                s.push_str(&" ".repeat(widths[i] - c.chars().count() + 3));
            }
        }
        s.trim_end().to_string()
    };
    let mut out = line(headers);
    out.push('\n');
    for r in rows {
        out.push_str(&line(r));
        out.push('\n');
    }
    out
}

pub fn age(ts: Option<&str>) -> String {
    let Some(t) = ts.and_then(|t| DateTime::parse_from_rfc3339(t).ok()) else {
        return "<unknown>".into();
    };
    let secs = (Utc::now() - t.with_timezone(&Utc)).num_seconds().max(0);
    match secs {
        s if s < 120 => format!("{s}s"),
        s if s < 3600 * 2 => format!("{}m", s / 60),
        s if s < 86400 * 2 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

fn strip_noise(v: &mut Value) {
    if let Some(meta) = v.get_mut("metadata").and_then(Value::as_object_mut) {
        meta.remove("managedFields");
    }
}

fn is_secret(r: &Res) -> bool {
    r.group.is_empty() && r.kind == "Secret"
}

/// Secret values → `<redacted: N bytes>`, and the last-applied annotation (which holds them) cut.
pub fn redact_secret(v: &mut Value) {
    for field in ["data", "stringData"] {
        if let Some(map) = v.get_mut(field).and_then(Value::as_object_mut) {
            for (_, val) in map.iter_mut() {
                let n = match val.as_str() {
                    Some(s) if field == "data" => {
                        use base64::Engine;
                        base64::engine::general_purpose::STANDARD.decode(s).map(|b| b.len()).unwrap_or(s.len())
                    }
                    Some(s) => s.len(),
                    None => 0,
                };
                *val = Value::String(format!("<redacted: {n} bytes>"));
            }
        }
    }
    if let Some(ann) = v.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut)
        && ann.contains_key("kubectl.kubernetes.io/last-applied-configuration")
    {
        ann.insert("kubectl.kubernetes.io/last-applied-configuration".into(), Value::String("<redacted>".into()));
    }
}

fn to_yaml(v: &Value) -> String {
    serde_yaml::to_string(v).unwrap_or_default()
}

fn meta_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get("metadata").and_then(|m| m.get(key)).and_then(Value::as_str)
}

// ---------------------------------------------------------------------------------------------
// get
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GetFormat {
    Table,
    Wide,
    Json,
    Yaml,
    Name,
}

pub struct GetArgs<'a> {
    pub kind: &'a str,
    pub name: Option<&'a str>,
    pub namespace: Option<&'a str>,
    pub all_namespaces: bool,
    pub selector: Option<&'a str>,
    pub format: GetFormat,
    pub show_secrets: bool,
}

/// The namespace a request runs in: the one asked for, else the context's, else `default`.
pub fn namespace_for(client: &Client, asked: Option<&str>) -> String {
    asked.filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| client.default_namespace().to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn get(client: &Client, context: &str, a: &GetArgs<'_>) -> Result<AgentOut> {
    let res = resolve_kind(client, context, a.kind).await?;
    let ns = namespace_for(client, a.namespace);
    let scope = if a.all_namespaces && a.name.is_none() { None } else { Some(ns.as_str()) };
    let mut url = res.url(scope);
    if let Some(n) = a.name {
        url = format!("{url}/{}", enc(n));
    }
    let mut query = Vec::new();
    if let (Some(sel), None) = (a.selector, a.name) {
        query.push(format!("labelSelector={}", enc(sel)));
    }
    let q = if query.is_empty() { String::new() } else { format!("?{}", query.join("&")) };
    let what = match a.name {
        Some(n) => format!("{} \"{n}\"", res.type_name()),
        None => res.plural.clone(),
    };

    // The objects, for --json, -o json|yaml|name.
    let mut objects = get_json(client, &format!("{url}{q}"), false, &what).await?;
    let api_version = res.api_version();
    let fix = |o: &mut Value| {
        strip_noise(o);
        if let Some(m) = o.as_object_mut() {
            m.entry("apiVersion").or_insert_with(|| Value::String(api_version.clone()));
            m.entry("kind").or_insert_with(|| Value::String(res.kind.clone()));
        }
        if is_secret(&res) && !a.show_secrets {
            redact_secret(o);
        }
    };
    let data = if a.name.is_some() {
        fix(&mut objects);
        objects
    } else {
        let mut items = objects.get_mut("items").and_then(|i| i.as_array_mut()).map(std::mem::take).unwrap_or_default();
        items.iter_mut().for_each(fix);
        json!({"apiVersion": "v1", "kind": "List", "items": items})
    };

    let text = match a.format {
        GetFormat::Json => serde_json::to_string_pretty(&data)?,
        GetFormat::Yaml => to_yaml(&data),
        GetFormat::Name => {
            let names: Vec<Value> = match data.get("items").and_then(Value::as_array) {
                Some(items) => items.clone(),
                None => vec![data.clone()],
            };
            names
                .iter()
                .filter_map(|o| meta_str(o, "name"))
                .map(|n| format!("{}/{n}\n", res.type_name()))
                .collect()
        }
        GetFormat::Table | GetFormat::Wide => {
            let table = get_json(client, &format!("{url}{q}"), true, &what).await?;
            let t = format_server_table(&table, a.format == GetFormat::Wide, scope.is_none() && res.namespaced);
            if t.trim().is_empty() || table.get("rows").and_then(Value::as_array).is_none_or(|r| r.is_empty()) {
                match scope.filter(|_| res.namespaced) {
                    Some(ns) => format!("No {} in namespace {ns}.\n", res.plural),
                    None => format!("No {} found.\n", res.plural),
                }
            } else {
                t
            }
        }
    };
    Ok(AgentOut { data, text })
}

/// A `meta.k8s.io/v1 Table` as kubectl prints it. Wide shows the priority > 0 columns too.
pub fn format_server_table(table: &Value, wide: bool, with_namespace: bool) -> String {
    let Some(cols) = table.get("columnDefinitions").and_then(Value::as_array) else {
        return String::new();
    };
    let shown: Vec<usize> = cols
        .iter()
        .enumerate()
        .filter(|(_, c)| wide || c.get("priority").and_then(Value::as_i64).unwrap_or(0) == 0)
        .map(|(i, _)| i)
        .collect();
    let mut headers: Vec<String> = Vec::new();
    if with_namespace {
        headers.push("NAMESPACE".into());
    }
    headers.extend(shown.iter().map(|i| cols[*i].get("name").and_then(Value::as_str).unwrap_or("").to_ascii_uppercase()));
    let rows: Vec<Vec<String>> = table
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let cells = row.get("cells").and_then(Value::as_array).cloned().unwrap_or_default();
                    let mut out = Vec::new();
                    if with_namespace {
                        out.push(row.pointer("/object/metadata/namespace").and_then(Value::as_str).unwrap_or("").to_string());
                    }
                    for i in &shown {
                        out.push(match cells.get(*i) {
                            Some(Value::String(s)) => s.clone(),
                            Some(Value::Null) | None => "<none>".into(),
                            Some(Value::Array(a)) if a.is_empty() => "<none>".into(),
                            Some(other) => other.to_string().trim_matches('"').to_string(),
                        });
                    }
                    out
                })
                .collect()
        })
        .unwrap_or_default();
    render_table(&headers, &rows)
}

// ---------------------------------------------------------------------------------------------
// describe
// ---------------------------------------------------------------------------------------------

fn indent(text: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    text.lines().map(|l| format!("{pad}{l}\n")).collect()
}

fn kv_block(label: &str, map: Option<&Value>) -> String {
    let pad = 14;
    let entries: Vec<String> = map
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter(|(k, _)| *k != "kubectl.kubernetes.io/last-applied-configuration")
                .map(|(k, v)| format!("{k}={}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
                .collect()
        })
        .unwrap_or_default();
    if entries.is_empty() {
        return format!("{:<pad$}<none>\n", format!("{label}:"));
    }
    let mut s = String::new();
    for (i, e) in entries.iter().enumerate() {
        let head = if i == 0 { format!("{label}:") } else { String::new() };
        s.push_str(&format!("{head:<pad$}{e}\n"));
    }
    s
}

fn pod_summary(o: &Value) -> String {
    let mut s = String::new();
    let field = |p: &str| o.pointer(p).and_then(Value::as_str).unwrap_or("<none>").to_string();
    s.push_str(&format!("{:<14}{}\n", "Node:", field("/spec/nodeName")));
    s.push_str(&format!("{:<14}{}\n", "Status:", field("/status/phase")));
    s.push_str(&format!("{:<14}{}\n", "IP:", field("/status/podIP")));
    s.push_str("Containers:\n");
    let statuses = o.pointer("/status/containerStatuses").and_then(Value::as_array).cloned().unwrap_or_default();
    for c in o.pointer("/spec/containers").and_then(Value::as_array).cloned().unwrap_or_default() {
        let name = c.get("name").and_then(Value::as_str).unwrap_or("");
        s.push_str(&format!("  {name}:\n"));
        s.push_str(&format!("    Image:         {}\n", c.get("image").and_then(Value::as_str).unwrap_or("")));
        if let Some(st) = statuses.iter().find(|x| x.get("name").and_then(Value::as_str) == Some(name)) {
            let state = st.get("state").and_then(Value::as_object).and_then(|m| m.keys().next().cloned()).unwrap_or_default();
            let reason = st.pointer(&format!("/state/{state}/reason")).and_then(Value::as_str).unwrap_or("");
            s.push_str(&format!("    State:         {state}{}\n", if reason.is_empty() { String::new() } else { format!(" ({reason})") }));
            s.push_str(&format!("    Ready:         {}\n", st.get("ready").and_then(Value::as_bool).unwrap_or(false)));
            s.push_str(&format!("    Restarts:      {}\n", st.get("restartCount").and_then(Value::as_i64).unwrap_or(0)));
            if let Some(last) = st.pointer("/lastState/terminated") {
                s.push_str(&format!(
                    "    Last exit:     {} ({})\n",
                    last.get("exitCode").and_then(Value::as_i64).unwrap_or(0),
                    last.get("reason").and_then(Value::as_str).unwrap_or("")
                ));
            }
        }
    }
    s
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn describe(client: &Client, context: &str, kind: &str, name: &str, namespace: Option<&str>) -> Result<AgentOut> {
    let res = resolve_kind(client, context, kind).await?;
    let ns = namespace_for(client, namespace);
    let url = format!("{}/{}", res.url(Some(&ns)), enc(name));
    let mut o = get_json(client, &url, false, &format!("{} \"{name}\"", res.type_name())).await?;
    strip_noise(&mut o);

    let mut text = String::new();
    text.push_str(&format!("{:<14}{}\n", "Name:", meta_str(&o, "name").unwrap_or(name)));
    if res.namespaced {
        text.push_str(&format!("{:<14}{}\n", "Namespace:", meta_str(&o, "namespace").unwrap_or(&ns)));
    }
    text.push_str(&format!("{:<14}{} ({})\n", "Kind:", res.kind, res.api_version()));
    text.push_str(&kv_block("Labels", o.pointer("/metadata/labels")));
    text.push_str(&kv_block("Annotations", o.pointer("/metadata/annotations")));
    let created = meta_str(&o, "creationTimestamp");
    text.push_str(&format!("{:<14}{} ({} ago)\n", "Created:", created.unwrap_or("<unknown>"), age(created)));
    if let Some(owner) = o.pointer("/metadata/ownerReferences/0") {
        text.push_str(&format!(
            "{:<14}{}/{}\n",
            "Controlled by:",
            owner.get("kind").and_then(Value::as_str).unwrap_or(""),
            owner.get("name").and_then(Value::as_str).unwrap_or("")
        ));
    }
    if res.group.is_empty() && res.kind == "Pod" {
        text.push_str(&pod_summary(&o));
    }
    if is_secret(&res) {
        // Like kubectl: keys and sizes, never values.
        text.push_str(&format!("{:<14}{}\n", "Type:", o.get("type").and_then(Value::as_str).unwrap_or("")));
        text.push_str("Data:\n");
        redact_secret(&mut o);
        for (k, v) in o.get("data").and_then(Value::as_object).cloned().unwrap_or_default() {
            text.push_str(&format!("  {k}:  {}\n", v.as_str().unwrap_or("").trim_start_matches("<redacted: ").trim_end_matches('>')));
        }
    } else {
        for section in ["spec", "data", "status"] {
            if let Some(v) = o.get(section).filter(|v| !v.is_null()) {
                let title = format!("{}{}", section[..1].to_ascii_uppercase(), &section[1..]);
                text.push_str(&format!("{title}:\n"));
                text.push_str(&indent(&to_yaml(v), 2));
            }
        }
    }
    text.push_str("Events:\n");
    let uid = meta_str(&o, "uid").unwrap_or("").to_string();
    let ev = list_events(client, if res.namespaced { Some(&ns) } else { None }, Some(format!("involvedObject.uid={uid}"))).await;
    match ev {
        Ok(evs) if !evs.is_empty() => text.push_str(&indent(&events_table(&evs, false), 2)),
        Ok(_) => text.push_str("  <none>\n"),
        Err(e) => text.push_str(&format!("  <couldn't list events: {e}>\n")),
    }
    Ok(AgentOut { data: o, text })
}

// ---------------------------------------------------------------------------------------------
// events
// ---------------------------------------------------------------------------------------------

fn event_time(e: &Value) -> Option<String> {
    ["/lastTimestamp", "/eventTime", "/firstTimestamp", "/metadata/creationTimestamp"]
        .iter()
        .find_map(|p| e.pointer(p).and_then(Value::as_str).map(String::from))
}

#[cfg(not(target_arch = "wasm32"))]
async fn list_events(client: &Client, ns: Option<&str>, field_selector: Option<String>) -> Result<Vec<Value>> {
    let base = match ns {
        Some(ns) => format!("/api/v1/namespaces/{}/events", enc(ns)),
        None => "/api/v1/events".to_string(),
    };
    let url = match field_selector {
        Some(f) => format!("{base}?fieldSelector={}", enc(&f)),
        None => base,
    };
    let v = get_json(client, &url, false, "events").await?;
    let mut items = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    items.sort_by_key(event_time);
    for i in &mut items {
        strip_noise(i);
    }
    Ok(items)
}

fn events_table(items: &[Value], with_namespace: bool) -> String {
    let mut headers: Vec<String> = Vec::new();
    if with_namespace {
        headers.push("NAMESPACE".into());
    }
    headers.extend(["LAST SEEN", "TYPE", "REASON", "OBJECT", "MESSAGE"].map(String::from));
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|e| {
            let s = |p: &str| e.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
            let mut r = Vec::new();
            if with_namespace {
                r.push(s("/metadata/namespace"));
            }
            r.push(age(event_time(e).as_deref()));
            r.push(s("/type"));
            r.push(s("/reason"));
            r.push(format!("{}/{}", s("/involvedObject/kind").to_ascii_lowercase(), s("/involvedObject/name")));
            r.push(s("/message").replace('\n', " "));
            r
        })
        .collect();
    render_table(&headers, &rows)
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn events(
    client: &Client,
    context: &str,
    namespace: Option<&str>,
    all_namespaces: bool,
    for_object: Option<&str>,
) -> Result<AgentOut> {
    let ns = namespace_for(client, namespace);
    let selector = match for_object {
        Some(o) => Some(match o.split_once('/') {
            Some((k, n)) => {
                let res = resolve_kind(client, context, k).await?;
                format!("involvedObject.kind={},involvedObject.name={n}", res.kind)
            }
            None => format!("involvedObject.name={o}"),
        }),
        None => None,
    };
    let items = list_events(client, if all_namespaces { None } else { Some(&ns) }, selector).await?;
    let text = if items.is_empty() {
        if all_namespaces { "No events found.\n".to_string() } else { format!("No events in namespace {ns}.\n") }
    } else {
        events_table(&items, all_namespaces)
    };
    Ok(AgentOut { data: json!({"apiVersion": "v1", "kind": "List", "items": items}), text })
}

// ---------------------------------------------------------------------------------------------
// logs and exec
// ---------------------------------------------------------------------------------------------

pub struct LogArgs<'a> {
    pub pod: &'a str,
    pub namespace: Option<&'a str>,
    pub container: Option<&'a str>,
    pub tail: Option<i64>,
    pub since_seconds: Option<i64>,
    pub previous: bool,
    pub timestamps: bool,
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn logs(client: &Client, a: &LogArgs<'_>) -> Result<String> {
    let ns = namespace_for(client, a.namespace);
    let pods: Api<Pod> = Api::namespaced(client.clone(), &ns);
    let lp = LogParams {
        container: a.container.map(String::from),
        tail_lines: a.tail,
        since_seconds: a.since_seconds,
        previous: a.previous,
        timestamps: a.timestamps,
        ..Default::default()
    };
    pods.logs(a.pod, &lp).await.map_err(|e| match e {
        kube::Error::Api(r) if r.code == 404 => anyhow::Error::new(NotFound(format!("pod \"{}\" not found in {ns}", a.pod))),
        kube::Error::Api(r) => anyhow!("{}", r.message),
        other => anyhow!("{other}"),
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// Runs a command in a container without a TTY, streaming `(fd, bytes)` to `out`, and returns its
/// exit code (as `kubectl exec` would exit).
pub async fn exec(
    client: &Client,
    namespace: Option<&str>,
    pod: &str,
    container: Option<&str>,
    command: Vec<String>,
    stdin: Option<Vec<u8>>,
    out: tokio::sync::mpsc::UnboundedSender<(u8, Vec<u8>)>,
) -> Result<i32> {
    let ns = namespace_for(client, namespace);
    let pods: Api<Pod> = Api::namespaced(client.clone(), &ns);
    let command = match &stdin {
        Some(bytes) => stdin_wrapped(command, bytes.len()),
        None => command,
    };
    let mut ap = AttachParams::default().stdin(stdin.is_some()).stdout(true).stderr(true).tty(false);
    if let Some(c) = container {
        ap = ap.container(c);
    }
    let mut attached = pods.exec(pod, command, &ap).await.map_err(|e| match e {
        kube::Error::Api(r) if r.code == 404 => anyhow::Error::new(NotFound(format!("pod \"{pod}\" not found in {ns}"))),
        kube::Error::Api(r) => anyhow!("{}", r.message),
        other => anyhow!("exec in {ns}/{pod} failed: {other}"),
    })?;
    // Closing stdin would end the whole exec stream (the v4 protocol can't half-close), so the
    // writer stays open until the command is done; `head -c` gives the command its end of input.
    let mut stdin_writer = None;
    if let (Some(bytes), Some(mut w)) = (stdin, attached.stdin()) {
        let _ = w.write_all(&bytes).await;
        let _ = w.flush().await;
        stdin_writer = Some(w);
    }
    let pump = |reader: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>, fd: u8| {
        let out = out.clone();
        async move {
            let Some(mut r) = reader else { return };
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                match r.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = out.send((fd, buf[..n].to_vec()));
                    }
                }
            }
        }
    };
    let so = attached.stdout().map(|r| Box::new(r) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
    let se = attached.stderr().map(|r| Box::new(r) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
    let status = attached.take_status();
    tokio::join!(pump(so, 1), pump(se, 2));
    let status = match status {
        Some(s) => s.await,
        None => None,
    };
    let _ = attached.join().await;
    drop(stdin_writer);
    match status {
        Some(s) => Ok(exit_code_of(Some(&s))),
        None => bail!("the connection to {ns}/{pod} ended before the command finished"),
    }
}

/// Runs `command` with exactly `len` bytes of stdin and then end of input.
fn stdin_wrapped(command: Vec<String>, len: usize) -> Vec<String> {
    let mut wrapped = vec!["sh".to_string(), "-c".into(), format!("head -c {len} | \"$@\""), "sh".into()];
    wrapped.extend(command);
    wrapped
}

fn exit_code_of(status: Option<&k8s_openapi::apimachinery::pkg::apis::meta::v1::Status>) -> i32 {
    let Some(s) = status else { return 0 };
    if s.status.as_deref() == Some("Success") {
        return 0;
    }
    s.details
        .as_ref()
        .and_then(|d| d.causes.as_ref())
        .and_then(|c| c.iter().find(|c| c.reason.as_deref() == Some("ExitCode")))
        .and_then(|c| c.message.as_deref())
        .and_then(|m| m.parse().ok())
        .unwrap_or(1)
}

// ---------------------------------------------------------------------------------------------
// writes
// ---------------------------------------------------------------------------------------------

/// Splits a manifest (YAML or JSON, `---` separated, `kind: List` unrolled) into objects.
pub fn manifest_objects(manifest: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for doc in serde_yaml::Deserializer::from_str(manifest) {
        let v = Value::deserialize(doc).context("the manifest isn't valid YAML or JSON")?;
        if v.is_null() {
            continue;
        }
        if v.get("kind").and_then(Value::as_str) == Some("List") {
            out.extend(v.get("items").and_then(Value::as_array).cloned().unwrap_or_default());
        } else {
            out.push(v);
        }
    }
    if out.is_empty() {
        bail!("the manifest has no objects");
    }
    for o in &out {
        if o.get("apiVersion").and_then(Value::as_str).is_none() || o.get("kind").and_then(Value::as_str).is_none() {
            bail!("every object needs apiVersion and kind");
        }
        if meta_str(o, "name").is_none() {
            bail!("every object needs metadata.name (generateName isn't supported by apply)");
        }
    }
    Ok(out)
}

/// The objects a manifest names, as `kind/name (namespace)`, for the approval prompt.
pub fn describe_manifest(manifest: &str) -> Vec<String> {
    manifest_objects(manifest)
        .map(|objs| {
            objs.iter()
                .map(|o| {
                    let kind = o.get("kind").and_then(Value::as_str).unwrap_or("?");
                    let name = meta_str(o, "name").unwrap_or("?");
                    match meta_str(o, "namespace") {
                        Some(ns) => format!("{kind}/{name} in {ns}"),
                        None => format!("{kind}/{name}"),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn apply(client: &Client, context: &str, namespace: Option<&str>, manifest: &str, dry_run: bool) -> Result<AgentOut> {
    let objects = manifest_objects(manifest)?;
    let ns_default = namespace_for(client, namespace);
    let all = discover(client, context, false).await?;
    let mut results = Vec::new();
    let mut text = String::new();
    for mut o in objects {
        let api_version = o["apiVersion"].as_str().unwrap_or("").to_string();
        let kind = o["kind"].as_str().unwrap_or("").to_string();
        let res = match find_gvk(&all, &api_version, &kind) {
            Some(r) => r,
            None => find_gvk(&discover(client, context, true).await?, &api_version, &kind)
                .ok_or_else(|| anyhow::Error::new(NotFound(format!("the server doesn't serve {kind} in {api_version}"))))?,
        };
        let name = meta_str(&o, "name").unwrap_or("").to_string();
        let ns = if res.namespaced {
            let ns = meta_str(&o, "namespace").map(String::from).unwrap_or_else(|| ns_default.clone());
            o["metadata"]["namespace"] = Value::String(ns.clone());
            Some(ns)
        } else {
            None
        };
        let api: Api<DynamicObject> = match &ns {
            Some(ns) => Api::namespaced_with(client.clone(), ns, &res.api_resource()),
            None => Api::all_with(client.clone(), &res.api_resource()),
        };
        let before = api.get_opt(&name).await.map_err(|e| api_err(e, &name))?;
        let mut pp = PatchParams::apply("qubit").force();
        pp.dry_run = dry_run;
        let after = api.patch(&name, &pp, &Patch::Apply(&o)).await.map_err(|e| api_err(e, &format!("{kind}/{name}")))?;
        let action = match before {
            None => "created",
            Some(b) if b.metadata.resource_version == after.metadata.resource_version => "unchanged",
            Some(_) => "configured",
        };
        let suffix = if dry_run { " (server dry run)" } else { "" };
        text.push_str(&format!("{}/{name} {action}{suffix}\n", res.type_name()));
        results.push(json!({"kind": kind, "apiVersion": api_version, "name": name, "namespace": ns, "action": action, "dryRun": dry_run}));
    }
    Ok(AgentOut { data: Value::Array(results), text })
}

#[cfg(not(target_arch = "wasm32"))]
fn dyn_api(client: &Client, res: &Res, ns: &str) -> Api<DynamicObject> {
    if res.namespaced {
        Api::namespaced_with(client.clone(), ns, &res.api_resource())
    } else {
        Api::all_with(client.clone(), &res.api_resource())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn delete(client: &Client, context: &str, kind: &str, name: &str, namespace: Option<&str>) -> Result<AgentOut> {
    let res = resolve_kind(client, context, kind).await?;
    let ns = namespace_for(client, namespace);
    let what = format!("{} \"{name}\"", res.type_name());
    dyn_api(client, &res, &ns).delete(name, &DeleteParams::default()).await.map_err(|e| api_err(e, &what))?;
    Ok(AgentOut {
        data: json!({"kind": res.kind, "name": name, "namespace": res.namespaced.then_some(&ns), "deleted": true}),
        text: format!("{what} deleted\n"),
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// The kind, when it can be scaled (checked before anyone is asked to approve).
pub async fn scalable(client: &Client, context: &str, kind: &str) -> Result<Res> {
    let res = resolve_kind(client, context, kind).await?;
    if !res.scale {
        bail!("{} can't be scaled (it has no scale subresource)", res.plural);
    }
    Ok(res)
}

#[cfg(not(target_arch = "wasm32"))]
/// The kind, when `restart` works on it (checked before anyone is asked to approve).
pub async fn restartable(client: &Client, context: &str, kind: &str) -> Result<Res> {
    let res = resolve_kind(client, context, kind).await?;
    if !(res.group == "apps" && matches!(res.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet")) {
        bail!("restart works on deployments, statefulsets and daemonsets, not {}", res.plural);
    }
    Ok(res)
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn scale(client: &Client, context: &str, kind: &str, name: &str, namespace: Option<&str>, replicas: i32) -> Result<AgentOut> {
    let res = scalable(client, context, kind).await?;
    let ns = namespace_for(client, namespace);
    let what = format!("{} \"{name}\"", res.type_name());
    dyn_api(client, &res, &ns)
        .patch_scale(name, &PatchParams::default(), &Patch::Merge(json!({"spec": {"replicas": replicas}})))
        .await
        .map_err(|e| api_err(e, &what))?;
    Ok(AgentOut {
        data: json!({"kind": res.kind, "name": name, "namespace": ns, "replicas": replicas}),
        text: format!("{}/{name} scaled to {replicas}\n", res.type_name()),
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn restart(client: &Client, context: &str, kind: &str, name: &str, namespace: Option<&str>) -> Result<AgentOut> {
    let res = restartable(client, context, kind).await?;
    let ns = namespace_for(client, namespace);
    let what = format!("{} \"{name}\"", res.type_name());
    let now = Utc::now().to_rfc3339();
    let patch = json!({"spec": {"template": {"metadata": {"annotations": {"kubectl.kubernetes.io/restartedAt": now}}}}});
    dyn_api(client, &res, &ns)
        .patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await
        .map_err(|e| api_err(e, &what))?;
    Ok(AgentOut {
        data: json!({"kind": res.kind, "name": name, "namespace": ns, "restartedAt": now}),
        text: format!("{}/{name} restarted\n", res.type_name()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdin_is_fed_through_head_so_the_command_sees_its_end() {
        let w = stdin_wrapped(vec!["psql".into(), "-At".into()], 42);
        assert_eq!(w, ["sh", "-c", "head -c 42 | \"$@\"", "sh", "psql", "-At"]);
    }

    fn res(group: &str, kind: &str, plural: &str, short: &[&str]) -> Res {
        Res {
            group: group.into(),
            version: "v1".into(),
            kind: kind.into(),
            plural: plural.into(),
            singular: kind.to_ascii_lowercase(),
            short: short.iter().map(|s| s.to_string()).collect(),
            namespaced: true,
            verbs: vec![],
            scale: false,
        }
    }

    fn catalog() -> Vec<Res> {
        let mut v = vec![
            res("", "Pod", "pods", &["po"]),
            res("", "Event", "events", &["ev"]),
            res("apps", "Deployment", "deployments", &["deploy"]),
            res("events.k8s.io", "Event", "events", &[]),
            res("cert-manager.io", "Certificate", "certificates", &["cert", "certs"]),
            res("networking.k8s.io", "Ingress", "ingresses", &["ing"]),
        ];
        v.sort_by_key(|r| group_rank(&r.group));
        v
    }

    #[test]
    fn finds_kinds_by_any_name() {
        let c = catalog();
        for q in ["po", "pod", "pods", "Pod", "PODS"] {
            assert_eq!(find_kind(&c, q).unwrap().plural, "pods", "{q}");
        }
        assert_eq!(find_kind(&c, "deploy").unwrap().group, "apps");
        assert_eq!(find_kind(&c, "events").unwrap().group, "", "core wins over events.k8s.io");
        assert_eq!(find_kind(&c, "events.events.k8s.io").unwrap().group, "events.k8s.io");
        assert_eq!(find_kind(&c, "certificates.cert-manager.io").unwrap().kind, "Certificate");
        assert_eq!(find_kind(&c, "certs").unwrap().kind, "Certificate");
        assert_eq!(find_kind(&c, "deployments.apps").unwrap().kind, "Deployment");
        assert!(find_kind(&c, "nope").is_none());
    }

    #[test]
    fn urls_and_type_names() {
        let c = catalog();
        let po = find_kind(&c, "po").unwrap();
        assert_eq!(po.url(Some("kube-system")), "/api/v1/namespaces/kube-system/pods");
        assert_eq!(po.url(None), "/api/v1/pods");
        let d = find_kind(&c, "deploy").unwrap();
        assert_eq!(d.url(Some("a b")), "/apis/apps/v1/namespaces/a%20b/deployments");
        assert_eq!(d.type_name(), "deployment.apps");
        assert_eq!(po.type_name(), "pod");
        assert_eq!(enc("app=web,tier!=x"), "app%3Dweb%2Ctier%21%3Dx");
    }

    #[test]
    fn server_tables_render_like_kubectl() {
        let t = json!({
            "columnDefinitions": [
                {"name": "Name", "priority": 0}, {"name": "Ready", "priority": 0},
                {"name": "Age", "priority": 0}, {"name": "IP", "priority": 1}
            ],
            "rows": [
                {"cells": ["web-1", "1/1", "5m", "10.0.0.1"], "object": {"metadata": {"namespace": "prod"}}},
                {"cells": ["db", "0/1", "2d", null], "object": {"metadata": {"namespace": "data"}}}
            ]
        });
        assert_eq!(format_server_table(&t, false, false), "NAME    READY   AGE\nweb-1   1/1     5m\ndb      0/1     2d\n");
        let wide = format_server_table(&t, true, true);
        assert!(wide.starts_with("NAMESPACE   NAME    READY   AGE   IP\n"), "{wide}");
        assert!(wide.contains("data        db      0/1     2d    <none>"), "{wide}");
    }

    #[test]
    fn secrets_are_redacted_with_sizes() {
        let mut s = json!({
            "kind": "Secret",
            "metadata": {"annotations": {"kubectl.kubernetes.io/last-applied-configuration": "{\"data\":{\"password\":\"aHVudGVyMg==\"}}", "keep": "me"}},
            "data": {"password": "aHVudGVyMg=="},
            "stringData": {"token": "abc"}
        });
        redact_secret(&mut s);
        assert_eq!(s["data"]["password"], "<redacted: 7 bytes>");
        assert_eq!(s["stringData"]["token"], "<redacted: 3 bytes>");
        assert_eq!(s["metadata"]["annotations"]["kubectl.kubernetes.io/last-applied-configuration"], "<redacted>");
        assert_eq!(s["metadata"]["annotations"]["keep"], "me");
        assert!(!s.to_string().contains("aHVudGVyMg"));
    }

    #[test]
    fn manifests_split_and_validate() {
        let m = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: a\n---\n---\nkind: List\napiVersion: v1\nitems:\n- apiVersion: apps/v1\n  kind: Deployment\n  metadata: {name: web, namespace: prod}\n";
        let objs = manifest_objects(m).unwrap();
        assert_eq!(objs.len(), 2);
        assert_eq!(describe_manifest(m), vec!["ConfigMap/a", "Deployment/web in prod"]);
        assert!(manifest_objects("").is_err());
        assert!(manifest_objects("kind: ConfigMap\nmetadata: {name: a}").is_err());
        assert!(manifest_objects("apiVersion: v1\nkind: ConfigMap\nmetadata: {generateName: a-}").is_err());
        assert!(manifest_objects("{\"apiVersion\":\"v1\",\"kind\":\"Namespace\",\"metadata\":{\"name\":\"x\"}}").is_ok());
    }

    #[test]
    fn exec_exit_codes() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::{Status, StatusCause, StatusDetails};
        assert_eq!(exit_code_of(None), 0);
        assert_eq!(exit_code_of(Some(&Status { status: Some("Success".into()), ..Default::default() })), 0);
        let failed = Status {
            status: Some("Failure".into()),
            details: Some(StatusDetails {
                causes: Some(vec![StatusCause { reason: Some("ExitCode".into()), message: Some("3".into()), field: None }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(exit_code_of(Some(&failed)), 3);
        assert_eq!(exit_code_of(Some(&Status { status: Some("Failure".into()), ..Default::default() })), 1);
    }
}
