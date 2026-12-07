//! Terminal sessions: one `GhosttyTerminal` per tab wired to an `SshSessionHandle`.
//!
//! Keystroke path: Ghostty encodes the key, emits `TerminalEvent::Input`, and the subscription
//! below does one channel send. Nothing else runs per key. Output path: the drain task wakes on
//! the first event, takes everything already queued, and feeds it to the VT parser in one call,
//! so a flood is batched per frame while a single echo lands immediately.

use super::hosts::session_color;
use super::modal::{Modal, Sheet};
use super::resolve::{self, Defaults, ItemIndex};
use super::widgets::{Tone, btn, empty_state, field, host_glyph, host_squircle, mono_pill, parse_color, red, status_dot};
use super::{Dropdown, F, SshView, SshWorkspace};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, Hsla, MouseButton, SharedString, Subscription, Task,
    Window, div, prelude::*,
};
use qubit_model::{HostKeyInfo, ItemId, ItemKind, KnownHost, SshStatus, VaultItem};
use qubit_ssh::{HostKeyReply, SshConfig, SshEvent, SshSessionHandle};
use qubit_ui::{
    hex, Ease, FONT_MONO, FONT_SANS, GhosttyTerminal, QubitTheme, TerminalEvent, Transition, alpha,
    Spring, qubit_icon, qubit_obsidian_pane, qubit_spinner, spring, spring_from, spring_track, spx as px, tween, tween_from,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct PromptReq {
    pub name: String,
    pub instructions: String,
    pub prompts: Vec<(String, bool)>,
}

pub struct SshTab {
    pub id: u64,
    pub host_id: Option<ItemId>,
    pub title: SharedString,
    pub color: Option<Hsla>,
    pub terminal: Entity<GhosttyTerminal>,
    pub handle: Option<Arc<SshSessionHandle>>,
    pub status: SshStatus,
    pub latency: Option<Duration>,
    pub prompt: Option<PromptReq>,
    pub startup: Option<String>,
    session_gen: u64,
    _task: Option<Task<()>>,
    _sub: Subscription,
}

pub struct ClosingTab {
    pub id: u64,
    pub title: SharedString,
    pub color: Option<Hsla>,
    pub glyph: SharedString,
    pub width: f32,
    /// Where it sat in the strip, so it shrinks in place while its neighbours slide over.
    pub x: f32,
}

/// A tab following the pointer: `x` is its left edge in strip units, `grab` where it was held.
#[derive(Clone, Copy, Debug)]
pub struct TabDrag {
    pub id: u64,
    pub grab: f32,
    pub x: f32,
}

/// GPUI drag payload for a tab; the strip renders the tab itself, so the drag view is empty.
struct DraggedSshTab;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    Tab(u64),
    Forward(ItemId),
}

pub struct PendingHostKey {
    pub source: KeySource,
    pub label: String,
    pub info: HostKeyInfo,
    pub reply: HostKeyReply,
}

const TAB_W: f32 = 196.0;
/// Space between tabs in the strip.
pub(crate) const TAB_GAP: f32 = 2.0;
/// Strip height.
pub(crate) const TAB_H: f32 = 30.0;

impl SshWorkspace {
    fn tab(&self, id: u64) -> Option<&SshTab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut SshTab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn active(&self) -> Option<&SshTab> {
        self.active_tab.and_then(|id| self.tab(id))
    }

    pub fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        if let Some(t) = self.active() {
            let fh = t.terminal.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        }
    }

    /// Open (or switch to) a session for a host.
    pub fn connect(&mut self, host_id: ItemId, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.connect_with(host_id, new_tab, None, window, cx);
    }

    pub fn connect_with(
        &mut self,
        host_id: ItemId,
        new_tab: bool,
        startup: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let Some(host) = self.host(host_id).cloned() else {
            self.toast("Connect failed: host not found".into(), cx);
            return None;
        };
        if !new_tab && startup.is_none() {
            let existing = self
                .tabs
                .iter()
                .find(|t| t.host_id == Some(host_id) && !matches!(t.status, SshStatus::Disconnected(_)))
                .map(|t| t.id);
            if let Some(id) = existing {
                self.activate_tab(id, window, cx);
                return Some(id);
            }
        }
        let title: SharedString = resolve::display_name(&host).into();
        let color = parse_color(host.color.as_deref());
        let id = self.open_tab(Some(host_id), title, color, host.os.clone(), startup, window, cx);
        self.start_tab_session(id, cx);
        Some(id)
    }

    pub(crate) fn open_tab(
        &mut self,
        host_id: Option<ItemId>,
        title: SharedString,
        color: Option<Hsla>,
        _os: Option<String>,
        startup: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let font = self.prefs.terminal_font_px;
        let terminal = cx.new(|cx| {
            let mut term = GhosttyTerminal::new(cx);
            term.set_font_size(font, cx);
            term
        });
        let sub = cx.subscribe(&terminal, move |this, _, ev: &TerminalEvent, cx| match ev {
            TerminalEvent::Input(bytes) => {
                if let Some(h) = this.tabs.iter().find(|t| t.id == id).and_then(|t| t.handle.as_ref()) {
                    h.write(bytes.clone());
                }
            }
            TerminalEvent::Resize { cols, rows } => {
                if let Some(h) = this.tabs.iter().find(|t| t.id == id).and_then(|t| t.handle.as_ref()) {
                    h.resize(*cols, *rows);
                }
            }
            TerminalEvent::Copied => this.toast("Copied selection".into(), cx),
        });
        self.tabs.push(SshTab {
            id,
            host_id,
            title,
            color,
            terminal,
            handle: None,
            status: SshStatus::Resolving,
            latency: None,
            prompt: None,
            startup,
            session_gen: 0,
            _task: None,
            _sub: sub,
        });
        self.activate_tab(id, window, cx);
        id
    }

    pub fn activate_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Some(id);
        self.set_view(SshView::Terminal, window, cx);
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Resolve the host, fetch org certificates if needed, then dial.
    fn start_tab_session(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(tab_id) else { return };
        let Some(host_id) = tab.host_id else { return };
        let (cols, rows) = tab.terminal.read(cx).size();
        let startup = tab.startup.clone();
        let fallback_org = self.org.active.or_else(|| self.org.orgs.first().map(|o| o.id));
        let resolved = {
            let ix = ItemIndex::new(&self.items, &self.vaults);
            resolve::resolve(host_id, &ix, &Defaults { cols, rows, fallback_org })
        };
        let mut r = match resolved {
            Ok(r) => r,
            Err(e) => {
                self.fail_tab(tab_id, format!("{e:#}"), cx);
                self.toast(format!("Connect failed: {e:#}"), cx);
                return;
            }
        };
        if let Some(s) = startup {
            r.config.startup_command = Some(s);
        }
        let target = format!("{}@{}:{}", r.config.username, r.config.host, r.config.port);
        let via = r
            .config
            .jump
            .as_ref()
            .map(|j| format!(" via {}", j.host))
            .unwrap_or_default();
        if let Some(t) = self.tab(tab_id) {
            t.terminal.update(cx, |term, cx| {
                term.write_local_notice(&format!("\x1b[38;2;142;142;148mConnecting to {target}{via}…\x1b[0m\r\n"), cx)
            });
        }
        if r.certs.is_empty() {
            self.spawn_session(tab_id, r.config, cx);
            return;
        }
        if let Some(t) = self.tab_mut(tab_id) {
            t.status = SshStatus::Authenticating;
        }
        let certs = r.certs.clone();
        let mut config = r.config;
        self.with_vault(
            cx,
            move |v| async move {
                let mut issued = Vec::new();
                for c in certs {
                    let cert = v
                        .request_certificate(c.org_id, &c.public_key, &c.principal, &c.host)
                        .await?;
                    issued.push((c.depth, cert.certificate));
                }
                Ok(issued)
            },
            move |s, res, cx| match res {
                Ok(issued) => {
                    for (depth, cert) in issued {
                        resolve::attach_certificate(&mut config, depth, cert);
                    }
                    s.spawn_session(tab_id, config, cx);
                }
                Err(e) => {
                    s.fail_tab(tab_id, format!("certificate: {e:#}"), cx);
                    s.toast(format!("Certificate request failed: {e:#}"), cx);
                }
            },
        );
    }

    fn fail_tab(&mut self, tab_id: u64, reason: String, cx: &mut Context<Self>) {
        if let Some(t) = self.tab_mut(tab_id) {
            t.status = SshStatus::Disconnected(reason.clone());
            t.handle = None;
            t.terminal.update(cx, |term, cx| {
                term.write_local_notice(&format!("\x1b[38;2;242;109;109m{reason}\x1b[0m\r\n"), cx)
            });
        }
        cx.notify();
    }

    fn spawn_session(&mut self, tab_id: u64, config: SshConfig, cx: &mut Context<Self>) {
        let (handle, mut rx) = {
            let _guard = crate::workspace::tokio_rt().enter();
            qubit_ssh::spawn_ssh_session(config)
        };
        let Some(tab) = self.tab_mut(tab_id) else { return };
        tab.session_gen += 1;
        let generation = tab.session_gen;
        tab.handle = Some(Arc::new(handle));
        tab.status = SshStatus::Connecting;
        tab.latency = None;
        tab._task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Some(first) = rx.recv().await else {
                    let _ = this.update(cx, |s, cx| s.apply_events(tab_id, generation, vec![SshEvent::Exit(None)], cx));
                    break;
                };
                let mut batch = vec![first];
                while batch.len() < 8192 {
                    match rx.try_recv() {
                        Ok(ev) => batch.push(ev),
                        Err(_) => break,
                    }
                }
                let ended = batch.iter().any(|e| matches!(e, SshEvent::Exit(_)));
                let Ok(flood) = this.update(cx, |s, cx| s.apply_events(tab_id, generation, batch, cx)) else {
                    break;
                };
                if ended {
                    break;
                }
                if flood {
                    // Big output burst: let a frame paint before taking the next batch.
                    cx.background_executor().timer(Duration::from_millis(8)).await;
                }
            }
        }));
        cx.notify();
    }

    /// Returns `true` when the batch carried a lot of output.
    fn apply_events(&mut self, tab_id: u64, generation: u64, batch: Vec<SshEvent>, cx: &mut Context<Self>) -> bool {
        let mut out: Vec<u8> = Vec::new();
        let mut connected_now = false;
        let mut host_keys = Vec::new();
        let mut exit: Option<Option<u32>> = None;
        // Output alone repaints only the terminal entity; chrome repaints on state changes.
        let mut chrome = false;
        {
            let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return false;
            };
            if tab.session_gen != generation {
                return false;
            }
            for ev in batch {
                match ev {
                    SshEvent::Output(b) => {
                        if out.is_empty() {
                            out = b;
                        } else {
                            out.extend_from_slice(&b);
                        }
                    }
                    SshEvent::Status(s) => {
                        if s == SshStatus::Connected && tab.status != SshStatus::Connected {
                            connected_now = true;
                        }
                        chrome |= tab.status != s;
                        tab.status = s;
                    }
                    SshEvent::Latency(d) => {
                        chrome |= tab.latency.map(|l| l.as_millis()) != Some(d.as_millis());
                        tab.latency = Some(d);
                    }
                    SshEvent::HostKey { info, reply } => {
                        chrome = true;
                        tab.status = SshStatus::VerifyingHostKey;
                        host_keys.push((info, reply));
                    }
                    SshEvent::Prompt { name, instructions, prompts } => {
                        chrome = true;
                        tab.prompt = Some(PromptReq { name, instructions, prompts });
                    }
                    SshEvent::Exit(code) => exit = Some(code),
                }
            }
            if !out.is_empty() {
                tab.terminal.update(cx, |term, cx| term.feed_bytes(&out, cx));
            }
            if let Some(code) = exit {
                chrome = true;
                tab.handle = None;
                tab.prompt = None;
                let (reason, notice) = match code {
                    Some(0) => (String::new(), "Session ended".to_string()),
                    Some(c) => (format!("exit {c}"), format!("Session ended with exit code {c}")),
                    None => match &tab.status {
                        SshStatus::Disconnected(r) if !r.is_empty() => (r.clone(), r.clone()),
                        _ => ("Connection closed".to_string(), "Connection closed".to_string()),
                    },
                };
                let color = if reason.is_empty() { "142;142;148" } else { "242;109;109" };
                tab.terminal.update(cx, |term, cx| {
                    term.write_local_notice(&format!("\r\n\x1b[38;2;{color}m[{notice}]\x1b[0m\r\n"), cx)
                });
                tab.status = SshStatus::Disconnected(reason);
            }
        }
        let label = self.tab(tab_id).map(|t| t.title.to_string()).unwrap_or_default();
        for (info, reply) in host_keys {
            self.host_keys.push_back(PendingHostKey { source: KeySource::Tab(tab_id), label: label.clone(), info, reply });
        }
        if connected_now {
            if let Some(h) = self.tab(tab_id).and_then(|t| t.host_id) {
                self.prefs.last_connected.insert(h, chrono::Utc::now());
                self.save_prefs(cx);
            }
            if self.sftp_pending_tab == Some(tab_id) {
                self.sftp_pending_tab = None;
                self.open_sftp(tab_id, cx);
            }
        }
        if chrome {
            cx.notify();
        }
        out.len() > 64 * 1024
    }

    pub fn reconnect(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tab_mut(tab_id) {
            t.handle = None;
            t.status = SshStatus::Resolving;
            t.terminal.update(cx, |term, cx| term.write_local_notice("\r\n", cx));
        }
        self.start_tab_session(tab_id, cx);
        self.focus_active_terminal(window, cx);
    }

    /// A tab's squircle: its host's colour and icon as they are now (edits show up live).
    fn tab_look(&self, tab: &SshTab) -> (Option<Hsla>, SharedString) {
        let host = tab.host_id.and_then(|h| self.host(h));
        let color = host.and_then(|h| parse_color(h.color.as_deref())).or(tab.color);
        let glyph = host_glyph(host.and_then(|h| h.icon.as_deref()), host.and_then(|h| h.os.as_deref()));
        (color, SharedString::from(glyph.to_string()))
    }

    pub fn close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t.id == id) else { return };
        let x: f32 = self.tabs[..ix].iter().map(|t| tab_width(&t.title) + TAB_GAP).sum();
        if self.tab_drag.is_some_and(|d| d.id == id) {
            self.tab_drag = None;
        }
        let (color, glyph) = self.tab_look(&self.tabs[ix]);
        let tab = self.tabs.remove(ix);
        let w = tab_width(&tab.title);
        self.closing_tabs.push(ClosingTab { id: tab.id, title: tab.title.clone(), color, glyph, width: w, x });
        if self.sftp.as_ref().is_some_and(|s| s.tab_id == id) {
            self.sftp = None;
        }
        // Reject any host-key question this session still has open.
        let mut keep = std::collections::VecDeque::new();
        for p in self.host_keys.drain(..) {
            if p.source == KeySource::Tab(id) {
                p.reply.reject();
            } else {
                keep.push_back(p);
            }
        }
        self.host_keys = keep;
        drop(tab);
        if self.active_tab == Some(id) {
            self.active_tab = self
                .tabs
                .get(ix.min(self.tabs.len().saturating_sub(1)))
                .map(|t| t.id);
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab {
            self.close_tab(id, window, cx);
        }
    }

    pub fn close_all_sessions(&mut self, cx: &mut Context<Self>) {
        for p in self.host_keys.drain(..) {
            p.reply.reject();
        }
        self.tabs.clear();
        self.active_tab = None;
        self.sftp = None;
        self.forwards.clear();
        cx.notify();
    }

    pub fn select_tab_index(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let id = if ix == 8 { self.tabs.last() } else { self.tabs.get(ix) }.map(|t| t.id);
        if let Some(id) = id {
            self.activate_tab(id, window, cx);
        }
    }

    pub fn cycle_tab(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        // In SFTP with files open, the tabs to cycle are the file tabs.
        if self.view == SshView::Sftp && self.sftp_cycle_file(delta, cx) {
            return;
        }
        if self.tabs.is_empty() {
            return;
        }
        let cur = self
            .active_tab
            .and_then(|a| self.tabs.iter().position(|t| t.id == a))
            .unwrap_or(0) as i32;
        let n = self.tabs.len() as i32;
        let next = (cur + delta).rem_euclid(n) as usize;
        let id = self.tabs[next].id;
        self.activate_tab(id, window, cx);
    }

    /// Type a snippet into the active session.
    pub fn run_snippet_in_active(&mut self, snippet: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        let script = match self.item(snippet).map(|i| &i.item) {
            Some(VaultItem::Snippet(s)) => s.script.clone(),
            _ => return,
        };
        self.dropdown = None;
        let Some(h) = self.active().and_then(|t| t.handle.clone()) else {
            self.toast("Run failed: no connected session".into(), cx);
            return;
        };
        let mut bytes = script.replace("\r\n", "\n").replace('\n', "\r").into_bytes();
        if !bytes.ends_with(b"\r") {
            bytes.push(b'\r');
        }
        h.write(bytes);
        self.focus_active_terminal(window, cx);
    }

    pub fn run_snippet_in_tab(&mut self, snippet: ItemId, tab: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Some(tab);
        self.set_view(SshView::Terminal, window, cx);
        self.run_snippet_in_active(snippet, window, cx);
    }

    // -- Host keys and prompts ------------------------------------------------------------------

    pub fn answer_host_key(&mut self, trust: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.host_keys.pop_front() else { return };
        self.sheet_return = None;
        if !trust {
            p.reply.reject();
            self.focus_active_terminal(window, cx);
            cx.notify();
            return;
        }
        p.reply.trust();
        let info = p.info;
        let Some(vault_id) = self.target_vault() else { return };
        let stale: Vec<ItemId> = self
            .all_of(ItemKind::KnownHost)
            .filter(|i| matches!(&i.item, VaultItem::KnownHost(k) if k.host == info.host))
            .map(|i| i.id)
            .collect();
        let known = KnownHost {
            host: info.host.clone(),
            key_type: info.key_type.clone(),
            public_key: info.public_key.clone(),
            fingerprint: info.fingerprint.clone(),
            added_at: Some(chrono::Utc::now()),
        };
        self.vault_op(
            cx,
            "Saving the host key",
            move |v| async move {
                for id in stale {
                    v.delete_item(id).await?;
                }
                v.save_item(vault_id, None, VaultItem::KnownHost(known)).await
            },
            |_, _, _| {},
        );
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn answer_prompt(&mut self, submit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab else { return };
        let fields = [F::Prompt0, F::Prompt1, F::Prompt2, F::Prompt3];
        let answers: Vec<String> = match self.tab(id).and_then(|t| t.prompt.as_ref()) {
            // Exactly one answer per prompt (the sheet shows the first four).
            Some(p) => (0..p.prompts.len()).map(|i| fields.get(i).map(|f| self.val(*f, cx)).unwrap_or_default()).collect(),
            None => return,
        };
        self.clear(&fields, cx);
        if let Some(t) = self.tab_mut(id) {
            t.prompt = None;
            if submit && let Some(h) = &t.handle {
                h.answer_prompt(answers);
            }
        }
        if !submit {
            self.close_tab(id, window, cx);
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Whether the active tab is waiting on keyboard-interactive answers.
    pub fn active_prompt(&self) -> bool {
        self.active_tab.and_then(|id| self.tab(id)).is_some_and(|t| t.prompt.is_some())
    }

    /// The session sheet to show now, if any: host-key trust first, then a prompt.
    pub fn session_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Sheet> {
        let t = QubitTheme::of(cx);
        if !self.host_keys.is_empty() {
            // Keys go to the sheet, not the terminal behind it.
            self.focus_sheet(window, cx);
        }
        if let Some(p) = self.host_keys.front() {
            let changed = p.info.previous_fingerprint.clone();
            let info = p.info.clone();
            let label = p.label.clone();
            let fp_row = |label: &'static str, fp: String, danger: bool| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().text_size(px(11.5)).text_color(t.muted).child(label))
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(12.0))
                            .text_color(if danger { red() } else { t.ink })
                            .child(fp),
                    )
            };
            let body = div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .when(changed.is_some(), |d| {
                    d.child(
                        div()
                            .rounded(px(10.0))
                            .bg(red())
                            .px(px(12.0))
                            .py(px(10.0))
                            .flex()
                            .gap(px(9.0))
                            .child(div().flex_shrink_0().pt(px(1.0)).child(qubit_icon("alert-octagon", 16.0, gpui::white())))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .child("Someone may be intercepting this connection. Only continue if the server's key was replaced on purpose."),
                            ),
                    )
                })
                .child(
                    div()
                        .rounded(px(10.0))
                        .bg(t.pane)
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(qubit_icon("server", 13.0, t.muted))
                                .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(info.host.clone()))
                                .child(mono_pill(info.key_type.clone(), &t)),
                        )
                        .when_some(changed.clone(), |d, prev| d.child(fp_row("Trusted before", prev, true)))
                        .child(fp_row(if changed.is_some() { "Presented now" } else { "Fingerprint" }, info.fingerprint.clone(), false)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            btn("hk-reject", "Disconnect", None, Tone::Secondary, true, &t)
                                .flex_1()
                                .on_click(cx.listener(|this, _, window, cx| this.answer_host_key(false, window, cx))),
                        )
                        .child(
                            btn(
                                "hk-trust",
                                if changed.is_some() { "Trust new key" } else { "Trust" },
                                None,
                                if changed.is_some() { Tone::Danger } else { Tone::Create },
                                true,
                                &t,
                            )
                            .flex_1()
                            .on_click(cx.listener(|this, _, window, cx| this.answer_host_key(true, window, cx))),
                        ),
                );
            let (title, line) = if changed.is_some() {
                (format!("{label}'s host key changed"), "The server presented a different key than the one you trusted.".to_string())
            } else {
                (format!("Trust {label}?"), "First connection. Compare the fingerprint with the server's.".to_string())
            };
            return Some(Sheet::new(title).line(line).body(body).width(460.0));
        }

        let id = self.active_tab?;
        let p = self.tab(id)?.prompt.as_ref()?;
        let fields = [F::Prompt0, F::Prompt1, F::Prompt2, F::Prompt3];
        let prompts = p.prompts.clone();
        let title = if p.name.trim().is_empty() { "Authentication".to_string() } else { p.name.clone() };
        let line = p.instructions.clone();
        for (i, (_, echo)) in prompts.iter().enumerate().take(4) {
            let masked = !*echo;
            self.input(fields[i]).update(cx, |inp, cx| inp.set_masked(masked, cx));
        }
        if !prompts.is_empty() && !fields.iter().any(|f| self.is_focused(*f, window, cx)) {
            self.focus(F::Prompt0, window, cx);
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(prompts.iter().enumerate().take(4).map(|(i, (label, _))| {
                super::widgets::form_field(
                    label.trim_end_matches([':', ' ']).to_string(),
                    field(self.input(fields[i]), Some("lock"), None, self.is_focused(fields[i], window, cx), &t),
                    &t,
                )
            }))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        btn("prompt-cancel", "Disconnect", None, Tone::Secondary, true, &t)
                            .flex_1()
                            .on_click(cx.listener(|this, _, window, cx| this.answer_prompt(false, window, cx))),
                    )
                    .child(
                        btn("prompt-ok", "Continue", None, Tone::Primary, true, &t)
                            .flex_1()
                            .on_click(cx.listener(|this, _, window, cx| this.answer_prompt(true, window, cx))),
                    ),
            );
        let mut sheet = Sheet::new(title).body(body).width(420.0);
        if !line.trim().is_empty() {
            sheet = sheet.line(line);
        }
        Some(sheet)
    }

    // -- Host picker (⌘T) -----------------------------------------------------------------------

    pub fn picker_matches(&self) -> Vec<ItemId> {
        let q = self.picker_query.trim().to_ascii_lowercase();
        let mut hosts: Vec<(ItemId, bool)> = self
            .all_of(ItemKind::Host)
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => {
                    let hay = format!("{} {} {} {}", h.label, h.address, h.username, h.tags.join(" ")).to_ascii_lowercase();
                    (q.is_empty() || q.split_whitespace().all(|w| hay.contains(w)))
                        .then(|| (i.id, h.label.to_ascii_lowercase().starts_with(&q)))
                }
                _ => None,
            })
            .collect();
        let recent = &self.prefs.last_connected;
        hosts.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| recent.get(&b.0).cmp(&recent.get(&a.0)))
        });
        hosts.into_iter().map(|(id, _)| id).take(40).collect()
    }

    pub fn open_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_unlocked() {
            return;
        }
        self.open_modal(Modal::HostPicker, window, cx);
    }

    pub fn picker_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let matches = self.picker_matches();
        if let Some(id) = matches.get(self.picker_idx.min(matches.len().saturating_sub(1))).copied() {
            self.modal = None;
            self.connect(id, true, window, cx);
        }
    }

    pub fn sheet_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let matches = self.picker_matches();
        let sel = self.picker_idx.min(matches.len().saturating_sub(1));
        let sel_y = tween("ssh-picker-sel", sel as f32 * 36.0, Transition::MICRO, window);
        let status = self.host_session_status();
        let rows: Vec<AnyElement> = matches
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let h = self.host(*id)?.clone();
                let st = status.get(id).cloned();
                let id = *id;
                Some(
                    div()
                        .id(("ssh-picker-row", i))
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(i as f32 * 36.0))
                        .h(px(34.0))
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .rounded(px(9.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.modal = None;
                            this.connect(id, true, window, cx);
                        }))
                        .child(host_squircle(host_glyph(h.icon.as_deref(), h.os.as_deref()), parse_color(h.color.as_deref()), alpha(t.ink, 0.08), t.ink_soft, 22.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(resolve::display_name(&h)))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(t.muted).child(super::hosts::target_of(&h)))
                        .when_some(st, |d, s| d.child(status_dot(session_color(&s, &t), 7.0)))
                        .into_any_element(),
                )
            })
            .collect();
        let n = rows.len();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(40.0))
                    .px(px(14.0))
                    .rounded(px(999.0))
                    .bg(t.pane)
                    .child(qubit_icon("search", 15.0, t.muted))
                    .child(div().flex_1().min_w_0().child(self.input(F::PickerQuery).clone())),
            )
            .child(if n == 0 {
                div().p(px(12.0)).text_size(px(12.5)).text_color(t.muted).child("No hosts match.").into_any_element()
            } else {
                div()
                    .id("ssh-picker-list")
                    .max_h(px(36.0 * 9.0))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .relative()
                            .h(px(n as f32 * 36.0))
                            .child(div().absolute().left_0().right_0().top(px(sel_y)).h(px(34.0)).rounded(px(9.0)).bg(t.pane))
                            .children(rows),
                    )
                    .into_any_element()
            });
        let mut s = Sheet::new("New connection").body(body).width(520.0);
        s.footer = false;
        s
    }

    // -- Dragging tabs --------------------------------------------------------------------------

    fn begin_tab_drag(&mut self, id: u64, grab: f32, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t.id == id) else { return };
        let x: f32 = self.tabs[..ix].iter().map(|t| tab_width(&t.title) + TAB_GAP).sum();
        self.tab_drag = Some(TabDrag { id, grab, x });
        cx.notify();
    }

    /// Moves the dragged tab's left edge to `x` and reorders once its centre passes a neighbour's.
    fn drag_tab_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(mut drag) = self.tab_drag else { return };
        let Some(ix) = self.tabs.iter().position(|t| t.id == drag.id) else {
            self.tab_drag = None;
            return;
        };
        let w = tab_width(&self.tabs[ix].title);
        let total: f32 = self.tabs.iter().map(|t| tab_width(&t.title) + TAB_GAP).sum::<f32>() - TAB_GAP;
        drag.x = x.clamp(0.0, (total - w).max(0.0));
        let centre = drag.x + w / 2.0;
        let tab = self.tabs.remove(ix);
        let (mut slot, mut edge) = (0, 0.0);
        for t in &self.tabs {
            let tw = tab_width(&t.title);
            if centre > edge + tw / 2.0 {
                slot += 1;
            }
            edge += tw + TAB_GAP;
        }
        self.tabs.insert(slot, tab);
        self.tab_drag = Some(drag);
        cx.notify();
    }

    fn end_tab_drag(&mut self, cx: &mut Context<Self>) {
        if self.tab_drag.take().is_some() {
            cx.notify();
        }
    }

    // -- Rendering ------------------------------------------------------------------------------

    pub(crate) fn render_terminal(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let _ = enter;
        if self.tabs.is_empty() && self.closing_tabs.is_empty() {
            return qubit_obsidian_pane(&t)
                .size_full()
                .flex()
                .flex_col()
                .child(
                    empty_state(
                        "terminal",
                        "No open sessions",
                        Some(qubit_ui::keys("Pick a host to connect. ⌘T", "Pick a host to connect. Ctrl+Shift+T").into()),
                        Some(
                            btn("term-empty-new", "New connection", Some("plus"), Tone::Create, true, &t)
                                .on_click(cx.listener(|this, _, window, cx| this.open_host_picker(window, cx)))
                                .into_any_element(),
                        ),
                        &t,
                    )
                    .text_color(t.obsidian_ink),
                )
                .into_any_element();
        }

        // Every tab sits at a spring-driven x, so opening, closing and reordering slide the others
        // over with a little bounce; one highlight pill springs to whichever tab is active.
        let zoom = window.rem_size() / gpui::px(16.0);
        let drag = self.tab_drag;
        let active = self.active_tab;

        // Closing tabs shrink away in place, then drop.
        let mut finished = Vec::new();
        let closing: Vec<AnyElement> = self
            .closing_tabs
            .iter()
            .map(|c| {
                let p = spring_from(("ssh-tab-close", c.id as usize), 1.0, 0.0, Spring::SNAPPY, window).max(0.0);
                if p <= 0.02 {
                    finished.push(c.id);
                }
                div()
                    .absolute()
                    .top_0()
                    .left(px(c.x))
                    .w(px(c.width * p))
                    .h(px(TAB_H))
                    .overflow_hidden()
                    .opacity(p.min(1.0))
                    .child(tab_chip(c.title.clone(), c.color, c.glyph.clone(), t.obsidian_muted, &t))
                    .into_any_element()
            })
            .collect();
        self.closing_tabs.retain(|c| !finished.contains(&c.id));

        let mut slot_x = 0.0;
        let mut active_slot: Option<(f32, f32)> = None;
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(self.tabs.len());
        let mut dragged: Option<AnyElement> = None;
        let weak = cx.entity().downgrade();
        for tab in &self.tabs {
            let id = tab.id;
            let is_active = active == Some(id);
            let w = tab_width(&tab.title);
            let my_slot = slot_x;
            slot_x += w + TAB_GAP;
            let held = drag.filter(|d| d.id == id);
            let x_key = ("ssh-tab-x", id as usize);
            let x = match held {
                Some(d) => {
                    spring_track(x_key, d.x, window);
                    d.x
                }
                None => spring_from(x_key, my_slot, my_slot, Spring::BOUNCY, window),
            };
            if is_active {
                active_slot = Some((x, w));
            }
            // Grows in from nothing with a small overshoot.
            let open = spring_from(("ssh-tab-open", id as usize), 0.0, 1.0, Spring::BOUNCY, window).max(0.0);
            let dot = session_color(&tab.status, &t);
            let needs_attention = tab.prompt.is_some() || self.host_keys.iter().any(|k| k.source == KeySource::Tab(id));
            let latency = tab.latency.map(|d| format!("{} ms", d.as_millis()));
            let (color, glyph) = self.tab_look(tab);
            let weak = weak.clone();
            let el = div()
                .id(("ssh-tab", id as usize))
                .group("ssh-tab")
                .absolute()
                .top_0()
                .left(px(x))
                .w(px(w * open))
                .h(px(TAB_H))
                .overflow_hidden()
                .opacity(open.min(1.0))
                .rounded(px(999.0))
                .when(held.is_some(), |d| raised(d, 1.6, zoom, &t))
                .when(held.is_none() && !is_active, |d| d.hover(|s| s.bg(alpha(t.obsidian_ink, 0.06))))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| this.activate_tab(id, window, cx)))
                .on_mouse_up(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)))
                .on_drag(DraggedSshTab, move |_, offset, _window, cx| {
                    let grab = offset.x / gpui::px(1.0) / zoom;
                    let _ = weak.update(cx, |s, cx| s.begin_tab_drag(id, grab, cx));
                    cx.new(|_| gpui::EmptyView)
                })
                .child(
                    div()
                        .w(px(w))
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .pl(px(5.0))
                        .pr(px(5.0))
                        .child(tab_icon(&glyph, color, Some(if needs_attention { t.accent } else { dot }), &t))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(FONT_SANS)
                                .text_size(px(12.0))
                                .font_weight(if is_active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                .text_color(if is_active { t.obsidian_ink } else { t.obsidian_muted })
                                .child(tab.title.clone()),
                        )
                        .when_some(latency, |d, l| {
                            d.child(div().text_size(px(10.5)).text_color(t.obsidian_muted).flex_shrink_0().child(l))
                        })
                        .child(
                            div()
                                .id(("ssh-tab-x", id as usize))
                                .size(px(20.0))
                                .rounded(px(999.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.14)))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(id, window, cx);
                                }))
                                .child(qubit_icon("x", 11.0, t.obsidian_muted)),
                        ),
                )
                .into_any_element();
            // The held tab paints last, above the ones sliding under it.
            if held.is_some() {
                dragged = Some(el);
            } else {
                tabs.push(el);
            }
        }
        let strip_w = spring("ssh-tab-strip-w", (slot_x - TAB_GAP).max(0.0), Spring::BOUNCY, window);
        // While the active tab is held it draws its own raised pill, glued to the pointer; the
        // indicator just tracks it (no spring, so nothing trails behind) and takes over on release.
        let held_active = drag.is_some_and(|d| Some(d.id) == active);
        let indicator = active_slot.and_then(|(x, w)| {
            if held_active {
                spring_track("ssh-tab-ind-x", x, window);
                spring_track("ssh-tab-ind-w", w, window);
                return None;
            }
            let ix = spring("ssh-tab-ind-x", x, Spring::BOUNCY, window);
            let iw = spring("ssh-tab-ind-w", w, Spring::BOUNCY, window);
            Some(
                div()
                    .absolute()
                    .top_0()
                    .left(px(ix))
                    .w(px(iw.max(0.0)))
                    .h(px(TAB_H))
                    .rounded(px(999.0))
                    .map(|d| raised(d, 1.0, zoom, &t))
                    .into_any_element(),
            )
        });

        let snippets_open = self.dropdown == Some(Dropdown::TerminalSnippets);
        let snippet_menu = if snippets_open { Some(self.snippet_menu(window, cx)) } else { None };
        let active_tab = self.active();
        let term = active_tab.map(|a| a.terminal.clone());
        let status = active_tab.map(|a| a.status.clone());
        let active_id = active_tab.map(|a| a.id);
        let is_scrolled = term.as_ref().is_some_and(|e| e.read(cx).is_scrolled_up());
        // A short, shallow dip on switching sessions: enough to read as a change, never a flash.
        let switch_p = tween_from(("ssh-term-switch", active_id.unwrap_or(0) as usize), 0.0, 1.0, Transition::ms(160, Ease::OUT), window);

        let overlay: Option<AnyElement> = match (status, active_id) {
            (Some(SshStatus::Connected), _) | (None, _) => None,
            (Some(SshStatus::Disconnected(_)), Some(id)) => Some(
                obsidian_pill("ssh-reconnect", "refresh", "Reconnect", &t)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.reconnect(id, window, cx)))
                    .into_any_element(),
            ),
            (Some(s), _) => Some(
                div()
                    .h(px(28.0))
                    .px(px(11.0))
                    .rounded(px(999.0))
                    .bg(alpha(t.obsidian_ink, 0.10))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(qubit_spinner(12.0, t.obsidian_ink, window, cx))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.obsidian_ink)
                            .child(format!("{}…", s.label())),
                    )
                    .into_any_element(),
            ),
        };

        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            // A drag let go outside the strip still ends (and the tab springs home).
            .when(drag.is_some(), |d| {
                d.capture_any_mouse_up(cx.listener(|this, _, _, cx| this.end_tab_drag(cx)))
            })
            .child(
                tab_well(&t)
                    .child(
                        div()
                            .id("ssh-tab-strip")
                            .flex_1()
                            .min_w_0()
                            .h(px(TAB_H))
                            .overflow_x_scroll()
                            .child(
                                div()
                                    .relative()
                                    .h(px(TAB_H))
                                    .w(px(strip_w + TAB_GAP + 30.0))
                                    // Positions come from the strip's own bounds, which move with its
                                    // scroll, so a scrolled strip needs no correction.
                                    .on_drag_move(cx.listener(move |this, e: &gpui::DragMoveEvent<DraggedSshTab>, _, cx| {
                                        let Some(d) = this.tab_drag else { return };
                                        let local = (e.event.position.x - e.bounds.origin.x) / gpui::px(1.0) / zoom;
                                        this.drag_tab_to(local - d.grab, cx);
                                    }))
                                    .on_drop(cx.listener(|this, _: &DraggedSshTab, _, cx| this.end_tab_drag(cx)))
                                    .children(indicator)
                                    .children(closing)
                                    .children(tabs)
                                    .children(dragged)
                                    .child(
                                        div().absolute().top_0().left(px(strip_w + TAB_GAP)).h(px(TAB_H)).flex().items_center().child(
                                            obsidian_icon("ssh-tab-new", "plus", &t)
                                                .on_click(cx.listener(|this, _, window, cx| this.open_host_picker(window, cx))),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(
                                obsidian_pill("ssh-snippets-btn", "code", "Snippets", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_dropdown(Dropdown::TerminalSnippets, cx))),
                            )
                            .when_some(snippet_menu, |d, m| d.child(m)),
                    )
                    .when_some(active_id, |d, id| {
                        d.child(
                            obsidian_pill("ssh-sftp-btn", "folder", "SFTP", &t)
                                .flex_shrink_0()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_view(SshView::Sftp, window, cx);
                                    this.open_sftp(id, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .opacity(0.82 + 0.18 * switch_p)
                    .when_some(term, |d, term| d.child(term))
                    .when(is_scrolled, |d| {
                        let id = active_id;
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(12.0))
                                .right(px(12.0))
                                .child(
                                    obsidian_pill("ssh-live", "arrow-down", "Live", &t)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(tab) = id.and_then(|i| this.tab(i)) {
                                                tab.terminal.update(cx, |t, cx| t.scroll_to_bottom(cx));
                                            }
                                            this.focus_active_terminal(window, cx);
                                        })),
                                ),
                        )
                    })
                    .when_some(overlay.filter(|_| !is_scrolled), |d, o| {
                        d.child(div().absolute().bottom(px(12.0)).right(px(12.0)).occlude().child(o))
                    }),
            )
            .into_any_element()
    }

    fn snippet_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let rows: Vec<(ItemId, String, String)> = self
            .all_of(ItemKind::Snippet)
            .filter_map(|i| match &i.item {
                VaultItem::Snippet(s) => Some((i.id, s.label.clone(), s.script.lines().next().unwrap_or("").to_string())),
                _ => None,
            })
            .collect();
        let mut children: Vec<AnyElement> = rows
            .into_iter()
            .map(|(id, label, first)| {
                super::widgets::menu_option(
                    SharedString::from(format!("term-snip-{id}")),
                    "code",
                    None,
                    label,
                    Some(first.into()),
                    false,
                    &t,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run_snippet_in_active(id, window, cx)))
                .into_any_element()
            })
            .collect();
        if children.is_empty() {
            children.push(div().p(px(10.0)).text_size(px(12.0)).text_color(t.muted).child("No snippets yet.").into_any_element());
        }
        self.dropdown_menu(Dropdown::TerminalSnippets, 320.0, 32.0, children, window, cx)
    }
}

pub fn tab_width(title: &str) -> f32 {
    (title.chars().count() as f32 * 7.0 + 96.0).clamp(120.0, TAB_W)
}

fn tab_chip(title: SharedString, color: Option<Hsla>, glyph: SharedString, fg: Hsla, t: &QubitTheme) -> impl IntoElement {
    div()
        .h_full()
        .flex()
        .items_center()
        .gap(px(7.0))
        .pl(px(6.0))
        .child(tab_icon(&glyph, color, None, t))
        .child(div().truncate().text_size(px(12.0)).text_color(fg).child(title))
}

/// The inset strip tabs sit in, along the top of an obsidian pane.
pub(crate) fn tab_well(t: &QubitTheme) -> gpui::Div {
    div()
        .mx(px(10.0))
        .mt(px(10.0))
        .p(px(3.0))
        .rounded(px(999.0))
        // Pressed into the pane: darkest under the top lip, a faint lit edge along the bottom.
        .bg(gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(hex(0x060607), 0.0),
            gpui::linear_color_stop(t.obsidian_code, 0.55),
        ))
        .border_b_1()
        .border_color(alpha(t.obsidian_ink, 0.07))
        .flex()
        .items_center()
        .gap(px(4.0))
}

/// A pill that pops up out of the inset strip: lit from above, with a soft shadow.
/// `lift` scales the shadow (the held tab floats higher than the active one).
pub(crate) fn raised<E: Styled>(d: E, lift: f32, zoom: f32, t: &QubitTheme) -> E {
    let z = |v: f32| gpui::px(v * zoom);
    // Solid, pre-mixed onto the strip: a tab held over another must hide it, not show it through.
    d.bg(gpui::linear_gradient(
        180.0,
        gpui::linear_color_stop(qubit_ui::mix(t.obsidian_code, t.obsidian_ink, 0.20), 0.0),
        gpui::linear_color_stop(qubit_ui::mix(t.obsidian_code, t.obsidian_ink, 0.09), 1.0),
    ))
    .shadow(vec![
        gpui::BoxShadow {
            inset: false,
            color: alpha(hex(0x000000), 0.5),
            offset: gpui::point(z(0.0), z(1.0)),
            blur_radius: z(2.0),
            spread_radius: z(0.0),
        },
        gpui::BoxShadow {
            inset: false,
            color: alpha(hex(0x000000), 0.32 * lift.min(1.3)),
            offset: gpui::point(z(0.0), z(3.0 * lift)),
            blur_radius: z(8.0 * lift),
            spread_radius: z(-1.0),
        },
    ])
}

/// The host's squircle in a tab, the session's status dot tucked on its corner.
pub(crate) fn tab_icon(glyph: &str, color: Option<Hsla>, status: Option<Hsla>, t: &QubitTheme) -> gpui::Div {
    div()
        .relative()
        .flex_shrink_0()
        .child(host_squircle(glyph, color, alpha(t.obsidian_ink, 0.13), t.obsidian_ink, 20.0))
        .when_some(status, |d, c| {
            d.child(
                div()
                    .absolute()
                    .right(px(-2.5))
                    .bottom(px(-2.5))
                    .size(px(9.0))
                    .rounded(px(999.0))
                    .border_2()
                    .border_color(hex(0x1b1b1e))
                    .bg(c),
            )
        })
}

pub fn obsidian_pill(id: &'static str, icon: &'static str, label: &'static str, t: &QubitTheme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(999.0))
        .bg(alpha(t.obsidian_ink, 0.10))
        .hover(|s| s.bg(alpha(t.obsidian_ink, 0.16)))
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.obsidian_ink)
        .child(qubit_icon(icon, 12.0, t.obsidian_ink))
        .child(label)
}

pub(crate) fn obsidian_icon(id: &'static str, icon: &'static str, t: &QubitTheme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(26.0))
        .flex_shrink_0()
        .rounded(px(999.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(alpha(t.obsidian_ink, 0.12)))
        .child(qubit_icon(icon, 13.0, t.obsidian_muted))
}

#[allow(dead_code)]
fn _instant(_: Instant) {}
