//! Fills in the demo cluster's relationships so Xray, Checks, Describe and Permissions have
//! something real to show: full pod specs (owners, service accounts, volumes, probes,
//! resources), workload selectors, ReplicaSets, DaemonSets, a CronJob and its Job, Endpoints,
//! service accounts, RBAC, volumes, autoscalers and network policies. Only kinds the base demo
//! leaves empty are added, so other demo additions win.

use crate::types::*;
use chrono::Utc;
use serde_json::{Value, json};

pub fn enrich(snap: &mut ClusterSnapshot) {
    patch_pods(snap);
    patch_deployments(snap);
    patch_statefulsets(snap);
    patch_services(snap);
    patch_ingresses(snap);
    add_missing(snap, ResourceKind::ReplicaSets, replicasets());
    add_missing(snap, ResourceKind::DaemonSets, daemonsets());
    add_missing(snap, ResourceKind::Jobs, jobs());
    add_missing(snap, ResourceKind::CronJobs, cronjobs());
    add_missing(snap, ResourceKind::Endpoints, endpoints(snap));
    add_missing(
        snap,
        ResourceKind::ServiceAccounts,
        service_accounts(&snap.namespaces),
    );
    add_missing(snap, ResourceKind::Roles, roles());
    add_missing(snap, ResourceKind::ClusterRoles, cluster_roles());
    add_missing(snap, ResourceKind::RoleBindings, role_bindings());
    add_missing(
        snap,
        ResourceKind::ClusterRoleBindings,
        cluster_role_bindings(),
    );
    add_missing(snap, ResourceKind::Pvcs, pvcs());
    add_missing(snap, ResourceKind::Pvs, pvs());
    add_missing(snap, ResourceKind::StorageClasses, storage_classes());
    add_missing(snap, ResourceKind::Hpas, hpas());
    add_missing(snap, ResourceKind::NetworkPolicies, network_policies());
    extend_named(snap, ResourceKind::ConfigMaps, configmaps());
    extend_named(snap, ResourceKind::Secrets, secrets());
    extend_named(snap, ResourceKind::Services, extra_services());
    snap.overview.services_total = snap.rows(ResourceKind::Services).len();
}

fn add_missing(snap: &mut ClusterSnapshot, kind: ResourceKind, rows: Vec<ResourceRow>) {
    let slot = snap.resources.entry(kind).or_default();
    if slot.is_empty() {
        *slot = rows;
    }
}

fn extend_named(snap: &mut ClusterSnapshot, kind: ResourceKind, rows: Vec<ResourceRow>) {
    let slot = snap.resources.entry(kind).or_default();
    for r in rows {
        if !slot
            .iter()
            .any(|x| x.name == r.name && x.namespace == r.namespace)
        {
            slot.push(r);
        }
    }
}

fn ts(days: f64) -> (String, i64, String) {
    let t = Utc::now() - chrono::Duration::seconds((days * 86_400.0) as i64);
    let (age, _) = format_age(Some(t));
    (age, t.timestamp(), t.to_rfc3339())
}

/// A row whose labels, annotations and conditions come from its raw object.
fn mk(
    kind: ResourceKind,
    raw: Value,
    status: &str,
    days: f64,
    mut cells: Vec<String>,
) -> ResourceRow {
    let (age, created_ts, stamp) = ts(days);
    let mut raw = raw;
    raw["metadata"]["creationTimestamp"] = json!(stamp);
    let name = raw
        .pointer("/metadata/name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let namespace = raw
        .pointer("/metadata/namespace")
        .and_then(|v| v.as_str())
        .map(String::from);
    raw["metadata"]["uid"] = json!(format!(
        "demo-{}-{}-{}",
        kind.kubectl_name(),
        namespace.as_deref().unwrap_or(""),
        name
    ));
    let pairs = |p: &str| -> Vec<(String, String)> {
        raw.pointer(p)
            .and_then(|v| v.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    if let Some(last) = cells.last_mut()
        && last == "AGE"
    {
        *last = age.clone();
    }
    let owner = raw.pointer("/metadata/ownerReferences/0").map(|o| {
        format!(
            "{}/{}",
            o["kind"].as_str().unwrap_or(""),
            o["name"].as_str().unwrap_or("")
        )
    });
    ResourceRow {
        uid: format!(
            "kbdemo-{}-{}-{}",
            kind.kubectl_name(),
            namespace.as_deref().unwrap_or(""),
            name
        ),
        kind,
        name,
        namespace,
        status: status.into(),
        subtitle: String::new(),
        age,
        created_ts,
        cells,
        usage: None,
        labels: pairs("/metadata/labels"),
        annotations: pairs("/metadata/annotations"),
        containers: Vec::new(),
        conditions: Vec::new(),
        kv_data: Vec::new(),
        is_secret: kind == ResourceKind::Secrets,
        replicas_desired: None,
        replicas_ready: None,
        owner,
        event_message: None,
        crd_meta: None,
        raw_json: raw,
    }
}

fn owner_ref(kind: &str, name: &str, api: &str) -> Value {
    json!([{ "apiVersion": api, "kind": kind, "name": name, "controller": true, "uid": format!("demo-{kind}-{name}") }])
}

// ---------- Workloads ----------

struct PodPlan {
    prefix: &'static str,
    app: &'static str,
    owner_kind: &'static str,
    owner_name: &'static str,
    sa: &'static str,
    volumes: Value,
    probes: bool,
    security: Value,
    init_image: Option<&'static str>,
}

fn plans() -> Vec<PodPlan> {
    let none = Value::Null;
    vec![
        PodPlan {
            prefix: "api-gateway-7d9f4c8b6-",
            app: "api-gateway",
            owner_kind: "ReplicaSet",
            owner_name: "api-gateway-7d9f4c8b6",
            sa: "api-gateway",
            volumes: json!([{ "name": "config", "configMap": { "name": "api-gateway-config" } }, { "name": "tls", "secret": { "secretName": "api-gateway-tls" } }]),
            probes: true,
            security: json!({ "runAsNonRoot": true, "runAsUser": 10001, "allowPrivilegeEscalation": false }),
            init_image: None,
        },
        PodPlan {
            prefix: "search-indexer-",
            app: "search-indexer",
            owner_kind: "ReplicaSet",
            owner_name: "search-indexer-6b8d9f4c",
            sa: "default",
            volumes: json!([]),
            probes: false,
            security: none.clone(),
            init_image: Some("busybox:latest"),
        },
        PodPlan {
            prefix: "checkout-worker-",
            app: "checkout-worker",
            owner_kind: "ReplicaSet",
            owner_name: "checkout-worker-5f9b8c7d",
            sa: "default",
            volumes: json!([{ "name": "stripe", "secret": { "secretName": "checkout-stripe" } }]),
            probes: true,
            security: json!({ "runAsNonRoot": true }),
            init_image: None,
        },
        PodPlan {
            prefix: "billing-reconciler-",
            app: "billing-reconciler",
            owner_kind: "Job",
            owner_name: "billing-reconciler-289102",
            sa: "default",
            volumes: json!([]),
            probes: false,
            security: json!({ "runAsNonRoot": true }),
            init_image: None,
        },
        PodPlan {
            prefix: "postgres-",
            app: "postgres-cluster",
            owner_kind: "StatefulSet",
            owner_name: "postgres-cluster",
            sa: "default",
            volumes: json!([{ "name": "data", "persistentVolumeClaim": { "claimName": "data-postgres-cluster-0" } }, { "name": "creds", "secret": { "secretName": "postgres-credentials" } }]),
            probes: true,
            security: json!({ "runAsUser": 26, "runAsNonRoot": true }),
            init_image: None,
        },
        PodPlan {
            prefix: "redis-cluster-",
            app: "redis-cluster",
            owner_kind: "StatefulSet",
            owner_name: "redis-cluster",
            sa: "default",
            volumes: json!([{ "name": "data", "persistentVolumeClaim": { "claimName": "redis-data-redis-cluster-0" } }]),
            probes: true,
            security: none.clone(),
            init_image: None,
        },
        PodPlan {
            prefix: "preview-web-",
            app: "preview-web",
            owner_kind: "ReplicaSet",
            owner_name: "preview-web-9c4d2e1f",
            sa: "default",
            volumes: json!([]),
            probes: false,
            security: none.clone(),
            init_image: None,
        },
        PodPlan {
            prefix: "coredns-",
            app: "coredns",
            owner_kind: "ReplicaSet",
            owner_name: "coredns-7db6d8ff4d",
            sa: "coredns",
            volumes: json!([{ "name": "config-volume", "configMap": { "name": "coredns" } }]),
            probes: true,
            security: json!({ "allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true, "runAsNonRoot": true }),
            init_image: None,
        },
        PodPlan {
            prefix: "prometheus-server-",
            app: "prometheus-server",
            owner_kind: "StatefulSet",
            owner_name: "prometheus-server",
            sa: "prometheus",
            volumes: json!([{ "name": "config", "configMap": { "name": "prometheus-config" } }, { "name": "data", "persistentVolumeClaim": { "claimName": "prometheus-data-prometheus-server-0" } }]),
            probes: true,
            security: json!({ "runAsNonRoot": true, "runAsUser": 65534 }),
            init_image: None,
        },
        PodPlan {
            prefix: "ingress-nginx-controller-",
            app: "ingress-nginx",
            owner_kind: "DaemonSet",
            owner_name: "ingress-nginx-controller",
            sa: "ingress-nginx",
            volumes: json!([]),
            probes: true,
            security: json!({ "privileged": true, "capabilities": { "add": ["NET_BIND_SERVICE"] } }),
            init_image: None,
        },
        PodPlan {
            prefix: "cert-manager-",
            app: "cert-manager",
            owner_kind: "ReplicaSet",
            owner_name: "cert-manager-6c8f9b4d",
            sa: "cert-manager",
            volumes: json!([]),
            probes: true,
            security: json!({ "runAsNonRoot": true }),
            init_image: None,
        },
    ]
}

fn owner_api(kind: &str) -> &'static str {
    match kind {
        "Job" => "batch/v1",
        _ => "apps/v1",
    }
}

fn patch_pods(snap: &mut ClusterSnapshot) {
    let plans = plans();
    let Some(pods) = snap.resources.get_mut(&ResourceKind::Pods) else {
        return;
    };
    for p in pods.iter_mut() {
        let Some(plan) = plans.iter().find(|pl| p.name.starts_with(pl.prefix)) else {
            continue;
        };
        let mut volumes = plan.volumes.clone();
        // Each StatefulSet replica mounts its own claim.
        if plan.owner_kind == "StatefulSet" {
            let ord = p.name.rsplit('-').next().unwrap_or("0").to_string();
            if let Some(a) = volumes.as_array_mut() {
                for v in a.iter_mut() {
                    if let Some(c) = v.pointer_mut("/persistentVolumeClaim/claimName") {
                        let base = c
                            .as_str()
                            .unwrap_or("")
                            .rsplit_once('-')
                            .map(|(b, _)| b.to_string())
                            .unwrap_or_default();
                        *c = json!(format!("{base}-{ord}"));
                    }
                }
            }
        }
        let mounts: Vec<Value> = volumes
            .as_array()
            .map(|a| a.iter().map(|v| json!({ "name": v["name"], "mountPath": format!("/var/run/{}", v["name"].as_str().unwrap_or("vol")), "readOnly": v.get("persistentVolumeClaim").is_none() })).collect())
            .unwrap_or_default();
        let containers: Vec<Value> = p
            .containers
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut spec = json!({
                    "name": c.name,
                    "image": c.image,
                    "ports": c.ports.iter().filter_map(|pp| pp.split('/').next()?.parse::<i64>().ok()).map(|n| json!({ "containerPort": n, "protocol": "TCP" })).collect::<Vec<_>>(),
                    "resources": {
                        "requests": { "cpu": c.cpu_req, "memory": c.mem_req },
                        "limits": { "cpu": c.cpu_lim, "memory": c.mem_lim }
                    },
                });
                if i == 0 {
                    spec["volumeMounts"] = json!(mounts);
                    if !plan.security.is_null() {
                        spec["securityContext"] = plan.security.clone();
                    }
                }
                if plan.probes {
                    let port = c.ports.first().and_then(|pp| pp.split('/').next()?.parse::<i64>().ok()).unwrap_or(8080);
                    spec["readinessProbe"] = json!({ "httpGet": { "path": "/healthz", "port": port }, "periodSeconds": 10 });
                    if i == 0 {
                        spec["livenessProbe"] = json!({ "tcpSocket": { "port": port }, "initialDelaySeconds": 15 });
                    }
                }
                spec
            })
            .collect();
        let statuses: Vec<Value> = p
            .containers
            .iter()
            .map(|c| {
                let state = match c.state.as_str() {
                    "Running" => json!({ "running": { "startedAt": "2026-12-04T09:12:44Z" } }),
                    "Completed" => json!({ "terminated": { "reason": "Completed", "exitCode": 0 } }),
                    "Pending" => json!({ "waiting": { "reason": "ContainerCreating" } }),
                    other => json!({ "waiting": { "reason": other, "message": "back-off 5m0s restarting failed container" } }),
                };
                json!({ "name": c.name, "image": c.image, "ready": c.ready, "restartCount": c.restarts, "state": state })
            })
            .collect();
        let raw = &mut p.raw_json;
        let mut labels = raw
            .pointer("/metadata/labels")
            .cloned()
            .unwrap_or(json!({}));
        labels["app"] = json!(plan.app);
        raw["metadata"]["labels"] = labels;
        raw["metadata"]["ownerReferences"] =
            owner_ref(plan.owner_kind, plan.owner_name, owner_api(plan.owner_kind));
        raw["metadata"]["uid"] = json!(p.uid);
        raw["spec"]["serviceAccountName"] = json!(plan.sa);
        raw["spec"]["containers"] = json!(containers);
        raw["spec"]["volumes"] = volumes;
        if let Some(img) = plan.init_image {
            raw["spec"]["initContainers"] = json!([{ "name": "wait-for-postgres", "image": img, "command": ["sh", "-c", "until nc -z postgres-primary.data-platform 5432; do sleep 2; done"] }]);
        }
        raw["status"]["containerStatuses"] = json!(statuses);
        raw["status"]["qosClass"] = json!("Burstable");
        raw["status"]["conditions"] = json!(
            p.conditions
                .iter()
                .map(|c| json!({ "type": c.type_, "status": c.status, "reason": c.reason }))
                .collect::<Vec<_>>()
        );
        if !p.labels.iter().any(|(k, _)| k == "app") {
            p.labels.push(("app".into(), plan.app.into()));
        }
    }
}

fn template(app: &str, sa: &str, image: &str, volumes: Value) -> Value {
    json!({
        "metadata": { "labels": { "app": app } },
        "spec": {
            "serviceAccountName": sa,
            "containers": [{ "name": app, "image": image, "resources": { "requests": { "cpu": "250m", "memory": "256Mi" }, "limits": { "cpu": "1", "memory": "1Gi" } } }],
            "volumes": volumes
        }
    })
}

fn patch_deployments(snap: &mut ClusterSnapshot) {
    let plans = plans();
    let Some(rows) = snap.resources.get_mut(&ResourceKind::Deployments) else {
        return;
    };
    for d in rows.iter_mut() {
        let plan = plans.iter().find(|p| p.app == d.name);
        let image = d.subtitle.clone();
        let raw = &mut d.raw_json;
        raw["metadata"]["labels"] = json!({ "app": d.name });
        raw["metadata"]["uid"] = json!(d.uid);
        raw["spec"]["selector"] = json!({ "matchLabels": { "app": d.name } });
        raw["spec"]["template"] = template(
            &d.name,
            plan.map(|p| p.sa).unwrap_or("default"),
            &image,
            plan.map(|p| p.volumes.clone()).unwrap_or(json!([])),
        );
        let desired = d.replicas_desired.unwrap_or(1);
        let ready = d.replicas_ready.unwrap_or(0);
        raw["status"]["replicas"] = json!(desired);
        raw["status"]["updatedReplicas"] = json!(desired);
        raw["status"]["unavailableReplicas"] = json!((desired - ready).max(0));
        raw["status"]["conditions"] = json!([
            { "type": "Available", "status": if ready >= desired { "True" } else { "False" }, "reason": if ready >= desired { "MinimumReplicasAvailable" } else { "MinimumReplicasUnavailable" } },
            { "type": "Progressing", "status": "True", "reason": "NewReplicaSetAvailable" }
        ]);
    }
}

fn patch_statefulsets(snap: &mut ClusterSnapshot) {
    let Some(rows) = snap.resources.get_mut(&ResourceKind::StatefulSets) else {
        return;
    };
    for s in rows.iter_mut() {
        let (sa, claim, cm) = match s.name.as_str() {
            "postgres-cluster" => ("default", Some("data"), None),
            "redis-cluster" => ("default", Some("redis-data"), None),
            "prometheus-server" => (
                "prometheus",
                Some("prometheus-data"),
                Some("prometheus-config"),
            ),
            _ => ("default", None, None),
        };
        let image = match s.name.as_str() {
            "postgres-cluster" => "postgres:16.4-alpine",
            "redis-cluster" => "redis:7.4-alpine",
            _ => "prom/prometheus:v2.54.1",
        };
        let vols = cm
            .map(|c| json!([{ "name": "config", "configMap": { "name": c } }]))
            .unwrap_or(json!([]));
        let raw = &mut s.raw_json;
        raw["metadata"]["labels"] = json!({ "app": s.name });
        raw["metadata"]["uid"] = json!(s.uid);
        raw["spec"]["selector"] = json!({ "matchLabels": { "app": s.name } });
        raw["spec"]["template"] = template(&s.name, sa, image, vols);
        if let Some(c) = claim {
            raw["spec"]["volumeClaimTemplates"] = json!([{ "metadata": { "name": c }, "spec": { "accessModes": ["ReadWriteOnce"], "resources": { "requests": { "storage": "50Gi" } } } }]);
        }
        raw["status"]["replicas"] = json!(s.replicas_desired.unwrap_or(1));
        raw["status"]["readyReplicas"] = json!(s.replicas_ready.unwrap_or(0));
    }
}

fn patch_services(snap: &mut ClusterSnapshot) {
    let Some(rows) = snap.resources.get_mut(&ResourceKind::Services) else {
        return;
    };
    for s in rows.iter_mut() {
        let app = match s.name.as_str() {
            "postgres-primary" => "postgres-cluster",
            other => other,
        };
        let ports: Vec<Value> = s
            .subtitle
            .split(", ")
            .filter_map(|p| {
                let (port, target) = match p.split('/').next()?.split_once(':') {
                    Some((a, b)) => (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?),
                    None => {
                        let n = p.split('/').next()?.parse::<i64>().ok()?;
                        (n, n)
                    }
                };
                Some(json!({ "port": port, "targetPort": target, "protocol": "TCP" }))
            })
            .collect();
        let raw = &mut s.raw_json;
        raw["metadata"]["labels"] = json!({ "app": app });
        raw["metadata"]["uid"] = json!(s.uid);
        raw["spec"]["selector"] = json!({ "app": app });
        raw["spec"]["ports"] = json!(ports);
        raw["spec"]["sessionAffinity"] = json!("None");
        if s.status == "LoadBalancer" {
            raw["status"]["loadBalancer"] =
                json!({ "ingress": [{ "hostname": s.cells.get(2).cloned().unwrap_or_default() }] });
        }
    }
}

fn extra_services() -> Vec<ResourceRow> {
    vec![mk(
        ResourceKind::Services,
        json!({ "apiVersion": "v1", "kind": "Service", "metadata": { "name": "legacy-billing", "namespace": "production", "labels": { "app": "legacy-billing" } },
            "spec": { "type": "ClusterIP", "clusterIP": "172.20.77.31", "selector": { "app": "legacy-billing" }, "ports": [{ "port": 8080, "targetPort": 8080, "protocol": "TCP" }] } }),
        "ClusterIP",
        64.0,
        vec![
            "ClusterIP".into(),
            "172.20.77.31".into(),
            "—".into(),
            "8080/TCP".into(),
            "AGE".into(),
        ],
    )]
}

fn patch_ingresses(snap: &mut ClusterSnapshot) {
    let Some(rows) = snap.resources.get_mut(&ResourceKind::Ingresses) else {
        return;
    };
    for i in rows.iter_mut() {
        if i.name != "api-public" {
            continue;
        }
        let raw = &mut i.raw_json;
        raw["spec"]["tls"] =
            json!([{ "hosts": ["api.qubit.dev"], "secretName": "api-qubit-dev-tls" }]);
        raw["spec"]["rules"] = json!([
            { "host": "api.qubit.dev", "http": { "paths": [{ "path": "/", "pathType": "Prefix", "backend": { "service": { "name": "api-gateway", "port": { "number": 443 } } } }] } },
            { "host": "console.qubit.dev", "http": { "paths": [{ "path": "/", "pathType": "Prefix", "backend": { "service": { "name": "console-web", "port": { "number": 80 } } } }] } }
        ]);
        raw["status"]["loadBalancer"] =
            json!({ "ingress": [{ "hostname": "a8f4c1.elb.amazonaws.com" }] });
    }
}

fn replicasets() -> Vec<ResourceRow> {
    let rs = |name: &str, ns: &str, app: &str, image: &str, desired: i64, ready: i64, days: f64| {
        let status = if desired == 0 {
            "Scaled Down"
        } else if ready >= desired {
            "Ready"
        } else {
            "Progressing"
        };
        let mut r = mk(
            ResourceKind::ReplicaSets,
            json!({ "apiVersion": "apps/v1", "kind": "ReplicaSet",
                "metadata": { "name": name, "namespace": ns, "labels": { "app": app }, "ownerReferences": owner_ref("Deployment", app, "apps/v1") },
                "spec": { "replicas": desired, "selector": { "matchLabels": { "app": app } }, "template": template(app, "default", image, json!([])) },
                "status": { "replicas": desired, "readyReplicas": ready, "availableReplicas": ready } }),
            status,
            days,
            vec![
                desired.to_string(),
                desired.to_string(),
                ready.to_string(),
                status.into(),
                "AGE".into(),
            ],
        );
        r.replicas_desired = Some(desired as i32);
        r.replicas_ready = Some(ready as i32);
        r
    };
    vec![
        rs(
            "api-gateway-7d9f4c8b6",
            "production",
            "api-gateway",
            "ghcr.io/qubit/api-gateway:v2.14.3",
            3,
            3,
            0.75,
        ),
        rs(
            "api-gateway-5c47b9d8f",
            "production",
            "api-gateway",
            "ghcr.io/qubit/api-gateway:v2.14.2",
            0,
            0,
            9.0,
        ),
        rs(
            "search-indexer-6b8d9f4c",
            "production",
            "search-indexer",
            "ghcr.io/qubit/indexer:v1.9.0",
            2,
            2,
            3.0,
        ),
        rs(
            "checkout-worker-5f9b8c7d",
            "production",
            "checkout-worker",
            "ghcr.io/qubit/checkout:v4.2.1",
            2,
            1,
            4.0,
        ),
        rs(
            "preview-web-9c4d2e1f",
            "staging",
            "preview-web",
            "ghcr.io/qubit/web:pr-812",
            1,
            0,
            0.002,
        ),
        rs(
            "coredns-7db6d8ff4d",
            "kube-system",
            "coredns",
            "registry.k8s.io/coredns/coredns:v1.11.3",
            2,
            2,
            30.0,
        ),
        rs(
            "cert-manager-6c8f9b4d",
            "cert-manager",
            "cert-manager",
            "quay.io/jetstack/cert-manager-controller:v1.16.1",
            1,
            1,
            25.0,
        ),
    ]
}

fn daemonsets() -> Vec<ResourceRow> {
    let ds = |name: &str, ns: &str, sa: &str, image: &str, days: f64| {
        mk(
            ResourceKind::DaemonSets,
            json!({ "apiVersion": "apps/v1", "kind": "DaemonSet",
                "metadata": { "name": name, "namespace": ns, "labels": { "app": if name == "ingress-nginx-controller" { "ingress-nginx" } else { name } } },
                "spec": { "selector": { "matchLabels": { "app": if name == "ingress-nginx-controller" { "ingress-nginx" } else { name } } }, "template": template(name, sa, image, json!([])) },
                "status": { "desiredNumberScheduled": 4, "currentNumberScheduled": 4, "updatedNumberScheduled": 4, "numberAvailable": 4, "numberReady": 4, "numberMisscheduled": 0 } }),
            "Ready",
            days,
            vec![
                "4".into(),
                "4".into(),
                "4".into(),
                "Ready".into(),
                "AGE".into(),
            ],
        )
    };
    vec![
        ds(
            "ingress-nginx-controller",
            "ingress-nginx",
            "ingress-nginx",
            "registry.k8s.io/ingress-nginx/controller:v1.11.3",
            19.0,
        ),
        ds(
            "kube-proxy",
            "kube-system",
            "kube-proxy",
            "602401143452.dkr.ecr.us-west-1.amazonaws.com/eks/kube-proxy:v1.32.0",
            30.0,
        ),
        ds(
            "aws-node",
            "kube-system",
            "aws-node",
            "602401143452.dkr.ecr.us-west-1.amazonaws.com/amazon-k8s-cni:v1.19.0",
            30.0,
        ),
    ]
}

fn jobs() -> Vec<ResourceRow> {
    vec![mk(
        ResourceKind::Jobs,
        json!({ "apiVersion": "batch/v1", "kind": "Job",
            "metadata": { "name": "billing-reconciler-289102", "namespace": "production", "labels": { "app": "billing-reconciler" }, "ownerReferences": owner_ref("CronJob", "billing-reconciler", "batch/v1") },
            "spec": { "completions": 1, "parallelism": 1, "template": template("billing-reconciler", "default", "ghcr.io/qubit/billing:v3.8.0", json!([])) },
            "status": { "succeeded": 1, "startTime": "2026-12-05T08:00:00Z", "completionTime": "2026-12-05T08:01:12Z", "conditions": [{ "type": "Complete", "status": "True" }] } }),
        "Complete",
        2.0 / 24.0,
        vec!["1/1".into(), "72s".into(), "Complete".into(), "AGE".into()],
    )]
}

fn cronjobs() -> Vec<ResourceRow> {
    vec![mk(
        ResourceKind::CronJobs,
        json!({ "apiVersion": "batch/v1", "kind": "CronJob",
            "metadata": { "name": "billing-reconciler", "namespace": "production", "labels": { "app": "billing-reconciler" } },
            "spec": { "schedule": "0 */2 * * *", "concurrencyPolicy": "Forbid", "suspend": false,
                "jobTemplate": { "spec": { "template": template("billing-reconciler", "default", "ghcr.io/qubit/billing:v3.8.0", json!([])) } } },
            "status": { "lastScheduleTime": "2026-12-05T08:00:00Z" } }),
        "Active",
        40.0,
        vec![
            "0 */2 * * *".into(),
            "0".into(),
            "2h".into(),
            "Active".into(),
            "AGE".into(),
        ],
    )]
}

fn endpoints(snap: &ClusterSnapshot) -> Vec<ResourceRow> {
    snap.rows(ResourceKind::Services)
        .iter()
        .map(|s| {
            let sel = s.raw_json.pointer("/spec/selector").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let ips: Vec<String> = snap
                .rows(ResourceKind::Pods)
                .iter()
                .filter(|p| p.namespace == s.namespace && p.status == "Running")
                .filter(|p| !sel.is_empty() && sel.iter().all(|(k, v)| p.labels.iter().any(|(lk, lv)| lk == k && Some(lv.as_str()) == v.as_str())))
                .filter_map(|p| p.raw_json.pointer("/status/podIP").and_then(|v| v.as_str()).map(String::from))
                .collect();
            let port = s.raw_json.pointer("/spec/ports/0/targetPort").cloned().unwrap_or(json!(80));
            let status = if ips.is_empty() { "NotReady" } else { "Ready" };
            let addrs = if ips.is_empty() {
                "—".to_string()
            } else {
                ips.iter().map(|ip| format!("{ip}:{port}")).collect::<Vec<_>>().join(", ")
            };
            let subsets = if ips.is_empty() {
                json!([])
            } else {
                json!([{ "addresses": ips.iter().map(|ip| json!({ "ip": ip })).collect::<Vec<_>>(), "ports": [{ "port": port }] }])
            };
            mk(
                ResourceKind::Endpoints,
                json!({ "apiVersion": "v1", "kind": "Endpoints", "metadata": { "name": s.name, "namespace": s.namespace }, "subsets": subsets }),
                status,
                ((Utc::now().timestamp() - s.created_ts) as f64 / 86_400.0).max(0.0),
                vec![addrs, status.into(), "AGE".into()],
            )
        })
        .collect()
}

fn service_accounts(namespaces: &[String]) -> Vec<ResourceRow> {
    let sa = |name: &str, ns: &str, days: f64| {
        mk(
            ResourceKind::ServiceAccounts,
            json!({ "apiVersion": "v1", "kind": "ServiceAccount", "metadata": { "name": name, "namespace": ns } }),
            "Active",
            days,
            vec!["0".into(), "AGE".into()],
        )
    };
    let mut out: Vec<ResourceRow> = namespaces
        .iter()
        .map(|ns| sa("default", ns, 42.0))
        .collect();
    for (name, ns, days) in [
        ("api-gateway", "production", 30.0),
        ("ci-deployer", "production", 60.0),
        ("legacy-batch", "staging", 90.0),
        ("coredns", "kube-system", 42.0),
        ("kube-proxy", "kube-system", 42.0),
        ("aws-node", "kube-system", 42.0),
        ("prometheus", "observability", 11.0),
        ("ingress-nginx", "ingress-nginx", 19.0),
        ("cert-manager", "cert-manager", 25.0),
    ] {
        out.push(sa(name, ns, days));
    }
    out
}

// ---------- RBAC ----------

fn rule(groups: &[&str], resources: &[&str], verbs: &[&str]) -> Value {
    json!({ "apiGroups": groups, "resources": resources, "verbs": verbs })
}

fn role_row(
    kind: ResourceKind,
    name: &str,
    ns: Option<&str>,
    rules: Vec<Value>,
    days: f64,
) -> ResourceRow {
    let (k, api) = if kind == ResourceKind::Roles {
        ("Role", "rbac.authorization.k8s.io/v1")
    } else {
        ("ClusterRole", "rbac.authorization.k8s.io/v1")
    };
    let mut meta = json!({ "name": name });
    if let Some(ns) = ns {
        meta["namespace"] = json!(ns);
    }
    let n = rules.len();
    mk(
        kind,
        json!({ "apiVersion": api, "kind": k, "metadata": meta, "rules": rules }),
        "Active",
        days,
        vec![n.to_string(), "AGE".into()],
    )
}

fn roles() -> Vec<ResourceRow> {
    vec![
        role_row(
            ResourceKind::Roles,
            "deployer",
            Some("production"),
            vec![
                rule(
                    &["apps"],
                    &["deployments", "replicasets"],
                    &["get", "list", "watch", "update", "patch"],
                ),
                rule(&[""], &["pods", "pods/log"], &["get", "list", "watch"]),
                rule(
                    &[""],
                    &["configmaps", "secrets"],
                    &["get", "list", "create", "update"],
                ),
            ],
            60.0,
        ),
        role_row(
            ResourceKind::Roles,
            "api-gateway-config-reader",
            Some("production"),
            vec![
                json!({ "apiGroups": [""], "resources": ["configmaps"], "resourceNames": ["api-gateway-config"], "verbs": ["get", "watch", "list"] }),
            ],
            30.0,
        ),
        role_row(
            ResourceKind::Roles,
            "preview-manager",
            Some("staging"),
            vec![
                rule(&["apps"], &["deployments"], &["*"]),
                rule(&[""], &["services", "pods"], &["*"]),
            ],
            50.0,
        ),
    ]
}

fn cluster_roles() -> Vec<ResourceRow> {
    vec![
        role_row(
            ResourceKind::ClusterRoles,
            "cluster-admin",
            None,
            vec![
                rule(&["*"], &["*"], &["*"]),
                json!({ "nonResourceURLs": ["*"], "verbs": ["*"] }),
            ],
            42.0,
        ),
        role_row(
            ResourceKind::ClusterRoles,
            "view",
            None,
            vec![
                rule(
                    &[""],
                    &[
                        "pods",
                        "services",
                        "endpoints",
                        "configmaps",
                        "persistentvolumeclaims",
                        "serviceaccounts",
                        "events",
                    ],
                    &["get", "list", "watch"],
                ),
                rule(
                    &["apps"],
                    &["deployments", "statefulsets", "daemonsets", "replicasets"],
                    &["get", "list", "watch"],
                ),
                rule(&["batch"], &["jobs", "cronjobs"], &["get", "list", "watch"]),
            ],
            42.0,
        ),
        role_row(
            ResourceKind::ClusterRoles,
            "edit",
            None,
            vec![
                rule(
                    &[""],
                    &[
                        "pods",
                        "services",
                        "configmaps",
                        "secrets",
                        "persistentvolumeclaims",
                    ],
                    &[
                        "create", "delete", "get", "list", "patch", "update", "watch",
                    ],
                ),
                rule(
                    &["apps"],
                    &["deployments", "statefulsets", "daemonsets", "replicasets"],
                    &[
                        "create", "delete", "get", "list", "patch", "update", "watch",
                    ],
                ),
                rule(&[""], &["pods/exec", "pods/portforward"], &["create"]),
            ],
            42.0,
        ),
        role_row(
            ResourceKind::ClusterRoles,
            "prometheus",
            None,
            vec![
                rule(
                    &[""],
                    &["nodes", "nodes/metrics", "services", "endpoints", "pods"],
                    &["get", "list", "watch"],
                ),
                json!({ "nonResourceURLs": ["/metrics"], "verbs": ["get"] }),
            ],
            11.0,
        ),
        role_row(
            ResourceKind::ClusterRoles,
            "cert-manager-controller",
            None,
            vec![
                rule(
                    &["cert-manager.io"],
                    &[
                        "certificates",
                        "certificaterequests",
                        "issuers",
                        "clusterissuers",
                    ],
                    &["get", "list", "watch", "update"],
                ),
                rule(
                    &[""],
                    &["secrets"],
                    &["get", "list", "watch", "create", "update", "delete"],
                ),
            ],
            25.0,
        ),
        role_row(
            ResourceKind::ClusterRoles,
            "ingress-nginx",
            None,
            vec![
                rule(
                    &[""],
                    &["configmaps", "endpoints", "nodes", "pods", "secrets"],
                    &["list", "watch"],
                ),
                rule(
                    &["networking.k8s.io"],
                    &["ingresses", "ingressclasses"],
                    &["get", "list", "watch"],
                ),
                rule(&["networking.k8s.io"], &["ingresses/status"], &["update"]),
            ],
            19.0,
        ),
        role_row(
            ResourceKind::ClusterRoles,
            "system:coredns",
            None,
            vec![
                rule(
                    &[""],
                    &["endpoints", "services", "pods", "namespaces"],
                    &["list", "watch"],
                ),
                rule(
                    &["discovery.k8s.io"],
                    &["endpointslices"],
                    &["list", "watch"],
                ),
            ],
            42.0,
        ),
    ]
}

fn binding_row(
    kind: ResourceKind,
    name: &str,
    ns: Option<&str>,
    role_kind: &str,
    role: &str,
    subjects: Value,
    days: f64,
) -> ResourceRow {
    let k = if kind == ResourceKind::RoleBindings {
        "RoleBinding"
    } else {
        "ClusterRoleBinding"
    };
    let mut meta = json!({ "name": name });
    if let Some(ns) = ns {
        meta["namespace"] = json!(ns);
    }
    let n = subjects.as_array().map(|a| a.len()).unwrap_or(0);
    mk(
        kind,
        json!({ "apiVersion": "rbac.authorization.k8s.io/v1", "kind": k, "metadata": meta,
            "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": role_kind, "name": role }, "subjects": subjects }),
        "Active",
        days,
        vec![format!("{role_kind}/{role}"), n.to_string(), "AGE".into()],
    )
}

fn sa_subject(name: &str, ns: &str) -> Value {
    json!({ "kind": "ServiceAccount", "name": name, "namespace": ns })
}

fn role_bindings() -> Vec<ResourceRow> {
    vec![
        binding_row(
            ResourceKind::RoleBindings,
            "ci-deployer",
            Some("production"),
            "Role",
            "deployer",
            json!([sa_subject("ci-deployer", "production"), { "kind": "User", "name": "alice@qubit.dev", "apiGroup": "rbac.authorization.k8s.io" }]),
            60.0,
        ),
        binding_row(
            ResourceKind::RoleBindings,
            "api-gateway-config",
            Some("production"),
            "Role",
            "api-gateway-config-reader",
            json!([sa_subject("api-gateway", "production")]),
            30.0,
        ),
        binding_row(
            ResourceKind::RoleBindings,
            "ci-deployer-edit",
            Some("staging"),
            "ClusterRole",
            "edit",
            json!([sa_subject("ci-deployer", "production")]),
            50.0,
        ),
        binding_row(
            ResourceKind::RoleBindings,
            "oncall-edit",
            Some("production"),
            "ClusterRole",
            "edit",
            json!([{ "kind": "Group", "name": "platform-oncall", "apiGroup": "rbac.authorization.k8s.io" }]),
            40.0,
        ),
    ]
}

fn cluster_role_bindings() -> Vec<ResourceRow> {
    vec![
        binding_row(
            ResourceKind::ClusterRoleBindings,
            "cluster-admin",
            None,
            "ClusterRole",
            "cluster-admin",
            json!([{ "kind": "Group", "name": "system:masters", "apiGroup": "rbac.authorization.k8s.io" }]),
            42.0,
        ),
        binding_row(
            ResourceKind::ClusterRoleBindings,
            "platform-oncall-view",
            None,
            "ClusterRole",
            "view",
            json!([{ "kind": "Group", "name": "platform-oncall", "apiGroup": "rbac.authorization.k8s.io" }, { "kind": "User", "name": "alice@qubit.dev", "apiGroup": "rbac.authorization.k8s.io" }]),
            40.0,
        ),
        binding_row(
            ResourceKind::ClusterRoleBindings,
            "prometheus",
            None,
            "ClusterRole",
            "prometheus",
            json!([sa_subject("prometheus", "observability")]),
            11.0,
        ),
        binding_row(
            ResourceKind::ClusterRoleBindings,
            "cert-manager-controller",
            None,
            "ClusterRole",
            "cert-manager-controller",
            json!([sa_subject("cert-manager", "cert-manager")]),
            25.0,
        ),
        binding_row(
            ResourceKind::ClusterRoleBindings,
            "ingress-nginx",
            None,
            "ClusterRole",
            "ingress-nginx",
            json!([sa_subject("ingress-nginx", "ingress-nginx")]),
            19.0,
        ),
        binding_row(
            ResourceKind::ClusterRoleBindings,
            "system:coredns",
            None,
            "ClusterRole",
            "system:coredns",
            json!([sa_subject("coredns", "kube-system")]),
            42.0,
        ),
    ]
}

// ---------- Config & storage ----------

fn configmaps() -> Vec<ResourceRow> {
    let cm = |name: &str, ns: &str, keys: &[(&str, &str)], days: f64| {
        let data: serde_json::Map<String, Value> = keys
            .iter()
            .map(|(k, v)| (k.to_string(), json!(v)))
            .collect();
        let mut r = mk(
            ResourceKind::ConfigMaps,
            json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": { "name": name, "namespace": ns }, "data": data }),
            "Active",
            days,
            vec![format!("{} keys", keys.len()), "AGE".into()],
        );
        r.kv_data = keys
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        r
    };
    vec![
        cm(
            "coredns",
            "kube-system",
            &[(
                "Corefile",
                ".:53 {\n    errors\n    health\n    kubernetes cluster.local in-addr.arpa ip6.arpa\n    forward . /etc/resolv.conf\n    cache 30\n}",
            )],
            42.0,
        ),
        cm(
            "prometheus-config",
            "observability",
            &[("prometheus.yml", "global:\n  scrape_interval: 30s\n")],
            11.0,
        ),
        cm(
            "feature-flags-legacy",
            "production",
            &[("ENABLE_V1_CHECKOUT", "false"), ("BETA_SEARCH", "true")],
            120.0,
        ),
    ]
}

fn secrets() -> Vec<ResourceRow> {
    let sec = |name: &str, ns: &str, ty: &str, keys: &[&str], days: f64| {
        let data: serde_json::Map<String, Value> = keys
            .iter()
            .map(|k| (k.to_string(), json!("cmVkYWN0ZWQ=")))
            .collect();
        let mut r = mk(
            ResourceKind::Secrets,
            json!({ "apiVersion": "v1", "kind": "Secret", "type": ty, "metadata": { "name": name, "namespace": ns }, "data": data }),
            ty,
            days,
            vec![ty.into(), keys.len().to_string(), "AGE".into()],
        );
        r.kv_data = keys
            .iter()
            .map(|k| (k.to_string(), "redacted".into()))
            .collect();
        r
    };
    vec![
        sec(
            "api-gateway-tls",
            "production",
            "kubernetes.io/tls",
            &["tls.crt", "tls.key"],
            28.0,
        ),
        sec(
            "api-qubit-dev-tls",
            "production",
            "kubernetes.io/tls",
            &["tls.crt", "tls.key"],
            28.0,
        ),
        sec(
            "checkout-stripe",
            "production",
            "Opaque",
            &["STRIPE_API_KEY"],
            90.0,
        ),
        sec(
            "old-registry-creds",
            "staging",
            "kubernetes.io/dockerconfigjson",
            &[".dockerconfigjson"],
            200.0,
        ),
    ]
}

fn pvcs() -> Vec<ResourceRow> {
    let pvc = |name: &str, ns: &str, vol: &str, cap: &str, sc: &str, phase: &str, days: f64| {
        mk(
            ResourceKind::Pvcs,
            json!({ "apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": { "name": name, "namespace": ns },
                "spec": { "accessModes": ["ReadWriteOnce"], "storageClassName": sc, "volumeName": vol, "resources": { "requests": { "storage": cap } } },
                "status": { "phase": phase, "capacity": if phase == "Bound" { json!({ "storage": cap }) } else { json!(null) } } }),
            phase,
            days,
            vec![
                if vol.is_empty() {
                    "—".into()
                } else {
                    vol.into()
                },
                cap.into(),
                sc.into(),
                phase.into(),
                "AGE".into(),
            ],
        )
    };
    vec![
        pvc(
            "data-postgres-cluster-0",
            "data-platform",
            "pvc-3f9a1c2e",
            "100Gi",
            "gp3",
            "Bound",
            21.0,
        ),
        pvc(
            "data-postgres-cluster-1",
            "data-platform",
            "pvc-8b21d7f4",
            "100Gi",
            "gp3",
            "Bound",
            21.0,
        ),
        pvc(
            "redis-data-redis-cluster-0",
            "data-platform",
            "pvc-c41e9a07",
            "10Gi",
            "gp3",
            "Bound",
            14.0,
        ),
        pvc(
            "prometheus-data-prometheus-server-0",
            "observability",
            "pvc-5d0b6e93",
            "50Gi",
            "gp3",
            "Bound",
            11.0,
        ),
        pvc(
            "preview-scratch",
            "staging",
            "",
            "20Gi",
            "io2-fast",
            "Pending",
            0.01,
        ),
    ]
}

fn pvs() -> Vec<ResourceRow> {
    let pv = |name: &str, cap: &str, claim: &str, days: f64| {
        let (ns, c) = claim.split_once('/').unwrap_or(("", claim));
        mk(
            ResourceKind::Pvs,
            json!({ "apiVersion": "v1", "kind": "PersistentVolume", "metadata": { "name": name },
                "spec": { "capacity": { "storage": cap }, "accessModes": ["ReadWriteOnce"], "persistentVolumeReclaimPolicy": "Delete", "storageClassName": "gp3",
                    "claimRef": { "namespace": ns, "name": c }, "csi": { "driver": "ebs.csi.aws.com", "volumeHandle": format!("vol-0{name}") } },
                "status": { "phase": "Bound" } }),
            "Bound",
            days,
            vec![
                cap.into(),
                "RWO".into(),
                "Delete".into(),
                claim.into(),
                "Bound".into(),
                "AGE".into(),
            ],
        )
    };
    vec![
        pv(
            "pvc-3f9a1c2e",
            "100Gi",
            "data-platform/data-postgres-cluster-0",
            21.0,
        ),
        pv(
            "pvc-8b21d7f4",
            "100Gi",
            "data-platform/data-postgres-cluster-1",
            21.0,
        ),
        pv(
            "pvc-c41e9a07",
            "10Gi",
            "data-platform/redis-data-redis-cluster-0",
            14.0,
        ),
        pv(
            "pvc-5d0b6e93",
            "50Gi",
            "observability/prometheus-data-prometheus-server-0",
            11.0,
        ),
    ]
}

fn storage_classes() -> Vec<ResourceRow> {
    let sc = |name: &str, default: bool, days: f64| {
        let mut meta = json!({ "name": name });
        if default {
            meta["annotations"] = json!({ "storageclass.kubernetes.io/is-default-class": "true" });
        }
        mk(
            ResourceKind::StorageClasses,
            json!({ "apiVersion": "storage.k8s.io/v1", "kind": "StorageClass", "metadata": meta, "provisioner": "ebs.csi.aws.com", "reclaimPolicy": "Delete", "volumeBindingMode": "WaitForFirstConsumer" }),
            if default { "Default" } else { "Active" },
            days,
            vec![
                "ebs.csi.aws.com".into(),
                "Delete".into(),
                "WaitForFirstConsumer".into(),
                "AGE".into(),
            ],
        )
    };
    vec![sc("gp3", true, 42.0), sc("gp2", false, 42.0)]
}

fn hpas() -> Vec<ResourceRow> {
    let hpa = |name: &str, min: i64, max: i64, cur: i64, util: i64, days: f64| {
        let status = if cur >= max { "AtMax" } else { "Scaling" };
        mk(
            ResourceKind::Hpas,
            json!({ "apiVersion": "autoscaling/v2", "kind": "HorizontalPodAutoscaler", "metadata": { "name": name, "namespace": "production" },
                "spec": { "scaleTargetRef": { "apiVersion": "apps/v1", "kind": "Deployment", "name": name }, "minReplicas": min, "maxReplicas": max,
                    "metrics": [{ "type": "Resource", "resource": { "name": "cpu", "target": { "type": "Utilization", "averageUtilization": 70 } } }] },
                "status": { "currentReplicas": cur, "desiredReplicas": cur, "currentMetrics": [{ "type": "Resource", "resource": { "name": "cpu", "current": { "averageUtilization": util } } }],
                    "conditions": [{ "type": "ScalingLimited", "status": if cur >= max { "True" } else { "False" }, "reason": if cur >= max { "TooManyReplicas" } else { "DesiredWithinRange" } }] } }),
            status,
            days,
            vec![
                format!("Deployment/{name}"),
                format!("{min} / {max}"),
                cur.to_string(),
                status.into(),
                "AGE".into(),
            ],
        )
    };
    vec![
        hpa("api-gateway", 2, 3, 3, 91, 30.0),
        hpa("checkout-worker", 2, 8, 2, 34, 4.0),
    ]
}

fn network_policies() -> Vec<ResourceRow> {
    vec![
        mk(
            ResourceKind::NetworkPolicies,
            json!({ "apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": { "name": "default-deny", "namespace": "production" },
                "spec": { "podSelector": {}, "policyTypes": ["Ingress"] } }),
            "Active",
            30.0,
            vec!["(all pods)".into(), "Ingress".into(), "AGE".into()],
        ),
        mk(
            ResourceKind::NetworkPolicies,
            json!({ "apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": { "name": "allow-ingress-nginx", "namespace": "production" },
                "spec": { "podSelector": { "matchLabels": { "app": "api-gateway" } }, "policyTypes": ["Ingress"],
                    "ingress": [{ "from": [{ "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": "ingress-nginx" } } }] }] } }),
            "Active",
            30.0,
            vec!["app=api-gateway".into(), "Ingress".into(), "AGE".into()],
        ),
    ]
}
