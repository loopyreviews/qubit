//! The host half: runs the browser's calls with the real functions (used by `qubit-web`).

use super::table::dispatch;
use super::{Bootstrap, READ_ONLY, WireErr};
use futures::Stream;
use futures::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::{Value, json};
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

/// An NDJSON response: one JSON value per line (see [`crate::remote`]).
pub type Ndjson = Pin<Box<dyn Stream<Item = Value> + Send>>;

/// How often an idle stream sends `{}`, so proxies in between don't close it.
const KEEP_ALIVE: Duration = Duration::from_secs(5);

/// What the browser caches for the synchronous functions. Reads the kubeconfig and the plugin
/// files, so it runs on a blocking thread.
pub async fn bootstrap_json(allow_writes: bool, kube_only: bool) -> Value {
    let boot = tokio::task::spawn_blocking(move || {
        let kubeconfig_paths = crate::kubeconfig_paths();
        Bootstrap {
            contexts: crate::list_contexts(),
            contexts_in: kubeconfig_paths
                .iter()
                .map(|p| (p.clone(), crate::contexts_in(p)))
                .collect(),
            kubeconfig_paths,
            base_kubeconfig_paths: crate::base_kubeconfig_paths(),
            default_kubeconfig_path: crate::default_kubeconfig_path(),
            kubeconfig_env: crate::kubeconfig_env(),
            extensions: crate::plugins::load_extensions(),
            user_aliases: crate::discovery::load_user_aliases(),
            helm_binary: crate::helm_ops::helm_binary(),
            allow_writes,
            kube_only,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    })
    .await
    .unwrap_or_default();
    json!({ "ok": boot })
}

/// Run the call `name` with `args` (a JSON object of its arguments). Changes are refused with
/// "Read-only" unless `allow_writes`.
pub async fn call(name: &str, args: Value, allow_writes: bool) -> Result<Value, String> {
    call_wire(name, args, allow_writes).await.map_err(|e| e.err)
}

/// [`call`] as an HTTP answer: the status (200; 400 bad arguments, 403 read-only, 404 unknown
/// function or not found, 500 the function failed) and the body, `{"ok": value}` or
/// `{"err": "...", "not_found"?: true}`.
pub async fn call_reply(name: &str, args: Value, allow_writes: bool) -> (u16, Value) {
    match call_wire(name, args, allow_writes).await {
        Ok(v) => (200, json!({ "ok": v })),
        Err(e) => err_reply(e),
    }
}

fn err_reply(e: WireErr) -> (u16, Value) {
    let status = if e.status == 0 { 500 } else { e.status };
    (status, serde_json::to_value(e).unwrap_or(Value::Null))
}

async fn call_wire(name: &str, args: Value, allow_writes: bool) -> Result<Value, WireErr> {
    let args = if args.is_null() { json!({}) } else { args };
    dispatch::call(name, args, allow_writes).await
}

/// Start the stream `name`: `{"item": value}` lines, `{}` keep-alives while idle, then
/// `{"ok": value}` or `{"err": "..."}`. A refused or unknown stream is a single `{"err"}` line.
/// Dropping the stream aborts the function.
pub fn stream(name: &str, args: Value, allow_writes: bool) -> Ndjson {
    match start(name, args, allow_writes) {
        Ok(s) => s,
        Err((_, body)) => Box::pin(stream::once(async move { body })),
    }
}

/// Like [`stream`], but a refused or unknown stream (or bad arguments) is an HTTP answer, as
/// [`call_reply`] makes, before any line is sent.
pub fn start(name: &str, args: Value, allow_writes: bool) -> Result<Ndjson, (u16, Value)> {
    let args = if args.is_null() { json!({}) } else { args };
    dispatch::stream(name, args, allow_writes).map_err(err_reply)
}

/// Every call and stream name.
pub fn names() -> (&'static [&'static str], &'static [&'static str]) {
    (super::table::CALLS, super::table::STREAMS)
}

// ---------- helpers for the generated dispatch ----------

pub(crate) fn bad_args(e: serde_json::Error) -> WireErr {
    WireErr {
        err: format!("bad arguments: {e}"),
        not_found: false,
        status: 400,
    }
}

pub(crate) fn read_only() -> WireErr {
    WireErr {
        err: READ_ONLY.into(),
        not_found: false,
        status: 403,
    }
}

pub(crate) fn unknown(name: &str) -> WireErr {
    WireErr {
        err: format!("no such function: {name}"),
        not_found: false,
        status: 404,
    }
}

pub(crate) fn encode<T: Serialize>(v: T) -> Result<Value, WireErr> {
    serde_json::to_value(v).map_err(|e| WireErr {
        err: format!("could not encode the result: {e}"),
        not_found: false,
        status: 500,
    })
}

/// A sender of `A` that forwards into `tx` as `B` (for a function whose channel carries a type
/// that doesn't cross the wire as it is).
pub(crate) fn bridge<A, B>(
    tx: UnboundedSender<B>,
    f: impl Fn(A) -> B + Send + 'static,
) -> UnboundedSender<A>
where
    A: Send + 'static,
    B: Send + 'static,
{
    let (atx, mut arx) = tokio::sync::mpsc::unbounded_channel::<A>();
    tokio::spawn(async move {
        while let Some(a) = arx.recv().await {
            if tx.send(f(a)).is_err() {
                break;
            }
        }
    });
    atx
}

/// Aborts the task when the response is dropped (the browser went away).
struct AbortOnDrop(JoinHandle<Result<Value, WireErr>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Phase<T> {
    Running(UnboundedReceiver<T>, AbortOnDrop),
    /// The function returned: what is still queued, then its result.
    Draining(UnboundedReceiver<T>, Value),
    Done,
}

/// How long items already sent may still trickle in after the function returned (a `bridge`).
const DRAIN_GRACE: Duration = Duration::from_millis(500);

fn item_line<T: Serialize>(v: T) -> Value {
    match serde_json::to_value(v) {
        Ok(v) => json!({ "item": v }),
        Err(e) => json!({ "err": format!("could not encode an item: {e}") }),
    }
}

/// Items from `rx` while the task runs, then the task's result.
pub(crate) fn ndjson<T: Serialize + Send + 'static>(
    rx: UnboundedReceiver<T>,
    task: JoinHandle<Result<Value, WireErr>>,
) -> Ndjson {
    Box::pin(stream::unfold(
        Phase::Running(rx, AbortOnDrop(task)),
        |phase| async move {
            match phase {
                Phase::Running(mut rx, mut task) => {
                    tokio::select! {
                        biased;
                        item = rx.recv() => match item {
                            Some(v) => Some((item_line(v), Phase::Running(rx, task))),
                            // Every sender is gone: the function is about to return.
                            None => {
                                let last = finished((&mut task.0).await);
                                Some((last, Phase::Done))
                            }
                        },
                        res = &mut task.0 => {
                            let last = finished(res);
                            match tokio::time::timeout(DRAIN_GRACE, rx.recv()).await {
                                Ok(Some(v)) => Some((item_line(v), Phase::Draining(rx, last))),
                                _ => Some((last, Phase::Done)),
                            }
                        }
                        _ = tokio::time::sleep(KEEP_ALIVE) => Some((json!({}), Phase::Running(rx, task))),
                    }
                }
                Phase::Draining(mut rx, last) => {
                    match tokio::time::timeout(DRAIN_GRACE, rx.recv()).await {
                        Ok(Some(v)) => Some((item_line(v), Phase::Draining(rx, last))),
                        _ => Some((last, Phase::Done)),
                    }
                }
                Phase::Done => None,
            }
        },
    ))
}

fn finished(res: Result<Result<Value, WireErr>, tokio::task::JoinError>) -> Value {
    match res {
        Ok(Ok(v)) => json!({ "ok": v }),
        Ok(Err(e)) => serde_json::to_value(e).unwrap_or(Value::Null),
        Err(e) => json!({ "err": format!("the task failed: {e}") }),
    }
}

/// Ready for an HTTP body: each value as one line.
pub fn lines(s: Ndjson) -> impl Stream<Item = Vec<u8>> + Send {
    s.map(|v| {
        let mut b = serde_json::to_vec(&v).unwrap_or_default();
        b.push(b'\n');
        b
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ClusterSnapshot, ResourceKind};

    #[test]
    fn names_are_unique() {
        let (calls, streams) = names();
        let mut all: Vec<&str> = calls.iter().chain(streams).copied().collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }

    #[tokio::test]
    async fn demo_snapshot_crosses_the_wire() {
        let v = call(
            "fetch_cluster_snapshot",
            json!({"context_name": "demo", "is_demo": true}),
            false,
        )
        .await
        .unwrap();
        let snap: ClusterSnapshot = serde_json::from_value(v).unwrap();
        assert!(snap.overview.is_demo);
        assert!(!snap.rows(ResourceKind::Pods).is_empty());
    }

    #[test]
    fn bootstrap_kube_only_defaults_false_for_old_hosts() {
        // A host built before `--kube-only` sends no such field.
        let mut v = serde_json::to_value(Bootstrap::default()).unwrap();
        v.as_object_mut().unwrap().remove("kube_only");
        let boot: Bootstrap = serde_json::from_value(v).unwrap();
        assert!(!boot.kube_only);
        let mut locked = Bootstrap::default();
        locked.kube_only = true;
        let back: Bootstrap =
            serde_json::from_value(serde_json::to_value(locked).unwrap()).unwrap();
        assert!(back.kube_only);
    }

    #[test]
    fn nan_reads_back() {
        let u = crate::types::ResourceUsage {
            cpu_pct: f32::NAN,
            ..Default::default()
        };
        let back: crate::types::ResourceUsage =
            serde_json::from_value(serde_json::to_value(u).unwrap()).unwrap();
        assert!(back.cpu_pct.is_nan());
    }

    #[tokio::test]
    async fn writes_need_allow_writes() {
        let args = json!({"context_name": "demo", "is_demo": true, "kind": "Deployments", "namespace": "n", "name": "x"});
        assert_eq!(
            call("rollout_restart", args.clone(), false)
                .await
                .unwrap_err(),
            READ_ONLY
        );
        assert_eq!(
            call("rollout_restart", args, true).await.unwrap(),
            Value::Null
        );
        // Streams that change something too.
        assert!(start("drain_node", json!({"context_name": "d", "is_demo": true, "node": "n", "opts": {
            "ignore_daemonsets": true, "delete_emptydir_data": false, "force": false, "grace_period": null,
            "timeout": {"secs": 1, "nanos": 0}}}), false).is_err());
    }

    #[tokio::test]
    async fn bad_calls_are_errors() {
        assert!(
            call("nope", json!({}), true)
                .await
                .unwrap_err()
                .contains("no such function")
        );
        assert!(
            call("fetch_cluster_snapshot", json!({"is_demo": true}), true)
                .await
                .unwrap_err()
                .contains("bad arguments")
        );
    }

    #[tokio::test]
    async fn stream_sends_items_then_the_result() {
        let s = start(
            "fetch_cluster_progressive",
            json!({"context_name": "demo", "is_demo": true}),
            false,
        )
        .unwrap();
        let lines: Vec<Value> = s.collect().await;
        assert_eq!(lines.len(), 2, "one snapshot, then the result");
        let snap: ClusterSnapshot = serde_json::from_value(lines[0]["item"]["ok"].clone()).unwrap();
        assert!(snap.overview.is_demo);
        assert_eq!(lines[1], json!({"ok": null}));
    }
}
