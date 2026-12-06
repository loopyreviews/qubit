//! ⌘K entries for SSH mode: every view, "Connect to …" for each host, snippets, tunnels and
//! actions. The root palette renders them next to its own items.

use super::modal::Modal;
use super::{SshView, SshWorkspace, resolve};
use gpui::{Context, Window};
use qubit_model::{ItemId, ItemKind, KeyAlgorithm, VaultItem};
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug)]
pub enum SshPaletteItem {
    View(SshView),
    Connect { id: ItemId, title: String, target: String, icon: &'static str },
    RunSnippet { id: ItemId, title: String },
    StartForward { id: ItemId, title: String, running: bool },
    NewConnection,
    NewHost,
    GenerateKey,
    NewSnippet,
    NewTunnel,
    ImportConfig,
    Invite,
    JoinOrg,
    SyncNow,
    Lock,
}

impl SshPaletteItem {
    pub fn stable_key(&self, h: &mut impl Hasher) {
        100u8.hash(h);
        match self {
            SshPaletteItem::View(v) => (0u8, *v as u8).hash(h),
            SshPaletteItem::Connect { id, .. } => (1u8, id).hash(h),
            SshPaletteItem::RunSnippet { id, .. } => (2u8, id).hash(h),
            SshPaletteItem::StartForward { id, .. } => (3u8, id).hash(h),
            SshPaletteItem::NewConnection => 4u8.hash(h),
            SshPaletteItem::NewHost => 5u8.hash(h),
            SshPaletteItem::GenerateKey => 6u8.hash(h),
            SshPaletteItem::NewSnippet => 7u8.hash(h),
            SshPaletteItem::NewTunnel => 8u8.hash(h),
            SshPaletteItem::ImportConfig => 9u8.hash(h),
            SshPaletteItem::Invite => 10u8.hash(h),
            SshPaletteItem::JoinOrg => 13u8.hash(h),
            SshPaletteItem::SyncNow => 11u8.hash(h),
            SshPaletteItem::Lock => 12u8.hash(h),
        }
    }

    /// (icon, title, subtitle, category)
    pub fn display(&self) -> (&'static str, String, String, &'static str) {
        match self {
            SshPaletteItem::View(v) => (v.icon(), v.label().into(), "SSH".into(), "VIEW"),
            SshPaletteItem::Connect { title, target, icon, .. } => (icon, format!("Connect to {title}"), target.clone(), "HOST"),
            SshPaletteItem::RunSnippet { title, .. } => ("code", format!("Run {title}"), "Snippet".into(), "SNIPPET"),
            SshPaletteItem::StartForward { title, running, .. } => (
                "arrows-exchange",
                format!("{} {title}", if *running { "Stop" } else { "Start" }),
                "Tunnel".into(),
                "TUNNEL",
            ),
            SshPaletteItem::NewConnection => ("terminal", "New connection".into(), qubit_ui::keys("⌘T", "Ctrl+Shift+T").into(), "SSH"),
            SshPaletteItem::NewHost => ("plus", "New host".into(), qubit_ui::keys("⌘N", "Ctrl+Shift+N").into(), "SSH"),
            SshPaletteItem::GenerateKey => ("key", "Generate key".into(), "Keychain".into(), "SSH"),
            SshPaletteItem::NewSnippet => ("code", "New snippet".into(), "Snippets".into(), "SSH"),
            SshPaletteItem::NewTunnel => ("arrows-exchange", "New tunnel".into(), "Port forwarding".into(), "SSH"),
            SshPaletteItem::ImportConfig => ("download", "Import ~/.ssh/config".into(), "Hosts".into(), "SSH"),
            SshPaletteItem::Invite => ("user-plus", "Invite member".into(), "Organization".into(), "SSH"),
            SshPaletteItem::JoinOrg => ("link", "Join organization with invite".into(), "Organization".into(), "SSH"),
            SshPaletteItem::SyncNow => ("refresh", "Sync vault".into(), "Sync".into(), "SSH"),
            SshPaletteItem::Lock => ("lock", "Lock vault".into(), qubit_ui::keys("⌘L", "Ctrl+Shift+L").into(), "SSH"),
        }
    }
}

impl SshWorkspace {
    pub fn palette_items(&self) -> Vec<SshPaletteItem> {
        if !self.is_unlocked() {
            return Vec::new();
        }
        let mut out = vec![SshPaletteItem::NewConnection, SshPaletteItem::NewHost];
        let mut hosts: Vec<(ItemId, String, String, &'static str)> = self
            .all_of(ItemKind::Host)
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => Some((i.id, resolve::display_name(h), super::hosts::target_of(h), super::widgets::host_glyph(h.icon.as_deref(), h.os.as_deref()))),
                _ => None,
            })
            .collect();
        let recent = &self.prefs.last_connected;
        hosts.sort_by(|a, b| recent.get(&b.0).cmp(&recent.get(&a.0)));
        out.extend(hosts.into_iter().map(|(id, title, target, icon)| SshPaletteItem::Connect { id, title, target, icon }));
        for v in [
            SshView::Hosts,
            SshView::Terminal,
            SshView::Keychain,
            SshView::Snippets,
            SshView::Forwarding,
            SshView::KnownHosts,
            SshView::Sftp,
            SshView::Members,
            SshView::Vaults,
            SshView::Policies,
            SshView::Authority,
            SshView::Audit,
        ] {
            out.push(SshPaletteItem::View(v));
        }
        out.extend(self.all_of(ItemKind::Snippet).map(|i| SshPaletteItem::RunSnippet { id: i.id, title: i.item.label().to_string() }));
        out.extend(self.all_of(ItemKind::PortForward).map(|i| SshPaletteItem::StartForward {
            id: i.id,
            title: i.item.label().to_string(),
            running: self.forwards.get(&i.id).is_some_and(|r| r.running()),
        }));
        out.extend([
            SshPaletteItem::GenerateKey,
            SshPaletteItem::NewSnippet,
            SshPaletteItem::NewTunnel,
            SshPaletteItem::ImportConfig,
            SshPaletteItem::Invite,
            SshPaletteItem::JoinOrg,
            SshPaletteItem::SyncNow,
            SshPaletteItem::Lock,
        ]);
        out
    }

    pub fn run_palette_item(&mut self, item: SshPaletteItem, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            SshPaletteItem::View(v) => self.set_view(v, window, cx),
            SshPaletteItem::Connect { id, .. } => self.connect(id, false, window, cx),
            SshPaletteItem::RunSnippet { id, .. } => {
                if self.active().is_some_and(|t| t.status == qubit_model::SshStatus::Connected) && self.view == SshView::Terminal {
                    self.run_snippet_in_active(id, window, cx);
                } else {
                    self.open_modal(Modal::RunSnippet { id }, window, cx);
                }
            }
            SshPaletteItem::StartForward { id, running, .. } => {
                if running {
                    self.stop_forward(id, cx);
                } else {
                    self.start_forward(id, cx);
                }
            }
            SshPaletteItem::NewConnection => self.open_host_picker(window, cx),
            SshPaletteItem::NewHost => {
                self.set_view(SshView::Hosts, window, cx);
                self.new_host(window, cx);
            }
            SshPaletteItem::GenerateKey => {
                self.set_view(SshView::Keychain, window, cx);
                self.open_modal(Modal::GenerateKey { algorithm: KeyAlgorithm::Ed25519 }, window, cx);
            }
            SshPaletteItem::NewSnippet => {
                self.set_view(SshView::Snippets, window, cx);
                self.open_modal(Modal::Snippet { id: None }, window, cx);
            }
            SshPaletteItem::NewTunnel => {
                self.set_view(SshView::Forwarding, window, cx);
                self.open_modal(Modal::Forward { id: None, kind: qubit_model::ForwardKind::Local, host: None, auto_start: false }, window, cx);
            }
            SshPaletteItem::ImportConfig => {
                self.set_view(SshView::Hosts, window, cx);
                self.start_import_config(window, cx);
            }
            SshPaletteItem::Invite => {
                self.set_view(SshView::Members, window, cx);
                if self.org.active.is_some() {
                    self.open_modal(Modal::Invite { role: qubit_model::Role::Member }, window, cx);
                }
            }
            SshPaletteItem::JoinOrg => {
                self.set_view(SshView::Members, window, cx);
                self.open_modal(Modal::JoinOrg, window, cx);
            }
            SshPaletteItem::SyncNow => self.sync_now(true, cx),
            SshPaletteItem::Lock => self.lock(cx),
        }
        cx.notify();
    }
}
