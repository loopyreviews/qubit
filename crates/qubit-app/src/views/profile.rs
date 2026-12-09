//! The top bar's profile button: your picture, and a menu with your account, the app's tools
//! (terminal, agents, theme, refresh, settings) and signing in or out.

use crate::settings::keymap;
use crate::workspace::{ActivePopover, Workspace};
use gpui::{AnyElement, Context, MouseButton, SharedString, Window, div, prelude::*};
use qubit_model::VaultState;
use qubit_ui::{Mode, QubitTheme, Transition, alpha, menu_item, qubit_icon, spx as px, tween_from};

impl Workspace {
    /// The account's picture: initials on a colour, or a person in grey when signed out.
    fn profile_picture(&self, size: f32, t: &QubitTheme, cx: &gpui::App) -> AnyElement {
        match &self.ssh.read(cx).state {
            VaultState::Unlocked(a) => {
                let who = if a.name.trim().is_empty() { &a.email } else { &a.name };
                crate::ssh::widgets::avatar(who, size).into_any_element()
            }
            VaultState::Locked { email, .. } => crate::ssh::widgets::avatar(email, size).into_any_element(),
            VaultState::NoAccount => div()
                .size(px(size))
                .flex_shrink_0()
                .rounded(px(999.0))
                .bg(alpha(t.ink, 0.1))
                .flex()
                .items_center()
                .justify_center()
                .child(qubit_icon("user", (size * 0.56).round(), t.ink_soft))
                .into_any_element(),
        }
    }

    pub(crate) fn render_profile_button(&self, t: &QubitTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.popover == ActivePopover::ProfileMenu;
        div()
            .id("profile-btn")
            .size(px(32.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(999.0))
            .cursor_pointer()
            .when(open, |d| d.bg(t.pill_secondary_hover))
            .when(!open, |d| d.hover(|s| s.bg(t.pill_secondary)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.popover = if this.popover == ActivePopover::ProfileMenu { ActivePopover::None } else { ActivePopover::ProfileMenu };
                cx.notify();
            }))
            .child(self.profile_picture(26.0, t, cx))
    }

    /// A command's shortcut as the keymap has it now (this Mac's changes included).
    fn shortcut_of(&self, id: &str) -> Option<String> {
        let cmd = keymap::commands().into_iter().find(|c| c.id == id)?;
        keymap::effective(&cmd, &self.settings.prefs.keybindings).first().map(|k| keymap::pretty(k))
    }

    pub(crate) fn render_profile_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let p = tween_from("profile-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
        let csd = super::topbar::client_decorated(window);
        let right = if cfg!(windows) {
            150.0
        } else if csd {
            108.0
        } else {
            12.0
        };
        let ssh_mode = self.ssh_mode;
        let (state, syncing) = {
            let s = self.ssh.read(cx);
            (s.state.clone(), s.syncing)
        };
        let close = |this: &mut Workspace, cx: &mut Context<Workspace>| {
            this.popover = ActivePopover::None;
            cx.notify();
        };

        let (title, subtitle): (String, Option<SharedString>) = if self.kube_only {
            // No vault here: this Qubit never signs in.
            ("Kubernetes only".into(), Some("No SSH mode".into()))
        } else {
            match &state {
            VaultState::Unlocked(a) if !a.name.trim().is_empty() => (a.name.clone(), Some(a.email.clone().into())),
            VaultState::Unlocked(a) => (a.email.clone(), None),
            VaultState::Locked { email, .. } => (email.clone(), Some("Locked".into())),
            VaultState::NoAccount => ("Not signed in".into(), None),
            }
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(qubit_ui::menu_header(self.profile_picture(22.0, &t, cx), title, subtitle, &t).into_any_element());
        rows.push(qubit_ui::menu_separator(&t).into_any_element());
        if !ssh_mode {
            rows.push(
                menu_item("profile-dock", "terminal", "Terminal")
                    .shortcut(self.shortcut_of("dock"))
                    .render(&t)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this, cx);
                        this.kc_toggle_dock(window, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows.push(
            menu_item("profile-agents", "robot", "Agents")
                .render(&t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.agents_open(crate::agents::Tab::Access, cx);
                }))
                .into_any_element(),
        );
        let dark = t.is_dark();
        rows.push(
            menu_item("profile-theme", if dark { "sun" } else { "moon" }, if dark { "Light mode" } else { "Dark mode" })
                .shortcut(self.shortcut_of("theme"))
                .render(&t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.toggle_theme(cx);
                    let next = QubitTheme::of(cx).mode;
                    this.show_toast_keyed("theme", format!("Switched to {} mode", if next == Mode::Dark { "Dark" } else { "Light" }), cx);
                }))
                .into_any_element(),
        );
        let refreshing = if ssh_mode { syncing } else { self.loading };
        rows.push(
            menu_item("profile-refresh", "refresh", if ssh_mode { "Sync" } else { "Refresh" })
                .shortcut(self.shortcut_of("refresh"))
                .disabled(refreshing)
                .render(&t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    if this.ssh_mode {
                        this.ssh.update(cx, |s, cx| s.sync_now(true, cx));
                    } else {
                        this.refresh_cluster(cx);
                    }
                }))
                .into_any_element(),
        );
        rows.push(
            menu_item("profile-settings", "settings", "Settings")
                .shortcut(self.shortcut_of("settings"))
                .render(&t)
                .on_click(cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.open_settings(None, window, cx);
                }))
                .into_any_element(),
        );
        // In Kubernetes-only there is no vault to lock or sign in to, and entering SSH mode to
        // do either is exactly what's turned off.
        if !self.kube_only {
            rows.push(qubit_ui::menu_separator(&t).into_any_element());
            match &state {
            VaultState::Unlocked(_) => {
                rows.push(
                    menu_item("profile-lock", "lock", "Lock")
                        .shortcut(self.shortcut_of("ssh-lock").filter(|_| ssh_mode))
                        .render(&t)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            close(this, cx);
                            this.ssh.update(cx, |s, cx| s.lock(cx));
                        }))
                        .into_any_element(),
                );
                rows.push(
                    menu_item("profile-signout", "logout", "Sign out")
                        .render(&t)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            close(this, cx);
                            this.set_ssh_mode(true, window, cx);
                            this.ssh.update(cx, |s, cx| s.open_modal(crate::ssh::modal::Modal::ConfirmSignOut, window, cx));
                        }))
                        .into_any_element(),
                );
            }
            VaultState::Locked { .. } | VaultState::NoAccount => {
                let unlock = matches!(state, VaultState::Locked { .. });
                rows.push(
                    menu_item("profile-signin", if unlock { "lock-open" } else { "user" }, if unlock { "Unlock" } else { "Sign in" })
                        .render(&t)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            close(this, cx);
                            this.set_ssh_mode(true, window, cx);
                        }))
                        .into_any_element(),
                );
            }
            }
        }

        div()
            .id("profile-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                close(this, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                close(this, cx);
                cx.stop_propagation();
            }))
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("profile-menu")
                    .absolute()
                    .top(px(48.0))
                    .right(px(right))
                    .opacity(p)
                    .w(px(264.0))
                    .map(|d| qubit_ui::qubit_menu_style(d, &t))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .children(rows),
            )
            .into_any_element()
    }
}
