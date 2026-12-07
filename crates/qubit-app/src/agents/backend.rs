//! The app's answer to the `qubit` command: every request is checked against the policy (and,
//! when it says Ask, against the owner in the approval modal), then run with the vault's hosts
//! and the kubeconfig, and logged. Nothing secret goes back over the socket.

use super::{Pending, Shared, UiEvent};
use crate::ssh::resolve::{self, Defaults, ItemIndex};
use qubit_agent::activity::{self, Entry, Verdict};
use qubit_agent::caller::AgentKind;
use qubit_agent::policy::{Access, Answer, Decision, Target};
use qubit_agent::proto::{self, Caller, ClientFrame, ErrorCode, Frame, KubeTarget, Op, Output, Request, WaitReason};
use qubit_agent::server::{Backend, BoxFuture, Session};
use qubit_kube::agent_ops::{self as ko, GetFormat};
use qubit_model::{DecryptedItem, Host, ItemId, VaultItem, VaultState};
use qubit_vault::QubitVault;
use serde_json::{Value, json};
use std::sync::Arc;
use web_time::{Duration, SystemTime};

/// How long a request waits for the owner to answer the approval prompt.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a request waits for the vault to be unlocked.
const UNLOCK_TIMEOUT: Duration = Duration::from_secs(180);

pub struct AppBackend {
    pub shared: Arc<Shared>,
}

/// Why a request stopped, and what the log says about it.
struct Stop {
    code: ErrorCode,
    message: String,
    verdict: Verdict,
}

impl Stop {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let verdict = match code {
            ErrorCode::Denied => Verdict::Denied,
            ErrorCode::Disabled => Verdict::Blocked,
            _ => Verdict::Failed,
        };
        Self { code, message: message.into(), verdict }
    }

    fn failed(e: anyhow::Error) -> Self {
        let code = if ko::is_not_found(&e) { ErrorCode::NotFound } else { ErrorCode::Failed };
        Self::new(code, format!("{e:#}"))
    }
}

/// What the activity log records for a request.
#[derive(Default)]
struct Log {
    target: String,
    detail: String,
    verdict: Option<Verdict>,
    outcome: Option<String>,
}

// The agents socket is desktop only (see `agents_start`), so the browser build never serves it.
#[cfg(not(target_family = "wasm"))]
impl Backend for AppBackend {
    fn handle(self: Arc<Self>, request: Request, session: Session) -> BoxFuture {
        Box::pin(async move {
            let mut log = Log::default();
            let caller = request.caller.clone();
            let verb = request.op.verb();
            let mut session = session;
            let result = self.run(request, &mut session, &mut log).await;
            match result {
                Ok(code) => {
                    if log.outcome.is_none() {
                        log.outcome = Some(format!("exit {code}"));
                    }
                    session.send(Frame::Exit { code });
                }
                Err(stop) => {
                    log.verdict = Some(log.verdict.filter(|v| !matches!(v, Verdict::Allowed)).unwrap_or(stop.verdict));
                    if matches!(stop.code, ErrorCode::Denied | ErrorCode::Disabled) {
                        log.verdict = Some(stop.verdict);
                    }
                    log.outcome = Some(stop.message.clone());
                    session.send(Frame::Error { code: stop.code, message: stop.message });
                }
            }
            let entry = Entry {
                at: activity::now_secs(),
                agent_id: caller.id.clone(),
                agent: caller.name.clone(),
                op: verb.to_string(),
                target: log.target,
                detail: log.detail,
                verdict: log.verdict.unwrap_or(Verdict::Allowed),
                outcome: log.outcome,
            };
            // `status` is how agents check in; logging every one would bury the requests.
            if verb != "status" {
                let _ = activity::append(&self.shared.data_dir, &entry);
                let _ = self.shared.ui.unbounded_send(UiEvent::Logged);
            }
        })
    }
}

fn out(s: &Session, data: Value, text: String) {
    s.send(Frame::Result { data, text: Some(text) });
}

impl AppBackend {
    async fn run(&self, req: Request, s: &mut Session, log: &mut Log) -> Result<i32, Stop> {
        let caller = req.caller;
        if !matches!(req.op, Op::Status) && !self.shared.policy.lock().unwrap().enabled {
            return Err(Stop::new(ErrorCode::Disabled, "Agent access is turned off in Qubit (Agents → Access)."));
        }
        match req.op {
            Op::Status => self.status(&caller, s).await,
            Op::SshHosts => self.ssh_hosts(s).await,
            Op::SshRun { host, command, stdin_b64 } => self.ssh_run(&caller, s, log, &host, command, stdin_b64).await,
            Op::SshPut { host, remote_path, size } => self.ssh_put(&caller, s, log, &host, &remote_path, size).await,
            Op::SshGet { host, remote_path } => self.ssh_get(&caller, s, log, &host, &remote_path).await,
            Op::KubeContexts => self.kube_contexts(s),
            op => self.kube(&caller, s, log, op).await,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Gates: the vault, the policy, the owner
    // -----------------------------------------------------------------------------------------

    /// The open vault, waiting (and asking the app to show its unlock screen) when it's locked.
    async fn unlocked(&self, s: &Session) -> Result<QubitVault, Stop> {
        let vault = self
            .shared
            .vault
            .clone()
            .ok_or_else(|| Stop::new(ErrorCode::Unavailable, "Qubit's vault couldn't be opened."))?;
        match vault.state() {
            VaultState::Unlocked(_) => return Ok(vault),
            VaultState::NoAccount => {
                return Err(Stop::new(ErrorCode::Unavailable, "Qubit has no vault yet. Set one up in the app first."));
            }
            VaultState::Locked { .. } => {}
        }
        s.send(Frame::Wait { reason: WaitReason::Unlock, message: "Qubit is locked. Unlock it in the app to continue…".into() });
        let _ = self.shared.ui.unbounded_send(UiEvent::NeedsUnlock);
        let mut changes = vault.changes();
        let deadline = tokio::time::sleep(UNLOCK_TIMEOUT);
        tokio::pin!(deadline);
        let gone = s.gone();
        tokio::pin!(gone);
        loop {
            if matches!(vault.state(), VaultState::Unlocked(_)) {
                return Ok(vault);
            }
            tokio::select! {
                r = changes.changed() => if r.is_err() { break },
                _ = &mut deadline => break,
                _ = &mut gone => break,
            }
        }
        Err(Stop::new(ErrorCode::Locked, "Qubit is still locked. Unlock it in the app, then run the command again."))
    }

    /// The policy's answer, asking the owner when it says Ask.
    #[allow(clippy::too_many_arguments)]
    async fn authorize(
        &self,
        caller: &Caller,
        s: &Session,
        target: Target,
        title: String,
        detail: String,
        target_line: String,
        log: &mut Log,
    ) -> Result<(), Stop> {
        let now = SystemTime::now();
        let (decision, level) = {
            let policy = self.shared.policy.lock().unwrap();
            let grants = self.shared.grants.lock().unwrap();
            (policy.decide(&caller.id, &target, &grants, now), policy.level(&target))
        };
        match decision {
            Decision::Allow => {
                log.verdict = Some(if level == Access::Ask { Verdict::ApprovedForHour } else { Verdict::Allowed });
                Ok(())
            }
            Decision::Deny(msg) => {
                log.verdict = Some(Verdict::Blocked);
                Err(Stop::new(ErrorCode::Disabled, msg))
            }
            Decision::Ask => {
                s.send(Frame::Wait {
                    reason: WaitReason::Approval,
                    message: "Waiting for approval in Qubit…".into(),
                });
                let (tx, rx) = futures::channel::oneshot::channel();
                let id = self.shared.next_id();
                let pending = Pending {
                    id,
                    caller: caller.clone(),
                    kind: AgentKind::from_id(&caller.id),
                    title,
                    detail,
                    target: target_line,
                    kube: matches!(target, Target::Kube { .. }),
                    write: matches!(target, Target::Kube { write: true, .. }),
                    reply: Some(tx),
                };
                if self.shared.ui.unbounded_send(UiEvent::Approve(pending)).is_err() {
                    return Err(Stop::new(ErrorCode::Unavailable, "Qubit's window isn't open to ask."));
                }
                let gone = s.gone();
                tokio::pin!(gone);
                let answer = tokio::select! {
                    a = rx => a.unwrap_or(Answer::Deny),
                    _ = tokio::time::sleep(APPROVAL_TIMEOUT) => {
                        let _ = self.shared.ui.unbounded_send(UiEvent::Withdraw(id));
                        log.verdict = Some(Verdict::Denied);
                        return Err(Stop::new(ErrorCode::Denied, "Nobody answered in Qubit within 5 minutes."));
                    }
                    _ = &mut gone => {
                        let _ = self.shared.ui.unbounded_send(UiEvent::Withdraw(id));
                        log.verdict = Some(Verdict::Denied);
                        return Err(Stop::new(ErrorCode::Denied, "Cancelled before anyone answered."));
                    }
                };
                match answer {
                    Answer::Once => {
                        log.verdict = Some(Verdict::Approved);
                        Ok(())
                    }
                    Answer::ForAnHour => {
                        self.shared.grants.lock().unwrap().grant(&caller.id, &target, SystemTime::now());
                        log.verdict = Some(Verdict::ApprovedForHour);
                        Ok(())
                    }
                    Answer::Deny => {
                        log.verdict = Some(Verdict::Denied);
                        Err(Stop::new(ErrorCode::Denied, "Denied in Qubit."))
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // status
    // -----------------------------------------------------------------------------------------

    async fn status(&self, caller: &Caller, s: &Session) -> Result<i32, Stop> {
        let vault = match self.shared.vault.as_ref().map(|v| v.state()) {
            Some(VaultState::Unlocked(_)) => "unlocked",
            Some(VaultState::Locked { .. }) => "locked",
            Some(VaultState::NoAccount) => "no account",
            None => "unavailable",
        };
        let hosts = match self.shared.vault.as_ref() {
            Some(v) if vault == "unlocked" => v.items().iter().filter(|i| matches!(i.item, VaultItem::Host(_))).count(),
            _ => 0,
        };
        let contexts = ko::agent_contexts();
        let current = contexts.iter().find(|c| c.current).map(|c| c.name.clone());
        let enabled = self.shared.policy.lock().unwrap().enabled;
        let data = json!({
            "app": "running",
            "version": env!("CARGO_PKG_VERSION"),
            "vault": vault,
            "agent_access": if enabled { "on" } else { "off" },
            "caller": {"id": caller.id, "name": caller.name},
            "hosts": hosts,
            "contexts": contexts.len(),
            "current_context": current,
        });
        let text = format!(
            "Qubit {}\nVault          {vault}\nAgent access   {}\nYou are        {}\nHosts          {}\nContexts       {}{}\n",
            env!("CARGO_PKG_VERSION"),
            if enabled { "on" } else { "off" },
            caller.name,
            if vault == "unlocked" { hosts.to_string() } else { "unlock the vault to see them".into() },
            contexts.len(),
            current.map(|c| format!(" (current: {c})")).unwrap_or_default(),
        );
        out(s, data, text);
        Ok(0)
    }

    // -----------------------------------------------------------------------------------------
    // SSH
    // -----------------------------------------------------------------------------------------

    fn hosts(items: &[DecryptedItem]) -> Vec<(ItemId, &Host)> {
        items
            .iter()
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => Some((i.id, h)),
                _ => None,
            })
            .collect()
    }

    /// A host by label, then address, then id.
    fn find_host(items: &[DecryptedItem], name: &str) -> Result<(ItemId, Host), Stop> {
        let hosts = Self::hosts(items);
        let q = name.trim();
        let by = |f: &dyn Fn(&Host, ItemId) -> bool| -> Vec<(ItemId, Host)> {
            hosts.iter().filter(|(id, h)| f(h, *id)).map(|(id, h)| (*id, (*h).clone())).collect()
        };
        for matches in [
            by(&|h, _| resolve::display_name(h) == q),
            by(&|h, _| resolve::display_name(h).eq_ignore_ascii_case(q)),
            by(&|h, _| h.address.eq_ignore_ascii_case(q)),
            by(&|_, id| id.to_string() == q),
        ] {
            match matches.len() {
                0 => continue,
                1 => return Ok(matches.into_iter().next().unwrap()),
                _ => {
                    return Err(Stop::new(
                        ErrorCode::Usage,
                        format!("`{q}` names {} hosts; use the host's id from `qubit ssh hosts --json`", matches.len()),
                    ));
                }
            }
        }
        Err(Stop::new(ErrorCode::NotFound, format!("no host `{q}` in the vault. `qubit ssh hosts` lists them.")))
    }

    async fn ssh_hosts(&self, s: &Session) -> Result<i32, Stop> {
        let vault = self.unlocked(s).await?;
        let items = vault.items();
        let vaults = vault.vaults();
        let ix = ItemIndex::new(&items, &vaults);
        let policy = self.shared.policy.lock().unwrap().clone();
        let mut rows = Vec::new();
        let mut hosts = Self::hosts(&items);
        hosts.sort_by_key(|(_, h)| resolve::display_name(h).to_ascii_lowercase());
        for (id, h) in &hosts {
            let resolved = resolve::resolve(*id, &ix, &Defaults { cols: 80, rows: 24, fallback_org: None }).ok();
            let user = resolved.as_ref().map(|r| r.config.username.clone()).unwrap_or_else(|| h.username.clone());
            let jump = resolved.as_ref().and_then(|r| r.config.jump.as_ref().map(|j| j.host.clone()));
            let access = policy.host(&id.to_string());
            rows.push(json!({
                "id": id.to_string(),
                "name": resolve::display_name(h),
                "address": h.address,
                "port": h.effective_port(),
                "user": user,
                "jump": jump,
                "tags": h.tags,
                "access": access.label().to_ascii_lowercase(),
            }));
        }
        let table: Vec<Vec<String>> = rows
            .iter()
            .map(|r| {
                let st = |k: &str| r[k].as_str().unwrap_or("").to_string();
                let port = r["port"].as_u64().unwrap_or(22);
                vec![
                    st("name"),
                    format!("{}@{}{}", st("user"), st("address"), if port == 22 { String::new() } else { format!(":{port}") }),
                    r["jump"].as_str().map(|j| format!("via {j}")).unwrap_or_default(),
                    st("access"),
                ]
            })
            .collect();
        let text = if rows.is_empty() {
            "No hosts in the vault yet.\n".to_string()
        } else {
            ko::render_table(&["NAME", "TARGET", "JUMP", "ACCESS"].map(String::from), &table)
        };
        out(s, Value::Array(rows), text);
        Ok(0)
    }

    /// The host's dialable config, with org certificates issued.
    async fn ssh_config(&self, vault: &QubitVault, id: ItemId) -> Result<qubit_ssh::SshConfig, Stop> {
        let items = vault.items();
        let vaults = vault.vaults();
        let needs_org = items.iter().any(|i| matches!(&i.item, VaultItem::Host(h) if h.use_org_certificate));
        let fallback_org = if needs_org {
            let v = vault.clone();
            tokio::task::spawn_blocking(move || tokio::runtime::Handle::current().block_on(v.orgs()))
                .await
                .ok()
                .and_then(|r| r.ok())
                .and_then(|orgs| orgs.first().map(|o| o.id))
        } else {
            None
        };
        let ix = ItemIndex::new(&items, &vaults);
        let mut r = resolve::resolve(id, &ix, &Defaults { cols: 80, rows: 24, fallback_org })
            .map_err(|e| Stop::new(ErrorCode::Failed, format!("{e:#}")))?;
        r.config.startup_command = None;
        for c in r.certs.clone() {
            let v = vault.clone();
            let cert = tokio::task::spawn_blocking(move || {
                tokio::runtime::Handle::current().block_on(v.request_certificate(c.org_id, &c.public_key, &c.principal, &c.host))
            })
            .await
            .map_err(|e| Stop::new(ErrorCode::Failed, e.to_string()))?
            .map_err(|e| Stop::new(ErrorCode::Failed, format!("certificate: {e:#}")))?;
            resolve::attach_certificate(&mut r.config, c.depth, cert.certificate);
        }
        Ok(r.config)
    }

    fn host_line(h: &Host, config: Option<&qubit_ssh::SshConfig>) -> String {
        let user = config.map(|c| c.username.clone()).unwrap_or_else(|| h.username.clone());
        let port = if h.effective_port() == 22 { String::new() } else { format!(":{}", h.effective_port()) };
        let via = config.and_then(|c| c.jump.as_ref()).map(|j| format!(" via {}", j.host)).unwrap_or_default();
        format!("{user}@{}{port}{via}", h.address)
    }

    async fn ssh_run(
        &self,
        caller: &Caller,
        s: &Session,
        log: &mut Log,
        host: &str,
        command: String,
        stdin_b64: Option<String>,
    ) -> Result<i32, Stop> {
        log.target = host.to_string();
        log.detail = command.clone();
        let vault = self.unlocked(s).await?;
        let (id, h) = Self::find_host(&vault.items(), host)?;
        let name = resolve::display_name(&h);
        log.target = name.clone();
        let stdin = match stdin_b64 {
            Some(b) => Some(proto::unb64(&b).map_err(|e| Stop::new(ErrorCode::Usage, format!("stdin: {e}")))?),
            None => None,
        };
        let line = Self::host_line(&h, None);
        self.authorize(caller, s, Target::Host(id.to_string()), format!("Run on {name}?"), command.clone(), line, log)
            .await?;
        let config = self.ssh_config(&vault, id).await?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(qubit_ssh::exec(config, command, stdin, tx));
        let gone = s.gone();
        tokio::pin!(gone);
        loop {
            tokio::select! {
                chunk = rx.recv() => match chunk {
                    Some(qubit_ssh::ExecOutput::Stdout(b)) => { s.send(Frame::out(1, &b)); }
                    Some(qubit_ssh::ExecOutput::Stderr(b)) => { s.send(Frame::out(2, &b)); }
                    None => break,
                },
                _ = &mut gone => {
                    task.abort();
                    return Err(Stop::new(ErrorCode::Failed, "cancelled"));
                }
            }
        }
        match task.await {
            Ok(Ok(code)) => Ok(code.map(|c| c as i32).unwrap_or(255)),
            Ok(Err(e)) => Err(Stop::new(ErrorCode::Failed, format!("{e:#}"))),
            Err(e) => Err(Stop::new(ErrorCode::Failed, e.to_string())),
        }
    }

    fn temp_file(&self) -> std::path::PathBuf {
        let dir = self.shared.data_dir.join("tmp");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(format!("agent-{}-{}", crate::platform::process_id(), self.shared.next_id()))
    }

    async fn ssh_put(&self, caller: &Caller, s: &mut Session, log: &mut Log, host: &str, remote: &str, size: u64) -> Result<i32, Stop> {
        log.target = host.to_string();
        log.detail = format!("upload {} to {remote}", crate::ssh::widgets::bytes(size));
        let vault = self.unlocked(s).await?;
        let (id, h) = Self::find_host(&vault.items(), host)?;
        let name = resolve::display_name(&h);
        log.target = name.clone();
        self.authorize(
            caller,
            s,
            Target::Host(id.to_string()),
            format!("Upload to {name}?"),
            format!("{} → {remote}", crate::ssh::widgets::bytes(size)),
            Self::host_line(&h, None),
            log,
        )
        .await?;
        let config = self.ssh_config(&vault, id).await?;
        let sftp = qubit_ssh::connect_sftp(config).await.map_err(|e| Stop::new(ErrorCode::Failed, format!("{e:#}")))?;
        let tmp = self.temp_file();
        let result = async {
            let mut file = std::fs::OpenOptions::new();
            file.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                file.mode(0o600);
            }
            let mut f = file.open(&tmp).map_err(|e| Stop::new(ErrorCode::Failed, e.to_string()))?;
            s.send(Frame::Ready);
            let mut got: u64 = 0;
            loop {
                match s.recv().await {
                    Some(ClientFrame::Data { b64 }) => {
                        let bytes = proto::unb64(&b64).map_err(|e| Stop::new(ErrorCode::Usage, e.to_string()))?;
                        got += bytes.len() as u64;
                        use std::io::Write;
                        f.write_all(&bytes).map_err(|e| Stop::new(ErrorCode::Failed, e.to_string()))?;
                    }
                    Some(ClientFrame::Eof) => break,
                    None => return Err(Stop::new(ErrorCode::Failed, "cancelled during the upload")),
                }
            }
            drop(f);
            let (ptx, _prx) = tokio::sync::mpsc::unbounded_channel();
            sftp.upload(&tmp, remote, ptx).await.map_err(|e| Stop::new(ErrorCode::Failed, format!("{e:#}")))?;
            Ok(got)
        }
        .await;
        let _ = std::fs::remove_file(&tmp);
        let got = result?;
        log.outcome = Some(format!("uploaded {}", crate::ssh::widgets::bytes(got)));
        out(
            s,
            json!({"host": name, "path": remote, "bytes": got}),
            format!("Uploaded {} to {name}:{remote}", crate::ssh::widgets::bytes(got)),
        );
        Ok(0)
    }

    async fn ssh_get(&self, caller: &Caller, s: &Session, log: &mut Log, host: &str, remote: &str) -> Result<i32, Stop> {
        log.target = host.to_string();
        log.detail = format!("download {remote}");
        let vault = self.unlocked(s).await?;
        let (id, h) = Self::find_host(&vault.items(), host)?;
        let name = resolve::display_name(&h);
        log.target = name.clone();
        self.authorize(
            caller,
            s,
            Target::Host(id.to_string()),
            format!("Download from {name}?"),
            remote.to_string(),
            Self::host_line(&h, None),
            log,
        )
        .await?;
        let config = self.ssh_config(&vault, id).await?;
        let sftp = qubit_ssh::connect_sftp(config).await.map_err(|e| Stop::new(ErrorCode::Failed, format!("{e:#}")))?;
        let tmp = self.temp_file();
        let result = async {
            let (ptx, _prx) = tokio::sync::mpsc::unbounded_channel();
            sftp.download(remote, &tmp, ptx).await.map_err(|e| Stop::new(ErrorCode::Failed, format!("{e:#}")))?;
            let mut f = std::fs::File::open(&tmp).map_err(|e| Stop::new(ErrorCode::Failed, e.to_string()))?;
            let mut buf = vec![0u8; proto::CHUNK];
            let mut sent: u64 = 0;
            loop {
                use std::io::Read;
                let n = f.read(&mut buf).map_err(|e| Stop::new(ErrorCode::Failed, e.to_string()))?;
                if n == 0 {
                    break;
                }
                sent += n as u64;
                if !s.send(Frame::Data { b64: proto::b64(&buf[..n]) }) {
                    return Err(Stop::new(ErrorCode::Failed, "cancelled"));
                }
            }
            Ok(sent)
        }
        .await;
        let _ = std::fs::remove_file(&tmp);
        let sent = result?;
        log.outcome = Some(format!("downloaded {}", crate::ssh::widgets::bytes(sent)));
        Ok(0)
    }

    // -----------------------------------------------------------------------------------------
    // Kubernetes
    // -----------------------------------------------------------------------------------------

    fn kube_contexts(&self, s: &Session) -> Result<i32, Stop> {
        let policy = self.shared.policy.lock().unwrap().clone();
        let contexts = ko::agent_contexts();
        let rows: Vec<Value> = contexts
            .iter()
            .map(|c| {
                let a = policy.context(&c.name);
                json!({
                    "name": c.name,
                    "current": c.current,
                    "cluster": c.cluster,
                    "server": c.server,
                    "namespace": c.namespace,
                    "read": a.read.label().to_ascii_lowercase(),
                    "write": a.write.label().to_ascii_lowercase(),
                })
            })
            .collect();
        let table: Vec<Vec<String>> = contexts
            .iter()
            .map(|c| {
                let a = policy.context(&c.name);
                vec![
                    if c.current { "*".into() } else { String::new() },
                    c.name.clone(),
                    c.namespace.clone().unwrap_or_else(|| "default".into()),
                    a.read.label().to_ascii_lowercase(),
                    a.write.label().to_ascii_lowercase(),
                ]
            })
            .collect();
        let text = if rows.is_empty() {
            "No contexts in the kubeconfig.\n".into()
        } else {
            ko::render_table(&["CURRENT", "NAME", "NAMESPACE", "READ", "WRITE"].map(String::from), &table)
        };
        out(s, Value::Array(rows), text);
        Ok(0)
    }

    async fn kube(&self, caller: &Caller, s: &Session, log: &mut Log, op: Op) -> Result<i32, Stop> {
        let target = match &op {
            Op::KubeGet { target, .. }
            | Op::KubeDescribe { target, .. }
            | Op::KubeLogs { target, .. }
            | Op::KubeExec { target, .. }
            | Op::KubeEvents { target, .. }
            | Op::KubeApply { target, .. }
            | Op::KubeDelete { target, .. }
            | Op::KubeScale { target, .. }
            | Op::KubeRestart { target, .. } => target.clone(),
            _ => KubeTarget::default(),
        };
        let context = ko::resolve_context(target.context.as_deref()).map_err(Stop::failed)?;
        log.target = context.clone();
        let streaming = matches!(op, Op::KubeExec { .. } | Op::KubeLogs { .. });
        let client = ko::agent_client(&context, streaming).await.map_err(Stop::failed)?;
        let ns = ko::namespace_for(&client, target.namespace.as_deref());
        let nsq = target.namespace.as_deref();
        // A kind the server doesn't serve fails here, before anyone is asked; a cluster-scoped one
        // (nodes, namespaces) shows no namespace.
        let kind = match &op {
            Op::KubeGet { kind, .. }
            | Op::KubeDescribe { kind, .. }
            | Op::KubeDelete { kind, .. }
            | Op::KubeScale { kind, .. }
            | Op::KubeRestart { kind, .. } => Some(kind.clone()),
            _ => None,
        };
        let cluster_scoped = match kind {
            Some(k) => !ko::resolve_kind(&client, &context, &k).await.map_err(Stop::failed)?.namespaced,
            None => false,
        };
        let where_ = |all: bool| match (cluster_scoped, all) {
            (true, _) => context.clone(),
            (false, true) => format!("{context} · all namespaces"),
            (false, false) => format!("{context} · {ns}"),
        };
        let ns_flag = if cluster_scoped { String::new() } else { format!(" -n {ns}") };

        // What the request is, as the log and the prompt show it, and whether it writes.
        let (write, title, detail, target_line) = match &op {
            Op::KubeGet { kind, name, all_namespaces, selector, output, show_secrets, .. } => {
                let mut d = format!("kube get {kind}{}", name.as_ref().map(|n| format!(" {n}")).unwrap_or_default());
                if *all_namespaces { d.push_str(" -A") } else { d.push_str(&ns_flag) }
                if let Some(sel) = selector { d.push_str(&format!(" -l {sel}")); }
                if *output != Output::Table { d.push_str(&format!(" -o {}", format!("{output:?}").to_lowercase())); }
                if *show_secrets { d.push_str(" --show-secrets"); }
                (*show_secrets, "Reveal secret values?".to_string(), d, where_(*all_namespaces))
            }
            Op::KubeDescribe { kind, name, .. } => (false, String::new(), format!("kube describe {kind} {name}{ns_flag}"), where_(false)),
            Op::KubeLogs { pod, container, .. } => (
                false,
                String::new(),
                format!("kube logs {pod}{}{ns_flag}", container.as_ref().map(|c| format!(" -c {c}")).unwrap_or_default()),
                where_(false),
            ),
            Op::KubeEvents { all_namespaces, for_object, .. } => (
                false,
                String::new(),
                format!("kube events{}{}", if *all_namespaces { " -A".to_string() } else { ns_flag.clone() }, for_object.as_ref().map(|o| format!(" --for {o}")).unwrap_or_default()),
                where_(*all_namespaces),
            ),
            Op::KubeExec { pod, command, container, .. } => (
                true,
                format!("Run in {pod}?"),
                command.join(" "),
                format!("{}{}", where_(false), container.as_ref().map(|c| format!(" · {c}")).unwrap_or_default()),
            ),
            Op::KubeApply { manifest, dry_run, .. } => {
                let objs = ko::describe_manifest(manifest);
                let summary = if objs.is_empty() { "an invalid manifest".to_string() } else { objs.join("\n") };
                (
                    !*dry_run,
                    format!("Apply to {context}?"),
                    if *dry_run { format!("{summary}\n(server dry run)") } else { summary },
                    where_(false),
                )
            }
            Op::KubeDelete { kind, name, .. } => (true, format!("Delete {kind}/{name}?"), format!("kube delete {kind} {name}{ns_flag}"), where_(false)),
            Op::KubeScale { kind, name, replicas, .. } => (
                true,
                format!("Scale {kind}/{name} to {replicas}?"),
                format!("kube scale {kind} {name} --replicas {replicas}{ns_flag}"),
                where_(false),
            ),
            Op::KubeRestart { kind, name, .. } => (true, format!("Restart {kind}/{name}?"), format!("kube restart {kind} {name}{ns_flag}"), where_(false)),
            _ => (false, String::new(), String::new(), String::new()),
        };
        log.target = target_line.clone();
        log.detail = detail.clone();
        if write && super::read_only(Some(&context)) {
            log.verdict = Some(Verdict::Blocked);
            return Err(Stop::new(ErrorCode::Disabled, "Qubit is in read-only mode, so agents can't change clusters."));
        }
        // Requests that can't work fail before anyone is asked about them.
        match &op {
            Op::KubeScale { kind, .. } => {
                ko::scalable(&client, &context, kind).await.map_err(Stop::failed)?;
            }
            Op::KubeRestart { kind, .. } => {
                ko::restartable(&client, &context, kind).await.map_err(Stop::failed)?;
            }
            Op::KubeApply { manifest, .. } => match ko::manifest_objects(manifest) {
                Ok(objects) if objects.is_empty() => return Err(Stop::new(ErrorCode::Usage, "the manifest has no objects")),
                Err(e) => return Err(Stop::new(ErrorCode::Usage, format!("{e:#}"))),
                Ok(_) => {}
            },
            _ => {}
        }
        let title = if title.is_empty() { format!("Read {context}?") } else { title };
        self.authorize(caller, s, Target::Kube { context: context.clone(), write }, title, detail, target_line, log)
            .await?;

        let res = match op {
            Op::KubeGet { kind, name, all_namespaces, selector, output, show_secrets, .. } => {
                let format = match output {
                    Output::Table => GetFormat::Table,
                    Output::Wide => GetFormat::Wide,
                    Output::Json => GetFormat::Json,
                    Output::Yaml => GetFormat::Yaml,
                    Output::Name => GetFormat::Name,
                };
                ko::get(&client, &context, &ko::GetArgs {
                    kind: &kind,
                    name: name.as_deref(),
                    namespace: nsq,
                    all_namespaces,
                    selector: selector.as_deref(),
                    format,
                    show_secrets,
                })
                .await
            }
            Op::KubeDescribe { kind, name, .. } => ko::describe(&client, &context, &kind, &name, nsq).await,
            Op::KubeEvents { all_namespaces, for_object, .. } => {
                ko::events(&client, &context, nsq, all_namespaces, for_object.as_deref()).await
            }
            Op::KubeLogs { pod, container, tail, since_seconds, previous, timestamps, .. } => {
                let text = ko::logs(&client, &ko::LogArgs {
                    pod: &pod,
                    namespace: nsq,
                    container: container.as_deref(),
                    tail,
                    since_seconds,
                    previous,
                    timestamps,
                })
                .await
                .map_err(Stop::failed)?;
                for chunk in text.as_bytes().chunks(proto::CHUNK) {
                    if !s.send(Frame::out(1, chunk)) {
                        break;
                    }
                }
                return Ok(0);
            }
            Op::KubeExec { pod, container, command, stdin_b64, .. } => {
                let stdin = match stdin_b64 {
                    Some(b) => Some(proto::unb64(&b).map_err(|e| Stop::new(ErrorCode::Usage, format!("stdin: {e}")))?),
                    None => None,
                };
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u8, Vec<u8>)>();
                let client2 = client.clone();
                let ns2 = target.namespace.clone();
                let task = crate::workspace::tokio_rt().spawn(async move {
                    ko::exec(&client2, ns2.as_deref(), &pod, container.as_deref(), command, stdin, tx).await
                });
                let gone = s.gone();
                tokio::pin!(gone);
                loop {
                    tokio::select! {
                        chunk = rx.recv() => match chunk {
                            Some((fd, b)) => { s.send(Frame::out(fd, &b)); }
                            None => break,
                        },
                        _ = &mut gone => {
                            task.abort();
                            return Err(Stop::new(ErrorCode::Failed, "cancelled"));
                        }
                    }
                }
                return match task.await {
                    Ok(Ok(code)) => Ok(code),
                    Ok(Err(e)) => Err(Stop::failed(e)),
                    Err(e) => Err(Stop::new(ErrorCode::Failed, e.to_string())),
                };
            }
            Op::KubeApply { manifest, dry_run, .. } => ko::apply(&client, &context, nsq, &manifest, dry_run).await,
            Op::KubeDelete { kind, name, .. } => ko::delete(&client, &context, &kind, &name, nsq).await,
            Op::KubeScale { kind, name, replicas, .. } => ko::scale(&client, &context, &kind, &name, nsq, replicas).await,
            Op::KubeRestart { kind, name, .. } => ko::restart(&client, &context, &kind, &name, nsq).await,
            _ => return Err(Stop::new(ErrorCode::Usage, "not a Kubernetes request")),
        };
        let r = res.map_err(Stop::failed)?;
        out(s, r.data, r.text);
        Ok(0)
    }
}
