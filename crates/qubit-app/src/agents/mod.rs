//! Agents: the `qubit` command's way into the app. A Unix socket in the vault's data folder takes
//! requests from Claude Code, Codex, Muse or a terminal; the policy and the owner (in an approval
//! prompt over either mode) decide; the app runs them with its own keys and kubeconfig.
//!
//! Everything the root workspace holds for this lives in [`AgentsUi`], one field on `Workspace`.
//! The welcome tour uses [`detected`] and [`install_all`].

pub mod backend;
pub(crate) mod view;

use crate::workspace::{Workspace, tokio_rt};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{Context, FocusHandle, Window};
use qubit_agent::activity::{self, Entry};
use qubit_agent::caller::AgentKind;
use qubit_agent::cli_link::{self, CommandLineTool, InstallResult, LinkState, SystemLinks};
use qubit_agent::policy::{Access, Answer, Grants, KubeAccess, Policy};
use qubit_agent::proto::{self, Caller};
use qubit_agent::skills::{self, Outcome, State};
use qubit_vault::QubitVault;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------------------------
// What the socket side and the window share
// ---------------------------------------------------------------------------------------------

pub struct Shared {
    pub data_dir: PathBuf,
    pub policy: Mutex<Policy>,
    pub grants: Mutex<Grants>,
    pub vault: Option<QubitVault>,
    pub ui: mpsc::UnboundedSender<UiEvent>,
    next_id: AtomicU64,
}

impl Shared {
    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// What the socket side tells the window.
pub enum UiEvent {
    /// Ask the owner.
    Approve(Pending),
    /// The command went away or timed out before the owner answered.
    Withdraw(u64),
    /// A request is waiting for the vault: show the unlock screen.
    NeedsUnlock,
    /// The activity log grew.
    Logged,
}

/// A request waiting in the approval prompt.
pub struct Pending {
    pub id: u64,
    pub caller: Caller,
    pub kind: Option<AgentKind>,
    /// "Run on web-1?"
    pub title: String,
    /// The exact command or the objects a manifest holds.
    pub detail: String,
    /// "deploy@10.0.0.4 via bastion", "kind-dev · default".
    pub target: String,
    /// A Kubernetes request (else SSH).
    pub kube: bool,
    pub write: bool,
    pub reply: Option<oneshot::Sender<Answer>>,
}

// ---------------------------------------------------------------------------------------------
// Setup: the command line link and the agents' skills
// ---------------------------------------------------------------------------------------------

/// A coding agent on this Mac, as the welcome tour and the Agents page show it.
#[derive(Clone, Debug)]
pub struct AgentInfo {
    pub kind: AgentKind,
    pub name: &'static str,
    /// Where the agent's command is, `None` when it isn't installed.
    pub executable: Option<PathBuf>,
    /// Whether it has Qubit's skill (`None` when the agent isn't installed or couldn't be asked).
    pub state: Option<State>,
}

/// What [`install_all`] did.
#[derive(Clone, Debug)]
pub struct InstallReport {
    /// The `/usr/local/bin/qubit` link, when it was asked for.
    pub cli: Option<InstallResult>,
    /// One row per installed agent.
    pub agents: Vec<(AgentInfo, Outcome)>,
}

/// The `agents` folder this copy of Qubit ships (skills and the Claude Code marketplace).
pub fn resources() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("QUBIT_AGENT_RESOURCES").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    if let Some(bundle) = cli_link::bundle_of(&exe) {
        let r = cli_link::resources_in(&bundle).join("agents");
        if r.is_dir() {
            return Some(r);
        }
    }
    // A development build runs from target/: use the repository's copy.
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Packaging/agents");
    (cfg!(debug_assertions) && dev.is_dir()).then(|| dev.canonicalize().unwrap_or(dev))
}

/// The bundled `qubit` command and where its link goes (`QUBIT_CLI_COMMAND` / `QUBIT_CLI_LINK`
/// stand in for a development build and for tests).
fn cli_paths() -> (Option<PathBuf>, PathBuf) {
    let link = std::env::var_os("QUBIT_CLI_LINK")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(cli_link::standard_link);
    if let Some(c) = std::env::var_os("QUBIT_CLI_COMMAND").filter(|p| !p.is_empty()) {
        return (Some(PathBuf::from(c)), link);
    }
    let command = std::env::current_exe()
        .ok()
        .and_then(|e| cli_link::bundle_of(&e))
        .filter(|b| cli_link::location_problem(b).is_none())
        .map(|b| cli_link::command_in(&b))
        .filter(|c| c.exists());
    (command, link)
}

pub fn cli_state() -> LinkState {
    let (command, link) = cli_paths();
    CommandLineTool::with_command(&SystemLinks, command, link).state()
}

fn install_cli() -> InstallResult {
    let (command, link) = cli_paths();
    CommandLineTool::with_command(&SystemLinks, command, link).install()
}

fn remove_cli() -> anyhow::Result<()> {
    let (command, link) = cli_paths();
    match command {
        Some(c) => cli_link::remove(&SystemLinks, &link, &c),
        None => Ok(()),
    }
}

fn surroundings(path: String) -> Option<skills::Surroundings> {
    let mut env: HashMap<String, String> = crate::platform::env_vars();
    let home = PathBuf::from(env.get("HOME").cloned().unwrap_or_default());
    env.insert("PATH".into(), path);
    Some(skills::Surroundings {
        resources: resources()?,
        env,
        home,
        records: skills::Records::in_data_dir(&QubitVault::default_data_dir()),
    })
}

/// Every agent Qubit knows, found on the login shell's PATH, with whether it has the skill.
/// Blocking (it runs the login shell and asks Claude Code): call it off the UI thread.
pub fn detected() -> Vec<AgentInfo> {
    let env: HashMap<String, String> = crate::platform::env_vars();
    let (path, found) = skills::detect(&env);
    let s = surroundings(path);
    found
        .into_iter()
        .map(|(kind, executable)| {
            let state = match (&executable, &s) {
                (Some(exe), Some(s)) => skills::plan_state(&skills::plan(kind, exe, s)).ok(),
                _ => None,
            };
            AgentInfo { kind, name: kind.name(), executable, state }
        })
        .collect()
}

/// Installs (or updates) the skill in every agent found, and the command line link when `cli`.
/// Runs on its own thread, so any executor can await it.
pub async fn install_all(cli: bool) -> InstallReport {
    let (tx, rx) = oneshot::channel();
    crate::platform::spawn_thread(move || {
        let cli = cli.then(install_cli);
        let env: HashMap<String, String> = crate::platform::env_vars();
        let (path, found) = skills::detect(&env);
        let s = surroundings(path);
        let mut agents = Vec::new();
        for (kind, executable) in found {
            let Some(exe) = executable.clone() else { continue };
            let outcome = match &s {
                Some(s) => skills::reconcile_plan(&skills::plan(kind, &exe, s), true),
                None => Outcome::Failed("this copy of Qubit has no skill to install".into()),
            };
            let state = s.as_ref().and_then(|s| skills::plan_state(&skills::plan(kind, &exe, s)).ok());
            agents.push((AgentInfo { kind, name: kind.name(), executable, state }, outcome));
        }
        let _ = tx.send(InstallReport { cli, agents });
    });
    rx.await.unwrap_or(InstallReport { cli: None, agents: Vec::new() })
}

/// One agent's skill in or out.
fn reconcile_one(kind: AgentKind, install: bool) -> Outcome {
    let env: HashMap<String, String> = crate::platform::env_vars();
    let (path, found) = skills::detect(&env);
    let Some(exe) = found.into_iter().find(|(k, _)| *k == kind).and_then(|(_, e)| e) else {
        return Outcome::Failed(format!("{} isn't installed", kind.name()));
    };
    match surroundings(path) {
        Some(s) => skills::reconcile_plan(&skills::plan(kind, &exe, &s), install),
        None => Outcome::Failed("this copy of Qubit has no skill to install".into()),
    }
}

// ---------------------------------------------------------------------------------------------
// The workspace's part
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Access,
    Activity,
}

/// What the Agents page shows about setup; filled off the UI thread.
#[derive(Clone)]
pub struct Setup {
    pub cli: LinkState,
    pub agents: Vec<AgentInfo>,
}

pub struct AgentsUi {
    pub shared: Arc<Shared>,
    server: Option<qubit_agent::server::Running>,
    pub server_error: Option<String>,
    rx: Option<mpsc::UnboundedReceiver<UiEvent>>,
    pub open: bool,
    pub tab: Tab,
    pub pending: VecDeque<Pending>,
    pub setup: Option<Setup>,
    /// The row whose install or removal is running ("cli" or an agent id).
    pub busy: Option<String>,
    /// The last thing a setup action said, when it went wrong.
    pub setup_error: Option<String>,
    pub activity: Vec<Entry>,
    /// The kubeconfig's context names, read when the page opens.
    pub contexts: Vec<String>,
    pub focus: FocusHandle,
    /// Where keys were before the approval prompt took them.
    return_focus: Option<FocusHandle>,
    /// A sample request for `QUBIT_AGENT_APPROVAL` snapshots.
    sample: bool,
}

impl AgentsUi {
    /// `demo`: the SSH demo's throwaway vault, whose folder (not the real one) holds the socket,
    /// the policy and the log.
    pub fn new<T>(vault: Option<QubitVault>, demo: bool, cx: &mut Context<T>) -> Self {
        let data_dir = if demo {
            crate::platform::temp_dir().join(format!("qubit-ssh-demo-{}", crate::platform::process_id()))
        } else {
            QubitVault::default_data_dir()
        };
        let (tx, rx) = mpsc::unbounded();
        let shared = Arc::new(Shared {
            policy: Mutex::new(Policy::load(&data_dir)),
            grants: Mutex::new(Grants::default()),
            data_dir,
            vault,
            ui: tx,
            next_id: AtomicU64::new(0),
        });
        let open = std::env::var("QUBIT_AGENTS").is_ok_and(|v| !v.is_empty());
        let tab = match std::env::var("QUBIT_AGENTS").ok().as_deref() {
            Some("activity") => Tab::Activity,
            _ => Tab::Access,
        };
        Self {
            activity: activity::recent(&shared.data_dir, 200),
            contexts: if open { kube_contexts() } else { Vec::new() },
            shared,
            server: None,
            server_error: None,
            rx: Some(rx),
            open,
            tab,
            pending: VecDeque::new(),
            setup: None,
            busy: None,
            setup_error: None,
            focus: cx.focus_handle(),
            return_focus: None,
            sample: false,
        }
    }

    pub fn policy(&self) -> Policy {
        self.shared.policy.lock().unwrap().clone()
    }

    /// Changes the policy, saves it, and drops hour-long approvals when anything got stricter.
    pub fn set_policy(&mut self, f: impl FnOnce(&mut Policy)) {
        let mut p = self.shared.policy.lock().unwrap();
        let before = p.clone();
        f(&mut p);
        let stricter = |a: Access, b: Access| rank(b) < rank(a);
        let tightened = (before.enabled && !p.enabled)
            || before.hosts.iter().any(|(k, a)| stricter(*a, p.host(k)))
            || p.hosts.iter().any(|(k, a)| stricter(before.host(k), *a))
            || p.contexts.iter().any(|(k, a)| {
                let b = before.context(k);
                stricter(b.read, a.read) || stricter(b.write, a.write)
            });
        if tightened {
            self.shared.grants.lock().unwrap().clear();
        }
        let _ = p.save(&self.shared.data_dir);
    }
}

/// Read-only mode for agents, from the same prefs the context picker writes: a context the owner
/// locked (or every context, by default) is read-only for agents too. With no context, only the
/// default counts. Read from disk each time, since the socket side can't reach the workspace.
pub fn read_only(context: Option<&str>) -> bool {
    if std::env::var("QUBIT_READ_ONLY").ok().as_deref() == Some("1") {
        return true;
    }
    let prefs = crate::views::ka::load_read_only();
    match context {
        Some(c) => prefs.is_on(c),
        None => prefs.default_on,
    }
}

fn kube_contexts() -> Vec<String> {
    qubit_kube::agent_ops::agent_contexts().into_iter().map(|c| c.name).collect()
}

fn rank(a: Access) -> u8 {
    match a {
        Access::Off => 0,
        Access::Ask => 1,
        Access::Allow => 2,
    }
}

/// `QUBIT_AGENT_APPROVAL=ssh|kube`: a request to look at in snapshots.
fn sample_pending(which: &str) -> Pending {
    let (title, detail, target, write) = match which {
        "kube" => (
            "Apply to prod-eu?",
            "Deployment api (prod)\nService api (prod)\nConfigMap api-config (prod)".to_string(),
            "prod-eu · prod",
            true,
        ),
        _ => (
            "Run on web-1?",
            "sudo -n systemctl restart nginx && journalctl -u nginx --since '1 min ago' --no-pager".to_string(),
            "deploy@10.0.4.12 via bastion",
            true,
        ),
    };
    Pending {
        id: 0,
        caller: Caller { id: "claude".into(), name: "Claude Code".into(), pid: 0, cwd: None },
        kind: Some(AgentKind::ClaudeCode),
        title: title.into(),
        detail,
        target: target.into(),
        kube: which == "kube",
        write,
        reply: None,
    }
}

impl Workspace {
    /// Starts the socket server and the loop that brings its events to the window.
    pub(crate) fn agents_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(which) = std::env::var("QUBIT_AGENT_APPROVAL") {
            self.agents.pending.push_back(sample_pending(&which));
            self.agents.sample = true;
        }
        // The socket agents connect to; the browser build has no agents to serve.
        #[cfg(not(target_family = "wasm"))]
        if std::env::var_os("QUBIT_SNAPSHOT").is_none() || std::env::var("QUBIT_AGENT_SERVER").ok().as_deref() == Some("1") {
            let path = proto::socket_path(&self.agents.shared.data_dir);
            let backend = Arc::new(backend::AppBackend { shared: self.agents.shared.clone() });
            match tokio_rt().block_on(qubit_agent::server::start(path, backend)) {
                Ok(r) => self.agents.server = Some(r),
                Err(e) => self.agents.server_error = Some(format!("{e:#}")),
            }
        }
        // The Agents page and the welcome tour's agents card both show what's installed.
        if self.agents.open || self.tour.is_some() {
            self.agents_refresh_setup(cx);
        }
        let Some(mut rx) = self.agents.rx.take() else { return };
        cx.spawn_in(window, async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update_in(cx, |ws, window, cx| ws.agents_event(ev, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn agents_event(&mut self, ev: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            UiEvent::Approve(p) => {
                if self.agents.pending.is_empty() {
                    self.agents.return_focus = window.focused(cx);
                }
                #[cfg(debug_assertions)]
                if let Some(answer) = debug_auto_answer() {
                    // Shown for a moment, then answered as a click would.
                    let id = p.id;
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                        let _ = this.update_in(cx, |ws, window, cx| {
                            if ws.agents.pending.front().is_some_and(|p| p.id == id) {
                                ws.agents_answer(answer, window, cx);
                            }
                        });
                    })
                    .detach();
                }
                self.agents.pending.push_back(p);
                cx.activate(true);
                window.activate_window();
            }
            UiEvent::Withdraw(id) => {
                self.agents.pending.retain(|p| p.id != id);
                if self.agents.pending.is_empty() {
                    self.agents_restore_focus(window, cx);
                }
            }
            UiEvent::NeedsUnlock => {
                #[cfg(all(debug_assertions, not(target_family = "wasm")))]
                debug_unlock(&self.agents.shared);
                self.set_ssh_mode(true, window, cx);
                self.show_toast("An agent is waiting: unlock Qubit to let it continue".into(), cx);
                cx.activate(true);
                window.activate_window();
            }
            UiEvent::Logged => {
                if self.agents.open {
                    self.agents.activity = activity::recent(&self.agents.shared.data_dir, 200);
                }
            }
        }
        cx.notify();
    }

    fn agents_restore_focus(&mut self, window: &mut Window, cx: &mut gpui::App) {
        if let Some(f) = self.agents.return_focus.take() {
            window.focus(&f, cx);
        }
    }

    /// Answers the request at the front of the queue.
    pub(crate) fn agents_answer(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tx) = self.agents.pending.pop_front().and_then(|mut p| p.reply.take()) {
            let _ = tx.send(answer);
        }
        if self.agents.pending.is_empty() {
            self.agents_restore_focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn agents_open(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.agents.open = true;
        self.agents.tab = tab;
        self.agents.activity = activity::recent(&self.agents.shared.data_dir, 200);
        self.agents.contexts = kube_contexts();
        self.agents_refresh_setup(cx);
        cx.notify();
    }

    pub(crate) fn agents_close(&mut self, cx: &mut Context<Self>) {
        self.agents.open = false;
        cx.notify();
    }

    /// Looks for the agents and the link again (off the UI thread: it runs a login shell).
    pub(crate) fn agents_refresh_setup(&mut self, cx: &mut Context<Self>) {
        // No agents run in the browser.
        if cfg!(target_family = "wasm") {
            return;
        }
        // Docs screenshots: the three agents at their usual paths, not this Mac's.
        if std::env::var_os("QUBIT_SNAPSHOT").is_some() && std::env::var("QUBIT_AGENT_SAMPLE").as_deref() == Ok("1") {
            let agent = |kind: AgentKind, path: &str, state: State| AgentInfo {
                kind,
                name: kind.name(),
                executable: Some(PathBuf::from(path)),
                state: Some(state),
            };
            self.agents.setup = Some(Setup {
                cli: LinkState::Installed,
                agents: vec![
                    agent(AgentKind::ClaudeCode, "/opt/homebrew/bin/claude", State::Current),
                    agent(AgentKind::Codex, "/opt/homebrew/bin/codex", State::Current),
                    agent(AgentKind::Muse, "/opt/homebrew/bin/muse", State::Absent),
                ],
            });
            cx.notify();
            return;
        }
        let (tx, rx) = oneshot::channel();
        crate::platform::spawn_thread(move || {
            let _ = tx.send(Setup { cli: cli_state(), agents: detected() });
        });
        cx.spawn(async move |this, cx| {
            if let Ok(setup) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    ws.agents.setup = Some(setup);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Installs or removes the link (`row == "cli"`) or one agent's skill.
    pub(crate) fn agents_setup_action(&mut self, row: String, install: bool, cx: &mut Context<Self>) {
        if self.agents.busy.is_some() {
            return;
        }
        if install && self.read_only_for_agents() {
            self.show_toast("Read-only mode is on: turn it off to install".into(), cx);
            return;
        }
        self.agents.busy = Some(row.clone());
        self.agents.setup_error = None;
        cx.notify();
        let (tx, rx) = oneshot::channel::<Result<String, String>>();
        let r = row.clone();
        crate::platform::spawn_thread(move || {
            let result = if r == "cli" {
                if install {
                    match install_cli() {
                        InstallResult::Installed => Ok("Command line tool installed".to_string()),
                        InstallResult::Cancelled => Ok(String::new()),
                        InstallResult::Refused(why) => Err(why),
                    }
                } else {
                    remove_cli().map(|_| "Command line tool removed".to_string()).map_err(|e| format!("{e:#}"))
                }
            } else {
                match AgentKind::from_id(&r) {
                    Some(kind) => match reconcile_one(kind, install) {
                        Outcome::Failed(e) => Err(e),
                        Outcome::Kept => Err(format!("{}'s copy has been edited, so Qubit leaves it alone", kind.name())),
                        o => Ok(format!("{}: {}", kind.name(), o.label())),
                    },
                    None => Err(format!("unknown agent {r}")),
                }
            };
            let _ = tx.send(result);
        });
        cx.spawn(async move |this, cx| {
            let result = rx.await.unwrap_or_else(|_| Err("stopped".into()));
            let _ = this.update(cx, |ws, cx| {
                ws.agents.busy = None;
                match result {
                    Ok(msg) if !msg.is_empty() => ws.show_toast(msg, cx),
                    Ok(_) => {}
                    Err(e) => ws.agents.setup_error = Some(e),
                }
                ws.agents_refresh_setup(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Installs and updates touch the owner's agents, so read-only mode holds them back.
    fn read_only_for_agents(&self) -> bool {
        read_only(None)
    }

    pub(crate) fn agents_set_host(&mut self, id: String, a: Access, cx: &mut Context<Self>) {
        self.agents.set_policy(|p| {
            p.hosts.insert(id, a);
        });
        cx.notify();
    }

    pub(crate) fn agents_set_context(&mut self, name: String, write: bool, a: Access, cx: &mut Context<Self>) {
        self.agents.set_policy(|p| {
            let mut k: KubeAccess = p.context(&name);
            if write { k.write = a } else { k.read = a }
            p.contexts.insert(name, k);
        });
        cx.notify();
    }
}

/// `QUBIT_AGENT_DEBUG_UNLOCK=<password>` types the password a moment after a request finds the
/// vault locked, for scripted end-to-end runs of a development build (never in a release).
#[cfg(all(debug_assertions, not(target_family = "wasm")))]
fn debug_unlock(shared: &Shared) {
    let (Ok(password), Some(v)) = (std::env::var("QUBIT_AGENT_DEBUG_UNLOCK"), shared.vault.clone()) else { return };
    tokio_rt().spawn_blocking(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let _ = tokio::runtime::Handle::current().block_on(v.unlock(&password));
    });
}

/// `QUBIT_AGENT_AUTO_ANSWER=once|hour|deny` answers prompts by itself, for scripted end-to-end
/// runs of a development build (never in a release).
#[cfg(debug_assertions)]
fn debug_auto_answer() -> Option<Answer> {
    match std::env::var("QUBIT_AGENT_AUTO_ANSWER").ok()?.as_str() {
        "once" => Some(Answer::Once),
        "hour" => Some(Answer::ForAnHour),
        "deny" => Some(Answer::Deny),
        _ => None,
    }
}
