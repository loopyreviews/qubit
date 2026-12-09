//! The browser build's data path: the network-bound functions of this crate, as calls to the
//! `qubit-web` host running on the user's machine.
//!
//! In `wasm32` builds every public function that talks to a cluster keeps its signature, and its
//! body becomes a request to the host, which runs the real function and sends the result back:
//!
//! - `GET  {base}/api/kube/bootstrap` → `{"ok": Bootstrap}`. What the synchronous functions need
//!   (contexts, kubeconfig paths, plugins, aliases, …); [`bootstrap`] caches it so
//!   [`crate::list_contexts`] and friends stay synchronous.
//! - `POST {base}/api/kube/call/{name}` with the arguments as a JSON object → `{"ok": value}` or
//!   `{"err": "message"}` (plus `"not_found": true` for [`crate::agent_ops::NotFound`]).
//! - `POST {base}/api/kube/stream/{name}` → NDJSON: `{"item": value}` per item, `{}` as a
//!   keep-alive, and a last line `{"ok": value}` or `{"err": "message"}`. Dropping the receiver
//!   the native function would have pushed into stops the read (and the host's task).
//!
//! Every call and stream is defined once, in `table.rs`; the same entry generates the browser's
//! typed request function and the host's dispatch arm, so the two can't drift. Starting shells,
//! port forwards and the DNS responder only works in the desktop app: in the browser they fail
//! with [`DESKTOP_ONLY`] (or return a session that closes with it), and never panic.

use crate::plugins::ExtensionConfig;
use crate::types::KubeContextInfo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[macro_use]
mod table_macro;
mod table;

#[cfg(target_arch = "wasm32")]
mod client;
#[cfg(target_arch = "wasm32")]
pub(crate) mod web;
#[cfg(target_arch = "wasm32")]
pub use client::{allow_writes, bootstrap, is_bootstrapped, kube_only, set_base};

#[cfg(not(target_arch = "wasm32"))]
pub mod host;

/// The error for what only the desktop app can do (shells, port forwards, local DNS).
pub const DESKTOP_ONLY: &str = "Open the Qubit desktop app to do this";

/// What the host rejects when it runs without `--allow-writes`.
pub const READ_ONLY: &str = "Read-only";

/// Everything the synchronous functions return, read on the host once per page load.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Bootstrap {
    /// `list_contexts()`, the demo context included.
    pub contexts: Vec<KubeContextInfo>,
    pub kubeconfig_paths: Vec<PathBuf>,
    pub base_kubeconfig_paths: Vec<PathBuf>,
    pub default_kubeconfig_path: PathBuf,
    pub kubeconfig_env: String,
    /// `contexts_in(path)` for each of `kubeconfig_paths`.
    pub contexts_in: Vec<(PathBuf, Option<Vec<String>>)>,
    pub extensions: ExtensionConfig,
    pub user_aliases: BTreeMap<String, String>,
    pub helm_binary: Option<PathBuf>,
    /// Whether the host accepts changes (`--allow-writes`).
    pub allow_writes: bool,
    /// Whether the host runs Kubernetes-only (`--kube-only`): the browser build then hides SSH
    /// mode entirely. Defaulted so a host built before the flag still parses.
    #[serde(default)]
    pub kube_only: bool,
    /// The host's version.
    pub version: String,
}

/// An error as it crosses the wire.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WireErr {
    pub err: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_found: bool,
    /// The host's HTTP status for it (not sent: the client reads the body).
    #[serde(skip)]
    pub status: u16,
}

impl From<anyhow::Error> for WireErr {
    fn from(e: anyhow::Error) -> Self {
        let not_found = crate::agent_ops::is_not_found(&e);
        Self {
            err: format!("{e:#}"),
            not_found,
            status: if not_found { 404 } else { 500 },
        }
    }
}

impl From<WireErr> for anyhow::Error {
    fn from(e: WireErr) -> Self {
        if e.not_found {
            anyhow::Error::new(crate::agent_ops::NotFound(e.err))
        } else {
            anyhow::Error::msg(e.err)
        }
    }
}

/// An `anyhow::Result` as a stream item (`fetch_cluster_progressive` sends those).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum WireResult<T> {
    #[serde(rename = "ok")]
    Ok(T),
    #[serde(rename = "err")]
    Err(WireErr),
}

impl<T> From<anyhow::Result<T>> for WireResult<T> {
    fn from(r: anyhow::Result<T>) -> Self {
        match r {
            Ok(v) => Self::Ok(v),
            Err(e) => Self::Err(e.into()),
        }
    }
}

impl<T> From<WireResult<T>> for anyhow::Result<T> {
    fn from(r: WireResult<T>) -> Self {
        match r {
            WireResult::Ok(v) => Ok(v),
            WireResult::Err(e) => Err(e.into()),
        }
    }
}

/// [`crate::helm_ops::HelmOpError`] on the wire.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum HelmErrWire {
    NeedsHelm(String),
    Failed(String),
}

impl From<crate::helm_ops::HelmOpError> for HelmErrWire {
    fn from(e: crate::helm_ops::HelmOpError) -> Self {
        match e {
            crate::helm_ops::HelmOpError::NeedsHelm(why) => Self::NeedsHelm(why),
            crate::helm_ops::HelmOpError::Failed(e) => Self::Failed(format!("{e:#}")),
        }
    }
}

impl From<HelmErrWire> for crate::helm_ops::HelmOpError {
    fn from(e: HelmErrWire) -> Self {
        match e {
            HelmErrWire::NeedsHelm(why) => Self::NeedsHelm(why),
            HelmErrWire::Failed(msg) => Self::Failed(anyhow::Error::msg(msg)),
        }
    }
}

/// The agent's client, as the host rebuilds it: [`crate::agent_ops::agent_client`]`(context, streaming)`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AgentClientWire {
    pub context: String,
    pub streaming: bool,
}

/// [`crate::agent_ops::GetArgs`], owned.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct GetArgsWire {
    pub kind: String,
    pub name: Option<String>,
    pub namespace: Option<String>,
    pub all_namespaces: bool,
    pub selector: Option<String>,
    pub format: crate::agent_ops::GetFormat,
    pub show_secrets: bool,
}

/// [`crate::agent_ops::LogArgs`], owned.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct LogArgsWire {
    pub pod: String,
    pub namespace: Option<String>,
    pub container: Option<String>,
    pub tail: Option<i64>,
    pub since_seconds: Option<i64>,
    pub previous: bool,
    pub timestamps: bool,
}

/// Natively there is no host to reach: the functions run here. No-op, for code shared with the
/// browser build.
#[cfg(not(target_arch = "wasm32"))]
pub fn set_base(_url: impl Into<String>) {}

/// Natively the synchronous functions read the machine directly: nothing to fetch.
#[cfg(not(target_arch = "wasm32"))]
pub async fn bootstrap() -> anyhow::Result<()> {
    Ok(())
}

/// Natively everything is allowed (the app asks before changing anything).
#[cfg(not(target_arch = "wasm32"))]
pub fn allow_writes() -> bool {
    true
}

/// Natively there is no host to lock the mode: the app reads its own env and settings instead.
#[cfg(not(target_arch = "wasm32"))]
pub fn kube_only() -> bool {
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_bootstrapped() -> bool {
    true
}
