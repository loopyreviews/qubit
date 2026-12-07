//! The browser build: a page cannot open TCP sockets, so every connection ends at once with
//! [`UNAVAILABLE`]. Handles and channels keep the desktop event order's tail: a shell reports
//! `Status(Disconnected(..))` then `Exit(None)`; a forward reports `Status(Disconnected(..))`
//! then `Stopped(Some(..))`. The senders are dropped right after, so the receivers then end.

use crate::{
    ExecOutput, ForwardEvent, ForwardSpec, RemoteEntry, SftpSession, SshConfig, SshEvent,
    SshSessionHandle,
};
use anyhow::{Result, anyhow};
use qubit_model::SshStatus;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, oneshot};

pub(crate) const UNAVAILABLE: &str = "SSH runs in the Qubit desktop app";

pub(crate) fn unavailable() -> anyhow::Error {
    anyhow!(UNAVAILABLE)
}

pub(crate) fn spawn_ssh_session(
    _config: SshConfig,
) -> (SshSessionHandle, mpsc::UnboundedReceiver<SshEvent>) {
    let (stdin_tx, _) = mpsc::unbounded_channel::<Vec<u8>>();
    let (resize_tx, _) = mpsc::unbounded_channel::<(u16, u16)>();
    let (prompt_tx, _) = mpsc::unbounded_channel::<Vec<String>>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<SshEvent>();
    let (shutdown_tx, _) = oneshot::channel::<()>();
    let _ = event_tx.send(SshEvent::Status(SshStatus::Disconnected(
        UNAVAILABLE.into(),
    )));
    let _ = event_tx.send(SshEvent::Exit(None));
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

pub(crate) fn run_forward(
    _config: SshConfig,
    _spec: ForwardSpec,
    tx: mpsc::UnboundedSender<ForwardEvent>,
    _shutdown_rx: oneshot::Receiver<()>,
) {
    let _ = tx.send(ForwardEvent::Status(SshStatus::Disconnected(
        UNAVAILABLE.into(),
    )));
    let _ = tx.send(ForwardEvent::Stopped(Some(UNAVAILABLE.into())));
}

pub(crate) fn exec(
    _config: SshConfig,
    _command: String,
    _stdin: Option<Vec<u8>>,
    _out: mpsc::UnboundedSender<ExecOutput>,
) -> Result<Option<u32>> {
    Err(unavailable())
}

pub(crate) fn connect_sftp(_config: SshConfig) -> Result<SftpSession> {
    Err(unavailable())
}

/// Unreachable: no `SftpSession` can be made in the browser.
impl SftpSession {
    pub(crate) async fn home_dir_impl(&self) -> Result<String> {
        match self.never {}
    }
    pub(crate) async fn list_dir_impl(&self, _path: &str) -> Result<Vec<RemoteEntry>> {
        match self.never {}
    }
    pub(crate) async fn download_impl(
        &self,
        _remote: &str,
        _local: &Path,
        _progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn upload_impl(
        &self,
        _local: &Path,
        _remote: &str,
        _progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn upload_many_impl(
        &self,
        _locals: Vec<PathBuf>,
        _dir: &str,
        _progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn download_many_impl(
        &self,
        _items: Vec<(String, PathBuf, bool)>,
        _progress: mpsc::UnboundedSender<(u64, u64)>,
    ) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn mkdir_impl(&self, _path: &str) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn remove_impl(&self, _path: &str, _is_dir: bool) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn rename_impl(&self, _from: &str, _to: &str) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn read_file_impl(&self, _path: &str, _limit: u64) -> Result<(Vec<u8>, u64)> {
        match self.never {}
    }
    pub(crate) async fn write_file_impl(&self, _path: &str, _bytes: Vec<u8>) -> Result<()> {
        match self.never {}
    }
    pub(crate) async fn run_impl(&self, _command: &str) -> Result<(Option<u32>, String, String)> {
        match self.never {}
    }
}
