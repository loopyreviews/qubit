//! Qubit Kube — Fast native async Rust Kubernetes client & resource model.

pub mod actions;
pub mod agent_ops;
pub mod argo;
pub mod client;
pub mod demo;
pub mod helm;
pub mod kubeconfig;
pub mod portforward;
pub mod logs;
pub mod helm_ops;
pub mod plugins;
pub mod types;

pub use client::*;
pub use demo::{demo_logs_for_pod, demo_snapshot};
pub use kubeconfig::{default_kubeconfig_path, ensure_cli_path, list_contexts};
pub use types::*;
