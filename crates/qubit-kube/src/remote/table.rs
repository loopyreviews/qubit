//! Every function the browser build runs on the host, defined once (see `table_macro.rs`).
//!
//! `write = true` marks what changes cluster state (or runs something in a container): the host
//! refuses it with "Read-only" unless it was started with `--allow-writes`. The public browser
//! functions with the crate's real signatures, which call these, are in `web.rs`.

use super::{AgentClientWire, GetArgsWire, HelmErrWire, LogArgsWire, WireResult};
use crate::actions::{
    ApplyError, ApplyOutcome, DeleteOptions, DrainEvent, DrainOptions, EditTarget,
};
use crate::agent_ops::{AgentOut, Res};
use crate::discovery::{ApiKind, ApiTable};
use crate::helm_ops::{HelmOpOutcome, HelmRevision};
use crate::logs::{LogEvent, LogOptions, LogScope};
use crate::metrics::{MetricsSource, PodUsage, Range};
use crate::rbac::{AccessQuery, Subject};
use crate::types::{ClusterSnapshot, CrdMeta, ResourceKind, ResourceRow};
use serde_json::Value;

#[cfg(not(target_arch = "wasm32"))]
use crate::remote::host::bridge;

/// The agent's client for `c`, as the browser asked for it.
#[cfg(not(target_arch = "wasm32"))]
async fn agent(c: &AgentClientWire) -> anyhow::Result<kube::Client> {
    crate::agent_ops::agent_client(&c.context, c.streaming).await
}

rpcs! {
    calls {
        // ---------- client ----------
        fetch_cluster_snapshot(context_name: String, is_demo: bool) -> ClusterSnapshot, write = false => {
            crate::client::fetch_cluster_snapshot(&context_name, is_demo).await
        };
        exec_pod_command(
            context_name: String, is_demo: bool, namespace: String, pod_name: String,
            container: Option<String>, command: String,
        ) -> String, write = true => {
            crate::client::exec_pod_command(&context_name, is_demo, &namespace, &pod_name, container, &command).await
        };
        scale_workload(
            context_name: String, is_demo: bool, kind: ResourceKind, namespace: String, name: String, replicas: i32,
        ) -> (), write = true => {
            crate::client::scale_workload(&context_name, is_demo, kind, &namespace, &name, replicas).await
        };
        rollout_restart(context_name: String, is_demo: bool, kind: ResourceKind, namespace: String, name: String) -> (), write = true => {
            crate::client::rollout_restart(&context_name, is_demo, kind, &namespace, &name).await
        };
        delete_resource(
            context_name: String, is_demo: bool, kind: ResourceKind, namespace: Option<String>, name: String,
        ) -> (), write = true => {
            crate::client::delete_resource(&context_name, is_demo, kind, namespace.as_deref(), &name).await
        };
        /// The whole of a row `fetch_cluster_web` sent slim.
        fetch_full_row(context_name: String, is_demo: bool, row: ResourceRow) -> ResourceRow, write = false => {
            crate::slim::fetch_full_row_host(&context_name, is_demo, row).await
        };
        list_crd_instances(context_name: String, is_demo: bool, meta: CrdMeta) -> Vec<(String, Option<String>, String, Value)>, write = false => {
            crate::client::list_crd_instances(&context_name, is_demo, &meta).await
        };

        // ---------- actions ----------
        fetch_for_edit(
            context_name: String, is_demo: bool, kind: ResourceKind, namespace: Option<String>, name: String, fallback: Value,
        ) -> String, write = false => {
            crate::actions::fetch_for_edit(&context_name, is_demo, kind, namespace.as_deref(), &name, &fallback).await
        };
        apply_edited_yaml(
            context_name: String, is_demo: bool, yaml: String, opened: Option<EditTarget>,
        ) -> Result<ApplyOutcome, ApplyError>, write = true => {
            Ok(crate::actions::apply_edited_yaml(&context_name, is_demo, &yaml, opened.as_ref()).await)
        };
        set_image(
            context_name: String, is_demo: bool, kind: ResourceKind, namespace: String, name: String,
            container: String, image: String, init: bool,
        ) -> (), write = true => {
            crate::actions::set_image(&context_name, is_demo, kind, &namespace, &name, &container, &image, init).await
        };
        trigger_cronjob(context_name: String, is_demo: bool, namespace: String, name: String) -> String, write = true => {
            crate::actions::trigger_cronjob(&context_name, is_demo, &namespace, &name).await
        };
        set_cronjob_suspend(
            context_name: String, is_demo: bool, namespace: String, name: String, suspend: bool,
        ) -> (), write = true => {
            crate::actions::set_cronjob_suspend(&context_name, is_demo, &namespace, &name, suspend).await
        };
        delete_with_options(
            context_name: String, is_demo: bool, kind: ResourceKind, namespace: Option<String>, name: String, opts: DeleteOptions,
        ) -> (), write = true => {
            crate::actions::delete_with_options(&context_name, is_demo, kind, namespace.as_deref(), &name, opts).await
        };
        set_node_unschedulable(context_name: String, is_demo: bool, node: String, on: bool) -> (), write = true => {
            crate::actions::set_node_unschedulable(&context_name, is_demo, &node, on).await
        };
        delete_pod_now(context_name: String, is_demo: bool, namespace: String, name: String) -> (), write = true => {
            crate::actions::delete_pod_now(&context_name, is_demo, &namespace, &name).await
        };

        // ---------- agent_ops (the client is rebuilt on the host from its context) ----------
        agent_client(context: String, streaming: bool) -> String, write = false => {
            Ok(crate::agent_ops::agent_client(&context, streaming).await?.default_namespace().to_string())
        };
        agent_discover(client: AgentClientWire, context: String, fresh: bool) -> Vec<Res>, write = false => {
            Ok(crate::agent_ops::discover(&agent(&client).await?, &context, fresh).await?.as_ref().clone())
        };
        agent_resolve_kind(client: AgentClientWire, context: String, input: String) -> Res, write = false => {
            crate::agent_ops::resolve_kind(&agent(&client).await?, &context, &input).await
        };
        agent_get(client: AgentClientWire, context: String, args: GetArgsWire) -> AgentOut, write = false => {
            let a = crate::agent_ops::GetArgs {
                kind: &args.kind,
                name: args.name.as_deref(),
                namespace: args.namespace.as_deref(),
                all_namespaces: args.all_namespaces,
                selector: args.selector.as_deref(),
                format: args.format,
                show_secrets: args.show_secrets,
            };
            crate::agent_ops::get(&agent(&client).await?, &context, &a).await
        };
        agent_describe(
            client: AgentClientWire, context: String, kind: String, name: String, namespace: Option<String>,
        ) -> AgentOut, write = false => {
            crate::agent_ops::describe(&agent(&client).await?, &context, &kind, &name, namespace.as_deref()).await
        };
        agent_events(
            client: AgentClientWire, context: String, namespace: Option<String>, all_namespaces: bool, for_object: Option<String>,
        ) -> AgentOut, write = false => {
            let c = agent(&client).await?;
            crate::agent_ops::events(&c, &context, namespace.as_deref(), all_namespaces, for_object.as_deref()).await
        };
        agent_logs(client: AgentClientWire, args: LogArgsWire) -> String, write = false => {
            let a = crate::agent_ops::LogArgs {
                pod: &args.pod,
                namespace: args.namespace.as_deref(),
                container: args.container.as_deref(),
                tail: args.tail,
                since_seconds: args.since_seconds,
                previous: args.previous,
                timestamps: args.timestamps,
            };
            crate::agent_ops::logs(&agent(&client).await?, &a).await
        };
        agent_apply(
            client: AgentClientWire, context: String, namespace: Option<String>, manifest: String, dry_run: bool,
        ) -> AgentOut, write = !dry_run => {
            crate::agent_ops::apply(&agent(&client).await?, &context, namespace.as_deref(), &manifest, dry_run).await
        };
        agent_delete(
            client: AgentClientWire, context: String, kind: String, name: String, namespace: Option<String>,
        ) -> AgentOut, write = true => {
            crate::agent_ops::delete(&agent(&client).await?, &context, &kind, &name, namespace.as_deref()).await
        };
        agent_scalable(client: AgentClientWire, context: String, kind: String) -> Res, write = false => {
            crate::agent_ops::scalable(&agent(&client).await?, &context, &kind).await
        };
        agent_restartable(client: AgentClientWire, context: String, kind: String) -> Res, write = false => {
            crate::agent_ops::restartable(&agent(&client).await?, &context, &kind).await
        };
        agent_scale(
            client: AgentClientWire, context: String, kind: String, name: String, namespace: Option<String>, replicas: i32,
        ) -> AgentOut, write = true => {
            crate::agent_ops::scale(&agent(&client).await?, &context, &kind, &name, namespace.as_deref(), replicas).await
        };
        agent_restart(
            client: AgentClientWire, context: String, kind: String, name: String, namespace: Option<String>,
        ) -> AgentOut, write = true => {
            crate::agent_ops::restart(&agent(&client).await?, &context, &kind, &name, namespace.as_deref()).await
        };

        // ---------- discovery ----------
        discover_api_kinds(context_name: String, is_demo: bool) -> (Vec<ApiKind>, Vec<String>), write = false => {
            crate::discovery::discover_api_kinds(&context_name, is_demo).await
        };
        list_api_objects(context_name: String, is_demo: bool, kind: ApiKind, namespace: Option<String>) -> ApiTable, write = false => {
            crate::discovery::list_api_objects(&context_name, is_demo, &kind, namespace.as_deref()).await
        };
        delete_api_object(
            context_name: String, is_demo: bool, kind: ApiKind, namespace: Option<String>, name: String,
        ) -> (), write = true => {
            crate::discovery::delete_api_object(&context_name, is_demo, &kind, namespace.as_deref(), &name).await
        };

        // ---------- helm_ops ----------
        helm_release_history(context: String, namespace: String, name: String) -> Vec<HelmRevision>, write = false => {
            crate::helm_ops::release_history(&context, &namespace, &name).await
        };
        helm_rollback(context: String, namespace: String, name: String, to_version: i64) -> Result<HelmOpOutcome, HelmErrWire>, write = true => {
            Ok(crate::helm_ops::rollback(&context, &namespace, &name, to_version).await.map_err(HelmErrWire::from))
        };
        helm_uninstall(context: String, namespace: String, name: String) -> Result<HelmOpOutcome, HelmErrWire>, write = true => {
            Ok(crate::helm_ops::uninstall(&context, &namespace, &name).await.map_err(HelmErrWire::from))
        };
        helm_rollback_with_helm(context: String, namespace: String, name: String, to_version: i64) -> HelmOpOutcome, write = true => {
            crate::helm_ops::rollback_with_helm(&context, &namespace, &name, to_version).await
        };
        helm_uninstall_with_helm(context: String, namespace: String, name: String) -> HelmOpOutcome, write = true => {
            crate::helm_ops::uninstall_with_helm(&context, &namespace, &name).await
        };

        // ---------- metrics ----------
        /// `source` is `pod_usage`'s `Option<Option<MetricsSource>>` split in two, since JSON
        /// can't tell `Some(None)` from `None`.
        pod_usage(
            context: String, is_demo: bool, namespace: String, pod: String, node: Option<String>, containers: Vec<String>,
            range: Range, source_known: bool, source: Option<MetricsSource>,
        ) -> (PodUsage, Option<MetricsSource>), write = false => {
            let source = source_known.then_some(source);
            crate::metrics::pod_usage(&context, is_demo, &namespace, &pod, node.as_deref(), &containers, range, source).await
        };

        // ---------- rbac ----------
        server_can_i(context_name: String, is_demo: bool, subject: Option<Subject>, q: AccessQuery) -> (bool, String), write = false => {
            crate::rbac::server_can_i(&context_name, is_demo, subject.as_ref(), &q).await
        };
    }
    streams {
        fetch_cluster_progressive(context_name: String, is_demo: bool) -> (), item = WireResult<ClusterSnapshot>, write = false, |tx| {
            crate::client::fetch_cluster_progressive(&context_name, is_demo, bridge(tx, WireResult::from)).await;
            Ok(())
        };
        /// The browser's refresh: the first stage, then (when `full`) the second, every row slim.
        fetch_cluster_web(context_name: String, is_demo: bool, full: bool) -> (), item = WireResult<ClusterSnapshot>, write = false, |tx| {
            let slim = move |r: anyhow::Result<ClusterSnapshot>| {
                WireResult::from(r.map(|mut s| {
                    crate::slim::slim_snapshot(&mut s);
                    s
                }))
            };
            crate::client::fetch_cluster_stages(&context_name, is_demo, full, bridge(tx, slim)).await;
            Ok(())
        };
        fetch_pod_logs_stream(
            context_name: String, is_demo: bool, namespace: String, pod_name: String, container: Option<String>,
            tail_lines: i64, timestamps: bool, previous: bool, follow: bool,
        ) -> (), item = String, write = false, |tx| {
            crate::client::fetch_pod_logs_stream(
                &context_name, is_demo, &namespace, &pod_name, container, tail_lines, timestamps, previous, follow, tx,
            )
            .await
        };
        stream_logs(context: String, scope: LogScope, opts: LogOptions) -> (), item = LogEvent, write = false, |tx| {
            crate::logs::stream_logs(&context, scope, opts, tx).await
        };
        drain_node(context_name: String, is_demo: bool, node: String, opts: DrainOptions) -> (), item = DrainEvent, write = true, |tx| {
            crate::actions::drain_node(context_name, is_demo, node, opts, tx).await;
            Ok(())
        };
        /// Runs a command in a container (no TTY): `(fd, bytes)` items, then the exit code.
        agent_exec(
            client: AgentClientWire, namespace: Option<String>, pod: String, container: Option<String>,
            command: Vec<String>, stdin: Option<Vec<u8>>,
        ) -> i32, item = (u8, Vec<u8>), write = true, |tx| {
            let c = agent(&client).await?;
            crate::agent_ops::exec(&c, namespace.as_deref(), &pod, container.as_deref(), command, stdin, tx).await
        };
    }
}
