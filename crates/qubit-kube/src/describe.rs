//! `kubectl describe`-style text for any object: kind-specific sections for the common kinds
//! (pods, workloads, services, nodes, ingresses, config, storage, RBAC, autoscalers) and a
//! generic fallback that prints every field the way kubectl prints custom resources.
//! Pure: works from the row's raw object plus the snapshot (events, pods), live or demo.

use crate::types::*;
use serde_json::Value;

/// Describe `row`, looking up related events and pods in `snap`.
pub fn describe(row: &ResourceRow, snap: &ClusterSnapshot) -> String {
    let mut w = Doc::default();
    let o = &row.raw_json;
    match row.kind {
        ResourceKind::Pods => pod(&mut w, row, o),
        ResourceKind::Deployments => deployment(&mut w, row, o),
        ResourceKind::StatefulSets | ResourceKind::DaemonSets | ResourceKind::ReplicaSets => {
            workload(&mut w, row, o, snap)
        }
        ResourceKind::Services => service(&mut w, row, o, snap),
        ResourceKind::Nodes => node(&mut w, row, o, snap),
        ResourceKind::Ingresses => ingress(&mut w, row, o),
        ResourceKind::ConfigMaps => configmap(&mut w, row, o),
        ResourceKind::Secrets => secret(&mut w, row, o),
        ResourceKind::Jobs => job(&mut w, row, o),
        ResourceKind::CronJobs => cronjob(&mut w, row, o),
        ResourceKind::Pvcs => pvc(&mut w, row, o),
        ResourceKind::Pvs => pv(&mut w, row, o),
        ResourceKind::Hpas => hpa(&mut w, row, o),
        ResourceKind::ServiceAccounts => service_account(&mut w, row, o),
        ResourceKind::Roles | ResourceKind::ClusterRoles => role(&mut w, row, o),
        ResourceKind::RoleBindings | ResourceKind::ClusterRoleBindings => binding(&mut w, row, o),
        ResourceKind::Namespaces => namespace(&mut w, row, o),
        ResourceKind::Events => event(&mut w, row, o),
        ResourceKind::HelmReleases => helm(&mut w, row, o),
        _ => generic(&mut w, row, o),
    }
    if row.kind != ResourceKind::Events {
        events(&mut w, row, snap);
    }
    w.render()
}

// ---------- Kinds ----------

fn header(w: &mut Doc, row: &ResourceRow, o: &Value) {
    w.kv(0, "Name", &row.name);
    if let Some(ns) = &row.namespace {
        w.kv(0, "Namespace", ns);
    }
    w.kv(
        0,
        "Labels",
        &map_lines(o.pointer("/metadata/labels"), &row.labels),
    );
    w.kv(
        0,
        "Annotations",
        &map_lines(o.pointer("/metadata/annotations"), &row.annotations),
    );
    if let Some(ts) = s(o, "/metadata/creationTimestamp") {
        w.kv(0, "CreationTimestamp", &ts);
    }
}

fn pod(w: &mut Doc, row: &ResourceRow, o: &Value) {
    w.kv(0, "Name", &row.name);
    if let Some(ns) = &row.namespace {
        w.kv(0, "Namespace", ns);
    }
    if let Some(p) = o.pointer("/spec/priority") {
        w.kv(0, "Priority", &text(p));
    }
    w.kv(
        0,
        "Service Account",
        &s(o, "/spec/serviceAccountName").unwrap_or_else(|| "default".into()),
    );
    let node = s(o, "/spec/nodeName").unwrap_or_else(|| "<none>".into());
    let host_ip = s(o, "/status/hostIP")
        .map(|ip| format!("/{ip}"))
        .unwrap_or_default();
    w.kv(0, "Node", &format!("{node}{host_ip}"));
    if let Some(t) = s(o, "/status/startTime") {
        w.kv(0, "Start Time", &t);
    }
    w.kv(
        0,
        "Labels",
        &map_lines(o.pointer("/metadata/labels"), &row.labels),
    );
    w.kv(
        0,
        "Annotations",
        &map_lines(o.pointer("/metadata/annotations"), &row.annotations),
    );
    w.kv(
        0,
        "Status",
        &s(o, "/status/phase").unwrap_or_else(|| row.status.clone()),
    );
    if let Some(r) = s(o, "/status/reason") {
        w.kv(0, "Reason", &r);
    }
    w.kv(
        0,
        "IP",
        &s(o, "/status/podIP").unwrap_or_else(|| "<none>".into()),
    );
    if let Some(owner) = controlled_by(o).or_else(|| row.owner.clone()) {
        w.kv(0, "Controlled By", &owner);
    }
    if let Some(inits) = o.pointer("/spec/initContainers").and_then(|v| v.as_array())
        && !inits.is_empty()
    {
        w.section(0, "Init Containers");
        for c in inits {
            container(w, c, o, "/status/initContainerStatuses", None);
        }
    }
    w.section(0, "Containers");
    let spec_containers = o
        .pointer("/spec/containers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if spec_containers.is_empty() || row.containers.len() > spec_containers.len() {
        // Thin objects (demo): fall back to the row's container summaries.
        for c in &row.containers {
            w.section(1, &c.name);
            w.kv(2, "Image", &c.image);
            if !c.ports.is_empty() {
                w.kv(2, "Ports", &c.ports.join(", "));
            }
            w.kv(2, "State", &c.state);
            if !c.reason.is_empty() && c.reason != c.state {
                w.kv(3, "Reason", &c.reason);
            }
            w.kv(2, "Ready", if c.ready { "True" } else { "False" });
            w.kv(2, "Restart Count", &c.restarts.to_string());
            if !c.cpu_lim.is_empty() || !c.mem_lim.is_empty() {
                w.section(2, "Limits");
                w.kv(3, "cpu", or_dash(&c.cpu_lim));
                w.kv(3, "memory", or_dash(&c.mem_lim));
            }
            if !c.cpu_req.is_empty() || !c.mem_req.is_empty() {
                w.section(2, "Requests");
                w.kv(3, "cpu", or_dash(&c.cpu_req));
                w.kv(3, "memory", or_dash(&c.mem_req));
            }
        }
    } else {
        for c in &spec_containers {
            let summary = row
                .containers
                .iter()
                .find(|s| Some(s.name.as_str()) == c.get("name").and_then(|v| v.as_str()));
            container(w, c, o, "/status/containerStatuses", summary);
        }
    }
    conditions(w, o, row);
    volumes(w, o);
    if let Some(q) = s(o, "/status/qosClass") {
        w.kv(0, "QoS Class", &q);
    }
    w.kv(
        0,
        "Node-Selectors",
        &map_lines(o.pointer("/spec/nodeSelector"), &[]),
    );
    let tolerations: Vec<String> = arr(o, "/spec/tolerations")
        .iter()
        .map(|t| {
            let key = t.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let op = t
                .get("operator")
                .and_then(|v| v.as_str())
                .unwrap_or("Equal");
            let val = t.get("value").and_then(|v| v.as_str()).unwrap_or("");
            let eff = t
                .get("effect")
                .and_then(|v| v.as_str())
                .map(|e| format!(":{e}"))
                .unwrap_or_default();
            let secs = t
                .get("tolerationSeconds")
                .map(|s| format!(" for {}s", text(s)))
                .unwrap_or_default();
            if op == "Exists" {
                format!(
                    "{}{eff} op=Exists{secs}",
                    if key.is_empty() { "" } else { key }
                )
            } else {
                format!("{key}={val}{eff}{secs}")
            }
        })
        .collect();
    w.kv(0, "Tolerations", &lines_or_none(&tolerations));
}

fn container(
    w: &mut Doc,
    c: &Value,
    pod: &Value,
    status_path: &str,
    summary: Option<&ContainerSummary>,
) {
    let name = c
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("container");
    let st = pod
        .pointer(status_path)
        .and_then(|v| v.as_array())
        .and_then(|a| {
            a.iter()
                .find(|s| s.get("name").and_then(|n| n.as_str()) == Some(name))
        })
        .cloned()
        .unwrap_or(Value::Null);
    w.section(1, name);
    if let Some(id) = st.get("containerID").and_then(|v| v.as_str()) {
        w.kv(2, "Container ID", id);
    }
    w.kv(
        2,
        "Image",
        c.get("image").and_then(|v| v.as_str()).unwrap_or(""),
    );
    if let Some(id) = st.get("imageID").and_then(|v| v.as_str()) {
        w.kv(2, "Image ID", id);
    }
    let ports: Vec<String> = c
        .get("ports")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|p| {
                    format!(
                        "{}/{}",
                        p.get("containerPort").map(text).unwrap_or_default(),
                        p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP")
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    w.kv(
        2,
        "Port",
        &if ports.is_empty() {
            "<none>".into()
        } else {
            ports.join(", ")
        },
    );
    if let Some(cmd) = c.get("command").and_then(|v| v.as_array()) {
        w.kv(
            2,
            "Command",
            &cmd.iter().map(text).collect::<Vec<_>>().join("\n"),
        );
    }
    if let Some(args) = c.get("args").and_then(|v| v.as_array()) {
        w.kv(
            2,
            "Args",
            &args.iter().map(text).collect::<Vec<_>>().join("\n"),
        );
    }
    if let Some(state) = st
        .get("state")
        .and_then(|v| v.as_object())
        .and_then(|m| m.iter().next())
    {
        container_state(w, "State", state.0, state.1);
    } else if let Some(s) = summary {
        w.kv(2, "State", &s.state);
    }
    if let Some(last) = st
        .get("lastState")
        .and_then(|v| v.as_object())
        .and_then(|m| m.iter().next())
    {
        container_state(w, "Last State", last.0, last.1);
    }
    let ready = st
        .get("ready")
        .and_then(|v| v.as_bool())
        .or(summary.map(|s| s.ready))
        .unwrap_or(false);
    w.kv(2, "Ready", if ready { "True" } else { "False" });
    let restarts = st
        .get("restartCount")
        .map(text)
        .or(summary.map(|s| s.restarts.to_string()))
        .unwrap_or_else(|| "0".into());
    w.kv(2, "Restart Count", &restarts);
    for (label, key) in [("Limits", "limits"), ("Requests", "requests")] {
        if let Some(m) = c
            .pointer(&format!("/resources/{key}"))
            .and_then(|v| v.as_object())
            && !m.is_empty()
        {
            w.section(2, label);
            for (k, v) in m {
                w.kv(3, k, &text(v));
            }
        }
    }
    for (label, key) in [
        ("Liveness", "livenessProbe"),
        ("Readiness", "readinessProbe"),
        ("Startup", "startupProbe"),
    ] {
        if let Some(p) = c.get(key) {
            w.kv(2, label, &probe(p));
        }
    }
    let env_from: Vec<String> = c
        .get("envFrom")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    if let Some(n) = e.pointer("/configMapRef/name").and_then(|v| v.as_str()) {
                        Some(format!("{n}  ConfigMap  Optional: false"))
                    } else {
                        e.pointer("/secretRef/name")
                            .and_then(|v| v.as_str())
                            .map(|n| format!("{n}  Secret  Optional: false"))
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if !env_from.is_empty() {
        w.kv(2, "Environment Variables from", &env_from.join("\n"));
    }
    let env: Vec<String> = c
        .get("env")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|e| {
                    let n = e.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if let Some(v) = e.get("value") {
                        format!("{n}:  {}", text(v))
                    } else if let Some(r) = e.pointer("/valueFrom/secretKeyRef") {
                        format!(
                            "{n}:  <set to the key '{}' in secret '{}'>",
                            r.get("key").and_then(|v| v.as_str()).unwrap_or(""),
                            r.get("name").and_then(|v| v.as_str()).unwrap_or("")
                        )
                    } else if let Some(r) = e.pointer("/valueFrom/configMapKeyRef") {
                        format!(
                            "{n}:  <set to the key '{}' of config map '{}'>",
                            r.get("key").and_then(|v| v.as_str()).unwrap_or(""),
                            r.get("name").and_then(|v| v.as_str()).unwrap_or("")
                        )
                    } else if let Some(r) = e.pointer("/valueFrom/fieldRef/fieldPath") {
                        format!("{n}:  ({})", text(r))
                    } else {
                        format!("{n}:  <unknown>")
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    w.kv(2, "Environment", &lines_or_none(&env));
    let mounts: Vec<String> = c
        .get("volumeMounts")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|m| {
                    format!(
                        "{} from {} ({})",
                        m.get("mountPath").and_then(|v| v.as_str()).unwrap_or(""),
                        m.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        if m.get("readOnly").and_then(|v| v.as_bool()).unwrap_or(false) {
                            "ro"
                        } else {
                            "rw"
                        }
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    w.kv(2, "Mounts", &lines_or_none(&mounts));
}

fn container_state(w: &mut Doc, label: &str, state: &str, detail: &Value) {
    let mut cap = state.to_string();
    if let Some(f) = cap.get_mut(0..1) {
        f.make_ascii_uppercase();
    }
    w.kv(2, label, &cap);
    if let Some(m) = detail.as_object() {
        for (k, v) in m {
            w.kv(3, &title_case(k), &text(v));
        }
    }
}

fn probe(p: &Value) -> String {
    let kind = if let Some(h) = p.get("httpGet") {
        format!(
            "http-get {}://:{}{}",
            h.get("scheme")
                .and_then(|v| v.as_str())
                .unwrap_or("HTTP")
                .to_ascii_lowercase(),
            h.get("port").map(text).unwrap_or_default(),
            h.get("path").and_then(|v| v.as_str()).unwrap_or("/")
        )
    } else if let Some(t) = p.get("tcpSocket") {
        format!(
            "tcp-socket :{}",
            t.get("port").map(text).unwrap_or_default()
        )
    } else if let Some(e) = p.pointer("/exec/command").and_then(|v| v.as_array()) {
        format!(
            "exec [{}]",
            e.iter().map(text).collect::<Vec<_>>().join(" ")
        )
    } else if let Some(g) = p.get("grpc") {
        format!("grpc :{}", g.get("port").map(text).unwrap_or_default())
    } else {
        "unknown".into()
    };
    let n = |k: &str, d: i64| p.get(k).and_then(|v| v.as_i64()).unwrap_or(d);
    format!(
        "{kind} delay={}s timeout={}s period={}s #success={} #failure={}",
        n("initialDelaySeconds", 0),
        n("timeoutSeconds", 1),
        n("periodSeconds", 10),
        n("successThreshold", 1),
        n("failureThreshold", 3)
    )
}

fn volumes(w: &mut Doc, o: &Value) {
    let vols = arr(o, "/spec/volumes");
    if vols.is_empty() {
        w.kv(0, "Volumes", "<none>");
        return;
    }
    w.section(0, "Volumes");
    for v in vols {
        let name = v.get("name").and_then(|v| v.as_str()).unwrap_or("");
        w.section(1, name);
        let src = v
            .as_object()
            .and_then(|m| m.iter().find(|(k, _)| k.as_str() != "name"))
            .map(|(k, v)| (k.as_str(), v));
        match src {
            Some(("configMap", c)) => {
                w.kv(2, "Type", "ConfigMap (a volume populated by a ConfigMap)");
                w.kv(
                    2,
                    "Name",
                    c.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                );
            }
            Some(("secret", c)) => {
                w.kv(2, "Type", "Secret (a volume populated by a Secret)");
                w.kv(
                    2,
                    "SecretName",
                    c.get("secretName").and_then(|v| v.as_str()).unwrap_or(""),
                );
            }
            Some(("persistentVolumeClaim", c)) => {
                w.kv(2, "Type", "PersistentVolumeClaim (a reference to a PersistentVolumeClaim in the same namespace)");
                w.kv(
                    2,
                    "ClaimName",
                    c.get("claimName").and_then(|v| v.as_str()).unwrap_or(""),
                );
            }
            Some(("emptyDir", c)) => {
                w.kv(
                    2,
                    "Type",
                    "EmptyDir (a temporary directory that shares a pod's lifetime)",
                );
                w.kv(
                    2,
                    "Medium",
                    c.get("medium").and_then(|v| v.as_str()).unwrap_or(""),
                );
            }
            Some(("projected", _)) => w.kv(
                2,
                "Type",
                "Projected (a volume that contains injected data from multiple sources)",
            ),
            Some(("hostPath", c)) => {
                w.kv(2, "Type", "HostPath (bare host directory volume)");
                w.kv(
                    2,
                    "Path",
                    c.get("path").and_then(|v| v.as_str()).unwrap_or(""),
                );
            }
            Some((other, _)) => w.kv(2, "Type", &title_case(other)),
            None => {}
        }
    }
}

fn conditions(w: &mut Doc, o: &Value, row: &ResourceRow) {
    let conds = arr(o, "/status/conditions");
    let rows: Vec<Vec<String>> = if !conds.is_empty() {
        conds
            .iter()
            .map(|c| {
                vec![
                    c.get("type").and_then(|v| v.as_str()).unwrap_or("").into(),
                    c.get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    c.get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                ]
            })
            .collect()
    } else {
        row.conditions
            .iter()
            .map(|c| vec![c.type_.clone(), c.status.clone(), c.reason.clone()])
            .collect()
    };
    if rows.is_empty() {
        return;
    }
    w.section(0, "Conditions");
    w.table(1, &["Type", "Status", "Reason"], rows);
}

fn deployment(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.kv(0, "Selector", &selector(o.pointer("/spec/selector")));
    let desired = o
        .pointer("/spec/replicas")
        .and_then(|v| v.as_i64())
        .or(row.replicas_desired.map(i64::from))
        .unwrap_or(1);
    let st = |k: &str| {
        o.pointer(&format!("/status/{k}"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
    };
    let available = o
        .pointer("/status/availableReplicas")
        .and_then(|v| v.as_i64())
        .or(row.replicas_ready.map(i64::from))
        .unwrap_or(0);
    let total = o
        .pointer("/status/replicas")
        .and_then(|v| v.as_i64())
        .unwrap_or(available);
    let updated = o
        .pointer("/status/updatedReplicas")
        .and_then(|v| v.as_i64())
        .unwrap_or(available);
    w.kv(
        0,
        "Replicas",
        &format!(
            "{desired} desired | {updated} updated | {total} total | {available} available | {} unavailable",
            st("unavailableReplicas").max(desired - available).max(0)
        ),
    );
    let strategy = s(o, "/spec/strategy/type").unwrap_or_else(|| "RollingUpdate".into());
    w.kv(0, "StrategyType", &strategy);
    w.kv(
        0,
        "MinReadySeconds",
        &o.pointer("/spec/minReadySeconds")
            .map(text)
            .unwrap_or_else(|| "0".into()),
    );
    if strategy == "RollingUpdate" {
        let mu = o
            .pointer("/spec/strategy/rollingUpdate/maxUnavailable")
            .map(text)
            .unwrap_or_else(|| "25%".into());
        let ms = o
            .pointer("/spec/strategy/rollingUpdate/maxSurge")
            .map(text)
            .unwrap_or_else(|| "25%".into());
        w.kv(
            0,
            "RollingUpdateStrategy",
            &format!("{mu} max unavailable, {ms} max surge"),
        );
    }
    pod_template(w, o, row);
    conditions(w, o, row);
}

fn pod_template(w: &mut Doc, o: &Value, row: &ResourceRow) {
    let Some(t) = o
        .pointer("/spec/template")
        .or_else(|| o.pointer("/spec/jobTemplate/spec/template"))
    else {
        if !row.containers.is_empty() {
            w.section(0, "Pod Template");
            w.section(1, "Containers");
            for c in &row.containers {
                w.section(2, &c.name);
                w.kv(3, "Image", &c.image);
            }
        }
        return;
    };
    w.section(0, "Pod Template");
    w.kv(1, "Labels", &map_lines(t.pointer("/metadata/labels"), &[]));
    if let Some(sa) = t
        .pointer("/spec/serviceAccountName")
        .and_then(|v| v.as_str())
    {
        w.kv(1, "Service Account", sa);
    }
    w.section(1, "Containers");
    for c in t
        .pointer("/spec/containers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let mut sub = Doc::default();
        container(&mut sub, &c, &Value::Null, "/none", None);
        w.nest(1, sub);
    }
    let mut vd = Doc::default();
    volumes(&mut vd, t);
    w.nest(1, vd);
}

fn workload(w: &mut Doc, row: &ResourceRow, o: &Value, snap: &ClusterSnapshot) {
    header(w, row, o);
    w.kv(0, "Selector", &selector(o.pointer("/spec/selector")));
    if let Some(owner) = controlled_by(o).or_else(|| row.owner.clone()) {
        w.kv(0, "Controlled By", &owner);
    }
    match row.kind {
        ResourceKind::DaemonSets => {
            let n = |k: &str| {
                o.pointer(&format!("/status/{k}"))
                    .map(text)
                    .unwrap_or_else(|| "0".into())
            };
            w.kv(
                0,
                "Desired Number of Nodes Scheduled",
                &n("desiredNumberScheduled"),
            );
            w.kv(
                0,
                "Current Number of Nodes Scheduled",
                &n("currentNumberScheduled"),
            );
            w.kv(
                0,
                "Number of Nodes Scheduled with Up-to-date Pods",
                &n("updatedNumberScheduled"),
            );
            w.kv(
                0,
                "Number of Nodes Scheduled with Available Pods",
                &n("numberAvailable"),
            );
            w.kv(0, "Number of Nodes Misscheduled", &n("numberMisscheduled"));
        }
        _ => {
            let desired = o
                .pointer("/spec/replicas")
                .map(text)
                .or(row.replicas_desired.map(|d| d.to_string()))
                .unwrap_or_else(|| "1".into());
            let current = o
                .pointer("/status/replicas")
                .map(text)
                .or(row.replicas_ready.map(|d| d.to_string()))
                .unwrap_or_else(|| "0".into());
            w.kv(
                0,
                "Replicas",
                &format!("{current} current / {desired} desired"),
            );
            if let Some(svc) = s(o, "/spec/serviceName") {
                w.kv(0, "Service Name", &svc);
            }
        }
    }
    let (running, waiting, succeeded, failed) = pod_counts(row, snap);
    w.kv(
        0,
        "Pods Status",
        &format!("{running} Running / {waiting} Waiting / {succeeded} Succeeded / {failed} Failed"),
    );
    pod_template(w, o, row);
    conditions(w, o, row);
}

fn pod_counts(row: &ResourceRow, snap: &ClusterSnapshot) -> (usize, usize, usize, usize) {
    let mut c = (0, 0, 0, 0);
    for p in snap.rows(ResourceKind::Pods) {
        if p.namespace != row.namespace {
            continue;
        }
        let owned = p.owner.as_deref().is_some_and(|o| {
            o.split_once('/').is_some_and(|(_, n)| {
                n == row.name || n.rsplit_once('-').is_some_and(|(base, _)| base == row.name)
            })
        });
        if !owned {
            continue;
        }
        match p.status.as_str() {
            "Running" => c.0 += 1,
            "Succeeded" | "Completed" => c.2 += 1,
            "Failed" | "Error" => c.3 += 1,
            _ => c.1 += 1,
        }
    }
    c
}

fn service(w: &mut Doc, row: &ResourceRow, o: &Value, snap: &ClusterSnapshot) {
    header(w, row, o);
    w.kv(0, "Selector", &map_inline(o.pointer("/spec/selector")));
    w.kv(
        0,
        "Type",
        &s(o, "/spec/type").unwrap_or_else(|| row.status.clone()),
    );
    w.kv(
        0,
        "IP Family Policy",
        &s(o, "/spec/ipFamilyPolicy").unwrap_or_else(|| "SingleStack".into()),
    );
    w.kv(
        0,
        "IP",
        &s(o, "/spec/clusterIP")
            .or_else(|| row.cells.get(1).cloned())
            .unwrap_or_else(|| "<none>".into()),
    );
    let lb: Vec<String> = arr(o, "/status/loadBalancer/ingress")
        .iter()
        .filter_map(|i| {
            i.get("hostname")
                .or(i.get("ip"))
                .and_then(|v| v.as_str())
                .map(String::from)
        })
        .collect();
    if !lb.is_empty() {
        w.kv(0, "LoadBalancer Ingress", &lb.join(", "));
    }
    let ports = arr(o, "/spec/ports");
    if ports.is_empty()
        && let Some(p) = row.cells.get(3)
    {
        w.kv(0, "Port", p);
    }
    for p in ports {
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("<unset>");
        let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
        w.kv(
            0,
            "Port",
            &format!(
                "{name}  {}/{proto}",
                p.get("port").map(text).unwrap_or_default()
            ),
        );
        w.kv(
            0,
            "TargetPort",
            &format!(
                "{}/{proto}",
                p.get("targetPort")
                    .or(p.get("port"))
                    .map(text)
                    .unwrap_or_default()
            ),
        );
        if let Some(np) = p.get("nodePort") {
            w.kv(0, "NodePort", &format!("{name}  {}/{proto}", text(np)));
        }
    }
    let eps: Vec<String> = snap
        .rows(ResourceKind::Endpoints)
        .iter()
        .find(|e| e.name == row.name && e.namespace == row.namespace)
        .map(|e| {
            arr(&e.raw_json, "/subsets")
                .iter()
                .flat_map(|s| {
                    let ports: Vec<String> = s
                        .get("ports")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|p| p.get("port").map(text)).collect())
                        .unwrap_or_default();
                    s.get("addresses")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(move |a| {
                            let ip = a
                                .get("ip")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            match ports.first() {
                                Some(p) => format!("{ip}:{p}"),
                                None => ip,
                            }
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    w.kv(
        0,
        "Endpoints",
        &if eps.is_empty() {
            "<none>".into()
        } else {
            eps.join(",")
        },
    );
    w.kv(
        0,
        "Session Affinity",
        &s(o, "/spec/sessionAffinity").unwrap_or_else(|| "None".into()),
    );
}

fn node(w: &mut Doc, row: &ResourceRow, o: &Value, snap: &ClusterSnapshot) {
    w.kv(0, "Name", &row.name);
    w.kv(
        0,
        "Roles",
        row.cells.first().map(String::as_str).unwrap_or("<none>"),
    );
    w.kv(
        0,
        "Labels",
        &map_lines(o.pointer("/metadata/labels"), &row.labels),
    );
    w.kv(
        0,
        "Annotations",
        &map_lines(o.pointer("/metadata/annotations"), &row.annotations),
    );
    if let Some(ts) = s(o, "/metadata/creationTimestamp") {
        w.kv(0, "CreationTimestamp", &ts);
    }
    let taints: Vec<String> = arr(o, "/spec/taints")
        .iter()
        .map(|t| {
            format!(
                "{}{}:{}",
                t.get("key").and_then(|v| v.as_str()).unwrap_or(""),
                t.get("value")
                    .and_then(|v| v.as_str())
                    .map(|v| format!("={v}"))
                    .unwrap_or_default(),
                t.get("effect").and_then(|v| v.as_str()).unwrap_or("")
            )
        })
        .collect();
    w.kv(0, "Taints", &lines_or_none(&taints));
    w.kv(
        0,
        "Unschedulable",
        if o.pointer("/spec/unschedulable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            "true"
        } else {
            "false"
        },
    );
    conditions(w, o, row);
    let addrs: Vec<String> = arr(o, "/status/addresses")
        .iter()
        .map(|a| {
            format!(
                "{}:  {}",
                a.get("type").and_then(|v| v.as_str()).unwrap_or(""),
                a.get("address").and_then(|v| v.as_str()).unwrap_or("")
            )
        })
        .collect();
    if !addrs.is_empty() {
        w.kv(0, "Addresses", &addrs.join("\n"));
    }
    for (label, key) in [("Capacity", "capacity"), ("Allocatable", "allocatable")] {
        if let Some(m) = o
            .pointer(&format!("/status/{key}"))
            .and_then(|v| v.as_object())
        {
            w.section(0, label);
            for (k, v) in m {
                w.kv(1, k, &text(v));
            }
        }
    }
    if let Some(info) = o.pointer("/status/nodeInfo").and_then(|v| v.as_object()) {
        w.section(0, "System Info");
        for (k, v) in info {
            w.kv(1, &title_case(k), &text(v));
        }
    }
    if let Some(cidr) = s(o, "/spec/podCIDR") {
        w.kv(0, "PodCIDR", &cidr);
    }
    let pods: Vec<Vec<String>> = snap
        .rows(ResourceKind::Pods)
        .iter()
        .filter(|p| {
            p.raw_json
                .pointer("/spec/nodeName")
                .and_then(|v| v.as_str())
                .is_some_and(|n| n == row.name || row.name.starts_with(&format!("{n}.")))
                && !matches!(p.status.as_str(), "Succeeded" | "Completed" | "Failed")
        })
        .map(|p| {
            let (cr, mr, cl, ml) = p.containers.iter().fold((0.0, 0.0, 0.0, 0.0), |acc, c| {
                (
                    acc.0 + parse_cpu_cores(&c.cpu_req),
                    acc.1 + parse_memory_gib(&c.mem_req),
                    acc.2 + parse_cpu_cores(&c.cpu_lim),
                    acc.3 + parse_memory_gib(&c.mem_lim),
                )
            });
            vec![
                p.namespace.clone().unwrap_or_default(),
                p.name.clone(),
                cpu_fmt(cr),
                cpu_fmt(cl),
                mem_fmt(mr),
                mem_fmt(ml),
                p.age.clone(),
            ]
        })
        .collect();
    w.kv(
        0,
        "Non-terminated Pods",
        &format!("({} in total)", pods.len()),
    );
    if !pods.is_empty() {
        w.table(
            1,
            &[
                "Namespace",
                "Name",
                "CPU Requests",
                "CPU Limits",
                "Memory Requests",
                "Memory Limits",
                "Age",
            ],
            pods,
        );
    }
}

fn cpu_fmt(c: f64) -> String {
    if c <= 0.0 {
        "0 (0%)".into()
    } else {
        format!("{}m", (c * 1000.0).round() as i64)
    }
}

fn mem_fmt(g: f64) -> String {
    if g <= 0.0 {
        "0 (0%)".into()
    } else {
        format!("{}Mi", (g * 1024.0).round() as i64)
    }
}

fn ingress(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.kv(
        0,
        "Ingress Class",
        &s(o, "/spec/ingressClassName")
            .or_else(|| row.cells.first().cloned())
            .unwrap_or_else(|| "<none>".into()),
    );
    let addr: Vec<String> = arr(o, "/status/loadBalancer/ingress")
        .iter()
        .filter_map(|i| {
            i.get("hostname")
                .or(i.get("ip"))
                .and_then(|v| v.as_str())
                .map(String::from)
        })
        .collect();
    w.kv(
        0,
        "Address",
        &if addr.is_empty() {
            row.cells.get(2).cloned().unwrap_or_default()
        } else {
            addr.join(",")
        },
    );
    if let Some(b) = o.pointer("/spec/defaultBackend/service") {
        w.kv(
            0,
            "Default backend",
            &format!(
                "{}:{}",
                b.get("name").map(text).unwrap_or_default(),
                b.pointer("/port/number")
                    .or(b.pointer("/port/name"))
                    .map(text)
                    .unwrap_or_default()
            ),
        );
    } else {
        w.kv(0, "Default backend", "<default>");
    }
    let tls: Vec<String> = arr(o, "/spec/tls")
        .iter()
        .map(|t| {
            format!(
                "{} terminates {}",
                t.get("secretName").map(text).unwrap_or_default(),
                t.get("hosts")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().map(text).collect::<Vec<_>>().join(","))
                    .unwrap_or_default()
            )
        })
        .collect();
    if !tls.is_empty() {
        w.kv(0, "TLS", &tls.join("\n"));
    }
    let mut rows = Vec::new();
    for r in arr(o, "/spec/rules") {
        let host = r
            .get("host")
            .and_then(|v| v.as_str())
            .unwrap_or("*")
            .to_string();
        for p in r
            .pointer("/http/paths")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let svc = p
                .pointer("/backend/service/name")
                .map(text)
                .unwrap_or_default();
            let port = p
                .pointer("/backend/service/port/number")
                .or(p.pointer("/backend/service/port/name"))
                .map(text)
                .unwrap_or_default();
            rows.push(vec![
                host.clone(),
                p.get("path").map(text).unwrap_or_else(|| "/".into()),
                format!("{svc}:{port}"),
            ]);
        }
    }
    if rows.is_empty()
        && let Some(h) = row.cells.get(1)
    {
        for host in h.split(", ") {
            rows.push(vec![host.into(), "/".into(), "—".into()]);
        }
    }
    w.section(0, "Rules");
    w.table(1, &["Host", "Path", "Backends"], rows);
}

fn configmap(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.raw(0, "");
    w.raw(0, "Data");
    w.raw(0, "====");
    let data = o.get("data").and_then(|v| v.as_object()).cloned();
    match data {
        Some(m) if !m.is_empty() => {
            for (k, v) in m {
                w.raw(0, &format!("{k}:"));
                w.raw(0, "----");
                for line in text(&v).lines() {
                    w.raw(0, line);
                }
                w.raw(0, "");
            }
        }
        _ => {
            for (k, v) in &row.kv_data {
                w.raw(0, &format!("{k}:"));
                w.raw(0, "----");
                for line in v.lines() {
                    w.raw(0, line);
                }
                w.raw(0, "");
            }
        }
    }
    if let Some(b) = o.get("binaryData").and_then(|v| v.as_object()) {
        w.raw(0, "BinaryData");
        w.raw(0, "====");
        for (k, v) in b {
            w.raw(0, &format!("{k}: {} bytes", text(v).len() * 3 / 4));
        }
    }
}

fn secret(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.raw(0, "");
    w.kv(
        0,
        "Type",
        &s(o, "/type")
            .or_else(|| row.cells.first().cloned())
            .unwrap_or_else(|| "Opaque".into()),
    );
    w.raw(0, "");
    w.raw(0, "Data");
    w.raw(0, "====");
    let data = o.get("data").and_then(|v| v.as_object()).cloned();
    match data {
        Some(m) => {
            for (k, v) in m {
                w.kv(
                    0,
                    k.as_str(),
                    &format!("{} bytes", text(&v).trim_end_matches('=').len() * 3 / 4),
                );
            }
        }
        None => {
            for (k, v) in &row.kv_data {
                w.kv(0, k, &format!("{} bytes", v.len()));
            }
        }
    }
}

fn job(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    if let Some(owner) = controlled_by(o).or_else(|| row.owner.clone()) {
        w.kv(0, "Controlled By", &owner);
    }
    w.kv(
        0,
        "Parallelism",
        &o.pointer("/spec/parallelism")
            .map(text)
            .unwrap_or_else(|| "1".into()),
    );
    w.kv(
        0,
        "Completions",
        &o.pointer("/spec/completions")
            .map(text)
            .unwrap_or_else(|| "1".into()),
    );
    w.kv(
        0,
        "Completion Mode",
        &s(o, "/spec/completionMode").unwrap_or_else(|| "NonIndexed".into()),
    );
    if let Some(t) = s(o, "/status/startTime") {
        w.kv(0, "Start Time", &t);
    }
    if let Some(t) = s(o, "/status/completionTime") {
        w.kv(0, "Completed At", &t);
    }
    let n = |k: &str| {
        o.pointer(&format!("/status/{k}"))
            .map(text)
            .unwrap_or_else(|| "0".into())
    };
    w.kv(
        0,
        "Pods Statuses",
        &format!(
            "{} Active ({} Ready) / {} Succeeded / {} Failed",
            n("active"),
            n("ready"),
            n("succeeded"),
            n("failed")
        ),
    );
    pod_template(w, o, row);
}

fn cronjob(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.kv(
        0,
        "Schedule",
        &s(o, "/spec/schedule")
            .or_else(|| row.cells.first().cloned())
            .unwrap_or_default(),
    );
    w.kv(
        0,
        "Concurrency Policy",
        &s(o, "/spec/concurrencyPolicy").unwrap_or_else(|| "Allow".into()),
    );
    w.kv(
        0,
        "Suspend",
        &o.pointer("/spec/suspend")
            .map(text)
            .unwrap_or_else(|| "False".into()),
    );
    w.kv(
        0,
        "Successful Job History Limit",
        &o.pointer("/spec/successfulJobsHistoryLimit")
            .map(text)
            .unwrap_or_else(|| "3".into()),
    );
    w.kv(
        0,
        "Failed Job History Limit",
        &o.pointer("/spec/failedJobsHistoryLimit")
            .map(text)
            .unwrap_or_else(|| "1".into()),
    );
    w.kv(
        0,
        "Last Schedule Time",
        &s(o, "/status/lastScheduleTime").unwrap_or_else(|| "<unset>".into()),
    );
    let active: Vec<String> = arr(o, "/status/active")
        .iter()
        .filter_map(|a| a.get("name").and_then(|v| v.as_str()).map(String::from))
        .collect();
    w.kv(
        0,
        "Active Jobs",
        &if active.is_empty() {
            "<none>".into()
        } else {
            active.join(", ")
        },
    );
    pod_template(w, o, row);
}

fn pvc(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.kv(
        0,
        "StorageClass",
        &s(o, "/spec/storageClassName")
            .or_else(|| row.cells.get(2).cloned())
            .unwrap_or_default(),
    );
    w.kv(
        0,
        "Status",
        &s(o, "/status/phase").unwrap_or_else(|| row.status.clone()),
    );
    w.kv(
        0,
        "Volume",
        &s(o, "/spec/volumeName")
            .or_else(|| row.cells.first().cloned())
            .unwrap_or_default(),
    );
    w.kv(
        0,
        "Capacity",
        &o.pointer("/status/capacity/storage")
            .map(text)
            .or_else(|| row.cells.get(1).cloned())
            .unwrap_or_default(),
    );
    w.kv(
        0,
        "Access Modes",
        &o.pointer("/spec/accessModes")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(text).collect::<Vec<_>>().join(","))
            .unwrap_or_default(),
    );
    w.kv(
        0,
        "VolumeMode",
        &s(o, "/spec/volumeMode").unwrap_or_else(|| "Filesystem".into()),
    );
}

fn pv(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    w.kv(
        0,
        "StorageClass",
        &s(o, "/spec/storageClassName").unwrap_or_default(),
    );
    w.kv(
        0,
        "Status",
        &s(o, "/status/phase").unwrap_or_else(|| row.status.clone()),
    );
    let claim = o.pointer("/spec/claimRef").map(|c| {
        format!(
            "{}/{}",
            c.get("namespace").map(text).unwrap_or_default(),
            c.get("name").map(text).unwrap_or_default()
        )
    });
    w.kv(0, "Claim", &claim.unwrap_or_default());
    w.kv(
        0,
        "Reclaim Policy",
        &s(o, "/spec/persistentVolumeReclaimPolicy").unwrap_or_default(),
    );
    w.kv(
        0,
        "Access Modes",
        &o.pointer("/spec/accessModes")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(text).collect::<Vec<_>>().join(","))
            .unwrap_or_default(),
    );
    w.kv(
        0,
        "Capacity",
        &o.pointer("/spec/capacity/storage")
            .map(text)
            .unwrap_or_default(),
    );
    if let Some(src) = o.get("spec").and_then(|v| v.as_object()).and_then(|m| {
        m.iter().find(|(k, _)| {
            matches!(
                k.as_str(),
                "csi" | "hostPath" | "nfs" | "awsElasticBlockStore" | "local"
            )
        })
    }) {
        w.section(0, "Source");
        w.kv(1, "Type", &title_case(src.0));
        generic_value(w, 1, src.1);
    }
}

fn hpa(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    if let Some(t) = o.pointer("/spec/scaleTargetRef") {
        w.kv(
            0,
            "Reference",
            &format!(
                "{}/{}",
                t.get("kind").map(text).unwrap_or_default(),
                t.get("name").map(text).unwrap_or_default()
            ),
        );
    }
    let metrics: Vec<String> = arr(o, "/spec/metrics")
        .iter()
        .map(|m| {
            let r = m.get("resource").cloned().unwrap_or(Value::Null);
            format!(
                "resource {} on pods (as a percentage of request):  {}%",
                r.get("name").map(text).unwrap_or_default(),
                r.pointer("/target/averageUtilization")
                    .map(text)
                    .unwrap_or_else(|| "?".into())
            )
        })
        .collect();
    if !metrics.is_empty() {
        w.kv(0, "Metrics", &metrics.join("\n"));
    }
    w.kv(
        0,
        "Min replicas",
        &o.pointer("/spec/minReplicas")
            .map(text)
            .unwrap_or_else(|| "1".into()),
    );
    w.kv(
        0,
        "Max replicas",
        &o.pointer("/spec/maxReplicas").map(text).unwrap_or_default(),
    );
    let target = o
        .pointer("/spec/scaleTargetRef/kind")
        .map(text)
        .unwrap_or_else(|| "Deployment".into());
    w.kv(
        0,
        &format!("{target} pods"),
        &format!(
            "{} current / {} desired",
            o.pointer("/status/currentReplicas")
                .map(text)
                .unwrap_or_else(|| "0".into()),
            o.pointer("/status/desiredReplicas")
                .map(text)
                .unwrap_or_else(|| "0".into())
        ),
    );
    conditions(w, o, row);
}

fn service_account(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    let names = |p: &str| -> String {
        let v: Vec<String> = arr(o, p)
            .iter()
            .filter_map(|x| x.get("name").and_then(|v| v.as_str()).map(String::from))
            .collect();
        if v.is_empty() {
            "<none>".into()
        } else {
            v.join("\n")
        }
    };
    w.kv(0, "Image pull secrets", &names("/imagePullSecrets"));
    w.kv(0, "Mountable secrets", &names("/secrets"));
    w.kv(0, "Tokens", "<none>");
}

fn role(w: &mut Doc, row: &ResourceRow, o: &Value) {
    w.kv(0, "Name", &row.name);
    if let Some(ns) = &row.namespace {
        w.kv(0, "Namespace", ns);
    }
    w.kv(
        0,
        "Labels",
        &map_lines(o.pointer("/metadata/labels"), &row.labels),
    );
    w.kv(
        0,
        "Annotations",
        &map_lines(o.pointer("/metadata/annotations"), &row.annotations),
    );
    w.raw(0, "PolicyRule:");
    let rows: Vec<Vec<String>> = arr(o, "/rules")
        .iter()
        .flat_map(|r| {
            let list = |k: &str| {
                r.get(k)
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().map(text).collect::<Vec<_>>())
                    .unwrap_or_default()
            };
            let groups = list("apiGroups");
            let names = list("resourceNames");
            let verbs = format!("[{}]", list("verbs").join(" "));
            let names = format!("[{}]", names.join(" "));
            let urls = list("nonResourceURLs");
            if !urls.is_empty() {
                return vec![vec![String::new(), urls.join(" "), names, verbs]];
            }
            list("resources")
                .into_iter()
                .flat_map(|res| {
                    let groups = groups.clone();
                    let names = names.clone();
                    let verbs = verbs.clone();
                    let groups = if groups.is_empty() {
                        vec![String::new()]
                    } else {
                        groups
                    };
                    groups.into_iter().map(move |g| {
                        vec![
                            if g.is_empty() {
                                res.clone()
                            } else {
                                format!("{res}.{g}")
                            },
                            String::new(),
                            names.clone(),
                            verbs.clone(),
                        ]
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    w.table(
        1,
        &["Resources", "Non-Resource URLs", "Resource Names", "Verbs"],
        rows,
    );
}

fn binding(w: &mut Doc, row: &ResourceRow, o: &Value) {
    w.kv(0, "Name", &row.name);
    if let Some(ns) = &row.namespace {
        w.kv(0, "Namespace", ns);
    }
    w.kv(
        0,
        "Labels",
        &map_lines(o.pointer("/metadata/labels"), &row.labels),
    );
    w.kv(
        0,
        "Annotations",
        &map_lines(o.pointer("/metadata/annotations"), &row.annotations),
    );
    w.section(0, "Role");
    w.kv(1, "Kind", &s(o, "/roleRef/kind").unwrap_or_default());
    w.kv(1, "Name", &s(o, "/roleRef/name").unwrap_or_default());
    w.raw(0, "Subjects:");
    let rows: Vec<Vec<String>> = arr(o, "/subjects")
        .iter()
        .map(|x| {
            vec![
                x.get("kind").map(text).unwrap_or_default(),
                x.get("name").map(text).unwrap_or_default(),
                x.get("namespace").map(text).unwrap_or_default(),
            ]
        })
        .collect();
    w.table(1, &["Kind", "Name", "Namespace"], rows);
}

fn namespace(w: &mut Doc, row: &ResourceRow, o: &Value) {
    w.kv(0, "Name", &row.name);
    w.kv(
        0,
        "Labels",
        &map_lines(o.pointer("/metadata/labels"), &row.labels),
    );
    w.kv(
        0,
        "Annotations",
        &map_lines(o.pointer("/metadata/annotations"), &row.annotations),
    );
    w.kv(
        0,
        "Status",
        &s(o, "/status/phase").unwrap_or_else(|| row.status.clone()),
    );
    w.raw(0, "");
    w.raw(0, "No resource quota.");
    w.raw(0, "");
    w.raw(0, "No LimitRange resource.");
}

fn event(w: &mut Doc, row: &ResourceRow, o: &Value) {
    w.kv(0, "Name", &row.name);
    if let Some(ns) = &row.namespace {
        w.kv(0, "Namespace", ns);
    }
    w.kv(
        0,
        "Type",
        &s(o, "/type").unwrap_or_else(|| row.status.clone()),
    );
    w.kv(0, "Reason", &s(o, "/reason").unwrap_or_default());
    if let Some(io) = o.get("involvedObject") {
        w.section(0, "Involved Object");
        generic_value(w, 1, io);
    }
    w.kv(
        0,
        "Count",
        &o.get("count").map(text).unwrap_or_else(|| "1".into()),
    );
    if let Some(src) = o.pointer("/source/component") {
        w.kv(0, "Source", &text(src));
    }
    w.kv(
        0,
        "Message",
        &s(o, "/message")
            .or_else(|| row.event_message.clone())
            .unwrap_or_default(),
    );
}

fn helm(w: &mut Doc, row: &ResourceRow, _o: &Value) {
    w.kv(0, "Name", &row.name);
    if let Some(ns) = &row.namespace {
        w.kv(0, "Namespace", ns);
    }
    w.kv(
        0,
        "Chart",
        row.cells.first().map(String::as_str).unwrap_or(""),
    );
    w.kv(
        0,
        "App Version",
        row.cells.get(1).map(String::as_str).unwrap_or(""),
    );
    w.kv(
        0,
        "Revision",
        row.cells.get(2).map(String::as_str).unwrap_or(""),
    );
    w.kv(0, "Status", &row.status);
    w.kv(0, "Updated", &row.age);
}

/// Any object: metadata, then every other top-level field in kubectl's custom-resource layout.
fn generic(w: &mut Doc, row: &ResourceRow, o: &Value) {
    header(w, row, o);
    if let Some(v) = s(o, "/apiVersion") {
        w.kv(0, "API Version", &v);
    }
    if let Some(k) = s(o, "/kind") {
        w.kv(0, "Kind", &k);
    }
    if let Some(m) = o.as_object() {
        for (k, v) in m {
            if matches!(k.as_str(), "apiVersion" | "kind" | "metadata") {
                continue;
            }
            field(w, 0, k, v);
        }
    }
}

fn field(w: &mut Doc, indent: usize, key: &str, v: &Value) {
    match v {
        Value::Object(m) if !m.is_empty() => {
            w.section(indent, &title_case(key));
            generic_value(w, indent + 1, v);
        }
        Value::Array(a) if a.iter().any(|x| x.is_object()) => {
            w.section(indent, &title_case(key));
            generic_value(w, indent + 1, v);
        }
        Value::Array(a) => {
            w.kv(
                indent,
                &title_case(key),
                &a.iter().map(text).collect::<Vec<_>>().join("\n"),
            );
        }
        _ => w.kv(indent, &title_case(key), &text(v)),
    }
}

fn generic_value(w: &mut Doc, indent: usize, v: &Value) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                field(w, indent, k, v);
            }
        }
        Value::Array(a) => {
            for item in a {
                match item {
                    Value::Object(m) => {
                        let mut first = true;
                        for (k, v) in m {
                            let key = if first {
                                format!("- {}", title_case(k))
                            } else {
                                format!("  {}", title_case(k))
                            };
                            first = false;
                            match v {
                                Value::Object(_) | Value::Array(_) => {
                                    w.section(indent, &key);
                                    generic_value(w, indent + 2, v);
                                }
                                _ => w.kv(indent, &key, &text(v)),
                            }
                        }
                    }
                    _ => w.raw(indent, &text(item)),
                }
            }
        }
        _ => w.raw(indent, &text(v)),
    }
}

fn events(w: &mut Doc, row: &ResourceRow, snap: &ClusterSnapshot) {
    let kind_name = row
        .raw_json
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut evs: Vec<&ResourceRow> = snap
        .rows(ResourceKind::Events)
        .iter()
        .filter(|e| {
            let io = e
                .raw_json
                .get("involvedObject")
                .or(e.raw_json.get("regarding"));
            match io {
                Some(io) => {
                    io.get("name").and_then(|v| v.as_str()).is_some_and(|n| {
                        n == row.name || n.rsplit('/').next() == Some(row.name.as_str())
                    }) && (row.namespace.is_none()
                        || io
                            .get("namespace")
                            .and_then(|v| v.as_str())
                            .is_none_or(|n| Some(n) == row.namespace.as_deref()))
                        && io
                            .get("kind")
                            .and_then(|v| v.as_str())
                            .is_none_or(|k| kind_name.is_empty() || k == kind_name)
                }
                None => e.name.contains(&row.name),
            }
        })
        .collect();
    evs.sort_by_key(|e| std::cmp::Reverse(e.created_ts));
    if evs.is_empty() {
        w.kv(0, "Events", "<none>");
        return;
    }
    w.raw(0, "Events:");
    let rows = evs
        .into_iter()
        .map(|e| {
            let o = &e.raw_json;
            vec![
                s(o, "/type").unwrap_or_else(|| e.status.clone()),
                s(o, "/reason")
                    .or_else(|| e.cells.first().cloned())
                    .unwrap_or_default(),
                e.age.clone(),
                o.pointer("/source/component")
                    .or(o.get("reportingController"))
                    .map(text)
                    .unwrap_or_default(),
                s(o, "/message")
                    .or_else(|| e.event_message.clone())
                    .unwrap_or_default(),
            ]
        })
        .collect();
    w.table(1, &["Type", "Reason", "Age", "From", "Message"], rows);
}

// ---------- Helpers ----------

fn s(o: &Value, p: &str) -> Option<String> {
    o.pointer(p).and_then(|v| match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    })
}

fn arr(o: &Value, p: &str) -> Vec<Value> {
    o.pointer(p)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "<nil>".into(),
        other => other.to_string(),
    }
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() { "—" } else { s }
}

fn lines_or_none(v: &[String]) -> String {
    if v.is_empty() {
        "<none>".into()
    } else {
        v.join("\n")
    }
}

fn map_lines(v: Option<&Value>, fallback: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> = v
        .and_then(|v| v.as_object())
        .map(|m| m.iter().map(|(k, v)| (k.clone(), text(v))).collect())
        .unwrap_or_default();
    if pairs.is_empty() {
        pairs = fallback.to_vec();
    }
    pairs.sort();
    if pairs.is_empty() {
        return "<none>".into();
    }
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn map_inline(v: Option<&Value>) -> String {
    let s = map_lines(v, &[]);
    if s == "<none>" {
        s
    } else {
        s.replace('\n', ",")
    }
}

fn selector(v: Option<&Value>) -> String {
    let Some(v) = v else { return "<none>".into() };
    let mut parts: Vec<String> = v
        .get("matchLabels")
        .and_then(|m| m.as_object())
        .map(|m| m.iter().map(|(k, v)| format!("{k}={}", text(v))).collect())
        .unwrap_or_default();
    for e in v
        .get("matchExpressions")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let key = e.get("key").map(text).unwrap_or_default();
        let op = e
            .get("operator")
            .map(text)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let vals = e
            .get("values")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(text).collect::<Vec<_>>().join(","))
            .unwrap_or_default();
        parts.push(match op.as_str() {
            "exists" => key,
            "doesnotexist" => format!("!{key}"),
            _ => format!("{key} {op} ({vals})"),
        });
    }
    if parts.is_empty() {
        "<none>".into()
    } else {
        parts.join(",")
    }
}

fn controlled_by(o: &Value) -> Option<String> {
    let refs = o.pointer("/metadata/ownerReferences")?.as_array()?;
    let r = refs
        .iter()
        .find(|r| {
            r.get("controller")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        })
        .or(refs.first())?;
    Some(format!(
        "{}/{}",
        r.get("kind").map(text)?,
        r.get("name").map(text)?
    ))
}

/// `lastTransitionTime` → `Last Transition Time`, `podIP` → `Pod IP`.
pub fn title_case(k: &str) -> String {
    let chars: Vec<char> = k.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
            continue;
        }
        let prev = chars[i - 1];
        let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        if c.is_uppercase() && (prev.is_lowercase() || (prev.is_uppercase() && next_lower)) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

// ---------- Layout ----------

enum Line {
    Kv {
        indent: usize,
        key: String,
        val: String,
    },
    Raw {
        indent: usize,
        text: String,
    },
}

/// Lines laid out like `kubectl describe`: aligned `Key:  value` blocks, nested sections,
/// and dash-underlined tables.
#[derive(Default)]
struct Doc {
    lines: Vec<Line>,
}

impl Doc {
    fn kv(&mut self, indent: usize, key: &str, val: &str) {
        self.lines.push(Line::Kv {
            indent,
            key: key.into(),
            val: val.into(),
        });
    }
    fn section(&mut self, indent: usize, key: &str) {
        self.lines.push(Line::Raw {
            indent,
            text: format!("{key}:"),
        });
    }
    fn raw(&mut self, indent: usize, text: &str) {
        self.lines.push(Line::Raw {
            indent,
            text: text.into(),
        });
    }
    fn nest(&mut self, indent: usize, other: Doc) {
        for l in other.lines {
            self.lines.push(match l {
                Line::Kv {
                    indent: i,
                    key,
                    val,
                } => Line::Kv {
                    indent: i + indent,
                    key,
                    val,
                },
                Line::Raw { indent: i, text } => Line::Raw {
                    indent: i + indent,
                    text,
                },
            });
        }
    }
    fn table(&mut self, indent: usize, headers: &[&str], rows: Vec<Vec<String>>) {
        let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
        for r in &rows {
            for (i, c) in r.iter().enumerate() {
                if let Some(w) = widths.get_mut(i) {
                    *w = (*w).max(c.chars().count());
                }
            }
        }
        let fmt = |cells: Vec<String>| -> String {
            let n = cells.len();
            cells
                .into_iter()
                .enumerate()
                .map(|(i, c)| {
                    if i + 1 == n {
                        c
                    } else {
                        format!("{c:<w$}", w = widths[i])
                    }
                })
                .collect::<Vec<_>>()
                .join("   ")
                .trim_end()
                .to_string()
        };
        self.raw(
            indent,
            &fmt(headers.iter().map(|h| h.to_string()).collect()),
        );
        self.raw(
            indent,
            &fmt(headers.iter().map(|h| "-".repeat(h.len())).collect()),
        );
        for r in rows {
            self.raw(indent, &fmt(r));
        }
    }

    fn render(&self) -> String {
        let mut out = String::new();
        let mut i = 0;
        while i < self.lines.len() {
            match &self.lines[i] {
                Line::Raw { indent, text } => {
                    out.push_str(&"  ".repeat(*indent));
                    out.push_str(text);
                    out.push('\n');
                    i += 1;
                }
                Line::Kv { indent, .. } => {
                    // Align a run of key/value lines at the same indent.
                    let ind = *indent;
                    let mut j = i;
                    let mut width = 0;
                    while let Some(Line::Kv { indent, key, .. }) = self.lines.get(j) {
                        if *indent != ind {
                            break;
                        }
                        width = width.max(key.chars().count() + 1);
                        j += 1;
                    }
                    for l in &self.lines[i..j] {
                        if let Line::Kv { key, val, .. } = l {
                            let pad = "  ".repeat(ind);
                            let label = format!("{key}:");
                            let col = width + 2;
                            let mut vals = val.lines();
                            let first = vals.next().unwrap_or("");
                            out.push_str(format!("{pad}{label:<col$}{first}").trim_end());
                            out.push('\n');
                            for cont in vals {
                                out.push_str(&format!("{pad}{:col$}{cont}\n", ""));
                            }
                        }
                    }
                    i = j;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_snapshot;
    use serde_json::json;

    fn row(kind: ResourceKind, raw: Value) -> ResourceRow {
        let name = raw
            .pointer("/metadata/name")
            .and_then(|v| v.as_str())
            .unwrap_or("x")
            .to_string();
        let namespace = raw
            .pointer("/metadata/namespace")
            .and_then(|v| v.as_str())
            .map(String::from);
        ResourceRow {
            uid: name.clone(),
            kind,
            name,
            namespace,
            status: String::new(),
            subtitle: String::new(),
            age: "1d".into(),
            created_ts: 0,
            cells: vec![],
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
            crd_meta: None,
            raw_json: raw,
        }
    }

    #[test]
    fn describes_a_full_pod_like_kubectl() {
        let p = row(
            ResourceKind::Pods,
            json!({
                "apiVersion": "v1", "kind": "Pod",
                "metadata": { "name": "web-1", "namespace": "shop", "labels": { "app": "web" },
                    "ownerReferences": [{ "kind": "ReplicaSet", "name": "web-5d8", "controller": true }] },
                "spec": { "nodeName": "n1", "serviceAccountName": "web",
                    "containers": [{ "name": "web", "image": "nginx:1.27", "ports": [{ "containerPort": 80 }],
                        "resources": { "limits": { "cpu": "100m" }, "requests": { "cpu": "10m" } },
                        "readinessProbe": { "httpGet": { "path": "/", "port": 80 } },
                        "volumeMounts": [{ "name": "cfg", "mountPath": "/etc/cfg", "readOnly": true }] }],
                    "volumes": [{ "name": "cfg", "configMap": { "name": "web-config" } }] },
                "status": { "phase": "Running", "podIP": "10.0.0.5", "qosClass": "Burstable",
                    "conditions": [{ "type": "Ready", "status": "True" }],
                    "containerStatuses": [{ "name": "web", "ready": true, "restartCount": 2, "state": { "running": { "startedAt": "2026-12-01T00:00:00Z" } } }] }
            }),
        );
        let mut snap = demo_snapshot();
        let mut ev = row(
            ResourceKind::Events,
            json!({ "type": "Warning", "reason": "BackOff", "message": "Back-off restarting", "involvedObject": { "kind": "Pod", "name": "web-1", "namespace": "shop" } }),
        );
        ev.age = "2m".into();
        snap.resources.insert(ResourceKind::Events, vec![ev]);
        let out = describe(&p, &snap);
        assert!(out.starts_with("Name:"), "{out}");
        assert!(out.contains("Namespace:"));
        assert!(out.contains("Service Account:  web"), "{out}");
        assert!(
            out.contains("Controlled By:    ReplicaSet/web-5d8"),
            "{out}"
        );
        assert!(out.contains("Restart Count:  2"), "{out}");
        assert!(out.contains("http-get http://:80/"), "{out}");
        assert!(out.contains("/etc/cfg from cfg (ro)"));
        assert!(out.contains("ConfigMap (a volume populated by a ConfigMap)"));
        assert!(out.contains("Events:"));
        assert!(out.contains("BackOff"));
        assert!(out.contains("Back-off restarting"));
    }

    #[test]
    fn generic_fallback_prints_every_field() {
        let w = row(
            ResourceKind::Dynamic,
            json!({ "apiVersion": "demo.qubit.dev/v1", "kind": "Widget",
                "metadata": { "name": "blue", "namespace": "shop" },
                "spec": { "color": "blue", "sizeInches": 3, "parts": [{ "name": "a" }] },
                "status": { "phase": "Ready" } }),
        );
        let out = describe(&w, &demo_snapshot());
        assert!(out.contains("Kind:"));
        assert!(out.contains("Spec:"));
        assert!(out.contains("Size Inches:  3"), "{out}");
        assert!(out.contains("- Name:  a"), "{out}");
        assert!(out.contains("Events:"), "{out}");
    }

    #[test]
    fn every_demo_row_describes() {
        let snap = demo_snapshot();
        for rows in snap.resources.values() {
            for r in rows {
                let out = describe(r, &snap);
                assert!(out.contains(&r.name), "{:?} {}", r.kind, r.name);
            }
        }
    }

    #[test]
    fn title_case_splits_camel_case() {
        assert_eq!(title_case("lastTransitionTime"), "Last Transition Time");
        assert_eq!(title_case("podIP"), "Pod IP");
        assert_eq!(title_case("kubeletVersion"), "Kubelet Version");
    }
}
