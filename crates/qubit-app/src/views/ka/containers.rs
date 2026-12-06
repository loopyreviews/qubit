//! The inspector's Containers card: every container (init ones too) with image, state, restarts,
//! ports, probes and resources, and per-container Logs / Shell / Attach / Forward / Set Image.

use crate::workspace::{InspectorTab, Workspace};
use gpui::{AnyElement, Context, FontWeight, div, prelude::*};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    FONT_MONO, QubitTheme, alpha, qubit_card, qubit_pill_secondary, qubit_status_pill, qubit_tag_pill, selectable_text,
    spx as px, status_color,
};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContainerDetail {
    pub name: String,
    pub image: String,
    pub init: bool,
    /// From the pod's status (pods only).
    pub state: Option<String>,
    pub ready: Option<bool>,
    pub restarts: i64,
    /// "8080/TCP http".
    pub ports: Vec<String>,
    /// ("Liveness", "HTTP /healthz :8080").
    pub probes: Vec<(&'static str, String)>,
    /// "CPU 100m/500m", "MEM 64Mi/—".
    pub resources: Vec<String>,
}

fn s(v: &Value, p: &str) -> Option<String> {
    v.pointer(p).and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn probe_text(p: &Value) -> String {
    let port = |h: &Value| s(h, "/port").map(|x| format!(" :{x}")).unwrap_or_default();
    if let Some(h) = p.get("httpGet") {
        format!("HTTP {}{}", s(h, "/path").unwrap_or_else(|| "/".into()), port(h))
    } else if let Some(h) = p.get("tcpSocket") {
        format!("TCP{}", port(h))
    } else if let Some(h) = p.get("grpc") {
        format!("gRPC{}", port(h))
    } else if let Some(cmd) = p.pointer("/exec/command").and_then(|c| c.as_array()) {
        let full = cmd.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ");
        if full.chars().count() > 32 { format!("{}…", full.chars().take(31).collect::<String>()) } else { full }
    } else {
        "Custom".into()
    }
}

fn state_of(status: &Value) -> Option<String> {
    let st = status.get("state")?.as_object()?;
    let (k, v) = st.iter().next()?;
    let reason = v.get("reason").and_then(|r| r.as_str());
    Some(match (k.as_str(), reason) {
        ("running", _) => "Running".into(),
        (_, Some(r)) => r.to_string(),
        ("waiting", None) => "Waiting".into(),
        ("terminated", None) => "Terminated".into(),
        (other, None) => other.to_string(),
    })
}

/// Every container of a pod (or a workload's pod template), init containers first.
pub fn container_details(kind: ResourceKind, obj: &Value) -> Vec<ContainerDetail> {
    let spec = match kind {
        ResourceKind::Pods => obj.get("spec"),
        ResourceKind::CronJobs => obj.pointer("/spec/jobTemplate/spec/template/spec"),
        _ => obj.pointer("/spec/template/spec"),
    };
    let Some(spec) = spec else { return Vec::new() };
    let mut out = Vec::new();
    for (list, statuses, init) in [("initContainers", "initContainerStatuses", true), ("containers", "containerStatuses", false)] {
        let status_list = obj.pointer(&format!("/status/{statuses}")).and_then(|v| v.as_array());
        for c in spec.get(list).and_then(|v| v.as_array()).into_iter().flatten() {
            let name = s(c, "/name").unwrap_or_default();
            let st = status_list.and_then(|l| l.iter().find(|x| x.get("name").and_then(|n| n.as_str()) == Some(name.as_str())));
            let ports = c
                .get("ports")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|p| {
                    let port = s(p, "/containerPort")?;
                    let proto = s(p, "/protocol").unwrap_or_else(|| "TCP".into());
                    Some(match s(p, "/name") {
                        Some(n) => format!("{port}/{proto} {n}"),
                        None => format!("{port}/{proto}"),
                    })
                })
                .collect();
            let probes = [("Startup", "startupProbe"), ("Readiness", "readinessProbe"), ("Liveness", "livenessProbe")]
                .into_iter()
                .filter_map(|(label, key)| c.get(key).map(|p| (label, probe_text(p))))
                .collect();
            let res = |kind: &str, unit: &str| {
                let req = s(c, &format!("/resources/requests/{kind}"));
                let lim = s(c, &format!("/resources/limits/{kind}"));
                (req.is_some() || lim.is_some())
                    .then(|| format!("{unit} {}/{}", req.unwrap_or_else(|| "—".into()), lim.unwrap_or_else(|| "—".into())))
            };
            out.push(ContainerDetail {
                image: s(c, "/image").unwrap_or_default(),
                init,
                state: st.and_then(state_of),
                ready: st.and_then(|x| x.get("ready")).and_then(|r| r.as_bool()),
                restarts: st.and_then(|x| x.get("restartCount")).and_then(|r| r.as_i64()).unwrap_or(0),
                ports,
                probes,
                resources: [res("cpu", "CPU"), res("memory", "MEM")].into_iter().flatten().collect(),
                name,
            });
        }
    }
    out
}

impl Workspace {
    /// Replaces the old Containers card; `None` when the row has no containers.
    pub(crate) fn render_ka_containers(&self, row: &ResourceRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut details = container_details(row.kind, &row.raw_json);
        // Rows built without a raw status (demo data) still carry a per-container summary.
        for d in details.iter_mut().filter(|d| d.state.is_none() && !d.init) {
            if let Some(c) = row.containers.iter().find(|c| c.name == d.name).filter(|c| !c.state.is_empty()) {
                d.state = Some(c.state.clone());
                d.ready = Some(c.ready);
                d.restarts = c.restarts as i64;
            }
        }
        if details.is_empty() {
            return None;
        }
        let t = QubitTheme::of(cx);
        let is_pod = row.kind == ResourceKind::Pods;
        let ro = self.read_only();
        let can_set_image = !ro && qubit_kube::actions::supports_set_image(row.kind);
        let running_count = details.iter().filter(|d| !d.init).count();
        let title = if details.len() > running_count {
            format!("Containers ({running_count} + {} init)", details.len() - running_count)
        } else {
            format!("Containers ({running_count})")
        };
        let uid = row.uid.clone();
        // Live per-container usage from Prometheus or VictoriaMetrics (views/usage), for pods.
        let usage = if is_pod { self.usage_for(row) } else { None };
        let range_switch = usage.is_some().then(|| self.usage_range_switch(&t, cx));
        let usage_pending = is_pod && self.usage_pending(row);
        let cards = details.into_iter().enumerate().map(|(i, c)| {
            let fwd_ports = is_pod && !c.ports.is_empty() && !c.init;
            let running = c.state.as_deref() == Some("Running");
            let dot = match (c.ready, &c.state) {
                (Some(true), _) => t.ok,
                (_, Some(s)) if s == "Completed" => t.muted,
                (Some(false), _) => t.warn,
                _ => alpha(t.muted, 0.6),
            };
            let pill_label = c.state.clone().map(|s| if c.restarts > 0 { format!("{s} · {} restarts", c.restarts) } else { s });
            let pill = pill_label.map(|l| {
                let col = status_color(c.state.as_deref().unwrap_or(""), &t);
                qubit_status_pill(l, col, &t)
            });
            let summary = row.containers.iter().find(|s| s.name == c.name);
            let live = usage
                .and_then(|u| u.containers.iter().find(|x| x.name == c.name))
                .zip(summary)
                .map(|(u, s)| crate::views::usage::container_usage(s, u, row, &t));
            let mut chips: Vec<String> = c.ports.clone();
            // With live usage the bars carry request and limit.
            if live.is_none() && !usage_pending {
                chips.extend(c.resources.iter().cloned());
            }
            let name = c.name.clone();
            let actions = {
                let mut a = div().flex().items_center().flex_wrap().gap(px(5.0));
                if is_pod {
                    let n = name.clone();
                    a = a.child(qubit_pill_secondary(("ka-ctr-logs", i), "Logs", &t).on_click(cx.listener(move |this, _, window, cx| {
                        this.active_container = Some(n.clone());
                        this.set_inspector_tab(InspectorTab::Logs, window, cx);
                    })));
                    if !ro && !c.init && running {
                        let n = name.clone();
                        let u = uid.clone();
                        a = a.child(qubit_pill_secondary(("ka-ctr-shell", i), "Shell", &t).on_click(cx.listener(move |this, _, window, cx| {
                            this.active_container = Some(n.clone());
                            if this.ka.attach_uid.as_deref() == Some(u.as_str()) {
                                this.ka.attach_uid = None;
                                this.stop_exec_session();
                            }
                            this.set_inspector_tab(InspectorTab::Exec, window, cx);
                        })));
                        let n = name.clone();
                        let u = uid.clone();
                        a = a.child(qubit_pill_secondary(("ka-ctr-attach", i), "Attach", &t).on_click(cx.listener(move |this, _, window, cx| {
                            this.active_container = Some(n.clone());
                            if this.ka.attach_uid.as_deref() != Some(u.as_str()) {
                                this.ka.attach_uid = Some(u.clone());
                                this.stop_exec_session();
                            }
                            this.set_inspector_tab(InspectorTab::Exec, window, cx);
                        })));
                    }
                    if fwd_ports {
                        let n = name.clone();
                        let u = uid.clone();
                        a = a.child(qubit_pill_secondary(("ka-ctr-fwd", i), "Forward", &t).on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(row) = this.snapshot.rows(ResourceKind::Pods).iter().find(|r| r.uid == u).cloned() {
                                this.ka_open_port_forward(&row, Some(&n), window, cx);
                            }
                        })));
                    }
                }
                if can_set_image {
                    let n = name.clone();
                    let (u, kind) = (uid.clone(), row.kind);
                    a = a.child(qubit_pill_secondary(("ka-ctr-image", i), "Set Image", &t).on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(row) = this.snapshot.rows(kind).iter().find(|r| r.uid == u).cloned() {
                            this.ka_open_set_image(&row, Some(&n), window, cx);
                        }
                    })));
                }
                a
            };
            div()
                .id(("ka-ctr", i))
                .p(px(10.0))
                .rounded(px(9.0))
                .bg(t.pane)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .min_w_0()
                                .child(div().size(px(7.0)).flex_shrink_0().rounded(px(999.0)).bg(dot))
                                .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_size(px(13.0)).text_color(t.ink).child(selectable_text(
                                    format!("ka-ctr-name-{}-{i}", row.uid),
                                    c.name.clone(),
                                    alpha(t.accent, 0.28),
                                )))
                                .when(c.init, |d| d.child(crate::ssh::widgets::badge("INIT", t.amber, gpui::white(), None))),
                        )
                        .when_some(pill, |d, p| d.child(p)),
                )
                .child(div().font_family(FONT_MONO).text_size(px(11.0)).text_color(t.muted).child(selectable_text(
                    format!("ka-ctr-img-{}-{i}", row.uid),
                    c.image.clone(),
                    alpha(t.accent, 0.28),
                )))
                .when(usage_pending && !c.init, |d| d.child(crate::views::usage::usage_skeleton(&t)))
                .when_some(live, |d, l| d.child(l))
                .when(!chips.is_empty(), |d| {
                    d.child(div().flex().items_center().flex_wrap().gap(px(4.0)).children(chips.into_iter().map(|c| qubit_tag_pill(c, &t))))
                })
                .when(!c.probes.is_empty(), |d| {
                    d.child(div().flex().flex_col().gap(px(2.0)).children(c.probes.iter().map(|(k, v)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(11.5))
                            .child(div().w(px(64.0)).flex_shrink_0().text_color(t.muted).child(*k))
                            .child(div().min_w_0().truncate().font_family(FONT_MONO).text_size(px(11.0)).text_color(t.ink_soft).child(v.clone()))
                    })))
                })
                .child(actions)
        });
        Some(
            qubit_card(&t)
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(title))
                        .children(range_switch),
                )
                .children(cards)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_containers_probes_ports_and_status() {
        let pod = json!({
            "spec": {
                "initContainers": [{ "name": "migrate", "image": "app:1" }],
                "containers": [{
                    "name": "web", "image": "nginx:1.27",
                    "ports": [{ "containerPort": 80, "name": "http" }, { "containerPort": 53, "protocol": "UDP" }],
                    "readinessProbe": { "httpGet": { "path": "/healthz", "port": 80 } },
                    "livenessProbe": { "tcpSocket": { "port": "http" } },
                    "resources": { "requests": { "cpu": "100m" }, "limits": { "memory": "128Mi" } }
                }]
            },
            "status": {
                "initContainerStatuses": [{ "name": "migrate", "ready": false, "restartCount": 0,
                    "state": { "terminated": { "reason": "Completed" } } }],
                "containerStatuses": [{ "name": "web", "ready": true, "restartCount": 3,
                    "state": { "running": { "startedAt": "x" } } }]
            }
        });
        let d = container_details(ResourceKind::Pods, &pod);
        assert_eq!(d.len(), 2);
        assert!(d[0].init);
        assert_eq!(d[0].state.as_deref(), Some("Completed"));
        let web = &d[1];
        assert_eq!(web.state.as_deref(), Some("Running"));
        assert_eq!(web.ready, Some(true));
        assert_eq!(web.restarts, 3);
        assert_eq!(web.ports, vec!["80/TCP http", "53/UDP"]);
        assert_eq!(web.probes, vec![("Readiness", "HTTP /healthz :80".to_string()), ("Liveness", "TCP :http".to_string())]);
        assert_eq!(web.resources, vec!["CPU 100m/—", "MEM —/128Mi"]);
    }

    #[test]
    fn workload_templates_have_no_status() {
        let dep = json!({ "spec": { "template": { "spec": { "containers": [{ "name": "a", "image": "x",
            "startupProbe": { "exec": { "command": ["sh", "-c", "test -f /tmp/ready"] } } }] } } } });
        let d = container_details(ResourceKind::Deployments, &dep);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].state, None);
        assert_eq!(d[0].probes[0], ("Startup", "sh -c test -f /tmp/ready".to_string()));
    }
}
