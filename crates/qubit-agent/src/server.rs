//! The app's side of the socket: a Unix listener in the data folder, mode 0600, that serves only
//! processes of the same user (checked with `getpeereid` on every connection). Each connection
//! carries one request; the `Backend` answers it through a `Session`.

use crate::proto::{self, ClientFrame, ErrorCode, Frame, PROTOCOL_VERSION, Request};
use anyhow::{Context, Result};
use std::future::Future;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};

pub type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// What runs requests: the app's SSH and Kubernetes, or a fake in tests.
pub trait Backend: Send + Sync + 'static {
    fn handle(self: Arc<Self>, request: Request, session: Session) -> BoxFuture;
}

/// One connection's two directions. Frames are written in order by a writer task; client frames
/// (uploads) are read by a reader task, which also notices when the command goes away.
pub struct Session {
    tx: mpsc::UnboundedSender<Frame>,
    rx: mpsc::UnboundedReceiver<ClientFrame>,
    gone: watch::Receiver<bool>,
}

impl Session {
    /// Queues a frame. False once the command has gone.
    pub fn send(&self, frame: Frame) -> bool {
        self.tx.send(frame).is_ok()
    }

    pub fn sender(&self) -> mpsc::UnboundedSender<Frame> {
        self.tx.clone()
    }

    /// The next upload frame, `None` at the end of input or when the command has gone.
    pub async fn recv(&mut self) -> Option<ClientFrame> {
        self.rx.recv().await
    }

    /// Whether the command closed its end (Ctrl-C).
    pub fn is_gone(&self) -> bool {
        *self.gone.borrow()
    }

    /// Resolves when the command goes away; long operations select on it to stop early.
    pub fn gone(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut rx = self.gone.clone();
        async move {
            while !*rx.borrow_and_update() {
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

/// Binds the socket, replacing a stale one. Fails when another live app already serves it.
pub async fn bind(path: &Path) -> Result<UnixListener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    if path.exists() {
        if UnixStream::connect(path).await.is_ok() {
            anyhow::bail!("another copy of Qubit is already serving {}", path.display());
        }
        let _ = std::fs::remove_file(path);
    }
    let listener = UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// The uid of the process at the other end.
pub fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: a connected socket's fd and two valid out-parameters.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

pub fn my_uid() -> u32 {
    // SAFETY: getuid never fails.
    unsafe { libc::getuid() }
}

/// Accepts until the listener fails. Every connection is served on its own task.
pub async fn serve(listener: UnixListener, backend: Arc<dyn Backend>) {
    let me = my_uid();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            break;
        };
        let backend = backend.clone();
        tokio::spawn(async move {
            serve_one(stream, backend, me).await;
        });
    }
}

async fn serve_one(stream: UnixStream, backend: Arc<dyn Backend>, me: u32) {
    let peer = peer_uid(&stream);
    let (read, mut write) = stream.into_split();
    if peer != Some(me) {
        let f = Frame::error(ErrorCode::Denied, "Qubit only answers its own user's processes.");
        let _ = write.write_all(&proto::encode(&f)).await;
        return;
    }
    let mut reader = BufReader::new(read);
    let mut line = Vec::new();
    let request = match reader.read_until(b'\n', &mut line).await {
        Ok(0) | Err(_) => return,
        Ok(_) if line.len() > proto::MAX_LINE => Err("The request is too large.".to_string()),
        Ok(_) => proto::decode::<Request>(&line).map_err(|e| format!("Qubit didn't understand the request: {e}")),
    };
    let request = match request {
        Ok(r) if r.v == PROTOCOL_VERSION => r,
        Ok(r) => {
            let f = Frame::error(
                ErrorCode::Usage,
                format!("This qubit command speaks protocol {}, the app {PROTOCOL_VERSION}. Use the qubit inside the app.", r.v),
            );
            let _ = write.write_all(&proto::encode(&f)).await;
            return;
        }
        Err(msg) => {
            let _ = write.write_all(&proto::encode(&Frame::error(ErrorCode::Usage, msg))).await;
            return;
        }
    };

    let (tx, mut frames) = mpsc::unbounded_channel::<Frame>();
    let (in_tx, in_rx) = mpsc::unbounded_channel::<ClientFrame>();
    let (gone_tx, gone_rx) = watch::channel(false);

    // Reader: upload frames, and EOF (the command went away).
    let reader_task = tokio::spawn(async move {
        loop {
            let mut line = Vec::new();
            match reader.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => match proto::decode::<ClientFrame>(&line) {
                    Ok(f) => {
                        if in_tx.send(f).is_err() {
                            // Nobody reads uploads for this request; keep watching for EOF.
                        }
                    }
                    Err(_) => break,
                },
            }
        }
        let _ = gone_tx.send(true);
    });

    // Writer: frames in order until the last one.
    let writer_task = tokio::spawn(async move {
        while let Some(f) = frames.recv().await {
            let last = f.is_last();
            if write.write_all(&proto::encode(&f)).await.is_err() {
                break;
            }
            if last {
                break;
            }
        }
        let _ = write.flush().await;
        let _ = write.shutdown().await;
    });

    let session = Session { tx: tx.clone(), rx: in_rx, gone: gone_rx };
    backend.handle(request, session).await;
    // A backend that forgot its last frame still ends the stream.
    let _ = tx.send(Frame::Exit { code: 0 });
    drop(tx);
    let _ = writer_task.await;
    reader_task.abort();
}

/// A bound server for the app: where it listens, and the task serving it.
pub struct Running {
    pub path: PathBuf,
    pub task: tokio::task::JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Binds and serves on the current tokio runtime.
pub async fn start(path: PathBuf, backend: Arc<dyn Backend>) -> Result<Running> {
    let listener = bind(&path).await?;
    let task = tokio::spawn(serve(listener, backend));
    Ok(Running { path, task })
}
