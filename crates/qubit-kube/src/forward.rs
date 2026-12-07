//! Port forwards to services, workloads and pods.
//!
//! A forward is planned from the object's own JSON (no extra API call), then served by one local
//! listener per port. Every accepted connection resolves a ready pod (cached for a few seconds and
//! dropped on failure) and opens its own `pods/portforward` stream, so a forward to a service or a
//! deployment follows its pods through rollouts and crashes without being restarted.

#[cfg(not(target_arch = "wasm32"))]
use crate::client::connect_context_streaming;
use crate::types::ResourceKind;
use anyhow::{Context as _, Result, anyhow, bail};
use k8s_openapi::api::core::v1::Pod;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{Api, ListParams};
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[cfg(not(target_arch = "wasm32"))]
use tokio::net::{TcpListener, TcpStream};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::forward::*;

/// How a port reaches the pod: a number, or a container port's name (a service's `targetPort`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetPort {
    Number(u16),
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanPort {
    /// The port clients use: the service's port, or the container's.
    pub port: u16,
    pub target: TargetPort,
    pub name: Option<String>,
}

/// What a forward connects to, read from the object's JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardPlan {
    pub kind: ResourceKind,
    pub name: String,
    pub namespace: String,
    /// Label selector for services and workloads; `None` for a single pod.
    pub selector: Option<BTreeMap<String, String>>,
    pub ports: Vec<PlanPort>,
}

impl ForwardPlan {
    /// `java-lb.amc-production.qubit`: the name Qubit's resolver answers for this forward.
    pub fn host(&self) -> String {
        format!("{}.{}.qubit", self.name, self.namespace).to_ascii_lowercase()
    }
}

/// Plan a forward to a Service, Deployment, StatefulSet, DaemonSet, ReplicaSet or Pod.
pub fn plan_forward(kind: ResourceKind, obj: &Value) -> Result<ForwardPlan> {
    let name = obj.pointer("/metadata/name").and_then(Value::as_str).context("object has no name")?;
    let namespace = obj.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or("default");
    let labels = |v: Option<&Value>| -> Option<BTreeMap<String, String>> {
        let m = v?.as_object()?;
        let out: BTreeMap<String, String> =
            m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
        (!out.is_empty()).then_some(out)
    };
    let (selector, ports) = match kind {
        ResourceKind::Services => {
            if obj.pointer("/spec/type").and_then(Value::as_str) == Some("ExternalName") {
                bail!("`{name}` is an ExternalName service, with no pods to forward to");
            }
            let selector = labels(obj.pointer("/spec/selector"))
                .with_context(|| format!("`{name}` has no selector, so no pods to forward to"))?;
            let ports = obj
                .pointer("/spec/ports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|p| p.get("protocol").and_then(Value::as_str).unwrap_or("TCP") == "TCP")
                .filter_map(|p| {
                    let port = p.get("port")?.as_u64()? as u16;
                    let target = match p.get("targetPort") {
                        Some(Value::Number(n)) => TargetPort::Number(n.as_u64()? as u16),
                        Some(Value::String(s)) => match s.parse::<u16>() {
                            Ok(n) => TargetPort::Number(n),
                            Err(_) => TargetPort::Named(s.clone()),
                        },
                        _ => TargetPort::Number(port),
                    };
                    Some(PlanPort { port, target, name: p.get("name").and_then(Value::as_str).map(String::from) })
                })
                .collect();
            (Some(selector), ports)
        }
        ResourceKind::Pods => (None, container_ports(obj.pointer("/spec/containers"))),
        ResourceKind::Deployments
        | ResourceKind::StatefulSets
        | ResourceKind::DaemonSets
        | ResourceKind::ReplicaSets => {
            let selector = labels(obj.pointer("/spec/selector/matchLabels"))
                .with_context(|| format!("`{name}` has no matchLabels selector"))?;
            (Some(selector), container_ports(obj.pointer("/spec/template/spec/containers")))
        }
        other => bail!("{} can't be port forwarded", other.label()),
    };
    if ports.is_empty() {
        bail!("`{name}` declares no TCP ports");
    }
    Ok(ForwardPlan { kind, name: name.to_string(), namespace: namespace.to_string(), selector, ports })
}

fn container_ports(containers: Option<&Value>) -> Vec<PlanPort> {
    let mut out: Vec<PlanPort> = Vec::new();
    for c in containers.and_then(Value::as_array).into_iter().flatten() {
        for p in c.get("ports").and_then(Value::as_array).into_iter().flatten() {
            if p.get("protocol").and_then(Value::as_str).unwrap_or("TCP") != "TCP" {
                continue;
            }
            let Some(port) = p.get("containerPort").and_then(Value::as_u64) else { continue };
            let port = port as u16;
            if !out.iter().any(|o| o.port == port) {
                out.push(PlanPort {
                    port,
                    target: TargetPort::Number(port),
                    name: p.get("name").and_then(Value::as_str).map(String::from),
                });
            }
        }
    }
    out
}

/// The local port for a remote one: the same number, except that macOS keeps ports under 1024
/// for root, so those move up by 8000 (80 → 8080, 443 → 8443).
pub fn local_port_for(port: u16) -> u16 {
    if port < 1024 { 8000 + port } else { port }
}

/// Live counters for one forward, shared with the UI.
#[derive(Default)]
pub struct ForwardStats {
    pub active: AtomicU32,
    pub total: AtomicU64,
    pub up: AtomicU64,
    pub down: AtomicU64,
    /// The pod the last connection went to.
    pub pod: Mutex<Option<String>>,
    /// The last failure, cleared by the next connection that works.
    pub error: Mutex<Option<String>>,
}

/// A running forward; dropping it closes its listeners and every open connection.
pub struct ForwardHandle {
    pub plan: ForwardPlan,
    pub stats: Arc<ForwardStats>,
    /// `(remote port, local address)` for each port that is listening.
    pub bound: Vec<(u16, SocketAddr)>,
    #[cfg(not(target_arch = "wasm32"))]
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ForwardHandle {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Shared {
    plan: ForwardPlan,
    client: Option<kube::Client>,
    stats: Arc<ForwardStats>,
    cache: tokio::sync::Mutex<Option<(String, Value, Instant)>>,
    rr: AtomicUsize,
}

#[cfg(not(target_arch = "wasm32"))]
/// Start forwarding `plan` on `ip` (a 127.77.0.x alias, or 127.0.0.1 without the helper).
/// Each port listens on its own number where it can, else on a free one. Must run on Tokio.
pub async fn start_forward(context: &str, is_demo: bool, plan: ForwardPlan, ip: Ipv4Addr) -> Result<ForwardHandle> {
    let client = if is_demo { None } else { Some(connect_context_streaming(context).await?.0) };
    let stats = Arc::new(ForwardStats::default());
    let shared = Arc::new(Shared {
        plan: plan.clone(),
        client,
        stats: stats.clone(),
        cache: tokio::sync::Mutex::new(None),
        rr: AtomicUsize::new(0),
    });
    let mut bound = Vec::new();
    let mut tasks = Vec::new();
    for p in &plan.ports {
        let want = local_port_for(p.port);
        let mut tries = vec![SocketAddr::new(IpAddr::V4(ip), want)];
        if ip != Ipv4Addr::LOCALHOST {
            tries.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), want));
        }
        tries.push(SocketAddr::new(IpAddr::V4(ip), 0));
        let mut listener = None;
        for addr in tries {
            if let Ok(l) = TcpListener::bind(addr).await {
                listener = Some(l);
                break;
            }
        }
        let Some(listener) = listener else {
            bail!("could not listen for port {}", p.port);
        };
        bound.push((p.port, listener.local_addr()?));
        let (shared, port) = (shared.clone(), p.clone());
        tasks.push(tokio::spawn(async move {
            loop {
                let Ok((conn, _)) = listener.accept().await else { continue };
                let _ = conn.set_nodelay(true);
                let (shared, port) = (shared.clone(), port.clone());
                tokio::spawn(async move {
                    shared.stats.active.fetch_add(1, Ordering::Relaxed);
                    shared.stats.total.fetch_add(1, Ordering::Relaxed);
                    let res = serve(conn, &shared, &port).await;
                    shared.stats.active.fetch_sub(1, Ordering::Relaxed);
                    match res {
                        Ok(()) => *shared.stats.error.lock().unwrap() = None,
                        Err(e) => {
                            *shared.cache.lock().await = None;
                            *shared.stats.error.lock().unwrap() = Some(format!("{e:#}"));
                        }
                    }
                });
            }
        }));
    }
    Ok(ForwardHandle { plan, stats, bound, tasks })
}

#[cfg(not(target_arch = "wasm32"))]
async fn serve(mut conn: TcpStream, shared: &Shared, port: &PlanPort) -> Result<()> {
    let Some(client) = shared.client.clone() else {
        return serve_demo(conn, shared).await;
    };
    let (pod, spec) = pick_pod(&client, shared).await?;
    let target = match &port.target {
        TargetPort::Number(n) => *n,
        TargetPort::Named(name) => named_port(&spec, name)
            .with_context(|| format!("pod `{pod}` has no port named `{name}`"))?,
    };
    *shared.stats.pod.lock().unwrap() = Some(pod.clone());
    let pods: Api<Pod> = Api::namespaced(client, &shared.plan.namespace);
    let mut pf = pods.portforward(&pod, &[target]).await.with_context(|| format!("pod `{pod}`"))?;
    let mut upstream = pf.take_stream(target).ok_or_else(|| anyhow!("no stream for port {target}"))?;
    let (up, down) = tokio::io::copy_bidirectional(&mut conn, &mut upstream).await.unwrap_or((0, 0));
    shared.stats.up.fetch_add(up, Ordering::Relaxed);
    shared.stats.down.fetch_add(down, Ordering::Relaxed);
    drop(upstream);
    if let Some(err) = pf.take_error(target) {
        if let Some(msg) = err.await {
            bail!("{msg}");
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// A ready pod behind the forward, reused for a few seconds so a page's burst of connections
/// costs one list, and spread over replicas in turn.
async fn pick_pod(client: &kube::Client, shared: &Shared) -> Result<(String, Value)> {
    let mut cache = shared.cache.lock().await;
    if let Some((name, spec, at)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(10) {
            return Ok((name.clone(), spec.clone()));
        }
    }
    let pods: Api<Pod> = Api::namespaced(client.clone(), &shared.plan.namespace);
    let ready: Vec<Pod> = match &shared.plan.selector {
        None => vec![pods.get(&shared.plan.name).await?],
        Some(sel) => {
            let s = sel.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",");
            pods.list(&ListParams::default().labels(&s)).await?.items
        }
    }
    .into_iter()
    .filter(pod_ready)
    .collect();
    if ready.is_empty() {
        bail!("no ready pods behind `{}`", shared.plan.name);
    }
    let pod = &ready[shared.rr.fetch_add(1, Ordering::Relaxed) % ready.len()];
    let name = pod.metadata.name.clone().unwrap_or_default();
    let spec = serde_json::to_value(&pod.spec)?;
    *cache = Some((name.clone(), spec.clone(), Instant::now()));
    Ok((name, spec))
}

fn pod_ready(p: &Pod) -> bool {
    p.metadata.deletion_timestamp.is_none()
        && p.status.as_ref().is_some_and(|s| {
            s.phase.as_deref() == Some("Running")
                && s.conditions.iter().flatten().any(|c| c.type_ == "Ready" && c.status == "True")
        })
}

fn named_port(spec: &Value, name: &str) -> Option<u16> {
    spec.get("containers")?
        .as_array()?
        .iter()
        .flat_map(|c| c.get("ports").and_then(Value::as_array).into_iter().flatten())
        .find(|p| p.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|p| p.get("containerPort")?.as_u64())
        .map(|n| n as u16)
}

#[cfg(not(target_arch = "wasm32"))]
/// Demo clusters have no pods to reach: answer with a small page so the forward can be tried.
async fn serve_demo(mut conn: TcpStream, shared: &Shared) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = [0u8; 2048];
    let n = conn.read(&mut buf).await.unwrap_or(0);
    let body = format!(
        "<!doctype html><title>{0}</title><body style=\"font:15px system-ui;margin:48px\"><h1>{0}</h1><p>Forwarded by Qubit (demo cluster).</p>",
        shared.plan.host()
    );
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    conn.write_all(resp.as_bytes()).await?;
    *shared.stats.pod.lock().unwrap() = Some(format!("{}-7d9f8c6b5-x2k4p", shared.plan.name));
    shared.stats.up.fetch_add(n as u64, Ordering::Relaxed);
    shared.stats.down.fetch_add(resp.len() as u64, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plans_a_service_with_named_and_numbered_ports() {
        let svc = json!({
            "metadata": {"name": "java-lb", "namespace": "amc-production"},
            "spec": {"selector": {"app": "java"}, "ports": [
                {"name": "http", "port": 8080, "targetPort": "http"},
                {"port": 80, "targetPort": 8080},
                {"port": 53, "protocol": "UDP"}
            ]}
        });
        let plan = plan_forward(ResourceKind::Services, &svc).unwrap();
        assert_eq!(plan.host(), "java-lb.amc-production.qubit");
        assert_eq!(plan.ports.len(), 2);
        assert_eq!(plan.ports[0].target, TargetPort::Named("http".into()));
        assert_eq!(plan.ports[1].target, TargetPort::Number(8080));
        assert_eq!(local_port_for(80), 8080);
        assert_eq!(local_port_for(8080), 8080);
    }

    #[test]
    fn plans_a_deployment_from_its_template() {
        let d = json!({
            "metadata": {"name": "api", "namespace": "prod"},
            "spec": {"selector": {"matchLabels": {"app": "api"}}, "template": {"spec": {"containers": [
                {"name": "api", "ports": [{"containerPort": 3000, "name": "web"}]},
                {"name": "sidecar", "ports": [{"containerPort": 9090}]}
            ]}}}
        });
        let plan = plan_forward(ResourceKind::Deployments, &d).unwrap();
        assert_eq!(plan.ports.iter().map(|p| p.port).collect::<Vec<_>>(), vec![3000, 9090]);
        assert!(plan_forward(ResourceKind::ConfigMaps, &d).is_err());
    }
}
