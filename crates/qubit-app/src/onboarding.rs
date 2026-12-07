//! The welcome tour: a modal over the app with a few cards in the Rex homepage's shape (copy beside
//! a gradient tile with the app on it), ending on the choice to create an account, sign in,
//! or carry on without one. Shown once per Mac; the palette can open it again.

use crate::agents::{AgentInfo, install_all};
use crate::workspace::Workspace;
use gpui::{
    Context, FontWeight, KeyDownEvent, ObjectFit, SharedString, Window, div, img, prelude::*, relative,
};
use qubit_agent::cli_link::{InstallResult, LinkState};
use qubit_agent::skills::{Outcome, State};
use qubit_model::VaultState;
use qubit_ui::{FONT_SANS, QubitTheme, Transition, alpha, qubit_lockup, spx as px, tween, tween_from};
use std::path::PathBuf;

struct Card {
    title: &'static str,
    line: &'static str,
}

const CARDS: [Card; 6] = [
    Card { title: "Meet Qubit", line: "Kubernetes and SSH, in one native app." },
    Card { title: "Every cluster, live.", line: "Resources, logs and a shell in any pod." },
    Card { title: "Every server, one keystroke away.", line: "Hosts, keys, port forwards and files." },
    Card { title: if cfg!(target_os = "macos") { "Everything is ⌘K away." } else { "Everything is Ctrl+K away." }, line: "Jump to any cluster, view, pod or host." },
    Card { title: "Give your agents access.", line: "Clusters and hosts, through the qubit CLI." },
    Card { title: "Sync your vault.", line: qubit_ui::keys("Encrypted end to end, on all your Macs.", "Encrypted end to end, on all your PCs.") },
];
const LAST: usize = CARDS.len() - 1;
/// The card that sets up Claude Code, Codex and Muse.
const AGENTS: usize = 4;
/// Headline size, in points.
const HEADLINE: f32 = 32.0;

/// Where the tour is: the card shown, the one it came from (for the crossfade) and a counter that
/// restarts the transition on every move.
#[derive(Clone, Copy, Debug)]
pub struct Tour {
    step: usize,
    from: usize,
    moves: usize,
}

impl Tour {
    /// From the first card, or QUBIT_TOUR_STEP's (for snapshots of one card).
    pub fn start() -> Self {
        let step = std::env::var("QUBIT_TOUR_STEP").ok().and_then(|v| v.parse().ok()).unwrap_or(0).min(LAST);
        Self { step, from: step, moves: 0 }
    }
}

fn prefs_path() -> PathBuf {
    qubit_vault::QubitVault::default_data_dir().join("app-prefs.json")
}

/// Whether to open the tour at launch: once per Mac, or whenever QUBIT_ONBOARDING=1. Snapshot runs
/// skip it unless asked. The browser build never shows it: the tour introduces the desktop app.
pub fn should_show(quiet: bool) -> bool {
    if cfg!(target_family = "wasm") {
        return false;
    }
    if std::env::var("QUBIT_ONBOARDING").as_deref() == Ok("1") {
        return true;
    }
    if quiet {
        return false;
    }
    let done = std::fs::read(prefs_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| v.get("onboarded").is_some());
    !done
}

/// Remembers that this Mac finished the tour. Best effort: failing only shows it once more.
fn remember_done() {
    let path = prefs_path();
    let mut prefs = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    prefs["onboarded"] = serde_json::Value::String(crate::updater::current_version().into());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&prefs) {
        let _ = std::fs::write(path, bytes);
    }
}

#[derive(Clone, Copy)]
enum Finish {
    /// Into the app as it is.
    Done,
    /// Into SSH mode's account screen, on create or sign in.
    Account { sign_in: bool },
}

impl Workspace {
    pub fn open_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tour = Some(Tour { step: 0, from: 0, moves: 0 });
        window.focus(&self.tour_focus, cx);
        cx.notify();
    }

    fn tour_go(&mut self, to: usize, cx: &mut Context<Self>) {
        if let Some(tour) = self.tour.as_mut()
            && to != tour.step
            && to <= LAST
        {
            tour.from = tour.step;
            tour.step = to;
            tour.moves += 1;
            cx.notify();
        }
    }

    /// The agents card's Install: the command line link (when it can be made) and the skill in
    /// every agent found. Results land in the Agents page's setup state, so the card's checks follow.
    fn tour_install_agents(&mut self, cx: &mut Context<Self>) {
        if self.agents.busy.is_some() {
            return;
        }
        if crate::agents::read_only(None) {
            self.show_toast("Read-only mode is on: turn it off to install".into(), cx);
            return;
        }
        let cli = self.agents.setup.as_ref().is_some_and(|s| s.cli == LinkState::NotInstalled);
        self.agents.busy = Some("tour".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let report = install_all(cli).await;
            let _ = this.update(cx, |ws, cx| {
                ws.agents.busy = None;
                let failed: Vec<String> = report
                    .agents
                    .iter()
                    .filter_map(|(a, o)| match o {
                        Outcome::Failed(e) => Some(format!("{}: {e}", a.name)),
                        _ => None,
                    })
                    .chain(match &report.cli {
                        Some(InstallResult::Refused(why)) => Some(format!("Command line tool: {why}")),
                        _ => None,
                    })
                    .collect();
                if let Some(first) = failed.first() {
                    ws.show_toast(first.clone(), cx);
                }
                ws.agents_refresh_setup(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn tour_finish(&mut self, how: Finish, window: &mut Window, cx: &mut Context<Self>) {
        self.tour = None;
        remember_done();
        if let Finish::Account { sign_in } = how {
            self.ssh.update(cx, |s, _| {
                s.onboarding.sign_in = sign_in;
                s.onboarding.step = crate::ssh::account::Step::Place;
            });
            self.set_ssh_mode(true, window, cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn render_tour(&mut self, tour: Tour, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.tour_focus.is_focused(window) {
            window.focus(&self.tour_focus, cx);
        }
        let t = QubitTheme::of(cx);
        let mode = if t.is_dark() { "dark" } else { "light" };
        let has_account = !matches!(self.ssh.read(cx).state, VaultState::NoAccount);
        let step = tour.step;
        let card = &CARDS[step];
        let (title, line) = if step == LAST && has_account {
            ("You're all set.", qubit_ui::keys("Your vault is already on this Mac.", "Your vault is already on this PC."))
        } else {
            (card.title, card.line)
        };

        // The modal fades in once; each new card crossfades its art and lifts its copy a few points.
        let shown = tween_from("tour-open", 0.0, 1.0, Transition::ms(260, qubit_ui::Ease::SWIFT), window);
        let p = tween_from(("tour-step", tour.moves), if tour.moves == 0 { 1.0 } else { 0.0 }, 1.0, Transition::ms(320, qubit_ui::Ease::SWIFT), window);
        let dot_x = tween("tour-dot", step as f32, Transition::PANEL, window);

        let art = |n: usize, opacity: f32| {
            img(SharedString::from(format!("onboarding/step{}-{mode}.jpg", n + 1)))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .object_fit(ObjectFit::Cover)
                // A parent's radius doesn't clip images, so the image carries its own.
                .rounded(px(10.0))
                .opacity(opacity)
        };

        let pill = |id: &'static str, label: &'static str, primary: bool| {
            let (bg, fg) = if primary { (t.ink, t.page) } else { (t.pill_secondary, t.ink_soft) };
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .h(px(38.0))
                .px(px(17.0))
                .rounded(px(999.0))
                .bg(bg)
                .text_color(fg)
                .text_size(px(14.5))
                .font_weight(if primary { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .cursor_pointer()
                .hover(move |s| s.bg(alpha(bg, 0.86)))
                .child(label)
        };

        // The agents card: each agent found on this Mac, its logo with a check once it has the skill.
        let found: Vec<AgentInfo> = self
            .agents
            .setup
            .as_ref()
            .map(|s| s.agents.iter().filter(|a| a.executable.is_some()).cloned().collect())
            .unwrap_or_default();
        let cli_missing = self.agents.setup.as_ref().is_some_and(|s| s.cli == LinkState::NotInstalled);
        let needs_install = cli_missing || found.iter().any(|a| a.state != Some(State::Current) && a.state != Some(State::Kept));
        let installing = self.agents.busy.as_deref() == Some("tour");
        let offer_install = step == AGENTS && needs_install && !crate::agents::read_only(None);
        let agent_row = (step == AGENTS && !found.is_empty()).then(|| {
            div().mt(px(22.0)).flex().flex_wrap().gap(px(8.0)).children(found.iter().map(|a| {
                let done = matches!(a.state, Some(State::Current | State::Kept));
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(30.0))
                    .pl(px(9.0))
                    .pr(px(11.0))
                    .rounded(px(999.0))
                    .bg(t.pill_secondary)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.ink_soft)
                    .child(crate::agents::view::agent_logo(Some(a.kind), 15.0, &t))
                    .child(a.name)
                    .when(done, |d| d.child(qubit_ui::qubit_icon("check", 13.0, t.ok)))
            }))
        });

        let buttons = div().flex().flex_wrap().items_center().gap(px(8.0)).map(|d| {
            if offer_install {
                d.child(
                    pill("tour-install", if installing { "Installing…" } else { "Install" }, true)
                        .on_click(cx.listener(|this, _, _, cx| this.tour_install_agents(cx))),
                )
                .child(pill("tour-next", "Continue", false).on_click(cx.listener(move |this, _, _, cx| this.tour_go(step + 1, cx))))
                .child(pill("tour-back", "Back", false).on_click(cx.listener(move |this, _, _, cx| this.tour_go(step - 1, cx))))
            } else if step < LAST {
                d.child(pill("tour-next", "Continue", true).on_click(cx.listener(move |this, _, _, cx| this.tour_go(step + 1, cx))))
                    .when(step > 0, |d| {
                        d.child(pill("tour-back", "Back", false).on_click(cx.listener(move |this, _, _, cx| this.tour_go(step - 1, cx))))
                    })
            } else if has_account {
                d.child(pill("tour-open", "Open Qubit", true).on_click(cx.listener(|this, _, w, cx| this.tour_finish(Finish::Done, w, cx))))
            } else {
                d.child(pill("tour-create", "Create account", true).on_click(
                    cx.listener(|this, _, w, cx| this.tour_finish(Finish::Account { sign_in: false }, w, cx)),
                ))
                .child(pill("tour-sign-in", "Sign in", false).on_click(
                    cx.listener(|this, _, w, cx| this.tour_finish(Finish::Account { sign_in: true }, w, cx)),
                ))
                .child(pill("tour-later", "Not now", false).on_click(cx.listener(|this, _, w, cx| this.tour_finish(Finish::Done, w, cx))))
            }
        });

        // Step dots: a track of small dots with a wider pill gliding to the current one.
        const DOT: f32 = 6.0;
        const DOT_GAP: f32 = 6.0;
        const ACTIVE_W: f32 = 18.0;
        let dots = div()
            .relative()
            .h(px(DOT))
            .w(px(CARDS.len() as f32 * (DOT + DOT_GAP) - DOT_GAP + (ACTIVE_W - DOT)))
            .children((0..CARDS.len()).map(|i| {
                let x = i as f32 * (DOT + DOT_GAP) + if (i as f32) > dot_x { ACTIVE_W - DOT } else { 0.0 };
                div().absolute().top_0().left(px(x)).size(px(DOT)).rounded(px(999.0)).bg(t.rule_strong)
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(dot_x * (DOT + DOT_GAP)))
                    .w(px(ACTIVE_W))
                    .h(px(DOT))
                    .rounded(px(999.0))
                    .bg(t.ink),
            );

        // The first card names the app with its lockup, in the brand's own colours.
        let headline = if step == 0 {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .text_color(t.ink)
                .child("Meet")
                .child(div().mt(px(6.0)).child(qubit_lockup(HEADLINE * 1.18, &t)))
                .into_any_element()
        } else {
            div().text_color(t.ink).child(title).into_any_element()
        };

        let copy = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .pl(px(38.0))
            .pr(px(30.0))
            .pt(px(34.0))
            .pb(px(34.0))
            .child(
                div()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(dots)
                    .when(step < LAST, |d| {
                        d.child(
                            div()
                                .id("tour-skip")
                                .px(px(12.0))
                                .h(px(28.0))
                                .flex()
                                .items_center()
                                .rounded(px(999.0))
                                .bg(t.pill_secondary)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.ink_soft)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.pill_secondary_hover))
                                .on_click(cx.listener(|this, _, w, cx| this.tour_finish(Finish::Done, w, cx)))
                                .child("Skip"),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .opacity(p)
                    .mt(px((1.0 - p) * 10.0))
                    .font_family(FONT_SANS)
                    .text_size(px(HEADLINE))
                    .line_height(relative(1.14))
                    .font_weight(FontWeight::MEDIUM)
                    .child(headline)
                    .child(div().text_color(t.muted).child(line))
                    .children(agent_row),
            )
            .child(div().mt(px(28.0)).child(buttons));

        let modal = div()
            .id("tour-modal")
            .w(px(900.0))
            .max_w(relative(0.94))
            .h(px(560.0))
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
            .child(copy)
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w(relative(0.48))
                    .h_full()
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .bg(t.pane)
                    .when(p < 1.0, |d| d.child(art(tour.from, 1.0)))
                    .child(art(step, p)),
            );

        div()
            .id("tour")
            .key_context("QubitTour")
            .track_focus(&self.tour_focus)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "enter" | "right" if step < LAST => this.tour_go(step + 1, cx),
                    "left" if step > 0 => this.tour_go(step - 1, cx),
                    "escape" => this.tour_finish(Finish::Done, window, cx),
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
            .child(modal)
    }
}
