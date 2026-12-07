//! Kubeconfig discovery and PATH enrichment for macOS `.app` bundle launches.

use crate::types::KubeContextInfo;
#[cfg(not(target_arch = "wasm32"))]
use kube::config::Kubeconfig;
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::kubeconfig::*;
use std::collections::HashMap;
use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
/// Ensure standard Homebrew / macOS / AWS / GKE / Rancher binary directories are on PATH
/// so kubeconfig exec credential plugins (like `aws eks get-token`) work even when launched
/// directly from Finder or `open Qubit.app`.
pub fn ensure_cli_path() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    if cfg!(windows) {
        // Windows apps inherit the user's full PATH, and `HOME` is usually unset: the code that
        // looks for `~/.kube`, `~/.ssh` and the rest reads `HOME`, so give it the profile folder.
        if std::env::var_os("HOME").is_none_or(|h| h.is_empty()) {
            if let Some(profile) = std::env::var_os("USERPROFILE") {
                // SAFETY: called once at process startup before spawning worker threads.
                unsafe { std::env::set_var("HOME", profile) };
            }
        }
        return;
    }
    let extra = [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
        // Linux: snaps (kubectl, helm, doctl…) and Linuxbrew.
        "/snap/bin",
        "/home/linuxbrew/.linuxbrew/bin",
    ];
    let home = std::env::var("HOME").unwrap_or_default();
    let home_bins = [
        format!("{home}/.local/bin"),
        format!("{home}/.cargo/bin"),
        format!("{home}/.orbstack/bin"),
        format!("{home}/.rd/bin"),
        format!("{home}/google-cloud-sdk/bin"),
    ];

    let current = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<String> = current
        .split(':')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    for dir in extra.into_iter().map(String::from).chain(home_bins) {
        if !parts.iter().any(|p| p == &dir) {
            parts.push(dir);
        }
    }
    // SAFETY: called once at process startup before spawning worker threads.
    unsafe {
        std::env::set_var("PATH", parts.join(":"));
    }
}

#[cfg(not(target_arch = "wasm32"))]
static EXTRA: std::sync::RwLock<Vec<PathBuf>> = std::sync::RwLock::new(Vec::new());

#[cfg(not(target_arch = "wasm32"))]
/// Kubeconfig files added in the app, read after `$KUBECONFIG` / `~/.kube/config`.
pub fn set_extra_kubeconfigs(paths: Vec<PathBuf>) {
    if let Ok(mut e) = EXTRA.write() {
        *e = paths;
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The files `$KUBECONFIG` names (else `~/.kube/config`).
pub fn base_kubeconfig_paths() -> Vec<PathBuf> {
    match std::env::var_os("KUBECONFIG") {
        Some(v) if !v.is_empty() => std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect(),
        _ => vec![PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".kube").join("config")],
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Every kubeconfig file in the order they're merged (the first to name a context wins): the
/// usual ones, then the added ones.
pub fn kubeconfig_paths() -> Vec<PathBuf> {
    let mut out = base_kubeconfig_paths();
    for p in EXTRA.read().map(|e| e.clone()).unwrap_or_default() {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
/// The `KUBECONFIG` value for tools Qubit starts (kubectl, helm, plugins), so they see the added
/// files too.
pub fn kubeconfig_env() -> String {
    std::env::join_paths(kubeconfig_paths()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
/// Every readable kubeconfig file merged into one, as kubectl merges `KUBECONFIG`.
pub fn load_kubeconfig() -> anyhow::Result<Kubeconfig> {
    let mut merged: Option<Kubeconfig> = None;
    let mut last_err = None;
    for path in kubeconfig_paths() {
        if !path.exists() {
            continue;
        }
        match Kubeconfig::read_from(&path) {
            Ok(cfg) => {
                // A file that can't merge (another kind or apiVersion) is left out, not fatal.
                merged = Some(match merged {
                    Some(m) => match m.clone().merge(cfg) {
                        Ok(next) => next,
                        Err(e) => {
                            last_err = Some(anyhow::anyhow!("{}: {e}", path.display()));
                            m
                        }
                    },
                    None => cfg,
                })
            }
            Err(e) => last_err = Some(anyhow::anyhow!("{}: {e}", path.display())),
        }
    }
    if merged.is_none() && last_err.is_none() {
        // No kubeconfig file at all: in a pod, the pod's ServiceAccount, as kubectl does.
        if let Some(cfg) = in_cluster_kubeconfig() {
            return Ok(cfg);
        }
    }
    merged.ok_or_else(|| last_err.unwrap_or_else(|| anyhow::anyhow!("no kubeconfig found (~/.kube/config)")))
}

#[cfg(not(target_arch = "wasm32"))]
/// The context [`in_cluster_kubeconfig`] names.
pub const IN_CLUSTER_CONTEXT: &str = "in-cluster";

#[cfg(not(target_arch = "wasm32"))]
const SERVICE_ACCOUNT_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

#[cfg(not(target_arch = "wasm32"))]
/// Inside a pod (`KUBERNETES_SERVICE_HOST`/`_PORT` and a mounted ServiceAccount token): a
/// kubeconfig with one `in-cluster` context for the pod's own cluster, as that ServiceAccount.
/// The token is read from its file, so kube re-reads it as the kubelet rotates it.
pub fn in_cluster_kubeconfig() -> Option<Kubeconfig> {
    let host = std::env::var("KUBERNETES_SERVICE_HOST").ok()?;
    let port = std::env::var("KUBERNETES_SERVICE_PORT").ok()?;
    in_cluster_kubeconfig_from(&host, &port, std::path::Path::new(SERVICE_ACCOUNT_DIR))
}

#[cfg(not(target_arch = "wasm32"))]
fn in_cluster_kubeconfig_from(host: &str, port: &str, dir: &std::path::Path) -> Option<Kubeconfig> {
    use kube::config::{AuthInfo, Cluster, Context, NamedAuthInfo, NamedCluster, NamedContext};
    let (host, port) = (host.trim(), port.trim());
    if host.is_empty() || port.parse::<u16>().is_err() {
        return None;
    }
    let (token, ca) = (dir.join("token"), dir.join("ca.crt"));
    if !token.is_file() || !ca.is_file() {
        return None;
    }
    let host = match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(ip)) => format!("[{ip}]"),
        _ => host.to_string(),
    };
    let namespace = std::fs::read_to_string(dir.join("namespace"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let name = IN_CLUSTER_CONTEXT.to_string();
    Some(Kubeconfig {
        clusters: vec![NamedCluster {
            name: name.clone(),
            cluster: Some(Cluster {
                server: Some(format!("https://{host}:{port}")),
                certificate_authority: Some(ca.to_string_lossy().into_owned()),
                ..Default::default()
            }),
        }],
        auth_infos: vec![NamedAuthInfo {
            name: name.clone(),
            auth_info: Some(AuthInfo {
                token_file: Some(token.to_string_lossy().into_owned()),
                ..Default::default()
            }),
        }],
        contexts: vec![NamedContext {
            name: name.clone(),
            context: Some(Context {
                cluster: name.clone(),
                user: Some(name.clone()),
                namespace,
                ..Default::default()
            }),
        }],
        current_context: Some(name),
        ..Default::default()
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// The contexts one kubeconfig file defines, for the settings list. `None` when it can't be read.
pub fn contexts_in(path: &std::path::Path) -> Option<Vec<String>> {
    Kubeconfig::read_from(path).ok().map(|c| c.contexts.into_iter().map(|c| c.name).collect())
}

#[cfg(not(target_arch = "wasm32"))]
/// Load all contexts from `$KUBECONFIG` / `~/.kube/config` and the added files, plus a built-in
/// Offline Demo entry.
pub fn list_contexts() -> Vec<KubeContextInfo> {
    let mut out = Vec::new();
    if let Ok(cfg) = load_kubeconfig() {
        let current = cfg.current_context.clone().unwrap_or_default();
        let servers: HashMap<String, String> = cfg
            .clusters
            .iter()
            .map(|c| {
                let server = c
                    .cluster
                    .as_ref()
                    .and_then(|cl| cl.server.clone())
                    .unwrap_or_default();
                (c.name.clone(), server)
            })
            .collect();

        for ctx in &cfg.contexts {
            let Some(inner) = ctx.context.as_ref() else {
                continue;
            };
            let server = servers.get(&inner.cluster).cloned().unwrap_or_default();
            out.push(KubeContextInfo {
                name: ctx.name.clone(),
                cluster: inner.cluster.clone(),
                user: inner.user.clone().unwrap_or_default(),
                namespace: inner.namespace.clone(),
                server,
                is_current: ctx.name == current,
                is_demo: false,
            });
        }
    }

    // Sort current context first, then alphabetically.
    out.sort_by(|a, b| b.is_current.cmp(&a.is_current).then_with(|| a.name.cmp(&b.name)));

    // Always append an instant local Demo Cluster for offline inspection & testing.
    out.push(demo_context(out.is_empty()));

    out
}

/// The built-in demo cluster's entry in [`list_contexts`].
pub(crate) fn demo_context(is_current: bool) -> KubeContextInfo {
    KubeContextInfo {
        name: "qubit-demo (sandbox)".into(),
        cluster: "eks-us-west-2-prod".into(),
        user: "qubit-admin".into(),
        namespace: None,
        server: "https://k8s.qubit.internal:6443".into(),
        is_current,
        is_demo: true,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn default_kubeconfig_path() -> PathBuf {
    if let Some(p) = std::env::var_os("KUBECONFIG") {
        if let Some(first) = std::env::split_paths(&p).next() {
            if !first.as_os_str().is_empty() {
                return first;
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".kube").join("config")
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn in_cluster_from_service_account() {
        let dir = std::env::temp_dir().join(format!("qubit-sa-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Nothing mounted yet: no in-cluster context.
        assert!(in_cluster_kubeconfig_from("10.0.0.1", "443", &dir).is_none());
        std::fs::write(dir.join("token"), "t").unwrap();
        std::fs::write(dir.join("ca.crt"), "c").unwrap();
        std::fs::write(dir.join("namespace"), "qubit\n").unwrap();

        let cfg = in_cluster_kubeconfig_from("10.0.0.1", "443", &dir).unwrap();
        assert_eq!(cfg.current_context.as_deref(), Some(IN_CLUSTER_CONTEXT));
        let cluster = cfg.clusters[0].cluster.as_ref().unwrap();
        assert_eq!(cluster.server.as_deref(), Some("https://10.0.0.1:443"));
        assert!(cluster.certificate_authority.as_deref().unwrap().ends_with("ca.crt"));
        let user = cfg.auth_infos[0].auth_info.as_ref().unwrap();
        assert!(user.token_file.as_deref().unwrap().ends_with("token"));
        assert!(user.token.is_none());
        let ctx = cfg.contexts[0].context.as_ref().unwrap();
        assert_eq!(ctx.namespace.as_deref(), Some("qubit"));

        let v6 = in_cluster_kubeconfig_from("fd00::1", "6443", &dir).unwrap();
        assert_eq!(v6.clusters[0].cluster.as_ref().unwrap().server.as_deref(), Some("https://[fd00::1]:6443"));
        assert!(in_cluster_kubeconfig_from("", "443", &dir).is_none());
        assert!(in_cluster_kubeconfig_from("10.0.0.1", "https", &dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
