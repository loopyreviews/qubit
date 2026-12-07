//! Qubit SSH engine: interactive PTY shells, jump hosts, port forwarding, SFTP, and key tooling.
//!
//! CONTRACT: the public items in this file are frozen; the app is written against them. The
//! implementation lives in the private modules (`russh` + `russh-sftp` + `ssh-key`).
//!
//! Every `spawn_*` function must be called inside a tokio runtime context
//! (`let _g = tokio_rt().enter();` in the app), mirroring `qubit_kube::spawn_pod_exec_session`.
//!
//! # Event order for a shell (`spawn_ssh_session`)
//!
//! `Status(Resolving)` → `Status(Connecting)` → [`Status(VerifyingHostKey)` + `HostKey`, then
//! `Status(Connecting)` once trusted] → `Status(Authenticating)` → [`Prompt`...] →
//! `Status(Connected)` → `Latency` / `Output`... → `Status(Disconnected(reason))` →
//! `Exit(code)` (always the last event). With a jump host, Resolving..Authenticating run first
//! for the jump, then Connecting..Authenticating for the target. `Output` may also carry the
//! server's pre-auth banner before `Connected`.

#[cfg(not(target_arch = "wasm32"))]
mod connect;
#[cfg(not(target_arch = "wasm32"))]
mod exec;
#[cfg(not(target_arch = "wasm32"))]
mod forward;
mod import;
mod keys;
#[cfg(not(target_arch = "wasm32"))]
mod session;
#[cfg(not(target_arch = "wasm32"))]
mod sftp;
/// The browser build (wasm32): no sockets, so connections fail with a message saying SSH runs in
/// the desktop app. Keys and the config / known_hosts parsers work as on desktop.
#[cfg(target_arch = "wasm32")]
mod web;

use anyhow::Result;
#[cfg(not(target_arch = "wasm32"))]
use anyhow::bail;
#[cfg(not(target_arch = "wasm32"))]
use connect::Connection;
use qubit_model::{
    ForwardKind, HostKeyInfo, KeyAlgorithm, KnownHost, RemoteEntry, SshKey, SshStatus,
};
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::watch;
use tokio::sync::{mpsc, oneshot};

pub use import::host_label;
pub use keys::fingerprint_of;

/// Everything needed to open one SSH connection. Built by the app from vault items.
#[derive(Clone, Debug, Default)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Tried in order until one succeeds.
    pub auth: Vec<SshAuth>,
    /// ProxyJump: connect to this first and tunnel through it (may itself have a jump).
    pub jump: Option<Box<SshConfig>>,
    pub agent_forwarding: bool,
    pub keepalive_secs: u32,
    pub env: Vec<(String, String)>,
    /// Written to the shell right after it opens (followed by `\n`).
    pub startup_command: Option<String>,
    /// `TERM`, e.g. `xterm-256color`.
    pub term: String,
    pub cols: u16,
    pub rows: u16,
    /// Host keys already trusted (from the vault's `KnownHost` items).
    pub known_hosts: Vec<KnownHost>,
}

#[derive(Clone, Debug)]
pub enum SshAuth {
    Password(String),
    /// OpenSSH private key, with an optional OpenSSH certificate for it.
    Key {
        private_key: String,
        passphrase: Option<String>,
        certificate: Option<String>,
    },
    /// Keys from the running `ssh-agent` (`SSH_AUTH_SOCK`).
    Agent,
}

/// The user's answer to a host-key prompt.
pub struct HostKeyReply(oneshot::Sender<bool>);

impl HostKeyReply {
    pub fn new(tx: oneshot::Sender<bool>) -> Self {
        Self(tx)
    }
    /// Trust the key and continue. The app also saves it as a `KnownHost` item.
    pub fn trust(self) {
        let _ = self.0.send(true);
    }
    pub fn reject(self) {
        let _ = self.0.send(false);
    }
}

impl std::fmt::Debug for HostKeyReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostKeyReply")
    }
}

#[derive(Debug)]
pub enum SshEvent {
    Status(SshStatus),
    /// The server's key is unknown or changed. The session waits until `reply` is answered
    /// (dropping it counts as reject).
    HostKey {
        info: HostKeyInfo,
        reply: HostKeyReply,
    },
    /// Keyboard-interactive / password prompt from the server (e.g. OTP). Answer with
    /// `SshSessionHandle::answer_prompt` (one answer per prompt, in order; the bool is "echo":
    /// `false` means mask the input). Authentication waits until it is answered. A lone
    /// "Password:" prompt is answered automatically when an `SshAuth::Password` is configured.
    Prompt {
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    },
    /// PTY output bytes to feed into the terminal.
    Output(Vec<u8>),
    /// Round-trip time of the latest keepalive.
    Latency(std::time::Duration),
    /// The remote shell exited (`Some(code)`) or the connection dropped (`None`).
    Exit(Option<u32>),
}

/// Handle to a live session. Dropping it closes the connection.
pub struct SshSessionHandle {
    stdin_tx: mpsc::UnboundedSender<Vec<u8>>,
    resize_tx: mpsc::UnboundedSender<(u16, u16)>,
    prompt_tx: mpsc::UnboundedSender<Vec<String>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    conn_rx: watch::Receiver<Option<Arc<Connection>>>,
}

impl SshSessionHandle {
    pub fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.stdin_tx.send(bytes);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.resize_tx.send((cols.max(2), rows.max(2)));
    }

    pub fn answer_prompt(&self, answers: Vec<String>) {
        let _ = self.prompt_tx.send(answers);
    }

    /// Open an SFTP subsystem on this same connection. Waits for authentication to finish if
    /// needed. The SFTP session keeps the connection open even if the shell exits.
    #[cfg(target_arch = "wasm32")]
    pub async fn sftp(&self) -> Result<SftpSession> {
        Err(web::unavailable())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn sftp(&self) -> Result<SftpSession> {
        let mut rx = self.conn_rx.clone();
        let conn = loop {
            if let Some(conn) = rx.borrow_and_update().clone() {
                break conn;
            }
            if rx.changed().await.is_err() {
                bail!("The SSH session is closed");
            }
        };
        sftp::open(conn).await
    }

    pub fn close(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for SshSessionHandle {
    fn drop(&mut self) {
        self.close();
    }
}

/// Open an interactive shell. Events arrive on the returned receiver until `Exit`.
#[cfg(target_arch = "wasm32")]
pub fn spawn_ssh_session(
    config: SshConfig,
) -> (SshSessionHandle, mpsc::UnboundedReceiver<SshEvent>) {
    web::spawn_ssh_session(config)
}

/// Open an interactive shell. Events arrive on the returned receiver until `Exit`.
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_ssh_session(
    config: SshConfig,
) -> (SshSessionHandle, mpsc::UnboundedReceiver<SshEvent>) {
    let (stdin_tx, stdin_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (resize_tx, resize_rx) = mpsc::unbounded_channel::<(u16, u16)>();
    let (prompt_tx, prompt_rx) = mpsc::unbounded_channel::<Vec<String>>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<SshEvent>();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let (conn_tx, conn_rx) = watch::channel(None);

    tokio::spawn(session::run_session(
        config,
        session::SessionChannels {
            stdin_rx,
            resize_rx,
            prompt_rx,
            shutdown_rx,
            event_tx,
            conn_tx,
        },
    ));

    (
        SshSessionHandle {
            stdin_tx,
            resize_tx,
            prompt_tx,
            shutdown_tx: Some(shutdown_tx),
            conn_rx,
        },
        event_rx,
    )
}

// ---------------------------------------------------------------------------------------------
// Unattended exec (no PTY, no prompts)
// ---------------------------------------------------------------------------------------------

/// Output of a non-interactive command, as it arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecOutput {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
}

/// Run one command without a PTY, as `ssh host -- command` does, streaming its stdout and stderr
/// to `out`, and return its exit status (`None` when the server sent none). `stdin`, when given,
/// is written and then closed. Nobody is asked anything: an unknown or changed host key and a
/// keyboard-interactive prompt both fail the connection with a message saying so.
pub async fn exec(
    config: SshConfig,
    command: String,
    stdin: Option<Vec<u8>>,
    out: mpsc::UnboundedSender<ExecOutput>,
) -> Result<Option<u32>> {
    #[cfg(not(target_arch = "wasm32"))]
    return exec::exec(config, command, stdin, out).await;
    #[cfg(target_arch = "wasm32")]
    return web::exec(config, command, stdin, out);
}

/// An SFTP session on a connection of its own, opened unattended like `exec`. The connection
/// closes when the session is dropped.
pub async fn connect_sftp(config: SshConfig) -> Result<SftpSession> {
    #[cfg(not(target_arch = "wasm32"))]
    return exec::connect_sftp(config).await;
    #[cfg(target_arch = "wasm32")]
    return web::connect_sftp(config);
}

// ---------------------------------------------------------------------------------------------
// SFTP
// ---------------------------------------------------------------------------------------------

/// An SFTP channel on an open connection. Every method takes `&self` and requests are
/// pipelined, so several operations can run concurrently from an `Arc<SftpSession>`.
pub struct SftpSession {
    #[cfg(not(target_arch = "wasm32"))]
    inner: Arc<russh_sftp::client::SftpSession>,
    #[cfg(not(target_arch = "wasm32"))]
    conn: Arc<Connection>,
    /// None can exist in the browser: every way to open one fails there.
    #[cfg(target_arch = "wasm32")]
    never: std::convert::Infallible,
}

impl SftpSession {
    /// Absolute path of the remote home directory.
    pub async fn home_dir(&self) -> Result<String> {
        self.home_dir_impl().await
    }
    /// Entries of `path` (no `.` / `..`), directories first, then by name. A symlink to a
    /// directory has both `is_symlink` and `is_dir` set.
    pub async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        self.list_dir_impl(path).await
    }
    /// Download `remote` to `local`, reporting `(bytes_done, bytes_total)`.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        self.download_impl(remote, local, progress).await
    }
    /// Upload `local` to `remote` (created or truncated; keeps the local permission bits),
    /// reporting `(bytes_done, bytes_total)`.
    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        self.upload_impl(local, remote, progress).await
    }
    /// Upload local files and folders (recursively) into the remote directory `dir`, reporting
    /// `(bytes_done, bytes_total)` for the whole batch.
    pub async fn upload_many(
        &self,
        locals: Vec<std::path::PathBuf>,
        dir: &str,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        self.upload_many_impl(locals, dir, progress).await
    }
    /// Download each `(remote, local, is_dir)`, folders recursively, reporting
    /// `(bytes_done, bytes_total)` for the whole batch.
    pub async fn download_many(
        &self,
        items: Vec<(String, std::path::PathBuf, bool)>,
        progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        self.download_many_impl(items, progress).await
    }
    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.mkdir_impl(path).await
    }
    /// Delete a file, or a directory and everything in it (symlinks are removed, not followed).
    pub async fn remove(&self, path: &str, is_dir: bool) -> Result<()> {
        self.remove_impl(path, is_dir).await
    }
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.rename_impl(from, to).await
    }
    /// The first `limit` bytes of a file, and its full size.
    pub async fn read_file(&self, path: &str, limit: u64) -> Result<(Vec<u8>, u64)> {
        self.read_file_impl(path, limit).await
    }
    /// Replace a file's contents (keeps its permissions).
    pub async fn write_file(&self, path: &str, bytes: Vec<u8>) -> Result<()> {
        self.write_file_impl(path, bytes).await
    }
    /// Run a shell command on the same connection: `(exit code, stdout, stderr)`.
    pub async fn run(&self, command: &str) -> Result<(Option<u32>, String, String)> {
        self.run_impl(command).await
    }
}

// ---------------------------------------------------------------------------------------------
// Port forwarding
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ForwardSpec {
    pub kind: ForwardKind,
    pub bind_address: String,
    pub bind_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
}

#[derive(Debug)]
pub enum ForwardEvent {
    Status(SshStatus),
    HostKey {
        info: HostKeyInfo,
        reply: HostKeyReply,
    },
    /// The listener is up on this local (or remote, for `Remote`) address.
    Listening(String),
    /// Number of currently open tunneled connections.
    ActiveConnections(u32),
    BytesTransferred {
        up: u64,
        down: u64,
    },
    Stopped(Option<String>),
}

pub struct ForwardHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl ForwardHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for ForwardHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start a `-L` / `-R` / `-D` tunnel over its own connection.
///
/// Events: `Status(..)` (+ `HostKey`) while connecting, `Status(Connected)`, `Listening(addr)`
/// (the actual bound address, useful with port 0), then `ActiveConnections` on every
/// open/close and `BytesTransferred` (cumulative; at most every 500 ms while traffic flows),
/// and finally `Status(Disconnected(..))` + `Stopped(None)` after `stop()` or
/// `Stopped(Some(error))`. Bytes "up" are sent to the server, "down" received from it.
/// Keyboard-interactive prompts are not available here (password, key and agent auth are).
/// An empty `bind_address` means `127.0.0.1` (Local/Dynamic) or `localhost` on the server
/// (Remote); `*` means all interfaces.
pub fn spawn_port_forward(
    config: SshConfig,
    spec: ForwardSpec,
) -> (ForwardHandle, mpsc::UnboundedReceiver<ForwardEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    #[cfg(not(target_arch = "wasm32"))]
    tokio::spawn(forward::run_forward(config, spec, tx, shutdown_rx));
    #[cfg(target_arch = "wasm32")]
    web::run_forward(config, spec, tx, shutdown_rx);
    (
        ForwardHandle {
            shutdown_tx: Some(shutdown_tx),
        },
        rx,
    )
}

// ---------------------------------------------------------------------------------------------
// Keys and imports
// ---------------------------------------------------------------------------------------------

/// Generate a new key pair. `label` doubles as the key comment. RSA keys are 4096 bits. With a
/// passphrase the private key is encrypted (aes256-ctr + bcrypt-pbkdf, like `ssh-keygen`).
/// CPU-bound (RSA 4096 can take a second or more): call it off the UI thread.
pub fn generate_key(
    algorithm: KeyAlgorithm,
    label: &str,
    passphrase: Option<&str>,
) -> Result<SshKey> {
    keys::generate_key(algorithm, label, passphrase)
}

/// Parse an OpenSSH / PEM private key (checking the passphrase) into a vault `SshKey`.
/// PEM / PKCS#8 / PuTTY keys are converted to the OpenSSH format (re-encrypted with the same
/// passphrase). RSA keys of any size map to `KeyAlgorithm::Rsa4096`; DSA and ECDSA P-521 keys
/// are rejected with a clear error.
pub fn import_private_key(label: &str, pem: &str, passphrase: Option<&str>) -> Result<SshKey> {
    keys::import_private_key(label, pem, passphrase)
}

/// Hosts found in an OpenSSH client config.
#[derive(Clone, Debug, Default)]
pub struct ImportedHost {
    pub alias: String,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub identity_files: Vec<PathBuf>,
    /// The alias given to `ProxyJump`, if any. For a chain (`ProxyJump a,b`) this is the last
    /// hop (`b`), the one directly in front of this host.
    pub proxy_jump: Option<String>,
    pub forward_agent: bool,
}

/// Parse `~/.ssh/config` (following `Include`), skipping wildcard-only `Host` patterns.
/// Settings from matching wildcard blocks (`Host *`) apply with OpenSSH's first-wins rule.
pub fn import_ssh_config(path: &Path) -> Result<Vec<ImportedHost>> {
    import::import_ssh_config(path)
}

/// Parse an OpenSSH `known_hosts` file (hashed entries are skipped). Comma lists become one
/// entry per name, `[host]:22` is normalized to `host`, `@cert-authority` and `@revoked`
/// lines are skipped.
pub fn import_known_hosts(path: &Path) -> Result<Vec<KnownHost>> {
    import::import_known_hosts(path)
}
