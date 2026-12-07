//! Per-container usage for the pod inspector, from whatever the cluster already runs.
//!
//! Qubit looks for Prometheus or VictoriaMetrics among the cluster's services and queries it
//! through the API server's service proxy, with the kubeconfig's own credentials: no port
//! forward, no URL to configure. Without one it falls back to metrics-server (current values
//! only; the app keeps a short history). Disk and volume fill come from the kubelet's
//! `/stats/summary`, which every cluster has.

#[cfg(not(target_arch = "wasm32"))]
use crate::client::connect_context;
use crate::types::{parse_cpu_cores, parse_memory_gib};
use anyhow::{Context as _, Result, bail};
#[cfg(not(target_arch = "wasm32"))]
use kube::Client;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{Api, ApiResource, DynamicObject};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::metrics::*;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SourceKind {
    Prometheus,
    VictoriaMetrics,
    MetricsServer,
}

/// A Prometheus-compatible endpoint reached through `services/<name>:<port>/proxy`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MetricsSource {
    pub kind: SourceKind,
    pub namespace: String,
    pub service: String,
    pub port: u16,
    /// Path before `/api/v1` (vmselect serves under `/select/0/prometheus`).
    pub prefix: String,
}

impl MetricsSource {
    pub fn label(&self) -> String {
        match self.kind {
            SourceKind::Prometheus => format!("Prometheus · {}/{}", self.namespace, self.service),
            SourceKind::VictoriaMetrics => format!("VictoriaMetrics · {}/{}", self.namespace, self.service),
            SourceKind::MetricsServer => "metrics-server".into(),
        }
    }

    fn base(&self) -> String {
        format!(
            "/api/v1/namespaces/{}/services/{}:{}/proxy{}",
            self.namespace, self.service, self.port, self.prefix
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Range {
    #[default]
    Hour,
    SixHours,
    Day,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Hour, Range::SixHours, Range::Day];
    pub fn secs(self) -> u64 {
        match self {
            Range::Hour => 3600,
            Range::SixHours => 6 * 3600,
            Range::Day => 24 * 3600,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Range::Hour => "1h",
            Range::SixHours => "6h",
            Range::Day => "24h",
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ContainerUsage {
    pub name: String,
    pub cpu_cores: Option<f64>,
    pub mem_bytes: Option<f64>,
    /// Share of CFS periods throttled over the last 5 minutes, 0–1.
    pub throttled: Option<f64>,
    /// Writable layer plus logs.
    pub disk_bytes: Option<f64>,
    #[serde(deserialize_with = "crate::types::nan::vec_f64")]
    pub cpu_series: Vec<f64>,
    #[serde(deserialize_with = "crate::types::nan::vec_f64")]
    pub mem_series: Vec<f64>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct VolumeUsage {
    pub name: String,
    pub pvc: Option<String>,
    #[serde(deserialize_with = "crate::types::nan::f64")]
    pub used_bytes: f64,
    #[serde(deserialize_with = "crate::types::nan::f64")]
    pub capacity_bytes: f64,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PodUsage {
    pub containers: Vec<ContainerUsage>,
    pub net_rx: Option<f64>,
    pub net_tx: Option<f64>,
    pub volumes: Vec<VolumeUsage>,
    pub range: Range,
}

#[cfg(not(target_arch = "wasm32"))]
/// Find a Prometheus or VictoriaMetrics the cluster runs and check that it answers.
pub async fn detect_source(client: &Client) -> Option<MetricsSource> {
    let svcs: Api<k8s_openapi::api::core::v1::Service> = Api::all(client.clone());
    let list = svcs.list(&Default::default()).await.ok()?;
    let mut candidates: Vec<(u8, MetricsSource)> = Vec::new();
    for s in list.items {
        let name = s.metadata.name.clone().unwrap_or_default();
        let ns = s.metadata.namespace.clone().unwrap_or_default();
        let ports: Vec<u16> = s
            .spec
            .as_ref()
            .and_then(|sp| sp.ports.as_ref())
            .map(|ps| ps.iter().map(|p| p.port as u16).collect())
            .unwrap_or_default();
        let n = name.to_ascii_lowercase();
        let has = |p: u16| ports.contains(&p);
        let skip = ["operator", "node-exporter", "alertmanager", "kube-state", "pushgateway", "adapter", "coredns", "kubelet", "blackbox", "grafana"];
        let src = |kind, port, prefix: &str| MetricsSource { kind, namespace: ns.clone(), service: name.clone(), port, prefix: prefix.into() };
        if n.contains("vmselect") && has(8481) {
            candidates.push((1, src(SourceKind::VictoriaMetrics, 8481, "/select/0/prometheus")));
        } else if (n.contains("vmsingle") || n.contains("victoria-metrics-single")) && has(8428) {
            candidates.push((1, src(SourceKind::VictoriaMetrics, 8428, "")));
        } else if n.contains("prometheus") && has(9090) && !skip.iter().any(|k| n.contains(k)) {
            // prometheus-operated is headless and can lack endpoints for the proxy; prefer the named service.
            let rank = if n == "prometheus-operated" { 3 } else { 2 };
            candidates.push((rank, src(SourceKind::Prometheus, 9090, "")));
        }
    }
    candidates.sort_by_key(|(r, _)| *r);
    for (_, c) in candidates {
        if query(client, &c, "vector(1)").await.is_ok() {
            return Some(c);
        }
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
async fn get_json(client: &Client, path: String) -> Result<Value> {
    let req = http::Request::get(path).body(Vec::new())?;
    let v = tokio::time::timeout(Duration::from_secs(8), client.request::<Value>(req)).await.context("timed out")??;
    Ok(v)
}

fn enc(q: &str) -> String {
    let mut out = String::with_capacity(q.len() * 3);
    for b in q.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
/// An instant query, as `(labels, value)` pairs.
pub async fn query(client: &Client, src: &MetricsSource, q: &str) -> Result<Vec<(HashMap<String, String>, f64)>> {
    let v = get_json(client, format!("{}/api/v1/query?query={}", src.base(), enc(q))).await?;
    if v.get("status").and_then(Value::as_str) != Some("success") {
        bail!("query failed");
    }
    Ok(v.pointer("/data/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let labels = labels_of(r);
            let val = r.pointer("/value/1")?.as_str()?.parse().ok()?;
            Some((labels, val))
        })
        .collect())
}

#[cfg(not(target_arch = "wasm32"))]
/// A range query over `secs` with 60 points.
async fn query_range(client: &Client, src: &MetricsSource, q: &str, secs: u64) -> Result<Vec<(HashMap<String, String>, Vec<f64>)>> {
    let end = chrono::Utc::now().timestamp();
    let start = end - secs as i64;
    let step = (secs / 60).max(15);
    let v = get_json(
        client,
        format!("{}/api/v1/query_range?query={}&start={start}&end={end}&step={step}", src.base(), enc(q)),
    )
    .await?;
    Ok(v.pointer("/data/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|r| {
            let vals = r
                .get("values")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| p.get(1)?.as_str()?.parse().ok())
                .collect();
            (labels_of(r), vals)
        })
        .collect())
}

fn labels_of(r: &Value) -> HashMap<String, String> {
    r.get("metric")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
        .unwrap_or_default()
}

fn by_container(rows: Vec<(HashMap<String, String>, f64)>) -> HashMap<String, f64> {
    rows.into_iter().filter_map(|(l, v)| Some((l.get("container")?.clone(), v))).collect()
}

#[cfg(not(target_arch = "wasm32"))]
/// Usage for one pod's containers. `source` is the cached detection result: `None` means not
/// looked for yet; the returned one should be cached for next time.
pub async fn pod_usage(
    context: &str,
    is_demo: bool,
    namespace: &str,
    pod: &str,
    node: Option<&str>,
    containers: &[String],
    range: Range,
    source: Option<Option<MetricsSource>>,
) -> Result<(PodUsage, Option<MetricsSource>)> {
    if is_demo {
        return Ok((demo_usage(containers, range), Some(demo_source())));
    }
    let (client, _) = connect_context(context).await?;
    let source = match source {
        Some(s) => s,
        None => detect_source(&client).await,
    };
    let mut usage = PodUsage {
        containers: containers.iter().map(|c| ContainerUsage { name: c.clone(), ..Default::default() }).collect(),
        range,
        ..Default::default()
    };

    let disk = async {
        match node {
            Some(n) => kubelet_pod_stats(&client, n, namespace, pod).await.ok(),
            None => None,
        }
    };

    match &source {
        Some(src) if src.kind != SourceKind::MetricsServer => {
            let sel = format!(r#"namespace="{namespace}",pod="{pod}",container!="",container!="POD""#);
            let pod_sel = format!(r#"namespace="{namespace}",pod="{pod}""#);
            let cpu_q = format!("sum by (container) (rate(container_cpu_usage_seconds_total{{{sel}}}[5m]))");
            let mem_q = format!("sum by (container) (container_memory_working_set_bytes{{{sel}}})");
            let thr_q = format!(
                "sum by (container) (rate(container_cpu_cfs_throttled_periods_total{{{sel}}}[5m])) / sum by (container) (rate(container_cpu_cfs_periods_total{{{sel}}}[5m]))"
            );
            let fs_q = format!("sum by (container) (container_fs_usage_bytes{{{sel}}})");
            let rx_q = format!("sum(rate(container_network_receive_bytes_total{{{pod_sel}}}[5m]))");
            let tx_q = format!("sum(rate(container_network_transmit_bytes_total{{{pod_sel}}}[5m]))");
            let secs = range.secs();
            let (cpu, mem, thr, fs, rx, tx, cpu_r, mem_r, disk) = tokio::join!(
                query(&client, src, &cpu_q),
                query(&client, src, &mem_q),
                query(&client, src, &thr_q),
                query(&client, src, &fs_q),
                query(&client, src, &rx_q),
                query(&client, src, &tx_q),
                query_range(&client, src, &cpu_q, secs),
                query_range(&client, src, &mem_q, secs),
                disk,
            );
            let (cpu, mem, thr, fs) = (
                by_container(cpu.unwrap_or_default()),
                by_container(mem.unwrap_or_default()),
                by_container(thr.unwrap_or_default()),
                by_container(fs.unwrap_or_default()),
            );
            let series = |rows: Result<Vec<(HashMap<String, String>, Vec<f64>)>>| -> HashMap<String, Vec<f64>> {
                rows.unwrap_or_default().into_iter().filter_map(|(l, v)| Some((l.get("container")?.clone(), v))).collect()
            };
            let (cpu_r, mem_r) = (series(cpu_r), series(mem_r));
            for c in &mut usage.containers {
                c.cpu_cores = cpu.get(&c.name).copied();
                c.mem_bytes = mem.get(&c.name).copied();
                c.throttled = thr.get(&c.name).copied().filter(|v| v.is_finite());
                c.disk_bytes = fs.get(&c.name).copied();
                c.cpu_series = cpu_r.get(&c.name).cloned().unwrap_or_default();
                c.mem_series = mem_r.get(&c.name).cloned().unwrap_or_default();
            }
            usage.net_rx = rx.ok().and_then(|r| r.first().map(|x| x.1));
            usage.net_tx = tx.ok().and_then(|r| r.first().map(|x| x.1));
            apply_kubelet(&mut usage, disk);
            Ok((usage, source))
        }
        _ => {
            let (live, disk) = tokio::join!(metrics_server_pod(&client, namespace, pod), disk);
            if let Ok(live) = live {
                for c in &mut usage.containers {
                    if let Some((cpu, mem)) = live.get(&c.name) {
                        c.cpu_cores = Some(*cpu);
                        c.mem_bytes = Some(*mem);
                    }
                }
            }
            apply_kubelet(&mut usage, disk);
            let fallback = MetricsSource {
                kind: SourceKind::MetricsServer,
                namespace: String::new(),
                service: String::new(),
                port: 0,
                prefix: String::new(),
            };
            Ok((usage, source.or(Some(fallback))))
        }
    }
}

struct KubeletPod {
    containers: HashMap<String, f64>,
    volumes: Vec<VolumeUsage>,
}

fn apply_kubelet(usage: &mut PodUsage, k: Option<KubeletPod>) {
    let Some(k) = k else { return };
    for c in &mut usage.containers {
        if c.disk_bytes.is_none() {
            c.disk_bytes = k.containers.get(&c.name).copied();
        }
    }
    usage.volumes = k.volumes;
}

#[cfg(not(target_arch = "wasm32"))]
async fn kubelet_pod_stats(client: &Client, node: &str, namespace: &str, pod: &str) -> Result<KubeletPod> {
    let v = get_json(client, format!("/api/v1/nodes/{node}/proxy/stats/summary")).await?;
    let p = v
        .get("pods")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|p| {
            p.pointer("/podRef/name").and_then(Value::as_str) == Some(pod)
                && p.pointer("/podRef/namespace").and_then(Value::as_str) == Some(namespace)
        })
        .context("pod not in kubelet stats")?;
    let num = |v: Option<&Value>| v.and_then(Value::as_f64).unwrap_or(0.0);
    let containers = p
        .get("containers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?.to_string();
            Some((name, num(c.pointer("/rootfs/usedBytes")) + num(c.pointer("/logs/usedBytes"))))
        })
        .collect();
    let volumes = p
        .get("volume")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|vol| vol.get("pvcRef").is_some())
        .map(|vol| VolumeUsage {
            name: vol.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            pvc: vol.pointer("/pvcRef/name").and_then(Value::as_str).map(String::from),
            used_bytes: num(vol.get("usedBytes")),
            capacity_bytes: num(vol.get("capacityBytes")),
        })
        .collect();
    Ok(KubeletPod { containers, volumes })
}

#[cfg(not(target_arch = "wasm32"))]
async fn metrics_server_pod(client: &Client, namespace: &str, pod: &str) -> Result<HashMap<String, (f64, f64)>> {
    let ar = ApiResource {
        group: "metrics.k8s.io".into(),
        version: "v1beta1".into(),
        api_version: "metrics.k8s.io/v1beta1".into(),
        kind: "PodMetrics".into(),
        plural: "pods".into(),
    };
    let api: Api<DynamicObject> = Api::namespaced_with(client.clone(), namespace, &ar);
    let m = api.get(pod).await?;
    Ok(m.data
        .get("containers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?.to_string();
            let cpu = parse_cpu_cores(c.pointer("/usage/cpu")?.as_str()?);
            let mem = parse_memory_gib(c.pointer("/usage/memory")?.as_str()?) * GIB;
            Some((name, (cpu, mem)))
        })
        .collect())
}

fn demo_source() -> MetricsSource {
    MetricsSource {
        kind: SourceKind::Prometheus,
        namespace: "observability".into(),
        service: "prometheus-server".into(),
        port: 9090,
        prefix: String::new(),
    }
}

/// Plausible, stable numbers for the demo cluster: a wave with some noise per container.
fn demo_usage(containers: &[String], range: Range) -> PodUsage {
    let wave = |seed: f64, base: f64, amp: f64| -> Vec<f64> {
        (0..60)
            .map(|i| {
                let x = i as f64 / 60.0 * std::f64::consts::TAU * 2.0 + seed;
                (base + amp * x.sin() + amp * 0.35 * (x * 3.7).cos()).max(0.0)
            })
            .collect()
    };
    PodUsage {
        containers: containers
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let s = i as f64 * 1.7;
                let cpu = wave(s, 0.18 / (i + 1) as f64, 0.07 / (i + 1) as f64);
                let mem = wave(s + 0.5, 310.0 * 1024.0 * 1024.0 / (i + 1) as f64, 40.0 * 1024.0 * 1024.0);
                ContainerUsage {
                    name: name.clone(),
                    cpu_cores: cpu.last().copied(),
                    mem_bytes: mem.last().copied(),
                    throttled: Some(if i == 0 { 0.12 } else { 0.0 }),
                    disk_bytes: Some(84.0 * 1024.0 * 1024.0 / (i + 1) as f64),
                    cpu_series: cpu,
                    mem_series: mem,
                }
            })
            .collect(),
        net_rx: Some(182_000.0),
        net_tx: Some(64_000.0),
        volumes: Vec::new(),
        range,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodes_promql() {
        assert_eq!(super::enc(r#"up{a="b"}"#), "up%7Ba%3D%22b%22%7D");
    }
}
