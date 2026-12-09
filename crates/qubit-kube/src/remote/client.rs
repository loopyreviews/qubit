//! The browser half: requests to the host, and the bootstrap cache.

use super::{Bootstrap, WireErr};
use anyhow::{Context as _, Result, anyhow};
use futures::StreamExt;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::RwLock;

static BASE: RwLock<String> = RwLock::new(String::new());
static BOOT: RwLock<Option<Bootstrap>> = RwLock::new(None);

/// The host's origin, e.g. `"https://mac.tailnet.ts.net"`; `""` (the default) means the page's own.
pub fn set_base(url: impl Into<String>) {
    if let Ok(mut b) = BASE.write() {
        *b = url.into().trim_end_matches('/').to_string();
    }
}

/// Fetch what the synchronous functions return (contexts, kubeconfig paths, plugins, …) and keep
/// it. Call once before the UI reads contexts; again to pick up kubeconfig changes.
pub async fn bootstrap() -> Result<()> {
    let resp = reqwest::Client::new()
        .get(url("bootstrap")?)
        .header("Accept", "application/json")
        .send()
        .await
        .context("could not reach the Qubit host")?;
    let boot: Bootstrap = reply(resp).await?;
    if let Ok(mut b) = BOOT.write() {
        *b = Some(boot);
    }
    Ok(())
}

/// Whether [`bootstrap`] has succeeded.
pub fn is_bootstrapped() -> bool {
    BOOT.read().map(|b| b.is_some()).unwrap_or(false)
}

/// Whether the host accepts changes (`qubit-web --allow-writes`); `false` until bootstrapped.
pub fn allow_writes() -> bool {
    with_boot(|b| b.allow_writes).unwrap_or(false)
}

/// Whether the host runs Kubernetes-only (`qubit-web --kube-only`): no SSH mode in the browser
/// build at all. `false` until bootstrapped (the host is fetched before the UI starts).
pub fn kube_only() -> bool {
    with_boot(|b| b.kube_only).unwrap_or(false)
}

/// Read the bootstrap cache; `None` before [`bootstrap`].
pub(crate) fn with_boot<R>(f: impl FnOnce(&Bootstrap) -> R) -> Option<R> {
    BOOT.read().ok().and_then(|b| b.as_ref().map(f))
}

/// `{base}/api/kube/{path}`, absolute (`reqwest` needs a full URL; `""` is the page's origin).
fn url(path: &str) -> Result<String> {
    let mut base = BASE.read().map(|b| b.clone()).unwrap_or_default();
    if base.is_empty() || base.starts_with('/') {
        base = format!(
            "{}{base}",
            page_origin().context("no page origin to call the host on")?
        );
    }
    Ok(format!("{base}/api/kube/{path}"))
}

/// `globalThis.location.origin`: works in a window and in a worker.
fn page_origin() -> Option<String> {
    let global = js_sys::global();
    let location = js_sys::Reflect::get(&global, &"location".into()).ok()?;
    js_sys::Reflect::get(&location, &"origin".into())
        .ok()?
        .as_string()
}

/// `{"ok": value}` → `T`; `{"err": "…"}` → the error. Also for non-2xx answers that carry one.
async fn reply<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .context("could not read the host's answer")?;
    let v: Value = serde_json::from_str(&text).map_err(|_| {
        let snippet: String = text.chars().take(200).collect();
        anyhow!("the Qubit host answered {status}: {snippet}")
    })?;
    decode(v).with_context(|| format!("the Qubit host answered {status}"))?
}

/// One `{"ok"}` / `{"err"}` object. The outer error is a malformed answer; the inner one the
/// function's own error.
fn decode<T: DeserializeOwned>(mut v: Value) -> Result<Result<T>> {
    if let Some(ok) = v.get_mut("ok") {
        return Ok(Ok(
            serde_json::from_value(ok.take()).context("unexpected answer from the Qubit host")?
        ));
    }
    if v.get("err").is_some() {
        let e: WireErr =
            serde_json::from_value(v).context("unexpected error from the Qubit host")?;
        return Ok(Err(e.into()));
    }
    Err(anyhow!("unexpected answer from the Qubit host"))
}

/// `POST /api/kube/call/{name}`.
pub(crate) async fn call<A: Serialize, T: DeserializeOwned>(name: &str, args: &A) -> Result<T> {
    let resp = reqwest::Client::new()
        .post(url(&format!("call/{name}"))?)
        .json(args)
        .send()
        .await
        .context("could not reach the Qubit host")?;
    reply(resp).await
}

/// `POST /api/kube/stream/{name}`: each `{"item"}` line to `sink` as `Some(item)`, and `None` on
/// each keep-alive (to ask whether anyone still listens), until it returns `false` (`Ok(None)`,
/// and the request is dropped); then the last line's value.
pub(crate) async fn stream<A: Serialize, I: DeserializeOwned, T: DeserializeOwned>(
    name: &str,
    args: &A,
    mut sink: impl FnMut(Option<I>) -> bool,
) -> Result<Option<T>> {
    let resp = reqwest::Client::new()
        .post(url(&format!("stream/{name}"))?)
        .json(args)
        .send()
        .await
        .context("could not reach the Qubit host")?;
    if !resp.status().is_success() {
        return reply::<T>(resp).await.map(Some);
    }
    let mut body = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = body.next().await {
        buf.extend_from_slice(&chunk.context("the stream from the Qubit host broke")?);
        while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=nl).collect();
            let line = &line[..line.len() - 1];
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            // Items straight into their type: through a `Value` first, a cluster's rows took
            // twice as long to read, on the page's only thread.
            #[derive(serde::Deserialize)]
            struct ItemLine<I> {
                item: I,
            }
            if let Ok(ItemLine { item }) = serde_json::from_slice::<ItemLine<I>>(line) {
                if !sink(Some(item)) {
                    return Ok(None);
                }
                continue;
            }
            let mut v: Value =
                serde_json::from_slice(line).context("unexpected line from the Qubit host")?;
            if let Some(item) = v.get_mut("item") {
                let item: I = serde_json::from_value(item.take())
                    .context("unexpected item from the Qubit host")?;
                if !sink(Some(item)) {
                    return Ok(None);
                }
            } else if v.get("ok").is_some() || v.get("err").is_some() {
                return decode::<T>(v)?.map(Some);
            } else if !sink(None) {
                // A keep-alive, and the receiver is gone.
                return Ok(None);
            }
        }
    }
    Err(anyhow!("the stream from the Qubit host ended early"))
}
