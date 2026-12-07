//! High-speed async Kubernetes client over HTTP/2 + rustls.
//! Fetches all core, apps, batch, networking, storage, rbac, events, Helm, and CRD resources
//! concurrently in a single parallel batch, plus live streaming logs, pod exec, scale, restart, delete, and apply.

use crate::argo;
use crate::demo;
use crate::helm::extract_helm_releases;
use crate::types::*;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use futures::{AsyncBufReadExt, SinkExt, StreamExt};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::autoscaling::v2::HorizontalPodAutoscaler;
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{
    ConfigMap, Endpoints, Event, Namespace, Node, PersistentVolume, PersistentVolumeClaim, Pod,
    Secret, Service, ServiceAccount,
};
use k8s_openapi::api::networking::v1::{Ingress, NetworkPolicy};
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding, Role, RoleBinding};
use k8s_openapi::api::storage::v1::StorageClass;
use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::{
    AttachParams, DeleteParams, DynamicObject, ListParams, LogParams, Patch, PatchParams,
    TerminalSize,
};
#[cfg(not(target_arch = "wasm32"))]
use kube::config::KubeConfigOptions;
#[cfg(not(target_arch = "wasm32"))]
use kube::discovery::ApiResource;
#[cfg(not(target_arch = "wasm32"))]
use kube::{Api, Client, Config};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::client::*;

#[cfg(not(target_arch = "wasm32"))]
/// The `kube::Client` for a named context with crisp timeouts so unreachable clusters fail fast.
///
/// Clients are reused (see [`cached_client`]): callers share one connection pool per context
/// instead of opening a new TCP + TLS connection to the API server for every request.
pub async fn connect_context(context_name: &str) -> Result<(Client, String)> {
    cached_client(context_name, ClientKind::Request).await
}

#[cfg(not(target_arch = "wasm32"))]
/// The `kube::Client` for long-lived interactive streams (WebSocket exec / log follow)
/// without an idle read timeout so persistent shells stay open while the user is on the tab.
pub async fn connect_context_streaming(context_name: &str) -> Result<(Client, String)> {
    cached_client(context_name, ClientKind::Streaming).await
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ClientKind {
    Request,
    Streaming,
}

#[cfg(not(target_arch = "wasm32"))]
struct CachedClient {
    client: Client,
    server: String,
    /// [`kubeconfig_fingerprint`] when the client was built: an edited kubeconfig, or a renewed
    /// certificate, key or token file it points to, gets a fresh client.
    fingerprint: u64,
    /// The receiving half is held by a task on the runtime that built the client. `kube::Client`
    /// runs its request queue on that runtime, so once the runtime shuts down (tests, `--probe`)
    /// that task is dropped, this sender reports closed, and the client is rebuilt. Dropping the
    /// entry drops the sender, which ends the task.
    runtime: tokio::sync::oneshot::Sender<()>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CachedClient {
    fn usable(&self, fingerprint: u64) -> bool {
        self.fingerprint == fingerprint && !self.runtime.is_closed()
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Slot = std::sync::Arc<tokio::sync::Mutex<Option<CachedClient>>>;

#[cfg(not(target_arch = "wasm32"))]
/// One slot per (context, kind). A slot's async lock is held while its client is built, so
/// callers that miss at the same time wait for one build instead of each making a client.
fn client_slot(key: (String, ClientKind)) -> Slot {
    static SLOTS: std::sync::OnceLock<std::sync::Mutex<HashMap<(String, ClientKind), Slot>>> =
        std::sync::OnceLock::new();
    SLOTS.get_or_init(Default::default).lock().unwrap().entry(key).or_default().clone()
}

#[cfg(not(target_arch = "wasm32"))]
/// Identifies the kubeconfig on disk without parsing it: every kubeconfig file, and every
/// certificate, key and token file the merged config names, by path, size and modification time.
/// (Hashing the parsed config would not do: it holds `HashMap`s, which serialise in a different
/// order on each load, and it names files whose contents can change in place.)
fn kubeconfig_fingerprint(kubeconfig: &kube::config::Kubeconfig) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut files: Vec<std::path::PathBuf> = crate::kubeconfig::kubeconfig_paths();
    for c in &kubeconfig.clusters {
        files.extend(c.cluster.as_ref().and_then(|c| c.certificate_authority.clone()).map(Into::into));
    }
    for a in &kubeconfig.auth_infos {
        if let Some(a) = &a.auth_info {
            for f in [&a.client_certificate, &a.client_key, &a.token_file].into_iter().flatten() {
                files.push(f.into());
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        f.hash(&mut h);
        if let Ok(m) = std::fs::metadata(&f) {
            m.len().hash(&mut h);
            m.modified().ok().hash(&mut h);
        }
    }
    h.finish()
}

#[cfg(not(target_arch = "wasm32"))]
/// A shared client for `context_name`, built on first use and reused until the kubeconfig
/// changes or the runtime it was built on goes away.
async fn cached_client(context_name: &str, kind: ClientKind) -> Result<(Client, String)> {
    let kubeconfig = crate::kubeconfig::load_kubeconfig().context("could not read the kubeconfig")?;
    let fingerprint = kubeconfig_fingerprint(&kubeconfig);
    let slot = client_slot((context_name.to_string(), kind));
    let mut entry = slot.lock().await;
    if let Some(c) = entry.as_ref().filter(|c| c.usable(fingerprint)) {
        return Ok((c.client.clone(), c.server.clone()));
    }
    let (client, server) = build_client(kubeconfig, context_name, kind).await?;
    *entry = Some(CachedClient {
        client: client.clone(),
        server: server.clone(),
        fingerprint,
        runtime: runtime_watch(),
    });
    Ok((client, server))
}

#[cfg(not(target_arch = "wasm32"))]
/// A sender that reports closed once the current Tokio runtime shuts down. Dropping it ends the
/// task it watches with.
fn runtime_watch() -> tokio::sync::oneshot::Sender<()> {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = rx.await;
    });
    tx
}

#[cfg(not(target_arch = "wasm32"))]
async fn build_client(
    kubeconfig: kube::config::Kubeconfig,
    context_name: &str,
    kind: ClientKind,
) -> Result<(Client, String)> {
    let opts = KubeConfigOptions {
        context: Some(context_name.to_string()),
        ..Default::default()
    };
    let mut cfg = Config::from_custom_kubeconfig(kubeconfig, &opts)
        .await
        .with_context(|| format!("failed to load kubeconfig context `{context_name}`"))?;
    let server = cfg.cluster_url.to_string();
    let client = match kind {
        ClientKind::Request => {
            cfg.connect_timeout = Some(Duration::from_secs(6));
            cfg.read_timeout = Some(Duration::from_secs(12));
            cfg.write_timeout = Some(Duration::from_secs(12));
            Client::try_from(cfg).context("failed to initialize kube HTTP/2 client")?
        }
        ClientKind::Streaming => {
            cfg.connect_timeout = Some(Duration::from_secs(8));
            cfg.read_timeout = None;
            cfg.write_timeout = Some(Duration::from_secs(30));
            Client::try_from(cfg).context("failed to initialize streaming kube client")?
        }
    };
    Ok((client, server))
}

#[cfg(not(target_arch = "wasm32"))]
/// Stream a cluster snapshot in two progressive stages so the UI paints in ~200–350ms:
/// - Stage 1 (fast path): apiserver version + Nodes, Namespaces, Pods, Deployments, Services, Events
/// - Stage 2 (background fill): DaemonSets, StatefulSets, ReplicaSets, Jobs, CronJobs, Ingresses,
///   Endpoints, NetworkPolicies, ConfigMaps, Secrets/Helm, HPAs, Storage, RBAC, and CRDs.
pub async fn fetch_cluster_progressive(
    context_name: &str,
    is_demo: bool,
    tx: tokio::sync::mpsc::UnboundedSender<Result<ClusterSnapshot>>,
) {
    fetch_cluster_stages(context_name, is_demo, true, tx).await
}

#[cfg(not(target_arch = "wasm32"))]
/// A refresh. Here, on the machine with the kubeconfig, always both stages; the browser build's
/// version (`remote::web`) can ask for the first stage alone.
pub async fn fetch_cluster_refresh(
    context_name: &str,
    is_demo: bool,
    _full: bool,
    tx: tokio::sync::mpsc::UnboundedSender<Result<ClusterSnapshot>>,
) {
    fetch_cluster_stages(context_name, is_demo, true, tx).await
}

#[cfg(not(target_arch = "wasm32"))]
/// The whole row. Rows here are never slim (see `slim`), so this hands `row` back.
pub async fn fetch_full_row(_: &str, _: bool, row: ResourceRow) -> Result<ResourceRow> {
    Ok(row)
}

#[cfg(not(target_arch = "wasm32"))]
/// `fetch_cluster_progressive`, stopping after the first stage unless `full`.
pub(crate) async fn fetch_cluster_stages(
    context_name: &str,
    is_demo: bool,
    full: bool,
    tx: tokio::sync::mpsc::UnboundedSender<Result<ClusterSnapshot>>,
) {
    if is_demo {
        let _ = tx.send(Ok(demo::demo_snapshot()));
        return;
    }

    let t0 = Instant::now();
    let (client, api_server) = match connect_context(context_name).await {
        Ok(pair) => pair,
        Err(e) => {
            let _ = tx.send(Err(e));
            return;
        }
    };

    let version_info = match client
        .apiserver_version()
        .await
        .with_context(|| format!("cannot reach Kubernetes API at {api_server}"))
    {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(Err(e));
            return;
        }
    };
    let latency_ms = t0.elapsed().as_millis() as u64;
    let k8s_version = version_info.git_version;

    async fn list_all<K>(client: Client) -> kube::Result<kube::api::ObjectList<K>>
    where
        K: kube::Resource + Clone + std::fmt::Debug + serde::de::DeserializeOwned,
        <K as kube::Resource>::DynamicType: Default,
    {
        Api::<K>::all(client).list(&ListParams::default()).await
    }

    fn take_list<T: Clone>(
        warnings: &mut Vec<String>,
        label: &str,
        res: kube::Result<kube::api::ObjectList<T>>,
    ) -> Vec<T> {
        match res {
            Ok(list) => list.items,
            Err(e) => {
                warnings.push(format!("{label}: {e}"));
                Vec::new()
            }
        }
    }

    // ---- STAGE 1: Fast core cluster path + live metrics.k8s.io (~200-350ms) ----
    let (nodes_r, ns_r, pods_r, deploys_r, svcs_r, evts_r, pod_metrics, node_metrics) = tokio::join!(
        list_all::<Node>(client.clone()),
        list_all::<Namespace>(client.clone()),
        list_all::<Pod>(client.clone()),
        list_all::<Deployment>(client.clone()),
        list_all::<Service>(client.clone()),
        list_all::<Event>(client.clone()),
        fetch_pod_metrics(client.clone()),
        fetch_node_metrics(client.clone()),
    );

    let mut warnings = Vec::new();
    let nodes_items = take_list(&mut warnings, "Nodes", nodes_r);
    let ns_items = take_list(&mut warnings, "Namespaces", ns_r);
    let pods_items = take_list(&mut warnings, "Pods", pods_r);
    let deploys_items = take_list(&mut warnings, "Deployments", deploys_r);
    let svcs_items = take_list(&mut warnings, "Services", svcs_r);
    let evts_items = take_list(&mut warnings, "Events", evts_r);

    let mut cpu_cores = 0.0;
    let mut mem_gib = 0.0;
    let mut nodes_ready = 0;
    let mut node_caps: HashMap<String, (f64, f64, f64)> = HashMap::new();
    for n in &nodes_items {
        let n_name = n.metadata.name.clone().unwrap_or_default();
        if let Some(st) = &n.status {
            let alloc = st.allocatable.as_ref().or(st.capacity.as_ref());
            if let Some(a) = alloc {
                let nc = a.get("cpu").map(|q| parse_cpu_cores(&q.0)).unwrap_or(0.0);
                let nd = a
                    .get("ephemeral-storage")
                    .map(|q| parse_memory_gib(&q.0))
                    .unwrap_or(0.0);
                let nm = a.get("memory").map(|q| parse_memory_gib(&q.0)).unwrap_or(0.0);
                node_caps.insert(n_name, (nc, nd, nm));
            }
            if let Some(cap) = &st.capacity {
                if let Some(c) = cap.get("cpu") {
                    cpu_cores += parse_cpu_cores(&c.0);
                }
                if let Some(m) = cap.get("memory") {
                    mem_gib += parse_memory_gib(&m.0);
                }
            }
            if st
                .conditions
                .as_ref()
                .map(|cs| cs.iter().any(|c| c.type_ == "Ready" && c.status == "True"))
                .unwrap_or(false)
            {
                nodes_ready += 1;
            }
        }
    }

    let node_rows: Vec<ResourceRow> = nodes_items
        .iter()
        .map(|n| row_from_node(n, &node_metrics, &node_caps))
        .collect();
    let ns_rows: Vec<ResourceRow> = ns_items.iter().map(row_from_namespace).collect();
    let pod_rows: Vec<ResourceRow> = pods_items
        .iter()
        .map(|p| row_from_pod(p, &pod_metrics, &node_caps))
        .collect();
    let deploy_rows: Vec<ResourceRow> = deploys_items.iter().map(row_from_deployment).collect();
    let svc_rows: Vec<ResourceRow> = svcs_items.iter().map(row_from_service).collect();
    let mut evt_rows: Vec<ResourceRow> = evts_items.iter().map(row_from_event).collect();
    evt_rows.sort_by(|a, b| b.created_ts.cmp(&a.created_ts));

    let pods_running = pod_rows.iter().filter(|p| p.status == "Running").count();
    let pods_pending = pod_rows
        .iter()
        .filter(|p| p.status == "Pending" || p.status.contains("Init") || p.status.contains("Creating"))
        .count();
    let pods_succeeded = pod_rows
        .iter()
        .filter(|p| p.status == "Succeeded" || p.status == "Completed")
        .count();
    let pods_failed = pod_rows
        .len()
        .saturating_sub(pods_running + pods_pending + pods_succeeded);
    let deployments_ready = deploy_rows
        .iter()
        .filter(|d| d.replicas_ready.unwrap_or(0) >= d.replicas_desired.unwrap_or(0))
        .count();
    let warning_events = evt_rows.iter().filter(|e| e.status == "Warning").count();

    let mut namespaces: Vec<String> = ns_rows.iter().map(|n| n.name.clone()).collect();
    namespaces.sort();

    let mut resources = BTreeMap::new();
    resources.insert(ResourceKind::Nodes, node_rows);
    resources.insert(ResourceKind::Namespaces, ns_rows);
    resources.insert(ResourceKind::Pods, pod_rows);
    resources.insert(ResourceKind::Deployments, deploy_rows);
    resources.insert(ResourceKind::Services, svc_rows);
    resources.insert(ResourceKind::Events, evt_rows);

    let mut overview = ClusterOverview {
        context_name: context_name.to_string(),
        api_server,
        k8s_version,
        latency_ms,
        nodes_ready,
        nodes_total: resources[&ResourceKind::Nodes].len(),
        pods_running,
        pods_pending,
        pods_failed,
        pods_succeeded,
        pods_total: resources[&ResourceKind::Pods].len(),
        deployments_ready,
        deployments_total: resources[&ResourceKind::Deployments].len(),
        daemonsets_ready: 0,
        daemonsets_total: 0,
        statefulsets_ready: 0,
        statefulsets_total: 0,
        services_total: resources[&ResourceKind::Services].len(),
        ingresses_total: 0,
        helm_total: 0,
        crds_total: 0,
        namespaces_total: resources[&ResourceKind::Namespaces].len(),
        cpu_capacity_cores: cpu_cores,
        mem_capacity_gib: mem_gib,
        warning_events,
        is_demo: false,
    };

    let stage1 = ClusterSnapshot {
        overview: overview.clone(),
        namespaces: namespaces.clone(),
        resources: resources.clone(),
        fetched_at: Some(Utc::now()),
        warnings: warnings.clone(),
    };
    if tx.send(Ok(stage1)).is_err() || !full {
        return;
    }

    let node_names: Vec<String> = nodes_items
        .iter()
        .filter_map(|n| n.metadata.name.clone())
        .collect();

    // ---- STAGE 2: Secondary workloads, network, config, storage, RBAC, Helm, CRDs + kubelet disk/stats ----
    let (
        ds_r,
        sts_r,
        rs_r,
        jobs_r,
        cjobs_r,
        ings_r,
        eps_r,
        netpol_r,
        cms_r,
        secs_r,
        hpas_r,
        pvcs_r,
        pvs_r,
        scs_r,
        sas_r,
        roles_r,
        croles_r,
        rbs_r,
        crbs_r,
        crds_r,
        argo_r,
        kubelet_stats,
    ) = tokio::join!(
        list_all::<DaemonSet>(client.clone()),
        list_all::<StatefulSet>(client.clone()),
        list_all::<ReplicaSet>(client.clone()),
        list_all::<Job>(client.clone()),
        list_all::<CronJob>(client.clone()),
        list_all::<Ingress>(client.clone()),
        list_all::<Endpoints>(client.clone()),
        list_all::<NetworkPolicy>(client.clone()),
        list_all::<ConfigMap>(client.clone()),
        list_all::<Secret>(client.clone()),
        list_all::<HorizontalPodAutoscaler>(client.clone()),
        list_all::<PersistentVolumeClaim>(client.clone()),
        list_all::<PersistentVolume>(client.clone()),
        list_all::<StorageClass>(client.clone()),
        list_all::<ServiceAccount>(client.clone()),
        list_all::<Role>(client.clone()),
        list_all::<ClusterRole>(client.clone()),
        list_all::<RoleBinding>(client.clone()),
        list_all::<ClusterRoleBinding>(client.clone()),
        list_all::<CustomResourceDefinition>(client.clone()),
        list_argo_apps(client.clone()),
        fetch_kubelet_stats(client.clone(), node_names),
    );

    // Merge live kubelet /stats/summary disk (and CPU/Mem fallback) into Stage 1 metrics
    let (mut pod_metrics, mut node_metrics) = (pod_metrics, node_metrics);
    let (kl_pods, kl_nodes, kl_node_fs_cap) = kubelet_stats;
    for (k, (k_cpu, k_disk, k_mem)) in kl_pods {
        let entry = pod_metrics.entry(k).or_insert((0.0, 0.0, 0.0));
        if entry.0 <= 0.0 && k_cpu > 0.0 {
            entry.0 = k_cpu;
        }
        if k_disk > 0.0 {
            entry.1 = k_disk;
        }
        if entry.2 <= 0.0 && k_mem > 0.0 {
            entry.2 = k_mem;
        }
    }
    for (n_name, (k_cpu, k_disk, k_mem)) in kl_nodes {
        let entry = node_metrics.entry(n_name.clone()).or_insert((0.0, 0.0, 0.0));
        if entry.0 <= 0.0 && k_cpu > 0.0 {
            entry.0 = k_cpu;
        }
        if k_disk > 0.0 {
            entry.1 = k_disk;
        }
        if entry.2 <= 0.0 && k_mem > 0.0 {
            entry.2 = k_mem;
        }
    }
    for (n_name, fs_cap_gib) in kl_node_fs_cap {
        if let Some(cap) = node_caps.get_mut(&n_name) {
            if fs_cap_gib > 0.0 {
                cap.1 = fs_cap_gib;
            }
        }
    }
    // Recompute Nodes and Pods rows with full live CPU, Disk, and Memory usage
    resources.insert(
        ResourceKind::Nodes,
        nodes_items
            .iter()
            .map(|n| row_from_node(n, &node_metrics, &node_caps))
            .collect(),
    );
    resources.insert(
        ResourceKind::Pods,
        pods_items
            .iter()
            .map(|p| row_from_pod(p, &pod_metrics, &node_caps))
            .collect(),
    );

    let ds_items = take_list(&mut warnings, "DaemonSets", ds_r);
    let sts_items = take_list(&mut warnings, "StatefulSets", sts_r);
    let rs_items = take_list(&mut warnings, "ReplicaSets", rs_r);
    let jobs_items = take_list(&mut warnings, "Jobs", jobs_r);
    let cjobs_items = take_list(&mut warnings, "CronJobs", cjobs_r);
    let ings_items = take_list(&mut warnings, "Ingresses", ings_r);
    let eps_items = take_list(&mut warnings, "Endpoints", eps_r);
    let netpol_items = take_list(&mut warnings, "NetworkPolicies", netpol_r);
    let cms_items = take_list(&mut warnings, "ConfigMaps", cms_r);
    let secs_items = take_list(&mut warnings, "Secrets", secs_r);
    let hpas_items = take_list(&mut warnings, "HPAs", hpas_r);
    let pvcs_items = take_list(&mut warnings, "PVCs", pvcs_r);
    let pvs_items = take_list(&mut warnings, "PVs", pvs_r);
    let scs_items = take_list(&mut warnings, "StorageClasses", scs_r);
    let sas_items = take_list(&mut warnings, "ServiceAccounts", sas_r);
    let roles_items = take_list(&mut warnings, "Roles", roles_r);
    let croles_items = take_list(&mut warnings, "ClusterRoles", croles_r);
    let rbs_items = take_list(&mut warnings, "RoleBindings", rbs_r);
    let crbs_items = take_list(&mut warnings, "ClusterRoleBindings", crbs_r);
    let crds_items = take_list(&mut warnings, "CRDs", crds_r);
    // A 404 means Argo CD is not installed, which is not worth a warning.
    let argo_rows: Vec<ResourceRow> = match argo_r {
        Ok(items) => items.into_iter().map(argo::row_from_app).collect(),
        Err(kube::Error::Api(e)) if e.code == 404 => Vec::new(),
        Err(e) => {
            if crds_items
                .iter()
                .any(|c| c.metadata.name.as_deref() == Some(argo::APPLICATIONS_CRD))
            {
                warnings.push(format!("Argo CD Applications: {e}"));
            }
            Vec::new()
        }
    };

    let helm_rows = extract_helm_releases(&secs_items);
    let ds_rows: Vec<ResourceRow> = ds_items.iter().map(row_from_daemonset).collect();
    let sts_rows: Vec<ResourceRow> = sts_items.iter().map(row_from_statefulset).collect();
    let rs_rows: Vec<ResourceRow> = rs_items.iter().map(row_from_replicaset).collect();
    let job_rows: Vec<ResourceRow> = jobs_items.iter().map(row_from_job).collect();
    let cjob_rows: Vec<ResourceRow> = cjobs_items.iter().map(row_from_cronjob).collect();
    let ing_rows: Vec<ResourceRow> = ings_items.iter().map(row_from_ingress).collect();
    let ep_rows: Vec<ResourceRow> = eps_items.iter().map(row_from_endpoints).collect();
    let np_rows: Vec<ResourceRow> = netpol_items.iter().map(row_from_netpol).collect();
    let cm_rows: Vec<ResourceRow> = cms_items.iter().map(row_from_configmap).collect();
    let sec_rows: Vec<ResourceRow> = secs_items.iter().map(row_from_secret).collect();
    let hpa_rows: Vec<ResourceRow> = hpas_items.iter().map(row_from_hpa).collect();
    let pvc_rows: Vec<ResourceRow> = pvcs_items.iter().map(row_from_pvc).collect();
    let pv_rows: Vec<ResourceRow> = pvs_items.iter().map(row_from_pv).collect();
    let sc_rows: Vec<ResourceRow> = scs_items.iter().map(row_from_storageclass).collect();
    let sa_rows: Vec<ResourceRow> = sas_items.iter().map(row_from_sa).collect();
    let role_rows: Vec<ResourceRow> = roles_items.iter().map(row_from_role).collect();
    let crole_rows: Vec<ResourceRow> = croles_items.iter().map(row_from_clusterrole).collect();
    let rb_rows: Vec<ResourceRow> = rbs_items.iter().map(row_from_rolebinding).collect();
    let crb_rows: Vec<ResourceRow> = crbs_items.iter().map(row_from_clusterrolebinding).collect();
    let crd_rows: Vec<ResourceRow> = crds_items.iter().map(row_from_crd).collect();

    overview.daemonsets_ready = ds_rows.iter().filter(|d| d.status == "Ready").count();
    overview.daemonsets_total = ds_rows.len();
    overview.statefulsets_ready = sts_rows.iter().filter(|d| d.status == "Ready").count();
    overview.statefulsets_total = sts_rows.len();
    overview.ingresses_total = ing_rows.len();
    overview.helm_total = helm_rows.len();
    overview.crds_total = crd_rows.len();

    resources.insert(ResourceKind::DaemonSets, ds_rows);
    resources.insert(ResourceKind::StatefulSets, sts_rows);
    resources.insert(ResourceKind::ReplicaSets, rs_rows);
    resources.insert(ResourceKind::Jobs, job_rows);
    resources.insert(ResourceKind::CronJobs, cjob_rows);
    resources.insert(ResourceKind::Ingresses, ing_rows);
    resources.insert(ResourceKind::Endpoints, ep_rows);
    resources.insert(ResourceKind::NetworkPolicies, np_rows);
    resources.insert(ResourceKind::ConfigMaps, cm_rows);
    resources.insert(ResourceKind::Secrets, sec_rows);
    resources.insert(ResourceKind::Hpas, hpa_rows);
    resources.insert(ResourceKind::Pvcs, pvc_rows);
    resources.insert(ResourceKind::Pvs, pv_rows);
    resources.insert(ResourceKind::StorageClasses, sc_rows);
    resources.insert(ResourceKind::ServiceAccounts, sa_rows);
    resources.insert(ResourceKind::Roles, role_rows);
    resources.insert(ResourceKind::ClusterRoles, crole_rows);
    resources.insert(ResourceKind::RoleBindings, rb_rows);
    resources.insert(ResourceKind::ClusterRoleBindings, crb_rows);
    resources.insert(ResourceKind::HelmReleases, helm_rows);
    resources.insert(ResourceKind::Crds, crd_rows);
    resources.insert(ResourceKind::ArgoApps, argo_rows);

    let _ = tx.send(Ok(ClusterSnapshot {
        overview,
        namespaces,
        resources,
        fetched_at: Some(Utc::now()),
        warnings,
    }));
}

#[cfg(not(target_arch = "wasm32"))]
/// Fetch a complete cluster snapshot (used by CLI `--probe`).
pub async fn fetch_cluster_snapshot(context_name: &str, is_demo: bool) -> Result<ClusterSnapshot> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    fetch_cluster_progressive(context_name, is_demo, tx).await;
    let mut last = None;
    while let Some(item) = rx.recv().await {
        match item {
            Ok(snap) => last = Some(snap),
            Err(e) => return Err(e),
        }
    }
    last.context("no cluster snapshot produced")
}

#[cfg(not(target_arch = "wasm32"))]
/// Stream live container logs (or fetch tail) from a Pod.
pub async fn fetch_pod_logs_stream(
    context_name: &str,
    is_demo: bool,
    namespace: &str,
    pod_name: &str,
    container: Option<String>,
    tail_lines: i64,
    timestamps: bool,
    previous: bool,
    follow: bool,
    tx: tokio::sync::mpsc::UnboundedSender<String>,
) -> Result<()> {
    if is_demo {
        for line in demo::demo_logs_for_pod(pod_name) {
            let _ = tx.send(line);
        }
        return Ok(());
    }

    let (client, _) = connect_context(context_name).await?;
    let pods: Api<Pod> = Api::namespaced(client, namespace);
    let effective_follow = follow && !previous;
    let lp = LogParams {
        container,
        follow: effective_follow,
        previous,
        tail_lines: Some(tail_lines),
        timestamps,
        ..Default::default()
    };

    let map_log_err = |err: kube::Error| -> Result<()> {
        if let kube::Error::Api(api_err) = &err {
            if previous
                && api_err.code == 400
                && api_err
                    .message
                    .to_ascii_lowercase()
                    .contains("previous terminated container")
            {
                let _ = tx.send("No previous terminated logs available for this container.".into());
                return Ok(());
            }
            bail!("{}", api_err.message);
        }
        Err(err.into())
    };

    if effective_follow {
        let stream = match pods.log_stream(pod_name, &lp).await {
            Ok(s) => s,
            Err(e) => return map_log_err(e),
        };
        let mut lines = stream.lines();
        while let Some(line) = lines.next().await {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(format!("[stream ended: {e}]"));
                    break;
                }
            }
        }
    } else {
        let text = match pods.logs(pod_name, &lp).await {
            Ok(t) => t,
            Err(e) => return map_log_err(e),
        };
        for line in text.lines() {
            if tx.send(line.to_string()).is_err() {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Execute a command directly inside a Pod container via native Kubernetes WebSocket exec.
pub async fn exec_pod_command(
    context_name: &str,
    is_demo: bool,
    namespace: &str,
    pod_name: &str,
    container: Option<String>,
    command: &str,
) -> Result<String> {
    if is_demo {
        return Ok(format!(
            "$ {command}\n[qubit-demo] uid=1000(app) gid=1000(app) pod={pod_name} ns={namespace}\nLinux {pod_name} 6.6.48-eks arm64 GNU/Linux\n"
        ));
    }

    let (client, _) = connect_context(context_name).await?;
    let pods: Api<Pod> = Api::namespaced(client, namespace);
    let mut ap = AttachParams::default().stdout(true).stderr(true).stdin(false);
    if let Some(c) = container {
        ap = ap.container(c);
    }

    let mut attached = pods
        .exec(pod_name, vec!["/bin/sh", "-c", command], &ap)
        .await
        .with_context(|| format!("exec failed in {namespace}/{pod_name}"))?;

    let mut out = String::new();
    if let Some(mut stdout) = attached.stdout() {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf).await;
        out.push_str(&String::from_utf8_lossy(&buf));
    }
    if let Some(mut stderr) = attached.stderr() {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        let err_str = String::from_utf8_lossy(&buf);
        if !err_str.is_empty() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&err_str);
        }
    }
    let _ = attached.join().await;
    if out.is_empty() {
        out = "(no output)".into();
    }
    Ok(out)
}

/// Events streamed back from a persistent interactive pod exec PTY session.
#[derive(Debug, Clone)]
pub enum ExecSessionEvent {
    /// Interactive shell WebSocket is open and ready for input.
    Connected,
    /// Raw VT/ANSI bytes emitted by the remote container PTY.
    Output(Vec<u8>),
    /// Session ended (gracefully with `None`, or with an error message).
    Closed(Option<String>),
}

/// Live handle for a persistent interactive Kubernetes TTY exec session.
/// Dropping this handle cleanly closes the stdin/resize channels and tears down
/// the remote WebSocket exec stream so no orphaned shells linger.
#[derive(Debug)]
pub struct ExecSessionHandle {
    stdin_tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    resize_tx: tokio::sync::mpsc::UnboundedSender<(u16, u16)>,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl ExecSessionHandle {
    /// Wraps the channels of a session driven elsewhere (attach, node shell in `actions.rs`).
    pub(crate) fn from_channels(
        stdin_tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
        resize_tx: tokio::sync::mpsc::UnboundedSender<(u16, u16)>,
        shutdown_tx: tokio::sync::oneshot::Sender<()>,
    ) -> Self {
        Self { stdin_tx, resize_tx, shutdown_tx: Some(shutdown_tx) }
    }

    /// Write raw keyboard / paste / terminal-response bytes to the remote PTY stdin.
    pub fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.stdin_tx.send(bytes);
        }
    }

    /// Notify the remote container PTY of a terminal resize (`cols`, `rows`).
    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.resize_tx.send((cols.max(2), rows.max(2)));
    }

    /// Explicitly tear down the remote session.
    pub fn close(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for ExecSessionHandle {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Spawn a persistent interactive PTY shell inside a Pod container over Kubernetes WebSocket exec.
/// Returns a handle for sending stdin/resize events and an unbounded receiver for PTY output.
pub fn spawn_pod_exec_session(
    context_name: String,
    is_demo: bool,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    initial_cols: u16,
    initial_rows: u16,
) -> (
    ExecSessionHandle,
    tokio::sync::mpsc::UnboundedReceiver<ExecSessionEvent>,
) {
    let (stdin_tx, stdin_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (resize_tx, resize_rx) = tokio::sync::mpsc::unbounded_channel::<(u16, u16)>();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel::<ExecSessionEvent>();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    if is_demo {
        let banner = format!(
            "\x1b[38;2;142;142;148mConnected to demo container {namespace}/{pod_name} (Ghostty VT)\r\nType 'help', 'ls', 'cd /tmp', or press Tab to autocomplete.\x1b[0m\r\n\x1b[38;2;56;199;147mapp@{pod_name}\x1b[0m:\x1b[38;2;125;155;255m/app\x1b[0m$ "
        );
        let _ = event_tx.send(ExecSessionEvent::Connected);
        let _ = event_tx.send(ExecSessionEvent::Output(banner.into_bytes()));
    }

    tokio::spawn(async move {
        if is_demo {
            run_demo_pty_session(pod_name, namespace, stdin_rx, shutdown_rx, event_tx).await;
            return;
        }
        run_live_pty_session(
            context_name,
            namespace,
            pod_name,
            container,
            initial_cols,
            initial_rows,
            stdin_rx,
            resize_rx,
            shutdown_rx,
            event_tx,
        )
        .await;
    });

    (
        ExecSessionHandle {
            stdin_tx,
            resize_tx,
            shutdown_tx: Some(shutdown_tx),
        },
        event_rx,
    )
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
async fn run_live_pty_session(
    context_name: String,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    initial_cols: u16,
    initial_rows: u16,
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
    let mut ap = AttachParams::interactive_tty();
    if let Some(c) = container {
        ap = ap.container(c);
    }

    let bootstrap_cmd = vec![
        "/bin/sh",
        "-c",
        "export TERM=xterm-256color; if command -v bash >/dev/null 2>&1; then exec bash -i; elif command -v ash >/dev/null 2>&1; then exec ash -i; else exec sh -i; fi",
    ];

    let mut attached = match pods.exec(&pod_name, bootstrap_cmd, &ap).await {
        Ok(a) => a,
        Err(e) => {
            let msg = match &e {
                kube::Error::Api(api_err) => format!("{} ({})", api_err.message, api_err.code),
                _ => e.to_string(),
            };
            let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!(
                "exec failed in {namespace}/{pod_name}: {msg}"
            ))));
            return;
        }
    };

    let Some(mut pty_in) = attached.stdin() else {
        let _ = event_tx.send(ExecSessionEvent::Closed(Some(
            "remote exec did not provide a stdin stream".into(),
        )));
        return;
    };
    let Some(mut pty_out) = attached.stdout() else {
        let _ = event_tx.send(ExecSessionEvent::Closed(Some(
            "remote exec did not provide a stdout stream".into(),
        )));
        return;
    };
    let mut size_tx = attached.terminal_size();

    if let Some(ref mut tx) = size_tx {
        let _ = tx
            .send(TerminalSize {
                width: initial_cols.max(2),
                height: initial_rows.max(2),
            })
            .await;
    }

    let _ = event_tx.send(ExecSessionEvent::Connected);

    let mut read_buf = [0u8; 8192];
    loop {
        tokio::select! {
            _ = &mut shutdown_rx => {
                // Gracefully ask the shell to exit and close the WebSocket.
                let _ = pty_in.shutdown().await;
                break;
            }
            read_res = pty_out.read(&mut read_buf) => {
                match read_res {
                    Ok(0) => {
                        let _ = event_tx.send(ExecSessionEvent::Closed(None));
                        break;
                    }
                    Ok(n) => {
                        if event_tx.send(ExecSessionEvent::Output(read_buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!("stream read error: {e}"))));
                        break;
                    }
                }
            }
            maybe_in = stdin_rx.recv() => {
                match maybe_in {
                    Some(bytes) => {
                        if let Err(e) = pty_in.write_all(&bytes).await {
                            let _ = event_tx.send(ExecSessionEvent::Closed(Some(format!("stream write error: {e}"))));
                            break;
                        }
                        let _ = pty_in.flush().await;
                    }
                    None => {
                        let _ = pty_in.shutdown().await;
                        break;
                    }
                }
            }
            maybe_sz = resize_rx.recv() => {
                if let Some((width, height)) = maybe_sz {
                    if let Some(ref mut tx) = size_tx {
                        let _ = tx.send(TerminalSize { width, height }).await;
                    }
                }
            }
        }
    }

    drop(pty_in);
    drop(pty_out);
    drop(size_tx);
    let _ = tokio::time::timeout(Duration::from_millis(500), attached.join()).await;
}

#[cfg(not(target_arch = "wasm32"))]
/// Interactive in-memory demo PTY with persistent cwd, command history, and Tab completion.
async fn run_demo_pty_session(
    pod_name: String,
    namespace: String,
    mut stdin_rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    mut shutdown_rx: tokio::sync::oneshot::Receiver<()>,
    event_tx: tokio::sync::mpsc::UnboundedSender<ExecSessionEvent>,
) {
    let mut cwd = "/app".to_string();
    let mut line = String::new();
    let mut history: Vec<String> = Vec::new();
    let mut hist_idx: Option<usize> = None;

    let prompt = |cwd: &str| -> Vec<u8> {
        format!("\x1b[38;2;56;199;147mapp@{pod_name}\x1b[0m:\x1b[38;2;125;155;255m{cwd}\x1b[0m$ ")
            .into_bytes()
    };

    let cmds = [
        "ls", "cd", "pwd", "cat", "env", "ps", "uname", "whoami", "clear", "help", "exit",
    ];
    let files_app = ["config.yaml", "server.log", "metrics.json", "bin/"];

    loop {
        tokio::select! {
            _ = &mut shutdown_rx => break,
            maybe = stdin_rx.recv() => {
                let Some(bytes) = maybe else { break; };
                if bytes == b"\x1b[A" {
                    // Up arrow history
                    if !history.is_empty() {
                        let next = match hist_idx {
                            None => history.len() - 1,
                            Some(i) => i.saturating_sub(1),
                        };
                        hist_idx = Some(next);
                        let erase = "\x08 \x08".repeat(line.chars().count());
                        line = history[next].clone();
                        let mut out = erase.into_bytes();
                        out.extend_from_slice(line.as_bytes());
                        let _ = event_tx.send(ExecSessionEvent::Output(out));
                    }
                    continue;
                }
                if bytes == b"\x1b[B" {
                    // Down arrow history
                    if let Some(i) = hist_idx {
                        let erase = "\x08 \x08".repeat(line.chars().count());
                        let mut out = erase.into_bytes();
                        if i + 1 < history.len() {
                            hist_idx = Some(i + 1);
                            line = history[i + 1].clone();
                            out.extend_from_slice(line.as_bytes());
                        } else {
                            hist_idx = None;
                            line.clear();
                        }
                        let _ = event_tx.send(ExecSessionEvent::Output(out));
                    }
                    continue;
                }
                for &b in &bytes {
                    match b {
                        0x03 => {
                            // Ctrl+C
                            line.clear();
                            hist_idx = None;
                            let mut out = b"^C\r\n".to_vec();
                            out.extend_from_slice(&prompt(&cwd));
                            let _ = event_tx.send(ExecSessionEvent::Output(out));
                        }
                        0x04 => {
                            // Ctrl+D
                            if line.is_empty() {
                                let _ = event_tx.send(ExecSessionEvent::Output(b"exit\r\n".to_vec()));
                                let _ = event_tx.send(ExecSessionEvent::Closed(None));
                                return;
                            }
                        }
                        0x0c => {
                            // Ctrl+L
                            let mut out = b"\x1b[2J\x1b[H".to_vec();
                            out.extend_from_slice(&prompt(&cwd));
                            out.extend_from_slice(line.as_bytes());
                            let _ = event_tx.send(ExecSessionEvent::Output(out));
                        }
                        0x09 => {
                            // Tab completion
                            let parts: Vec<&str> = line.split_whitespace().collect();
                            let trailing_space = line.ends_with(' ');
                            let prefix = if trailing_space { "" } else { parts.last().copied().unwrap_or("") };
                            let candidates: Vec<&str> = if parts.is_empty() || (parts.len() == 1 && !trailing_space) {
                                cmds.iter().copied().filter(|c| c.starts_with(prefix)).collect()
                            } else {
                                files_app.iter().copied().filter(|f| f.starts_with(prefix)).collect()
                            };
                            if candidates.len() == 1 {
                                let suffix = &candidates[0][prefix.len()..];
                                line.push_str(suffix);
                                if !suffix.ends_with('/') {
                                    line.push(' ');
                                    let _ = event_tx.send(ExecSessionEvent::Output(format!("{suffix} ").into_bytes()));
                                } else {
                                    let _ = event_tx.send(ExecSessionEvent::Output(suffix.as_bytes().to_vec()));
                                }
                            } else if candidates.len() > 1 {
                                let mut out = format!("\r\n{}\r\n", candidates.join("  ")).into_bytes();
                                out.extend_from_slice(&prompt(&cwd));
                                out.extend_from_slice(line.as_bytes());
                                let _ = event_tx.send(ExecSessionEvent::Output(out));
                            }
                        }
                        0x7f | 0x08 => {
                            if line.pop().is_some() {
                                let _ = event_tx.send(ExecSessionEvent::Output(b"\x08 \x08".to_vec()));
                            }
                        }
                        b'\r' | b'\n' => {
                            let cmd = line.trim().to_string();
                            line.clear();
                            hist_idx = None;
                            let _ = event_tx.send(ExecSessionEvent::Output(b"\r\n".to_vec()));
                            if !cmd.is_empty() {
                                history.push(cmd.clone());
                            }
                            let mut parts = cmd.split_whitespace();
                            match parts.next() {
                                None => {}
                                Some("exit") => {
                                    let _ = event_tx.send(ExecSessionEvent::Closed(None));
                                    return;
                                }
                                Some("clear") => {
                                    let _ = event_tx.send(ExecSessionEvent::Output(b"\x1b[2J\x1b[H".to_vec()));
                                }
                                Some("pwd") => {
                                    let _ = event_tx.send(ExecSessionEvent::Output(format!("{cwd}\r\n").into_bytes()));
                                }
                                Some("whoami") => {
                                    let _ = event_tx.send(ExecSessionEvent::Output(b"app\r\n".to_vec()));
                                }
                                Some("uname") => {
                                    let _ = event_tx.send(ExecSessionEvent::Output(
                                        format!("Linux {pod_name} 6.6.48-eks arm64 GNU/Linux\r\n").into_bytes(),
                                    ));
                                }
                                Some("cd") => {
                                    let target = parts.next().unwrap_or("/app");
                                    cwd = if target.starts_with('/') {
                                        target.to_string()
                                    } else if target == ".." {
                                        "/".to_string()
                                    } else if cwd == "/" {
                                        format!("/{target}")
                                    } else {
                                        format!("{cwd}/{target}")
                                    };
                                }
                                Some("ls") => {
                                    let listing = if cwd == "/app" {
                                        "\x1b[38;2;125;155;255mbin/\x1b[0m  config.yaml  metrics.json  server.log\r\n"
                                    } else {
                                        "hosts  resolv.conf  tmp.sock\r\n"
                                    };
                                    let _ = event_tx.send(ExecSessionEvent::Output(listing.as_bytes().to_vec()));
                                }
                                Some("cat") => {
                                    let f = parts.next().unwrap_or("");
                                    let text = match f {
                                        "config.yaml" => "server:\r\n  port: 8080\r\n  metrics: true\r\n",
                                        "metrics.json" => "{\"status\":\"ok\",\"rps\":1420,\"p99_ms\":14.2}\r\n",
                                        _ => "demo: sample container file contents\r\n",
                                    };
                                    let _ = event_tx.send(ExecSessionEvent::Output(text.as_bytes().to_vec()));
                                }
                                Some("env") => {
                                    let out = format!(
                                        "POD_NAME={pod_name}\r\nPOD_NAMESPACE={namespace}\r\nTERM=xterm-256color\r\nPWD={cwd}\r\n"
                                    );
                                    let _ = event_tx.send(ExecSessionEvent::Output(out.into_bytes()));
                                }
                                Some("ps") => {
                                    let out = "PID   USER     TIME  COMMAND\r\n  1   app      0:14  /app/bin/server --port=8080\r\n 42   app      0:00  /bin/bash -i\r\n";
                                    let _ = event_tx.send(ExecSessionEvent::Output(out.as_bytes().to_vec()));
                                }
                                Some("help") => {
                                    let out = "Built-in demo commands: ls, cd, pwd, cat, env, ps, uname, whoami, clear, exit\r\nTry Tab completion, Up/Down history, Ctrl+C, Ctrl+L.\r\n";
                                    let _ = event_tx.send(ExecSessionEvent::Output(out.as_bytes().to_vec()));
                                }
                                Some(other) => {
                                    let out = format!("bash: {other}: command not found (demo shell)\r\n");
                                    let _ = event_tx.send(ExecSessionEvent::Output(out.into_bytes()));
                                }
                            }
                            let _ = event_tx.send(ExecSessionEvent::Output(prompt(&cwd)));
                        }
                        c if (0x20..=0x7e).contains(&c) => {
                            line.push(c as char);
                            let _ = event_tx.send(ExecSessionEvent::Output(vec![c]));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Scale a Deployment or StatefulSet to `replicas`.
pub async fn scale_workload(
    context_name: &str,
    is_demo: bool,
    kind: ResourceKind,
    namespace: &str,
    name: &str,
    replicas: i32,
) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    let patch = Patch::Merge(json!({ "spec": { "replicas": replicas.max(0) } }));
    let pp = PatchParams::apply("qubit-ide");
    match kind {
        ResourceKind::Deployments => {
            Api::<Deployment>::namespaced(client, namespace)
                .patch(name, &pp, &patch)
                .await?;
        }
        ResourceKind::StatefulSets => {
            Api::<StatefulSet>::namespaced(client, namespace)
                .patch(name, &pp, &patch)
                .await?;
        }
        _ => bail!("scaling is only supported for Deployments and StatefulSets"),
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Trigger a Kubernetes rolling restart (`kubectl rollout restart`) by patching `restartedAt`.
pub async fn rollout_restart(
    context_name: &str,
    is_demo: bool,
    kind: ResourceKind,
    namespace: &str,
    name: &str,
) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    let ts = Utc::now().to_rfc3339();
    let patch = Patch::Merge(json!({
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "kubectl.kubernetes.io/restartedAt": ts
                    }
                }
            }
        }
    }));
    let pp = PatchParams::apply("qubit-ide");
    match kind {
        ResourceKind::Deployments => {
            Api::<Deployment>::namespaced(client, namespace)
                .patch(name, &pp, &patch)
                .await?;
        }
        ResourceKind::StatefulSets => {
            Api::<StatefulSet>::namespaced(client, namespace)
                .patch(name, &pp, &patch)
                .await?;
        }
        ResourceKind::DaemonSets => {
            Api::<DaemonSet>::namespaced(client, namespace)
                .patch(name, &pp, &patch)
                .await?;
        }
        _ => bail!("rollout restart is only supported for Deployments, StatefulSets, and DaemonSets"),
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Delete a Kubernetes resource by kind/namespace/name.
pub async fn delete_resource(
    context_name: &str,
    is_demo: bool,
    kind: ResourceKind,
    namespace: Option<&str>,
    name: &str,
) -> Result<()> {
    if is_demo {
        return Ok(());
    }
    let (client, _) = connect_context(context_name).await?;
    let dp = DeleteParams::default();
    let ns = namespace.unwrap_or("default");
    match kind {
        ResourceKind::Pods => {
            Api::<Pod>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::Deployments => {
            Api::<Deployment>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::DaemonSets => {
            Api::<DaemonSet>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::StatefulSets => {
            Api::<StatefulSet>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::ReplicaSets => {
            Api::<ReplicaSet>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::Jobs => {
            Api::<Job>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::CronJobs => {
            Api::<CronJob>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::Services => {
            Api::<Service>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::Ingresses => {
            Api::<Ingress>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::ConfigMaps => {
            Api::<ConfigMap>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::Secrets => {
            Api::<Secret>::namespaced(client, ns).delete(name, &dp).await?;
        }
        ResourceKind::Pvcs => {
            Api::<PersistentVolumeClaim>::namespaced(client, ns)
                .delete(name, &dp)
                .await?;
        }
        _ => bail!("deletion not enabled for {}", kind.label()),
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Lists Argo CD Applications in every namespace as raw JSON.
async fn list_argo_apps(client: Client) -> kube::Result<Vec<serde_json::Value>> {
    let ar = ApiResource {
        group: "argoproj.io".into(),
        version: "v1alpha1".into(),
        api_version: "argoproj.io/v1alpha1".into(),
        kind: "Application".into(),
        plural: "applications".into(),
    };
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    let list = api.list(&ListParams::default()).await?;
    Ok(list
        .items
        .into_iter()
        .filter_map(|obj| serde_json::to_value(&obj).ok())
        .collect())
}

#[cfg(not(target_arch = "wasm32"))]
/// List live instances of any CustomResourceDefinition dynamically via `Api<DynamicObject>`.
pub async fn list_crd_instances(
    context_name: &str,
    is_demo: bool,
    meta: &CrdMeta,
) -> Result<Vec<(String, Option<String>, String, serde_json::Value)>> {
    if is_demo {
        return Ok(vec![
            (
                format!("primary-{}", meta.kind.to_ascii_lowercase()),
                if meta.namespaced { Some("production".into()) } else { None },
                "14d".into(),
                json!({ "apiVersion": format!("{}/{}", meta.group, meta.version), "kind": meta.kind, "metadata": { "name": format!("primary-{}", meta.kind.to_ascii_lowercase()) } }),
            ),
        ]);
    }

    let (client, _) = connect_context(context_name).await?;
    let ar = ApiResource {
        group: meta.group.clone(),
        version: meta.version.clone(),
        api_version: if meta.group.is_empty() {
            meta.version.clone()
        } else {
            format!("{}/{}", meta.group, meta.version)
        },
        kind: meta.kind.clone(),
        plural: meta.plural.clone(),
    };
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    let list = api.list(&ListParams::default()).await?;
    let out = list
        .items
        .into_iter()
        .map(|obj| {
            let name = obj.metadata.name.clone().unwrap_or_else(|| "unnamed".into());
            let ns = obj.metadata.namespace.clone();
            let (age, _) = format_age(obj.metadata.creation_timestamp.as_ref().map(|t| t.0));
            let val = serde_json::to_value(&obj).unwrap_or(serde_json::Value::Null);
            (name, ns, age, val)
        })
        .collect();
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
/// Fetch live pod CPU, Disk (ephemeral-storage), and Memory usage from `metrics.k8s.io/v1beta1`.
/// Returns an empty map gracefully when `metrics-server` is not installed in the cluster.
async fn fetch_pod_metrics(client: Client) -> HashMap<(String, String), (f64, f64, f64)> {
    let ar = ApiResource {
        group: "metrics.k8s.io".into(),
        version: "v1beta1".into(),
        api_version: "metrics.k8s.io/v1beta1".into(),
        kind: "PodMetrics".into(),
        plural: "pods".into(),
    };
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    let Ok(list) = api.list(&ListParams::default()).await else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for item in list.items {
        let ns = item.metadata.namespace.unwrap_or_else(|| "default".into());
        let name = item.metadata.name.unwrap_or_default();
        let mut cpu = 0.0;
        let mut disk = 0.0;
        let mut mem = 0.0;
        if let Some(ctrs) = item.data.get("containers").and_then(|v| v.as_array()) {
            for c in ctrs {
                if let Some(u) = c.get("usage").and_then(|v| v.as_object()) {
                    if let Some(s) = u.get("cpu").and_then(|v| v.as_str()) {
                        cpu += parse_cpu_cores(s);
                    }
                    if let Some(s) = u
                        .get("ephemeral-storage")
                        .or_else(|| u.get("storage"))
                        .and_then(|v| v.as_str())
                    {
                        disk += parse_memory_gib(s);
                    }
                    if let Some(s) = u.get("memory").and_then(|v| v.as_str()) {
                        mem += parse_memory_gib(s);
                    }
                }
            }
        }
        out.insert((ns, name), (cpu, disk, mem));
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
/// Fetch live node CPU, Disk, and Memory usage from `metrics.k8s.io/v1beta1`.
async fn fetch_node_metrics(client: Client) -> HashMap<String, (f64, f64, f64)> {
    let ar = ApiResource {
        group: "metrics.k8s.io".into(),
        version: "v1beta1".into(),
        api_version: "metrics.k8s.io/v1beta1".into(),
        kind: "NodeMetrics".into(),
        plural: "nodes".into(),
    };
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    let Ok(list) = api.list(&ListParams::default()).await else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for item in list.items {
        let name = item.metadata.name.unwrap_or_default();
        if let Some(u) = item.data.get("usage").and_then(|v| v.as_object()) {
            let cpu = u
                .get("cpu")
                .and_then(|v| v.as_str())
                .map(parse_cpu_cores)
                .unwrap_or(0.0);
            let disk = u
                .get("ephemeral-storage")
                .or_else(|| u.get("storage"))
                .and_then(|v| v.as_str())
                .map(parse_memory_gib)
                .unwrap_or(0.0);
            let mem = u
                .get("memory")
                .and_then(|v| v.as_str())
                .map(parse_memory_gib)
                .unwrap_or(0.0);
            out.insert(name, (cpu, disk, mem));
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
/// Fetch live per-node and per-pod Disk (ephemeral-storage), CPU, and Memory stats via
/// kubelet `/api/v1/nodes/{node}/proxy/stats/summary` in parallel with a tight timeout.
/// Silently skips nodes when RBAC forbids `nodes/proxy`.
async fn fetch_kubelet_stats(
    client: Client,
    node_names: Vec<String>,
) -> (
    HashMap<(String, String), (f64, f64, f64)>,
    HashMap<String, (f64, f64, f64)>,
    HashMap<String, f64>,
) {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let futs = node_names.into_iter().take(16).map(|node_name| {
        let client = client.clone();
        async move {
            let path = format!("/api/v1/nodes/{node_name}/proxy/stats/summary");
            let Ok(req) = http::Request::get(path).body(Vec::new()) else {
                return None;
            };
            let res = tokio::time::timeout(
                Duration::from_secs(3),
                client.request::<serde_json::Value>(req),
            )
            .await
            .ok()?
            .ok()?;
            Some((node_name, res))
        }
    });

    let results = futures::future::join_all(futs).await;
    let mut pod_out = HashMap::new();
    let mut node_out = HashMap::new();
    let mut node_fs_cap = HashMap::new();

    for item in results.into_iter().flatten() {
        let (node_name, val) = item;
        if let Some(n) = val.get("node") {
            let cpu = n
                .pointer("/cpu/usageNanoCores")
                .and_then(|v| v.as_f64())
                .map(|nc| nc / 1_000_000_000.0)
                .unwrap_or(0.0);
            let mem = n
                .pointer("/memory/workingSetBytes")
                .and_then(|v| v.as_f64())
                .map(|b| b / GIB)
                .unwrap_or(0.0);
            let disk_used = n
                .pointer("/fs/usedBytes")
                .and_then(|v| v.as_f64())
                .map(|b| b / GIB)
                .unwrap_or(0.0);
            let disk_cap = n
                .pointer("/fs/capacityBytes")
                .and_then(|v| v.as_f64())
                .map(|b| b / GIB)
                .unwrap_or(0.0);
            node_out.insert(node_name.clone(), (cpu, disk_used, mem));
            if disk_cap > 0.0 {
                node_fs_cap.insert(node_name, disk_cap);
            }
        }
        if let Some(pods) = val.get("pods").and_then(|v| v.as_array()) {
            for p in pods {
                let ns = p
                    .pointer("/podRef/namespace")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                let name = p
                    .pointer("/podRef/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let cpu = p
                    .pointer("/cpu/usageNanoCores")
                    .and_then(|v| v.as_f64())
                    .map(|nc| nc / 1_000_000_000.0)
                    .unwrap_or(0.0);
                let mem = p
                    .pointer("/memory/workingSetBytes")
                    .and_then(|v| v.as_f64())
                    .map(|b| b / GIB)
                    .unwrap_or(0.0);
                let disk = p
                    .pointer("/ephemeral-storage/usedBytes")
                    .and_then(|v| v.as_f64())
                    .map(|b| b / GIB)
                    .unwrap_or(0.0);
                pod_out.insert((ns, name), (cpu, disk, mem));
            }
        }
    }

    (pod_out, node_out, node_fs_cap)
}

// ---------- Resource Row Converters ----------

#[cfg(not(target_arch = "wasm32"))]
fn map_to_vec(m: &Option<BTreeMap<String, String>>) -> Vec<(String, String)> {
    m.as_ref()
        .map(|map| map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn meta_uid(m: &kube::api::ObjectMeta, prefix: &str) -> String {
    m.uid.clone().unwrap_or_else(|| {
        format!(
            "{prefix}-{}-{}",
            m.namespace.as_deref().unwrap_or("_"),
            m.name.as_deref().unwrap_or("_")
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn meta_age(m: &kube::api::ObjectMeta) -> (String, i64) {
    format_age(m.creation_timestamp.as_ref().map(|t| t.0))
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_node(
    n: &Node,
    node_metrics: &HashMap<String, (f64, f64, f64)>,
    node_caps: &HashMap<String, (f64, f64, f64)>,
) -> ResourceRow {
    let name = n.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&n.metadata);
    let labels = map_to_vec(&n.metadata.labels);
    let mut roles: Vec<String> = labels
        .iter()
        .filter_map(|(k, _)| k.strip_prefix("node-role.kubernetes.io/").map(String::from))
        .collect();
    if roles.is_empty() {
        roles.push("worker".into());
    }
    let st = n.status.as_ref();
    let ver = st
        .and_then(|s| s.node_info.as_ref())
        .map(|i| i.kubelet_version.clone())
        .unwrap_or_else(|| "—".into());
    let cpu = st
        .and_then(|s| s.capacity.as_ref())
        .and_then(|c| c.get("cpu"))
        .map(|q| format!("{} vCPU", q.0))
        .unwrap_or_else(|| "—".into());
    let mem = st
        .and_then(|s| s.capacity.as_ref())
        .and_then(|c| c.get("memory"))
        .map(|q| format!("{:.0} GiB", parse_memory_gib(&q.0)))
        .unwrap_or_else(|| "—".into());
    let cap_cpu = st
        .and_then(|s| s.allocatable.as_ref().or(s.capacity.as_ref()))
        .and_then(|c| c.get("cpu"))
        .map(|q| parse_cpu_cores(&q.0))
        .unwrap_or(0.0);
    let cap_mem = st
        .and_then(|s| s.allocatable.as_ref().or(s.capacity.as_ref()))
        .and_then(|c| c.get("memory"))
        .map(|q| parse_memory_gib(&q.0))
        .unwrap_or(0.0);
    let cap_disk = node_caps
        .get(&name)
        .map(|c| c.1)
        .filter(|&d| d > 0.0)
        .unwrap_or_else(|| {
            st.and_then(|s| s.capacity.as_ref())
                .and_then(|c| c.get("ephemeral-storage"))
                .map(|q| parse_memory_gib(&q.0))
                .unwrap_or(0.0)
        });

    let (u_cpu, u_disk, u_mem) = node_metrics.get(&name).copied().unwrap_or((0.0, 0.0, 0.0));
    let cpu_pct = if cap_cpu > 0.0 {
        ((u_cpu / cap_cpu) * 100.0).clamp(0.0, 100.0) as f32
    } else {
        0.0
    };
    let mem_pct = if cap_mem > 0.0 {
        ((u_mem / cap_mem) * 100.0).clamp(0.0, 100.0) as f32
    } else {
        0.0
    };
    let disk_pct = if cap_disk > 0.0 && u_disk > 0.0 {
        ((u_disk / cap_disk) * 100.0).clamp(0.0, 100.0) as f32
    } else {
        0.0
    };
    let usage = ResourceUsage {
        cpu_pct,
        disk_pct,
        mem_pct,
        cpu_cores: u_cpu as f32,
        disk_gib: u_disk as f32,
        mem_gib: u_mem as f32,
    };
    let usage_text = format!("{:.0}% / {:.0}% / {:.0}%", cpu_pct, disk_pct, mem_pct);

    let conditions: Vec<ConditionSummary> = st
        .and_then(|s| s.conditions.as_ref())
        .map(|cs| {
            cs.iter()
                .map(|c| ConditionSummary {
                    type_: c.type_.clone(),
                    status: c.status.clone(),
                    reason: c.reason.clone().unwrap_or_default(),
                    message: c.message.clone().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let ready = conditions
        .iter()
        .any(|c| c.type_ == "Ready" && c.status == "True");
    let status = if ready { "Ready" } else { "NotReady" }.to_string();

    ResourceRow {
        uid: meta_uid(&n.metadata, "node"),
        kind: ResourceKind::Nodes,
        name,
        namespace: None,
        status: status.clone(),
        subtitle: ver.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![roles.join(","), ver, cpu, mem, usage_text, status, age],
        usage: Some(usage),
        labels,
        annotations: map_to_vec(&n.metadata.annotations),
        containers: vec![],
        conditions,
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(n).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_namespace(n: &Namespace) -> ResourceRow {
    let name = n.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&n.metadata);
    let status = n
        .status
        .as_ref()
        .and_then(|s| s.phase.clone())
        .unwrap_or_else(|| "Active".into());
    let labels = map_to_vec(&n.metadata.labels);
    let label_preview = labels
        .iter()
        .take(2)
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ");

    ResourceRow {
        uid: meta_uid(&n.metadata, "ns"),
        kind: ResourceKind::Namespaces,
        name,
        namespace: None,
        status: status.clone(),
        subtitle: label_preview.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![status, if label_preview.is_empty() { "—".into() } else { label_preview }, age],
        usage: None,
        labels,
        annotations: map_to_vec(&n.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(n).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_pod(
    p: &Pod,
    pod_metrics: &HashMap<(String, String), (f64, f64, f64)>,
    node_caps: &HashMap<String, (f64, f64, f64)>,
) -> ResourceRow {
    let name = p.metadata.name.clone().unwrap_or_default();
    let ns = p.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&p.metadata);
    let spec = p.spec.as_ref();
    let st = p.status.as_ref();

    let total_c = spec.map(|s| s.containers.len()).unwrap_or(0);
    let c_statuses = st.and_then(|s| s.container_statuses.as_ref());
    let ready_c = c_statuses
        .map(|cs| cs.iter().filter(|c| c.ready).count())
        .unwrap_or(0);
    let restarts: i32 = c_statuses
        .map(|cs| cs.iter().map(|c| c.restart_count).sum())
        .unwrap_or(0);

    // Determine crisp kubectl-style pod status (e.g. CrashLoopBackOff, ImagePullBackOff, Terminating)
    let mut status = st
        .and_then(|s| s.phase.clone())
        .unwrap_or_else(|| "Unknown".into());
    if p.metadata.deletion_timestamp.is_some() {
        status = "Terminating".into();
    } else if let Some(cs) = c_statuses {
        for c in cs {
            if let Some(w) = c.state.as_ref().and_then(|st| st.waiting.as_ref()) {
                if let Some(r) = &w.reason {
                    status = r.clone();
                    break;
                }
            }
            if let Some(term) = c.state.as_ref().and_then(|st| st.terminated.as_ref()) {
                if let Some(r) = &term.reason {
                    if status != "Running" {
                        status = r.clone();
                    }
                }
            }
        }
    }

    let node = spec
        .and_then(|s| s.node_name.clone())
        .unwrap_or_else(|| "—".into());

    let mut req_cpu = 0.0;
    let mut lim_cpu = 0.0;
    let mut req_disk = 0.0;
    let mut lim_disk = 0.0;
    let mut req_mem = 0.0;
    let mut lim_mem = 0.0;

    let mut containers = Vec::new();
    if let Some(spec) = spec {
        for c in &spec.containers {
            let cs = c_statuses.and_then(|list| list.iter().find(|x| x.name == c.name));
            let (state_label, reason) = match cs.and_then(|x| x.state.as_ref()) {
                Some(s) if s.running.is_some() => ("Running".into(), "Started".into()),
                Some(s) if s.waiting.is_some() => (
                    "Waiting".into(),
                    s.waiting.as_ref().and_then(|w| w.reason.clone()).unwrap_or_default(),
                ),
                Some(s) if s.terminated.is_some() => (
                    "Terminated".into(),
                    s.terminated.as_ref().and_then(|t| t.reason.clone()).unwrap_or_default(),
                ),
                _ => (status.clone(), String::new()),
            };
            let req = c.resources.as_ref().and_then(|r| r.requests.as_ref());
            let lim = c.resources.as_ref().and_then(|r| r.limits.as_ref());
            if let Some(m) = req {
                if let Some(q) = m.get("cpu") {
                    req_cpu += parse_cpu_cores(&q.0);
                }
                if let Some(q) = m.get("ephemeral-storage") {
                    req_disk += parse_memory_gib(&q.0);
                }
                if let Some(q) = m.get("memory") {
                    req_mem += parse_memory_gib(&q.0);
                }
            }
            if let Some(m) = lim {
                if let Some(q) = m.get("cpu") {
                    lim_cpu += parse_cpu_cores(&q.0);
                }
                if let Some(q) = m.get("ephemeral-storage") {
                    lim_disk += parse_memory_gib(&q.0);
                }
                if let Some(q) = m.get("memory") {
                    lim_mem += parse_memory_gib(&q.0);
                }
            }
            containers.push(ContainerSummary {
                name: c.name.clone(),
                image: c.image.clone().unwrap_or_default(),
                ready: cs.map(|x| x.ready).unwrap_or(false),
                restarts: cs.map(|x| x.restart_count).unwrap_or(0),
                state: state_label,
                reason,
                cpu_req: req.and_then(|m| m.get("cpu")).map(|q| q.0.clone()).unwrap_or_else(|| "—".into()),
                mem_req: req.and_then(|m| m.get("memory")).map(|q| q.0.clone()).unwrap_or_else(|| "—".into()),
                cpu_lim: lim.and_then(|m| m.get("cpu")).map(|q| q.0.clone()).unwrap_or_else(|| "—".into()),
                mem_lim: lim.and_then(|m| m.get("memory")).map(|q| q.0.clone()).unwrap_or_else(|| "—".into()),
                ports: c
                    .ports
                    .as_ref()
                    .map(|ps| {
                        ps.iter()
                            .map(|pt| format!("{}/{}", pt.container_port, pt.protocol.as_deref().unwrap_or("TCP")))
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
        if let Some(vols) = &spec.volumes {
            for v in vols {
                if let Some(ed) = &v.empty_dir {
                    if let Some(sz) = &ed.size_limit {
                        let g = parse_memory_gib(&sz.0);
                        if lim_disk <= 0.0 {
                            lim_disk += g;
                        }
                    }
                }
            }
        }
    }

    let is_terminated = matches!(
        status.as_str(),
        "Completed" | "Succeeded" | "Error" | "Failed" | "Evicted" | "OOMKilled"
    );
    let live = pod_metrics.get(&(ns.clone(), name.clone())).copied();
    let (node_cpu, node_disk, node_mem) = node_caps.get(&node).copied().unwrap_or((0.0, 0.0, 0.0));

    let (cpu_pct, disk_pct, mem_pct, live_cpu, live_disk, live_mem) =
        if is_terminated && live.is_none() {
            (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32)
        } else {
            let (l_cpu, l_disk, l_mem) = live.unwrap_or((0.0, 0.0, 0.0));
            // Only use live metrics for usage (never fake 100% from req/lim when disk metrics haven't arrived yet)
            let den_cpu = if lim_cpu > 0.0 {
                lim_cpu
            } else if req_cpu > 0.0 {
                req_cpu
            } else if node_cpu > 0.0 {
                node_cpu
            } else {
                1.0
            };
            let den_disk = if lim_disk > 0.0 {
                lim_disk
            } else if req_disk > 0.0 {
                req_disk
            } else if node_disk > 0.0 {
                node_disk
            } else {
                10.0
            };
            let den_mem = if lim_mem > 0.0 {
                lim_mem
            } else if req_mem > 0.0 {
                req_mem
            } else if node_mem > 0.0 {
                node_mem
            } else {
                1.0
            };
            (
                ((l_cpu / den_cpu) * 100.0).clamp(0.0, 999.0) as f32,
                ((l_disk / den_disk) * 100.0).clamp(0.0, 999.0) as f32,
                ((l_mem / den_mem) * 100.0).clamp(0.0, 999.0) as f32,
                l_cpu as f32,
                l_disk as f32,
                l_mem as f32,
            )
        };
    let usage = ResourceUsage {
        cpu_pct,
        disk_pct,
        mem_pct,
        cpu_cores: live_cpu,
        disk_gib: live_disk,
        mem_gib: live_mem,
    };
    let usage_text = format!("{:.0}% / {:.0}% / {:.0}%", cpu_pct, disk_pct, mem_pct);

    let conditions: Vec<ConditionSummary> = st
        .and_then(|s| s.conditions.as_ref())
        .map(|cs| {
            cs.iter()
                .map(|c| ConditionSummary {
                    type_: c.type_.clone(),
                    status: c.status.clone(),
                    reason: c.reason.clone().unwrap_or_default(),
                    message: c.message.clone().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    let owner = p
        .metadata
        .owner_references
        .as_ref()
        .and_then(|o| o.first())
        .map(|o| format!("{}/{}", o.kind, o.name));
    let image = containers.first().map(|c| c.image.clone()).unwrap_or_default();

    ResourceRow {
        uid: meta_uid(&p.metadata, "pod"),
        kind: ResourceKind::Pods,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: image,
        age: age.clone(),
        created_ts: ts,
        cells: vec![
            restarts.to_string(),
            node,
            usage_text,
            format!("{status} | {ready_c}/{total_c}"),
            age,
        ],
        usage: Some(usage),
        labels: map_to_vec(&p.metadata.labels),
        annotations: map_to_vec(&p.metadata.annotations),
        containers,
        conditions,
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(p).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_deployment(d: &Deployment) -> ResourceRow {
    let name = d.metadata.name.clone().unwrap_or_default();
    let ns = d.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&d.metadata);
    let desired = d.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
    let st = d.status.as_ref();
    let ready = st.and_then(|s| s.ready_replicas).unwrap_or(0);
    let updated = st.and_then(|s| s.updated_replicas).unwrap_or(0);
    let avail = st.and_then(|s| s.available_replicas).unwrap_or(0);
    let strategy = d
        .spec
        .as_ref()
        .and_then(|s| s.strategy.as_ref())
        .and_then(|st| st.type_.clone())
        .unwrap_or_else(|| "RollingUpdate".into());
    let status = if desired == 0 {
        "Scaled 0"
    } else if ready >= desired {
        "Available"
    } else if ready == 0 {
        "Degraded"
    } else {
        "Progressing"
    }
    .to_string();

    let containers: Vec<ContainerSummary> = d
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .map(|ps| {
            ps.containers
                .iter()
                .map(|c| ContainerSummary {
                    name: c.name.clone(),
                    image: c.image.clone().unwrap_or_default(),
                    ready: ready >= desired,
                    state: status.clone(),
                    ..Default::default()
                })
                .collect()
        })
        .unwrap_or_default();

    let conditions: Vec<ConditionSummary> = st
        .and_then(|s| s.conditions.as_ref())
        .map(|cs| {
            cs.iter()
                .map(|c| ConditionSummary {
                    type_: c.type_.clone(),
                    status: c.status.clone(),
                    reason: c.reason.clone().unwrap_or_default(),
                    message: c.message.clone().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    let subtitle = containers.first().map(|c| c.image.clone()).unwrap_or_default();
    ResourceRow {
        uid: meta_uid(&d.metadata, "deploy"),
        kind: ResourceKind::Deployments,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle,
        age: age.clone(),
        created_ts: ts,
        cells: vec![format!("{ready}/{desired}"), updated.to_string(), avail.to_string(), strategy, status, age],
        usage: None,
        labels: map_to_vec(&d.metadata.labels),
        annotations: map_to_vec(&d.metadata.annotations),
        containers,
        conditions,
        kv_data: vec![],
        is_secret: false,
        replicas_desired: Some(desired),
        replicas_ready: Some(ready),
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(d).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_daemonset(d: &DaemonSet) -> ResourceRow {
    let name = d.metadata.name.clone().unwrap_or_default();
    let ns = d.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&d.metadata);
    let st = d.status.as_ref();
    let desired = st.map(|s| s.desired_number_scheduled).unwrap_or(0);
    let current = st.map(|s| s.current_number_scheduled).unwrap_or(0);
    let ready = st.map(|s| s.number_ready).unwrap_or(0);
    let status = if ready >= desired { "Ready" } else { "Progressing" }.to_string();

    ResourceRow {
        uid: meta_uid(&d.metadata, "ds"),
        kind: ResourceKind::DaemonSets,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: format!("{ready}/{desired} nodes"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![desired.to_string(), current.to_string(), ready.to_string(), status, age],
        usage: None,
        labels: map_to_vec(&d.metadata.labels),
        annotations: map_to_vec(&d.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: Some(desired),
        replicas_ready: Some(ready),
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(d).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_statefulset(s: &StatefulSet) -> ResourceRow {
    let name = s.metadata.name.clone().unwrap_or_default();
    let ns = s.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&s.metadata);
    let desired = s.spec.as_ref().and_then(|sp| sp.replicas).unwrap_or(1);
    let ready = s.status.as_ref().and_then(|st| st.ready_replicas).unwrap_or(0);
    let svc = s
        .spec
        .as_ref()
        .map(|sp| sp.service_name.clone())
        .unwrap_or_else(|| "—".into());
    let status = if ready >= desired { "Ready" } else { "Progressing" }.to_string();

    ResourceRow {
        uid: meta_uid(&s.metadata, "sts"),
        kind: ResourceKind::StatefulSets,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: svc.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![format!("{ready}/{desired}"), svc, status, age],
        usage: None,
        labels: map_to_vec(&s.metadata.labels),
        annotations: map_to_vec(&s.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: Some(desired),
        replicas_ready: Some(ready),
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(s).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_replicaset(r: &ReplicaSet) -> ResourceRow {
    let name = r.metadata.name.clone().unwrap_or_default();
    let ns = r.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&r.metadata);
    let desired = r.spec.as_ref().and_then(|s| s.replicas).unwrap_or(0);
    let current = r.status.as_ref().map(|s| s.replicas).unwrap_or(0);
    let ready = r.status.as_ref().and_then(|s| s.ready_replicas).unwrap_or(0);
    let status = if desired == 0 {
        "Inactive"
    } else if ready >= desired {
        "Ready"
    } else {
        "Scaling"
    }
    .to_string();

    let owner = r
        .metadata
        .owner_references
        .as_ref()
        .and_then(|o| o.first())
        .map(|o| format!("{}/{}", o.kind, o.name));

    ResourceRow {
        uid: meta_uid(&r.metadata, "rs"),
        kind: ResourceKind::ReplicaSets,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: format!("{ready}/{desired}"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![desired.to_string(), current.to_string(), ready.to_string(), status, age],
        usage: None,
        labels: map_to_vec(&r.metadata.labels),
        annotations: map_to_vec(&r.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: Some(desired),
        replicas_ready: Some(ready),
        owner,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(r).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_job(j: &Job) -> ResourceRow {
    let name = j.metadata.name.clone().unwrap_or_default();
    let ns = j.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&j.metadata);
    let desired = j.spec.as_ref().and_then(|s| s.completions).unwrap_or(1);
    let succeeded = j.status.as_ref().and_then(|s| s.succeeded).unwrap_or(0);
    let failed = j.status.as_ref().and_then(|s| s.failed).unwrap_or(0);
    let status = if succeeded >= desired {
        "Completed"
    } else if failed > 0 {
        "Failed"
    } else {
        "Running"
    }
    .to_string();
    let dur = match (
        j.status.as_ref().and_then(|s| s.start_time.as_ref()),
        j.status.as_ref().and_then(|s| s.completion_time.as_ref()),
    ) {
        (Some(a), Some(b)) => format!("{}s", (b.0 - a.0).num_seconds().max(0)),
        _ => "—".into(),
    };

    let owner = j
        .metadata
        .owner_references
        .as_ref()
        .and_then(|o| o.first())
        .map(|o| format!("{}/{}", o.kind, o.name));

    ResourceRow {
        uid: meta_uid(&j.metadata, "job"),
        kind: ResourceKind::Jobs,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: format!("{succeeded}/{desired}"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![format!("{succeeded}/{desired}"), dur, status, age],
        usage: None,
        labels: map_to_vec(&j.metadata.labels),
        annotations: map_to_vec(&j.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(j).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_cronjob(c: &CronJob) -> ResourceRow {
    let name = c.metadata.name.clone().unwrap_or_default();
    let ns = c.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&c.metadata);
    let sched = c.spec.as_ref().map(|s| s.schedule.clone()).unwrap_or_else(|| "—".into());
    let suspend = c.spec.as_ref().and_then(|s| s.suspend).unwrap_or(false);
    let active = c.status.as_ref().and_then(|s| s.active.as_ref()).map(|a| a.len()).unwrap_or(0);
    let (last_run, _) = format_age(c.status.as_ref().and_then(|s| s.last_schedule_time.as_ref()).map(|t| t.0));
    let status = if suspend { "Suspended" } else { "Active" }.to_string();

    ResourceRow {
        uid: meta_uid(&c.metadata, "cj"),
        kind: ResourceKind::CronJobs,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: sched.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![sched, active.to_string(), last_run, status, age],
        usage: None,
        labels: map_to_vec(&c.metadata.labels),
        annotations: map_to_vec(&c.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(c).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_service(s: &Service) -> ResourceRow {
    let name = s.metadata.name.clone().unwrap_or_default();
    let ns = s.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&s.metadata);
    let ty = s.spec.as_ref().and_then(|sp| sp.type_.clone()).unwrap_or_else(|| "ClusterIP".into());
    let cip = s.spec.as_ref().and_then(|sp| sp.cluster_ip.clone()).unwrap_or_else(|| "—".into());
    let eip = s
        .status
        .as_ref()
        .and_then(|st| st.load_balancer.as_ref())
        .and_then(|lb| lb.ingress.as_ref())
        .and_then(|ing| ing.first())
        .and_then(|i| i.hostname.clone().or_else(|| i.ip.clone()))
        .unwrap_or_else(|| "—".into());
    let ports = s
        .spec
        .as_ref()
        .and_then(|sp| sp.ports.as_ref())
        .map(|ps| {
            ps.iter()
                .map(|p| format!("{}/{}", p.port, p.protocol.as_deref().unwrap_or("TCP")))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| "—".into());

    ResourceRow {
        uid: meta_uid(&s.metadata, "svc"),
        kind: ResourceKind::Services,
        name,
        namespace: Some(ns),
        status: ty.clone(),
        subtitle: ports.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![ty, cip, eip, ports, age],
        usage: None,
        labels: map_to_vec(&s.metadata.labels),
        annotations: map_to_vec(&s.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(s).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_ingress(i: &Ingress) -> ResourceRow {
    let name = i.metadata.name.clone().unwrap_or_default();
    let ns = i.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&i.metadata);
    let class = i
        .spec
        .as_ref()
        .and_then(|s| s.ingress_class_name.clone())
        .unwrap_or_else(|| "—".into());
    let hosts = i
        .spec
        .as_ref()
        .and_then(|s| s.rules.as_ref())
        .map(|rs| {
            rs.iter()
                .filter_map(|r| r.host.clone())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "*".into());
    let addr = i
        .status
        .as_ref()
        .and_then(|st| st.load_balancer.as_ref())
        .and_then(|lb| lb.ingress.as_ref())
        .and_then(|v| v.first())
        .and_then(|x| x.hostname.clone().or_else(|| x.ip.clone()))
        .unwrap_or_else(|| "—".into());

    ResourceRow {
        uid: meta_uid(&i.metadata, "ing"),
        kind: ResourceKind::Ingresses,
        name,
        namespace: Some(ns),
        status: "Active".into(),
        subtitle: hosts.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![class, hosts, addr, age],
        usage: None,
        labels: map_to_vec(&i.metadata.labels),
        annotations: map_to_vec(&i.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(i).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_endpoints(e: &Endpoints) -> ResourceRow {
    let name = e.metadata.name.clone().unwrap_or_default();
    let ns = e.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&e.metadata);
    let addrs: Vec<String> = e
        .subsets
        .as_ref()
        .map(|subs| {
            subs.iter()
                .flat_map(|s| s.addresses.iter().flatten().map(|a| a.ip.clone()))
                .take(4)
                .collect()
        })
        .unwrap_or_default();
    let status = if addrs.is_empty() { "Empty" } else { "Ready" }.to_string();
    let addr_str = if addrs.is_empty() { "—".into() } else { addrs.join(", ") };

    ResourceRow {
        uid: meta_uid(&e.metadata, "ep"),
        kind: ResourceKind::Endpoints,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: addr_str.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![addr_str, status, age],
        usage: None,
        labels: map_to_vec(&e.metadata.labels),
        annotations: map_to_vec(&e.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(e).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_netpol(np: &NetworkPolicy) -> ResourceRow {
    let name = np.metadata.name.clone().unwrap_or_default();
    let ns = np.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&np.metadata);
    let sel = np
        .spec
        .as_ref()
        .and_then(|s| s.pod_selector.match_labels.as_ref())
        .map(|m| m.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "All Pods".into());
    let types = np
        .spec
        .as_ref()
        .and_then(|s| s.policy_types.as_ref())
        .map(|t| t.join(", "))
        .unwrap_or_else(|| "Ingress".into());

    ResourceRow {
        uid: meta_uid(&np.metadata, "np"),
        kind: ResourceKind::NetworkPolicies,
        name,
        namespace: Some(ns),
        status: "Active".into(),
        subtitle: sel.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![sel, types, age],
        usage: None,
        labels: map_to_vec(&np.metadata.labels),
        annotations: map_to_vec(&np.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(np).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_configmap(c: &ConfigMap) -> ResourceRow {
    let name = c.metadata.name.clone().unwrap_or_default();
    let ns = c.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&c.metadata);
    let kv = map_to_vec(&c.data);
    let count = kv.len();

    ResourceRow {
        uid: meta_uid(&c.metadata, "cm"),
        kind: ResourceKind::ConfigMaps,
        name,
        namespace: Some(ns),
        status: "Active".into(),
        subtitle: format!("{count} keys"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![format!("{count} keys"), age],
        usage: None,
        labels: map_to_vec(&c.metadata.labels),
        annotations: map_to_vec(&c.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: kv,
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(c).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn row_from_secret(s: &Secret) -> ResourceRow {
    let name = s.metadata.name.clone().unwrap_or_default();
    let ns = s.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&s.metadata);
    let ty = s.type_.clone().unwrap_or_else(|| "Opaque".into());
    let kv: Vec<(String, String)> = s
        .data
        .as_ref()
        .map(|d| {
            d.iter()
                .map(|(k, v)| {
                    let decoded = String::from_utf8(v.0.clone())
                        .unwrap_or_else(|_| format!("<binary {} bytes>", v.0.len()));
                    (k.clone(), decoded)
                })
                .collect()
        })
        .unwrap_or_default();
    let count = kv.len();

    ResourceRow {
        uid: meta_uid(&s.metadata, "sec"),
        kind: ResourceKind::Secrets,
        name,
        namespace: Some(ns),
        status: ty.clone(),
        subtitle: format!("{count} keys"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![ty, count.to_string(), age],
        usage: None,
        labels: map_to_vec(&s.metadata.labels),
        annotations: map_to_vec(&s.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: kv,
        is_secret: true,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(s).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_hpa(h: &HorizontalPodAutoscaler) -> ResourceRow {
    let name = h.metadata.name.clone().unwrap_or_default();
    let ns = h.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&h.metadata);
    let target = h
        .spec
        .as_ref()
        .map(|s| format!("{}/{}", s.scale_target_ref.kind, s.scale_target_ref.name))
        .unwrap_or_else(|| "—".into());
    let min_r = h.spec.as_ref().and_then(|s| s.min_replicas).unwrap_or(1);
    let max_r = h.spec.as_ref().map(|s| s.max_replicas).unwrap_or(1);
    let cur = h.status.as_ref().and_then(|s| s.current_replicas).unwrap_or(0);
    let status = "Active".to_string();

    ResourceRow {
        uid: meta_uid(&h.metadata, "hpa"),
        kind: ResourceKind::Hpas,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: target.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![target, format!("{min_r} / {max_r}"), cur.to_string(), status, age],
        usage: None,
        labels: map_to_vec(&h.metadata.labels),
        annotations: map_to_vec(&h.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(h).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_pvc(p: &PersistentVolumeClaim) -> ResourceRow {
    let name = p.metadata.name.clone().unwrap_or_default();
    let ns = p.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&p.metadata);
    let vol = p.spec.as_ref().and_then(|s| s.volume_name.clone()).unwrap_or_else(|| "—".into());
    let cap = p
        .status
        .as_ref()
        .and_then(|s| s.capacity.as_ref())
        .and_then(|c| c.get("storage"))
        .map(|q| q.0.clone())
        .unwrap_or_else(|| "—".into());
    let sc = p.spec.as_ref().and_then(|s| s.storage_class_name.clone()).unwrap_or_else(|| "—".into());
    let status = p.status.as_ref().and_then(|s| s.phase.clone()).unwrap_or_else(|| "Pending".into());

    ResourceRow {
        uid: meta_uid(&p.metadata, "pvc"),
        kind: ResourceKind::Pvcs,
        name,
        namespace: Some(ns),
        status: status.clone(),
        subtitle: cap.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![vol, cap, sc, status, age],
        usage: None,
        labels: map_to_vec(&p.metadata.labels),
        annotations: map_to_vec(&p.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(p).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_pv(p: &PersistentVolume) -> ResourceRow {
    let name = p.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&p.metadata);
    let cap = p
        .spec
        .as_ref()
        .and_then(|s| s.capacity.as_ref())
        .and_then(|c| c.get("storage"))
        .map(|q| q.0.clone())
        .unwrap_or_else(|| "—".into());
    let access = p
        .spec
        .as_ref()
        .and_then(|s| s.access_modes.as_ref())
        .map(|a| a.join(","))
        .unwrap_or_else(|| "—".into());
    let reclaim = p
        .spec
        .as_ref()
        .and_then(|s| s.persistent_volume_reclaim_policy.clone())
        .unwrap_or_else(|| "—".into());
    let claim = p
        .spec
        .as_ref()
        .and_then(|s| s.claim_ref.as_ref())
        .map(|c| format!("{}/{}", c.namespace.as_deref().unwrap_or(""), c.name.as_deref().unwrap_or("")))
        .unwrap_or_else(|| "—".into());
    let status = p.status.as_ref().and_then(|s| s.phase.clone()).unwrap_or_else(|| "Available".into());

    ResourceRow {
        uid: meta_uid(&p.metadata, "pv"),
        kind: ResourceKind::Pvs,
        name,
        namespace: None,
        status: status.clone(),
        subtitle: cap.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![cap, access, reclaim, claim, status, age],
        usage: None,
        labels: map_to_vec(&p.metadata.labels),
        annotations: map_to_vec(&p.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(p).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_storageclass(sc: &StorageClass) -> ResourceRow {
    let name = sc.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&sc.metadata);
    let prov = sc.provisioner.clone();
    let reclaim = sc.reclaim_policy.clone().unwrap_or_else(|| "Delete".into());
    let binding = sc.volume_binding_mode.clone().unwrap_or_else(|| "Immediate".into());

    ResourceRow {
        uid: meta_uid(&sc.metadata, "sc"),
        kind: ResourceKind::StorageClasses,
        name,
        namespace: None,
        status: "Active".into(),
        subtitle: prov.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![prov, reclaim, binding, age],
        usage: None,
        labels: map_to_vec(&sc.metadata.labels),
        annotations: map_to_vec(&sc.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(sc).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_sa(sa: &ServiceAccount) -> ResourceRow {
    let name = sa.metadata.name.clone().unwrap_or_default();
    let ns = sa.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&sa.metadata);
    let secrets = sa.secrets.as_ref().map(|s| s.len()).unwrap_or(0);

    ResourceRow {
        uid: meta_uid(&sa.metadata, "sa"),
        kind: ResourceKind::ServiceAccounts,
        name,
        namespace: Some(ns),
        status: "Active".into(),
        subtitle: format!("{secrets} secrets"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![secrets.to_string(), age],
        usage: None,
        labels: map_to_vec(&sa.metadata.labels),
        annotations: map_to_vec(&sa.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(sa).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_role(r: &Role) -> ResourceRow {
    let name = r.metadata.name.clone().unwrap_or_default();
    let ns = r.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&r.metadata);
    let rules = r.rules.as_ref().map(|x| x.len()).unwrap_or(0);
    ResourceRow {
        uid: meta_uid(&r.metadata, "role"),
        kind: ResourceKind::Roles,
        name,
        namespace: Some(ns),
        status: "Active".into(),
        subtitle: format!("{rules} rules"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![format!("{rules} rules"), age],
        usage: None,
        labels: map_to_vec(&r.metadata.labels),
        annotations: map_to_vec(&r.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(r).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_clusterrole(r: &ClusterRole) -> ResourceRow {
    let name = r.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&r.metadata);
    let rules = r.rules.as_ref().map(|x| x.len()).unwrap_or(0);
    ResourceRow {
        uid: meta_uid(&r.metadata, "crole"),
        kind: ResourceKind::ClusterRoles,
        name,
        namespace: None,
        status: "Active".into(),
        subtitle: format!("{rules} rules"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![format!("{rules} rules"), age],
        usage: None,
        labels: map_to_vec(&r.metadata.labels),
        annotations: map_to_vec(&r.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(r).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_rolebinding(r: &RoleBinding) -> ResourceRow {
    let name = r.metadata.name.clone().unwrap_or_default();
    let ns = r.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let (age, ts) = meta_age(&r.metadata);
    let role_ref = format!("{}/{}", r.role_ref.kind, r.role_ref.name);
    let subs = r.subjects.as_ref().map(|x| x.len()).unwrap_or(0);
    ResourceRow {
        uid: meta_uid(&r.metadata, "rb"),
        kind: ResourceKind::RoleBindings,
        name,
        namespace: Some(ns),
        status: "Active".into(),
        subtitle: role_ref.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![role_ref, subs.to_string(), age],
        usage: None,
        labels: map_to_vec(&r.metadata.labels),
        annotations: map_to_vec(&r.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(r).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_clusterrolebinding(r: &ClusterRoleBinding) -> ResourceRow {
    let name = r.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&r.metadata);
    let role_ref = format!("{}/{}", r.role_ref.kind, r.role_ref.name);
    let subs = r.subjects.as_ref().map(|x| x.len()).unwrap_or(0);
    ResourceRow {
        uid: meta_uid(&r.metadata, "crb"),
        kind: ResourceKind::ClusterRoleBindings,
        name,
        namespace: None,
        status: "Active".into(),
        subtitle: role_ref.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![role_ref, subs.to_string(), age],
        usage: None,
        labels: map_to_vec(&r.metadata.labels),
        annotations: map_to_vec(&r.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: serde_json::to_value(r).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_event(e: &Event) -> ResourceRow {
    let ns = e.metadata.namespace.clone().unwrap_or_else(|| "default".into());
    let reason = e.reason.clone().unwrap_or_else(|| "Event".into());
    let obj = format!(
        "{}/{}",
        e.involved_object.kind.as_deref().unwrap_or("Object"),
        e.involved_object.name.as_deref().unwrap_or("?")
    );
    let ty = e.type_.clone().unwrap_or_else(|| "Normal".into());
    let count = e.count.unwrap_or(1);
    let msg = e.message.clone().unwrap_or_default();
    let ts_dt = e
        .last_timestamp
        .as_ref()
        .map(|t| t.0)
        .or_else(|| e.metadata.creation_timestamp.as_ref().map(|t| t.0));
    let (age, ts) = format_age(ts_dt);

    ResourceRow {
        uid: meta_uid(&e.metadata, "evt"),
        kind: ResourceKind::Events,
        name: format!("{reason} · {obj}"),
        namespace: Some(ns),
        status: ty.clone(),
        subtitle: msg.clone(),
        age: age.clone(),
        created_ts: ts,
        cells: vec![reason, obj, count.to_string(), ty, age],
        usage: None,
        labels: map_to_vec(&e.metadata.labels),
        annotations: map_to_vec(&e.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: Some(msg),
        crd_meta: None,
        raw_json: serde_json::to_value(e).unwrap_or_default(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn row_from_crd(c: &CustomResourceDefinition) -> ResourceRow {
    let name = c.metadata.name.clone().unwrap_or_default();
    let (age, ts) = meta_age(&c.metadata);
    let group = c.spec.group.clone();
    let kind = c.spec.names.kind.clone();
    let plural = c.spec.names.plural.clone();
    let scope = c.spec.scope.clone();
    let ver = c
        .spec
        .versions
        .iter()
        .find(|v| v.storage)
        .or_else(|| c.spec.versions.first())
        .map(|v| v.name.clone())
        .unwrap_or_else(|| "v1".into());
    let namespaced = scope == "Namespaced";

    ResourceRow {
        uid: meta_uid(&c.metadata, "crd"),
        kind: ResourceKind::Crds,
        name,
        namespace: None,
        status: "Established".into(),
        subtitle: format!("{group}/{ver}"),
        age: age.clone(),
        created_ts: ts,
        cells: vec![group.clone(), kind.clone(), scope, ver.clone(), age],
        usage: None,
        labels: map_to_vec(&c.metadata.labels),
        annotations: map_to_vec(&c.metadata.annotations),
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: Some(CrdMeta {
            group,
            version: ver,
            plural,
            kind,
            namespaced,
        }),
        raw_json: serde_json::to_value(c).unwrap_or_default(),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod client_cache_tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    fn entry(fingerprint: u64) -> CachedClient {
        let cfg = Config::new("https://127.0.0.1:1".parse().unwrap());
        CachedClient {
            client: Client::try_from(cfg).unwrap(),
            server: "https://127.0.0.1:1/".into(),
            fingerprint,
            runtime: runtime_watch(),
        }
    }

    #[test]
    fn reused_while_runtime_lives_and_kubeconfig_unchanged() {
        let rt = runtime();
        let c = rt.block_on(async {
            let c = entry(7);
            tokio::task::yield_now().await; // let the watch task start
            c
        });
        assert!(c.usable(7));
        assert!(!c.usable(8), "an edited kubeconfig must get a new client");
        drop(rt);
        assert!(!c.usable(7), "a client whose runtime shut down must be rebuilt");
    }

    #[test]
    fn dropping_the_watch_ends_its_task() {
        let rt = runtime();
        rt.block_on(async {
            let alive = || tokio::runtime::Handle::current().metrics().num_alive_tasks();
            let watch = runtime_watch();
            tokio::task::yield_now().await;
            assert_eq!(alive(), 1);
            drop(watch); // what replacing or dropping a cache entry does
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
            assert_eq!(alive(), 0, "a dropped entry must not leave its watch task running");
        });
    }

    #[test]
    fn fingerprint_is_stable_and_tracks_referenced_files() {
        let dir = std::env::temp_dir().join(format!("qubit-fp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cert = dir.join("client.crt");
        std::fs::write(&cert, "one").unwrap();
        let yaml = format!(
            "apiVersion: v1\nkind: Config\nclusters: []\ncontexts: []\nusers:\n- name: u\n  user:\n    client-certificate: {}\n    exec:\n      apiVersion: client.authentication.k8s.io/v1\n      command: aws\n      env:\n      - name: A\n        value: \"1\"\n      - name: B\n        value: \"2\"\n",
            cert.display()
        );
        let kc: kube::config::Kubeconfig = serde_yaml::from_str(&yaml).unwrap();
        let first = kubeconfig_fingerprint(&kc);
        let again: kube::config::Kubeconfig = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(first, kubeconfig_fingerprint(&again), "an unchanged kubeconfig must fingerprint the same");
        std::fs::write(&cert, "renewed certificate").unwrap();
        assert_ne!(first, kubeconfig_fingerprint(&kc), "a renewed certificate file must change the fingerprint");
        std::fs::remove_dir_all(&dir).ok();
    }
}
