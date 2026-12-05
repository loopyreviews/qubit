//! Coding agents in Qubit. The `qubit` command (crates/qubit-cli) talks only to the running app
//! over a Unix socket in the vault's data folder; the app runs SSH and Kubernetes for it with
//! the owner's own vault and kubeconfig, asks the owner before anything the policy says to ask
//! about, and keeps a log. Keys, passwords and kube credentials never leave the app.
//!
//! - `proto`: the wire protocol, the data folder and socket path.
//! - `policy`: access levels per host and context, decisions, one-hour grants.
//! - `activity`: the JSONL activity log.
//! - `caller`: which agent a command runs under.
//! - `skills`: installing the skill / Claude Code plugin into each agent, keeping owner edits.
//! - `cli_link`: the `/usr/local/bin/qubit` link.
//! - `client`: the blocking client the command uses.
//! - `server` (feature `server`): the app's socket server.

pub mod activity;
pub mod caller;
pub mod cli_link;
pub mod client;
pub mod policy;
pub mod proto;
#[cfg(feature = "server")]
pub mod server;
pub mod skills;
