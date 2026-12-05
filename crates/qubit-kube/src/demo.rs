//! Rich realistic sandbox cluster snapshot for instant offline preview & automated UI testing.

use crate::types::*;
use chrono::Utc;
use serde_json::json;
use std::collections::BTreeMap;

pub fn demo_snapshot() -> ClusterSnapshot {
    let mut resources: BTreeMap<ResourceKind, Vec<ResourceRow>> = BTreeMap::new();
    let now = Utc::now().timestamp();

    // Nodes
    let nodes = vec![
        make_node("ip-10-78-104-37.us-west-1.internal", "control-plane,worker", "v1.32.4-eks-a737599", "8", "32 GiB", "10.78.104.37", "Ready", "30d", now - 30 * 86400),
        make_node("ip-10-78-132-156.us-west-1.internal", "worker", "v1.32.4-eks-a737599", "16", "64 GiB", "10.78.132.156", "Ready", "30d", now - 30 * 86400),
        make_node("ip-10-78-136-9.us-west-1.internal", "worker", "v1.32.4-eks-a737599", "16", "64 GiB", "10.78.136.9", "Ready", "4d", now - 4 * 86400),
        make_node("ip-10-78-166-156.us-west-1.internal", "worker,gpu", "v1.32.4-eks-a737599", "32", "128 GiB", "10.78.166.156", "Ready", "14d", now - 14 * 86400),
    ];

    // Namespaces
    let ns_names = vec![
        "production",
        "staging",
        "kube-system",
        "observability",
        "ingress-nginx",
        "cert-manager",
        "data-platform",
    ];
    let namespaces: Vec<ResourceRow> = ns_names
        .iter()
        .enumerate()
        .map(|(i, n)| ResourceRow {
            uid: format!("ns-{n}"),
            kind: ResourceKind::Namespaces,
            name: (*n).into(),
            namespace: None,
            status: "Active".into(),
            subtitle: "kubernetes.io/metadata.name".into(),
            age: format!("{}d", 42 - i * 3),
            created_ts: now - (42 - i as i64 * 3) * 86400,
            cells: vec!["Active".into(), format!("env={n}, managed-by=terraform"), format!("{}d", 42 - i * 3)],
            usage: None,
            labels: vec![("kubernetes.io/metadata.name".into(), (*n).into()), ("managed-by".into(), "terraform".into())],
            annotations: vec![],
            containers: vec![],
            conditions: vec![ConditionSummary { type_: "Active".into(), status: "True".into(), reason: "NamespaceActive".into(), message: "Namespace is healthy".into() }],
            kv_data: vec![],
            is_secret: false,
            replicas_desired: None,
            replicas_ready: None,
            owner: None,
            event_message: None,
            crd_meta: None,
            raw_json: json!({
                "apiVersion": "v1",
                "kind": "Namespace",
                "metadata": { "name": n, "labels": { "managed-by": "terraform" } },
                "status": { "phase": "Active" }
            }),
        })
        .collect();

    // Pods
    let pods = vec![
        make_pod("api-gateway-7d9f4c8b6-xk2lp", "production", "2/2", 0, "ip-10-78-132-156", "10.78.14.21", "Running", "18h", "ghcr.io/qubit/api-gateway:v2.14.3", now - 18 * 3600),
        make_pod("api-gateway-7d9f4c8b6-9m4qr", "production", "2/2", 0, "ip-10-78-136-9", "10.78.18.92", "Running", "18h", "ghcr.io/qubit/api-gateway:v2.14.3", now - 18 * 3600),
        make_pod("api-gateway-7d9f4c8b6-v7n2s", "production", "2/2", 0, "ip-10-78-104-37", "10.78.11.44", "Running", "18h", "ghcr.io/qubit/api-gateway:v2.14.3", now - 18 * 3600),
        make_pod("search-indexer-6b8d9f4c-p4k9t", "production", "1/1", 0, "ip-10-78-166-156", "10.78.22.104", "Running", "3d", "ghcr.io/qubit/indexer:v1.9.0", now - 3 * 86400),
        make_pod("checkout-worker-5f9b8c7d-l2w8j", "production", "0/1", 6, "ip-10-78-132-156", "10.78.14.88", "CrashLoopBackOff", "12m", "ghcr.io/qubit/checkout:v4.2.1", now - 720),
        make_pod("billing-reconciler-289102-q9f2x", "production", "0/1", 0, "ip-10-78-136-9", "10.78.19.12", "Completed", "2h", "ghcr.io/qubit/billing:v3.8.0", now - 7200),
        make_pod("postgres-primary-0", "data-platform", "2/2", 0, "ip-10-78-166-156", "10.78.24.10", "Running", "21d", "postgres:16.4-alpine", now - 21 * 86400),
        make_pod("postgres-replica-1", "data-platform", "2/2", 0, "ip-10-78-132-156", "10.78.24.11", "Running", "21d", "postgres:16.4-alpine", now - 21 * 86400),
        make_pod("redis-cluster-0", "data-platform", "1/1", 0, "ip-10-78-104-37", "10.78.24.30", "Running", "14d", "redis:7.4-alpine", now - 14 * 86400),
        make_pod("preview-web-9c4d2e1f-m8x3a", "staging", "0/1", 0, "ip-10-78-136-9", "—", "Pending", "2m", "ghcr.io/qubit/web:pr-812", now - 120),
        make_pod("coredns-7db6d8ff4d-5kz2n", "kube-system", "1/1", 0, "ip-10-78-104-37", "10.78.0.10", "Running", "30d", "registry.k8s.io/coredns/coredns:v1.11.3", now - 30 * 86400),
        make_pod("prometheus-server-0", "observability", "2/2", 0, "ip-10-78-166-156", "10.78.31.8", "Running", "11d", "prom/prometheus:v2.54.1", now - 11 * 86400),
        make_pod("ingress-nginx-controller-4r8p2", "ingress-nginx", "1/1", 0, "ip-10-78-132-156", "10.78.40.5", "Running", "19d", "registry.k8s.io/ingress-nginx/controller:v1.11.3", now - 19 * 86400),
        make_pod("cert-manager-6c8f9b4d-x2q9w", "cert-manager", "1/1", 0, "ip-10-78-104-37", "10.78.42.7", "Running", "25d", "quay.io/jetstack/cert-manager-controller:v1.16.1", now - 25 * 86400),
    ];

    // Deployments
    let deployments = vec![
        make_deploy("api-gateway", "production", 3, 3, "RollingUpdate", "18h", "ghcr.io/qubit/api-gateway:v2.14.3", now - 18 * 3600),
        make_deploy("search-indexer", "production", 2, 2, "RollingUpdate", "3d", "ghcr.io/qubit/indexer:v1.9.0", now - 3 * 86400),
        make_deploy("checkout-worker", "production", 2, 1, "RollingUpdate", "4d", "ghcr.io/qubit/checkout:v4.2.1", now - 4 * 86400),
        make_deploy("preview-web", "staging", 1, 0, "Recreate", "2m", "ghcr.io/qubit/web:pr-812", now - 120),
        make_deploy("coredns", "kube-system", 2, 2, "RollingUpdate", "30d", "registry.k8s.io/coredns/coredns:v1.11.3", now - 30 * 86400),
        make_deploy("cert-manager", "cert-manager", 1, 1, "RollingUpdate", "25d", "quay.io/jetstack/cert-manager-controller:v1.16.1", now - 25 * 86400),
    ];

    // StatefulSets
    let statefulsets = vec![
        make_sts("postgres-cluster", "data-platform", 2, 2, "postgres-headless", "21d", now - 21 * 86400),
        make_sts("redis-cluster", "data-platform", 3, 3, "redis-headless", "14d", now - 14 * 86400),
        make_sts("prometheus-server", "observability", 1, 1, "prometheus-operated", "11d", now - 11 * 86400),
    ];

    // Services
    let services = vec![
        make_service("api-gateway", "production", "LoadBalancer", "172.20.41.18", "a8f4c1.us-west-1.elb.amazonaws.com", "443:8443/TCP, 80:8080/TCP", "30d", now - 30 * 86400),
        make_service("search-indexer", "production", "ClusterIP", "172.20.89.102", "—", "9090/TCP, 9102/TCP", "14d", now - 14 * 86400),
        make_service("postgres-primary", "data-platform", "ClusterIP", "172.20.12.5", "—", "5432/TCP", "21d", now - 21 * 86400),
        make_service("redis-cluster", "data-platform", "ClusterIP", "172.20.12.19", "—", "6379/TCP", "14d", now - 14 * 86400),
        make_service("prometheus-server", "observability", "ClusterIP", "172.20.201.4", "—", "9090/TCP", "11d", now - 11 * 86400),
    ];

    // Ingresses
    let ingresses = vec![
        ResourceRow {
            uid: "ing-api".into(),
            kind: ResourceKind::Ingresses,
            name: "api-public".into(),
            namespace: Some("production".into()),
            status: "Active".into(),
            subtitle: "api.qubit.dev".into(),
            age: "28d".into(),
            created_ts: now - 28 * 86400,
            cells: vec!["nginx".into(), "api.qubit.dev, console.qubit.dev".into(), "a8f4c1.elb.amazonaws.com".into(), "28d".into()],
            usage: None,
            labels: vec![("app".into(), "api-gateway".into())],
            annotations: vec![("cert-manager.io/cluster-issuer".into(), "letsencrypt-prod".into())],
            containers: vec![],
            conditions: vec![],
            kv_data: vec![],
            is_secret: false,
            replicas_desired: None,
            replicas_ready: None,
            owner: None,
            event_message: None,
            crd_meta: None,
            raw_json: json!({
                "apiVersion": "networking.k8s.io/v1",
                "kind": "Ingress",
                "metadata": { "name": "api-public", "namespace": "production" },
                "spec": { "ingressClassName": "nginx", "rules": [{ "host": "api.qubit.dev" }] }
            }),
        }
    ];

    // ConfigMaps & Secrets
    let configmaps = vec![
        ResourceRow {
            uid: "cm-api".into(),
            kind: ResourceKind::ConfigMaps,
            name: "api-gateway-config".into(),
            namespace: Some("production".into()),
            status: "Active".into(),
            subtitle: "4 keys".into(),
            age: "18d".into(),
            created_ts: now - 18 * 86400,
            cells: vec!["4 keys".into(), "18d".into()],
            usage: None,
            labels: vec![("app".into(), "api-gateway".into())],
            annotations: vec![],
            containers: vec![],
            conditions: vec![],
            kv_data: vec![
                ("LOG_LEVEL".into(), "info".into()),
                ("RATE_LIMIT_RPS".into(), "2500".into()),
                ("UPSTREAM_TIMEOUT_MS".into(), "3500".into()),
                ("FEATURE_MULTIPLEXER_V2".into(), "true".into()),
            ],
            is_secret: false,
            replicas_desired: None,
            replicas_ready: None,
            owner: None,
            event_message: None,
            crd_meta: None,
            raw_json: json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": { "name": "api-gateway-config", "namespace": "production" },
                "data": { "LOG_LEVEL": "info", "RATE_LIMIT_RPS": "2500", "FEATURE_MULTIPLEXER_V2": "true" }
            }),
        }
    ];

    let secrets = vec![
        ResourceRow {
            uid: "sec-db".into(),
            kind: ResourceKind::Secrets,
            name: "postgres-credentials".into(),
            namespace: Some("data-platform".into()),
            status: "Opaque".into(),
            subtitle: "3 keys".into(),
            age: "21d".into(),
            created_ts: now - 21 * 86400,
            cells: vec!["Opaque".into(), "3".into(), "21d".into()],
            usage: None,
            labels: vec![("app".into(), "postgres".into())],
            annotations: vec![],
            containers: vec![],
            conditions: vec![],
            kv_data: vec![
                ("POSTGRES_USER".into(), "qubit_admin".into()),
                ("POSTGRES_DB".into(), "qubit_prod".into()),
                ("DATABASE_URL".into(), "postgres://qubit_admin:••••••••@postgres-primary:5432/qubit_prod".into()),
            ],
            is_secret: true,
            replicas_desired: None,
            replicas_ready: None,
            owner: None,
            event_message: None,
            crd_meta: None,
            raw_json: json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "type": "Opaque",
                "metadata": { "name": "postgres-credentials", "namespace": "data-platform" },
                "data": { "POSTGRES_USER": "cmV4X2FkbWlu" }
            }),
        }
    ];

    // Helm Releases
    let helm = vec![
        make_helm("ingress-nginx", "ingress-nginx", "ingress-nginx-4.11.3", "1.11.3", "7", "deployed", "4d", now - 4 * 86400),
        make_helm("kube-prometheus-stack", "observability", "kube-prometheus-stack-65.1.1", "v0.77.1", "12", "deployed", "11d", now - 11 * 86400),
        make_helm("cert-manager", "cert-manager", "cert-manager-v1.16.1", "v1.16.1", "3", "deployed", "25d", now - 25 * 86400),
        make_helm("cloudnative-pg", "data-platform", "cloudnative-pg-0.22.1", "1.24.1", "5", "deployed", "21d", now - 21 * 86400),
    ];

    // CRDs
    let crds = vec![
        make_crd("certificates.cert-manager.io", "cert-manager.io", "Certificate", "certificates", "v1", true, "25d", now - 25 * 86400),
        make_crd("clusters.postgresql.cnpg.io", "postgresql.cnpg.io", "Cluster", "clusters", "v1", true, "21d", now - 21 * 86400),
        make_crd("servicemonitors.monitoring.coreos.com", "monitoring.coreos.com", "ServiceMonitor", "servicemonitors", "v1", true, "11d", now - 11 * 86400),
    ];

    // Events
    let events = vec![
        make_event("production", "BackOff", "Pod/checkout-worker-5f9b8c7d-l2w8j", 6, "Warning", "2m", "Back-off restarting failed container checkout in pod checkout-worker-5f9b8c7d-l2w8j_production", now - 120),
        make_event("staging", "FailedScheduling", "Pod/preview-web-9c4d2e1f-m8x3a", 2, "Warning", "2m", "0/4 nodes are available: 4 Insufficient nvidia.com/gpu.", now - 140),
        make_event("production", "ScaledReplicaSet", "Deployment/api-gateway", 1, "Normal", "18h", "Scaled up replica set api-gateway-7d9f4c8b6 to 3 from 2", now - 18 * 3600),
        make_event("production", "Pulled", "Pod/api-gateway-7d9f4c8b6-xk2lp", 1, "Normal", "18h", "Successfully pulled image \"ghcr.io/qubit/api-gateway:v2.14.3\" in 1.18s", now - 18 * 3600),
        make_event("observability", "Started", "Pod/prometheus-server-0", 1, "Normal", "11d", "Started container prometheus", now - 11 * 86400),
    ];

    let overview = ClusterOverview {
        context_name: "qubit-demo (sandbox)".into(),
        api_server: "https://k8s.qubit.internal:6443".into(),
        k8s_version: "v1.32.4-eks-a737599".into(),
        latency_ms: 11,
        nodes_ready: 4,
        nodes_total: 4,
        pods_running: 11,
        pods_pending: 1,
        pods_failed: 1,
        pods_succeeded: 1,
        pods_total: pods.len(),
        deployments_ready: 4,
        deployments_total: deployments.len(),
        daemonsets_ready: 3,
        daemonsets_total: 3,
        statefulsets_ready: 3,
        statefulsets_total: statefulsets.len(),
        services_total: services.len(),
        ingresses_total: ingresses.len(),
        helm_total: helm.len(),
        crds_total: crds.len(),
        namespaces_total: namespaces.len(),
        cpu_capacity_cores: 72.0,
        mem_capacity_gib: 288.0,
        warning_events: 2,
        is_demo: true,
    };

    resources.insert(ResourceKind::Nodes, nodes);
    resources.insert(ResourceKind::Namespaces, namespaces);
    resources.insert(ResourceKind::Pods, pods);
    resources.insert(ResourceKind::Deployments, deployments);
    resources.insert(ResourceKind::StatefulSets, statefulsets);
    resources.insert(ResourceKind::Services, services);
    resources.insert(ResourceKind::Ingresses, ingresses);
    resources.insert(ResourceKind::ConfigMaps, configmaps);
    resources.insert(ResourceKind::Secrets, secrets);
    resources.insert(ResourceKind::HelmReleases, helm);
    resources.insert(ResourceKind::Crds, crds);
    resources.insert(ResourceKind::ArgoApps, crate::argo::demo_rows());
    resources.insert(ResourceKind::Events, events);

    let mut snap = ClusterSnapshot {
        overview,
        namespaces: ns_names.into_iter().map(String::from).collect(),
        resources,
        fetched_at: Some(Utc::now()),
        warnings: vec![],
    };
    crate::kb_demo::enrich(&mut snap);
    snap
}

pub fn demo_logs_for_pod(pod: &str) -> Vec<String> {
    vec![
        format!("2026-12-03T16:14:02.104Z INFO  booting {pod} pid=1 arch=arm64 runtime=tokio-1.44"),
        format!("2026-12-03T16:14:02.218Z INFO  loaded TLS certificates from /var/run/secrets/kubernetes.io/serviceaccount"),
        format!("2026-12-03T16:14:02.410Z INFO  listening on 0.0.0.0:8443 (h2 + http/1.1) metrics=:9102"),
        format!("2026-12-03T16:15:11.003Z INFO  GET  /v1/sessions                    200  11.4ms"),
        format!("2026-12-03T16:15:11.842Z INFO  POST /v1/multiplexer/attach          200   8.1ms"),
        format!("2026-12-03T16:16:04.229Z WARN  slow query sessions_by_cluster        312.8ms"),
        format!("2026-12-03T16:16:48.912Z INFO  GET  /v1/healthz                     200   0.9ms"),
        format!("2026-12-03T16:17:20.440Z INFO  POST /v1/sync/stream                 200  19.2ms"),
        format!("2026-12-03T16:18:01.771Z WARN  upstream retry attempt=1/3 target=postgres-primary:5432"),
        format!("2026-12-03T16:18:01.904Z INFO  upstream recovered latency=4.2ms"),
        format!("2026-12-03T16:19:14.082Z ERROR failed to acquire stripe idempotency lock: context deadline exceeded"),
        format!("2026-12-03T16:19:15.310Z INFO  backoff retry succeeded batch_size=24 duration=14.6ms"),
        format!("2026-12-03T16:19:32.991Z INFO  ready=true active_streams=148 rss=84.2MiB"),
    ]
}

fn make_node(name: &str, roles: &str, ver: &str, cpu: &str, mem: &str, _ip: &str, status: &str, age: &str, ts: i64) -> ResourceRow {
    let seed = name.bytes().fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    let usage = ResourceUsage {
        cpu_pct: (24 + (seed % 52)) as f32,
        disk_pct: (31 + ((seed / 7) % 44)) as f32,
        mem_pct: (38 + ((seed / 13) % 48)) as f32,
        cpu_cores: ((24 + (seed % 52)) as f32) * 0.08,
        disk_gib: ((31 + ((seed / 7) % 44)) as f32) * 2.0,
        mem_gib: ((38 + ((seed / 13) % 48)) as f32) * 0.32,
    };
    let usage_text = format!("{:.0}% / {:.0}% / {:.0}%", usage.cpu_pct, usage.disk_pct, usage.mem_pct);
    ResourceRow {
        uid: format!("node-{name}"),
        kind: ResourceKind::Nodes,
        name: name.into(),
        namespace: None,
        status: status.into(),
        subtitle: ver.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![roles.into(), ver.into(), format!("{cpu} vCPU"), mem.into(), usage_text, status.into(), age.into()],
        usage: Some(usage),
        labels: vec![
            ("kubernetes.io/arch".into(), "arm64".into()),
            ("kubernetes.io/os".into(), "linux".into()),
            ("topology.kubernetes.io/zone".into(), "us-west-1a".into()),
        ],
        annotations: vec![],
        containers: vec![],
        conditions: vec![
            ConditionSummary { type_: "Ready".into(), status: "True".into(), reason: "KubeletReady".into(), message: "kubelet is posting ready status".into() },
            ConditionSummary { type_: "MemoryPressure".into(), status: "False".into(), reason: "KubeletHasSufficientMemory".into(), message: "kubelet has sufficient memory available".into() },
            ConditionSummary { type_: "DiskPressure".into(), status: "False".into(), reason: "KubeletHasNoDiskPressure".into(), message: "kubelet has no disk pressure".into() },
        ],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": { "name": name, "labels": { "kubernetes.io/arch": "arm64", "kubernetes.io/os": "linux" } },
            "status": {
                "capacity": { "cpu": cpu, "memory": mem },
                "nodeInfo": { "kubeletVersion": ver, "osImage": "Amazon Linux 2023" }
            }
        }),
    }
}

fn make_pod(name: &str, ns: &str, ready: &str, restarts: i32, node: &str, ip: &str, status: &str, age: &str, image: &str, ts: i64) -> ResourceRow {
    let is_ready = ready.starts_with('1') || ready.starts_with('2');
    let seed = name.bytes().fold(0usize, |acc, b| acc.wrapping_mul(37).wrapping_add(b as usize));
    let usage = if status == "Running" {
        ResourceUsage {
            cpu_pct: (8 + (seed % 64)) as f32,
            disk_pct: (5 + ((seed / 5) % 48)) as f32,
            mem_pct: (18 + ((seed / 11) % 62)) as f32,
            cpu_cores: ((8 + (seed % 64)) as f32) * 0.01,
            disk_gib: ((5 + ((seed / 5) % 48)) as f32) * 0.02,
            mem_gib: ((18 + ((seed / 11) % 62)) as f32) * 0.01,
        }
    } else {
        ResourceUsage::default()
    };
    let usage_text = format!("{:.0}% / {:.0}% / {:.0}%", usage.cpu_pct, usage.disk_pct, usage.mem_pct);
    ResourceRow {
        uid: format!("pod-{ns}-{name}"),
        kind: ResourceKind::Pods,
        name: name.into(),
        namespace: Some(ns.into()),
        status: status.into(),
        subtitle: image.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![
            restarts.to_string(),
            node.into(),
            usage_text,
            format!("{status} | {ready}"),
            age.into(),
        ],
        usage: Some(usage),
        labels: vec![
            ("app.kubernetes.io/name".into(), name.split('-').next().unwrap_or(name).into()),
            ("app.kubernetes.io/part-of".into(), "qubit".into()),
            ("env".into(), ns.into()),
        ],
        annotations: vec![("prometheus.io/scrape".into(), "true".into())],
        containers: vec![
            ContainerSummary {
                name: name.split('-').next().unwrap_or("app").into(),
                image: image.into(),
                ready: is_ready,
                restarts,
                state: status.into(),
                reason: if restarts > 0 { "CrashLoopBackOff".into() } else { "Started".into() },
                cpu_req: "250m".into(),
                mem_req: "256Mi".into(),
                cpu_lim: "1000m".into(),
                mem_lim: "1Gi".into(),
                ports: vec!["8443/TCP".into(), "9102/TCP".into()],
            },
            ContainerSummary {
                name: "envoy-sidecar".into(),
                image: "envoyproxy/envoy:v1.31.2".into(),
                ready: is_ready,
                restarts: 0,
                state: "Running".into(),
                reason: "Started".into(),
                cpu_req: "50m".into(),
                mem_req: "64Mi".into(),
                cpu_lim: "250m".into(),
                mem_lim: "256Mi".into(),
                ports: vec!["15001/TCP".into()],
            },
        ],
        conditions: vec![
            ConditionSummary { type_: "Initialized".into(), status: "True".into(), reason: "PodInitialized".into(), message: String::new() },
            ConditionSummary { type_: "Ready".into(), status: if is_ready { "True" } else { "False" }.into(), reason: status.into(), message: String::new() },
            ConditionSummary { type_: "PodScheduled".into(), status: if node != "—" { "True" } else { "False" }.into(), reason: "Scheduled".into(), message: format!("Assigned to {node}") },
        ],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: Some(if name.ends_with("-0") || name.ends_with("-1") {
            let sts = name.rsplit_once('-').map(|(a, _)| a).unwrap_or(name);
            format!("StatefulSet/{sts}")
        } else if name.starts_with("ingress-nginx-controller-") {
            "DaemonSet/ingress-nginx-controller".into()
        } else if name.starts_with("billing-reconciler-") {
            format!("Job/{}", name.rsplit_once('-').map(|(a, _)| a).unwrap_or(name))
        } else {
            format!("ReplicaSet/{}", name.rsplit_once('-').map(|(a, _)| a).unwrap_or(name))
        }),
        event_message: None,
        crd_meta: None,
        raw_json: json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": name, "namespace": ns, "labels": { "env": ns } },
            "spec": {
                "nodeName": node,
                "containers": [{ "name": name.split('-').next().unwrap_or("app"), "image": image }]
            },
            "status": { "phase": status, "podIP": ip }
        }),
    }
}

fn make_deploy(name: &str, ns: &str, desired: i32, ready: i32, strategy: &str, age: &str, image: &str, ts: i64) -> ResourceRow {
    let status = if ready == desired { "Available" } else if ready == 0 { "Degraded" } else { "Progressing" };
    ResourceRow {
        uid: format!("deploy-{ns}-{name}"),
        kind: ResourceKind::Deployments,
        name: name.into(),
        namespace: Some(ns.into()),
        status: status.into(),
        subtitle: image.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![format!("{ready}/{desired}"), desired.to_string(), ready.to_string(), strategy.into(), status.into(), age.into()],
        usage: None,
        labels: vec![("app".into(), name.into())],
        annotations: vec![("deployment.kubernetes.io/revision".into(), "14".into())],
        containers: vec![ContainerSummary { name: name.into(), image: image.into(), ready: ready == desired, restarts: 0, state: status.into(), ..Default::default() }],
        conditions: vec![ConditionSummary { type_: "Available".into(), status: if ready == desired { "True" } else { "False" }.into(), reason: "MinimumReplicasAvailable".into(), message: format!("{ready} of {desired} replicas available") }],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: Some(desired),
        replicas_ready: Some(ready),
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": { "name": name, "namespace": ns },
            "spec": { "replicas": desired, "strategy": { "type": strategy } },
            "status": { "readyReplicas": ready, "availableReplicas": ready }
        }),
    }
}

fn make_sts(name: &str, ns: &str, desired: i32, ready: i32, svc: &str, age: &str, ts: i64) -> ResourceRow {
    let status = if ready == desired { "Ready" } else { "Progressing" };
    ResourceRow {
        uid: format!("sts-{ns}-{name}"),
        kind: ResourceKind::StatefulSets,
        name: name.into(),
        namespace: Some(ns.into()),
        status: status.into(),
        subtitle: svc.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![format!("{ready}/{desired}"), svc.into(), status.into(), age.into()],
        usage: None,
        labels: vec![("app".into(), name.into())],
        annotations: vec![],
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: Some(desired),
        replicas_ready: Some(ready),
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: json!({
            "apiVersion": "apps/v1",
            "kind": "StatefulSet",
            "metadata": { "name": name, "namespace": ns },
            "spec": { "replicas": desired, "serviceName": svc }
        }),
    }
}

/// `"443:8443/TCP, 80:8080/TCP"` → a Service's `spec.ports`.
fn demo_ports(spec: &str) -> serde_json::Value {
    spec.split(',')
        .filter_map(|p| {
            let p = p.trim().trim_end_matches("/TCP");
            let (port, target) = p.split_once(':').unwrap_or((p, p));
            Some(json!({ "port": port.parse::<u16>().ok()?, "targetPort": target.parse::<u16>().ok()?, "protocol": "TCP" }))
        })
        .collect()
}

fn make_service(name: &str, ns: &str, ty: &str, cip: &str, eip: &str, ports: &str, age: &str, ts: i64) -> ResourceRow {
    ResourceRow {
        uid: format!("svc-{ns}-{name}"),
        kind: ResourceKind::Services,
        name: name.into(),
        namespace: Some(ns.into()),
        status: ty.into(),
        subtitle: ports.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![ty.into(), cip.into(), eip.into(), ports.into(), age.into()],
        usage: None,
        labels: vec![("app".into(), name.into())],
        annotations: vec![],
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: json!({
            "apiVersion": "v1",
            "kind": "Service",
            "metadata": { "name": name, "namespace": ns },
            "spec": { "type": ty, "clusterIP": cip, "selector": { "app": name }, "ports": demo_ports(ports) }
        }),
    }
}

fn make_helm(name: &str, ns: &str, chart: &str, app_ver: &str, rev: &str, status: &str, age: &str, ts: i64) -> ResourceRow {
    ResourceRow {
        uid: format!("helm-{ns}-{name}"),
        kind: ResourceKind::HelmReleases,
        name: name.into(),
        namespace: Some(ns.into()),
        status: status.into(),
        subtitle: chart.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![chart.into(), app_ver.into(), rev.into(), status.into(), age.into()],
        usage: None,
        labels: vec![("owner".into(), "helm".into())],
        annotations: vec![],
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: None,
        raw_json: json!({
            "name": name,
            "namespace": ns,
            "version": rev,
            "info": { "status": status },
            "chart": { "metadata": { "chart": chart, "appVersion": app_ver } }
        }),
    }
}

fn make_crd(name: &str, group: &str, kind: &str, plural: &str, ver: &str, namespaced: bool, age: &str, ts: i64) -> ResourceRow {
    ResourceRow {
        uid: format!("crd-{name}"),
        kind: ResourceKind::Crds,
        name: name.into(),
        namespace: None,
        status: "Established".into(),
        subtitle: format!("{group}/{ver}"),
        age: age.into(),
        created_ts: ts,
        cells: vec![group.into(), kind.into(), if namespaced { "Namespaced" } else { "Cluster" }.into(), ver.into(), age.into()],
        usage: None,
        labels: vec![],
        annotations: vec![],
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: None,
        crd_meta: Some(CrdMeta { group: group.into(), version: ver.into(), plural: plural.into(), kind: kind.into(), namespaced }),
        raw_json: json!({
            "apiVersion": "apiextensions.k8s.io/v1",
            "kind": "CustomResourceDefinition",
            "metadata": { "name": name },
            "spec": { "group": group, "scope": if namespaced { "Namespaced" } else { "Cluster" }, "names": { "kind": kind, "plural": plural } }
        }),
    }
}

fn make_event(ns: &str, reason: &str, obj: &str, count: i32, ty: &str, age: &str, msg: &str, ts: i64) -> ResourceRow {
    ResourceRow {
        uid: format!("evt-{ns}-{reason}-{obj}"),
        kind: ResourceKind::Events,
        name: format!("{reason} · {obj}"),
        namespace: Some(ns.into()),
        status: ty.into(),
        subtitle: msg.into(),
        age: age.into(),
        created_ts: ts,
        cells: vec![reason.into(), obj.into(), count.to_string(), ty.into(), age.into()],
        usage: None,
        labels: vec![],
        annotations: vec![],
        containers: vec![],
        conditions: vec![],
        kv_data: vec![],
        is_secret: false,
        replicas_desired: None,
        replicas_ready: None,
        owner: None,
        event_message: Some(msg.into()),
        crd_meta: None,
        raw_json: json!({
            "apiVersion": "v1",
            "kind": "Event",
            "type": ty,
            "reason": reason,
            "message": msg,
            "count": count,
            "involvedObject": { "name": obj, "namespace": ns }
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_rows_match_column_definitions() {
        let snap = demo_snapshot();
        for (kind, rows) in &snap.resources {
            let cols = kind.columns();
            assert!(
                !cols.iter().any(|(name, _)| *name == "Namespace"),
                "{kind:?} still has a Namespace column"
            );
            for row in rows {
                assert_eq!(
                    row.cells.len(),
                    cols.len(),
                    "{kind:?} row `{}` has {} cells but {} columns",
                    row.name,
                    row.cells.len(),
                    cols.len()
                );
            }
        }
    }
}
