//! Kubeconfig discovery and PATH enrichment for macOS `.app` bundle launches.

use crate::types::KubeContextInfo;
use kube::config::Kubeconfig;
use std::collections::HashMap;
use std::path::PathBuf;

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

/// Load all contexts from `$KUBECONFIG` / `~/.kube/config` plus a built-in Offline Demo entry.
pub fn list_contexts() -> Vec<KubeContextInfo> {
    let mut out = Vec::new();
    if let Ok(cfg) = Kubeconfig::read() {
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
    out.push(KubeContextInfo {
        name: "qubit-demo (sandbox)".into(),
        cluster: "eks-us-west-2-prod".into(),
        user: "qubit-admin".into(),
        namespace: None,
        server: "https://k8s.qubit.internal:6443".into(),
        is_current: out.is_empty(),
        is_demo: true,
    });

    out
}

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
