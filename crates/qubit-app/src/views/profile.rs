//! The top bar's profile button: your picture, and a menu with your account, the app's tools
//! (terminal, agents, theme, refresh, settings) and signing in or out.

use crate::settings::keymap;
use crate::workspace::{ActivePopover, Workspace};
use gpui::{AnyElement, Context, MouseButton, SharedString, Window, div, prelude::*};
use qubit_model::VaultState;
use qubit_ui::{FONT_SANS, Mode, QubitTheme, Transition, alpha, hexa, menu_item, qubit_icon, spx as px, tween_from};

const PROFILE_RADIUS: f32 = 22.0;

impl Workspace {
    /// The cached account picture or initials, and a person in grey when signed out.
    fn profile_picture(&self, size: f32, t: &QubitTheme, cx: &gpui::App) -> AnyElement {
        let ssh = self.ssh.read(cx);
        match &ssh.state {
            VaultState::Unlocked(a) => {
                let who = if a.name.trim().is_empty() { &a.email } else { &a.name };
                ssh.account_avatar(who, size)
            }
            VaultState::Locked { email, .. } => ssh.account_avatar(email, size),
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
            .when(open, |d| d.border(px(2.0)).border_color(qubit_ui::hex(0x5aa8ee)))
            .when(!open, |d| d.hover(|s| s.bg(t.pill_secondary)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.popover = if this.popover == ActivePopover::ProfileMenu {
                    ActivePopover::None
                } else {
                    ActivePopover::ProfileMenu
                };
                cx.notify();
            }))
            .child(self.profile_picture(26.0, t, cx))
    }

    /// A command's shortcut as the keymap has it now (this Mac's changes included).
    fn shortcut_of(&self, id: &str) -> Option<String> {
        let cmd = keymap::commands().into_iter().find(|c| c.id == id)?;
        keymap::effective(&cmd, &self.settings.prefs.keybindings)
            .first()
            .map(|k| keymap::pretty(k))
    }

    pub(crate) fn render_profile_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let p = tween_from("profile-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
        let csd = super::topbar::client_decorated(window);
        let right: f32 = if cfg!(windows) {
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

        let header = qubit_ui::profile_header(self.profile_picture(40.0, &QubitTheme::new(Mode::Dark), cx), title, subtitle);
        let mut rows: Vec<AnyElement> = Vec::new();
        if !ssh_mode {
            rows.push(
                menu_item("profile-dock", "terminal", "Terminal")
                    .shortcut(self.shortcut_of("dock"))
                    .render_profile()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this, cx);
                        this.kc_toggle_dock(window, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows.push(
            menu_item("profile-agents", "robot", "Agents")
                .render_profile()
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.agents_open(crate::agents::Tab::Access, cx);
                }))
                .into_any_element(),
        );
        let dark = t.is_dark();
        rows.push(
            menu_item(
                "profile-theme",
                if dark { "sun" } else { "moon" },
                if dark { "Light mode" } else { "Dark mode" },
            )
            .shortcut(self.shortcut_of("theme"))
            .render_profile()
            .on_click(cx.listener(move |this, _, _, cx| {
                close(this, cx);
                this.toggle_theme(cx);
                let next = QubitTheme::of(cx).mode;
                this.show_toast_keyed(
                    "theme",
                    format!("Switched to {} mode", if next == Mode::Dark { "Dark" } else { "Light" }),
                    cx,
                );
            }))
            .into_any_element(),
        );
        let refreshing = if ssh_mode { syncing } else { self.loading };
        rows.push(
            menu_item("profile-refresh", "refresh", if ssh_mode { "Sync" } else { "Refresh" })
                .shortcut(self.shortcut_of("refresh"))
                .disabled(refreshing)
                .render_profile()
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    if refreshing {
                        return;
                    }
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
                .render_profile()
                .on_click(cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.open_settings(None, window, cx);
                }))
                .into_any_element(),
        );
        let group = |rows| {
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .border_t_1()
                .border_color(hexa(0xffffff, 0.08))
                .p(px(8.0))
                .children(rows)
        };
        let tools = group(rows);
        let mut rows = Vec::new();
        // In Kubernetes-only there is no vault to lock or sign in to, and entering SSH mode to
        // do either is exactly what's turned off.
        if !self.kube_only {
            match &state {
                VaultState::Unlocked(_) => {
                    rows.push(
                        menu_item("profile-lock", "lock", "Lock")
                            .shortcut(self.shortcut_of("ssh-lock").filter(|_| ssh_mode))
                            .render_profile()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                close(this, cx);
                                this.ssh.update(cx, |s, cx| s.lock(cx));
                            }))
                            .into_any_element(),
                    );
                    rows.push(
                        menu_item("profile-signout", "logout", "Sign out")
                            .danger(true)
                            .render_profile()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                close(this, cx);
                                this.set_ssh_mode(true, window, cx);
                                this.ssh
                                    .update(cx, |s, cx| s.open_modal(crate::ssh::modal::Modal::ConfirmSignOut, window, cx));
                            }))
                            .into_any_element(),
                    );
                }
                VaultState::Locked { .. } | VaultState::NoAccount => {
                    let unlock = matches!(state, VaultState::Locked { .. });
                    rows.push(
                        menu_item(
                            "profile-signin",
                            if unlock { "lock-open" } else { "user" },
                            if unlock { "Unlock" } else { "Sign in" },
                        )
                        .render_profile()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            close(this, cx);
                            this.set_ssh_mode(true, window, cx);
                        }))
                        .into_any_element(),
                    );
                }
            }
        }

        let zoom = window.rem_size() / gpui::px(16.0);
        let viewport = window.viewport_size();
        let width = viewport.width / gpui::px(1.0) / zoom;
        let height = viewport.height / gpui::px(1.0) / zoom;
        let right = right.min((width - 288.0).max(8.0));
        div()
            .id("profile-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("profile-menu")
                    .absolute()
                    .top(px(48.0))
                    .right(px(right))
                    .opacity(p)
                    .w(px((width - right - 8.0).clamp(1.0, 280.0)))
                    .font_family(FONT_SANS)
                    .rounded(px(PROFILE_RADIUS))
                    .shadow(vec![
                        gpui::BoxShadow {
                            color: hexa(0xffffff, 0.06),
                            spread_radius: gpui::px(1.0),
                            inset: false,
                            offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                            blur_radius: gpui::px(1.0),
                        },
                        gpui::BoxShadow {
                            color: hexa(0x000000, 0.5),
                            offset: gpui::point(gpui::px(0.0), gpui::px(24.0)),
                            blur_radius: gpui::px(60.0),
                            spread_radius: gpui::px(-16.0),
                            inset: false,
                        },
                    ])
                    .child(profile_glass())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("profile-scroll")
                            .flex()
                            .flex_col()
                            .max_h(px((height - 56.0).max(1.0)))
                            .overflow_y_scroll()
                            .child(header)
                            .child(tools)
                            .when(!rows.is_empty(), |d| d.child(group(rows))),
                    ),
            )
            .into_any_element()
    }
}

/// A nearly opaque tint keeps underlying text from showing through when blur is unavailable.
fn glass_tint() -> gpui::Background {
    gpui::linear_gradient(
        180.0,
        gpui::linear_color_stop(hexa(0x39393c, 0.98), 0.0),
        gpui::linear_color_stop(hexa(0x2c2c2e, 0.98), 1.0),
    )
}

#[cfg(not(target_os = "macos"))]
fn profile_glass() -> impl IntoElement {
    div().absolute().inset_0().rounded(px(PROFILE_RADIUS)).bg(glass_tint())
}

/// GPUI draws the menu in the same layer as the page. Sample its background once on open,
/// then reuse the blurred tile for hover and fade frames so the menu never blurs itself.
#[cfg(target_os = "macos")]
fn profile_glass() -> impl IntoElement {
    gpui::canvas(
        |bounds, window, cx| {
            window.with_global_id("profile-glass".into(), |id, window| {
                window.with_element_state::<Option<std::sync::Arc<gpui::RenderImage>>, _>(id, |previous, window| {
                    let tile = previous.unwrap_or_else(|| crate::snapshot::frosted_tile(bounds, window, cx));
                    (tile.clone(), tile)
                })
            })
        },
        |bounds, tile, window, _| {
            let radius = window.rem_size() * (PROFILE_RADIUS / 16.0);
            let blurred = tile.is_some_and(|image| window.paint_image(bounds, bounds, radius.into(), image, 0, false).is_ok());
            let tint = if blurred {
                gpui::Background::from(hexa(0x2c2c2e, 0.90))
            } else {
                glass_tint()
            };
            window.paint_quad(gpui::fill(bounds, tint).corner_radii(radius));
        },
    )
    .absolute()
    .inset_0()
}
