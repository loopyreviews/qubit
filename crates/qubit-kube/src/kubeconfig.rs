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
    merged.ok_or_else(|| last_err.unwrap_or_else(|| anyhow::anyhow!("no kubeconfig found (~/.kube/config)")))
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
