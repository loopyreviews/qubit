//! Qubit Kube — Fast native async Rust Kubernetes client & resource model.

pub mod actions;
pub mod agent_ops;
pub mod argo;
pub mod checks;
pub mod client;
pub mod demo;
pub mod describe;
pub mod discovery;
pub mod filter;
pub mod dns;
pub mod forward;
pub mod helm;
mod kb_demo;
pub mod kubeconfig;
pub mod portforward;
pub mod logs;
pub mod helm_ops;
pub mod plugins;
pub mod rbac;
pub mod loopback;
pub mod metrics;
pub mod types;
pub mod xray;

pub use client::*;
pub use demo::{demo_logs_for_pod, demo_snapshot};
pub use kubeconfig::{
    base_kubeconfig_paths, contexts_in, default_kubeconfig_path, ensure_cli_path, kubeconfig_env, kubeconfig_paths, list_contexts,
    load_kubeconfig, set_extra_kubeconfigs,
};
pub use types::*;
