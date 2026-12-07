//! Log streaming beyond a single container: every container of a pod, or every pod behind a
//! workload (Deployment, StatefulSet, DaemonSet, ReplicaSet, Job, Service selector), with
//! since/tail/previous options. Lines always carry the apiserver timestamp so the UI can merge
//! sources by time and toggle timestamps without restarting. While following, a pod watcher
//! starts streams for pods (and restarted containers) that appear after the stream began.

#[cfg(not(target_arch = "wasm32"))]
use crate::client::{connect_context, connect_context_streaming};
use crate::types::ResourceKind;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use futures::{AsyncBufReadExt, StreamExt};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{Pod, Service};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{ListParams, LogParams};
#[cfg(not(target_arch = "wasm32"))]
use kube::runtime::watcher;
#[cfg(not(target_arch = "wasm32"))]
use kube::{Api, Client};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::logs::*;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

/// Which containers to read from each pod.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ContainerSel {
    /// One container by name (falls back to the pod's first container if absent).
    One(String),
    /// Every init and app container.
    All,
}

/// What to stream.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LogScope {
    Pod { namespace: String, pod: String, containers: ContainerSel },
    Workload { kind: ResourceKind, namespace: String, name: String, containers: ContainerSel },
}

impl LogScope {
    pub fn namespace(&self) -> &str {
        match self {
            Self::Pod { namespace, .. } | Self::Workload { namespace, .. } => namespace,
        }
    }
}

/// Kinds whose logs Qubit can stream (the pods they select).
pub fn kind_has_logs(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::Pods
            | ResourceKind::Deployments
            | ResourceKind::StatefulSets
            | ResourceKind::DaemonSets
            | ResourceKind::ReplicaSets
            | ResourceKind::Jobs
            | ResourceKind::Services
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LogOptions {
    /// Lines per container to start from (`None` = everything).
    pub tail_lines: Option<i64>,
    /// Only lines newer than this many seconds (`None` = no limit).
    pub since_seconds: Option<i64>,
    /// The previous (terminated) container instance.
    pub previous: bool,
    pub follow: bool,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self { tail_lines: Some(500), since_seconds: None, previous: false, follow: true }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LogLine {
    pub pod: Arc<str>,
    pub container: Arc<str>,
    pub ts: Option<DateTime<Utc>>,
    pub text: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum LogEvent {
    Line(LogLine),
    /// A source (pod/container) started streaming.
    SourceStarted { pod: String, container: String },
    /// A source's stream ended (container exited, pod deleted).
    SourceEnded { pod: String, container: String },
    /// A pod matching the workload went away.
    PodGone { pod: String },
    /// Informational, shown inline (e.g. "No previous container").
    Notice(String),
    Error(String),
}

/// Split the `timestamps=true` prefix (`2026-12-03T16:14:02.104123456Z text`).
pub fn split_timestamp(raw: &str) -> (Option<DateTime<Utc>>, &str) {
    let Some(sp) = raw.find(' ') else {
        return match DateTime::parse_from_rfc3339(raw.trim()) {
            Ok(dt) => (Some(dt.with_timezone(&Utc)), ""),
            Err(_) => (None, raw),
        };
    };
    if !(19..=40).contains(&sp) {
        return (None, raw);
    }
    match DateTime::parse_from_rfc3339(&raw[..sp]) {
        Ok(dt) => (Some(dt.with_timezone(&Utc)), &raw[sp + 1..]),
        Err(_) => (None, raw),
    }
}

/// `matchLabels` + `matchExpressions` as a label selector string.
pub fn selector_string(sel: &LabelSelector) -> String {
    let mut parts = Vec::new();
    if let Some(ml) = &sel.match_labels {
        for (k, v) in ml {
            parts.push(format!("{k}={v}"));
        }
    }
    if let Some(exprs) = &sel.match_expressions {
        for e in exprs {
            let vals = e.values.clone().unwrap_or_default().join(",");
            match e.operator.as_str() {
                "In" => parts.push(format!("{} in ({vals})", e.key)),
                "NotIn" => parts.push(format!("{} notin ({vals})", e.key)),
                "Exists" => parts.push(e.key.clone()),
                "DoesNotExist" => parts.push(format!("!{}", e.key)),
                _ => {}
            }
        }
    }
    parts.join(",")
}

#[cfg(not(target_arch = "wasm32"))]
/// The label selector of a workload's pods.
pub async fn workload_selector(client: Client, kind: ResourceKind, namespace: &str, name: &str) -> Result<String> {
    let sel = match kind {
        ResourceKind::Deployments => {
            Api::<Deployment>::namespaced(client, namespace).get(name).await?.spec.map(|s| selector_string(&s.selector))
        }
        ResourceKind::StatefulSets => {
            Api::<StatefulSet>::namespaced(client, namespace).get(name).await?.spec.map(|s| selector_string(&s.selector))
        }
        ResourceKind::DaemonSets => {
            Api::<DaemonSet>::namespaced(client, namespace).get(name).await?.spec.map(|s| selector_string(&s.selector))
        }
        ResourceKind::ReplicaSets => {
            Api::<ReplicaSet>::namespaced(client, namespace).get(name).await?.spec.map(|s| selector_string(&s.selector))
        }
        ResourceKind::Jobs => Api::<Job>::namespaced(client, namespace)
            .get(name)
            .await?
            .spec
            .and_then(|s| s.selector)
            .map(|s| selector_string(&s)),
        ResourceKind::Services => Api::<Service>::namespaced(client, namespace)
            .get(name)
            .await?
            .spec
            .and_then(|s| s.selector)
            .map(|m| m.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")),
        other => bail!("{} has no pods to read logs from", other.label()),
    };
    match sel {
        Some(s) if !s.is_empty() => Ok(s),
        _ => bail!("{name} has no pod selector"),
    }
}

/// Containers of a pod in declaration order (init containers first).
pub fn pod_container_names(pod: &Pod) -> Vec<String> {
    let Some(spec) = pod.spec.as_ref() else { return Vec::new() };
    spec.init_containers
        .iter()
        .flatten()
        .chain(spec.containers.iter())
        .map(|c| c.name.clone())
        .collect()
}

fn selected_containers(pod: &Pod, sel: &ContainerSel) -> Vec<String> {
    let all = pod_container_names(pod);
    match sel {
        ContainerSel::All => all,
        ContainerSel::One(c) if all.contains(c) => vec![c.clone()],
        // The workload's pods may name containers differently; use each pod's first app container.
        ContainerSel::One(_) => pod
            .spec
            .as_ref()
            .and_then(|s| s.containers.first())
            .map(|c| vec![c.name.clone()])
            .unwrap_or_default(),
    }
}

/// `(started, restart_count)` for a container: whether it has (or had) a running instance.
fn container_started(pod: &Pod, container: &str) -> (bool, i32) {
    let Some(status) = pod.status.as_ref() else { return (false, 0) };
    let st = status
        .init_container_statuses
        .iter()
        .flatten()
        .chain(status.container_statuses.iter().flatten())
        .find(|s| s.name == container);
    match st {
        Some(s) => {
            let started = s
                .state
                .as_ref()
                .map(|st| st.running.is_some() || st.terminated.is_some())
                .unwrap_or(false);
            (started, s.restart_count)
        }
        None => (false, 0),
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Stream logs for `scope` into `tx` until every source ends (or forever while following a
/// workload). Returns when the receiver is dropped.
pub async fn stream_logs(context: &str, scope: LogScope, opts: LogOptions, tx: UnboundedSender<LogEvent>) -> Result<()> {
    let follow = opts.follow && !opts.previous;
    let (client, _) = if follow {
        connect_context_streaming(context).await?
    } else {
        connect_context(context).await?
    };
    let namespace = scope.namespace().to_string();
    let pods: Api<Pod> = Api::namespaced(client.clone(), &namespace);

    let (selector, single_pod, containers) = match &scope {
        LogScope::Pod { pod, containers, .. } => (None, Some(pod.clone()), containers.clone()),
        LogScope::Workload { kind, name, containers, .. } => (
            Some(workload_selector(client.clone(), *kind, &namespace, name).await?),
            None,
            containers.clone(),
        ),
    };

    let mut tasks = tokio::task::JoinSet::new();
    let mut started: HashSet<(String, String, i32)> = HashSet::new();

    let spawn = |tasks: &mut tokio::task::JoinSet<()>, pod: String, container: String, opts: LogOptions, follow: bool| {
        let api = pods.clone();
        let tx = tx.clone();
        tasks.spawn(async move {
            let _ = tx.send(LogEvent::SourceStarted { pod: pod.clone(), container: container.clone() });
            tokio::select! {
                _ = tx.closed() => {}
                _ = stream_one(api, pod.clone(), container.clone(), opts, follow, tx.clone()) => {}
            }
            let _ = tx.send(LogEvent::SourceEnded { pod, container });
        });
    };

    // Initial pod set.
    let initial: Vec<Pod> = match (&single_pod, &selector) {
        (Some(p), _) => vec![pods.get(p).await.with_context(|| format!("pod {p}"))?],
        (None, Some(sel)) => pods.list(&ListParams::default().labels(sel)).await?.items,
        _ => Vec::new(),
    };
    if initial.is_empty() {
        let _ = tx.send(LogEvent::Notice("No pods match yet".into()));
    }
    for pod in &initial {
        let pname = pod.metadata.name.clone().unwrap_or_default();
        for c in selected_containers(pod, &containers) {
            let (is_started, restarts) = container_started(pod, &c);
            if follow && !is_started {
                // Not running yet: the watcher starts it once it is.
                continue;
            }
            started.insert((pname.clone(), c.clone(), restarts));
            spawn(&mut tasks, pname.clone(), c, opts, follow);
        }
    }

    if !follow {
        while tasks.join_next().await.is_some() {}
        return Ok(());
    }

    // Follow: watch for new pods / restarted containers and stream them from their start.
    let mut wc = watcher::Config::default();
    match (&single_pod, &selector) {
        (Some(p), _) => wc = wc.fields(&format!("metadata.name={p}")),
        (None, Some(sel)) => wc = wc.labels(sel),
        _ => {}
    }
    let fresh = LogOptions { tail_lines: None, since_seconds: None, previous: false, follow: true };
    let mut stream = Box::pin(watcher(pods.clone(), wc));
    let mut known: HashSet<String> = initial.iter().filter_map(|p| p.metadata.name.clone()).collect();
    loop {
        tokio::select! {
            _ = tx.closed() => break,
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            ev = stream.next() => {
                let Some(ev) = ev else { break };
                match ev {
                    Ok(watcher::Event::Apply(pod)) | Ok(watcher::Event::InitApply(pod)) => {
                        let pname = pod.metadata.name.clone().unwrap_or_default();
                        if pod.metadata.deletion_timestamp.is_some() {
                            continue;
                        }
                        known.insert(pname.clone());
                        for c in selected_containers(&pod, &containers) {
                            let (is_started, restarts) = container_started(&pod, &c);
                            if !is_started {
                                continue;
                            }
                            // Already streaming this instance (or an older one that started before us).
                            let key = (pname.clone(), c.clone(), restarts);
                            if started.contains(&key) {
                                continue;
                            }
                            let restarted = started.iter().any(|(p, cc, _)| *p == pname && *cc == c);
                            started.insert(key);
                            if restarted {
                                let _ = tx.send(LogEvent::Notice(format!("{pname} · {c} restarted")));
                            }
                            spawn(&mut tasks, pname.clone(), c, fresh, true);
                        }
                    }
                    Ok(watcher::Event::Delete(pod)) => {
                        let pname = pod.metadata.name.clone().unwrap_or_default();
                        if known.remove(&pname) {
                            let _ = tx.send(LogEvent::PodGone { pod: pname });
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let _ = tx.send(LogEvent::Notice(format!("Pod watch interrupted: {e}")));
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                }
            }
        }
    }
    tasks.abort_all();
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
async fn stream_one(api: Api<Pod>, pod: String, container: String, opts: LogOptions, follow: bool, tx: UnboundedSender<LogEvent>) {
    let lp = LogParams {
        container: Some(container.clone()),
        follow,
        previous: opts.previous,
        tail_lines: opts.tail_lines,
        since_seconds: opts.since_seconds,
        timestamps: true,
        ..Default::default()
    };
    let pod_a: Arc<str> = Arc::from(pod.as_str());
    let ctr_a: Arc<str> = Arc::from(container.as_str());
    let send = |raw: &str| {
        let (ts, text) = split_timestamp(raw);
        tx.send(LogEvent::Line(LogLine { pod: pod_a.clone(), container: ctr_a.clone(), ts, text: text.to_string() }))
            .is_ok()
    };
    let explain = |e: kube::Error| -> String {
        match e {
            kube::Error::Api(a) => {
                let m = a.message.to_ascii_lowercase();
                if opts.previous && m.contains("previous terminated container") {
                    format!("{pod} · {container}: no previous container")
                } else if m.contains("waiting to start") || m.contains("podinitializing") || m.contains("containercreating") {
                    format!("{pod} · {container}: waiting to start")
                } else {
                    format!("{pod} · {container}: {}", a.message)
                }
            }
            other => format!("{pod} · {container}: {other}"),
        }
    };
    if follow {
        match api.log_stream(&pod, &lp).await {
            Ok(s) => {
                let mut lines = s.lines();
                while let Some(line) = lines.next().await {
                    match line {
                        Ok(l) => {
                            if !send(&l) {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(LogEvent::Notice(format!("{pod} · {container}: stream ended ({e})")));
                            return;
                        }
                    }
                }
            }
            Err(e) => {
                let _ = tx.send(LogEvent::Notice(explain(e)));
            }
        }
    } else {
        match api.logs(&pod, &lp).await {
            Ok(text) => {
                for l in text.lines() {
                    if !send(l) {
                        return;
                    }
                }
            }
            Err(e) => {
                let _ = tx.send(LogEvent::Notice(explain(e)));
            }
        }
    }
}

/// Demo-cluster lines for a pod/container, shifted a little per pod so merged sources interleave.
pub fn demo_lines(pod: &str, container: &str) -> Vec<LogLine> {
    let seed = pod.bytes().fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
    let shift = chrono::Duration::milliseconds((seed % 9000) as i64);
    let pod_a: Arc<str> = Arc::from(pod);
    let ctr_a: Arc<str> = Arc::from(container);
    crate::demo::demo_logs_for_pod(pod)
        .into_iter()
        .map(|raw| {
            let (ts, text) = split_timestamp(&raw);
            LogLine { pod: pod_a.clone(), container: ctr_a.clone(), ts: ts.map(|t| t + shift), text: text.to_string() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelectorRequirement;

    #[test]
    fn splits_rfc3339_prefix() {
        let (ts, text) = split_timestamp("2026-12-03T16:14:02.104123456Z GET /healthz 200");
        assert_eq!(text, "GET /healthz 200");
        assert_eq!(ts.unwrap().timestamp_subsec_nanos(), 104123456);
        let (ts, text) = split_timestamp("plain line without a stamp");
        assert!(ts.is_none());
        assert_eq!(text, "plain line without a stamp");
        let (ts, text) = split_timestamp("2026-12-03T16:14:02Z");
        assert!(ts.is_some());
        assert_eq!(text, "");
    }

    #[test]
    fn builds_label_selectors() {
        let sel = LabelSelector {
            match_labels: Some([("app".to_string(), "web".to_string())].into_iter().collect()),
            match_expressions: Some(vec![
                LabelSelectorRequirement { key: "tier".into(), operator: "In".into(), values: Some(vec!["a".into(), "b".into()]) },
                LabelSelectorRequirement { key: "canary".into(), operator: "DoesNotExist".into(), values: None },
            ]),
        };
        assert_eq!(selector_string(&sel), "app=web,tier in (a,b),!canary");
    }

    #[test]
    fn demo_lines_are_timestamped_and_shifted_per_pod() {
        let a = demo_lines("api-1", "api");
        let b = demo_lines("api-2", "api");
        assert!(!a.is_empty() && a.iter().all(|l| l.ts.is_some()));
        assert_ne!(a[0].ts, b[0].ts);
        assert!(!a[0].text.starts_with("2026"));
    }
}
