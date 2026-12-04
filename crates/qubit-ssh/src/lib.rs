//! Qubit SSH engine: interactive PTY shells, jump hosts, port forwarding, SFTP, and key tooling.
//!
//! CONTRACT: the public items in this file are frozen; the app is written against them. The
//! bodies here are STAND-INS (a fake echo shell, no network) so the UI can be built in parallel.
//! The SSH workstream replaces them with a real `russh` implementation.
//!
//! Every `spawn_*` function must be called inside a tokio runtime context
//! (`let _g = tokio_rt().enter();` in the app), mirroring `qubit_kube::spawn_pod_exec_session`.

use anyhow::{Result, bail};
use qubit_model::{
    ForwardKind, HostKeyInfo, KeyAlgorithm, KnownHost, RemoteEntry, SshKey, SshStatus,
};
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, oneshot};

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
    HostKey { info: HostKeyInfo, reply: HostKeyReply },
    /// Keyboard-interactive / password prompt from the server (e.g. OTP). Answer with
    /// `SshSessionHandle::answer_prompt`.
    Prompt { name: String, instructions: String, prompts: Vec<(String, bool)> },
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

    /// Open an SFTP subsystem on this same connection.
    pub async fn sftp(&self) -> Result<SftpSession> {
        bail!("SFTP is not available in the stand-in engine")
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
pub fn spawn_ssh_session(
    config: SshConfig,
) -> (SshSessionHandle, mpsc::UnboundedReceiver<SshEvent>) {
    let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (resize_tx, _resize_rx) = mpsc::unbounded_channel::<(u16, u16)>();
    let (prompt_tx, _prompt_rx) = mpsc::unbounded_channel::<Vec<String>>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<SshEvent>();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    // STAND-IN: a local echo "shell" so the UI has something to drive.
    tokio::spawn(async move {
        let _ = event_tx.send(SshEvent::Status(SshStatus::Connecting));
        let _ = event_tx.send(SshEvent::Status(SshStatus::Connected));
        let prompt = format!("{}@{}:~$ ", config.username, config.host);
        let _ = event_tx.send(SshEvent::Output(
            format!("Stand-in SSH engine (no network)\r\n{prompt}").into_bytes(),
        ));
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                Some(bytes) = stdin_rx.recv() => {
                    let mut out = Vec::new();
                    for b in bytes {
                        match b {
                            b'\r' => out.extend_from_slice(format!("\r\n{prompt}").as_bytes()),
                            0x7f => out.extend_from_slice(b"\x08 \x08"),
                            _ => out.push(b),
                        }
                    }
                    let _ = event_tx.send(SshEvent::Output(out));
                }
                else => break,
            }
        }
        let _ = event_tx.send(SshEvent::Exit(None));
    });

    (
        SshSessionHandle {
            stdin_tx,
            resize_tx,
            prompt_tx,
            shutdown_tx: Some(shutdown_tx),
        },
        event_rx,
    )
}

// ---------------------------------------------------------------------------------------------
// SFTP
// ---------------------------------------------------------------------------------------------

/// An SFTP channel on an open connection.
pub struct SftpSession {
    _private: (),
}

impl SftpSession {
    /// Absolute path of the remote home directory.
    pub async fn home_dir(&self) -> Result<String> {
        bail!("stand-in")
    }
    pub async fn list_dir(&self, _path: &str) -> Result<Vec<RemoteEntry>> {
        bail!("stand-in")
    }
    /// Download `remote` to `local`, reporting `(bytes_done, bytes_total)`.
    pub async fn download(
        &self,
        _remote: &str,
        _local: &Path,
        _progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        bail!("stand-in")
    }
    pub async fn upload(
        &self,
        _local: &Path,
        _remote: &str,
        _progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        bail!("stand-in")
    }
    pub async fn mkdir(&self, _path: &str) -> Result<()> {
        bail!("stand-in")
    }
    pub async fn remove(&self, _path: &str, _is_dir: bool) -> Result<()> {
        bail!("stand-in")
    }
    pub async fn rename(&self, _from: &str, _to: &str) -> Result<()> {
        bail!("stand-in")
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
    HostKey { info: HostKeyInfo, reply: HostKeyReply },
    /// The listener is up on this local (or remote, for `Remote`) address.
    Listening(String),
    /// Number of currently open tunneled connections.
    ActiveConnections(u32),
    BytesTransferred { up: u64, down: u64 },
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
pub fn spawn_port_forward(
    _config: SshConfig,
    _spec: ForwardSpec,
) -> (ForwardHandle, mpsc::UnboundedReceiver<ForwardEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (shutdown_tx, _shutdown_rx) = oneshot::channel();
    let _ = tx.send(ForwardEvent::Stopped(Some(
        "port forwarding is not available in the stand-in engine".into(),
    )));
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

/// Generate a new key pair. `label` doubles as the key comment.
pub fn generate_key(_algorithm: KeyAlgorithm, _label: &str, _passphrase: Option<&str>) -> Result<SshKey> {
    bail!("key generation is not available in the stand-in engine")
}

/// Parse an OpenSSH / PEM private key (checking the passphrase) into a vault `SshKey`.
pub fn import_private_key(_label: &str, _pem: &str, _passphrase: Option<&str>) -> Result<SshKey> {
    bail!("key import is not available in the stand-in engine")
}

/// Hosts found in an OpenSSH client config.
#[derive(Clone, Debug, Default)]
pub struct ImportedHost {
    pub alias: String,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub identity_files: Vec<PathBuf>,
    /// The alias given to `ProxyJump`, if any.
    pub proxy_jump: Option<String>,
    pub forward_agent: bool,
}

/// Parse `~/.ssh/config` (following `Include`), skipping wildcard-only `Host` patterns.
pub fn import_ssh_config(_path: &Path) -> Result<Vec<ImportedHost>> {
    Ok(Vec::new())
}

/// Parse an OpenSSH `known_hosts` file (hashed entries are skipped).
pub fn import_known_hosts(_path: &Path) -> Result<Vec<KnownHost>> {
    Ok(Vec::new())
}
