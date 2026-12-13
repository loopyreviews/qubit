//! Organization area: members (roles, confirm by key fingerprint, invite, remove), vaults,
//! access policies, the SSH certificate authority, and the audit log.

use super::modal::{Modal, Sheet, display_member, note};
use super::widgets::{
    Tone, ago, avatar, badge, btn, code_block, copy_btn, empty_state, field, form_field, green,
    icon_btn, left, list_page, list_row, choice_option, menu_option, menu_row, mono_pill, page_header, role_badge,
    row_settle, row_title, search_field, section_title, you_badge,
};
use super::{Dropdown, F, QUBIT_CLOUD_URL, SshView, SshWorkspace, validate};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_model::{AccessPolicy, AuditEvent, Invite, Member, MemberStatus, Org, OrgId, Role, VaultOwner};
use qubit_ui::{Ease, FONT_MONO, QubitTheme, Transition, qubit_icon, spx as px, tween_on_change};
use uuid::Uuid;

#[derive(Default)]
pub struct OrgData {
    pub orgs: Vec<Org>,
    pub active: Option<OrgId>,
    pub members: Vec<Member>,
    pub invites: Vec<Invite>,
    pub policies: Vec<AccessPolicy>,
    pub audit: Vec<AuditEvent>,
    pub ca_key: Option<String>,
    pub ca_error: Option<String>,
    pub loaded_for: Option<OrgId>,
    /// A fetch of the org list, or of the active org's members/policies/audit, is in flight.
    pub orgs_loading: bool,
    pub details_loading: bool,
}

const INVITE_ROLES: [(Role, &str); 3] = [
    (Role::Admin, "Manages members, vaults and policies"),
    (Role::Member, "Uses shared hosts and keys"),
    (Role::ReadOnly, "Connects, can't change anything"),
];

impl SshWorkspace {
    pub fn active_org(&self) -> Option<&Org> {
        self.org.active.and_then(|id| self.org.orgs.iter().find(|o| o.id == id))
    }

    fn my_org_role(&self) -> Role {
        self.active_org().map(|o| o.my_role).unwrap_or(Role::ReadOnly)
    }

    /// The active org's details haven't arrived yet: its pages draw skeletons, not "No events yet".
    fn org_details_pending(&self) -> bool {
        self.org.details_loading && self.org.loaded_for != self.org.active
    }

    pub fn load_orgs(&mut self, cx: &mut Context<Self>) {
        self.org.orgs_loading = true;
        self.with_vault(cx, |v| async move { v.orgs().await }, |s, res, cx| {
            s.org.orgs_loading = false;
            let orgs = match res {
                Ok(orgs) => orgs,
                Err(e) => {
                    s.toast(format!("Loading organizations failed: {e:#}"), cx);
                    cx.notify();
                    return;
                }
            };
            s.org.orgs = orgs;
            if s.org.active.is_none_or(|a| !s.org.orgs.iter().any(|o| o.id == a)) {
                s.org.active = s.org.orgs.first().map(|o| o.id);
            }
            if s.view.is_org() {
                s.load_org_details(cx);
            }
            cx.notify();
        });
    }

    pub fn load_org_details(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.active else { return };
        if self.demo && self.org.loaded_for == Some(org) {
            return;
        }
        self.org.details_loading = true;
        self.with_vault(
            cx,
            move |v| async move {
                let members = v.members(org).await?;
                let invites = v.pending_invites(org).await.unwrap_or_default();
                let policies = v.access_policies(org).await.unwrap_or_default();
                let audit = v.audit_log(org).await.unwrap_or_default();
                Ok((members, invites, policies, audit))
            },
            move |s, res, cx| {
                if s.org.active != Some(org) {
                    return;
                }
                s.org.details_loading = false;
                let (members, invites, policies, audit) = match res {
                    Ok(v) => v,
                    Err(e) => {
                        s.toast(format!("Loading the organization failed: {e:#}"), cx);
                        cx.notify();
                        return;
                    }
                };
                s.org.members = members;
                s.org.invites = invites;
                s.org.policies = policies;
                s.org.audit = audit;
                s.org.loaded_for = Some(org);
                if s.demo {
                    super::demo::pad_org(s);
                }
                cx.notify();
            },
        );
    }

    pub fn load_ca_key(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.active else { return };
        self.with_vault(cx, move |v| async move { v.org_ca_public_key(org).await }, move |s, res, cx| {
            match res {
                Ok(k) => {
                    s.org.ca_key = Some(k);
                    s.org.ca_error = None;
                }
                Err(e) if s.demo => {
                    let _ = e;
                    s.org.ca_key = Some(super::demo::DEMO_CA_KEY.into());
                }
                Err(e) => {
                    s.org.ca_key = None;
                    s.org.ca_error = Some(format!("{e:#}"));
                }
            }
            cx.notify();
        });
    }

    fn switch_org(&mut self, id: OrgId, cx: &mut Context<Self>) {
        self.dropdown = None;
        if self.org.active != Some(id) {
            self.org.active = Some(id);
            self.org.members.clear();
            self.org.invites.clear();
            self.org.policies.clear();
            self.org.audit.clear();
            self.org.ca_key = None;
            self.org.loaded_for = None;
            self.load_org_details(cx);
            if self.view == SshView::Authority {
                self.load_ca_key(cx);
            }
        }
        cx.notify();
    }

    pub fn invite_link(&self, inv: &Invite) -> String {
        let server = self
            .account()
            .and_then(|a| a.server_url.clone())
            .unwrap_or_else(|| QUBIT_CLOUD_URL.to_string());
        format!("{}/invite/{}", server.trim_end_matches('/'), inv.token)
    }

    // -- Members ------------------------------------------------------------------------------

    pub fn submit_invite(&mut self, role: Role, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.val(F::InvEmail, cx).trim().to_string();
        if validate::email(&email).is_some() || email.is_empty() {
            cx.notify();
            return;
        }
        let Some(org) = self.org.active else { return };
        let _ = window;
        self.vault_op(
            cx,
            "Creating the invite",
            move |v| async move { v.invite(org, &email, role).await },
            |s, inv, cx| {
                s.org.invites.push(inv.clone());
                s.modal = Some(Modal::InviteCreated(inv));
                s.modal_gen = s.modal_gen.wrapping_add(1);
                cx.notify();
            },
        );
    }

    pub fn sheet_invite(&mut self, role: Role, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let err = self.err(F::InvEmail, |v| validate::required(v, "an email").or_else(|| validate::email(v)), cx);
        let ok = validate::email(&self.val(F::InvEmail, cx)).is_none() && !self.val(F::InvEmail, cx).trim().is_empty();
        let opts: Vec<AnyElement> = INVITE_ROLES
            .iter()
            .map(|(r, desc)| {
                let r = *r;
                choice_option(SharedString::from(format!("inv-role-{r:?}")), role_icon(r), Some(super::widgets::role_color(r)), r.label(), Some((*desc).into()), r == role, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dropdown = None;
                        if let Some(Modal::Invite { role }) = this.modal.as_mut() {
                            *role = r;
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let picker = self.picker(Dropdown::InviteRole, role_icon(role), role.label().into(), false, opts, window, cx);
        let org = self.active_org().map(|o| o.name.clone()).unwrap_or_default();
        Sheet::new(format!("Invite to {org}"))
            .body(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(form_field("Email", field(self.input(F::InvEmail), Some("mail"), err, self.is_focused(F::InvEmail, window, cx), &t), &t))
                    .child(form_field("Role", picker, &t)),
            )
            .primary("Invite", Tone::Create, ok)
            .width(420.0)
    }

    pub fn sheet_invite_created(&mut self, inv: Invite, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let link = self.invite_link(&inv);
        let copied = self.just_copied("invite-link");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .relative()
                            .child(avatar(&inv.email, 48.0))
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-2.0))
                                    .right(px(-2.0))
                                    .size(px(20.0))
                                    .rounded(px(999.0))
                                    .bg(green())
                                    .border_2()
                                    .border_color(t.popover)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(qubit_icon("check", 11.0, gpui::white())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(div().text_size(px(18.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child("Invite created"))
                            .child(div().text_size(px(12.5)).text_color(t.muted).child(format!("Send {} the link below.", inv.email))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(36.0))
                    .pl(px(12.0))
                    .pr(px(3.0))
                    .rounded(px(999.0))
                    .bg(t.pane)
                    .child(div().flex_1().min_w_0().truncate().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.ink).child(link.clone()))
                    .child(copy_btn("invite-copy", copied, &t).on_click(cx.listener(move |this, _, _, cx| this.copy("invite-link", link.clone(), cx)))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        btn("invite-again", "Invite another", Some("user-plus"), Tone::Secondary, true, &t)
                            .flex_1()
                            .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::Invite { role: Role::Member }, window, cx))),
                    )
                    .child(
                        btn("invite-done", "Done", None, Tone::Primary, true, &t)
                            .flex_1()
                            .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
                    ),
            );
        let mut s = Sheet::new("").body(body).width(460.0);
        s.footer = false;
        s
    }

    pub fn sheet_confirm_member(&mut self, m: Member, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        Sheet::new(format!("Confirm {}?", display_member(&m)))
            .line("Compare this fingerprint with theirs over a call or chat before you share vault keys.")
            .body(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(code_block(m.key_fingerprint.clone(), None, &t))
                    .child(note("mail", m.email.clone(), &t)),
            )
            .primary("Confirm", Tone::Create, true)
            .width(440.0)
    }

    pub fn submit_confirm_member(&mut self, m: Member, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.active else { return };
        self.close_modal(window, cx);
        let fp = m.key_fingerprint.clone();
        let uid = m.user_id;
        self.vault_op(
            cx,
            "Confirming the member",
            move |v| async move { v.confirm_member(org, uid, &fp).await },
            move |s, _, cx| {
                if let Some(x) = s.org.members.iter_mut().find(|x| x.user_id == uid) {
                    x.status = MemberStatus::Confirmed;
                }
                s.load_org_details(cx);
            },
        );
    }

    pub fn submit_remove_member(&mut self, m: Member, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.active else { return };
        self.close_modal(window, cx);
        let uid = m.user_id;
        self.vault_op(
            cx,
            "Removing the member",
            move |v| async move { v.remove_member(org, uid).await },
            move |s, _, cx| {
                s.org.members.retain(|x| x.user_id != uid);
                s.load_org_details(cx);
            },
        );
    }

    fn set_member_role(&mut self, uid: Uuid, role: Role, cx: &mut Context<Self>) {
        self.dropdown = None;
        let Some(org) = self.org.active else { return };
        if let Some(x) = self.org.members.iter_mut().find(|x| x.user_id == uid) {
            x.role = role;
        }
        cx.notify();
        self.vault_op(
            cx,
            "Changing the role",
            move |v| async move { v.set_role(org, uid, role).await },
            |s, _, cx| s.load_org_details(cx),
        );
    }

    fn revoke_invite(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.org.invites.retain(|i| i.id != id);
        cx.notify();
        self.vault_op(cx, "Revoking the invite", move |v| async move { v.revoke_invite(id).await }, |_, _, _| {});
    }

    pub fn submit_new_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.val(F::Name, cx).trim().to_string();
        let Some(org) = self.org.active else { return };
        if name.is_empty() {
            cx.notify();
            return;
        }
        self.close_modal(window, cx);
        self.vault_op(cx, "Creating the vault", move |v| async move { v.create_vault(org, &name).await }, |s, _, cx| s.refresh(cx));
    }

    pub fn sheet_join_org(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let ok = !self.val(F::InviteLink, cx).trim().is_empty();
        let server = self.account().is_some_and(|a| a.server_url.is_some());
        Sheet::new("Join an organization")
            .line(if server {
                "Paste the invite link a teammate sent you. An admin confirms your key fingerprint before shared vaults open."
            } else {
                "Organizations need a Qubit server account. Sign out and sign in with a server to join one."
            })
            .body(field(self.input(F::InviteLink), Some("link"), None, self.is_focused(F::InviteLink, window, cx), &t))
            .primary("Join", Tone::Create, ok && server)
            .width(440.0)
    }

    pub fn submit_join_org(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = qubit_vault::parse_invite_token(self.val(F::InviteLink, cx).trim());
        if token.is_empty() {
            cx.notify();
            return;
        }
        self.close_modal(window, cx);
        self.vault_op(cx, "Joining the organization", move |v| async move { v.accept_invite(&token).await }, |s, org, cx| {
            s.toast(format!("Joined {}. An admin confirms you next", org.name), cx);
            s.org.active = Some(org.id);
            s.org.loaded_for = None;
            s.load_orgs(cx);
            s.refresh(cx);
        });
    }

    pub fn submit_new_org(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.val(F::Name, cx).trim().to_string();
        if name.is_empty() {
            cx.notify();
            return;
        }
        self.close_modal(window, cx);
        self.vault_op(cx, "Creating the organization", move |v| async move { v.create_org(&name).await }, |s, org, cx| {
            s.org.active = Some(org.id);
            s.org.orgs.push(org);
            s.refresh(cx);
            s.load_org_details(cx);
        });
    }

    // -- Policies -----------------------------------------------------------------------------

    pub fn sheet_policy(&mut self, policy: AccessPolicy, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let name_err = self.err(F::PName, |v| validate::required(v, "a name"), cx);
        let pr_err = self.err(F::PPrincipals, |v| validate::required(v, "at least one login"), cx);
        let host_err = self.err(F::PHosts, |v| validate::required(v, "a host pattern"), cx);
        let ttl_err = self.err(F::PTtl, |v| match v.trim().parse::<u32>() {
            Ok(h) if (1..=720).contains(&h) => None,
            _ => Some("Hours, 1 to 720".into()),
        }, cx);
        let ok = name_err.is_none() && pr_err.is_none() && host_err.is_none() && ttl_err.is_none()
            && !self.val(F::PName, cx).trim().is_empty()
            && !self.val(F::PPrincipals, cx).trim().is_empty()
            && !self.val(F::PHosts, cx).trim().is_empty()
            && !policy.roles.is_empty();
        let roles = div().flex().flex_wrap().gap(px(6.0)).children([Role::Owner, Role::Admin, Role::Member, Role::ReadOnly].into_iter().map(|r| {
            let on = policy.roles.contains(&r);
            div()
                .id(SharedString::from(format!("pol-role-{r:?}")))
                .cursor_pointer()
                .opacity(if on { 1.0 } else { 0.38 })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Modal::Policy { policy }) = this.modal.as_mut() {
                        if let Some(i) = policy.roles.iter().position(|x| *x == r) {
                            policy.roles.remove(i);
                        } else {
                            policy.roles.push(r);
                        }
                    }
                    cx.notify();
                }))
                .child(role_badge(r))
        }));
        let fld = |s: &Self, f: F, icon: Option<&'static str>, err: Option<String>, window: &Window, cx: &gpui::App| field(s.input(f), icon, err, s.is_focused(f, window, cx), &t);
        Sheet::new(if policy.id.is_nil() { "New policy" } else { "Edit policy" })
            .body(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(form_field("Name", fld(self, F::PName, None, name_err, window, cx), &t))
                    .child(form_field("Roles", roles, &t))
                    .child(form_field("Logins", fld(self, F::PPrincipals, Some("user"), pr_err, window, cx), &t))
                    .child(form_field("Hosts", fld(self, F::PHosts, Some("server"), host_err, window, cx), &t))
                    .child(form_field("Certificate lifetime (hours)", fld(self, F::PTtl, Some("clock"), ttl_err, window, cx), &t)),
            )
            .primary(if policy.id.is_nil() { "Create" } else { "Save" }, Tone::Create, ok)
            .width(460.0)
    }

    pub fn submit_policy(&mut self, mut policy: AccessPolicy, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.val(F::PName, cx).trim().to_string();
        let principals = validate::split_list(&self.val(F::PPrincipals, cx));
        let hosts = validate::split_list(&self.val(F::PHosts, cx));
        let hours: u32 = self.val(F::PTtl, cx).trim().parse().unwrap_or(0);
        if name.is_empty() || principals.is_empty() || hosts.is_empty() || !(1..=720).contains(&hours) || policy.roles.is_empty() {
            cx.notify();
            return;
        }
        policy.name = name;
        policy.principals = principals;
        policy.host_patterns = hosts;
        policy.max_ttl_secs = hours * 3600;
        self.close_modal(window, cx);
        self.vault_op(cx, "Saving the policy", move |v| async move { v.save_access_policy(policy).await }, |s, saved, cx| {
            s.org.policies.retain(|p| p.id != saved.id);
            s.org.policies.push(saved);
            cx.notify();
        });
    }

    fn delete_policy(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.org.policies.retain(|p| p.id != id);
        cx.notify();
        self.vault_op(cx, "Deleting the policy", move |v| async move { v.delete_access_policy(id).await }, |_, _, _| {});
    }

    // -- Rendering ----------------------------------------------------------------------------

    fn org_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let active = self.org.active;
        let mut opts: Vec<AnyElement> = self
            .org
            .orgs
            .clone()
            .into_iter()
            .map(|o| {
                let id = o.id;
                menu_option(SharedString::from(format!("org-{id}")), "building", None, o.name.clone(), Some(format!("{} · {}", o.my_role.label(), plural(o.member_count as usize, "member"))).map(Into::into), active == Some(id), &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.switch_org(id, cx)))
                    .into_any_element()
            })
            .collect();
        opts.push(
            menu_option("org-new", "plus", Some(green()), "New organization", None, false, &t)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dropdown = None;
                    this.open_modal(Modal::NewOrg, window, cx);
                }))
                .into_any_element(),
        );
        opts.push(
            menu_option("org-join", "link", None, "Join with invite", None, false, &t)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dropdown = None;
                    this.open_modal(Modal::JoinOrg, window, cx);
                }))
                .into_any_element(),
        );
        let name = self.active_org().map(|o| o.name.clone()).unwrap_or_else(|| "Organization".into());
        div().w(px(200.0)).child(self.picker(Dropdown::OrgPicker, "building", name, false, opts, window, cx)).into_any_element()
    }

    pub(crate) fn render_org(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        if self.org.orgs.is_empty() && self.org.orgs_loading {
            let header = page_header(self.view.label(), None, vec![], &t);
            let body = qubit_ui::skeleton(window, cx).child(qubit_ui::skeleton_list(8, qubit_ui::SkelRow::PERSON, qubit_ui::bone_color(&t)));
            return list_page(header, body, &t).into_any_element();
        }
        if self.org.orgs.is_empty() {
            let header = page_header(self.view.label(), None, vec![], &t);
            return list_page(
                header,
                empty_state(
                    "building",
                    "No organization",
                    Some("Share hosts and keys with your team, end-to-end encrypted.".into()),
                    Some(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                btn("org-empty-join", "Join with invite", Some("link"), Tone::Secondary, true, &t)
                                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::JoinOrg, window, cx))),
                            )
                            .child(
                                btn("org-empty-new", "New organization", Some("plus"), Tone::Create, true, &t)
                                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::NewOrg, window, cx))),
                            )
                            .into_any_element(),
                    ),
                    &t,
                ),
                &t,
            )
            .into_any_element();
        }
        let settle = tween_on_change(
            ("ssh-org-settle", self.view as usize),
            self.reorg_gen,
            Transition::ms(260, Ease::SWIFT),
            window,
        );
        match self.view {
            SshView::Members => self.render_members(settle, window, cx).into_any_element(),
            SshView::Vaults => self.render_vaults(settle, window, cx).into_any_element(),
            SshView::Policies => self.render_policies(settle, window, cx).into_any_element(),
            SshView::Authority => self.render_authority(window, cx).into_any_element(),
            _ => self.render_audit(settle, window, cx).into_any_element(),
        }
    }

    fn render_members(&mut self, settle: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let me = self.account().map(|a| a.user_id);
        let manage = self.my_org_role().can_manage_members();
        let q = self.filter.trim().to_ascii_lowercase();
        let mut members: Vec<Member> = self
            .org
            .members
            .iter()
            .filter(|m| q.is_empty() || format!("{} {}", m.name, m.email).to_ascii_lowercase().contains(&q))
            .cloned()
            .collect();
        members.sort_by_key(|m| (m.status == MemberStatus::Confirmed, m.role, m.name.to_ascii_lowercase()));
        let invites: Vec<Invite> = self
            .org
            .invites
            .iter()
            .filter(|i| q.is_empty() || i.email.to_ascii_lowercase().contains(&q))
            .cloned()
            .collect();
        let picker = self.org_picker(window, cx);
        let header = page_header(
            "Members",
            (!self.org_details_pending()).then(|| self.org.members.len().to_string()),
            vec![
                picker,
                search_field(self.input(F::Filter), 200.0, &t).into_any_element(),
                btn("org-invite", "Invite", Some("user-plus"), Tone::Create, manage, &t)
                    .when(manage, |b| b.on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::Invite { role: Role::Member }, window, cx))))
                    .into_any_element(),
            ],
            &t,
        );

        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, m) in members.into_iter().enumerate() {
            let is_me = Some(m.user_id) == me;
            let pending = m.status == MemberStatus::Accepted;
            let uid = m.user_id;
            let dd = Dropdown::MemberMenu(uid);
            let menu_open = self.dropdown == Some(dd);
            let m_confirm = m.clone();
            let menu = if menu_open {
                let mut items: Vec<AnyElement> = [Role::Owner, Role::Admin, Role::Member, Role::ReadOnly]
                    .into_iter()
                    .map(|r| {
                        menu_option(SharedString::from(format!("mrole-{uid}-{r:?}")), role_icon(r), Some(super::widgets::role_color(r)), r.label(), None, m.role == r, &t)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_member_role(uid, r, cx)))
                            .into_any_element()
                    })
                    .collect();
                let m_rm = m.clone();
                items.push(super::widgets::hairline(&t).mx(px(4.0)).my(px(4.0)).into_any_element());
                items.push(
                    menu_row(SharedString::from(format!("mrm-{uid}")), "logout", "Remove", true, &t)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dropdown = None;
                            this.open_modal(Modal::RemoveMember(m_rm.clone()), window, cx);
                        }))
                        .into_any_element(),
                );
                Some(self.dropdown_menu(dd, 220.0, 30.0, items, window, cx))
            } else {
                None
            };
            let row = list_row(SharedString::from(format!("mem-{uid}")), &t)
                .h(px(52.0))
                .child(if is_me {
                    self.account_avatar(&display_member(&m), 30.0)
                } else {
                    avatar(&display_member(&m), 30.0).into_any_element()
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(display_member(&m)))
                                .child(role_badge(m.role))
                                .when(is_me, |d| d.child(you_badge())),
                        )
                        .child(div().text_size(px(11.5)).text_color(t.muted).child(m.email.clone())),
                )
                .child(div().font_family(FONT_MONO).text_size(px(11.0)).text_color(t.muted).child(super::editor::short_fp(&m.key_fingerprint)))
                .child(div().w(px(96.0)).flex_shrink_0().whitespace_nowrap().text_right().text_size(px(11.5)).text_color(t.muted).child(ago(m.joined_at)))
                .when(pending && manage, |d| {
                    d.child(
                        btn(SharedString::from(format!("mem-confirm-{uid}")), "Confirm", Some("fingerprint"), Tone::Warn, true, &t)
                            .on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::ConfirmMember(m_confirm.clone()), window, cx))),
                    )
                })
                .child(
                    div()
                        .relative()
                        .w(px(28.0))
                        .when(manage && !is_me, |d| {
                            d.child(icon_btn(SharedString::from(format!("mem-menu-{uid}")), "dots", &t).on_click(cx.listener(move |this, _, _, cx| this.toggle_dropdown(dd, cx))))
                                .when_some(menu, |d, m| d.child(m))
                        }),
                );
            rows.push(row_settle(row, ix, settle).into_any_element());
        }

        let mut inv_rows: Vec<AnyElement> = Vec::new();
        for inv in invites {
            let id = inv.id;
            let key = format!("inv-{id}");
            let copied = self.just_copied(&key);
            let link = self.invite_link(&inv);
            inv_rows.push(
                list_row(SharedString::from(format!("inv-{id}")), &t)
                    .child(div().size(px(30.0)).rounded(px(999.0)).bg(t.pill_secondary).flex().items_center().justify_center().child(qubit_icon("mail", 14.0, t.ink_soft)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().text_size(px(13.0)).text_color(t.ink).child(inv.email.clone()))
                            .child(role_badge(inv.role)),
                    )
                    .child(div().text_size(px(11.5)).text_color(t.muted).child(left(inv.expires_at)))
                    .child(copy_btn(SharedString::from(format!("inv-copy-{id}")), copied, &t).on_click(cx.listener(move |this, _, _, cx| this.copy(&key, link.clone(), cx))))
                    .when(manage, |d| d.child(icon_btn(SharedString::from(format!("inv-rm-{id}")), "x", &t).on_click(cx.listener(move |this, _, _, cx| this.revoke_invite(id, cx)))))
                    .into_any_element(),
            );
        }

        if self.org_details_pending() {
            let body = qubit_ui::skeleton(window, cx).child(qubit_ui::skeleton_list(8, qubit_ui::SkelRow::PERSON, qubit_ui::bone_color(&t)));
            return list_page(header, body, &t);
        }
        let body = div()
            .id("mem-scroll")
            .size_full()
            .overflow_y_scroll()
            .py(px(6.0))
            .children(rows)
            .when(!inv_rows.is_empty(), |d| {
                d.child(div().px(px(16.0)).pt(px(14.0)).pb(px(4.0)).child(section_title("Invitations", &t))).children(inv_rows)
            });
        list_page(header, body, &t)
    }

    fn render_vaults(&mut self, settle: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let org = self.org.active;
        let manage = self.my_org_role().can_manage_members();
        let vaults: Vec<_> = self.vaults.iter().filter(|v| matches!(v.owner, VaultOwner::Org(o) if Some(o) == org)).cloned().collect();
        let picker = self.org_picker(window, cx);
        let header = page_header(
            "Vaults",
            Some(vaults.len().to_string()),
            vec![
                picker,
                btn("vault-new", "New vault", Some("plus"), Tone::Create, manage, &t)
                    .when(manage, |b| b.on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::NewVault, window, cx))))
                    .into_any_element(),
            ],
            &t,
        );
        let rows: Vec<AnyElement> = vaults
            .into_iter()
            .enumerate()
            .map(|(ix, v)| {
                let id = v.id;
                let row = list_row(SharedString::from(format!("vault-{id}")), &t)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.vault_filter = Some(id);
                        this.set_view(SshView::Hosts, window, cx);
                    }))
                    .child(qubit_icon("shield-lock", 15.0, t.ink_soft))
                    .child(row_title(v.name.clone(), Some(plural(v.item_count as usize, "item").into()), &t))
                    .child(mono_pill(format!("key v{}", v.key_generation), &t))
                    .child(role_badge(v.my_role))
                    .child(qubit_icon("chevron-right", 13.0, t.muted));
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        let body = if rows.is_empty() {
            empty_state("shield-lock", "No vaults", None, None, &t).into_any_element()
        } else {
            div().id("vault-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(rows).into_any_element()
        };
        list_page(header, body, &t)
    }

    fn render_policies(&mut self, settle: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let Some(org) = self.org.active else { return list_page(div(), div(), &t) };
        let manage = self.my_org_role().can_manage_members();
        let picker = self.org_picker(window, cx);
        let new_policy = move || Modal::Policy {
            policy: AccessPolicy {
                id: Uuid::nil(),
                org_id: org,
                name: String::new(),
                roles: vec![Role::Owner, Role::Admin, Role::Member],
                principals: Vec::new(),
                host_patterns: Vec::new(),
                max_ttl_secs: 8 * 3600,
            },
        };
        let header = page_header(
            "Access policies",
            Some(self.org.policies.len().to_string()),
            vec![
                picker,
                btn("pol-new", "New policy", Some("plus"), Tone::Create, manage, &t)
                    .when(manage, |b| b.on_click(cx.listener(move |this, _, window, cx| this.open_modal(new_policy(), window, cx))))
                    .into_any_element(),
            ],
            &t,
        );
        let rows: Vec<AnyElement> = self
            .org
            .policies
            .clone()
            .into_iter()
            .enumerate()
            .map(|(ix, p)| {
                let id = p.id;
                let pc = p.clone();
                let row = list_row(SharedString::from(format!("pol-{id}")), &t)
                    .h(px(58.0))
                    .cursor_pointer()
                    .when(manage, |d| d.on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Policy { policy: pc.clone() }, window, cx))))
                    .child(qubit_icon("shield-check", 15.0, t.ink_soft))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(p.name.clone()))
                                    .children(p.roles.iter().map(|r| role_badge(*r))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(qubit_icon("user", 11.0, t.muted))
                                    .children(p.principals.iter().take(4).map(|x| mono_pill(x.clone(), &t)))
                                    .child(div().w(px(6.0)))
                                    .child(qubit_icon("server", 11.0, t.muted))
                                    .children(p.host_patterns.iter().take(3).map(|x| mono_pill(x.clone(), &t))),
                            ),
                    )
                    .child(div().flex().items_center().gap(px(4.0)).child(qubit_icon("clock", 11.0, t.muted)).child(div().text_size(px(12.0)).text_color(t.ink_soft).child(format!("{}h", p.max_ttl_secs / 3600))))
                    .when(manage, |d| {
                        d.child(icon_btn(SharedString::from(format!("pol-del-{id}")), "trash", &t).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_policy(id, cx);
                        })))
                    });
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        let body = if rows.is_empty() && self.org_details_pending() {
            qubit_ui::skeleton(window, cx)
                .child(qubit_ui::skeleton_list(6, qubit_ui::SkelRow { height: 44.0, lead: Some((15.0, false)), sub: false, trailing: &[60.0, 60.0] }, qubit_ui::bone_color(&t)))
                .into_any_element()
        } else if rows.is_empty() {
            empty_state(
                "shield-check",
                "No policies",
                Some("Policies decide who gets a certificate for which hosts.".into()),
                manage.then(|| {
                    btn("pol-empty", "New policy", Some("plus"), Tone::Create, true, &t)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_modal(new_policy(), window, cx)))
                        .into_any_element()
                }),
                &t,
            )
            .into_any_element()
        } else {
            div().id("pol-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(rows).into_any_element()
        };
        list_page(header, body, &t)
    }

    fn render_authority(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let picker = self.org_picker(window, cx);
        let header = page_header("Certificate authority", None, vec![picker], &t);
        let body: AnyElement = match (&self.org.ca_key, &self.org.ca_error) {
            (Some(key), _) => {
                let key = key.trim().to_string();
                let snippet = format!(
                    "echo '{key}' | sudo tee /etc/ssh/qubit_ca.pub\necho 'TrustedUserCAKeys /etc/ssh/qubit_ca.pub' | sudo tee -a /etc/ssh/sshd_config\nsudo systemctl reload sshd"
                );
                let (k1, s1) = (key.clone(), snippet.clone());
                div()
                    .id("ca-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(section_title("Public key", &t))
                            .child(code_block(key, Some(copy_btn("ca-copy", self.just_copied("ca-key"), &t).on_click(cx.listener(move |this, _, _, cx| this.copy("ca-key", k1.clone(), cx))).into_any_element()), &t)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(section_title("Server setup", &t))
                            .child(div().text_size(px(12.0)).text_color(t.muted).child("Run once on each server. Members then sign in with short-lived certificates."))
                            .child(code_block(snippet, Some(copy_btn("ca-snip", self.just_copied("ca-snippet"), &t).on_click(cx.listener(move |this, _, _, cx| this.copy("ca-snippet", s1.clone(), cx))).into_any_element()), &t)),
                    )
                    .into_any_element()
            }
            (None, Some(e)) => empty_state("certificate", "Certificate authority unavailable", Some(e.clone().into()), None, &t).into_any_element(),
            // The two sections to come: a title and a dark code block each.
            (None, None) => {
                let (c, oc) = (qubit_ui::bone_color(&t), qubit_ui::obsidian_bone_color(&t));
                let section = |lines: usize| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(qubit_ui::bone(110.0, 10.0, c))
                        .child(
                            div()
                                .rounded(px(10.0))
                                .bg(t.obsidian)
                                .p(px(12.0))
                                .flex()
                                .flex_col()
                                .gap(px(9.0))
                                .children((0..lines).map(move |i| qubit_ui::bone_rel(0.45 + 0.5 * qubit_ui::bone_width(i + lines), 8.0, oc))),
                        )
                };
                qubit_ui::skeleton(window, cx)
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(section(2))
                    .child(section(3))
                    .into_any_element()
            }
        };
        list_page(header, body, &t)
    }

    fn render_audit(&mut self, settle: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let q = self.filter.trim().to_ascii_lowercase();
        let mut events: Vec<AuditEvent> = self
            .org
            .audit
            .iter()
            .filter(|e| q.is_empty() || format!("{} {} {}", e.actor_email, e.action, e.target).to_ascii_lowercase().contains(&q))
            .cloned()
            .collect();
        events.sort_by(|a, b| b.at.cmp(&a.at));
        let picker = self.org_picker(window, cx);
        let header = page_header(
            "Audit log",
            (!self.org_details_pending()).then(|| self.org.audit.len().to_string()),
            vec![picker, search_field(self.input(F::Filter), 200.0, &t).into_any_element()],
            &t,
        );
        let rows: Vec<AnyElement> = events
            .into_iter()
            .enumerate()
            .map(|(ix, e)| {
                let row = list_row(SharedString::from(format!("audit-{}", e.id)), &t)
                    .h(px(40.0))
                    .child(if self.account().is_some_and(|a| a.email == e.actor_email) {
                        self.account_avatar(&e.actor_email, 22.0)
                    } else {
                        avatar(&e.actor_email, 22.0).into_any_element()
                    })
                    .child(div().w(px(200.0)).flex_shrink_0().truncate().text_size(px(12.5)).text_color(t.ink).child(e.actor_email.clone()))
                    .child(badge(e.action.replace(['_', '.'], " ").to_uppercase(), action_color(&e.action, &t), gpui::white(), None))
                    .child(div().flex_1().min_w_0().pr(px(14.0)).truncate().text_size(px(12.5)).text_color(t.ink_soft).child(e.target.clone()))
                    .when_some(e.ip.clone(), |d, ip| d.child(mono_pill(ip, &t)))
                    .child(div().w(px(64.0)).flex_shrink_0().text_right().text_size(px(11.5)).text_color(t.muted).child(ago(e.at)));
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        let body = if rows.is_empty() && self.org_details_pending() {
            qubit_ui::skeleton(window, cx)
                .child(qubit_ui::skeleton_list(12, qubit_ui::SkelRow { height: 40.0, lead: Some((22.0, true)), sub: false, trailing: &[86.0, 40.0] }, qubit_ui::bone_color(&t)))
                .into_any_element()
        } else if rows.is_empty() {
            empty_state("history", if q.is_empty() { "No events yet" } else { "No events match" }, None, None, &t).into_any_element()
        } else {
            div().id("audit-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(rows).into_any_element()
        };
        list_page(header, body, &t)
    }
}

pub fn role_icon(r: Role) -> &'static str {
    match r {
        Role::Owner => "crown",
        Role::Admin => "shield",
        Role::Member => "user",
        Role::ReadOnly => "eye",
    }
}

fn action_color(action: &str, t: &QubitTheme) -> gpui::Hsla {
    if action.contains("remove") || action.contains("revoke") || action.contains("delete") {
        super::widgets::red()
    } else if action.contains("cert") {
        t.accent
    } else if action.contains("invite") || action.contains("join") || action.contains("confirm") {
        green()
    } else if action.contains("role") {
        t.amber
    } else {
        t.blue
    }
}

pub fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}
