//! The browser build's stand-ins for what a desktop process has: a Tokio runtime (here the page's
//! own event loop, one thread) and the Kubernetes host (`qubit-web` on your Mac, over fetch).

use futures::channel::oneshot;
use futures::future::{AbortHandle, Abortable};
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as TaskContext, Poll};

/// What `workspace::tokio_rt()` is in the browser: tasks run on the page's event loop.
pub struct Rt;

pub static RT: Rt = Rt;

/// A spawned task; dropping it leaves the task running, like Tokio's. Awaiting it gives the
/// task's output, or an error when it was aborted.
pub struct JoinHandle<T> {
    abort: AbortHandle,
    done: Rc<Cell<bool>>,
    out: oneshot::Receiver<T>,
}

/// The task was aborted before it finished.
#[derive(Debug)]
pub struct JoinError;

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("task was cancelled")
    }
}

impl std::error::Error for JoinError {}

impl<T> JoinHandle<T> {
    pub fn abort(&self) {
        self.abort.abort();
    }

    pub fn is_finished(&self) -> bool {
        self.done.get() || self.abort.is_aborted()
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.out).poll(cx).map_err(|_| JoinError)
    }
}

/// `tokio_rt().enter()` has nothing to enter in the browser.
pub struct EnterGuard;

impl Rt {
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let (abort, reg) = AbortHandle::new_pair();
        let (tx, out) = oneshot::channel();
        let done = Rc::new(Cell::new(false));
        let finished = done.clone();
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(v) = Abortable::new(future, reg).await {
                let _ = tx.send(v);
            }
            finished.set(true);
        });
        JoinHandle { abort, done, out }
    }

    pub fn enter(&self) -> EnterGuard {
        EnterGuard
    }
}

/// The host is the page's own origin: `qubit-web` serves both the app and its API.
/// Tells the page's loader (web/index.html) how starting went: `qubit-ready` once the window is
/// built, or `qubit-error` with the reason as `detail`.
pub fn signal(name: &str, detail: Option<&str>) {
    let Some(window) = web_sys::window() else { return };
    let init = web_sys::CustomEventInit::new();
    if let Some(d) = detail {
        init.set_detail(&wasm_bindgen::JsValue::from_str(d));
    }
    if let Ok(ev) = web_sys::CustomEvent::new_with_event_init_dict(name, &init) {
        let _ = window.dispatch_event(&ev);
    }
}

pub async fn connect() -> anyhow::Result<()> {
    qubit_kube::remote::set_base("");
    qubit_kube::remote::bootstrap().await
}
