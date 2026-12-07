//! Permissions (k9s `:rbac` / `:policy`): the effective RBAC rules of a ServiceAccount, User or
//! Group across every (Cluster)RoleBinding, who is bound to a Role or ClusterRole, and "can-i"
//! checks, evaluated locally from the snapshot and, on a live cluster, by the API server
//! (SelfSubjectAccessReview / SubjectAccessReview).

#[cfg(not(target_arch = "wasm32"))]
use crate::client::connect_context;
use crate::types::*;
use anyhow::Result;
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec, SubjectAccessReview,
    SubjectAccessReviewSpec,
};
#[cfg(not(target_arch = "wasm32"))]
use kube::Api;
#[cfg(not(target_arch = "wasm32"))]
use kube::api::PostParams;
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::rbac::*;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum SubjectKind {
    ServiceAccount,
    User,
    Group,
}

impl SubjectKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::ServiceAccount => "ServiceAccount",
            Self::User => "User",
            Self::Group => "Group",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "serviceaccount" | "sa" => Some(Self::ServiceAccount),
            "user" | "u" => Some(Self::User),
            "group" | "g" => Some(Self::Group),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct Subject {
    pub kind: SubjectKind,
    pub name: String,
    /// ServiceAccounts only.
    pub namespace: Option<String>,
}

impl Subject {
    pub fn display(&self) -> String {
        match (&self.kind, &self.namespace) {
            (SubjectKind::ServiceAccount, Some(ns)) => format!("{ns}/{}", self.name),
            _ => self.name.clone(),
        }
    }

    /// The username the API server sees.
    pub fn username(&self) -> Option<String> {
        match self.kind {
            SubjectKind::ServiceAccount => Some(format!(
                "system:serviceaccount:{}:{}",
                self.namespace.as_deref().unwrap_or("default"),
                self.name
            )),
            SubjectKind::User => Some(self.name.clone()),
            SubjectKind::Group => None,
        }
    }

    /// Groups the subject is implicitly in.
    pub fn implied_groups(&self) -> Vec<String> {
        match self.kind {
            SubjectKind::ServiceAccount => vec![
                "system:serviceaccounts".into(),
                format!(
                    "system:serviceaccounts:{}",
                    self.namespace.as_deref().unwrap_or("default")
                ),
                "system:authenticated".into(),
            ],
            SubjectKind::User => vec!["system:authenticated".into()],
            SubjectKind::Group => vec![self.name.clone()],
        }
    }

    fn from_binding_subject(v: &Value, binding_ns: Option<&str>) -> Option<Self> {
        let kind = SubjectKind::parse(v.get("kind")?.as_str()?)?;
        let name = v.get("name")?.as_str()?.to_string();
        let namespace = match kind {
            SubjectKind::ServiceAccount => v
                .get("namespace")
                .and_then(|n| n.as_str())
                .map(String::from)
                .or_else(|| binding_ns.map(String::from)),
            _ => None,
        };
        Some(Self {
            kind,
            name,
            namespace,
        })
    }

    fn matches(&self, other: &Subject) -> bool {
        self.kind == other.kind
            && self.name == other.name
            && (self.kind != SubjectKind::ServiceAccount || self.namespace == other.namespace)
    }
}

/// One rule a subject holds, and how it got it.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveRule {
    pub api_groups: Vec<String>,
    pub resources: Vec<String>,
    pub resource_names: Vec<String>,
    pub non_resource_urls: Vec<String>,
    pub verbs: Vec<String>,
    /// Namespace the rule applies in; `None` = every namespace (ClusterRoleBinding).
    pub scope: Option<String>,
    pub binding_kind: ResourceKind,
    pub binding_name: String,
    pub binding_namespace: Option<String>,
    pub role_kind: String,
    pub role_name: String,
    /// The group the subject matched through, when not named directly.
    pub via_group: Option<String>,
    /// The role the binding names doesn't exist.
    pub role_missing: bool,
}

impl EffectiveRule {
    /// `deployments.apps`, `pods`, `*.*`, or the URLs for non-resource rules.
    pub fn resource_label(&self) -> String {
        if !self.non_resource_urls.is_empty() {
            return self.non_resource_urls.join(", ");
        }
        let groups = if self.api_groups.is_empty() {
            vec![String::new()]
        } else {
            self.api_groups.clone()
        };
        let mut out = Vec::new();
        for r in &self.resources {
            for g in &groups {
                out.push(if g.is_empty() {
                    r.clone()
                } else {
                    format!("{r}.{g}")
                });
            }
        }
        let mut s = out.join(", ");
        if !self.resource_names.is_empty() {
            s.push_str(&format!(" [{}]", self.resource_names.join(", ")));
        }
        s
    }

    pub fn is_wildcard(&self) -> bool {
        self.verbs.iter().any(|v| v == "*")
            && (self.resources.iter().any(|r| r == "*")
                || self.non_resource_urls.iter().any(|u| u == "*"))
    }

    fn allows(
        &self,
        verb: &str,
        group: &str,
        resource: &str,
        namespace: Option<&str>,
        name: Option<&str>,
    ) -> bool {
        if let Some(scope) = &self.scope
            && namespace != Some(scope.as_str())
        {
            return false;
        }
        let any = |list: &[String], want: &str| list.iter().any(|x| x == "*" || x == want);
        if !any(&self.verbs, verb) || !any(&self.api_groups, group) {
            return false;
        }
        let res_ok = self.resources.iter().any(|r| {
            r == "*"
                || r == resource
                || (r.ends_with("/*") && resource.starts_with(r.trim_end_matches('*')))
                || (r.starts_with("*/")
                    && resource
                        .split_once('/')
                        .is_some_and(|(_, sub)| Some(sub) == r.strip_prefix("*/")))
        });
        if !res_ok {
            return false;
        }
        self.resource_names.is_empty()
            || name.is_some_and(|n| self.resource_names.iter().any(|x| x == n))
    }
}

fn str_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn find_role<'a>(
    snap: &'a ClusterSnapshot,
    kind: &str,
    name: &str,
    ns: Option<&str>,
) -> Option<&'a ResourceRow> {
    if kind == "ClusterRole" {
        snap.rows(ResourceKind::ClusterRoles)
            .iter()
            .find(|r| r.name == name)
    } else {
        snap.rows(ResourceKind::Roles)
            .iter()
            .find(|r| r.name == name && r.namespace.as_deref() == ns)
    }
}

/// Every rule `subject` holds, through direct bindings and the groups it belongs to.
pub fn effective_rules(snap: &ClusterSnapshot, subject: &Subject) -> Vec<EffectiveRule> {
    let groups: BTreeSet<String> = subject.implied_groups().into_iter().collect();
    let mut out = Vec::new();
    for bkind in [
        ResourceKind::ClusterRoleBindings,
        ResourceKind::RoleBindings,
    ] {
        for b in snap.rows(bkind) {
            let bns = if bkind == ResourceKind::RoleBindings {
                b.namespace.as_deref()
            } else {
                None
            };
            let subjects = b
                .raw_json
                .get("subjects")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut via: Option<Option<String>> = None;
            for s in &subjects {
                let Some(bs) = Subject::from_binding_subject(s, bns) else {
                    continue;
                };
                if bs.matches(subject) {
                    via = Some(None);
                    break;
                }
                if bs.kind == SubjectKind::Group
                    && groups.contains(&bs.name)
                    && subject.kind != SubjectKind::Group
                {
                    via = Some(Some(bs.name.clone()));
                }
            }
            let Some(via_group) = via else { continue };
            let role_kind = b
                .raw_json
                .pointer("/roleRef/kind")
                .and_then(|v| v.as_str())
                .unwrap_or("ClusterRole")
                .to_string();
            let role_name = b
                .raw_json
                .pointer("/roleRef/name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let role = find_role(snap, &role_kind, &role_name, bns);
            let base = EffectiveRule {
                api_groups: vec![],
                resources: vec![],
                resource_names: vec![],
                non_resource_urls: vec![],
                verbs: vec![],
                scope: bns.map(String::from),
                binding_kind: bkind,
                binding_name: b.name.clone(),
                binding_namespace: bns.map(String::from),
                role_kind: role_kind.clone(),
                role_name: role_name.clone(),
                via_group: via_group.clone(),
                role_missing: role.is_none(),
            };
            match role {
                Some(r) => {
                    for rule in r
                        .raw_json
                        .get("rules")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default()
                    {
                        let mut e = base.clone();
                        e.api_groups = str_list(&rule, "apiGroups");
                        e.resources = str_list(&rule, "resources");
                        e.resource_names = str_list(&rule, "resourceNames");
                        e.non_resource_urls = str_list(&rule, "nonResourceURLs");
                        e.verbs = str_list(&rule, "verbs");
                        // Non-resource URLs only mean anything cluster-wide.
                        if !e.non_resource_urls.is_empty() && e.scope.is_some() {
                            continue;
                        }
                        out.push(e);
                    }
                }
                None => out.push(base),
            }
        }
    }
    out
}

/// A binding that grants a role, with its subjects.
#[derive(Clone, Debug)]
pub struct RoleBindingRef {
    pub binding_kind: ResourceKind,
    pub binding_name: String,
    pub namespace: Option<String>,
    pub uid: String,
    pub subjects: Vec<Subject>,
}

/// Who is bound to a Role (`role_ns` set) or ClusterRole.
pub fn bound_to(
    snap: &ClusterSnapshot,
    role_kind: &str,
    role_name: &str,
    role_ns: Option<&str>,
) -> Vec<RoleBindingRef> {
    let mut out = Vec::new();
    for bkind in [
        ResourceKind::ClusterRoleBindings,
        ResourceKind::RoleBindings,
    ] {
        for b in snap.rows(bkind) {
            let rk = b
                .raw_json
                .pointer("/roleRef/kind")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let rn = b
                .raw_json
                .pointer("/roleRef/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if rk != role_kind || rn != role_name {
                continue;
            }
            if role_kind == "Role" && b.namespace.as_deref() != role_ns {
                continue;
            }
            let bns = if bkind == ResourceKind::RoleBindings {
                b.namespace.as_deref()
            } else {
                None
            };
            out.push(RoleBindingRef {
                binding_kind: bkind,
                binding_name: b.name.clone(),
                namespace: b.namespace.clone(),
                uid: b.uid.clone(),
                subjects: b
                    .raw_json
                    .get("subjects")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| Subject::from_binding_subject(s, bns))
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
    }
    out
}

/// Every subject the cluster knows about: ServiceAccounts plus anyone named in a binding.
pub fn known_subjects(snap: &ClusterSnapshot) -> Vec<Subject> {
    let mut set: BTreeSet<Subject> = snap
        .rows(ResourceKind::ServiceAccounts)
        .iter()
        .map(|sa| Subject {
            kind: SubjectKind::ServiceAccount,
            name: sa.name.clone(),
            namespace: sa.namespace.clone(),
        })
        .collect();
    for bkind in [
        ResourceKind::ClusterRoleBindings,
        ResourceKind::RoleBindings,
    ] {
        for b in snap.rows(bkind) {
            let bns = if bkind == ResourceKind::RoleBindings {
                b.namespace.as_deref()
            } else {
                None
            };
            for s in b
                .raw_json
                .get("subjects")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
            {
                if let Some(sub) = Subject::from_binding_subject(&s, bns) {
                    set.insert(sub);
                }
            }
        }
    }
    set.into_iter().collect()
}

/// A can-i question.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AccessQuery {
    pub verb: String,
    pub group: String,
    pub resource: String,
    pub namespace: Option<String>,
    pub name: Option<String>,
}

impl AccessQuery {
    /// Parse `get pods -n shop`, `create deployments.apps`, `delete pods/web-1 -n shop`, `list secrets --all-namespaces`.
    pub fn parse(s: &str) -> Option<Self> {
        let mut words = s.split_whitespace().peekable();
        let verb = words.next()?.to_ascii_lowercase();
        let target = words.next()?.to_string();
        let mut namespace = None;
        while let Some(w) = words.next() {
            match w {
                "-n" | "--namespace" => namespace = words.next().map(String::from),
                "-A" | "--all-namespaces" => namespace = None,
                _ => {
                    if let Some(ns) = w.strip_prefix("--namespace=") {
                        namespace = Some(ns.to_string());
                    }
                }
            }
        }
        const SUBRESOURCES: &[&str] = &[
            "log",
            "exec",
            "status",
            "scale",
            "portforward",
            "attach",
            "proxy",
            "eviction",
            "binding",
            "ephemeralcontainers",
            "*",
        ];
        let (base, sub, name) = match target.split_once('/') {
            Some((r, s)) if SUBRESOURCES.contains(&s) => (r.to_string(), Some(s.to_string()), None),
            Some((r, n)) if !n.is_empty() => (r.to_string(), None, Some(n.to_string())),
            _ => (target.trim_end_matches('/').to_string(), None, None),
        };
        let (base, group) = match base.split_once('.') {
            Some((r, g)) => (r.to_string(), g.to_string()),
            None => (base.clone(), default_group(&base).to_string()),
        };
        let resource = match sub {
            Some(s) => format!("{base}/{s}"),
            None => base,
        };
        Some(Self {
            verb,
            group,
            resource,
            namespace,
            name,
        })
    }
}

fn default_group(resource: &str) -> &'static str {
    match resource.split('/').next().unwrap_or(resource) {
        "deployments" | "statefulsets" | "daemonsets" | "replicasets" | "controllerrevisions" => {
            "apps"
        }
        "jobs" | "cronjobs" => "batch",
        "ingresses" | "networkpolicies" | "ingressclasses" => "networking.k8s.io",
        "roles" | "rolebindings" | "clusterroles" | "clusterrolebindings" => {
            "rbac.authorization.k8s.io"
        }
        "horizontalpodautoscalers" => "autoscaling",
        "storageclasses" | "csidrivers" | "volumeattachments" => "storage.k8s.io",
        "poddisruptionbudgets" => "policy",
        "customresourcedefinitions" => "apiextensions.k8s.io",
        "certificates" | "issuers" | "clusterissuers" => "cert-manager.io",
        _ => "",
    }
}

/// Local answer from the rules (the first rule that allows it).
pub fn local_can_i<'a>(rules: &'a [EffectiveRule], q: &AccessQuery) -> Option<&'a EffectiveRule> {
    rules.iter().find(|r| {
        r.non_resource_urls.is_empty()
            && r.allows(
                &q.verb,
                &q.group,
                &q.resource,
                q.namespace.as_deref(),
                q.name.as_deref(),
            )
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// The API server's answer: `(allowed, reason)`. With no subject, asks about the current user.
pub async fn server_can_i(
    context_name: &str,
    is_demo: bool,
    subject: Option<&Subject>,
    q: &AccessQuery,
) -> Result<(bool, String)> {
    if is_demo {
        anyhow::bail!("the demo cluster answers locally");
    }
    let (client, _) = connect_context(context_name).await?;
    let (resource, sub) = match q.resource.split_once('/') {
        Some((r, s)) => (r.to_string(), Some(s.to_string())),
        None => (q.resource.clone(), None),
    };
    let attrs = ResourceAttributes {
        verb: Some(q.verb.clone()),
        group: Some(q.group.clone()),
        resource: Some(resource),
        subresource: sub,
        namespace: q.namespace.clone(),
        name: q.name.clone(),
        ..Default::default()
    };
    let status = match subject {
        None => {
            let review = SelfSubjectAccessReview {
                spec: SelfSubjectAccessReviewSpec {
                    resource_attributes: Some(attrs),
                    ..Default::default()
                },
                ..Default::default()
            };
            Api::<SelfSubjectAccessReview>::all(client)
                .create(&PostParams::default(), &review)
                .await?
                .status
        }
        Some(s) => {
            let review = SubjectAccessReview {
                spec: SubjectAccessReviewSpec {
                    resource_attributes: Some(attrs),
                    user: s.username(),
                    groups: Some(s.implied_groups()),
                    ..Default::default()
                },
                ..Default::default()
            };
            Api::<SubjectAccessReview>::all(client)
                .create(&PostParams::default(), &review)
                .await?
                .status
        }
    };
    let st = status.unwrap_or_default();
    Ok((st.allowed, st.reason.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_snapshot;

    fn sa(ns: &str, name: &str) -> Subject {
        Subject {
            kind: SubjectKind::ServiceAccount,
            name: name.into(),
            namespace: Some(ns.into()),
        }
    }

    #[test]
    fn service_account_rules_from_role_and_cluster_role_bindings() {
        let snap = demo_snapshot();
        let rules = effective_rules(&snap, &sa("production", "ci-deployer"));
        // Role deployer in production (3 rules) + ClusterRole edit in staging (3 rules).
        assert!(
            rules
                .iter()
                .any(|r| r.role_name == "deployer" && r.scope.as_deref() == Some("production"))
        );
        assert!(
            rules
                .iter()
                .any(|r| r.role_name == "edit" && r.scope.as_deref() == Some("staging"))
        );
        assert!(rules.iter().all(|r| r.via_group.is_none()));
        let q = AccessQuery::parse("update deployments -n production").unwrap();
        assert_eq!(q.group, "apps");
        assert!(local_can_i(&rules, &q).is_some());
        let q = AccessQuery::parse("delete deployments -n production").unwrap();
        assert!(local_can_i(&rules, &q).is_none());
        let q = AccessQuery::parse("delete deployments.apps -n staging").unwrap();
        assert!(local_can_i(&rules, &q).is_some());
        let q = AccessQuery::parse("get nodes").unwrap();
        assert!(local_can_i(&rules, &q).is_none());
    }

    #[test]
    fn users_inherit_group_bindings_and_resource_names_limit() {
        let snap = demo_snapshot();
        let grp = Subject {
            kind: SubjectKind::Group,
            name: "platform-oncall".into(),
            namespace: None,
        };
        let rules = effective_rules(&snap, &grp);
        assert!(
            rules
                .iter()
                .any(|r| r.role_name == "view" && r.scope.is_none())
        );
        let alice = Subject {
            kind: SubjectKind::User,
            name: "alice@qubit.dev".into(),
            namespace: None,
        };
        let rules = effective_rules(&snap, &alice);
        assert!(rules.iter().any(|r| r.role_name == "deployer"));
        assert!(rules.iter().any(|r| r.role_name == "view"));

        let gw = effective_rules(&snap, &sa("production", "api-gateway"));
        let mut q = AccessQuery::parse("get configmaps -n production").unwrap();
        assert!(
            local_can_i(&gw, &q).is_none(),
            "no name given, rule is name-restricted"
        );
        q.name = Some("api-gateway-config".into());
        assert!(local_can_i(&gw, &q).is_some());
    }

    #[test]
    fn cluster_admin_and_who_is_bound() {
        let snap = demo_snapshot();
        let masters = Subject {
            kind: SubjectKind::Group,
            name: "system:masters".into(),
            namespace: None,
        };
        let rules = effective_rules(&snap, &masters);
        assert!(rules.iter().any(|r| r.is_wildcard()));
        assert!(local_can_i(&rules, &AccessQuery::parse("delete nodes").unwrap()).is_some());
        let edit = bound_to(&snap, "ClusterRole", "edit", None);
        let names: Vec<_> = edit
            .iter()
            .flat_map(|b| b.subjects.iter().map(|s| s.display()))
            .collect();
        assert!(names.contains(&"production/ci-deployer".to_string()));
        assert!(names.contains(&"platform-oncall".to_string()));
        assert!(
            known_subjects(&snap)
                .iter()
                .any(|s| s.kind == SubjectKind::User && s.name == "alice@qubit.dev")
        );
    }

    #[test]
    fn parses_can_i_queries() {
        let q = AccessQuery::parse("get pods/log -n shop").unwrap();
        assert_eq!(
            (
                q.resource.as_str(),
                q.name.as_deref(),
                q.namespace.as_deref()
            ),
            ("pods/log", None, Some("shop"))
        );
        let q = AccessQuery::parse("delete pods/web-1 -n shop").unwrap();
        assert_eq!(
            (q.resource.as_str(), q.name.as_deref()),
            ("pods", Some("web-1"))
        );
        let q = AccessQuery::parse("list widgets.demo.qubit.dev").unwrap();
        assert_eq!(
            (q.resource.as_str(), q.group.as_str()),
            ("widgets", "demo.qubit.dev")
        );
        assert!(AccessQuery::parse("get").is_none());
    }
}
