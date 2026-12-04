//! SSH settings: terminal font size, default keepalive, auto-lock, sync status, two-factor,
//! account (lock, sign out). Every control saves as it changes.

use super::modal::{Modal, Sheet};
use super::prefs::{AUTO_LOCKS, FONT_SIZES, KEEPALIVES, auto_lock_label, keepalive_label};
use super::widgets::{
    Tone, ago, badge, btn, code_block, copy_btn, field, green, menu_option, mono_pill, page_header,
    red, setting_row,
};
use super::{Dropdown, F, QUBIT_CLOUD_URL, SshWorkspace, validate};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*};
use qubit_ui::{QubitTheme, qubit_pane, qubit_spinner, spx as px};

impl SshWorkspace {
    pub fn set_font_px(&mut self, size: f32, cx: &mut Context<Self>) {
        self.dropdown = None;
        self.prefs.terminal_font_px = size;
        for tab in &self.tabs {
            tab.terminal.update(cx, |term, cx| term.set_font_size(size, cx));
        }
        self.save_prefs(cx);
        cx.notify();
    }

    pub fn start_totp(&mut self, cx: &mut Context<Self>) {
        self.vault_op(cx, "Starting two-factor setup", |v| async move { v.begin_totp().await }, |s, (url, secret), cx| {
            s.modal = Some(Modal::Totp { url, secret });
            s.modal_gen = s.modal_gen.wrapping_add(1);
            s.clear(&[F::TotpCode], cx);
            cx.notify();
        });
    }

    pub fn sheet_totp(&mut self, url: String, secret: String, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        if !self.is_focused(F::TotpCode, window, cx) && self.val(F::TotpCode, cx).is_empty() {
            self.focus(F::TotpCode, window, cx);
        }
        let err = self.err(F::TotpCode, validate::totp, cx);
        let ok = validate::totp(&self.val(F::TotpCode, cx)).is_none();
        let grouped: String = secret
            .chars()
            .collect::<Vec<_>>()
            .chunks(4)
            .map(|c| c.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join(" ");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(code_block(
                grouped,
                Some(copy_btn("totp-copy", self.just_copied("totp-secret"), &t).on_click(cx.listener(move |this, _, _, cx| this.copy("totp-secret", secret.clone(), cx))).into_any_element()),
                &t,
            ))
            .child(
                div().flex().child(
                    btn("totp-url", if self.just_copied("totp-url") { "Copied" } else { "Copy otpauth link" }, Some("link"), Tone::Secondary, true, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.copy("totp-url", url.clone(), cx))),
                ),
            )
            .child(super::widgets::form_field("Code", field(self.input(F::TotpCode), Some("shield-lock"), err, self.is_focused(F::TotpCode, window, cx), &t), &t));
        Sheet::new("Two-factor authentication")
            .line("Add this secret to your authenticator app, then enter the code it shows.")
            .body(body)
            .primary("Turn on", Tone::Create, ok)
            .width(440.0)
    }

    pub fn submit_totp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.val(F::TotpCode, cx).trim().to_string();
        if validate::totp(&code).is_some() {
            cx.notify();
            return;
        }
        self.close_modal(window, cx);
        self.vault_op(cx, "Turning on two-factor", move |v| async move { v.confirm_totp(&code).await }, |s, _, cx| {
            s.refresh(cx);
            s.toast("Two-factor is on".into(), cx);
        });
    }

    fn choice_menu<T: Copy + PartialEq + 'static>(
        &mut self,
        dd: Dropdown,
        icon: &'static str,
        current: T,
        options: &[T],
        label: fn(T) -> String,
        set: fn(&mut Self, T, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let opts: Vec<AnyElement> = options
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let v = *v;
                menu_option(SharedString::from(format!("{dd:?}-{i}")), icon, None, label(v), None, v == current, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dropdown = None;
                        set(this, v, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        div().w(px(180.0)).child(self.picker(dd, icon, label(current), false, opts, window, cx)).into_any_element()
    }

    pub(crate) fn render_settings(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let header = page_header("Settings", None, enter, vec![], &t);
        let font = self.choice_menu(
            Dropdown::FontSize, "terminal", self.prefs.terminal_font_px, &FONT_SIZES,
            |v| format!("{v:.0} px"),
            |s, v, cx| s.set_font_px(v, cx),
            window, cx,
        );
        let keepalive = self.choice_menu(
            Dropdown::Keepalive, "activity", self.prefs.default_keepalive_secs, &KEEPALIVES,
            keepalive_label,
            |s, v, cx| {
                s.prefs.default_keepalive_secs = v;
                s.save_prefs(cx);
            },
            window, cx,
        );
        let autolock = self.choice_menu(
            Dropdown::AutoLock, "lock", self.prefs.auto_lock_mins, &AUTO_LOCKS,
            auto_lock_label,
            |s, v, cx| {
                s.prefs.auto_lock_mins = v;
                s.save_prefs(cx);
            },
            window, cx,
        );

        let account = self.account().cloned();
        let server = account.as_ref().and_then(|a| a.server_url.clone());
        let totp_on = account.as_ref().is_some_and(|a| a.totp_enabled);

        let sync_status: AnyElement = if self.syncing {
            div().flex().items_center().gap(px(8.0)).child(qubit_spinner(13.0, t.muted, window, cx)).child(div().text_size(px(12.0)).text_color(t.muted).child("Syncing…")).into_any_element()
        } else if let Some(e) = &self.sync_error {
            div().max_w(px(280.0)).truncate().text_size(px(12.0)).text_color(red()).child(e.clone()).into_any_element()
        } else if let Some(at) = self.last_sync.as_ref().and_then(|r| r.at) {
            div().text_size(px(12.0)).text_color(t.muted).child(format!("Synced {}", ago(at))).into_any_element()
        } else {
            div().text_size(px(12.0)).text_color(t.muted).child("Not synced yet").into_any_element()
        };

        let card = |rows: Vec<AnyElement>| {
            div().rounded(px(11.0)).bg(t.card).flex().flex_col().py(px(4.0)).children(rows)
        };
        let section = |title: &'static str, c: gpui::Div| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().px(px(4.0)).child(super::widgets::section_title(title, &t)))
                .child(c)
        };

        let terminal = card(vec![
            setting_row("Font size", None, font, &t).into_any_element(),
            setting_row("Keepalive", Some("Default for hosts without their own"), keepalive, &t).into_any_element(),
        ]);
        let security = card(vec![
            setting_row("Auto-lock", Some("Locks the vault when you step away"), autolock, &t).into_any_element(),
            setting_row(
                "Two-factor",
                Some("Asked when signing in on a new device"),
                if totp_on {
                    badge("ON", green(), gpui::white(), Some("check")).into_any_element()
                } else if server.is_some() {
                    btn("set-totp", "Turn on", Some("shield-lock"), Tone::Secondary, true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.start_totp(cx)))
                        .into_any_element()
                } else {
                    div().text_size(px(12.0)).text_color(t.muted).child("Needs a sync server").into_any_element()
                },
                &t,
            )
            .into_any_element(),
            setting_row(
                "Lock now",
                None,
                btn("set-lock", "Lock", Some("lock"), Tone::Secondary, true, &t).on_click(cx.listener(|this, _, _, cx| this.lock(cx))),
                &t,
            )
            .into_any_element(),
        ]);
        let mut sync_rows = vec![
            setting_row(
                "Server",
                if server.is_some() { None } else { Some("Your vault stays encrypted on this Mac") },
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(super::widgets::status_dot(if server.is_some() { green() } else { t.muted }, 7.0))
                    .child(div().text_size(px(12.5)).text_color(t.ink).child(match server.as_deref() {
                        Some(u) if u.trim_end_matches('/') == QUBIT_CLOUD_URL => "Qubit Cloud".to_string(),
                        Some(u) => u.trim_start_matches("https://").to_string(),
                        None => "This Mac only".to_string(),
                    })),
                &t,
            )
            .into_any_element(),
        ];
        if server.is_some() {
            sync_rows.push(setting_row(
                "Status",
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(sync_status)
                    .child(
                        btn("set-sync", "Sync now", Some("refresh"), Tone::Secondary, !self.syncing, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.sync_now(true, cx))),
                    ),
                &t,
            )
            .into_any_element());
        }
        let sync = card(sync_rows);
        let acct = card(vec![
            setting_row(
                account.as_ref().map(|a| if a.name.trim().is_empty() { a.email.clone() } else { a.name.clone() }).unwrap_or_default(),
                None,
                div().text_size(px(12.5)).text_color(t.muted).child(account.as_ref().map(|a| a.email.clone()).unwrap_or_default()),
                &t,
            )
            .into_any_element(),
            setting_row(
                "Key fingerprint",
                Some("Teammates compare this before confirming you"),
                mono_pill(account.as_ref().map(|a| a.key_fingerprint.clone()).unwrap_or_default(), &t),
                &t,
            )
            .into_any_element(),
            setting_row(
                "Sign out",
                Some("Erases this Mac's copy of the vault"),
                btn("set-signout", "Sign out", Some("logout"), Tone::Danger, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::ConfirmSignOut, window, cx))),
                &t,
            )
            .into_any_element(),
        ]);

        qubit_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            .child(header)
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .max_w(px(720.0))
                            .flex()
                            .flex_col()
                            .gap(px(18.0))
                            .pb(px(20.0))
                            .child(section("Terminal", terminal))
                            .child(section("Security", security))
                            .child(section("Sync", sync))
                            .child(section("Account", acct)),
                    ),
            )
    }
}
