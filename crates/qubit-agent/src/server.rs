//! The app's side of the socket: a Unix listener in the data folder, mode 0600, that serves only
//! processes of the same user (checked with `getpeereid` on every connection). On Windows it is a
//! local-only named pipe, and each client's process token must carry this user's SID. Each
//! connection carries one request; the `Backend` answers it through a `Session`.

//!
//! In the browser (wasm) there are no sockets: the types are the same, and `start` fails.

#[cfg(not(target_arch = "wasm32"))]
use crate::proto::{self, ErrorCode, PROTOCOL_VERSION};
use crate::proto::{ClientFrame, Frame, Request};
use anyhow::Result;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

#[cfg(unix)]
pub use unix::{Listener, bind, my_uid, peer_uid, serve};
#[cfg(windows)]
pub use windows::{Listener, bind, serve};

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

/// Serves one connection. `allowed` is the same-user check's answer for its peer.
#[cfg(not(target_arch = "wasm32"))]
async fn serve_one<S>(stream: S, backend: Arc<dyn Backend>, allowed: bool)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (read, mut write) = tokio::io::split(stream);
    if !allowed {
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
        // A pipe goes with its last handle; a socket file stays behind.
        if cfg!(unix) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Binds and serves on the current tokio runtime.
#[cfg(not(target_arch = "wasm32"))]
pub async fn start(path: PathBuf, backend: Arc<dyn Backend>) -> Result<Running> {
    let listener = bind(&path).await?;
    let task = tokio::spawn(serve(listener, backend));
    Ok(Running { path, task })
}

/// The browser has no sockets for the `qubit` command to reach.
#[cfg(target_arch = "wasm32")]
pub async fn start(path: PathBuf, backend: Arc<dyn Backend>) -> Result<Running> {
    let _ = (path, backend);
    anyhow::bail!("The qubit command works with the Qubit desktop app")
}

#[cfg(unix)]
mod unix {
    use super::{Backend, serve_one};
    use anyhow::{Context, Result};
    use std::path::Path;
    use std::sync::Arc;
    use tokio::net::{UnixListener, UnixStream};

    pub type Listener = UnixListener;

    /// Binds the socket, replacing a stale one. Fails when another live app already serves it.
    pub async fn bind(path: &Path) -> Result<Listener> {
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
        // getpeereid on macOS, SO_PEERCRED on Linux.
        stream.peer_cred().ok().map(|c| c.uid())
    }

    pub fn my_uid() -> u32 {
        // SAFETY: getuid never fails.
        unsafe { libc::getuid() }
    }

    /// Accepts until the listener fails. Every connection is served on its own task.
    pub async fn serve(listener: Listener, backend: Arc<dyn Backend>) {
        let me = my_uid();
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let backend = backend.clone();
            tokio::spawn(async move {
                let allowed = peer_uid(&stream) == Some(me);
                serve_one(stream, backend, allowed).await;
            });
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::{Backend, serve_one};
    use anyhow::{Context, Result, bail};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::sync::Arc;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// The pipe's name and its first instance, waiting for a client.
    pub struct Listener {
        name: String,
        first: NamedPipeServer,
    }

    fn instance(name: &str, first: bool) -> std::io::Result<NamedPipeServer> {
        ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true).create(name)
    }

    /// Creates the pipe. Fails when another live app already serves it.
    pub async fn bind(path: &Path) -> Result<Listener> {
        let name = path.to_string_lossy().into_owned();
        let first = match instance(&name, true) {
            Ok(p) => p,
            Err(e) if e.raw_os_error() == Some(5) => bail!("another copy of Qubit is already serving {name}"),
            Err(e) => return Err(e).with_context(|| format!("creating {name}")),
        };
        Ok(Listener { name, first })
    }

    /// Accepts until creating the next instance fails. Every connection is served on its own task.
    pub async fn serve(listener: Listener, backend: Arc<dyn Backend>) {
        let Listener { name, mut first } = listener;
        loop {
            if first.connect().await.is_err() {
                break;
            }
            let Ok(next) = instance(&name, false) else { break };
            let client = std::mem::replace(&mut first, next);
            let backend = backend.clone();
            tokio::spawn(async move {
                let allowed = same_user(client.as_raw_handle() as HANDLE);
                serve_one(client, backend, allowed).await;
            });
        }
    }

    /// The user SID in a process token, as bytes.
    fn token_user(process: HANDLE) -> Option<Vec<u8>> {
        // SAFETY: Win32 token queries with owned handles closed before return and buffers sized
        // by the first call.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut len = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            let mut buf = vec![0u8; len as usize];
            let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
            CloseHandle(token);
            (ok != 0).then_some(buf)
        }
    }

    /// Whether the process at the other end of `pipe` runs as this process's user.
    fn same_user(pipe: HANDLE) -> bool {
        // SAFETY: see token_user; the SIDs compared point into the live buffers.
        unsafe {
            let mut pid = 0u32;
            if GetNamedPipeClientProcessId(pipe, &mut pid) == 0 {
                return false;
            }
            let peer = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if peer.is_null() {
                return false;
            }
            let theirs = token_user(peer);
            CloseHandle(peer);
            let (Some(theirs), Some(mine)) = (theirs, token_user(GetCurrentProcess())) else {
                return false;
            };
            let a = (*(theirs.as_ptr() as *const TOKEN_USER)).User.Sid;
            let b = (*(mine.as_ptr() as *const TOKEN_USER)).User.Sid;
            EqualSid(a, b) != 0
        }
    }
}
