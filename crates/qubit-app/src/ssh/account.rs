//! Account screens driven by `VaultState`: onboarding, the one-time recovery kit, unlock, and
//! password recovery.
//!
//! Onboarding goes one step at a time: pick where the vault lives (this computer, Qubit Cloud or a
//! self-hosted server), give a self-hosted server's address, see what the server says about itself,
//! then the email and master password, then the two-factor code if the account has one.

use std::time::Duration;

use super::otp::{self, OtpState};
use super::widgets::{Tone, avatar, btn, choice_option, error_line, field, field_lead, form_field};
use super::{F, QUBIT_CLOUD_URL, SshWorkspace, validate};
use gpui::{Context, Div, FontWeight, ObjectFit, SharedString, Window, div, img, prelude::*, relative};
use qubit_model::VaultState;
use qubit_ui::{
    FONT_MONO, QubitTheme, Transition, qubit_card, qubit_icon, qubit_icon_button, qubit_lockup, qubit_pane,
    qubit_spinner, spx as px, tween, tween_from,
};
use qubit_vault::proto::{ServerInfo, codes};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Where {
    Local,
    #[default]
    Cloud,
    SelfHosted,
}

/// Where onboarding is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Step {
    /// Create or sign in, and where the vault lives.
    #[default]
    Place,
    /// A self-hosted server's address.
    Server,
    /// Name, email and master password.
    Credentials,
    /// The account has two-factor on: the six-digit code.
    Totp,
}

#[derive(Default)]
pub struct Onboarding {
    pub sign_in: bool,
    pub place: Where,
    pub step: Step,
    /// Bumped on every step change so the new step slides in; `back` slides it the other way.
    pub step_gen: usize,
    pub back: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// The server this device last used, to fill in the self-hosted address.
    pub server: String,
    /// What the chosen server said about itself, and the URL it said it from.
    pub info: Option<(String, ServerInfo)>,
    /// The field to focus on the next frame (set from async callbacks, which have no window).
    pub focus_next: Option<F>,
    pub otp: OtpState,
    /// Keeps this screen up for a moment after a code is accepted, so its animation can finish.
    pub holding: bool,
}

impl Onboarding {
    /// A request is out, or an accepted code is finishing its animation: nothing may submit or
    /// change step. During the hold the vault is already unlocked and the code already used.
    pub fn locked(&self) -> bool {
        self.busy || self.holding
    }
}

/// The sentence to show for a failed request.
fn friendly(e: &anyhow::Error) -> String {
    if qubit_vault::is_offline(e) {
        return "Couldn't reach the server. Check the address and your connection.".into();
    }
    match qubit_vault::server_error(e).map(|s| s.code.as_str()) {
        Some(codes::INVALID_CREDENTIALS) => "Wrong email or master password.".into(),
        Some(codes::TOTP_INVALID) => "That code is wrong or was already used.".into(),
        Some(codes::RATE_LIMITED) => "Too many attempts. Try again in a minute.".into(),
        Some(codes::SIGNUPS_DISABLED) => "This server isn't taking new accounts.".into(),
        _ => format!("{e:#}"),
    }
}

/// `https://vault.example.com/` → `vault.example.com`.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.trim_end_matches('/').to_string()
}

impl SshWorkspace {
    fn onboarding_server(&self, cx: &gpui::App) -> Option<String> {
        match self.onboarding.place {
            Where::Local => None,
            Where::Cloud => Some(QUBIT_CLOUD_URL.to_string()),
            Where::SelfHosted => Some(self.val(F::ObServer, cx).trim().trim_end_matches('/').to_string()),
        }
    }

    /// The problems with what's typed on the current step.
    fn onboarding_errors(&self, cx: &gpui::App) -> Vec<(F, String)> {
        let mut out = Vec::new();
        let sign_in = self.onboarding.sign_in;
        match self.onboarding.step {
            Step::Place => {}
            Step::Server => {
                if let Some(e) = validate::server_url(&self.val(F::ObServer, cx)) {
                    out.push((F::ObServer, e));
                }
            }
            Step::Credentials => {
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
            }
            Step::Totp => {
                if let Some(e) = validate::totp(&self.val(F::ObTotp, cx)) {
                    out.push((F::ObTotp, e));
                }
            }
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

    /// Move to `step`, focusing its first field.
    fn ob_go(&mut self, step: Step, back: bool, cx: &mut Context<Self>) {
        let ob = &mut self.onboarding;
        ob.step = step;
        ob.back = back;
        ob.step_gen += 1;
        ob.error = None;
        ob.busy = false;
        self.attempted = false;
        ob.focus_next = match step {
            Step::Place => None,
            Step::Server => Some(F::ObServer),
            Step::Credentials if ob.sign_in => Some(F::ObEmail),
            Step::Credentials => Some(F::ObName),
            Step::Totp => Some(F::ObTotp),
        };
        if step == Step::Totp {
            ob.otp.reset();
        }
        cx.notify();
    }

    fn ob_back(&mut self, cx: &mut Context<Self>) {
        if self.onboarding.locked() {
            return;
        }
        let prev = match self.onboarding.step {
            Step::Place => return,
            Step::Server => Step::Place,
            Step::Credentials if self.onboarding.place == Where::SelfHosted => Step::Server,
            Step::Credentials => Step::Place,
            Step::Totp => Step::Credentials,
        };
        if prev == Step::Credentials {
            self.clear(&[F::ObTotp], cx);
        }
        self.ob_go(prev, true, cx);
    }

    /// Back to the first step with nothing secret left in the fields.
    fn reset_onboarding(&mut self, cx: &mut Context<Self>) {
        self.clear(&[F::ObPassword, F::ObConfirm, F::ObTotp], cx);
        let ob = &mut self.onboarding;
        ob.step = Step::Place;
        ob.info = None;
        ob.otp.reset();
        ob.holding = false;
        ob.busy = false;
        ob.error = None;
        self.attempted = false;
    }

    /// The first step: the user picked where the vault lives.
    fn choose_place(&mut self, w: Where, cx: &mut Context<Self>) {
        if self.onboarding.locked() {
            return;
        }
        self.onboarding.place = w;
        self.onboarding.error = None;
        match w {
            Where::Local => self.ob_go(Step::Credentials, false, cx),
            Where::Cloud => self.connect_server(QUBIT_CLOUD_URL.to_string(), cx),
            Where::SelfHosted => {
                if self.val(F::ObServer, cx).is_empty() && self.onboarding.server.trim_end_matches('/') != QUBIT_CLOUD_URL {
                    let s = self.onboarding.server.clone();
                    self.set_val(F::ObServer, &s, cx);
                }
                self.ob_go(Step::Server, false, cx);
            }
        }
    }

    /// Ask the server about itself, then go on to the credentials if it can take this account.
    fn connect_server(&mut self, url: String, cx: &mut Context<Self>) {
        self.onboarding.busy = true;
        self.onboarding.error = None;
        cx.notify();
        let u = url.clone();
        self.with_vault(
            cx,
            move |v| async move { v.server_info(&u).await },
            move |s, res, cx| {
                s.onboarding.busy = false;
                let info = match res {
                    Ok(info) => info,
                    Err(e) => {
                        s.onboarding.error = Some(if qubit_vault::server_error(&e).is_some() {
                            friendly(&e)
                        } else {
                            format!("Couldn't reach a Qubit server at {}.", host_of(&url))
                        });
                        cx.notify();
                        return;
                    }
                };
                let blocked = if info.setup_needed {
                    Some(match &info.web_url {
                        Some(web) => format!("This server isn't set up yet. Finish setup at {web}/setup first."),
                        None => "This server isn't set up yet. Finish its setup first.".to_string(),
                    })
                } else if !s.onboarding.sign_in && !info.signups_allowed {
                    Some("This server isn't taking new accounts. Sign in instead, or ask its admin for an invite.".into())
                } else {
                    None
                };
                s.onboarding.info = Some((url, info));
                match blocked {
                    Some(e) => {
                        s.onboarding.error = Some(e);
                        cx.notify();
                    }
                    None => s.ob_go(Step::Credentials, false, cx),
                }
            },
        );
    }

    /// Enter, or the step's button.
    pub fn submit_onboarding(&mut self, cx: &mut Context<Self>) {
        self.attempted = true;
        if self.onboarding.locked() || !self.onboarding_errors(cx).is_empty() {
            cx.notify();
            return;
        }
        match self.onboarding.step {
            Step::Place => {}
            Step::Server => {
                if let Some(url) = self.onboarding_server(cx) {
                    self.connect_server(url, cx);
                }
            }
            Step::Credentials | Step::Totp => self.submit_credentials(cx),
        }
    }

    fn submit_credentials(&mut self, cx: &mut Context<Self>) {
        let name = self.val(F::ObName, cx).trim().to_string();
        let email = self.val(F::ObEmail, cx).trim().to_string();
        let pw = self.val(F::ObPassword, cx);
        let totp = otp::sanitize(&self.val(F::ObTotp, cx));
        let server = self.onboarding_server(cx);
        let sign_in = self.onboarding.sign_in;
        let with_code = self.onboarding.step == Step::Totp;
        self.onboarding.busy = true;
        self.onboarding.error = None;
        if with_code {
            self.onboarding.otp.checking(true);
        }
        cx.notify();
        self.with_vault(
            cx,
            move |v| async move {
                match (sign_in, server) {
                    (true, Some(url)) => {
                        let code = with_code.then_some(totp.as_str());
                        v.sign_in(&url, &email, &pw, code).await.map(|_| None)
                    }
                    (true, None) => Err(anyhow::anyhow!("signing in needs a server")),
                    (false, Some(url)) => v.sign_up(&url, &name, &email, &pw).await.map(Some),
                    (false, None) => v.create_local_account(&name, &email, &pw).await.map(Some),
                }
            },
            move |s, res, cx| {
                s.onboarding.busy = false;
                match res {
                    Ok(kit) if with_code => {
                        // Hold the screen while the accepted code sweeps green, then let go.
                        s.recovery_kit = kit;
                        s.onboarding.otp.accepted();
                        s.onboarding.holding = true;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_millis(650)).await;
                            let _ = this.update(cx, |s, cx| {
                                s.reset_onboarding(cx);
                                s.refresh(cx);
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    Ok(kit) => {
                        s.recovery_kit = kit;
                        s.kit_copied = false;
                        s.reset_onboarding(cx);
                        s.refresh(cx);
                    }
                    Err(e) if qubit_vault::server_error(&e).is_some_and(|x| x.is(codes::TOTP_REQUIRED)) => {
                        s.ob_go(Step::Totp, false, cx);
                    }
                    Err(e) if with_code && qubit_vault::server_error(&e).is_some_and(|x| x.is(codes::TOTP_INVALID)) => {
                        s.onboarding.otp.rejected();
                        s.onboarding.error = Some(friendly(&e));
                        s.clear(&[F::ObTotp], cx);
                        s.onboarding.focus_next = Some(F::ObTotp);
                    }
                    Err(e) => {
                        s.onboarding.otp.checking(false);
                        s.onboarding.error = Some(friendly(&e));
                    }
                }
                cx.notify();
            },
        );
    }

    /// The code field changed: digits only, and six of them go straight off to be checked.
    pub(crate) fn on_totp_changed(&mut self, text: &str, cx: &mut Context<Self>) {
        let clean = otp::sanitize(text);
        if clean != text {
            self.set_val(F::ObTotp, &clean, cx);
        }
        self.onboarding.otp.changed(clean.len());
        if self.onboarding.step == Step::Totp {
            self.onboarding.error = None;
            if clean.len() == otp::LEN && !self.onboarding.locked() {
                self.submit_onboarding(cx);
            }
        }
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

    /// Check the version on the first successful sync after unlock, on manual sync, and
    /// occasionally in the background. The vault change feed picks up a new thumbnail.
    pub(super) fn refresh_avatar(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if self.account().is_none_or(|a| a.server_url.is_none())
            || (!explicit && self.avatar_checked.is_some_and(|at| at.elapsed() < Duration::from_secs(300)))
        {
            return;
        }
        self.avatar_checked = Some(web_time::Instant::now());
        self.with_vault(cx, |v| async move { v.refresh_avatar().await }, |s, result, _| {
            if result.is_err() {
                // Keep the last good picture offline and retry on the next sync.
                s.avatar_checked = None;
            }
        });
    }

    pub(crate) fn account_avatar(&self, name: &str, size: f32) -> gpui::AnyElement {
        let Some(picture) = &self.avatar else {
            return avatar(name, size).into_any_element();
        };
        let name = name.to_owned();
        img(picture.clone())
            .size(px(size))
            .flex_shrink_0()
            .rounded(px(size / 2.0))
            .with_fallback(move || avatar(&name, size).into_any_element())
            .into_any_element()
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
        let body = if self.onboarding.holding {
            self.render_onboarding(window, cx).into_any_element()
        } else if let Some(kit) = self.recovery_kit.clone() {
            self.render_recovery_kit(kit, window, cx).into_any_element()
        } else {
            match self.state.clone() {
                VaultState::NoAccount => self.render_onboarding(window, cx).into_any_element(),
                VaultState::Locked { email, .. } => self.render_unlock(email, window, cx).into_any_element(),
                VaultState::Unlocked(_) => div().into_any_element(),
            }
        };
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
                        .rounded(px(10.0)),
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
                    .child(qubit_lockup(51.4, &t))
                    .child(body),
            ),
            )
            .children(art)
    }

    fn render_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        if let Some(f) = self.onboarding.focus_next.take() {
            self.focus(f, window, cx);
        }
        let step = self.onboarding.step;
        let body = match step {
            Step::Place => self.render_ob_place(window, cx),
            Step::Server => self.render_ob_server(window, cx),
            Step::Credentials => self.render_ob_credentials(window, cx),
            Step::Totp => self.render_ob_totp(window, cx),
        };
        // Each step slides in from the side it comes from.
        let p = tween_from(
            SharedString::from(format!("ob-step-{}", self.onboarding.step_gen)),
            if self.onboarding.step_gen == 0 { 1.0 } else { 0.0 },
            1.0,
            Transition::PANEL,
            window,
        );
        let dir = if self.onboarding.back { -1.0 } else { 1.0 };
        qubit_card(&t)
            .w_full()
            .p(px(18.0))
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .left(px((1.0 - p) * 14.0 * dir))
                    .opacity(p)
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .children(body),
            )
    }

    /// The submit button for a step.
    fn ob_button(&self, label: &'static str, busy_label: &'static str, enabled: bool, t: &QubitTheme, cx: &mut Context<Self>) -> Div {
        let busy = self.onboarding.busy;
        div().child(
            btn("ob-submit", if busy { busy_label } else { label }, None, Tone::Primary, enabled && !busy, t)
                .w_full()
                .h(px(34.0))
                .on_click(cx.listener(|this, _, _, cx| this.submit_onboarding(cx))),
        )
    }

    /// Back arrow, then what's been chosen so far: the server (with what it said about itself),
    /// or this computer.
    fn render_ob_header(&self, cx: &mut Context<Self>) -> Div {
        let t = QubitTheme::of(cx);
        let info = self.onboarding.info.as_ref().map(|(url, i)| (host_of(url), i.version.clone()));
        let (icon, title, line): (&str, String, String) = match (self.onboarding.place, self.onboarding.step) {
            (Where::Local, _) => (
                "device-desktop",
                qubit_ui::keys("This Mac only", "This PC only").into(),
                "Stays on this computer. Link a server later.".into(),
            ),
            (Where::SelfHosted, Step::Server) => ("server", "Self-hosted".into(), "Your own Qubit server.".into()),
            (Where::Cloud, _) => (
                "cloud",
                "Qubit Cloud".into(),
                match info {
                    Some((host, v)) => format!("{host} · v{v}"),
                    None => host_of(QUBIT_CLOUD_URL),
                },
            ),
            (Where::SelfHosted, _) => match info {
                Some((host, v)) => ("server", host, format!("Qubit server · v{v}")),
                None => ("server", "Self-hosted".into(), "Your own Qubit server.".into()),
            },
        };
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                qubit_icon_button("ob-back", "chevron-left", &t)
                    .ml(px(-6.0))
                    .on_click(cx.listener(|this, _, _, cx| this.ob_back(cx))),
            )
            .child(
                div()
                    .size(px(32.0))
                    .rounded(px(9.0))
                    .bg(t.pill_secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(qubit_icon(icon, 16.0, t.ink)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.ink).truncate().child(title))
                    .child(div().text_size(px(11.5)).text_color(t.muted).truncate().child(line)),
            )
    }

    fn render_ob_place(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = QubitTheme::of(cx);
        let sign_in = self.onboarding.sign_in;
        if sign_in && self.onboarding.place == Where::Local {
            self.onboarding.place = Where::Cloud;
        }
        let place = self.onboarding.place;
        let busy = self.onboarding.busy;
        let pill_x = tween("ssh-ob-seg", if sign_in { 1.0 } else { 0.0 }, Transition::PANEL, window);
        const SEG_W: f32 = 184.0;

        let places: Vec<(Where, &'static str, &'static str, &'static str)> = [
            (Where::Local, "device-desktop", qubit_ui::keys("This Mac only", "This PC only"), "No server. Link one later."),
            (Where::Cloud, "cloud", "Qubit Cloud", "Synced and end-to-end encrypted."),
            (Where::SelfHosted, "server", "Self-hosted", "Your own Qubit server."),
        ]
        .into_iter()
        .filter(|(w, ..)| !(sign_in && *w == Where::Local))
        .collect();

        let tabs = div().p(px(3.0)).rounded(px(999.0)).bg(t.pill_secondary).child(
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
                .children([("Create account", false), ("Sign in", true)].into_iter().map(|(label, si)| {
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
                            if this.onboarding.locked() {
                                return;
                            }
                            this.onboarding.sign_in = si;
                            this.onboarding.error = None;
                            this.attempted = false;
                            cx.notify();
                        }))
                        .child(label)
                })),
        );

        let options = div().flex().flex_col().gap(px(2.0)).children(places.into_iter().map(|(w, icon, title, desc)| {
            let loading = busy && place == w;
            choice_option(
                SharedString::from(format!("ob-place-{title}")),
                icon,
                None,
                title,
                Some(desc.into()),
                false,
                &t,
            )
            // Every option leads on, so it carries an arrow rather than a check.
            .child(if loading {
                qubit_spinner(14.0, t.muted, window, cx).into_any_element()
            } else {
                qubit_icon("chevron-right", 14.0, t.muted).into_any_element()
            })
            .on_click(cx.listener(move |this, _, _, cx| this.choose_place(w, cx)))
        }));

        let mut out = vec![tabs.into_any_element(), options.into_any_element()];
        if let Some(e) = self.onboarding.error.clone() {
            out.push(error_line(e).into_any_element());
        }
        out
    }

    fn render_ob_server(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = QubitTheme::of(cx);
        let invalid = self.attempted && !self.onboarding_errors(cx).is_empty();
        let mut out = vec![
            self.render_ob_header(cx).into_any_element(),
            form_field(
                "Server address",
                field(self.input(F::ObServer), Some("world"), self.ob_err(F::ObServer, cx), self.is_focused(F::ObServer, window, cx), &t),
                &t,
            )
            .into_any_element(),
        ];
        if let Some(e) = self.onboarding.error.clone() {
            out.push(error_line(e).into_any_element());
        }
        out.push(self.ob_button("Continue", "Connecting…", !invalid, &t, cx).into_any_element());
        out
    }

    fn render_ob_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = QubitTheme::of(cx);
        let sign_in = self.onboarding.sign_in;
        let email = self.val(F::ObEmail, cx);
        // The account's picture leads the email once it's a real address.
        let who = match self.val(F::ObName, cx).trim() {
            n if !sign_in && !n.is_empty() => n.to_string(),
            _ => email.trim().to_string(),
        };
        let lead = if validate::email(&email).is_none() {
            avatar(&who, 18.0).ml(px(-5.0)).into_any_element()
        } else {
            qubit_icon("mail", 13.0, t.muted).into_any_element()
        };

        let mut out = vec![self.render_ob_header(cx).into_any_element()];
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
            field_lead(self.input(F::ObEmail), Some(lead), self.ob_err(F::ObEmail, cx), self.is_focused(F::ObEmail, window, cx), &t),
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
        out.push(div().flex().flex_col().gap(px(10.0)).children(fields).into_any_element());
        if let Some(e) = self.onboarding.error.clone() {
            out.push(error_line(e).into_any_element());
        }
        let invalid = self.attempted && !self.onboarding_errors(cx).is_empty();
        let cta = match (sign_in, self.onboarding.place) {
            (true, _) => "Sign in",
            (false, Where::Local) => "Create vault",
            (false, _) => "Create account",
        };
        out.push(self.ob_button(cta, "Working…", !invalid, &t, cx).into_any_element());
        out
    }

    fn render_ob_totp(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = QubitTheme::of(cx);
        let email = self.val(F::ObEmail, cx).trim().to_string();
        let focused = self.is_focused(F::ObTotp, window, cx);
        let code = self.val(F::ObTotp, cx);
        let field = otp::otp_field("ob-otp", self.input(F::ObTotp), &self.onboarding.otp, focused, window, cx, &t);
        let mut out = vec![
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    qubit_icon_button("ob-back", "chevron-left", &t)
                        .ml(px(-6.0))
                        .on_click(cx.listener(|this, _, _, cx| this.ob_back(cx))),
                )
                .child(avatar(&email, 32.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.ink)
                                .child("Two-factor authentication"),
                        )
                        .child(div().text_size(px(11.5)).text_color(t.muted).truncate().child(email)),
                )
                .into_any_element(),
            div()
                .text_size(px(12.5))
                .line_height(px(17.0))
                .text_color(t.ink_soft)
                .child("Enter the 6-digit code from your authenticator app.")
                .into_any_element(),
            div().py(px(4.0)).flex().justify_center().child(field).into_any_element(),
        ];
        if let Some(e) = self.onboarding.error.clone() {
            out.push(div().flex().justify_center().child(error_line(e)).into_any_element());
        }
        let ready = validate::totp(&code).is_none();
        let label = if self.onboarding.otp.success { "Signed in" } else { "Verify" };
        out.push(self.ob_button(label, "Checking…", ready && !self.onboarding.otp.success, &t, cx).into_any_element());
        out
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
                    .child(self.account_avatar(&email, 32.0))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onboarding_is_locked_while_an_accepted_code_holds() {
        let mut ob = Onboarding::default();
        assert!(!ob.locked());
        ob.busy = true;
        assert!(ob.locked(), "a request is out");
        ob.busy = false;
        ob.holding = true;
        assert!(ob.locked(), "the code was accepted and its animation is still playing");
    }
}
