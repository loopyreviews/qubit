//! Unattended, non-PTY command execution and SFTP connections, for callers with nobody at a
//! terminal (the `qubit` command line). Unknown host keys are refused instead of prompted.

use crate::connect::{self, ConnectOptions, Sink};
use crate::{ExecOutput, SshConfig};
use anyhow::{Result, anyhow};
use russh::ChannelMsg;
use tokio::sync::mpsc;

pub(crate) async fn exec(
    config: SshConfig,
    command: String,
    stdin: Option<Vec<u8>>,
    out: mpsc::UnboundedSender<ExecOutput>,
) -> Result<Option<u32>> {
    let conn = connect::connect(&config, &Sink::Unattended, None, ConnectOptions::default()).await?;
    let result = run(&conn, &config, command, stdin, out).await;
    conn.disconnect().await;
    result
}

async fn run(
    conn: &connect::Connection,
    config: &SshConfig,
    command: String,
    stdin: Option<Vec<u8>>,
    out: mpsc::UnboundedSender<ExecOutput>,
) -> Result<Option<u32>> {
    let mut channel = conn
        .handle
        .channel_open_session()
        .await
        .map_err(|e| anyhow!("Could not open a session channel: {e}"))?;
    for (name, value) in &config.env {
        let _ = channel.set_env(false, name.as_str(), value.as_str()).await;
    }
    channel
        .exec(true, command.into_bytes())
        .await
        .map_err(|e| anyhow!("Could not run the command: {e}"))?;
    if let Some(bytes) = stdin.filter(|b| !b.is_empty()) {
        channel
            .data(&bytes[..])
            .await
            .map_err(|e| anyhow!("Could not send input: {e}"))?;
    }
    let _ = channel.eof().await;

    let mut code = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                let _ = out.send(ExecOutput::Stdout(data.to_vec()));
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                let _ = out.send(ExecOutput::Stderr(data.to_vec()));
            }
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            ChannelMsg::ExitSignal { signal_name, .. } => {
                let _ = out.send(ExecOutput::Stderr(
                    format!("killed by signal {signal_name:?}\n").into_bytes(),
                ));
                code = code.or(Some(128));
            }
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    Ok(code)
}

pub(crate) async fn connect_sftp(config: SshConfig) -> Result<crate::SftpSession> {
    let conn = connect::connect(&config, &Sink::Unattended, None, ConnectOptions::default()).await?;
    crate::sftp::open(conn).await
}
