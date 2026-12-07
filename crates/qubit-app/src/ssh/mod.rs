//! Qubit's SSH workspace: hosts, keychain, snippets, port forwarding, known hosts, SFTP, terminal
//! sessions, and organizations, all backed by the end-to-end encrypted `QubitVault` and driven by
//! the `qubit-ssh` engine.
//!
//! `SshWorkspace` is its own GPUI entity. The root `Workspace` owns it, renders its sidebar inside
//! the shared sliding sidebar slot, renders it as the main body in SSH mode, forwards key actions
//! to it, and shows its `SshToast`s in the shared toast.

pub mod account;
pub mod demo;
pub mod editor;
pub mod forwarding;
pub mod hosts;
pub mod keychain;
pub mod known_hosts;
pub mod modal;
pub mod org;
pub mod otp;
pub mod palette;
pub mod prefs;
pub mod resolve;
pub mod settings;
pub mod sftp;
pub mod sftp_view;
pub mod sidebar;
pub mod snippets;
pub mod terminal;
pub mod topbar;
pub mod validate;
pub mod widgets;

use crate::workspace::tokio_rt;
use account::Onboarding;
use editor::{HostDraft, SaveState};
use forwarding::ForwardRuntime;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Focusable, Render, Subscription,
    Task, Window, div, prelude::*,
};
use modal::Modal;
use org::OrgData;
use prefs::SshPrefs;
use qubit_model::{
    DecryptedItem, Host, ItemId, ItemKind, RecoveryKit, SyncReport, VaultId, VaultInfo, VaultItem,
    VaultOwner, VaultState,
};
use qubit_ui::{
    Ease, InputChanged, InputEscaped, InputSubmitted, QubitInput, QubitTheme, Transition,
    spx as px, tween, tween_from,
};
use qubit_vault::QubitVault;
use sftp::{SftpState, Transfer};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use web_time::{Duration, Instant};
use terminal::{PendingHostKey, SshTab};

/// Qubit Cloud's sync server. The one place the hosted URL is defined.
pub const QUBIT_CLOUD_URL: &str = "https://cloud.usequbit.app";

/// Qubit's website, for links out of the app.

/// Toast text for the root workspace's shared toast.
pub struct SshToast(pub String);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SshView {
    Hosts,
    Terminal,
    Keychain,
    Snippets,
    Forwarding,
    KnownHosts,
    Sftp,
    Members,
    Vaults,
    Policies,
    Authority,
    Audit,
}

impl SshView {
    pub fn label(self) -> &'static str {
        match self {
            SshView::Hosts => "Hosts",
            SshView::Terminal => "Terminal",
            SshView::Keychain => "Keychain",
            SshView::Snippets => "Snippets",
            SshView::Forwarding => "Port forwarding",
            SshView::KnownHosts => "Known hosts",
            SshView::Sftp => "SFTP",
            SshView::Members => "Members",
            SshView::Vaults => "Vaults",
            SshView::Policies => "Access policies",
            SshView::Authority => "Certificate authority",
            SshView::Audit => "Audit log",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            SshView::Hosts => "server",
            SshView::Terminal => "terminal",
            SshView::Keychain => "key",
            SshView::Snippets => "code",
            SshView::Forwarding => "arrows-exchange",
            SshView::KnownHosts => "fingerprint",
            SshView::Sftp => "folder",
            SshView::Members => "users",
            SshView::Vaults => "shield-lock",
            SshView::Policies => "shield-check",
            SshView::Authority => "certificate",
            SshView::Audit => "history",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "hosts" => SshView::Hosts,
            "terminal" => SshView::Terminal,
            "keychain" => SshView::Keychain,
            "snippets" => SshView::Snippets,
            "forwarding" => SshView::Forwarding,
            "known_hosts" => SshView::KnownHosts,
            "sftp" => SshView::Sftp,
            "org" | "members" => SshView::Members,
            "vaults" => SshView::Vaults,
            "policies" => SshView::Policies,
            "authority" | "ca" => SshView::Authority,
            "audit" => SshView::Audit,
            _ => return None,
        })
    }

    pub fn is_org(self) -> bool {
        matches!(
            self,
            SshView::Members | SshView::Vaults | SshView::Policies | SshView::Authority | SshView::Audit
        )
    }

    pub fn has_filter(self) -> bool {
        matches!(
            self,
            SshView::Hosts
                | SshView::Keychain
                | SshView::Snippets
                | SshView::Forwarding
                | SshView::KnownHosts
                | SshView::Members
                | SshView::Audit
        )
    }
}

/// Every text field the SSH workspace uses. Created once, reused by whichever form is open.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum F {
    Filter,
    PickerQuery,
    // Account
    ObName,
    ObEmail,
    ObPassword,
    ObConfirm,
    ObServer,
    ObTotp,
    UnlockPassword,
    RecoverKey,
    RecoverPassword,
    // Host editor
    HLabel,
    HAddress,
    HPort,
    HUsername,
    HPassword,
    HEnv,
    HKeepalive,
    HTags,
    HNotes,
    // Keys and identities
    KLabel,
    KPrivate,
    KPassphrase,
    ILabel,
    IUsername,
    IPassword,
    // Snippets
    SLabel,
    SScript,
    STags,
    // Forwards
    FLabel,
    FBindAddr,
    FBindPort,
    FRemoteHost,
    FRemotePort,
    // Org
    InvEmail,
    InviteLink,
    Name,
    PName,
    PPrincipals,
    PHosts,
    PTtl,
    TotpCode,
    // Keyboard-interactive answers
    Prompt0,
    Prompt1,
    Prompt2,
    Prompt3,
    // SFTP
    SftpPath,
}

impl F {
    const ALL: [F; 47] = [
        F::Filter,
        F::PickerQuery,
        F::ObName,
        F::ObEmail,
        F::ObPassword,
        F::ObConfirm,
        F::ObServer,
        F::ObTotp,
        F::UnlockPassword,
        F::RecoverKey,
        F::RecoverPassword,
        F::HLabel,
        F::HAddress,
        F::HPort,
        F::HUsername,
        F::HPassword,
        F::HEnv,
        F::HKeepalive,
        F::HTags,
        F::HNotes,
        F::KLabel,
        F::KPrivate,
        F::KPassphrase,
        F::ILabel,
        F::IUsername,
        F::IPassword,
        F::SLabel,
        F::SScript,
        F::STags,
        F::FLabel,
        F::FBindAddr,
        F::FBindPort,
        F::FRemoteHost,
        F::FRemotePort,
        F::InvEmail,
        F::InviteLink,
        F::Name,
        F::PName,
        F::PPrincipals,
        F::PHosts,
        F::PTtl,
        F::TotpCode,
        F::Prompt0,
        F::Prompt1,
        F::Prompt2,
        F::Prompt3,
        F::SftpPath,
    ];

    fn placeholder(self) -> &'static str {
        match self {
            F::Filter => "Filter…",
            F::PickerQuery => "Connect to…",
            F::ObName => "Ada Lovelace",
            F::ObEmail => "you@example.com",
            F::ObPassword => "Master password",
            F::ObConfirm => "Repeat master password",
            F::ObServer => "https://vault.example.com",
            F::ObTotp => "123456",
            F::UnlockPassword => "Master password",
            F::RecoverKey => "QBT1-XXXX-XXXX-…",
            F::RecoverPassword => "New master password",
            F::HLabel => "prod-web-1",
            F::HAddress => "10.0.0.12 or host.example.com",
            F::HPort => "22",
            F::HUsername => "root",
            F::HPassword => "Stored encrypted",
            F::HEnv => "LANG=en_US.UTF-8, EDITOR=vim",
            F::HKeepalive => "30",
            F::HTags => "prod, web",
            F::HNotes => "Anything worth remembering",
            F::KLabel => "laptop-ed25519",
            F::KPrivate => "-----BEGIN OPENSSH PRIVATE KEY-----",
            F::KPassphrase => "Optional",
            F::ILabel => "Deploy user",
            F::IUsername => "deploy",
            F::IPassword => "Optional",
            F::SLabel => "Tail nginx errors",
            F::SScript => "sudo tail -f /var/log/nginx/error.log",
            F::STags => "nginx, logs",
            F::FLabel => "Postgres",
            F::FBindAddr => "127.0.0.1",
            F::FBindPort => "5432",
            F::FRemoteHost => "localhost",
            F::FRemotePort => "5432",
            F::InvEmail => "teammate@example.com",
            F::InviteLink => "https://cloud.usequbit.app/invite/…",
            F::Name => "Name",
            F::PName => "Production on-call",
            F::PPrincipals => "deploy, ubuntu",
            F::PHosts => "*.prod.example.com, 10.0.*",
            F::PTtl => "8",
            F::TotpCode => "123456",
            F::Prompt0 | F::Prompt1 | F::Prompt2 | F::Prompt3 => "Answer",
            F::SftpPath => "/path/to/folder or file",
        }
    }

    fn masked(self) -> bool {
        matches!(
            self,
            F::ObPassword
                | F::ObConfirm
                | F::UnlockPassword
                | F::RecoverPassword
                | F::HPassword
                | F::KPassphrase
                | F::IPassword
        )
    }

    fn multiline(self) -> bool {
        matches!(self, F::KPrivate | F::SScript | F::HNotes)
    }

    fn mono(self) -> bool {
        matches!(
            self,
            F::KPrivate | F::SScript | F::RecoverKey | F::ObTotp | F::TotpCode | F::PPrincipals | F::PHosts | F::SftpPath
        )
    }

    pub fn is_host_editor(self) -> bool {
        matches!(
            self,
            F::HLabel
                | F::HAddress
                | F::HPort
                | F::HUsername
                | F::HPassword
                | F::HEnv
                | F::HKeepalive
                | F::HTags
                | F::HNotes
        )
    }
}

/// Which custom dropdown is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dropdown {
    VaultPicker,
    OrgPicker,
    HostIdentity,
    HostKey,
    HostGroup,
    HostJump,
    HostSnippet,
    KeyAlgorithm,
    IdentityKey,
    ForwardKind,
    ForwardHost,
    InviteRole,
    MemberMenu(qubit_model::UserId),
    TerminalSnippets,
}

pub struct SshWorkspace {
    pub vault: Option<QubitVault>,
    pub state: VaultState,
    pub demo: bool,
    pub settled: bool,
    pub prefs: SshPrefs,
    prefs_path: Option<PathBuf>,
    /// Bumped from the root workspace on every key and mouse press (auto-lock idle timer).
    pub activity: Rc<Cell<Instant>>,

    // Vault cache
    pub items: Vec<DecryptedItem>,
    index: HashMap<ItemId, usize>,
    pub items_gen: u64,
    pub vaults: Vec<VaultInfo>,
    pub vault_filter: Option<VaultId>,

    // Navigation
    pub view: SshView,
    pub view_gen: usize,
    pub filter: String,
    pub reorg_gen: usize,
    pub host_scroll: gpui::UniformListScrollHandle,

    // Account
    pub onboarding: Onboarding,
    pub recovery_kit: Option<RecoveryKit>,
    pub kit_copied: bool,
    pub unlock_busy: bool,
    pub unlock_error: Option<String>,
    pub recovering: bool,
    pub attempted: bool,

    // Inputs
    inputs: HashMap<F, Entity<QubitInput>>,

    // Hosts
    pub selected_host: Option<ItemId>,
    pub collapsed: HashSet<Option<ItemId>>,
    pub sidebar_collapsed: HashSet<usize>,
    pub expand_anim: Option<(Option<ItemId>, usize)>,
    pub editor: Option<HostDraft>,
    pub last_editor: Option<HostDraft>,
    pub save_gen: u64,
    pub save_state: SaveState,
    pub context_menu: Option<(ItemId, f32, f32)>,

    // Terminal
    pub tabs: Vec<SshTab>,
    pub active_tab: Option<u64>,
    pub next_tab_id: u64,
    pub closing_tabs: Vec<terminal::ClosingTab>,
    /// The tab being dragged in the strip, if any.
    pub tab_drag: Option<terminal::TabDrag>,
    pub host_keys: VecDeque<PendingHostKey>,
    /// Focus for an open sheet with no text field, so Enter and Escape reach it.
    pub sheet_focus: gpui::FocusHandle,
    /// Where focus was before `sheet_focus` took it, given back when the sheet goes.
    pub sheet_return: Option<gpui::FocusHandle>,
    pub picker_idx: usize,
    pub picker_query: String,

    // Port forwarding
    pub forwards: HashMap<ItemId, ForwardRuntime>,

    // SFTP
    pub sftp: Option<SftpState>,
    pub sftp_pending_tab: Option<u64>,
    pub transfers: Vec<Transfer>,

    // Organizations
    pub org: OrgData,

    // Overlays
    pub modal: Option<Modal>,
    pub last_modal: Option<Modal>,
    pub modal_gen: usize,
    pub dropdown: Option<Dropdown>,
    pub dropdown_closed: Option<(Dropdown, Instant)>,
    pub dropdown_gen: usize,
    pub copied_at: Option<(String, Instant)>,

    // Sync
    pub syncing: bool,
    pub last_sync: Option<SyncReport>,
    pub sync_error: Option<String>,
    pub totp: Option<(String, String)>,

    // Demo
    pub demo_ids: Option<(Vec<ItemId>, ItemId, ItemId, ItemId)>,
    pub demo_pending_stage: bool,
    pub demo_trust_pending: bool,

    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SshToast> for SshWorkspace {}

impl SshWorkspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let demo = std::env::var("QUBIT_SSH_DEMO").ok().as_deref() == Some("1");
        let data_dir = if demo {
            crate::platform::temp_dir().join(format!("qubit-ssh-demo-{}", crate::platform::process_id()))
        } else {
            QubitVault::default_data_dir()
        };
        let prefs_path = (!demo).then(|| data_dir.join("ssh-prefs.json"));
        let mut open_error = None;
        let vault = match QubitVault::open(data_dir) {
            Ok(v) => Some(v),
            Err(e) => {
                open_error = Some(format!("Opening the vault failed: {e:#}"));
                None
            }
        };
        let prefs = SshPrefs::load(&prefs_path);

        let mut inputs = HashMap::new();
        let mut subs = Vec::new();
        for f in F::ALL {
            if inputs.contains_key(&f) {
                continue;
            }
            let input = cx.new(|cx| {
                let mut i = QubitInput::new(f.placeholder(), window, cx).bare();
                if f.masked() {
                    i = i.masked();
                }
                if f.multiline() {
                    i = i.multiline();
                }
                if f.mono() {
                    i = i.mono();
                }
                i
            });
            subs.push(cx.subscribe(&input, move |this, _, ev: &InputChanged, cx| {
                this.on_input_changed(f, ev.0.clone(), cx);
            }));
            subs.push(cx.subscribe_in(&input, window, move |this, _, _: &InputSubmitted, window, cx| {
                this.on_input_submitted(f, window, cx);
            }));
            subs.push(cx.subscribe_in(&input, window, move |this, _, _: &InputEscaped, window, cx| {
                this.on_input_escaped(f, window, cx);
            }));
            inputs.insert(f, input);
        }

        let view = std::env::var("QUBIT_SSH_VIEW")
            .ok()
            .and_then(|v| SshView::parse(&v))
            .unwrap_or(SshView::Hosts);

        let mut ws = Self {
            vault,
            state: VaultState::NoAccount,
            demo,
            settled: false,
            prefs,
            prefs_path,
            activity: Rc::new(Cell::new(Instant::now())),
            items: Vec::new(),
            index: HashMap::new(),
            items_gen: 0,
            vaults: Vec::new(),
            vault_filter: None,
            view,
            view_gen: 0,
            filter: String::new(),
            reorg_gen: 0,
            host_scroll: gpui::UniformListScrollHandle::new(),
            onboarding: Onboarding::default(),
            recovery_kit: None,
            kit_copied: false,
            unlock_busy: false,
            unlock_error: None,
            recovering: false,
            attempted: false,
            inputs,
            selected_host: None,
            collapsed: HashSet::new(),
            sidebar_collapsed: HashSet::new(),
            expand_anim: None,
            editor: None,
            last_editor: None,
            save_gen: 0,
            save_state: SaveState::Idle,
            context_menu: None,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            closing_tabs: Vec::new(),
            tab_drag: None,
            host_keys: VecDeque::new(),
            sheet_focus: cx.focus_handle(),
            sheet_return: None,
            picker_idx: 0,
            picker_query: String::new(),
            forwards: HashMap::new(),
            sftp: None,
            sftp_pending_tab: None,
            transfers: Vec::new(),
            org: OrgData::default(),
            modal: None,
            last_modal: None,
            modal_gen: 0,
            dropdown: None,
            dropdown_closed: None,
            dropdown_gen: 0,
            copied_at: None,
            syncing: false,
            last_sync: None,
            sync_error: None,
            totp: None,
            demo_ids: None,
            demo_pending_stage: false,
            demo_trust_pending: false,
            _tasks: Vec::new(),
            _subs: subs,
        };
        ws.refresh(cx);
        if let Some(e) = open_error {
            ws.toast(e, cx);
        }
        if let Some(url) = ws.vault_server_url() {
            ws.onboarding.server = url;
        }
        ws
    }

    /// Background loops: vault change feed, periodic sync, idle auto-lock; then demo seeding.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self.vault.clone() {
            let mut rx = v.changes();
            self._tasks.push(cx.spawn(async move |this, cx| {
                while rx.changed().await.is_ok() {
                    if this.update(cx, |s, cx| s.refresh(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        self._tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            if this.update(cx, |s, cx| s.sync_now(false, cx)).is_err() {
                break;
            }
        }));
        let activity = self.activity.clone();
        self._tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(10)).await;
            let idle = activity.get().elapsed();
            let ok = this.update(cx, |s, cx| {
                let mins = s.prefs.auto_lock_mins;
                if mins > 0 && s.is_unlocked() && !s.demo && idle >= Duration::from_secs(mins as u64 * 60) {
                    s.lock(cx);
                    s.toast("Locked after inactivity".into(), cx);
                }
            });
            if ok.is_err() {
                break;
            }
        }));
        if self.demo {
            self.seed_demo(window, cx);
        } else {
            self.settled = true;
        }
    }

    // ---------------------------------------------------------------------------------------
    // Vault cache
    // ---------------------------------------------------------------------------------------

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.vault.as_ref() else {
            return;
        };
        let was_unlocked = self.is_unlocked();
        self.state = v.state();
        let mut items = v.items();
        items.sort_by(|a, b| {
            a.item
                .label()
                .to_ascii_lowercase()
                .cmp(&b.item.label().to_ascii_lowercase())
                .then(a.id.cmp(&b.id))
        });
        self.index = items.iter().enumerate().map(|(i, it)| (it.id, i)).collect();
        self.items = items;
        self.items_gen = self.items_gen.wrapping_add(1);
        self.vaults = v.vaults();
        if let Some(f) = self.vault_filter {
            if !self.vaults.iter().any(|v| v.id == f) {
                self.vault_filter = None;
            }
        }
        if let Some(sel) = self.selected_host {
            if !self.index.contains_key(&sel) {
                self.selected_host = None;
            }
        }
        let unlocked = self.is_unlocked();
        if unlocked && !was_unlocked {
            self.on_unlocked(cx);
        } else if !unlocked && was_unlocked {
            self.on_locked(cx);
        }
        cx.notify();
    }

    fn on_unlocked(&mut self, cx: &mut Context<Self>) {
        self.unlock_busy = false;
        self.unlock_error = None;
        self.activity.set(Instant::now());
        self.load_orgs(cx);
        self.auto_start_forwards(cx);
        self.sync_now(false, cx);
    }

    fn on_locked(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.last_editor = None;
        self.modal = None;
        self.dropdown = None;
        self.context_menu = None;
        self.org = OrgData::default();
        self.totp = None;
        for p in self.host_keys.drain(..) {
            p.reply.reject();
        }
        cx.notify();
    }

    /// Signed in on this Mac, locked or not.
    pub fn has_account(&self) -> bool {
        !matches!(self.state, VaultState::NoAccount)
    }

    pub fn is_unlocked(&self) -> bool {
        matches!(self.state, VaultState::Unlocked(_))
    }

    pub fn account(&self) -> Option<&qubit_model::Account> {
        match &self.state {
            VaultState::Unlocked(a) => Some(a),
            _ => None,
        }
    }

    fn vault_server_url(&self) -> Option<String> {
        match &self.state {
            VaultState::Locked { server_url, .. } => server_url.clone(),
            VaultState::Unlocked(a) => a.server_url.clone(),
            VaultState::NoAccount => None,
        }
    }

    pub fn item(&self, id: ItemId) -> Option<&DecryptedItem> {
        self.index.get(&id).and_then(|&i| self.items.get(i))
    }

    pub fn host(&self, id: ItemId) -> Option<&Host> {
        match self.item(id).map(|i| &i.item) {
            Some(VaultItem::Host(h)) => Some(h),
            _ => None,
        }
    }

    pub fn label_of(&self, id: ItemId) -> Option<String> {
        self.item(id).map(|i| match &i.item {
            VaultItem::Host(h) => resolve::display_name(h),
            other => other.label().to_string(),
        })
    }

    /// Items of `kind` in the vaults currently shown.
    pub fn scoped(&self, kind: ItemKind) -> impl Iterator<Item = &DecryptedItem> {
        let scope = self.vault_filter;
        self.items
            .iter()
            .filter(move |i| i.item.kind() == kind && scope.is_none_or(|v| i.vault_id == v))
    }

    /// Items of `kind` across every vault (pickers can reference any item the user can open).
    pub fn all_of(&self, kind: ItemKind) -> impl Iterator<Item = &DecryptedItem> {
        self.items.iter().filter(move |i| i.item.kind() == kind)
    }

    pub fn personal_vault(&self) -> Option<&VaultInfo> {
        self.vaults.iter().find(|v| v.owner == VaultOwner::Personal)
    }

    /// Where new items are saved: the picked vault, else Personal.
    pub fn target_vault(&self) -> Option<VaultId> {
        self.vault_filter
            .or_else(|| self.personal_vault().map(|v| v.id))
            .or_else(|| self.vaults.first().map(|v| v.id))
    }

    pub fn vault_name(&self, id: VaultId) -> String {
        self.vaults
            .iter()
            .find(|v| v.id == id)
            .map(|v| match v.owner {
                VaultOwner::Personal => "Personal".to_string(),
                VaultOwner::Org(o) => {
                    let org = self.org.orgs.iter().find(|x| x.id == o).map(|x| x.name.clone());
                    match org {
                        Some(n) if n != v.name => format!("{n} · {}", v.name),
                        _ => v.name.clone(),
                    }
                }
            })
            .unwrap_or_else(|| "Vault".into())
    }

    pub fn save_prefs(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.prefs.save(&self.prefs_path) {
            self.toast(format!("Saving preferences failed: {e:#}"), cx);
        }
    }

    // ---------------------------------------------------------------------------------------
    // Async plumbing
    // ---------------------------------------------------------------------------------------

    /// Run a vault call on the tokio runtime and hand its result back on the UI thread.
    /// Runs a vault call on the tokio runtime and hands the result back on the UI thread.
    ///
    /// The future is built and driven on a tokio blocking thread, so only the closure has to be
    /// `Send`: rustc can't prove the vault's futures `Send` for every lifetime (they hold
    /// `AsyncFnMut(&Client)` closures), which a plain `spawn` would require.
    pub fn with_vault<T, Fut>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(QubitVault) -> Fut + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + 'static,
    {
        let Some(v) = self.vault.clone() else {
            done(self, Err(anyhow::anyhow!("the vault isn't open")), cx);
            return;
        };
        let (tx, rx) = futures::channel::oneshot::channel();
        #[cfg(not(target_family = "wasm"))]
        tokio_rt().spawn_blocking(move || {
            let _ = tx.send(tokio::runtime::Handle::current().block_on(f(v)));
        });
        #[cfg(target_family = "wasm")]
        tokio_rt().spawn(async move {
            let _ = tx.send(f(v).await);
        });
        Self::deliver(rx, done, cx);
    }

    pub fn spawn_tokio<T, Fut>(
        &mut self,
        cx: &mut Context<Self>,
        fut: Fut,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let _ = tx.send(fut.await);
        });
        Self::deliver(rx, done, cx);
    }

    fn deliver<T: 'static>(
        rx: futures::channel::oneshot::Receiver<anyhow::Result<T>>,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let res = rx
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("the task was cancelled")));
            let _ = this.update(cx, |s, cx| {
                done(s, res, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Same as `with_vault` but failures go to a toast as "`what` failed: …".
    pub fn vault_op<T, Fut>(
        &mut self,
        cx: &mut Context<Self>,
        what: &'static str,
        f: impl FnOnce(QubitVault) -> Fut + Send + 'static,
        ok: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        Fut: Future<Output = anyhow::Result<T>> + 'static,
    {
        self.with_vault(cx, f, move |s, res, cx| match res {
            Ok(v) => ok(s, v, cx),
            Err(e) => s.toast(format!("{what} failed: {e:#}"), cx),
        });
    }

    /// The vault's first sync on this device is still running, so an empty list means "not here
    /// yet", not "none": lists draw skeletons instead of their empty states.
    pub(crate) fn first_sync_pending(&self) -> bool {
        self.syncing && self.last_sync.is_none()
    }

    /// Skeleton rows for a list page while the first sync runs.
    pub(crate) fn sync_skeleton(&self, row: qubit_ui::SkelRow, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let c = qubit_ui::bone_color(&QubitTheme::of(cx));
        qubit_ui::skeleton(window, cx).child(qubit_ui::skeleton_list(10, row, c))
    }

    pub fn toast(&mut self, msg: String, cx: &mut Context<Self>) {
        cx.emit(SshToast(msg));
    }

    pub fn copy(&mut self, key: &str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.copied_at = Some((key.to_string(), Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    pub fn just_copied(&self, key: &str) -> bool {
        self.copied_at
            .as_ref()
            .is_some_and(|(k, at)| k == key && at.elapsed() < Duration::from_millis(1500))
    }

    pub fn sync_now(&mut self, explicit: bool, cx: &mut Context<Self>) {
        let has_server = self.account().is_some_and(|a| a.server_url.is_some());
        if self.syncing || !self.is_unlocked() || (!has_server && !explicit) {
            return;
        }
        self.syncing = true;
        cx.notify();
        self.with_vault(cx, |v| async move { v.sync().await }, move |s, res, cx| {
            s.syncing = false;
            match res {
                Ok(r) => {
                    s.last_sync = Some(r);
                    s.load_orgs(cx);
                    s.sync_error = None;
                    if explicit {
                        s.toast("Synced".into(), cx);
                    }
                }
                Err(e) => {
                    s.sync_error = Some(format!("{e:#}"));
                    if explicit {
                        s.toast(format!("Sync failed: {e:#}"), cx);
                    }
                }
            }
        });
    }

    pub fn lock(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &self.vault {
            if self.is_unlocked() {
                v.lock();
            }
        }
        self.refresh(cx);
    }

    // ---------------------------------------------------------------------------------------
    // Inputs
    // ---------------------------------------------------------------------------------------

    pub fn input(&self, f: F) -> &Entity<QubitInput> {
        &self.inputs[&f]
    }

    pub fn val(&self, f: F, cx: &App) -> String {
        self.inputs[&f].read(cx).text().to_string()
    }

    pub fn set_val(&self, f: F, text: &str, cx: &mut Context<Self>) {
        self.inputs[&f].update(cx, |i, cx| i.set_text(text, cx));
    }

    pub fn clear(&self, fields: &[F], cx: &mut Context<Self>) {
        for f in fields {
            self.inputs[f].update(cx, |i, cx| i.set_text("", cx));
        }
    }

    pub fn focus(&self, f: F, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.inputs[&f].read(cx).focus_handle(cx), cx);
    }

    pub fn is_focused(&self, f: F, window: &Window, cx: &App) -> bool {
        self.inputs[&f].read(cx).focus_handle(cx).is_focused(window)
    }

    /// The red line for a field: wrong values speak at once, empty required ones after submit.
    pub fn err(&self, f: F, rule: impl Fn(&str) -> Option<String>, cx: &App) -> Option<String> {
        let v = self.val(f, cx);
        let e = rule(&v)?;
        (self.attempted || !v.trim().is_empty()).then_some(e)
    }

    fn on_input_changed(&mut self, f: F, text: String, cx: &mut Context<Self>) {
        match f {
            F::Filter => {
                if self.filter != text {
                    self.filter = text;
                    self.reorg_gen = self.reorg_gen.wrapping_add(1);
                }
            }
            F::PickerQuery => {
                self.picker_query = text;
                self.picker_idx = 0;
            }
            F::ObTotp => self.on_totp_changed(&text, cx),
            f if f.is_host_editor() => self.schedule_autosave(cx),
            _ => {}
        }
        cx.notify();
    }

    fn on_input_submitted(&mut self, f: F, window: &mut Window, cx: &mut Context<Self>) {
        match f {
            F::Filter => self.confirm_selection(window, cx),
            F::PickerQuery => self.picker_confirm(window, cx),
            F::ObName | F::ObEmail | F::ObPassword | F::ObConfirm | F::ObServer | F::ObTotp => {
                self.submit_onboarding(cx)
            }
            F::UnlockPassword => self.submit_unlock(cx),
            F::RecoverKey | F::RecoverPassword => self.submit_recover(cx),
            f if f.is_host_editor() => self.flush_autosave(cx),
            F::SftpPath => self.sftp_submit_path(window, cx),
            F::Prompt0 | F::Prompt1 | F::Prompt2 | F::Prompt3 => self.answer_prompt(true, window, cx),
            _ => self.modal_submit(window, cx),
        }
    }

    fn on_input_escaped(&mut self, f: F, window: &mut Window, cx: &mut Context<Self>) {
        if f == F::SftpPath {
            self.sftp_end_path_edit(window, cx);
        } else if matches!(f, F::Prompt0 | F::Prompt1 | F::Prompt2 | F::Prompt3) {
            self.answer_prompt(false, window, cx);
        } else if f == F::Filter {
            if self.filter.is_empty() {
                window.blur(cx);
            }
            self.set_val(F::Filter, "", cx);
            self.filter.clear();
        } else {
            self.escape(window, cx);
        }
        cx.notify();
    }

    // ---------------------------------------------------------------------------------------
    // Navigation and keyboard
    // ---------------------------------------------------------------------------------------

    pub fn set_view(&mut self, view: SshView, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != view {
            self.flush_autosave(cx);
            self.view = view;
            self.view_gen = self.view_gen.wrapping_add(1);
            self.filter.clear();
            self.set_val(F::Filter, "", cx);
            self.dropdown = None;
            self.context_menu = None;
            if view != SshView::Hosts {
                self.close_editor(cx);
            }
            if view.is_org() {
                self.load_org_details(cx);
            }
            if view == SshView::Authority {
                self.load_ca_key(cx);
            }
        }
        if view == SshView::Terminal {
            self.focus_active_terminal(window, cx);
        }
        cx.notify();
    }

    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.view.has_filter() {
            self.set_view(SshView::Hosts, window, cx);
        }
        self.focus(F::Filter, window, cx);
        cx.notify();
    }

    /// Escape: close the innermost overlay. Returns whether anything closed.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let handled = if self.dropdown.is_some() {
            self.dropdown = None;
            true
        } else if self.context_menu.is_some() {
            self.context_menu = None;
            true
        } else if self.modal.is_some() {
            self.close_modal(window, cx);
            true
        } else if self.editor.is_some() {
            self.close_editor(cx);
            true
        } else {
            false
        };
        cx.notify();
        handled
    }

    pub fn nav(&mut self, delta: i32, cx: &mut Context<Self>) {
        if matches!(self.modal, Some(Modal::HostPicker)) {
            let n = self.picker_matches().len();
            if n > 0 {
                self.picker_idx = (self.picker_idx as i32 + delta).clamp(0, n as i32 - 1) as usize;
            }
            cx.notify();
            return;
        }
        if self.view == SshView::Hosts {
            self.move_host_selection(delta, cx);
        }
    }

    pub fn confirm_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Some(Modal::HostPicker)) {
            self.picker_confirm(window, cx);
            return;
        }
        if self.view == SshView::Hosts {
            let target = self.selected_host.or_else(|| self.visible_host_ids().first().copied());
            if let Some(id) = target {
                self.connect(id, false, window, cx);
            }
        }
    }

}

impl Render for SshWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_unlocked() || self.recovery_kit.is_some() || self.onboarding.holding {
            return self.render_account(window, cx).into_any_element();
        }

        let enter = tween_from(
            ("ssh-view-in", self.view_gen),
            if self.view_gen == 0 { 1.0 } else { 0.0 },
            1.0,
            Transition::ms(240, Ease::SWIFT),
            window,
        );
        let editor_open = self.editor.is_some() && self.view == SshView::Hosts;
        let editor_p = tween(
            "ssh-editor-slide",
            if editor_open { 1.0 } else { 0.0 },
            Transition::PANEL,
            window,
        );
        if !editor_open && editor_p <= 0.005 {
            self.last_editor = None;
        }
        let panel_draft = if editor_p > 0.005 {
            self.editor.clone().or_else(|| self.last_editor.clone())
        } else {
            None
        };
        const EDITOR_W: f32 = 420.0;

        let main: AnyElement = match self.view {
            SshView::Hosts => self.render_hosts(enter, window, cx).into_any_element(),
            SshView::Terminal => self.render_terminal(enter, window, cx).into_any_element(),
            SshView::Keychain => self.render_keychain(enter, window, cx).into_any_element(),
            SshView::Snippets => self.render_snippets(enter, window, cx).into_any_element(),
            SshView::Forwarding => self.render_forwarding(enter, window, cx).into_any_element(),
            SshView::KnownHosts => self.render_known_hosts(enter, window, cx).into_any_element(),
            SshView::Sftp => self.render_sftp(enter, window, cx).into_any_element(),
            v if v.is_org() => self.render_org(enter, window, cx).into_any_element(),
            _ => div().into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .opacity(0.35 + 0.65 * enter)
                    .pt(px((1.0 - enter) * 4.0))
                    .child(main),
            )
            .when_some(panel_draft, |d, draft| {
                d.child(div().w(px(t_gap() * editor_p)).flex_shrink_0()).child(
                    div()
                        .w(px(EDITOR_W * editor_p))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .opacity(editor_p.powf(0.75))
                        .child(
                            div()
                                .w(px(EDITOR_W))
                                .h_full()
                                .child(self.render_editor(&draft, window, cx)),
                        ),
                )
            })
            .into_any_element()
    }
}

/// Gap between bento panes (matches the root workspace's 6px gutter + handle).
fn t_gap() -> f32 {
    8.0
}

/// Small helper for the "Saved" / spinner mark used by autosaving forms.
pub fn save_mark(state: &SaveState, window: &Window, cx: &mut App, t: &QubitTheme) -> AnyElement {
    match state {
        SaveState::Saving => qubit_ui::qubit_spinner(13.0, t.muted, window, cx).into_any_element(),
        SaveState::Saved(at) if at.elapsed() < Duration::from_millis(1500) => {
            qubit_ui::qubit_icon("check", 13.0, widgets::green()).into_any_element()
        }
        _ => div().into_any_element(),
    }
}

