//! Host editor panel: slides in from the right like the Kubernetes inspector, autosaves as you
//! type (validated first), and picks identities, keys, groups, jump hosts and startup snippets
//! from custom dropdowns.

use super::modal::Modal;
use super::widgets::{
    HOST_ICONS, HOST_PRESETS, host_glyph, host_squircle,
    HOST_COLORS, Tone, btn, dropdown_trigger, error_line, field, form_field, icon_btn, menu_option,
    os_icon, parse_color, switch,
};
use super::{Dropdown, F, SshWorkspace, save_mark, validate};
use gpui::{AnyElement, Context, FontWeight, Hsla, SharedString, Window, div, prelude::*};
use qubit_model::{Host, HostGroup, ItemId, ItemKind, VaultId, VaultItem};
use qubit_ui::{QubitTheme, alpha, qubit_icon, qubit_pane, spx as px};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct HostDraft {
    pub id: Option<ItemId>,
    pub vault_id: VaultId,
    /// Non-text fields live here; text fields live in their inputs.
    pub host: Host,
}

#[derive(Clone, Debug)]
pub enum SaveState {
    Idle,
    Saving,
    Saved(Instant),
    Error(String),
}


impl SshWorkspace {
    pub fn open_editor(&mut self, id: Option<ItemId>, cx: &mut Context<Self>) {
        let Some(id) = id else { return };
        let Some(it) = self.item(id).cloned() else { return };
        let VaultItem::Host(h) = &it.item else { return };
        self.fill_host_inputs(h, cx);
        self.editor = Some(HostDraft { id: Some(id), vault_id: it.vault_id, host: h.clone() });
        self.save_state = SaveState::Idle;
        self.attempted = false;
        cx.notify();
    }

    fn fill_host_inputs(&mut self, h: &Host, cx: &mut Context<Self>) {
        let env = h
            .env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        self.set_val(F::HLabel, &h.label, cx);
        self.set_val(F::HAddress, &h.address, cx);
        self.set_val(F::HPort, &if h.port == 0 || h.port == 22 { String::new() } else { h.port.to_string() }, cx);
        self.set_val(F::HUsername, &h.username, cx);
        self.set_val(F::HPassword, h.password.as_deref().unwrap_or(""), cx);
        self.set_val(F::HEnv, &env, cx);
        self.set_val(F::HKeepalive, &h.keepalive_secs.to_string(), cx);
        self.set_val(F::HTags, &h.tags.join(", "), cx);
        self.set_val(F::HNotes, &h.notes, cx);
        // set_val emits changes; drop the autosave they scheduled.
        self.save_gen = self.save_gen.wrapping_add(1);
    }

    pub fn new_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vault_id) = self.target_vault() else {
            self.toast("New host failed: no vault to save into".into(), cx);
            return;
        };
        self.flush_autosave(cx);
        if self.view != super::SshView::Hosts {
            self.set_view(super::SshView::Hosts, window, cx);
        }
        let host = Host {
            port: 22,
            keepalive_secs: self.prefs.default_keepalive_secs,
            ..Default::default()
        };
        self.fill_host_inputs(&host, cx);
        self.selected_host = None;
        self.editor = Some(HostDraft { id: None, vault_id, host });
        self.save_state = SaveState::Idle;
        self.attempted = false;
        self.focus(F::HLabel, window, cx);
        cx.notify();
    }

    pub fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.flush_autosave(cx);
        if let Some(d) = self.editor.take() {
            self.last_editor = Some(d);
        }
        self.selected_host = None;
        self.dropdown = None;
        cx.notify();
    }

    fn host_errors(&self, cx: &gpui::App) -> Vec<(F, String)> {
        let mut out = Vec::new();
        let checks: [(F, fn(&str) -> Option<String>); 5] = [
            (F::HAddress, validate::hostname),
            (F::HPort, |v| validate::port(v, true)),
            (F::HUsername, validate::username),
            (F::HKeepalive, validate::seconds),
            (F::HEnv, validate::env),
        ];
        for (f, rule) in checks {
            if let Some(e) = rule(&self.val(f, cx)) {
                out.push((f, e));
            }
        }
        out
    }

    fn host_err(&self, f: F, cx: &gpui::App) -> Option<String> {
        let typed = !self.val(f, cx).trim().is_empty();
        let new_and_untouched = self.editor.as_ref().is_some_and(|d| d.id.is_none()) && !self.attempted;
        if !typed && new_and_untouched {
            return None;
        }
        self.host_errors(cx).into_iter().find(|(g, _)| *g == f).map(|(_, e)| e)
    }

    /// The host as the form describes it, or `None` while anything is invalid.
    fn compose_host(&self, cx: &gpui::App) -> Option<Host> {
        let draft = self.editor.as_ref()?;
        if !self.host_errors(cx).is_empty() {
            return None;
        }
        let mut h = draft.host.clone();
        h.label = self.val(F::HLabel, cx).trim().to_string();
        h.address = self.val(F::HAddress, cx).trim().to_string();
        h.port = self.val(F::HPort, cx).trim().parse().unwrap_or(22);
        h.username = self.val(F::HUsername, cx).trim().to_string();
        let pw = self.val(F::HPassword, cx);
        h.password = (!pw.is_empty()).then_some(pw);
        h.env = validate::parse_env(&self.val(F::HEnv, cx)).unwrap_or_default();
        h.keepalive_secs = self.val(F::HKeepalive, cx).trim().parse().unwrap_or(0);
        h.tags = validate::split_list(&self.val(F::HTags, cx));
        h.notes = self.val(F::HNotes, cx);
        Some(h)
    }

    pub fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            return;
        }
        if self.editor.as_ref().is_some_and(|d| d.id.is_none()) {
            self.attempted = true;
        }
        self.save_gen = self.save_gen.wrapping_add(1);
        let generation = self.save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(450)).await;
            let _ = this.update(cx, |s, cx| {
                if s.save_gen == generation {
                    s.flush_autosave(cx);
                }
            });
        })
        .detach();
    }

    pub fn update_draft(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Host)) {
        if let Some(d) = self.editor.as_mut() {
            f(&mut d.host);
        }
        self.dropdown = None;
        self.flush_autosave(cx);
        cx.notify();
    }

    pub fn flush_autosave(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.editor.clone() else { return };
        self.save_gen = self.save_gen.wrapping_add(1);
        let Some(host) = self.compose_host(cx) else {
            return;
        };
        if draft.id.is_none() && host.address.is_empty() {
            return;
        }
        let unchanged = draft
            .id
            .and_then(|id| self.host(id))
            .is_some_and(|stored| *stored == host);
        if unchanged {
            return;
        }
        if let Some(d) = self.editor.as_mut() {
            d.host = host.clone();
        }
        self.save_state = SaveState::Saving;
        let vault_id = draft.vault_id;
        let id = draft.id;
        self.with_vault(
            cx,
            move |v| async move { v.save_item(vault_id, id, VaultItem::Host(host)).await },
            move |s, res, cx| match res {
                Ok(new_id) => {
                    if let Some(d) = s.editor.as_mut()
                        && d.id.is_none()
                        && d.vault_id == vault_id
                    {
                        d.id = Some(new_id);
                        s.selected_host = Some(new_id);
                    }
                    s.save_state = SaveState::Saved(Instant::now());
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(1600)).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
                Err(e) => {
                    s.save_state = SaveState::Error(format!("{e:#}"));
                    s.toast(format!("Save failed: {e:#}"), cx);
                }
            },
        );
    }

    pub(crate) fn picker(
        &mut self,
        dd: Dropdown,
        icon: &'static str,
        label: String,
        is_default: bool,
        options: Vec<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let open = self.dropdown == Some(dd);
        div()
            .relative()
            .w_full()
            .child(
                dropdown_trigger(
                    SharedString::from(format!("dd-{dd:?}")),
                    Some(icon),
                    label,
                    open,
                    is_default,
                    window,
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_dropdown(dd, cx))),
            )
            .when(open, |d| d.child(self.dropdown_menu(dd, 340.0, 36.0, options, window, cx)))
            .into_any_element()
    }

    fn item_options(
        &mut self,
        dd: Dropdown,
        kind: ItemKind,
        current: Option<ItemId>,
        none_label: &'static str,
        none_desc: &'static str,
        exclude: Option<ItemId>,
        set: fn(&mut Host, Option<ItemId>),
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = QubitTheme::of(cx);
        let mut out = vec![
            menu_option(
                SharedString::from(format!("{dd:?}-none")),
                "minus",
                None,
                none_label,
                Some(none_desc.into()),
                current.is_none(),
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.update_draft(cx, |h| set(h, None))))
            .into_any_element(),
        ];
        let rows: Vec<(ItemId, &'static str, Option<Hsla>, String, String)> = self
            .all_of(kind)
            .filter(|i| Some(i.id) != exclude)
            .map(|i| {
                let (icon, color, desc) = match &i.item {
                    VaultItem::Identity(id) => (
                        "user",
                        None,
                        format!(
                            "{}{}",
                            id.username,
                            match (id.key.is_some(), id.password.is_some()) {
                                (true, _) => " · key",
                                (false, true) => " · password",
                                _ => "",
                            }
                        ),
                    ),
                    VaultItem::SshKey(k) => ("key", None, format!("{} · {}", k.algorithm.label(), short_fp(&k.fingerprint))),
                    VaultItem::Group(g) => ("folder", parse_color(g.color.as_deref()), group_desc(g)),
                    VaultItem::Host(h) => (host_glyph(h.icon.as_deref(), h.os.as_deref()), parse_color(h.color.as_deref()), super::hosts::target_of(h)),
                    VaultItem::Snippet(s) => ("code", None, s.script.lines().next().unwrap_or("").to_string()),
                    _ => ("circle-dot", None, String::new()),
                };
                (i.id, icon, color, self.label_of(i.id).unwrap_or_default(), desc)
            })
            .collect();
        for (id, icon, color, title, desc) in rows {
            out.push(
                menu_option(
                    SharedString::from(format!("{dd:?}-{id}")),
                    icon,
                    color,
                    title,
                    (!desc.is_empty()).then(|| desc.into()),
                    current == Some(id),
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.update_draft(cx, |h| set(h, Some(id)))))
                .into_any_element(),
            );
        }
        out
    }

    pub(crate) fn render_editor(&mut self, draft: &HostDraft, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let h = &draft.host;
        let saved_id = draft.id;
        let title: SharedString = {
            let l = self.val(F::HLabel, cx);
            let a = self.val(F::HAddress, cx);
            if !l.trim().is_empty() {
                l.into()
            } else if !a.trim().is_empty() {
                a.into()
            } else {
                "New host".into()
            }
        };
        let label_of = |s: &Self, id: Option<ItemId>| id.and_then(|i| s.label_of(i));

        let identity_opts = self.item_options(
            Dropdown::HostIdentity, ItemKind::Identity, h.identity,
            "No identity", "Use the username and password below", None,
            |h, v| h.identity = v, cx,
        );
        let key_opts = self.item_options(
            Dropdown::HostKey, ItemKind::SshKey, h.key,
            "No key", "Fall back to ssh-agent", None,
            |h, v| h.key = v, cx,
        );
        let mut group_opts = self.item_options(
            Dropdown::HostGroup, ItemKind::Group, h.group,
            "Ungrouped", "No inherited defaults", None,
            |h, v| h.group = v, cx,
        );
        group_opts.push(
            menu_option("group-new", "plus", Some(super::widgets::green()), "New group", None, false, &t)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dropdown = None;
                    this.open_modal(Modal::NewGroup, window, cx);
                }))
                .into_any_element(),
        );
        let jump_opts = self.item_options(
            Dropdown::HostJump, ItemKind::Host, h.jump_host,
            "Direct", "Connect without a jump host", saved_id,
            |h, v| h.jump_host = v, cx,
        );
        let snippet_opts = self.item_options(
            Dropdown::HostSnippet, ItemKind::Snippet, h.startup_snippet,
            "None", "Open a plain shell", None,
            |h, v| h.startup_snippet = v, cx,
        );

        let identity = self.picker(Dropdown::HostIdentity, "user", label_of(self, h.identity).unwrap_or("No identity".into()), h.identity.is_none(), identity_opts, window, cx);
        let key = self.picker(Dropdown::HostKey, "key", label_of(self, h.key).unwrap_or("No key".into()), h.key.is_none(), key_opts, window, cx);
        let group = self.picker(Dropdown::HostGroup, "folder", label_of(self, h.group).unwrap_or("Ungrouped".into()), h.group.is_none(), group_opts, window, cx);
        let jump = self.picker(Dropdown::HostJump, "route", label_of(self, h.jump_host).unwrap_or("Direct".into()), h.jump_host.is_none(), jump_opts, window, cx);
        let snippet = self.picker(Dropdown::HostSnippet, "code", label_of(self, h.startup_snippet).unwrap_or("None".into()), h.startup_snippet.is_none(), snippet_opts, window, cx);

        let fld = |s: &Self, f: F, icon: Option<&'static str>, window: &Window, cx: &gpui::App| {
            field(s.input(f), icon, s.host_err(f, cx), s.is_focused(f, window, cx), &t)
        };
        let section = |items: Vec<AnyElement>| {
            div()
                .rounded(px(11.0))
                .bg(t.card)
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .children(items)
        };
        let toggle_row = |id: &'static str, label: &'static str, on: bool, window: &mut Window| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(4.0))
                .child(div().text_size(px(12.5)).text_color(t.ink).child(label))
                .child(switch(id, on, window, &t))
        };

        let agent_on = h.agent_forwarding;
        let cert_on = h.use_org_certificate;
        let color_now = h.color.clone();
        let icon_now = h.icon.clone();
        let os_glyph = os_icon(h.os.as_deref());
        let icon_fill = parse_color(h.color.as_deref());
        let vault_name = self.vault_name(draft.vault_id);

        qubit_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(30.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(host_squircle(host_glyph(h.icon.as_deref(), h.os.as_deref()), parse_color(h.color.as_deref()), alpha(t.ink, 0.08), t.ink_soft, 26.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(15.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(title),
                            )
                            .child(save_mark(&self.save_state, window, cx, &t)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(
                                btn("editor-connect", "Connect", Some("terminal"), Tone::Create, saved_id.is_some(), &t)
                                    .when_some(saved_id, |b, id| {
                                        b.on_click(cx.listener(move |this, _, window, cx| {
                                            this.flush_autosave(cx);
                                            this.connect(id, false, window, cx);
                                        }))
                                    }),
                            )
                            .when_some(saved_id, |d, id| {
                                d.child(icon_btn("editor-more", "dots", &t).on_click(cx.listener(
                                    move |this, ev: &gpui::ClickEvent, _, cx| {
                                        let p = ev.position();
                                        this.context_menu = Some((id, f32::from(p.x) - 200.0, f32::from(p.y) + 10.0));
                                        cx.notify();
                                    },
                                )))
                            })
                            .child(icon_btn("editor-close", "x", &t).on_click(cx.listener(|this, _, _, cx| {
                                this.close_editor(cx);
                            }))),
                    ),
            )
            .when_some(
                match &self.save_state {
                    SaveState::Error(e) => Some(e.clone()),
                    _ => None,
                },
                |d, e| d.child(error_line(e)),
            )
            .child(
                div()
                    .id("ssh-editor-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(section(vec![
                        form_field(
                            "Icon",
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .px(px(2.0))
                                // Presets: a brand mark on its brand colour, both set in one click.
                                .child(div().flex().flex_wrap().gap(px(6.0)).children(HOST_PRESETS.iter().map(|pr| {
                                    let on = icon_now.as_deref() == Some(pr.glyph)
                                        && color_now.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(pr.color));
                                    let (glyph, color) = (pr.glyph, pr.color);
                                    div()
                                        .id(SharedString::from(format!("host-preset-{glyph}")))
                                        .cursor_pointer()
                                        .rounded(px(9.0))
                                        .p(px(2.0))
                                        .border_2()
                                        .border_color(if on { t.ink } else { gpui::transparent_black() })
                                        .when(!on, |d| d.hover(|s| s.opacity(0.8)))
                                        .child(host_squircle(glyph, parse_color(Some(color)), t.hover, t.ink_soft, 26.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.update_draft(cx, |h| {
                                                h.icon = Some(glyph.to_string());
                                                h.color = Some(color.to_string());
                                            })
                                        }))
                                })))
                                // Plain glyphs in the host's colour; the first is its OS mark (no icon set).
                                .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                    std::iter::once(None).chain(HOST_ICONS.iter().map(|i| Some(*i))).map(|choice| {
                                        let on = match choice {
                                            None => icon_now.is_none(),
                                            Some(i) => icon_now.as_deref() == Some(i),
                                        };
                                        let glyph = choice.unwrap_or(os_glyph);
                                        let v = choice.map(str::to_string);
                                        div()
                                            .id(SharedString::from(format!("host-icon-{}", choice.unwrap_or("os"))))
                                            .cursor_pointer()
                                            .rounded(px(9.0))
                                            .p(px(2.0))
                                            .border_2()
                                            .border_color(if on { t.ink } else { gpui::transparent_black() })
                                            .when(!on, |d| d.hover(|s| s.opacity(0.8)))
                                            .child(host_squircle(glyph, icon_fill, alpha(t.ink, 0.07), t.ink_soft, 26.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let v = v.clone();
                                                this.update_draft(cx, |h| h.icon = v)
                                            }))
                                    }),
                                )),
                            &t,
                        )
                        .into_any_element(),
                        form_field(
                            "Color",
                            div().flex().gap(px(7.0)).px(px(2.0)).children(HOST_COLORS.iter().map(|c| {
                                let col = parse_color(Some(c)).unwrap_or(t.muted);
                                let on = color_now.as_deref() == Some(*c);
                                let c_s = c.to_string();
                                div()
                                    .id(SharedString::from(format!("host-color-{c}")))
                                    .size(px(22.0))
                                    .rounded(px(999.0))
                                    .bg(col)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .when(on, |d| d.child(qubit_icon("check", 12.0, gpui::white())))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let v = if on { None } else { Some(c_s.clone()) };
                                        this.update_draft(cx, |h| h.color = v)
                                    }))
                            })),
                            &t,
                        )
                        .into_any_element(),
                    ]))
                    .child(section(vec![
                        form_field("Label", fld(self, F::HLabel, None, window, cx), &t).into_any_element(),
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().child(form_field("Address", fld(self, F::HAddress, Some("world"), window, cx), &t)))
                            .child(div().w(px(92.0)).child(form_field("Port", fld(self, F::HPort, None, window, cx), &t)))
                            .into_any_element(),
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().child(form_field("Username", fld(self, F::HUsername, Some("user"), window, cx), &t)))
                            .child(div().flex_1().min_w_0().child(form_field("Password", fld(self, F::HPassword, Some("lock"), window, cx), &t)))
                            .into_any_element(),
                    ]))
                    .child(section(vec![
                        form_field("Identity", identity, &t).into_any_element(),
                        form_field("Key", key, &t).into_any_element(),
                        toggle_row("host-cert", "Use org certificate", cert_on, window)
                            .id("host-cert-row")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.update_draft(cx, |h| h.use_org_certificate = !cert_on)
                            }))
                            .into_any_element(),
                    ]))
                    .child(section(vec![
                        form_field("Group", group, &t).into_any_element(),
                        form_field("Jump host", jump, &t).into_any_element(),
                        form_field("Startup snippet", snippet, &t).into_any_element(),
                    ]))
                    .child(section(vec![
                        form_field("Environment", fld(self, F::HEnv, None, window, cx), &t).into_any_element(),
                        form_field("Keepalive (seconds)", fld(self, F::HKeepalive, Some("clock"), window, cx), &t).into_any_element(),
                        toggle_row("host-agent", "Agent forwarding", agent_on, window)
                            .id("host-agent-row")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.update_draft(cx, |h| h.agent_forwarding = !agent_on)
                            }))
                            .into_any_element(),
                    ]))
                    .child(section(vec![
                        form_field("Tags", fld(self, F::HTags, Some("tag"), window, cx), &t).into_any_element(),
                        form_field("Notes", fld(self, F::HNotes, None, window, cx), &t).into_any_element(),
                    ]))
                    .child(
                        div()
                            .px(px(4.0))
                            .py(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.5))
                            .text_color(t.muted)
                            .child(qubit_icon("shield-lock", 12.0, t.muted))
                            .child(SharedString::from(vault_name)),
                    ),
            )
    }

    pub fn submit_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.val(F::Name, cx).trim().to_string();
        if name.is_empty() {
            cx.notify();
            return;
        }
        let Some(vault_id) = self.editor.as_ref().map(|d| d.vault_id).or_else(|| self.target_vault()) else {
            return;
        };
        self.close_modal(window, cx);
        self.vault_op(
            cx,
            "New group",
            move |v| async move {
                v.save_item(vault_id, None, VaultItem::Group(HostGroup { name, ..Default::default() })).await
            },
            |s, id, cx| {
                if s.editor.is_some() {
                    s.update_draft(cx, |h| h.group = Some(id));
                }
            },
        );
    }
}

pub fn short_fp(fp: &str) -> String {
    match fp.strip_prefix("SHA256:") {
        Some(body) => format!("SHA256:{}…", body.chars().take(12).collect::<String>()),
        None if !fp.starts_with("QBT-") && fp.chars().count() > 24 => format!("{}…", fp.chars().take(24).collect::<String>()),
        None => fp.to_string(),
    }
}

fn group_desc(g: &HostGroup) -> String {
    let mut parts = Vec::new();
    if let Some(u) = &g.username {
        parts.push(format!("user {u}"));
    }
    if g.jump_host.is_some() {
        parts.push("jump host".into());
    }
    if g.identity.is_some() {
        parts.push("identity".into());
    }
    parts.join(" · ")
}

