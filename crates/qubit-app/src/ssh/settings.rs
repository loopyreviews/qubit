//! Vault actions behind the app Settings' Account page and the Terminal page: terminal font
//! size and turning on two-factor.

use super::modal::{Modal, Sheet};
use super::widgets::{Tone, btn, code_block, copy_btn, field};
use super::{F, SshWorkspace, validate};
use gpui::{Context, Window, div, prelude::*};
use qubit_ui::{QubitTheme, spx as px};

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
}
