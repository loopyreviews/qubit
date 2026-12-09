//! The settings modal: a sidebar of pages (with search) beside the page's sections, each a card
//! of rows: a name and one line of why on the left, the control on the right.

use super::keymap::{self, GROUPS};
use super::*;
use crate::ssh::prefs::{AUTO_LOCKS, FONT_SIZES, KEEPALIVES, auto_lock_label, keepalive_label};
use crate::ssh::widgets::{Tone, btn, dropdown_trigger, red, switch};
use gpui::{
    AnyElement, Context, Focusable, FontWeight, KeyDownEvent, MouseButton, SharedString, Window, anchored, deferred, div,
    prelude::*, relative,
};
use qubit_ui::{FONT_SANS, QubitTheme, Transition, alpha, keys, qubit_icon, spx as px, tween_from};

/// One setting: where it lives, what it's called, why it matters, and its control.
pub(super) struct Row {
    pub(super) page: Page,
    pub(super) section: &'static str,
    pub(super) label: SharedString,
    pub(super) why: Option<SharedString>,
    pub(super) warn: Option<SharedString>,
    pub(super) control: AnyElement,
    /// The control spans the card under its name (the theme pickers).
    pub(super) wide: bool,
    /// A picture before the name (a context's icon).
    pub(super) lead: Option<AnyElement>,
    /// The name and the line under it stay on one line each, cut short (long names and paths).
    pub(super) clip: bool,
}

pub(super) fn row(page: Page, section: &'static str, label: impl Into<SharedString>, why: Option<&'static str>, control: impl IntoElement) -> Row {
    Row { page, section, label: label.into(), why: why.map(SharedString::from), warn: None, control: control.into_any_element(), wide: false, lead: None, clip: false }
}

fn wide_row(page: Page, section: &'static str, label: impl Into<SharedString>, control: impl IntoElement) -> Row {
    Row { wide: true, ..row(page, section, label, None, control) }
}

/// A small drawing of Qubit in `t`'s colours: title bar, sidebar with the chosen item in the
/// accent, and three panes, one holding an accent pill.
fn app_preview(t: &QubitTheme, w: f32, h: f32) -> gpui::Div {
    let s = w / 120.0;
    let bar = |frac: f32, c: gpui::Hsla| div().h(px(2.6 * s)).w(relative(frac)).rounded(px(2.0 * s)).bg(c);
    let faint = alpha(t.ink, if t.is_dark() { 0.16 } else { 0.13 });
    let pane = |d: gpui::Div| d.bg(t.pane).rounded(px(3.5 * s)).p(px(3.5 * s)).flex().flex_col().gap(px(2.6 * s));
    div()
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
        .rounded(px(6.0 * s))
        .overflow_hidden()
        .bg(t.page)
        .border_1()
        .border_color(alpha(t.ink, if t.is_dark() { 0.14 } else { 0.10 }))
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(10.0 * s))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(2.4 * s))
                .pl(px(5.0 * s))
                .children([0xff5f57u32, 0xfebc2e, 0x28c840].map(|c| div().size(px(3.6 * s)).rounded(px(9.0 * s)).bg(qubit_ui::hex(c)))),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .gap(px(3.0 * s))
                .px(px(3.0 * s))
                .pb(px(3.0 * s))
                .child(
                    pane(div().w(relative(0.28)))
                        .child(bar(0.9, t.accent))
                        .child(bar(0.7, faint))
                        .child(bar(0.8, faint))
                        .child(bar(0.6, faint)),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(3.0 * s))
                        .child(
                            pane(div().h(relative(0.45)))
                                .child(div().h(px(4.4 * s)).w(relative(0.36)).rounded(px(9.0 * s)).bg(t.accent))
                                .child(bar(0.75, faint)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .gap(px(3.0 * s))
                                .child(pane(div().flex_1()).child(bar(0.7, faint)).child(bar(0.5, faint)))
                                .child(pane(div().flex_1()).child(bar(0.6, faint)).child(bar(0.8, faint))),
                        ),
                ),
        )
}

/// A picker tile: the drawing on a backdrop, a ring in the accent when chosen, the name under it.
fn preview_tile(id: SharedString, art: gpui::Div, backdrop: gpui::Hsla, w: f32, h: f32, label: &'static str, on: bool, t: &QubitTheme) -> gpui::Stateful<gpui::Div> {
    let r = 12.0 * (w / 140.0).clamp(0.7, 1.0);
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(7.0))
        .cursor_pointer()
        .group("tile")
        .child(
            div()
                .p(px(2.5))
                .rounded(px(r + 4.5))
                .border_2()
                .border_color(if on { t.accent } else { gpui::transparent_black() })
                .child(
                    div()
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(r))
                        .overflow_hidden()
                        .bg(backdrop)
                        .flex()
                        .items_center()
                        .justify_center()
                        .group_hover("tile", |s| s.opacity(0.92))
                        .child(art),
                ),
        )
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if on { t.ink } else { t.muted })
                .child(label),
        )
}

impl Workspace {
    /// A dropdown of choices; the menu floats over the modal.
    fn s_select<T: Clone + PartialEq + 'static>(
        &mut self,
        id: &'static str,
        current: T,
        options: Vec<T>,
        label: fn(&T) -> String,
        set: fn(&mut Workspace, T, &mut Window, &mut Context<Workspace>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let open = self.settings.dropdown == Some(id);
        let opts: Vec<AnyElement> = options
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let selected = v == current;
                let title = label(&v);
                option(SharedString::from(format!("set-{id}-{i}")), title, selected, &t)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings.dropdown = None;
                        set(this, v.clone(), window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let p = tween_from(("set-dd-in", self.settings.dropdown_gen), 0.0, 1.0, Transition::OVERLAY, window);
        div()
            .relative()
            .w(px(210.0))
            .child(
                dropdown_trigger(SharedString::from(format!("set-dd-{id}")), None, label(&current), open, false, window, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let just_closed = this
                            .settings
                            .dropdown_closed
                            .is_some_and(|(d, at)| d == id && at.elapsed().as_millis() < 250);
                        this.settings.dropdown = if this.settings.dropdown == Some(id) || just_closed { None } else { Some(id) };
                        this.settings.dropdown_gen += 1;
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.child(
                    div().absolute().top(px(38.0)).left_0().child(
                        deferred(
                            anchored().snap_to_window_with_margin(gpui::px(8.0)).child(
                                qubit_ui::qubit_menu(&t)
                                    .id(SharedString::from(format!("set-menu-{id}")))
                                    .occlude()
                                    .w(px(210.0))
                                    .opacity(p)
                                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                                        if this.settings.dropdown == Some(id) {
                                            this.settings.dropdown = None;
                                            this.settings.dropdown_closed = Some((id, Instant::now()));
                                            cx.notify();
                                        }
                                    }))
                                    .child(qubit_ui::menu_scroll(SharedString::from(format!("set-scroll-{id}")), 308.0, opts, &t)),
                            ),
                        )
                        .with_priority(3),
                    ),
                )
            })
            .into_any_element()
    }

    fn s_switch(
        &mut self,
        id: &'static str,
        on: bool,
        set: fn(&mut Workspace, bool, &mut Window, &mut Context<Workspace>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        switch(SharedString::from(format!("set-sw-{id}")), on, window, &t)
            .on_click(cx.listener(move |this, _, window, cx| {
                set(this, !on, window, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn s_button(
        &mut self,
        id: &'static str,
        label: &'static str,
        icon: &'static str,
        run: fn(&mut Workspace, &mut Window, &mut Context<Workspace>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        btn(SharedString::from(format!("set-btn-{id}")), label, Some(icon), Tone::Secondary, true, &t)
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
            .into_any_element()
    }

    /// Auto, Light and Dark, then the colour themes, each drawn as a small Qubit window.
    fn appearance_pickers(&mut self, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let t = QubitTheme::of(cx);
        let tint = t.tint;
        let theme = self.settings.prefs.theme;
        // Three across on a phone too: smaller tiles.
        let (mw, mh, aw, ah, gap) = if self.narrow { (88.0, 62.0, 70.0, 45.0, 8.0) } else { (136.0, 88.0, 108.0, 68.0, 14.0) };
        let modes = div().flex().flex_wrap().gap(px(gap)).children(
            [(ThemePref::System, "Auto"), (ThemePref::Light, "Light"), (ThemePref::Dark, "Dark")].map(|(pref, label)| {
                let light = QubitTheme::tinted(Mode::Light, tint);
                let dark = QubitTheme::tinted(Mode::Dark, tint);
                let art = match pref {
                    ThemePref::Light => app_preview(&light, aw, ah),
                    ThemePref::Dark => app_preview(&dark, aw, ah),
                    // Half and half: the light window, with its right half drawn dark.
                    ThemePref::System => div()
                        .relative()
                        .w(px(aw))
                        .h(px(ah))
                        .child(app_preview(&light, aw, ah))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(aw / 2.0))
                                .w(px(aw / 2.0))
                                .h(px(ah))
                                .overflow_hidden()
                                .child(div().absolute().top_0().left(px(-aw / 2.0)).child(app_preview(&dark, aw, ah))),
                        ),
                };
                preview_tile(SharedString::from(format!("set-mode-{label}")), art, tint.backdrop(t.is_dark()), mw, mh, label, theme == pref, &t)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings_set(cx, |p| p.theme = pref);
                        this.apply_theme(window, cx);
                        cx.notify();
                    }))
            }),
        );
        let (tw, th) = (62.0, 46.0);
        let themes = div().flex().flex_wrap().gap(px(10.0)).children(qubit_ui::Tint::ALL.map(|c| {
            let look = QubitTheme::tinted(t.mode, c);
            preview_tile(
                SharedString::from(format!("set-tint-{}", c.key())),
                app_preview(&look, 50.0, 34.0),
                c.backdrop(t.is_dark()),
                tw,
                th,
                c.label(),
                c == tint,
                &t,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.settings_set(cx, |p| p.tint = c.key().to_string());
                this.apply_theme(window, cx);
                cx.notify();
            }))
        }));
        (modes.into_any_element(), themes.into_any_element())
    }

    /// The vault's account, security and sync (they used to be SSH's own Settings page). Locked or
    /// signed out, one row says so and leads to the vault.
    fn account_rows(&mut self, rows: &mut Vec<Row>, window: &mut Window, cx: &mut Context<Self>) {
        let t = QubitTheme::of(cx);
        let ssh = self.ssh.read(cx);
        let Some(account) = ssh.account().cloned() else {
            let (why, label) = if ssh.has_account() { ("Unlock it to manage your account", "Unlock") } else { ("Sign in to sync your hosts and keys", "Sign in") };
            let c = btn("set-vault-open", label, Some("lock-open"), Tone::Secondary, true, &t).on_click(cx.listener(|ws, _, w, cx| {
                ws.close_settings(w, cx);
                ws.set_ssh_mode(true, w, cx);
            }));
            let mut r = row(Page::Account, "Account", "Vault", None, c);
            r.why = Some(why.into());
            rows.push(r);
            return;
        };
        let (syncing, sync_error, last_at) = (ssh.syncing, ssh.sync_error.clone(), ssh.last_sync.as_ref().and_then(|r| r.at));
        let server = account.server_url.clone();
        let name = if account.name.trim().is_empty() { account.email.clone() } else { account.name.clone() };

        // Account
        let mut r = row(Page::Account, "Account", name, None, div());
        r.why = Some(account.email.clone().into());
        rows.push(r);
        rows.push(row(
            Page::Account, "Account", "Key fingerprint", Some("Teammates compare this before confirming you"),
            crate::ssh::widgets::mono_pill(account.key_fingerprint.clone(), &t),
        ));

        // Security
        let auto_lock = self.ssh.read(cx).prefs.auto_lock_mins;
        let c = self.s_select(
            "autolock", auto_lock, AUTO_LOCKS.to_vec(),
            |m| auto_lock_label(*m),
            |ws, v, _, cx| ws.ssh.update(cx, |s, cx| {
                s.prefs.auto_lock_mins = v;
                s.save_prefs(cx);
            }),
            window, cx,
        );
        rows.push(row(Page::Account, "Security", "Auto-lock", Some("Locks the vault when you step away"), c));
        let two_factor: AnyElement = if account.totp_enabled {
            crate::ssh::widgets::badge("ON", crate::ssh::widgets::green(), gpui::white(), Some("check")).into_any_element()
        } else if server.is_some() {
            btn("set-totp", "Turn on", Some("shield-lock"), Tone::Secondary, true, &t)
                .on_click(cx.listener(|ws, _, w, cx| {
                    ws.close_settings(w, cx);
                    ws.set_ssh_mode(true, w, cx);
                    ws.ssh.update(cx, |s, cx| s.start_totp(cx));
                }))
                .into_any_element()
        } else {
            div().text_size(px(12.5)).text_color(t.muted).child("Needs a sync server").into_any_element()
        };
        rows.push(row(Page::Account, "Security", "Two-factor", Some("Asked when signing in on a new device"), two_factor));
        let c = btn("set-lock", "Lock", Some("lock"), Tone::Secondary, true, &t).on_click(cx.listener(|ws, _, w, cx| {
            ws.close_settings(w, cx);
            ws.ssh.update(cx, |s, cx| s.lock(cx));
        }));
        rows.push(row(Page::Account, "Security", "Lock now", Some(keys("Also ⌘L in SSH", "Also Ctrl+Shift+L in SSH")), c));

        // Sync
        let server_name = match server.as_deref() {
            Some(u) if u.trim_end_matches('/') == crate::ssh::QUBIT_CLOUD_URL => "Qubit Cloud".to_string(),
            Some(u) => u.trim_start_matches("https://").trim_start_matches("http://").to_string(),
            None => keys("This Mac only", "This PC only").to_string(),
        };
        let c = div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(crate::ssh::widgets::status_dot(if server.is_some() { crate::ssh::widgets::green() } else { t.muted }, 7.0))
            .child(div().text_size(px(13.0)).text_color(t.ink).child(server_name));
        rows.push(row(Page::Account, "Sync", "Server", if server.is_some() { None } else { Some(keys("Your vault stays encrypted on this Mac", "Your vault stays encrypted on this PC")) }, c));
        if server.is_some() {
            let status: AnyElement = if syncing {
                div().flex().items_center().gap(px(7.0)).child(qubit_ui::qubit_spinner(13.0, t.muted, window, cx)).child(div().text_size(px(12.5)).text_color(t.muted).child("Syncing…")).into_any_element()
            } else if let Some(e) = sync_error {
                div().max_w(px(260.0)).truncate().text_size(px(12.5)).text_color(red()).child(e).into_any_element()
            } else if let Some(at) = last_at {
                div().text_size(px(12.5)).text_color(t.muted).child(format!("Synced {}", crate::ssh::widgets::ago(at))).into_any_element()
            } else {
                div().text_size(px(12.5)).text_color(t.muted).child("Not synced yet").into_any_element()
            };
            let c = div().flex().items_center().gap(px(10.0)).child(status).child(
                btn("set-sync", "Sync now", Some("refresh"), Tone::Secondary, !syncing, &t)
                    .on_click(cx.listener(|ws, _, _, cx| ws.ssh.update(cx, |s, cx| s.sync_now(true, cx)))),
            );
            rows.push(row(Page::Account, "Sync", "Status", None, c));
        }

        // Sign out, last
        let c = btn("set-signout", "Sign out", Some("logout"), Tone::Danger, true, &t).on_click(cx.listener(|ws, _, w, cx| {
            ws.close_settings(w, cx);
            ws.set_ssh_mode(true, w, cx);
            ws.ssh.update(cx, |s, cx| s.open_modal(crate::ssh::modal::Modal::ConfirmSignOut, w, cx));
        }));
        rows.push(row(Page::Account, "Sign out", "Sign out", Some(keys("Erases this Mac's copy of the vault", "Erases this PC's copy of the vault")), c));
    }

    fn settings_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        let p = self.settings.prefs.clone();
        let ssh = self.ssh.read(cx).prefs.clone();
        let mut rows = Vec::new();

        // General
        let c = self.s_select(
            "launch", p.launch_mode, vec![LaunchMode::Last, LaunchMode::Kubernetes, LaunchMode::Ssh],
            |m| match m { LaunchMode::Last => "Last used", LaunchMode::Kubernetes => "Kubernetes", LaunchMode::Ssh => "SSH" }.into(),
            |ws, v, _, cx| ws.settings_set(cx, |p| p.launch_mode = v),
            window, cx,
        );
        rows.push(row(Page::General, "Startup", "Open in", Some("The mode Qubit starts in"), c));
        let c = self.s_switch("kube-only", self.kube_only, |ws, on, window, cx| {
            ws.set_kube_only(on, window, cx);
        }, window, cx);
        rows.push(row(
            Page::General,
            "Startup",
            "Kubernetes only",
            Some(if self.kube_only_forced {
                "This deployment has no SSH mode"
            } else {
                "No SSH mode: Qubit starts in Kubernetes and stays there"
            }),
            c,
        ));
        let c = self.s_switch("updates", p.auto_update, |ws, on, _, cx| ws.set_auto_update(on, cx), window, cx);
        rows.push(row(Page::General, "Updates", "Automatic updates", Some("Downloads new versions in the background and installs them on quit"), c));
        let c = self.s_button("check", "Check now", "refresh", |ws, _, cx| ws.check_for_updates(true, cx), cx);
        rows.push(row(Page::General, "Updates", format!("Version {}", crate::updater::current_version()), None, c));
        let c = self.s_button("tour", "Show", "player-play", |ws, w, cx| {
            ws.close_settings(w, cx);
            ws.open_tour(w, cx);
        }, cx);
        rows.push(row(Page::General, "Help", "Welcome tour", Some("Qubit's features, then sign in"), c));

        // Appearance
        let (modes, themes) = self.appearance_pickers(cx);
        rows.push(wide_row(Page::Appearance, "Look", "Mode", modes));
        rows.push(wide_row(Page::Appearance, "Look", "Theme", themes));
        let c = self.s_select(
            "zoom", p.zoom, ZOOMS.to_vec(),
            |z| format!("{}%", (z * 100.0).round() as i32),
            |ws, v, _, cx| {
                ws.zoom = v;
                ws.settings_set(cx, |p| p.zoom = v);
            },
            window, cx,
        );
        rows.push(row(Page::Appearance, "Look", "Interface zoom", Some(keys("Also ⌘+ and ⌘−", "Also Ctrl++ and Ctrl+−")), c));
        let c = self.s_switch("motion", p.reduce_motion, |ws, on, _, cx| {
            qubit_ui::set_reduce_motion(on);
            ws.settings_set(cx, |p| p.reduce_motion = on);
        }, window, cx);
        rows.push(row(Page::Appearance, "Motion", "Reduce motion", Some("Panels, tabs and menus switch without animating"), c));
        let c = self.s_switch("sidebar", p.sidebar_at_launch, |ws, on, _, cx| ws.settings_set(cx, |p| p.sidebar_at_launch = on), window, cx);
        rows.push(row(Page::Appearance, "Layout", "Sidebar at launch", Some(keys("Hide it to start with more room; ⌘B toggles it", "Hide it to start with more room; Ctrl+B toggles it")), c));

        // Clusters
        let c = self.s_select(
            "start-view", p.start_view, StartView::ALL.to_vec(),
            |v| v.label().into(),
            |ws, v, _, cx| ws.settings_set(cx, |p| p.start_view = v),
            window, cx,
        );
        self.cluster_rows(&mut rows, window, cx);
        rows.push(row(Page::Clusters, "Browsing", "Start view", Some("The view a cluster opens on"), c));
        let c = self.s_select(
            "page-size", p.page_size, crate::workspace::TABLE_PAGE_SIZES.to_vec(),
            |n| format!("{n} rows"),
            |ws, v, _, cx| {
                ws.table_page_size = v;
                ws.table_page = 0;
                ws.settings_set(cx, |p| p.page_size = v);
            },
            window, cx,
        );
        rows.push(row(Page::Clusters, "Browsing", "Rows per page", None, c));
        let c = self.s_select(
            "refresh", p.refresh_secs, REFRESHES.to_vec(),
            |s| refresh_label(*s),
            |ws, v, _, cx| ws.settings_set(cx, |p| p.refresh_secs = v),
            window, cx,
        );
        rows.push(row(Page::Clusters, "Browsing", "Live refresh", Some(keys("How often the open cluster reloads; ⌘R reloads now", "How often the open cluster reloads; Ctrl+R reloads now")), c));
        let c = self.s_switch("managed", p.hide_managed_fields, |ws, on, _, cx| {
            ws.strip_managed_fields = on;
            ws.settings_set(cx, |p| p.hide_managed_fields = on);
        }, window, cx);
        rows.push(row(Page::Clusters, "Browsing", "Hide managed fields", Some("In YAML, the server's bookkeeping is left out"), c));
        let ro = self.ka.ro.default_on;
        let c = self.s_switch("readonly", ro, |ws, on, _, cx| ws.set_read_only_default(on, cx), window, cx);
        rows.push(row(Page::Clusters, "Safety", "Read-only by default", Some("Hides every change to a cluster; a context can still opt out from its menu"), c));

        // Logs
        let c = self.s_select(
            "tail", p.log_tail, TAILS.to_vec(),
            |n| tail_label(*n),
            |ws, v, _, cx| {
                ws.kc.logs.tail = tail_of(v);
                ws.settings_set(cx, |p| p.log_tail = v);
            },
            window, cx,
        );
        rows.push(row(Page::Logs, "Loading", "Lines to load", Some("From the end of each container's log"), c));
        let c = self.s_switch("timestamps", p.log_timestamps, |ws, on, _, cx| {
            ws.log_timestamps = on;
            ws.settings_set(cx, |p| p.log_timestamps = on);
        }, window, cx);
        rows.push(row(Page::Logs, "Display", "Timestamps", None, c));
        let c = self.s_switch("wrap", p.log_wrap, |ws, on, _, cx| {
            ws.kc.logs.wrap = on;
            ws.settings_set(cx, |p| p.log_wrap = on);
        }, window, cx);
        rows.push(row(Page::Logs, "Display", "Wrap lines", None, c));

        // Terminal
        let c = self.s_select(
            "font", ssh.terminal_font_px, FONT_SIZES.to_vec(),
            |v| format!("{v:.0} pt"),
            |ws, v, _, cx| ws.set_terminal_font(v, cx),
            window, cx,
        );
        rows.push(row(Page::Terminal, "Text", "Font size", Some("Pod shells, the dock and SSH"), c));
        let c = self.s_select(
            "shell", p.shell.clone(), shells(),
            shell_label,
            |ws, v, _, cx| ws.settings_set(cx, |p| p.shell = v),
            window, cx,
        );
        rows.push(row(Page::Terminal, "Dock", "Shell", Some("For new tabs in the dock"), c));

        // SSH
        let c = self.s_select(
            "keepalive", ssh.default_keepalive_secs, KEEPALIVES.to_vec(),
            |s| keepalive_label(*s),
            |ws, v, _, cx| ws.ssh.update(cx, |s, cx| {
                s.prefs.default_keepalive_secs = v;
                s.save_prefs(cx);
            }),
            window, cx,
        );
        rows.push(row(Page::Ssh, "Hosts", "Keepalive", Some("Default for hosts without their own"), c));
        let c = self.s_select(
            "layout", ssh.grid_layout, vec![false, true],
            |g| if *g { "Grid".into() } else { "List".into() },
            |ws, v, _, cx| ws.ssh.update(cx, |s, cx| {
                s.prefs.grid_layout = v;
                s.save_prefs(cx);
                cx.notify();
            }),
            window, cx,
        );
        rows.push(row(Page::Ssh, "Hosts", "Host layout", None, c));
        self.account_rows(&mut rows, window, cx);

        // About
        let c = self.s_button("about-check", "Check for updates", "refresh", |ws, _, cx| ws.check_for_updates(true, cx), cx);
        rows.push(row(Page::About, "Qubit", format!("Version {}", crate::updater::current_version()), None, c));
        let c = self.s_button("site", "Open", "arrow-up-right", |_, _, cx| cx.open_url("https://usequbit.app"), cx);
        rows.push(row(Page::About, "Qubit", "Website", None, c));
        let c = self.s_button("docs", "Open", "arrow-up-right", |_, _, cx| cx.open_url("https://usequbit.app/docs"), cx);
        rows.push(row(Page::About, "Qubit", "Docs", None, c));
        let c = self.s_button("data", keys("Show in Finder", "Show in Explorer"), "folder", |_, _, _| {
            crate::platform::open_path(&qubit_vault::QubitVault::default_data_dir());
        }, cx);
        rows.push(row(Page::About, "Qubit", "Data folder", Some(keys("Settings, vault and logs on this Mac", "Settings, vault and logs on this PC")), c));

        rows.extend(self.keybinding_rows(cx));
        rows
    }

    fn keybinding_rows(&mut self, cx: &mut Context<Self>) -> Vec<Row> {
        let t = QubitTheme::of(cx);
        let all = keymap::commands();
        let overrides = self.settings.prefs.keybindings.clone();
        let mut rows = Vec::new();
        for cmd in &all {
            let id = cmd.id;
            let recording = self.settings.recording == Some(id);
            let keys = keymap::effective(cmd, &overrides);
            let changed = overrides.contains_key(id);
            let clashes = keymap::conflicts(cmd, &all, &overrides);
            let caps = div()
                .id(SharedString::from(format!("set-key-{id}")))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .min_w(px(96.0))
                .h(px(30.0))
                .px(px(6.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .when(recording, |d| d.bg(alpha(t.accent, 0.14)).border_1().border_color(t.accent))
                .when(!recording, |d| d.hover(|s| s.bg(t.pill_secondary)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.settings.recording == Some(id) {
                        this.settings_stop_recording(cx);
                    } else {
                        this.settings_start_recording(id, cx);
                    }
                }))
                .map(|d| {
                    if recording {
                        d.child(div().px(px(4.0)).text_size(px(12.5)).text_color(t.ink).child("Press a shortcut"))
                    } else if keys.is_empty() {
                        d.child(div().px(px(4.0)).text_size(px(12.5)).text_color(t.muted).child("None"))
                    } else {
                        d.children(keys.iter().take(2).map(|k| keycap(keymap::pretty(k), &t)))
                    }
                });
            let reset = changed.then(|| {
                div()
                    .id(SharedString::from(format!("set-key-reset-{id}")))
                    .size(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.pill_secondary))
                    .on_click(cx.listener(move |this, _, _, cx| this.settings_set_key(id, None, cx)))
                    .child(qubit_icon("arrow-back-up", 14.0, t.muted))
            });
            let control = div().flex().items_center().gap(px(4.0)).children(reset).child(caps);
            let mut r = row(Page::Keybindings, cmd.group, cmd.label, None, control);
            if recording {
                r.why = Some("Esc cancels, Delete removes the shortcut".into());
            } else if !clashes.is_empty() {
                r.warn = Some(format!("Also {}", clashes.join(", ")).into());
            }
            rows.push(r);
        }
        rows
    }

    pub(crate) fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let page = self.settings.page;
        let narrow = self.narrow;
        let query = self.settings.query.trim().to_lowercase();
        let searching = !query.is_empty();
        let shown = tween_from(("settings-open", self.settings.open_gen), 0.0, 1.0, Transition::ms(220, qubit_ui::Ease::SWIFT), window);
        let enter = tween_from(("settings-page", self.settings.page_gen), 0.0, 1.0, Transition::ms(220, qubit_ui::Ease::SWIFT), window);

        let rows: Vec<Row> = self
            .settings_rows(window, cx)
            .into_iter()
            .filter(|r| {
                if searching {
                    let hay = format!(
                        "{} {} {} {}",
                        r.label,
                        r.why.as_ref().map(|w| w.as_ref()).unwrap_or(""),
                        r.section,
                        r.page.title()
                    )
                    .to_lowercase();
                    query.split_whitespace().all(|w| hay.contains(w))
                } else {
                    r.page == page
                }
            })
            .collect();

        // Sections in order of first appearance; while searching, titled by page and section.
        let mut sections: Vec<(String, Vec<Row>)> = Vec::new();
        let order: Vec<&str> = if !searching && page == Page::Keybindings { GROUPS.to_vec() } else { Vec::new() };
        for r in rows {
            let title = match (searching, r.page == Page::Keybindings) {
                (true, true) => format!("Keybindings · {}", r.section),
                (true, false) => r.page.title().to_string(),
                _ => r.section.to_string(),
            };
            match sections.iter_mut().find(|(t, _)| *t == title) {
                Some((_, v)) => v.push(r),
                None => sections.push((title, vec![r])),
            }
        }
        if !order.is_empty() {
            sections.sort_by_key(|(title, _)| order.iter().position(|g| g == title).unwrap_or(usize::MAX));
        }

        // On the white light-mode modal, cards take the pane's grey so they read as cards.
        let card_bg = if t.is_dark() { t.card } else { t.pane };
        let body = if sections.is_empty() {
            div()
                .pt(px(80.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(qubit_icon("search", 22.0, t.muted))
                .child(div().text_size(px(14.0)).text_color(t.muted).child(format!("No settings match “{}”", self.settings.query.trim())))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(28.0))
                .children(sections.into_iter().map(|(title, rows)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(div().px(px(4.0)).text_size(px(15.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(title))
                        .child(
                            div().rounded(px(14.0)).bg(card_bg).py(px(4.0)).flex().flex_col().children(
                                rows.into_iter().map(|r| setting_line(r, narrow, &t)),
                            ),
                        )
                }))
                .into_any_element()
        };

        let mut restore = (!searching && page != Page::About).then(|| {
            div()
                .id("settings-restore")
                .flex()
                .items_center()
                .gap(px(7.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(999.0))
                .cursor_pointer()
                .text_size(px(13.0))
                .text_color(t.ink_soft)
                .hover(|s| s.bg(t.pill_secondary))
                .on_click(cx.listener(|this, _, window, cx| this.settings_restore(window, cx)))
                .child(qubit_icon("arrow-back-up", 14.0, t.ink_soft))
                .child("Restore defaults")
        });

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(54.0))
            .flex_shrink_0()
            .px(px(22.0))
            .border_b_1()
            .border_color(t.rule)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .text_size(px(14.5))
                    .child(div().text_color(t.muted).child("Settings"))
                    .child(div().text_color(t.muted).child("/"))
                    .child(div().text_color(t.ink).font_weight(FontWeight::MEDIUM).child(if searching { "Search" } else { page.title() })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    // A phone puts it at the page's foot instead.
                    .children(if narrow { None } else { restore.take() })
                    .child(
                        div()
                            .id("settings-close")
                            .size(px(30.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(t.pill_secondary))
                            .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx)))
                            .child(qubit_icon("x", 15.0, t.ink_soft)),
                    ),
            );

        let search_focused = self.settings.search.read(cx).focus_handle(cx).is_focused(window);
        let search = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(if narrow { 40.0 } else { 30.0 }))
            .px(px(if narrow { 12.0 } else { 10.0 }))
            .rounded(px(if narrow { 12.0 } else { qubit_ui::MENU_ROW_RADIUS }))
            .bg(t.pill_secondary)
            .child(qubit_icon("search", if narrow { 16.0 } else { 14.0 }, t.muted))
            .child(div().flex_1().min_w_0().text_size(px(if narrow { 15.0 } else { 13.5 })).child(self.settings.search.clone()))
            .when(!search_focused && !searching && !narrow, |d| d.child(keycap("/".into(), &t)));

        let kube_only = self.kube_only;
        let nav = div().flex().flex_col().gap(px(1.0)).children(NAV.iter().enumerate().map(|(gi, (label, pages))| {
            div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                // Kubernetes-only: the SSH pages (Connections, Account) aren't offered at all.
                .when(kube_only && *label == Some("SSH"), |d| d.hidden())
                .when(gi > 0, |d| d.pt(px(10.0)))
                .when_some(*label, |d, l| {
                    d.child(div().px(px(10.0)).pb(px(3.0)).text_size(px(if narrow { 13.5 } else { 12.5 })).text_color(t.muted).child(l))
                })
                .children(pages.iter().map(|&pg| {
                    // A phone's list marks nothing: the page it opens covers it.
                    let on = pg == page && !searching && !narrow;
                    div()
                        .id(SharedString::from(format!("settings-nav-{}", pg.title())))
                        .flex()
                        .items_center()
                        .gap(px(if narrow { 12.0 } else { 9.0 }))
                        .h(px(if narrow { 46.0 } else { qubit_ui::MENU_ROW_H }))
                        .px(px(10.0))
                        .rounded(px(if narrow { 12.0 } else { qubit_ui::MENU_ROW_RADIUS }))
                        .cursor_pointer()
                        .text_size(px(if narrow { 15.5 } else { 13.5 }))
                        .text_color(t.ink)
                        .when(on, |d| d.bg(qubit_ui::menu_selected(&t)))
                        .when(!on, |d| d.hover(|s| s.bg(qubit_ui::menu_hover(&t))))
                        .active(|s| s.bg(qubit_ui::menu_press(&t)))
                        .child(qubit_ui::press_fill(qubit_ui::menu_press(&t), if narrow { 12.0 } else { qubit_ui::MENU_ROW_RADIUS }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settings_go(pg, cx);
                            window.focus(&this.settings.focus, cx);
                        }))
                        .child(qubit_icon(pg.icon(), if narrow { 18.0 } else { 15.0 }, t.ink))
                        .child(div().flex_1().child(pg.title()))
                        .when(narrow, |d| d.child(qubit_icon("chevron-right", 15.0, t.muted)))
                }))
        }));

        if narrow {
            return self.render_settings_phone(shown, enter, searching, body, restore, search, nav, window, cx).into_any_element();
        }

        let sidebar = div()
            .w(px(212.0))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(8.0))
            .rounded(px(11.0))
            .bg(t.pane)
            .child(search)
            .child(div().id("settings-nav").flex_1().min_h_0().overflow_y_scroll().child(nav));

        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div().id(SharedString::from(format!("settings-scroll-{}", page.title()))).flex_1().min_h_0().overflow_y_scroll().child(
                    div()
                        .max_w(px(760.0))
                        .mx_auto()
                        .px(px(28.0))
                        .pt(px(26.0 + (1.0 - enter) * 6.0))
                        .pb(px(36.0))
                        .opacity(0.4 + 0.6 * enter)
                        .child(body),
                ),
            );

        let modal = div()
            .id("settings-modal")
            .w(px(1000.0))
            .max_w(relative(0.94))
            .h(px(680.0))
            .max_h(relative(0.9))
            .mt(px((1.0 - shown) * 12.0))
            .p(px(6.0))
            .flex()
            .rounded(px(16.0))
            .bg(t.popover)
            .border_1()
            .border_color(t.rule)
            .text_color(t.ink)
            .font_family(FONT_SANS)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(sidebar)
            .child(content);

        div()
            .id("settings")
            .key_context("QubitSettings")
            .track_focus(&self.settings.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                let bare = !k.modifiers.modified();
                match k.key.as_str() {
                    "escape" if bare => {
                        if this.settings.cluster_edit.is_some() {
                            this.close_cluster_editor(window, cx);
                        } else if this.settings.dropdown.is_some() {
                            this.settings.dropdown = None;
                            cx.notify();
                        } else {
                            this.close_settings(window, cx);
                        }
                    }
                    "/" if bare => window.focus(&this.settings.search.read(cx).focus_handle(cx), cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.4 * shown))
            .flex()
            .items_center()
            .justify_center()
            .opacity(shown)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_settings(window, cx)))
            .child(modal)
            .into_any_element()
    }

    /// Settings on a phone: the whole screen, opening on the list of pages (search on top); a page
    /// covers the list with a back button, and Restore defaults sits at its foot.
    #[allow(clippy::too_many_arguments)]
    fn render_settings_phone(
        &mut self,
        shown: f32,
        enter: f32,
        searching: bool,
        body: AnyElement,
        restore: Option<gpui::Stateful<gpui::Div>>,
        search: gpui::Div,
        nav: gpui::Div,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let page = self.settings.page;
        let on_page = self.settings.page_open && !searching;
        let round = |id: &'static str, icon: &'static str| {
            div()
                .id(id)
                .size(px(38.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(999.0))
                .cursor_pointer()
                .hover(|s| s.bg(t.pill_secondary))
                .active(|s| s.bg(qubit_ui::menu_press(&t)))
                .child(qubit_ui::press_fill(qubit_ui::menu_press(&t), 19.0))
                .child(qubit_icon(icon, 18.0, t.ink))
        };
        let lead = if on_page {
            round("settings-back", "chevron-left")
                .on_click(cx.listener(|this, _, _, cx| this.settings_back(cx)))
                .into_any_element()
        } else {
            div().size(px(38.0)).flex_shrink_0().into_any_element()
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(52.0))
            .flex_shrink_0()
            .px(px(8.0))
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_center()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if on_page { page.title() } else { "Settings" }),
            )
            .child(round("settings-close", "x").on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx))));

        let pad = |d: gpui::Div| d.px(px(16.0)).pt(px(8.0 + (1.0 - enter) * 6.0)).pb(px(40.0)).opacity(0.4 + 0.6 * enter);
        let scroll = |id: SharedString, inner: AnyElement| div().id(id).flex_1().min_h_0().overflow_y_scroll().child(inner);
        let screen = if on_page {
            let foot = restore.map(|r| div().pt(px(20.0)).flex().justify_center().child(r));
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(header)
                .child(scroll(
                    SharedString::from(format!("settings-scroll-{}", page.title())),
                    pad(div()).child(body).children(foot).into_any_element(),
                ))
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(header)
                .child(div().px(px(16.0)).pb(px(10.0)).flex_shrink_0().child(search))
                .child(if searching {
                    scroll("settings-results".into(), pad(div()).child(body).into_any_element())
                } else {
                    scroll("settings-nav".into(), div().px(px(6.0)).pb(px(40.0)).child(nav).into_any_element())
                })
        };

        div()
            .id("settings")
            .key_context("QubitSettings")
            .track_focus(&self.settings.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key != "escape" || ev.keystroke.modifiers.modified() {
                    return;
                }
                if this.settings.cluster_edit.is_some() {
                    this.close_cluster_editor(window, cx);
                } else if this.settings.dropdown.is_some() {
                    this.settings.dropdown = None;
                    cx.notify();
                } else if this.settings.page_open {
                    this.settings_back(cx);
                } else {
                    this.close_settings(window, cx);
                }
                cx.stop_propagation();
            }))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .mt(px((1.0 - shown) * 12.0))
            .opacity(shown)
            .bg(t.popover)
            .text_color(t.ink)
            .font_family(FONT_SANS)
            .child(screen)
    }
}

/// A choice in a settings dropdown: the words and a check, no icon.
fn option(id: SharedString, title: String, selected: bool, t: &QubitTheme) -> gpui::Stateful<gpui::Div> {
    qubit_ui::menu_item(id, None, title).checked(selected).render(t)
}

fn keycap(label: String, t: &QubitTheme) -> gpui::Div {
    div()
        .h(px(22.0))
        .min_w(px(22.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(t.pill_secondary_hover)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.ink)
        .child(label)
}

/// On a phone the control drops under the name when the two don't fit on one line (a switch
/// stays beside it; a dropdown goes under).
fn setting_line(r: Row, narrow: bool, t: &QubitTheme) -> gpui::Div {
    if r.wide {
        return div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(18.0))
            .pt(px(14.0))
            .pb(px(16.0))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(r.label))
            .child(r.control);
    }
    let clip = r.clip;
    // Shortcut rows are a long list of names and keys: tighter than the settings above them.
    let compact = r.page == Page::Keybindings && r.why.is_none() && r.warn.is_none();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.0))
        .when(narrow, |d| d.flex_wrap().gap_y(px(10.0)).px(px(16.0)))
        .when(!narrow, |d| d.px(px(18.0)))
        .py(px(if compact { 6.0 } else { 12.0 }))
        .min_h(px(if compact { 44.0 } else { 54.0 }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .min_w_0()
                .when(narrow, |d| d.flex_1().min_w(px(160.0)))
                .children(r.lead)
                .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .min_w_0()
                .child(div().when(clip, |d| d.truncate()).text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(r.label))
                .when_some(r.why, |d, w| d.child(div().when(clip, |d| d.truncate()).text_size(px(12.5)).line_height(px(17.0)).text_color(t.muted).child(w)))
                .when_some(r.warn, |d, w| d.child(div().text_size(px(12.5)).text_color(red()).child(w))),
                ),
        )
        .child(div().flex_shrink_0().flex().justify_end().child(r.control))
}
