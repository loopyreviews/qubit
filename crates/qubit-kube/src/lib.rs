//! Qubit Kube — Fast native async Rust Kubernetes client & resource model.
//!
//! Also builds for the browser (`wasm32-unknown-unknown`) with the same API: the types and the
//! pure modules compile as they are, and every function that talks to a cluster calls the
//! `qubit-web` host on the user's machine instead (see [`remote`]).

// In the browser build the native-only helpers that remain (row builders, parsers the network
// code uses) are unused.
#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports, unused_variables, unused_mut))]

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
pub mod remote;
pub mod rbac;
pub mod slim;
pub mod loopback;
pub mod metrics;
pub mod types;
pub mod xray;

pub use client::*;
pub use demo::{demo_logs_for_pod, demo_snapshot};
pub use kubeconfig::{
    base_kubeconfig_paths, contexts_in, default_kubeconfig_path, ensure_cli_path, kubeconfig_env, kubeconfig_paths, list_contexts,
    set_extra_kubeconfigs,
};
#[cfg(not(target_arch = "wasm32"))]
pub use kubeconfig::load_kubeconfig;
pub use types::*;
