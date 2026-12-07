//! Centered sheets (fade in and out), anchored dropdown menus, and the overlay layer the root
//! workspace paints above everything (modals, host-key trust, keyboard-interactive prompts,
//! the host context menu).

use super::widgets::{Tone, btn, menu_panel};
use super::{Dropdown, F, SshWorkspace};
use gpui::{
    AnyElement, Context, FontWeight, MouseButton, SharedString, Window, anchored, deferred, div,
    prelude::*,
};
use qubit_model::{AccessPolicy, ForwardKind, Invite, ItemId, KeyAlgorithm, KnownHost, Member, Role};
use qubit_ssh::ImportedHost;
use qubit_ui::{QubitTheme, Transition, alpha, qubit_icon, spx as px, tween, tween_from};
use std::collections::HashSet;
use std::time::Instant;

// Enter and Escape on a sheet whose focus isn't in one of its text fields (a field handles its
// own Enter and Escape).
gpui::actions!(ssh_sheet, [SheetConfirm, SheetCancel]);

/// The key context sheets carry, for the bindings above.
pub const SHEET_CONTEXT: &str = "SshSheet";

#[derive(Clone, Debug)]
pub enum Modal {
    HostPicker,
    GenerateKey { algorithm: KeyAlgorithm },
    ImportKey,
    Identity { id: Option<ItemId>, key: Option<ItemId> },
    Snippet { id: Option<ItemId> },
    Forward { id: Option<ItemId>, kind: ForwardKind, host: Option<ItemId>, auto_start: bool },
    Invite { role: Role },
    InviteCreated(Invite),
    ConfirmMember(Member),
    RemoveMember(Member),
    ConfirmDelete { id: ItemId, title: String },
    ImportConfig { hosts: Vec<ImportedHost>, selected: HashSet<usize>, error: Option<String> },
    ImportKnownHosts { entries: Vec<KnownHost>, selected: HashSet<usize>, error: Option<String> },
    SftpName { mkdir: bool, from: Option<String> },
    SftpDelete { items: Vec<(String, bool)> },
    SftpDiscard { id: u64, name: String },
    NewVault,
    NewOrg,
    JoinOrg,
    NewGroup,
    Policy { policy: AccessPolicy },
    Totp { url: String, secret: String },
    RunSnippet { id: ItemId },
    ConfirmSignOut,
}

/// What a sheet shows: title, one optional line, body, and its buttons.
pub struct Sheet {
    pub title: SharedString,
    pub line: Option<SharedString>,
    pub body: Option<AnyElement>,
    pub primary: Option<(SharedString, Tone, bool)>,
    pub cancel: SharedString,
    pub width: f32,
    pub busy: bool,
    /// Cancel / primary buttons at the bottom (off for sheets that carry their own).
    pub footer: bool,
}

impl Sheet {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            line: None,
            body: None,
            primary: None,
            cancel: "Cancel".into(),
            width: 440.0,
            busy: false,
            footer: true,
        }
    }
    pub fn line(mut self, l: impl Into<SharedString>) -> Self {
        self.line = Some(l.into());
        self
    }
    pub fn body(mut self, b: impl IntoElement) -> Self {
        self.body = Some(b.into_any_element());
        self
    }
    pub fn primary(mut self, label: impl Into<SharedString>, tone: Tone, enabled: bool) -> Self {
        self.primary = Some((label.into(), tone, enabled));
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
}

impl SshWorkspace {
    pub fn open_modal(&mut self, m: Modal, window: &mut Window, cx: &mut Context<Self>) {
        self.attempted = false;
        self.dropdown = None;
        self.context_menu = None;
        let focus = match &m {
            Modal::HostPicker => {
                self.picker_idx = 0;
                self.picker_query.clear();
                self.set_val(F::PickerQuery, "", cx);
                Some(F::PickerQuery)
            }
            Modal::GenerateKey { .. } => {
                self.clear(&[F::KLabel, F::KPassphrase], cx);
                Some(F::KLabel)
            }
            Modal::ImportKey => {
                self.clear(&[F::KLabel, F::KPrivate, F::KPassphrase], cx);
                Some(F::KLabel)
            }
            Modal::Identity { id, .. } => {
                self.prefill_identity(*id, cx);
                Some(F::ILabel)
            }
            Modal::Snippet { id } => {
                self.prefill_snippet(*id, cx);
                Some(F::SLabel)
            }
            Modal::Forward { id, .. } => {
                self.prefill_forward(*id, cx);
                Some(F::FLabel)
            }
            Modal::Invite { .. } => {
                self.clear(&[F::InvEmail], cx);
                Some(F::InvEmail)
            }
            Modal::SftpName { from, .. } => {
                let name = from
                    .as_deref()
                    .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
                    .unwrap_or_default();
                self.set_val(F::Name, &name, cx);
                Some(F::Name)
            }
            Modal::JoinOrg => {
                self.clear(&[F::InviteLink], cx);
                Some(F::InviteLink)
            }
            Modal::NewVault | Modal::NewOrg | Modal::NewGroup => {
                self.clear(&[F::Name], cx);
                Some(F::Name)
            }
            Modal::Policy { policy } => {
                self.set_val(F::PName, &policy.name, cx);
                self.set_val(F::PPrincipals, &policy.principals.join(", "), cx);
                self.set_val(F::PHosts, &policy.host_patterns.join(", "), cx);
                let hours = (policy.max_ttl_secs as f32 / 3600.0).max(1.0);
                self.set_val(F::PTtl, &format!("{}", hours.round() as u32), cx);
                Some(F::PName)
            }
            Modal::Totp { .. } => {
                self.clear(&[F::TotpCode], cx);
                Some(F::TotpCode)
            }
            _ => None,
        };
        self.modal = Some(m);
        self.modal_gen = self.modal_gen.wrapping_add(1);
        match focus {
            Some(f) => self.focus(f, window, cx),
            // No field to type in: the sheet itself takes the keys, so Enter and Escape reach it.
            None => self.focus_sheet(window, cx),
        }
        cx.notify();
    }

    /// Give the open sheet the keyboard, remembering where focus was.
    pub fn focus_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sheet_focus.is_focused(window) {
            self.sheet_return = window.focused(cx);
            window.focus(&self.sheet_focus, cx);
        }
    }

    /// Hand focus back from a closed sheet to where it was.
    pub fn unfocus_sheet(&mut self, window: &mut Window, cx: &mut gpui::App) {
        if let Some(back) = self.sheet_return.take()
            && self.sheet_focus.is_focused(window)
        {
            window.focus(&back, cx);
        }
    }

    pub fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.modal.take() {
            self.last_modal = Some(m);
        }
        self.unfocus_sheet(window, cx);
        self.dropdown = None;
        if self.view == super::SshView::Terminal {
            self.focus_active_terminal(window, cx);
        }
        cx.notify();
    }

    /// Enter on a sheet: trust a first-seen host key, send prompt answers, or submit the modal.
    /// A changed host key takes a click, never a stray Enter.
    pub fn sheet_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.host_keys.front() {
            if p.info.previous_fingerprint.is_none() {
                self.answer_host_key(true, window, cx);
            }
        } else if self.active_prompt() {
            self.answer_prompt(true, window, cx);
        } else {
            self.modal_submit(window, cx);
        }
    }

    /// Escape on a sheet: disconnect from a host-key or prompt sheet, or close the modal.
    pub fn sheet_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.host_keys.is_empty() {
            self.answer_host_key(false, window, cx);
        } else if self.active_prompt() {
            self.answer_prompt(false, window, cx);
        } else {
            self.close_modal(window, cx);
        }
    }

    pub fn modal_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.modal.clone() else {
            return;
        };
        self.attempted = true;
        match m {
            Modal::HostPicker => self.picker_confirm(window, cx),
            Modal::GenerateKey { algorithm } => self.submit_generate_key(algorithm, window, cx),
            Modal::ImportKey => self.submit_import_key(window, cx),
            Modal::Identity { id, key } => self.submit_identity(id, key, window, cx),
            Modal::Snippet { id } => self.submit_snippet(id, window, cx),
            Modal::Forward { id, kind, host, auto_start } => {
                self.submit_forward(id, kind, host, auto_start, window, cx)
            }
            Modal::Invite { role } => self.submit_invite(role, window, cx),
            Modal::InviteCreated(_) => self.close_modal(window, cx),
            Modal::ConfirmMember(m) => self.submit_confirm_member(m, window, cx),
            Modal::RemoveMember(m) => self.submit_remove_member(m, window, cx),
            Modal::ConfirmDelete { id, .. } => {
                self.delete_item(id, cx);
                self.close_modal(window, cx);
            }
            Modal::ImportConfig { hosts, selected, .. } => {
                self.submit_import_config(hosts, selected, window, cx)
            }
            Modal::ImportKnownHosts { entries, selected, .. } => {
                self.submit_import_known_hosts(entries, selected, window, cx)
            }
            Modal::SftpName { mkdir, from } => self.submit_sftp_name(mkdir, from, window, cx),
            Modal::SftpDelete { items } => {
                self.sftp_remove(items, cx);
                self.close_modal(window, cx);
            }
            Modal::SftpDiscard { id, .. } => {
                self.sftp_drop_file(id, cx);
                self.close_modal(window, cx);
            }
            Modal::NewVault => self.submit_new_vault(window, cx),
            Modal::NewOrg => self.submit_new_org(window, cx),
            Modal::JoinOrg => self.submit_join_org(window, cx),
            Modal::NewGroup => self.submit_new_group(window, cx),
            Modal::Policy { policy } => self.submit_policy(policy, window, cx),
            Modal::Totp { .. } => self.submit_totp(window, cx),
            Modal::RunSnippet { .. } => {}
            Modal::ConfirmSignOut => {
                self.close_modal(window, cx);
                self.sign_out(cx);
            }
        }
        cx.notify();
    }

    fn sheet_for(&mut self, m: &Modal, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        match m.clone() {
            Modal::HostPicker => self.sheet_host_picker(window, cx),
            Modal::GenerateKey { algorithm } => self.sheet_generate_key(algorithm, window, cx),
            Modal::ImportKey => self.sheet_import_key(window, cx),
            Modal::Identity { id, key } => self.sheet_identity(id, key, window, cx),
            Modal::Snippet { id } => self.sheet_snippet(id, window, cx),
            Modal::Forward { id, kind, host, auto_start } => {
                self.sheet_forward(id, kind, host, auto_start, window, cx)
            }
            Modal::Invite { role } => self.sheet_invite(role, window, cx),
            Modal::InviteCreated(inv) => self.sheet_invite_created(inv, cx),
            Modal::ConfirmMember(m) => self.sheet_confirm_member(m, cx),
            Modal::RemoveMember(m) => Sheet::new(format!("Remove {}?", display_member(&m)))
                .line("Their access ends now, and every vault key they could read rotates.")
                .primary("Remove member", Tone::Danger, true)
                .width(400.0),
            Modal::ConfirmDelete { title, .. } => Sheet::new(format!("Delete {title}?"))
                .line("It's removed from the vault on every device.")
                .primary("Delete", Tone::Danger, true)
                .width(400.0),
            Modal::ImportConfig { hosts, selected, error } => {
                self.sheet_import_config(hosts, selected, error, cx)
            }
            Modal::ImportKnownHosts { entries, selected, error } => {
                self.sheet_import_known_hosts(entries, selected, error, cx)
            }
            Modal::SftpName { mkdir, .. } => self.sheet_sftp_name(mkdir, window, cx),
            Modal::SftpDelete { items } => self.sheet_sftp_delete(&items),
            Modal::SftpDiscard { name, .. } => Sheet::new(format!("Close {name}?"))
                .line("Your unsaved changes are lost.")
                .primary("Discard", Tone::Danger, true)
                .width(400.0),
            Modal::NewVault => self.sheet_name("New vault", "Create", window, cx),
            Modal::NewOrg => self.sheet_name("New organization", "Create", window, cx),
            Modal::JoinOrg => self.sheet_join_org(window, cx),
            Modal::NewGroup => self.sheet_name("New group", "Create", window, cx),
            Modal::Policy { policy } => self.sheet_policy(policy, window, cx),
            Modal::Totp { url, secret } => self.sheet_totp(url, secret, window, cx),
            Modal::RunSnippet { id } => self.sheet_run_snippet(id, cx),
            Modal::ConfirmSignOut => Sheet::new("Sign out?")
                .line(qubit_ui::keys("This Mac's copy of the vault is erased. Synced data stays on the server.", "This PC's copy of the vault is erased. Synced data stays on the server."))
                .primary("Sign out", Tone::Danger, true)
                .width(400.0),
        }
    }

    fn sheet_name(&mut self, title: &'static str, cta: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let err = self.err(F::Name, |v| super::validate::required(v, "a name"), cx);
        let ok = super::validate::required(&self.val(F::Name, cx), "").is_none();
        Sheet::new(title)
            .body(super::widgets::field(self.input(F::Name), None, err, self.is_focused(F::Name, window, cx), &t))
            .primary(cta, Tone::Create, ok)
            .width(380.0)
    }

    /// Everything painted above the app: sheets, session sheets, the host context menu.
    pub fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let mut layer = div().absolute().inset_0().flex();
        let mut any = false;

        // Host-key trust and keyboard-interactive prompts win over everything else.
        if let Some(sheet) = self.session_sheet(window, cx) {
            layer = layer.child(self.sheet_frame(sheet, "ssh-session-sheet", 1.0, true, window, cx));
            any = true;
        } else {
            let open = self.modal.is_some();
            let p = tween("ssh-modal-p", if open { 1.0 } else { 0.0 }, Transition::OVERLAY, window);
            if !open && p <= 0.01 {
                self.last_modal = None;
            }
            let shown = self.modal.clone().or_else(|| self.last_modal.clone());
            if let (Some(m), true) = (shown, p > 0.01) {
                let sheet = self.sheet_for(&m, window, cx);
                layer = layer.child(self.sheet_frame(sheet, "ssh-modal", p, open, window, cx));
                any = true;
            }
        }

        if let Some((x, y)) = self.sftp.as_ref().and_then(|s| s.menu).filter(|_| self.view == super::SshView::Sftp) {
            layer = layer.child(self.render_sftp_menu(x, y, window, cx));
            any = true;
        }

        if let Some((host_id, x, y)) = self.context_menu {
            layer = layer.child(self.render_host_context_menu(host_id, x, y, window, cx));
            any = true;
        }

        if !any {
            return div().into_any_element();
        }
        let _ = t;
        layer.into_any_element()
    }

    fn sheet_frame(
        &mut self,
        sheet: Sheet,
        id: &'static str,
        p: f32,
        interactive: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let session = id == "ssh-session-sheet";
        let primary_enabled = sheet.primary.as_ref().is_some_and(|(_, _, e)| *e) && !sheet.busy;
        let footer = sheet.footer && !session;
        div()
            .id(id)
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.36 * p))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(110.0))
            .when(interactive, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if !session {
                            this.close_modal(window, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("{id}-card")))
                    .w(px(sheet.width))
                    .opacity(p)
                    .mt(px((1.0 - p) * 8.0))
                    .bg(t.popover)
                    .border_1()
                    .border_color(t.rule)
                    .rounded(t.pane_radius)
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .when(interactive, |d| {
                        d.track_focus(&self.sheet_focus)
                            .key_context(SHEET_CONTEXT)
                            .on_action(cx.listener(|this, _: &SheetConfirm, window, cx| this.sheet_confirm(window, cx)))
                            .on_action(cx.listener(|this, _: &SheetCancel, window, cx| this.sheet_cancel(window, cx)))
                    })
                    .when(!sheet.title.is_empty(), |d| d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .line_height(px(21.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(sheet.title.clone()),
                            )
                            .when_some(sheet.line.clone(), |d, l| {
                                d.child(div().text_size(px(12.5)).text_color(t.muted).child(l))
                            }),
                    ))
                    .when_some(sheet.body, |d, b| d.child(b))
                    .when(footer, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(
                                    btn(
                                        SharedString::from(format!("{id}-cancel")),
                                        sheet.cancel.clone(),
                                        None,
                                        Tone::Secondary,
                                        true,
                                        &t,
                                    )
                                    .flex_1()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_modal(window, cx);
                                    })),
                                )
                                .when_some(sheet.primary.clone(), |d, (label, tone, _)| {
                                    d.child(
                                        btn(
                                            SharedString::from(format!("{id}-primary")),
                                            label,
                                            None,
                                            tone,
                                            primary_enabled,
                                            &t,
                                        )
                                        .flex_1()
                                        .when(primary_enabled, |b| {
                                            b.on_click(cx.listener(|this, _, window, cx| {
                                                this.modal_submit(window, cx);
                                            }))
                                        }),
                                    )
                                }),
                        )
                    })
            )
            .into_any_element()
    }

    /// Open, or close if it is already open (ignores the click that just closed it).
    pub fn toggle_dropdown(&mut self, dd: Dropdown, cx: &mut Context<Self>) {
        if self.dropdown == Some(dd) {
            self.dropdown = None;
        } else if self
            .dropdown_closed
            .is_some_and(|(d, at)| d == dd && at.elapsed().as_millis() < 250)
        {
            self.dropdown_closed = None;
        } else {
            self.dropdown = Some(dd);
            self.dropdown_gen = self.dropdown_gen.wrapping_add(1);
        }
        cx.notify();
    }

    /// Menu anchored under its trigger; place it as a child of a `relative()` wrapper.
    pub fn dropdown_menu(
        &self,
        dd: Dropdown,
        width: f32,
        top: f32,
        children: Vec<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let p = tween_from(("ssh-dd-in", self.dropdown_gen), 0.0, 1.0, Transition::OVERLAY, window);
        div()
            .absolute()
            .top(px(top))
            .left_0()
            .child(
                deferred(
                    anchored().snap_to_window_with_margin(gpui::px(8.0)).child(
                        menu_panel(&t)
                            .id(SharedString::from(format!("ssh-dd-{dd:?}")))
                            .occlude()
                            .w(px(width))
                            .opacity(p)
                            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                                if this.dropdown == Some(dd) {
                                    this.dropdown = None;
                                    this.dropdown_closed = Some((dd, Instant::now()));
                                    cx.notify();
                                }
                            }))
                            .child(qubit_ui::menu_scroll(SharedString::from(format!("ssh-dd-scroll-{dd:?}")), 328.0, children, &t)),
                    ),
                )
                .with_priority(2),
            )
            .into_any_element()
    }
}

pub fn display_member(m: &Member) -> String {
    if m.name.trim().is_empty() {
        m.email.clone()
    } else {
        m.name.clone()
    }
}

/// Grey info row used inside sheets (icon, text).
pub fn note(icon: &'static str, text: impl Into<SharedString>, t: &QubitTheme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(qubit_icon(icon, 13.0, t.muted))
        .child(div().text_size(px(12.0)).text_color(t.ink_soft).child(text.into()))
}
