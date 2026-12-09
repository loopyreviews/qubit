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

// ---------- the page's URL: `?popout=…`, `?kube-only=1` ----------

/// One query value from `location.search` (percent-decoded; `+` stays a plus, our own encoder
/// never emits one).
pub fn url_param(name: &str) -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    search
        .trim_start_matches('?')
        .split('&')
        .find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == name).then(|| pct_decode(v))
        })
}

/// `?kube-only=1`: lock this page to Kubernetes even when the host didn't (a host's own
/// `--kube-only` always wins; a page can only lock itself further).
pub fn kube_only_from_url() -> bool {
    matches!(url_param("kube-only").as_deref(), Some("1" | "true" | "yes"))
}

/// `?popout=…`: this page is a detached panel for one resource (see `PopoutSpec`).
pub fn popout_from_url() -> Option<crate::workspace::PopoutSpec> {
    url_param("popout").and_then(|v| crate::workspace::PopoutSpec::parse(&v))
}

/// Open `url` in a new browser window (GPUI's web platform allows one window per page, so a
/// popout loads the app again as that panel). `false` when the browser blocked it.
pub fn open_browser_window(url: &str) -> bool {
    let Some(window) = web_sys::window() else { return false };
    matches!(window.open_with_url_and_target(url, "_blank"), Ok(Some(_)))
}

/// Percent-encode everything outside the unreserved set, so a spec survives the URL intact.
pub fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(n) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(n);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
