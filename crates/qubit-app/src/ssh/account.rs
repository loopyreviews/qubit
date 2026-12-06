//! Account screens driven by `VaultState`: onboarding (this Mac only, Qubit Cloud, self-hosted;
//! create or sign in), the one-time recovery kit, unlock, and password recovery.

use super::widgets::{Tone, btn, choice_option, error_line, field, form_field};
use super::{F, QUBIT_CLOUD_URL, SshWorkspace, validate};
use gpui::{Context, FontWeight, ObjectFit, SharedString, Window, div, img, prelude::*, relative};
use qubit_model::VaultState;
use qubit_ui::{
    FONT_MONO, QubitTheme, Transition, qubit_card, qubit_icon, qubit_lockup, qubit_pane, spx as px,
    tween, tween_from,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Where {
    Local,
    #[default]
    Cloud,
    SelfHosted,
}

#[derive(Default)]
pub struct Onboarding {
    pub sign_in: bool,
    pub place: Where,
    pub busy: bool,
    pub error: Option<String>,
    pub server: String,
}

impl SshWorkspace {
    fn onboarding_server(&self, cx: &gpui::App) -> Option<String> {
        match self.onboarding.place {
            Where::Local => None,
            Where::Cloud => Some(QUBIT_CLOUD_URL.to_string()),
            Where::SelfHosted => Some(self.val(F::ObServer, cx).trim().trim_end_matches('/').to_string()),
        }
    }

    fn onboarding_errors(&self, cx: &gpui::App) -> Vec<(F, String)> {
        let mut out = Vec::new();
        let sign_in = self.onboarding.sign_in;
        let pw = self.val(F::ObPassword, cx);
        if !sign_in && let Some(e) = validate::required(&self.val(F::ObName, cx), "your name") {
            out.push((F::ObName, e));
        }
        if let Some(e) = validate::email(&self.val(F::ObEmail, cx)) {
            out.push((F::ObEmail, e));
        }
        let pw_err = if sign_in {
            validate::required(&pw, "your master password")
        } else {
            validate::master_password(&pw)
        };
        if let Some(e) = pw_err {
            out.push((F::ObPassword, e));
        }
        if !sign_in && let Some(e) = validate::confirm(&self.val(F::ObConfirm, cx), &pw) {
            out.push((F::ObConfirm, e));
        }
        if self.onboarding.place == Where::SelfHosted
            && let Some(e) = validate::server_url(&self.val(F::ObServer, cx))
        {
            out.push((F::ObServer, e));
        }
        let code = self.val(F::ObTotp, cx);
        if sign_in && !code.trim().is_empty() && let Some(e) = validate::totp(&code) {
            out.push((F::ObTotp, e));
        }
        out
    }

    fn ob_err(&self, f: F, cx: &gpui::App) -> Option<String> {
        let typed = !self.val(f, cx).is_empty();
        if !(self.attempted || typed) {
            return None;
        }
        self.onboarding_errors(cx)
            .into_iter()
            .find(|(g, _)| *g == f)
            .map(|(_, e)| e)
    }

    pub fn submit_onboarding(&mut self, cx: &mut Context<Self>) {
        self.attempted = true;
        if self.onboarding.busy || !self.onboarding_errors(cx).is_empty() {
            cx.notify();
            return;
        }
        let name = self.val(F::ObName, cx).trim().to_string();
        let email = self.val(F::ObEmail, cx).trim().to_string();
        let pw = self.val(F::ObPassword, cx);
        let totp: String = self.val(F::ObTotp, cx).chars().filter(|c| !c.is_whitespace()).collect();
        let server = self.onboarding_server(cx);
        let sign_in = self.onboarding.sign_in;
        self.onboarding.busy = true;
        self.onboarding.error = None;
        cx.notify();
        self.with_vault(
            cx,
            move |v| async move {
                match (sign_in, server) {
                    (true, Some(url)) => {
                        let code = (!totp.is_empty()).then_some(totp.as_str());
                        v.sign_in(&url, &email, &pw, code).await.map(|_| None)
                    }
                    (true, None) => Err(anyhow::anyhow!("signing in needs a server")),
                    (false, Some(url)) => v.sign_up(&url, &name, &email, &pw).await.map(Some),
                    (false, None) => v.create_local_account(&name, &email, &pw).await.map(Some),
                }
            },
            |s, res, cx| {
                s.onboarding.busy = false;
                match res {
                    Ok(kit) => {
                        s.attempted = false;
                        s.recovery_kit = kit;
                        s.kit_copied = false;
                        s.clear(&[F::ObPassword, F::ObConfirm, F::ObTotp], cx);
                        s.refresh(cx);
                    }
                    Err(e) => s.onboarding.error = Some(format!("{e:#}")),
                }
            },
        );
    }

    pub fn submit_unlock(&mut self, cx: &mut Context<Self>) {
        self.attempted = true;
        let pw = self.val(F::UnlockPassword, cx);
        if pw.is_empty() || self.unlock_busy {
            cx.notify();
            return;
        }
        self.unlock_busy = true;
        self.unlock_error = None;
        cx.notify();
        self.with_vault(cx, move |v| async move { v.unlock(&pw).await }, |s, res, cx| {
            s.unlock_busy = false;
            match res {
                Ok(()) => {
                    s.attempted = false;
                    s.clear(&[F::UnlockPassword], cx);
                    s.refresh(cx);
                }
                Err(e) => s.unlock_error = Some(format!("{e:#}")),
            }
        });
    }

    pub fn submit_recover(&mut self, cx: &mut Context<Self>) {
        self.attempted = true;
        let key = self.val(F::RecoverKey, cx);
        let pw = self.val(F::RecoverPassword, cx);
        if validate::recovery_key(&key).is_some()
            || validate::master_password(&pw).is_some()
            || self.unlock_busy
        {
            cx.notify();
            return;
        }
        let (email, server) = match &self.state {
            VaultState::Locked { email, server_url } => (email.clone(), server_url.clone()),
            _ => return,
        };
        self.unlock_busy = true;
        self.unlock_error = None;
        cx.notify();
        self.with_vault(
            cx,
            move |v| async move {
                v.recover(server.as_deref(), &email, key.trim(), &pw).await?;
                v.unlock(&pw).await
            },
            |s, res, cx| {
                s.unlock_busy = false;
                match res {
                    Ok(()) => {
                        s.recovering = false;
                        s.attempted = false;
                        s.clear(&[F::RecoverKey, F::RecoverPassword], cx);
                        s.refresh(cx);
                    }
                    Err(e) => s.unlock_error = Some(format!("{e:#}")),
                }
            },
        );
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.close_all_sessions(cx);
        self.with_vault(cx, |v| async move { v.sign_out().await }, |s, res, cx| match res {
            Ok(()) => {
                s.recovery_kit = None;
                s.refresh(cx);
                s.toast("Signed out".into(), cx);
            }
            Err(e) => s.toast(format!("Sign out failed: {e:#}"), cx),
        });
    }

    pub(crate) fn render_account(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let (key, body) = if let Some(kit) = self.recovery_kit.clone() {
            ("kit", self.render_recovery_kit(kit, window, cx).into_any_element())
        } else {
            match self.state.clone() {
                VaultState::NoAccount => ("ob", self.render_onboarding(window, cx).into_any_element()),
                VaultState::Locked { email, .. } => {
                    ("unlock", self.render_unlock(email, window, cx).into_any_element())
                }
                VaultState::Unlocked(_) => ("none", div().into_any_element()),
            }
        };
        let p = tween_from(gpui::SharedString::from(format!("ssh-account-in-{key}")), 0.0, 1.0, Transition::ms(260, qubit_ui::Ease::SWIFT), window);
        // Side by side like the welcome tour: the form on the left, the vault art on the right
        // (dropped when the window is too narrow for both).
        let zoom = window.rem_size() / gpui::px(16.0);
        let wide = window.viewport_size().width / gpui::px(1.0) / zoom >= 980.0;
        let mode = if t.is_dark() { "dark" } else { "light" };
        let art = wide.then(|| {
            div()
                .relative()
                .flex_shrink_0()
                .w(relative(0.5))
                .h_full()
                .rounded(px(10.0))
                .overflow_hidden()
                .bg(t.card)
                .child(
                    img(SharedString::from(format!("login/art-{mode}.jpg")))
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        // A parent's radius doesn't clip images, so the image carries its own.
                        .rounded(px(10.0))
                        .opacity(p),
                )
        });
        qubit_pane(&t)
            .size_full()
            .p(px(6.0))
            .flex()
            .child(
                div()
                    .id("ssh-account")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .py(px(32.0))
                    .child(
                div()
                    .w(px(420.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(18.0))
                    .opacity(p)
                    .pt(px((1.0 - p) * 8.0))
                    .child(qubit_lockup(51.4, &t))
                    .child(body)
                    .child(
                        div()
                            .id("ssh-homepage")
                            .text_size(px(11.5))
                            .text_color(t.muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(t.ink))
                            .on_click(cx.listener(|_, _, _, cx| cx.open_url(super::QUBIT_HOMEPAGE_URL)))
                            .child(super::QUBIT_HOMEPAGE_URL.trim_start_matches("https://")),
                    ),
            ),
            )
            .children(art)
    }

    fn render_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let sign_in = self.onboarding.sign_in;
        if sign_in && self.onboarding.place == super::account::Where::Local {
            self.onboarding.place = Where::Cloud;
        }
        let place = self.onboarding.place;
        let busy = self.onboarding.busy;
        let pill_x = tween("ssh-ob-seg", if sign_in { 1.0 } else { 0.0 }, Transition::PANEL, window);
        const SEG_W: f32 = 184.0;

        let places: Vec<(Where, &'static str, &'static str, &'static str)> = [
            (Where::Local, "device-desktop", "This Mac only", "No server. Link one later."),
            (Where::Cloud, "cloud", "Qubit Cloud", "Synced and end-to-end encrypted."),
            (Where::SelfHosted, "server", "Self-hosted", "Your own Qubit server."),
        ]
        .into_iter()
        .filter(|(w, ..)| !(sign_in && *w == Where::Local))
        .collect();

        let mut fields = Vec::new();
        if !sign_in {
            fields.push(form_field(
                "Name",
                field(self.input(F::ObName), None, self.ob_err(F::ObName, cx), self.is_focused(F::ObName, window, cx), &t),
                &t,
            ));
        }
        fields.push(form_field(
            "Email",
            field(self.input(F::ObEmail), Some("mail"), self.ob_err(F::ObEmail, cx), self.is_focused(F::ObEmail, window, cx), &t),
            &t,
        ));
        fields.push(form_field(
            "Master password",
            field(self.input(F::ObPassword), Some("lock"), self.ob_err(F::ObPassword, cx), self.is_focused(F::ObPassword, window, cx), &t),
            &t,
        ));
        if !sign_in {
            fields.push(form_field(
                "Confirm",
                field(self.input(F::ObConfirm), Some("lock"), self.ob_err(F::ObConfirm, cx), self.is_focused(F::ObConfirm, window, cx), &t),
                &t,
            ));
        }
        if place == Where::SelfHosted {
            fields.push(form_field(
                "Server",
                field(self.input(F::ObServer), Some("world"), self.ob_err(F::ObServer, cx), self.is_focused(F::ObServer, window, cx), &t),
                &t,
            ));
        }
        if sign_in {
            fields.push(form_field(
                "Two-factor code",
                field(self.input(F::ObTotp), Some("shield-check"), self.ob_err(F::ObTotp, cx), self.is_focused(F::ObTotp, window, cx), &t),
                &t,
            ));
        }
        let invalid = self.attempted && !self.onboarding_errors(cx).is_empty();
        let cta = match (sign_in, place) {
            (true, _) => "Sign in",
            (false, Where::Local) => "Create vault",
            (false, _) => "Create account",
        };

        qubit_card(&t)
            .w_full()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Create / Sign in switch with sliding pill
            .child(
                div().p(px(3.0)).rounded(px(999.0)).bg(t.pill_secondary).child(
                    div()
                        .relative()
                        .flex()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(pill_x * SEG_W))
                                .w(px(SEG_W))
                                .h(px(28.0))
                                .rounded(px(999.0))
                                .bg(t.card),
                        )
                        .children([("Create account", false), ("Sign in", true)].into_iter().map(
                            |(label, si)| {
                                div()
                                    .id(SharedString::from(format!("ob-seg-{label}")))
                                    .relative()
                                    .w(px(SEG_W))
                                    .h(px(28.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .font_weight(if si == sign_in { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                    .text_color(if si == sign_in { t.ink } else { t.muted })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.onboarding.sign_in = si;
                                        this.onboarding.error = None;
                                        this.attempted = false;
                                        cx.notify();
                                    }))
                                    .child(label)
                            },
                        )),
                ),
            )
            // Where the vault lives
            .child(
                div().flex().flex_col().gap(px(2.0)).children(places.into_iter().map(
                    |(w, icon, title, desc)| {
                        choice_option(
                            SharedString::from(format!("ob-place-{title}")),
                            icon,
                            None,
                            title,
                            Some(desc.into()),
                            place == w,
                            &t,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.onboarding.place = w;
                            this.onboarding.error = None;
                            cx.notify();
                        }))
                    },
                )),
            )
            .child(div().flex().flex_col().gap(px(10.0)).children(fields))
            .when_some(self.onboarding.error.clone(), |d, e| d.child(error_line(e)))
            .child(
                btn("ob-submit", if busy { "Working…" } else { cta }, None, Tone::Primary, !busy && !invalid, &t)
                    .w_full()
                    .h(px(34.0))
                    .on_click(cx.listener(|this, _, _, cx| this.submit_onboarding(cx))),
            )
    }

    fn render_recovery_kit(
        &mut self,
        kit: qubit_model::RecoveryKit,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let copied = self.kit_copied;
        let key = kit.recovery_key.clone();
        qubit_card(&t)
            .w_full()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .size(px(40.0))
                            .rounded(px(999.0))
                            .bg(qubit_ui::hex(0xf5c518))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(qubit_icon("key", 20.0, qubit_ui::hex(0x111111))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(18.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child("Save your recovery kit"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child("It's the only way back in if you forget your master password."),
                            ),
                    ),
            )
            .child(
                div()
                    .rounded(px(10.0))
                    .bg(t.obsidian_code)
                    .px(px(14.0))
                    .py(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t.obsidian_muted)
                            .child(SharedString::from(kit.email.clone())),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(15.0))
                            .line_height(px(22.0))
                            .text_color(t.obsidian_ink)
                            .child(SharedString::from(key.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(qubit_icon("alert-triangle", 13.0, t.warn))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(t.ink_soft)
                            .child("Store it offline. Qubit can't reset your password or read your vault."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        btn(
                            "kit-copy",
                            if copied { "Copied" } else { "Copy" },
                            Some(if copied { "check" } else { "copy" }),
                            if copied { Tone::Create } else { Tone::Secondary },
                            true,
                            &t,
                        )
                        .flex_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.kit_copied = true;
                            this.copy("recovery-kit", key.clone(), cx);
                        })),
                    )
                    .child(
                        btn("kit-done", "I've stored it", None, Tone::Primary, true, &t)
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recovery_kit = None;
                                this.kit_copied = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_unlock(&mut self, email: String, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let busy = self.unlock_busy;
        let recovering = self.recovering;
        let fields = if recovering {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(form_field(
                    "Recovery key",
                    field(
                        self.input(F::RecoverKey),
                        Some("key"),
                        self.err(F::RecoverKey, validate::recovery_key, cx),
                        self.is_focused(F::RecoverKey, window, cx),
                        &t,
                    ),
                    &t,
                ))
                .child(form_field(
                    "New master password",
                    field(
                        self.input(F::RecoverPassword),
                        Some("lock"),
                        self.err(F::RecoverPassword, validate::master_password, cx),
                        self.is_focused(F::RecoverPassword, window, cx),
                        &t,
                    ),
                    &t,
                ))
        } else {
            div().child(field(
                self.input(F::UnlockPassword),
                Some("lock"),
                self.err(F::UnlockPassword, |v| validate::required(v, "your master password"), cx),
                self.is_focused(F::UnlockPassword, window, cx),
                &t,
            ))
        };
        qubit_card(&t)
            .w_full()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(super::widgets::avatar(&email, 32.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(if recovering { "Reset master password" } else { "Unlock vault" }),
                            )
                            .child(div().text_size(px(12.0)).text_color(t.muted).truncate().child(email)),
                    ),
            )
            .child(fields)
            .when_some(self.unlock_error.clone(), |d, e| d.child(error_line(e)))
            .child(
                btn(
                    "unlock-submit",
                    match (busy, recovering) {
                        (true, _) => "Working…",
                        (false, true) => "Reset",
                        (false, false) => "Unlock",
                    },
                    Some(if recovering { "key" } else { "lock-open" }),
                    Tone::Primary,
                    !busy,
                    &t,
                )
                .w_full()
                .h(px(34.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if recovering {
                        this.submit_recover(cx)
                    } else {
                        this.submit_unlock(cx)
                    }
                })),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .id("unlock-forgot")
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(t.ink))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.recovering = !this.recovering;
                                this.unlock_error = None;
                                this.attempted = false;
                                let f = if this.recovering { F::RecoverKey } else { F::UnlockPassword };
                                this.focus(f, window, cx);
                                cx.notify();
                            }))
                            .child(if recovering { "Back" } else { "Use recovery key" }),
                    )
                    .child(
                        div()
                            .id("unlock-signout")
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(t.err))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_modal(super::modal::Modal::ConfirmSignOut, window, cx);
                            }))
                            .child("Sign out"),
                    ),
            )
    }
}
