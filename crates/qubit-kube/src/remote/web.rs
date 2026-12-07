//! The browser build's versions of the network-bound public functions, with the native
//! signatures. Each module here is re-exported from the module of the same name (`pub use
//! crate::remote::web::client::*` in `client.rs`, …), where the native versions are compiled out.

use super::client::with_boot;
use super::table::rpc;
use tokio::sync::mpsc::UnboundedSender;

/// A stream sink pushing into `tx` (converted by `f`); `None` (a keep-alive) asks whether the
/// receiver is still there.
fn into<'a, I, T>(
    tx: &'a UnboundedSender<T>,
    f: impl Fn(I) -> T + 'a,
) -> impl FnMut(Option<I>) -> bool + 'a {
    move |item| match item {
        Some(i) => tx.send(f(i)).is_ok(),
        None => !tx.is_closed(),
    }
}

/// A session that closes at once, saying it needs the desktop app.
fn closed_session() -> (
    crate::client::ExecSessionHandle,
    tokio::sync::mpsc::UnboundedReceiver<crate::client::ExecSessionEvent>,
) {
    let (stdin_tx, _) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (resize_tx, _) = tokio::sync::mpsc::unbounded_channel::<(u16, u16)>();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (shutdown_tx, _) = tokio::sync::oneshot::channel::<()>();
    let _ = event_tx.send(crate::client::ExecSessionEvent::Closed(Some(
        super::DESKTOP_ONLY.into(),
    )));
    (
        crate::client::ExecSessionHandle::from_channels(stdin_tx, resize_tx, shutdown_tx),
        event_rx,
    )
}

pub(crate) mod client {
    use super::{closed_session, into, rpc};
    use crate::client::{ExecSessionEvent, ExecSessionHandle};
    use crate::types::{ClusterSnapshot, CrdMeta, ResourceKind};
    use anyhow::Result;

    /// The demo cluster is built here; anything else streams from the host.
    pub async fn fetch_cluster_progressive(
        context_name: &str,
        is_demo: bool,
        tx: tokio::sync::mpsc::UnboundedSender<Result<ClusterSnapshot>>,
    ) {
        if is_demo {
            let _ = tx.send(Ok(crate::demo::demo_snapshot()));
            return;
        }
        if let Err(e) =
            rpc::fetch_cluster_progressive(context_name.into(), is_demo, into(&tx, Result::from))
                .await
        {
            let _ = tx.send(Err(e));
        }
    }

    /// A refresh: the first stage, and the second only when `full` (it carries every Secret,
    /// ReplicaSet, CRD… and is most of the bytes). Rows arrive slim (see `slim`).
    pub async fn fetch_cluster_refresh(
        context_name: &str,
        is_demo: bool,
        full: bool,
        tx: tokio::sync::mpsc::UnboundedSender<Result<ClusterSnapshot>>,
    ) {
        if is_demo {
            let _ = tx.send(Ok(crate::demo::demo_snapshot()));
            return;
        }
        if let Err(e) =
            rpc::fetch_cluster_web(context_name.into(), is_demo, full, into(&tx, Result::from)).await
        {
            let _ = tx.send(Err(e));
        }
    }

    /// The whole row, from the host, when parts were left out on the way here.
    pub async fn fetch_full_row(
        context_name: &str,
        is_demo: bool,
        row: crate::types::ResourceRow,
    ) -> Result<crate::types::ResourceRow> {
        if is_demo || !row.is_slim() {
            return Ok(row);
        }
        rpc::fetch_full_row(context_name.into(), is_demo, row).await
    }

    pub async fn fetch_cluster_snapshot(
        context_name: &str,
        is_demo: bool,
    ) -> Result<ClusterSnapshot> {
        if is_demo {
            return Ok(crate::demo::demo_snapshot());
        }
        rpc::fetch_cluster_snapshot(context_name.into(), is_demo).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_pod_logs_stream(
        context_name: &str,
        is_demo: bool,
        namespace: &str,
        pod_name: &str,
        container: Option<String>,
        tail_lines: i64,
        timestamps: bool,
        previous: bool,
        follow: bool,
        tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<()> {
        rpc::fetch_pod_logs_stream(
            context_name.into(),
            is_demo,
            namespace.into(),
            pod_name.into(),
            container,
            tail_lines,
            timestamps,
            previous,
            follow,
            into(&tx, |s| s),
        )
        .await
        .map(|_| ())
    }

    pub async fn exec_pod_command(
        context_name: &str,
        is_demo: bool,
        namespace: &str,
        pod_name: &str,
        container: Option<String>,
        command: &str,
    ) -> Result<String> {
        rpc::exec_pod_command(
            context_name.into(),
            is_demo,
            namespace.into(),
            pod_name.into(),
            container,
            command.into(),
        )
        .await
    }

    /// Shells need the desktop app: the session closes at once with [`crate::remote::DESKTOP_ONLY`].
    pub fn spawn_pod_exec_session(
        _context_name: String,
        _is_demo: bool,
        _namespace: String,
        _pod_name: String,
        _container: Option<String>,
        _initial_cols: u16,
        _initial_rows: u16,
    ) -> (
        ExecSessionHandle,
        tokio::sync::mpsc::UnboundedReceiver<ExecSessionEvent>,
    ) {
        closed_session()
    }

    pub async fn scale_workload(
        context_name: &str,
        is_demo: bool,
        kind: ResourceKind,
        namespace: &str,
        name: &str,
        replicas: i32,
    ) -> Result<()> {
        rpc::scale_workload(
            context_name.into(),
            is_demo,
            kind,
            namespace.into(),
            name.into(),
            replicas,
        )
        .await
    }

    pub async fn rollout_restart(
        context_name: &str,
        is_demo: bool,
        kind: ResourceKind,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        rpc::rollout_restart(
            context_name.into(),
            is_demo,
            kind,
            namespace.into(),
            name.into(),
        )
        .await
    }

    pub async fn delete_resource(
        context_name: &str,
        is_demo: bool,
        kind: ResourceKind,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<()> {
        rpc::delete_resource(
            context_name.into(),
            is_demo,
            kind,
            namespace.map(Into::into),
            name.into(),
        )
        .await
    }

    pub async fn list_crd_instances(
        context_name: &str,
        is_demo: bool,
        meta: &CrdMeta,
    ) -> Result<Vec<(String, Option<String>, String, serde_json::Value)>> {
        rpc::list_crd_instances(context_name.into(), is_demo, meta.clone()).await
    }
}

pub(crate) mod actions {
    use super::{closed_session, into, rpc};
    use crate::actions::{
        ApplyError, ApplyOutcome, DeleteOptions, DrainEvent, DrainOptions, EditTarget, TtyMode,
    };
    use crate::client::{ExecSessionEvent, ExecSessionHandle};
    use crate::types::ResourceKind;
    use anyhow::Result;
    use serde_json::Value;

    pub async fn fetch_for_edit(
        context_name: &str,
        is_demo: bool,
        kind: ResourceKind,
        namespace: Option<&str>,
        name: &str,
        fallback: &Value,
    ) -> Result<String> {
        rpc::fetch_for_edit(
            context_name.into(),
            is_demo,
            kind,
            namespace.map(Into::into),
            name.into(),
            fallback.clone(),
        )
        .await
    }

    pub async fn apply_edited_yaml(
        context_name: &str,
        is_demo: bool,
        yaml: &str,
        opened: Option<&EditTarget>,
    ) -> std::result::Result<ApplyOutcome, ApplyError> {
        match rpc::apply_edited_yaml(context_name.into(), is_demo, yaml.into(), opened.cloned())
            .await
        {
            Ok(r) => r,
            Err(e) => Err(ApplyError::Other(format!("{e:#}"))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_image(
        context_name: &str,
        is_demo: bool,
        kind: ResourceKind,
        namespace: &str,
        name: &str,
        container: &str,
        image: &str,
        init: bool,
    ) -> Result<()> {
        rpc::set_image(
            context_name.into(),
            is_demo,
            kind,
            namespace.into(),
            name.into(),
            container.into(),
            image.into(),
            init,
        )
        .await
    }

    pub async fn trigger_cronjob(
        context_name: &str,
        is_demo: bool,
        namespace: &str,
        name: &str,
    ) -> Result<String> {
        rpc::trigger_cronjob(context_name.into(), is_demo, namespace.into(), name.into()).await
    }

    pub async fn set_cronjob_suspend(
        context_name: &str,
        is_demo: bool,
        namespace: &str,
        name: &str,
        suspend: bool,
    ) -> Result<()> {
        rpc::set_cronjob_suspend(
            context_name.into(),
            is_demo,
            namespace.into(),
            name.into(),
            suspend,
        )
        .await
    }

    pub async fn delete_with_options(
        context_name: &str,
        is_demo: bool,
        kind: ResourceKind,
        namespace: Option<&str>,
        name: &str,
        opts: DeleteOptions,
    ) -> Result<()> {
        rpc::delete_with_options(
            context_name.into(),
            is_demo,
            kind,
            namespace.map(Into::into),
            name.into(),
            opts,
        )
        .await
    }

    pub async fn set_node_unschedulable(
        context_name: &str,
        is_demo: bool,
        node: &str,
        on: bool,
    ) -> Result<()> {
        rpc::set_node_unschedulable(context_name.into(), is_demo, node.into(), on).await
    }

    pub async fn drain_node(
        context_name: String,
        is_demo: bool,
        node: String,
        opts: DrainOptions,
        tx: tokio::sync::mpsc::UnboundedSender<DrainEvent>,
    ) {
        if let Err(e) = rpc::drain_node(context_name, is_demo, node, opts, into(&tx, |ev| ev)).await
        {
            let _ = tx.send(DrainEvent::Error(format!("{e:#}")));
        }
    }

    /// A node shell is a debug pod plus an attached terminal, and terminals need the desktop app.
    pub async fn create_node_shell(
        _context_name: &str,
        _is_demo: bool,
        _node: &str,
        _progress: impl Fn(String),
    ) -> Result<(String, String)> {
        Err(anyhow::anyhow!(crate::remote::DESKTOP_ONLY))
    }

    pub async fn delete_pod_now(
        context_name: &str,
        is_demo: bool,
        namespace: &str,
        name: &str,
    ) -> Result<()> {
        rpc::delete_pod_now(context_name.into(), is_demo, namespace.into(), name.into()).await
    }

    /// Terminals need the desktop app: the session closes at once with [`crate::remote::DESKTOP_ONLY`].
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_pod_tty_session(
        _context_name: String,
        _is_demo: bool,
        _namespace: String,
        _pod_name: String,
        _container: Option<String>,
        _mode: TtyMode,
        _cols: u16,
        _rows: u16,
    ) -> (
        ExecSessionHandle,
        tokio::sync::mpsc::UnboundedReceiver<ExecSessionEvent>,
    ) {
        closed_session()
    }
}

pub(crate) mod agent_ops {
    use super::{into, rpc};
    use crate::agent_ops::{AgentOut, GetArgs, LogArgs, Res};
    use crate::remote::{AgentClientWire, GetArgsWire, LogArgsWire};
    use anyhow::Result;
    use std::sync::Arc;

    /// Stands in for `kube::Client` in the browser: the context it was made for (the host makes
    /// the real one per call) and that context's default namespace.
    #[derive(Clone, Debug)]
    pub struct Client {
        context: String,
        streaming: bool,
        default_namespace: String,
    }

    impl Client {
        pub fn default_namespace(&self) -> &str {
            &self.default_namespace
        }

        fn wire(&self) -> AgentClientWire {
            AgentClientWire {
                context: self.context.clone(),
                streaming: self.streaming,
            }
        }
    }

    pub async fn agent_client(context: &str, streaming: bool) -> Result<Client> {
        let default_namespace = rpc::agent_client(context.into(), streaming).await?;
        Ok(Client {
            context: context.into(),
            streaming,
            default_namespace,
        })
    }

    pub async fn discover(client: &Client, context: &str, fresh: bool) -> Result<Arc<Vec<Res>>> {
        rpc::agent_discover(client.wire(), context.into(), fresh)
            .await
            .map(Arc::new)
    }

    pub async fn resolve_kind(client: &Client, context: &str, input: &str) -> Result<Res> {
        rpc::agent_resolve_kind(client.wire(), context.into(), input.into()).await
    }

    pub async fn get(client: &Client, context: &str, a: &GetArgs<'_>) -> Result<AgentOut> {
        let args = GetArgsWire {
            kind: a.kind.into(),
            name: a.name.map(Into::into),
            namespace: a.namespace.map(Into::into),
            all_namespaces: a.all_namespaces,
            selector: a.selector.map(Into::into),
            format: a.format,
            show_secrets: a.show_secrets,
        };
        rpc::agent_get(client.wire(), context.into(), args).await
    }

    pub async fn describe(
        client: &Client,
        context: &str,
        kind: &str,
        name: &str,
        namespace: Option<&str>,
    ) -> Result<AgentOut> {
        rpc::agent_describe(
            client.wire(),
            context.into(),
            kind.into(),
            name.into(),
            namespace.map(Into::into),
        )
        .await
    }

    pub async fn events(
        client: &Client,
        context: &str,
        namespace: Option<&str>,
        all_namespaces: bool,
        for_object: Option<&str>,
    ) -> Result<AgentOut> {
        rpc::agent_events(
            client.wire(),
            context.into(),
            namespace.map(Into::into),
            all_namespaces,
            for_object.map(Into::into),
        )
        .await
    }

    pub async fn logs(client: &Client, a: &LogArgs<'_>) -> Result<String> {
        let args = LogArgsWire {
            pod: a.pod.into(),
            namespace: a.namespace.map(Into::into),
            container: a.container.map(Into::into),
            tail: a.tail,
            since_seconds: a.since_seconds,
            previous: a.previous,
            timestamps: a.timestamps,
        };
        rpc::agent_logs(client.wire(), args).await
    }

    pub async fn exec(
        client: &Client,
        namespace: Option<&str>,
        pod: &str,
        container: Option<&str>,
        command: Vec<String>,
        stdin: Option<Vec<u8>>,
        out: tokio::sync::mpsc::UnboundedSender<(u8, Vec<u8>)>,
    ) -> Result<i32> {
        rpc::agent_exec(
            client.wire(),
            namespace.map(Into::into),
            pod.into(),
            container.map(Into::into),
            command,
            stdin,
            into(&out, |x| x),
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("cancelled"))
    }

    pub async fn apply(
        client: &Client,
        context: &str,
        namespace: Option<&str>,
        manifest: &str,
        dry_run: bool,
    ) -> Result<AgentOut> {
        rpc::agent_apply(
            client.wire(),
            context.into(),
            namespace.map(Into::into),
            manifest.into(),
            dry_run,
        )
        .await
    }

    pub async fn delete(
        client: &Client,
        context: &str,
        kind: &str,
        name: &str,
        namespace: Option<&str>,
    ) -> Result<AgentOut> {
        rpc::agent_delete(
            client.wire(),
            context.into(),
            kind.into(),
            name.into(),
            namespace.map(Into::into),
        )
        .await
    }

    pub async fn scalable(client: &Client, context: &str, kind: &str) -> Result<Res> {
        rpc::agent_scalable(client.wire(), context.into(), kind.into()).await
    }

    pub async fn restartable(client: &Client, context: &str, kind: &str) -> Result<Res> {
        rpc::agent_restartable(client.wire(), context.into(), kind.into()).await
    }

    pub async fn scale(
        client: &Client,
        context: &str,
        kind: &str,
        name: &str,
        namespace: Option<&str>,
        replicas: i32,
    ) -> Result<AgentOut> {
        rpc::agent_scale(
            client.wire(),
            context.into(),
            kind.into(),
            name.into(),
            namespace.map(Into::into),
            replicas,
        )
        .await
    }

    pub async fn restart(
        client: &Client,
        context: &str,
        kind: &str,
        name: &str,
        namespace: Option<&str>,
    ) -> Result<AgentOut> {
        rpc::agent_restart(
            client.wire(),
            context.into(),
            kind.into(),
            name.into(),
            namespace.map(Into::into),
        )
        .await
    }
}

pub(crate) mod discovery {
    use super::{rpc, with_boot};
    use crate::discovery::{ApiKind, ApiTable};
    use anyhow::Result;
    use std::collections::BTreeMap;

    pub async fn discover_api_kinds(
        context_name: &str,
        is_demo: bool,
    ) -> Result<(Vec<ApiKind>, Vec<String>)> {
        rpc::discover_api_kinds(context_name.into(), is_demo).await
    }

    pub async fn list_api_objects(
        context_name: &str,
        is_demo: bool,
        kind: &ApiKind,
        namespace: Option<&str>,
    ) -> Result<ApiTable> {
        rpc::list_api_objects(
            context_name.into(),
            is_demo,
            kind.clone(),
            namespace.map(Into::into),
        )
        .await
    }

    pub async fn delete_api_object(
        context_name: &str,
        is_demo: bool,
        kind: &ApiKind,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<()> {
        rpc::delete_api_object(
            context_name.into(),
            is_demo,
            kind.clone(),
            namespace.map(Into::into),
            name.into(),
        )
        .await
    }

    /// The host's `~/.config/qubit/aliases.yaml`, as of [`crate::remote::bootstrap`].
    pub fn load_user_aliases() -> BTreeMap<String, String> {
        with_boot(|b| b.user_aliases.clone()).unwrap_or_default()
    }
}

pub(crate) mod helm_ops {
    use super::{rpc, with_boot};
    use crate::helm_ops::{HelmOpError, HelmOpOutcome, HelmRevision};
    use anyhow::Result;
    use std::path::PathBuf;

    pub async fn release_history(
        context: &str,
        namespace: &str,
        name: &str,
    ) -> Result<Vec<HelmRevision>> {
        rpc::helm_release_history(context.into(), namespace.into(), name.into()).await
    }

    pub async fn rollback(
        context: &str,
        namespace: &str,
        name: &str,
        to_version: i64,
    ) -> std::result::Result<HelmOpOutcome, HelmOpError> {
        rpc::helm_rollback(context.into(), namespace.into(), name.into(), to_version)
            .await
            .map_err(HelmOpError::Failed)?
            .map_err(HelmOpError::from)
    }

    pub async fn uninstall(
        context: &str,
        namespace: &str,
        name: &str,
    ) -> std::result::Result<HelmOpOutcome, HelmOpError> {
        rpc::helm_uninstall(context.into(), namespace.into(), name.into())
            .await
            .map_err(HelmOpError::Failed)?
            .map_err(HelmOpError::from)
    }

    pub async fn rollback_with_helm(
        context: &str,
        namespace: &str,
        name: &str,
        to_version: i64,
    ) -> Result<HelmOpOutcome> {
        rpc::helm_rollback_with_helm(context.into(), namespace.into(), name.into(), to_version)
            .await
    }

    pub async fn uninstall_with_helm(
        context: &str,
        namespace: &str,
        name: &str,
    ) -> Result<HelmOpOutcome> {
        rpc::helm_uninstall_with_helm(context.into(), namespace.into(), name.into()).await
    }

    /// The host's `helm`, as of [`crate::remote::bootstrap`] (the `_with_helm` calls run it there).
    pub fn helm_binary() -> Option<PathBuf> {
        with_boot(|b| b.helm_binary.clone()).flatten()
    }
}

pub(crate) mod logs {
    use super::{into, rpc};
    use crate::logs::{LogEvent, LogOptions, LogScope};
    use anyhow::Result;
    use tokio::sync::mpsc::UnboundedSender;

    pub async fn stream_logs(
        context: &str,
        scope: LogScope,
        opts: LogOptions,
        tx: UnboundedSender<LogEvent>,
    ) -> Result<()> {
        rpc::stream_logs(context.into(), scope, opts, into(&tx, |ev| ev))
            .await
            .map(|_| ())
    }
}

pub(crate) mod metrics {
    use super::rpc;
    use crate::metrics::{MetricsSource, PodUsage, Range};
    use anyhow::Result;

    #[allow(clippy::too_many_arguments)]
    pub async fn pod_usage(
        context: &str,
        is_demo: bool,
        namespace: &str,
        pod: &str,
        node: Option<&str>,
        containers: &[String],
        range: Range,
        source: Option<Option<MetricsSource>>,
    ) -> Result<(PodUsage, Option<MetricsSource>)> {
        let source_known = source.is_some();
        rpc::pod_usage(
            context.into(),
            is_demo,
            namespace.into(),
            pod.into(),
            node.map(Into::into),
            containers.to_vec(),
            range,
            source_known,
            source.flatten(),
        )
        .await
    }
}

pub(crate) mod rbac {
    use super::rpc;
    use crate::rbac::{AccessQuery, Subject};
    use anyhow::Result;

    pub async fn server_can_i(
        context_name: &str,
        is_demo: bool,
        subject: Option<&Subject>,
        q: &AccessQuery,
    ) -> Result<(bool, String)> {
        rpc::server_can_i(context_name.into(), is_demo, subject.cloned(), q.clone()).await
    }
}

pub(crate) mod forward {
    use crate::forward::{ForwardHandle, ForwardPlan};
    use anyhow::Result;
    use std::net::Ipv4Addr;

    /// Port forwards listen on the user's machine: desktop app only.
    pub async fn start_forward(
        _context: &str,
        _is_demo: bool,
        _plan: ForwardPlan,
        _ip: Ipv4Addr,
    ) -> Result<ForwardHandle> {
        Err(anyhow::anyhow!(crate::remote::DESKTOP_ONLY))
    }
}

pub(crate) mod portforward {
    use crate::portforward::{ForwardHandle, ForwardRequest};
    use anyhow::Result;

    /// Port forwards listen on the user's machine: desktop app only.
    pub async fn start_forward(_req: ForwardRequest) -> Result<ForwardHandle> {
        Err(anyhow::anyhow!(crate::remote::DESKTOP_ONLY))
    }
}

pub(crate) mod dns {
    use crate::dns::DnsTable;

    /// The `.qubit` responder runs on the user's machine: desktop app only.
    pub async fn serve_dns(_table: DnsTable) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            crate::remote::DESKTOP_ONLY,
        ))
    }
}

pub(crate) mod plugins {
    use super::with_boot;
    use crate::plugins::ExtensionConfig;

    /// The host's k9s and Qubit plugins and hotkeys, as of [`crate::remote::bootstrap`].
    pub fn load_extensions() -> ExtensionConfig {
        with_boot(|b| b.extensions.clone()).unwrap_or_default()
    }
}

pub(crate) mod kubeconfig {
    use super::with_boot;
    use crate::types::KubeContextInfo;
    use std::path::{Path, PathBuf};
    use std::sync::RwLock;

    static EXTRA: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

    /// Nothing to do in the browser (the host sets up its own PATH).
    pub fn ensure_cli_path() {}

    /// Remembered for [`kubeconfig_paths`]; the host reads its own kubeconfig files (the contexts
    /// come from there).
    pub fn set_extra_kubeconfigs(paths: Vec<PathBuf>) {
        if let Ok(mut e) = EXTRA.write() {
            *e = paths;
        }
    }

    pub fn base_kubeconfig_paths() -> Vec<PathBuf> {
        with_boot(|b| b.base_kubeconfig_paths.clone()).unwrap_or_default()
    }

    pub fn kubeconfig_paths() -> Vec<PathBuf> {
        let mut out = with_boot(|b| b.kubeconfig_paths.clone()).unwrap_or_default();
        for p in EXTRA.read().map(|e| e.clone()).unwrap_or_default() {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    pub fn kubeconfig_env() -> String {
        let paths: Vec<String> = kubeconfig_paths()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        paths.join(":")
    }

    /// The host's answer for `path`, when it is one of its kubeconfig files.
    pub fn contexts_in(path: &Path) -> Option<Vec<String>> {
        with_boot(|b| {
            b.contexts_in
                .iter()
                .find(|(p, _)| p == path)
                .and_then(|(_, c)| c.clone())
        })
        .flatten()
    }

    /// The host's contexts (as of [`crate::remote::bootstrap`]); before that, only the demo.
    pub fn list_contexts() -> Vec<KubeContextInfo> {
        with_boot(|b| b.contexts.clone())
            .unwrap_or_else(|| vec![crate::kubeconfig::demo_context(true)])
    }

    pub fn default_kubeconfig_path() -> PathBuf {
        with_boot(|b| b.default_kubeconfig_path.clone()).unwrap_or_default()
    }
}
