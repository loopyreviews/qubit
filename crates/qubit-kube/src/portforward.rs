//! Port forwarding to pods, services and workloads, like `kubectl port-forward`: a listener on
//! 127.0.0.1 whose every connection opens a forward to a ready pod behind the target. Services and
//! workloads are resolved to a pod and container port the way kubectl does it; when the pod goes
//! away the forward re-resolves (or waits for the pod to come back) instead of dying.

#[cfg(not(target_arch = "wasm32"))]
use crate::client::connect_context_streaming;
use crate::types::ResourceKind;
use anyhow::{Result, anyhow, bail};
use k8s_openapi::api::core::v1::{Pod, Service};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{DynamicObject, ListParams};
#[cfg(not(target_arch = "wasm32"))]
use kube::{Api, Client};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(not(target_arch = "wasm32"))]
use tokio::net::{TcpListener, TcpStream};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::portforward::*;

/// Kinds a port forward can target.
pub fn supports_port_forward(kind: ResourceKind) -> bool {
    matches!(
        kind,
        ResourceKind::Pods
            | ResourceKind::Services
            | ResourceKind::Deployments
            | ResourceKind::StatefulSets
            | ResourceKind::DaemonSets
            | ResourceKind::ReplicaSets
    )
}

/// A port a resource offers for forwarding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortOption {
    /// The service port for Services, the container port otherwise.
    pub port: u16,
    pub name: Option<String>,
    /// The container that declares it (pods and workloads).
    pub container: Option<String>,
}

fn container_ports(spec: Option<&Value>) -> Vec<PortOption> {
    let mut out = Vec::new();
    let Some(spec) = spec else { return out };
    for c in spec.get("containers").and_then(|c| c.as_array()).into_iter().flatten() {
        let cname = c.get("name").and_then(|n| n.as_str()).map(str::to_string);
        for p in c.get("ports").and_then(|p| p.as_array()).into_iter().flatten() {
            let proto = p.get("protocol").and_then(|x| x.as_str()).unwrap_or("TCP");
            let Some(num) = p.get("containerPort").and_then(|x| x.as_u64()) else { continue };
            if proto != "TCP" || num == 0 || num > u16::MAX as u64 {
                continue;
            }
            out.push(PortOption {
                port: num as u16,
                name: p.get("name").and_then(|x| x.as_str()).map(str::to_string),
                container: cname.clone(),
            });
        }
    }
    out
}

/// The TCP ports a resource declares, from its JSON.
pub fn forwardable_ports(kind: ResourceKind, obj: &Value) -> Vec<PortOption> {
    match kind {
        ResourceKind::Pods => container_ports(obj.get("spec")),
        ResourceKind::Services => obj
            .pointer("/spec/ports")
            .and_then(|p| p.as_array())
            .into_iter()
            .flatten()
            .filter(|p| p.get("protocol").and_then(|x| x.as_str()).unwrap_or("TCP") == "TCP")
            .filter_map(|p| {
                let num = p.get("port").and_then(|x| x.as_u64())?;
                (num > 0 && num <= u16::MAX as u64).then(|| PortOption {
                    port: num as u16,
                    name: p.get("name").and_then(|x| x.as_str()).map(str::to_string),
                    container: None,
                })
            })
            .collect(),
        k if supports_port_forward(k) => container_ports(obj.pointer("/spec/template/spec")),
        _ => Vec::new(),
    }
}

/// `a=b,c in (x,y),!d` for a LabelSelector.
pub fn label_selector_string(sel: &LabelSelector) -> String {
    let mut parts: Vec<String> = sel
        .match_labels
        .iter()
        .flatten()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    for e in sel.match_expressions.iter().flatten() {
        let vals = e.values.clone().unwrap_or_default().join(",");
        parts.push(match e.operator.as_str() {
            "In" => format!("{} in ({vals})", e.key),
            "NotIn" => format!("{} notin ({vals})", e.key),
            "Exists" => e.key.clone(),
            "DoesNotExist" => format!("!{}", e.key),
            _ => continue,
        });
    }
    parts.join(",")
}

fn map_selector(m: &BTreeMap<String, String>) -> String {
    m.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")
}

fn pod_ready(p: &Pod) -> bool {
    p.status
        .as_ref()
        .and_then(|s| s.conditions.as_ref())
        .is_some_and(|cs| cs.iter().any(|c| c.type_ == "Ready" && c.status == "True"))
}

fn pod_running(p: &Pod) -> bool {
    p.metadata.deletion_timestamp.is_none()
        && p.status.as_ref().and_then(|s| s.phase.as_deref()) == Some("Running")
}

/// The pod a forward goes to: running and not terminating, ready ones first, then the oldest.
pub fn pick_pod(pods: &[Pod]) -> Option<&Pod> {
    let mut c: Vec<&Pod> = pods.iter().filter(|p| pod_running(p)).collect();
    c.sort_by(|a, b| {
        pod_ready(b)
            .cmp(&pod_ready(a))
            .then_with(|| a.metadata.creation_timestamp.cmp(&b.metadata.creation_timestamp))
            .then_with(|| a.metadata.name.cmp(&b.metadata.name))
    });
    c.into_iter().next()
}

/// The target port behind a Service port (defaults to the port itself).
pub fn service_target_port(svc: &Service, port: u16) -> Result<IntOrString> {
    let ports = svc.spec.as_ref().and_then(|s| s.ports.as_ref()).cloned().unwrap_or_default();
    let sp = ports
        .iter()
        .find(|p| p.port == port as i32)
        .ok_or_else(|| anyhow!("Service has no port {port}"))?;
    Ok(sp.target_port.clone().unwrap_or(IntOrString::Int(sp.port)))
}

/// The container port a target port means on this pod (a named port is looked up).
pub fn container_port_for(pod: &Pod, target: &IntOrString) -> Result<u16> {
    match target {
        IntOrString::Int(n) => u16::try_from(*n).map_err(|_| anyhow!("invalid port {n}")),
        IntOrString::String(name) => pod
            .spec
            .iter()
            .flat_map(|s| s.containers.iter())
            .flat_map(|c| c.ports.iter().flatten())
            .find(|p| p.name.as_deref() == Some(name.as_str()))
            .and_then(|p| u16::try_from(p.container_port).ok())
            .ok_or_else(|| {
                anyhow!("pod {} has no port named `{name}`", pod.metadata.name.as_deref().unwrap_or(""))
            }),
    }
}

/// What a forward asks for.
#[derive(Clone, Debug)]
pub struct ForwardRequest {
    pub context: String,
    pub is_demo: bool,
    pub kind: ResourceKind,
    pub namespace: String,
    pub name: String,
    /// The Service port for Services; the container port otherwise.
    pub remote_port: u16,
    /// 0 picks a free port.
    pub local_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardState {
    Starting,
    Active,
    /// The pod went away; looking for another (or waiting for it to come back).
    Reconnecting(String),
    Failed(String),
    Stopped,
}

/// Live numbers for one forward, shared with its tasks.
#[derive(Debug)]
pub struct ForwardStats {
    pub active: AtomicU64,
    pub total: AtomicU64,
    /// Bytes from the pod to local clients.
    pub bytes_in: AtomicU64,
    /// Bytes from local clients to the pod.
    pub bytes_out: AtomicU64,
    state: Mutex<ForwardState>,
    target: Mutex<Option<(String, u16)>>,
}

impl ForwardStats {
    fn new() -> Self {
        Self {
            active: AtomicU64::new(0),
            total: AtomicU64::new(0),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
            state: Mutex::new(ForwardState::Starting),
            target: Mutex::new(None),
        }
    }
    pub fn state(&self) -> ForwardState {
        self.state.lock().map(|s| s.clone()).unwrap_or(ForwardState::Stopped)
    }
    fn set_state(&self, s: ForwardState) {
        if let Ok(mut g) = self.state.lock() {
            *g = s;
        }
    }
    /// The pod and container port connections go to now.
    pub fn target(&self) -> Option<(String, u16)> {
        self.target.lock().ok().and_then(|t| t.clone())
    }
    fn set_target(&self, t: Option<(String, u16)>) {
        if let Ok(mut g) = self.target.lock() {
            *g = t;
        }
    }
}

/// A running forward. Dropping it (or `stop`) closes the listener and every connection.
#[derive(Debug)]
pub struct ForwardHandle {
    pub local_port: u16,
    pub stats: Arc<ForwardStats>,
    shutdown: Option<tokio::sync::watch::Sender<bool>>,
}

impl ForwardHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
        self.stats.set_state(ForwardState::Stopped);
    }
}

impl Drop for ForwardHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn resolve(client: &Client, req: &ForwardRequest) -> Result<(String, u16)> {
    let pods: Api<Pod> = Api::namespaced(client.clone(), &req.namespace);
    let err = |e: kube::Error| anyhow!(crate::actions::kube_error_text(&e));
    match req.kind {
        ResourceKind::Pods => {
            let p = pods.get(&req.name).await.map_err(err)?;
            if !pod_running(&p) {
                bail!("pod {} isn't running", req.name);
            }
            Ok((req.name.clone(), req.remote_port))
        }
        ResourceKind::Services => {
            let svc = Api::<Service>::namespaced(client.clone(), &req.namespace)
                .get(&req.name)
                .await
                .map_err(err)?;
            let target = service_target_port(&svc, req.remote_port)?;
            let sel = svc.spec.as_ref().and_then(|s| s.selector.clone()).unwrap_or_default();
            if sel.is_empty() {
                bail!("service {} has no selector", req.name);
            }
            let list = pods.list(&ListParams::default().labels(&map_selector(&sel))).await.map_err(err)?;
            let pod = pick_pod(&list.items).ok_or_else(|| anyhow!("no running pod behind service {}", req.name))?;
            let port = container_port_for(pod, &target)?;
            Ok((pod.metadata.name.clone().unwrap_or_default(), port))
        }
        kind => {
            let ar = crate::actions::api_resource_for(kind).ok_or_else(|| anyhow!("unsupported kind"))?;
            let obj = Api::<DynamicObject>::namespaced_with(client.clone(), &req.namespace, &ar)
                .get(&req.name)
                .await
                .map_err(err)?;
            let sel: LabelSelector = obj
                .data
                .pointer("/spec/selector")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .ok_or_else(|| anyhow!("{} has no selector", req.name))?;
            let list = pods
                .list(&ListParams::default().labels(&label_selector_string(&sel)))
                .await
                .map_err(err)?;
            let pod = pick_pod(&list.items).ok_or_else(|| anyhow!("no running pod for {}", req.name))?;
            Ok((pod.metadata.name.clone().unwrap_or_default(), req.remote_port))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Bind 127.0.0.1 and start forwarding. Fails fast if the port is taken or the target has no pod.
pub async fn start_forward(req: ForwardRequest) -> Result<ForwardHandle> {
    let listener = TcpListener::bind(("127.0.0.1", req.local_port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            anyhow!("port {} is already in use", req.local_port)
        } else {
            anyhow!("couldn't listen on 127.0.0.1:{}: {e}", req.local_port)
        }
    })?;
    let local_port = listener.local_addr()?.port();
    let stats = Arc::new(ForwardStats::new());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    if req.is_demo {
        stats.set_target(Some((format!("{}-demo", req.name), req.remote_port)));
        stats.set_state(ForwardState::Active);
        tokio::spawn(demo_accept_loop(listener, stats.clone(), shutdown_rx));
        return Ok(ForwardHandle { local_port, stats, shutdown: Some(shutdown_tx) });
    }

    let (client, _) = connect_context_streaming(&req.context).await?;
    let first = resolve(&client, &req).await?;
    stats.set_target(Some(first));
    stats.set_state(ForwardState::Active);
    tokio::spawn(accept_loop(listener, client.clone(), req.clone(), stats.clone(), shutdown_rx.clone()));
    tokio::spawn(watch_target(client, req, stats.clone(), shutdown_rx));
    Ok(ForwardHandle { local_port, stats, shutdown: Some(shutdown_tx) })
}

#[cfg(not(target_arch = "wasm32"))]
/// Every few seconds, check the pod is still there; re-resolve when it isn't.
async fn watch_target(
    client: Client,
    req: ForwardRequest,
    stats: Arc<ForwardStats>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(4)) => {}
        }
        let current = stats.target();
        let healthy = match &current {
            Some((pod, _)) => Api::<Pod>::namespaced(client.clone(), &req.namespace)
                .get_opt(pod)
                .await
                .ok()
                .flatten()
                .is_some_and(|p| pod_running(&p)),
            None => false,
        };
        if healthy {
            if stats.state() != ForwardState::Active {
                stats.set_state(ForwardState::Active);
            }
            continue;
        }
        match resolve(&client, &req).await {
            Ok(t) => {
                stats.set_target(Some(t));
                stats.set_state(ForwardState::Active);
            }
            Err(e) => {
                stats.set_target(None);
                stats.set_state(ForwardState::Reconnecting(format!("{e:#}")));
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn accept_loop(
    listener: TcpListener,
    client: Client,
    req: ForwardRequest,
    stats: Arc<ForwardStats>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        let conn = tokio::select! {
            _ = shutdown.changed() => return,
            c = listener.accept() => c,
        };
        let Ok((sock, _)) = conn else { continue };
        let _ = sock.set_nodelay(true);
        let client = client.clone();
        let req = req.clone();
        let stats = stats.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            stats.total.fetch_add(1, Ordering::Relaxed);
            stats.active.fetch_add(1, Ordering::Relaxed);
            let _ = forward_conn(sock, &client, &req, &stats, shutdown).await;
            stats.active.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn forward_conn(
    sock: TcpStream,
    client: &Client,
    req: &ForwardRequest,
    stats: &Arc<ForwardStats>,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    let pods: Api<Pod> = Api::namespaced(client.clone(), &req.namespace);
    let mut attempt = 0;
    let (mut pf, port) = loop {
        let target = match stats.target() {
            Some(t) => t,
            None => {
                let t = resolve(client, req).await?;
                stats.set_target(Some(t.clone()));
                stats.set_state(ForwardState::Active);
                t
            }
        };
        match pods.portforward(&target.0, &[target.1]).await {
            Ok(pf) => break (pf, target.1),
            Err(e) if attempt == 0 => {
                attempt += 1;
                stats.set_target(None);
                stats.set_state(ForwardState::Reconnecting(crate::actions::kube_error_text(&e)));
            }
            Err(e) => return Err(anyhow!(crate::actions::kube_error_text(&e))),
        }
    };
    let Some(upstream) = pf.take_stream(port) else { bail!("no stream") };
    pump(sock, upstream, stats, shutdown).await;
    drop(pf.take_error(port));
    let _ = tokio::time::timeout(Duration::from_secs(2), pf.join()).await;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Copy both ways until either side closes, counting bytes.
async fn pump<U>(sock: TcpStream, upstream: U, stats: &Arc<ForwardStats>, mut shutdown: tokio::sync::watch::Receiver<bool>)
where
    U: AsyncRead + AsyncWrite + Unpin,
{
    let (mut lr, mut lw) = sock.into_split();
    let (mut ur, mut uw) = tokio::io::split(upstream);
    let out = async {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match lr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if uw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    stats.bytes_out.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        let _ = uw.shutdown().await;
    };
    let inn = async {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match ur.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if lw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    stats.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        let _ = lw.shutdown().await;
    };
    tokio::select! {
        _ = async { tokio::join!(out, inn) } => {}
        _ = shutdown.changed() => {}
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Demo cluster: a tiny local HTTP server stands in for the pod.
async fn demo_accept_loop(listener: TcpListener, stats: Arc<ForwardStats>, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    loop {
        let conn = tokio::select! {
            _ = shutdown.changed() => return,
            c = listener.accept() => c,
        };
        let Ok((mut sock, _)) = conn else { continue };
        let stats = stats.clone();
        tokio::spawn(async move {
            stats.total.fetch_add(1, Ordering::Relaxed);
            stats.active.fetch_add(1, Ordering::Relaxed);
            let body = "Hello from the Qubit demo cluster\n";
            let mut pending: Vec<u8> = Vec::new();
            let mut buf = [0u8; 4096];
            'conn: loop {
                let n = match sock.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                stats.bytes_out.fetch_add(n as u64, Ordering::Relaxed);
                pending.extend_from_slice(&buf[..n]);
                // Answer every complete request head (keep-alive).
                while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                    pending.drain(..end + 4);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if sock.write_all(resp.as_bytes()).await.is_err() {
                        break 'conn;
                    }
                    stats.bytes_in.fetch_add(resp.len() as u64, Ordering::Relaxed);
                }
            }
            stats.active.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, phase: &str, ready: bool, created: &str) -> Pod {
        serde_json::from_value(json!({
            "metadata": { "name": name, "namespace": "ns", "creationTimestamp": created },
            "spec": { "containers": [{ "name": "web", "ports": [{ "name": "http", "containerPort": 8080 }, { "name": "metrics", "containerPort": 9090 }] }] },
            "status": { "phase": phase, "conditions": [{ "type": "Ready", "status": if ready { "True" } else { "False" } }] }
        }))
        .unwrap()
    }

    #[test]
    fn picks_a_ready_running_pod_oldest_first() {
        let pods = vec![
            pod("pending", "Pending", false, "2026-01-01T00:00:00Z"),
            pod("unready", "Running", false, "2026-01-01T00:00:00Z"),
            pod("newer", "Running", true, "2026-01-03T00:00:00Z"),
            pod("older", "Running", true, "2026-01-02T00:00:00Z"),
        ];
        assert_eq!(pick_pod(&pods).unwrap().metadata.name.as_deref(), Some("older"));
        let only_unready = vec![pod("unready", "Running", false, "2026-01-01T00:00:00Z")];
        assert_eq!(pick_pod(&only_unready).unwrap().metadata.name.as_deref(), Some("unready"));
        let mut terminating = pod("t", "Running", true, "2026-01-01T00:00:00Z");
        terminating.metadata.deletion_timestamp = terminating.metadata.creation_timestamp.clone();
        assert!(pick_pod(&[terminating]).is_none());
    }

    #[test]
    fn service_port_resolves_to_named_container_port() {
        let svc: Service = serde_json::from_value(json!({
            "metadata": { "name": "web" },
            "spec": { "selector": { "app": "web" }, "ports": [
                { "name": "http", "port": 80, "targetPort": "http" },
                { "name": "metrics", "port": 9000, "targetPort": 9090 },
                { "name": "plain", "port": 7000 }
            ] }
        }))
        .unwrap();
        let p = pod("web-1", "Running", true, "2026-01-01T00:00:00Z");
        assert_eq!(container_port_for(&p, &service_target_port(&svc, 80).unwrap()).unwrap(), 8080);
        assert_eq!(container_port_for(&p, &service_target_port(&svc, 9000).unwrap()).unwrap(), 9090);
        assert_eq!(container_port_for(&p, &service_target_port(&svc, 7000).unwrap()).unwrap(), 7000);
        assert!(service_target_port(&svc, 81).is_err());
        assert!(container_port_for(&p, &IntOrString::String("grpc".into())).is_err());
    }

    #[test]
    fn selectors_render_like_kubectl() {
        let sel: LabelSelector = serde_json::from_value(json!({
            "matchLabels": { "app": "web", "tier": "fe" },
            "matchExpressions": [
                { "key": "env", "operator": "In", "values": ["prod", "stage"] },
                { "key": "canary", "operator": "DoesNotExist" }
            ]
        }))
        .unwrap();
        assert_eq!(label_selector_string(&sel), "app=web,tier=fe,env in (prod,stage),!canary");
    }

    #[test]
    fn lists_forwardable_ports_per_kind() {
        let p = pod("web-1", "Running", true, "2026-01-01T00:00:00Z");
        let ports = forwardable_ports(ResourceKind::Pods, &serde_json::to_value(&p).unwrap());
        assert_eq!(ports.iter().map(|p| p.port).collect::<Vec<_>>(), vec![8080, 9090]);
        assert_eq!(ports[0].container.as_deref(), Some("web"));
        let deploy = json!({ "spec": { "template": { "spec": { "containers": [{ "name": "a", "ports": [{ "containerPort": 53, "protocol": "UDP" }, { "containerPort": 80 }] }] } } } });
        assert_eq!(forwardable_ports(ResourceKind::Deployments, &deploy).iter().map(|p| p.port).collect::<Vec<_>>(), vec![80]);
        let svc = json!({ "spec": { "ports": [{ "name": "http", "port": 80 }] } });
        assert_eq!(forwardable_ports(ResourceKind::Services, &svc)[0].name.as_deref(), Some("http"));
        assert!(forwardable_ports(ResourceKind::ConfigMaps, &svc).is_empty());
    }

    #[test]
    fn demo_forward_serves_http_on_a_free_port() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let h = start_forward(ForwardRequest {
                context: "demo".into(),
                is_demo: true,
                kind: ResourceKind::Services,
                namespace: "production".into(),
                name: "web".into(),
                remote_port: 80,
                local_port: 0,
            })
            .await
            .unwrap();
            assert!(h.local_port > 0);
            let mut s = TcpStream::connect(("127.0.0.1", h.local_port)).await.unwrap();
            s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
            let mut buf = vec![0u8; 256];
            let n = s.read(&mut buf).await.unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200 OK"));
            assert_eq!(h.stats.total.load(Ordering::Relaxed), 1);
            assert_eq!(h.stats.state(), ForwardState::Active);
        });
    }
}
