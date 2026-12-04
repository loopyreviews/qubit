//! Interactive PTY shell sessions.

use crate::SshConfig;
use crate::SshEvent;
use crate::connect::{self, ConnectOptions, Connection, Sink};
use qubit_model::SshStatus;
use russh::{ChannelMsg, Pty};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

pub(crate) struct SessionChannels {
    pub stdin_rx: mpsc::UnboundedReceiver<Vec<u8>>,
    pub resize_rx: mpsc::UnboundedReceiver<(u16, u16)>,
    pub prompt_rx: mpsc::UnboundedReceiver<Vec<String>>,
    pub shutdown_rx: oneshot::Receiver<()>,
    pub event_tx: mpsc::UnboundedSender<SshEvent>,
    pub conn_tx: watch::Sender<Option<Arc<Connection>>>,
}

fn finish(tx: &mpsc::UnboundedSender<SshEvent>, reason: String, code: Option<u32>) {
    let _ = tx.send(SshEvent::Status(SshStatus::Disconnected(reason)));
    let _ = tx.send(SshEvent::Exit(code));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    Pty,
    Shell,
}

pub(crate) async fn run_session(config: SshConfig, ch: SessionChannels) {
    let SessionChannels {
        mut stdin_rx,
        mut resize_rx,
        mut prompt_rx,
        mut shutdown_rx,
        event_tx,
        conn_tx,
    } = ch;
    let sink = Sink::Session(event_tx.clone());

    let conn = tokio::select! {
        r = connect::connect(&config, &sink, Some(&mut prompt_rx), ConnectOptions::default()) => r,
        _ = &mut shutdown_rx => return finish(&event_tx, "Cancelled".into(), None),
    };
    let conn = match conn {
        Ok(c) => c,
        Err(e) => return finish(&event_tx, format!("{e:#}"), None),
    };

    let channel = match conn.handle.channel_open_session().await {
        Ok(c) => c,
        Err(e) => {
            conn.disconnect().await;
            return finish(
                &event_tx,
                format!("Could not open a session channel: {e}"),
                None,
            );
        }
    };

    // Everything below is pipelined: no request waits for its reply, so the shell is up after
    // a single round trip.
    if config.agent_forwarding {
        let _ = channel.agent_forward(false).await;
    }
    for (name, value) in &config.env {
        let _ = channel.set_env(false, name.as_str(), value.as_str()).await;
    }
    let term = if config.term.is_empty() {
        "xterm-256color"
    } else {
        config.term.as_str()
    };
    let modes = [
        (Pty::IUTF8, 1),
        (Pty::TTY_OP_ISPEED, 38400),
        (Pty::TTY_OP_OSPEED, 38400),
    ];
    let cols = config.cols.max(2) as u32;
    let rows = config.rows.max(2) as u32;
    let mut pending: VecDeque<Pending> = VecDeque::new();
    if channel
        .request_pty(true, term, cols, rows, 0, 0, &modes)
        .await
        .is_ok()
    {
        pending.push_back(Pending::Pty);
    }
    if let Err(e) = channel.request_shell(true).await {
        conn.disconnect().await;
        return finish(&event_tx, format!("Could not start the shell: {e}"), None);
    }
    pending.push_back(Pending::Shell);

    let _ = conn_tx.send(Some(conn.clone()));
    let _ = event_tx.send(SshEvent::Status(SshStatus::Connected));

    let (mut reader, writer) = channel.split();

    // Writer task: keystrokes, resizes and the startup command, in order. Separate from the
    // reader so a large paste waiting on the remote window never stalls output.
    let (inject_tx, mut inject_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let writer_task = tokio::spawn(async move {
        let mut stdin_open = true;
        let mut resize_open = true;
        loop {
            tokio::select! {
                biased;
                Some(bytes) = inject_rx.recv() => {
                    if writer.data_bytes(bytes).await.is_err() { break; }
                }
                bytes = stdin_rx.recv(), if stdin_open => match bytes {
                    Some(bytes) => if writer.data_bytes(bytes).await.is_err() { break },
                    None => stdin_open = false,
                },
                size = resize_rx.recv(), if resize_open => match size {
                    Some((mut c, mut r)) => {
                        // Coalesce a burst of resizes (window drags) into the last one.
                        while let Ok((c2, r2)) = resize_rx.try_recv() { c = c2; r = r2; }
                        if writer.window_change(c.max(2) as u32, r.max(2) as u32, 0, 0).await.is_err() { break; }
                    }
                    None => resize_open = false,
                },
                else => break,
            }
        }
        let _ = writer.eof().await;
    });

    // Keepalive / latency probe: one immediately, then every `keepalive_secs`.
    let (dead_tx, mut dead_rx) = oneshot::channel::<()>();
    let ping_conn = conn.clone();
    let ping_events = event_tx.clone();
    let interval = config.keepalive_secs;
    let keepalive_task = tokio::spawn(async move {
        let grace = Duration::from_secs((interval as u64 * 3).max(15));
        loop {
            let t = Instant::now();
            match tokio::time::timeout(grace, ping_conn.handle.send_ping()).await {
                Ok(Ok(())) => {
                    if ping_events.send(SshEvent::Latency(t.elapsed())).is_err() {
                        return;
                    }
                }
                Ok(Err(_)) => return, // connection already gone; the reader notices
                Err(_) => {
                    let _ = dead_tx.send(());
                    return;
                }
            }
            if interval == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_secs(interval as u64)).await;
        }
    });

    let mut startup = config.startup_command.clone().filter(|c| !c.is_empty());
    let mut exit_code: Option<u32> = None;
    let mut exit_signal: Option<String> = None;
    let mut user_closed = false;
    let mut timed_out = false;
    let mut keepalive_armed = true;
    let mut shell_refused = false;
    loop {
        tokio::select! {
            msg = reader.wait() => match msg {
                // Forward every chunk the moment it arrives: no batching, no timers.
                Some(ChannelMsg::Data { data }) => {
                    let _ = event_tx.send(SshEvent::Output(Vec::from(data)));
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    let _ = event_tx.send(SshEvent::Output(Vec::from(data)));
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => exit_code = Some(exit_status),
                Some(ChannelMsg::ExitSignal { signal_name, error_message, .. }) => {
                    exit_signal = Some(if error_message.is_empty() {
                        format!("Shell killed by signal {signal_name:?}")
                    } else {
                        format!("Shell killed by signal {signal_name:?}: {error_message}")
                    });
                }
                Some(ChannelMsg::Success) => {
                    if pending.pop_front() == Some(Pending::Shell)
                        && let Some(cmd) = startup.take()
                    {
                        let mut bytes = cmd.into_bytes();
                        bytes.push(b'\n');
                        let _ = inject_tx.send(bytes);
                    }
                }
                Some(ChannelMsg::Failure) => match pending.pop_front() {
                    Some(Pending::Pty) => {
                        let _ = event_tx.send(SshEvent::Output(
                            b"\r\n\x1b[33mThe server refused to allocate a terminal (PTY).\x1b[0m\r\n".to_vec(),
                        ));
                    }
                    Some(Pending::Shell) => {
                        shell_refused = true;
                        break;
                    }
                    None => {}
                },
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            _ = &mut shutdown_rx => {
                user_closed = true;
                break;
            }
            r = &mut dead_rx, if keepalive_armed => {
                // `Err` just means the keepalive task finished (keepalives disabled).
                keepalive_armed = false;
                if r.is_ok() {
                    timed_out = true;
                    break;
                }
            }
        }
    }

    keepalive_task.abort();
    writer_task.abort();
    let _ = keepalive_task.await;
    let _ = writer_task.await;
    let _ = conn_tx.send(None);
    // Close the connection unless an SFTP session still uses it.
    if Arc::strong_count(&conn) == 1 {
        conn.disconnect().await;
    }
    drop(conn);

    let reason = if user_closed {
        "Closed".to_string()
    } else if shell_refused {
        "The server refused to start a shell".to_string()
    } else if timed_out {
        "Connection timed out (no reply to keepalives)".to_string()
    } else if let Some(sig) = exit_signal {
        sig
    } else if let Some(code) = exit_code {
        format!("Shell exited with code {code}")
    } else {
        "Connection closed".to_string()
    };
    finish(&event_tx, reason, exit_code);
}
