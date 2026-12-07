//! The Agents page (access per host and per context, setup, activity) and the approval prompt.
//! Both sit over either mode, in the same sheet style as the SSH modals.

use super::{Pending, Tab};
use crate::ssh::resolve::display_name;
use crate::ssh::widgets::{Tone, badge, btn, code_block, green, neutral, red, section_title, switch, yellow};
use crate::workspace::Workspace;
use gpui::{AnyElement, Context, Div, FontWeight, Hsla, KeyDownEvent, MouseButton, SharedString, Window, div, prelude::*};
use qubit_agent::activity::Verdict;
use qubit_agent::caller::AgentKind;
use qubit_agent::cli_link::LinkState;
use qubit_agent::policy::{Access, Answer};
use qubit_agent::skills::State;
use qubit_model::VaultItem;
use qubit_ui::{FONT_MONO, QubitTheme, Transition, alpha, hex, qubit_icon, qubit_segment_tab, spx as px, tween};

/// Each agent's logo, in its brand colour.
pub fn agent_logo(kind: Option<AgentKind>, size: f32, t: &QubitTheme) -> AnyElement {
    match kind {
        Some(AgentKind::ClaudeCode) => qubit_icon("agent-claude", size, hex(0xD97757)).into_any_element(),
        Some(AgentKind::Codex) => qubit_icon("agent-codex", size, if t.is_dark() { gpui::white() } else { gpui::black() })
            .into_any_element(),
        Some(AgentKind::Muse) => qubit_icon("agent-muse", size, hex(0x0866FF)).into_any_element(),
        None => qubit_icon("terminal", size, t.ink_soft).into_any_element(),
    }
}

fn access_colors(a: Access, t: &QubitTheme) -> (Hsla, Hsla) {
    match a {
        Access::Off => (neutral(t), gpui::white()),
        Access::Ask => (yellow(), hex(0x111111)),
        Access::Allow => (green(), gpui::white()),
    }
}

fn verdict_badge(v: Verdict, t: &QubitTheme) -> Div {
    let (bg, fg) = match v {
        Verdict::Allowed | Verdict::Approved | Verdict::ApprovedForHour => (green(), gpui::white()),
        Verdict::Denied | Verdict::Blocked => (red(), gpui::white()),
        Verdict::Failed => (neutral(t), gpui::white()),
    };
    badge(v.label(), bg, fg, None)
}

fn ago_secs(at: u64) -> String {
    let s = qubit_agent::activity::now_secs().saturating_sub(at);
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// A card of rows separated by hairlines.
fn card(rows: Vec<AnyElement>, t: &QubitTheme) -> Div {
    let rule = t.rule;
    let n = rows.len();
    div().flex().flex_col().rounded(px(10.0)).bg(t.card).border_1().border_color(t.rule).children(
        rows.into_iter().enumerate().map(move |(i, r)| {
            div().when(i + 1 < n, |d| d.border_b_1().border_color(rule)).child(r).into_any_element()
        }),
    )
}

fn row(t: &QubitTheme) -> Div {
    let _ = t;
    div().flex().items_center().gap(px(10.0)).min_h(px(44.0)).px(px(12.0)).py(px(6.0))
}

fn title_and_sub(title: impl Into<SharedString>, sub: Option<SharedString>, mono: bool, t: &QubitTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .min_w_0()
        .flex_1()
        .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(title.into()))
        .when_some(sub, |d, s| {
            d.child(
                div()
                    .truncate()
                    .text_size(px(if mono { 11.0 } else { 11.5 }))
                    .when(mono, |d| d.font_family(FONT_MONO))
                    .text_color(t.muted)
                    .child(s),
            )
        })
}

impl Workspace {
    /// The Agents page and the approval prompt, when either is open.
    pub(crate) fn render_agents_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.agents.pending.is_empty() {
            return Some(self.render_approval(window, cx));
        }
        if self.agents.open {
            return Some(self.render_agents_page(window, cx));
        }
        None
    }

    /// A segmented Off / Ask / Allow control; the chosen level is filled in its colour.
    fn access_picker(
        &self,
        id: SharedString,
        current: Access,
        on_pick: impl Fn(&mut Self, Access, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = QubitTheme::of(cx);
        div().flex().items_center().gap(px(2.0)).p(px(2.0)).rounded(px(999.0)).bg(t.hover).children(
            Access::ALL.iter().map(|&a| {
                let active = a == current;
                let (bg, fg) = access_colors(a, &t);
                let on_pick = on_pick.clone();
                let hover = t.ink;
                div()
                    .id(SharedString::from(format!("{id}-{}", a.label())))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(22.0))
                    .w(px(46.0))
                    .rounded(px(999.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .when(active, |d| d.bg(bg).text_color(fg))
                    .when(!active, |d| d.text_color(t.muted).cursor_pointer().hover(move |s| s.text_color(hover)))
                    .on_click(cx.listener(move |this, _, _, cx| on_pick(this, a, cx)))
                    .child(a.label())
                    .into_any_element()
            }),
        )
    }

    fn render_agents_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let p = tween("agents-page-p", 1.0, Transition::OVERLAY, window);
        let policy = self.agents.policy();
        let vp = window.viewport_size();
        let max_h = (f32::from(vp.height) - 150.0).max(320.0);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().text_size(px(16.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child("Agents"))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .child("Coding agents use your hosts and clusters through Qubit. They never see keys."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().text_size(px(12.5)).text_color(t.ink_soft).child("Agent access"))
                    .child(switch("agents-enabled", policy.enabled, window, &t).on_click(cx.listener(|this, _, _, cx| {
                        this.agents.set_policy(|p| p.enabled = !p.enabled);
                        cx.notify();
                    }))),
            );

        let tab = self.agents.tab;
        let tabs = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(999.0))
            .bg(t.hover)
            .child(
                qubit_segment_tab("agents-tab-access", "Access", tab == Tab::Access, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.agents_open(Tab::Access, cx))),
            )
            .child(
                qubit_segment_tab("agents-tab-activity", "Activity", tab == Tab::Activity, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.agents_open(Tab::Activity, cx))),
            );

        let body = match tab {
            Tab::Access => self.render_access(window, cx),
            Tab::Activity => self.render_activity(cx),
        };

        div()
            .id("agents-page")
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.36 * p))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.agents_close(cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("agents-page-card")
                    .w(px(700.0))
                    .max_h(px(max_h))
                    .opacity(p)
                    .mt(px((1.0 - p) * 8.0))
                    .bg(t.popover)
                    .border_1()
                    .border_color(t.rule)
                    .rounded(t.pane_radius)
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .p(px(18.0))
                            .pb(px(12.0))
                            .child(header)
                            .child(div().flex().items_center().justify_between().child(tabs).child(
                                btn("agents-close", "Done", None, Tone::Secondary, true, &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.agents_close(cx))),
                            )),
                    )
                    .child(
                        div()
                            .id("agents-page-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(18.0))
                            .pb(px(18.0))
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn render_access(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let policy = self.agents.policy();
        let mut col = div().flex().flex_col().gap(px(10.0));

        if let Some(e) = &self.agents.server_error {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(badge("Not listening", red(), gpui::white(), None))
                    .child(div().text_size(px(12.0)).text_color(t.muted).truncate().child(e.clone())),
            );
        }

        // Setup ---------------------------------------------------------------------------------
        col = col.child(section_title("Setup", &t));
        let busy = self.agents.busy.clone();
        let mut setup_rows: Vec<AnyElement> = Vec::new();
        let action = |id: &str, label: &'static str, tone: Tone, row_id: String, install: bool, this: &Self, cx: &mut Context<Self>| {
            let t = QubitTheme::of(cx);
            let running = this.agents.busy.as_deref() == Some(row_id.as_str());
            let enabled = this.agents.busy.is_none();
            btn(SharedString::from(format!("agents-{id}-{label}")), if running { "Working…" } else { label }, None, tone, enabled, &t)
                .h(px(26.0))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.agents_setup_action(row_id.clone(), install, cx)))
                })
                .into_any_element()
        };
        match &self.agents.setup {
            None => {
                setup_rows.push(
                    row(&t)
                        .child(div().text_size(px(12.5)).text_color(t.muted).child("Looking for agents…"))
                        .into_any_element(),
                );
            }
            Some(setup) => {
                let setup = setup.clone();
                let link = std::env::var("QUBIT_CLI_LINK").unwrap_or_else(|_| qubit_agent::cli_link::standard_link().display().to_string());
                let (sub, right): (String, AnyElement) = match setup.cli {
                    LinkState::Installed => (
                        link.clone(),
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(badge("Installed", green(), gpui::white(), None))
                            .child(action("cli", "Remove", Tone::Secondary, "cli".into(), false, self, cx))
                            .into_any_element(),
                    ),
                    LinkState::NotInstalled => (link.clone(), action("cli", "Install", Tone::Primary, "cli".into(), true, self, cx)),
                    LinkState::Taken => (
                        format!("{link} belongs to another program"),
                        badge("Taken", neutral(&t), gpui::white(), None).into_any_element(),
                    ),
                    LinkState::Unavailable => (
                        "Move Qubit to Applications to install it".into(),
                        badge("Unavailable", neutral(&t), gpui::white(), None).into_any_element(),
                    ),
                };
                setup_rows.push(
                    row(&t)
                        .child(div().size(px(22.0)).flex().items_center().justify_center().child(qubit_icon("terminal", 17.0, t.ink_soft)))
                        .child(title_and_sub("Command line", Some(sub.clone().into()), sub.starts_with('/'), &t))
                        .child(right)
                        .into_any_element(),
                );
                for a in &setup.agents {
                    let id = a.kind.id().to_string();
                    let (sub, right): (SharedString, AnyElement) = match (&a.executable, a.state) {
                        (None, _) => ("Not installed".into(), div().into_any_element()),
                        (Some(exe), state) => {
                            let exe: SharedString = exe.display().to_string().into();
                            let right = match state {
                                Some(State::Current) => div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(badge("Installed", green(), gpui::white(), None))
                                    .child(action(&id, "Remove", Tone::Secondary, id.clone(), false, self, cx))
                                    .into_any_element(),
                                Some(State::Outdated) => action(&id, "Update", Tone::Primary, id.clone(), true, self, cx),
                                Some(State::Kept) => badge("Edited", neutral(&t), gpui::white(), None).into_any_element(),
                                Some(State::Absent) => action(&id, "Install", Tone::Primary, id.clone(), true, self, cx),
                                None => badge("Unknown", neutral(&t), gpui::white(), None).into_any_element(),
                            };
                            (exe, right)
                        }
                    };
                    let installed = a.executable.is_some();
                    setup_rows.push(
                        row(&t)
                            .child(
                                div()
                                    .size(px(22.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(!installed, |d| d.opacity(0.45))
                                    .child(agent_logo(Some(a.kind), 17.0, &t)),
                            )
                            .child(title_and_sub(a.name, Some(sub), installed, &t))
                            .child(right)
                            .into_any_element(),
                    );
                }
            }
        }
        let _ = busy;
        col = col.child(card(setup_rows, &t));
        if let Some(e) = self.agents.setup_error.clone() {
            col = col.child(div().text_size(px(12.0)).text_color(red()).child(e));
        }

        // Hosts ---------------------------------------------------------------------------------
        let ssh = self.ssh.read(cx);
        let unlocked = ssh.is_unlocked();
        let mut hosts: Vec<(String, String, String)> = ssh
            .items
            .iter()
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => Some((
                    i.id.to_string(),
                    display_name(h),
                    if h.username.is_empty() { h.address.clone() } else { format!("{}@{}", h.username, h.address) },
                )),
                _ => None,
            })
            .collect();
        hosts.sort_by_key(|h| h.1.to_ascii_lowercase());
        col = col.child(div().pt(px(6.0)).child(section_title("Hosts", &t)));
        let host_rows: Vec<AnyElement> = if !unlocked {
            vec![row(&t).child(div().text_size(px(12.5)).text_color(t.muted).child("Unlock the vault to see its hosts")).into_any_element()]
        } else if hosts.is_empty() {
            vec![row(&t).child(div().text_size(px(12.5)).text_color(t.muted).child("No hosts in the vault yet")).into_any_element()]
        } else {
            hosts
                .into_iter()
                .map(|(id, name, sub)| {
                    let current = policy.host(&id);
                    let pick_id = id.clone();
                    row(&t)
                        .child(title_and_sub(name, Some(sub.into()), false, &t))
                        .child(self.access_picker(
                            SharedString::from(format!("agents-host-{id}")),
                            current,
                            move |this, a, cx| this.agents_set_host(pick_id.clone(), a, cx),
                            cx,
                        ))
                        .into_any_element()
                })
                .collect()
        };
        col = col.child(card(host_rows, &t));

        // Kubernetes ----------------------------------------------------------------------------
        col = col.child(div().pt(px(6.0)).child(section_title("Kubernetes", &t)));
        let contexts = self.agents.contexts.clone();
        let label = |s: &'static str, t: &QubitTheme| div().w(px(38.0)).text_size(px(11.5)).text_color(t.muted).child(s);
        let ctx_rows: Vec<AnyElement> = if contexts.is_empty() {
            vec![row(&t).child(div().text_size(px(12.5)).text_color(t.muted).child("No contexts in the kubeconfig")).into_any_element()]
        } else {
            contexts
                .into_iter()
                .map(|name| {
                    let k = policy.context(&name);
                    let (n1, n2) = (name.clone(), name.clone());
                    row(&t)
                        .child(title_and_sub(name.clone(), None, false, &t))
                        .child(label("Read", &t))
                        .child(self.access_picker(
                            SharedString::from(format!("agents-ctx-r-{name}")),
                            k.read,
                            move |this, a, cx| this.agents_set_context(n1.clone(), false, a, cx),
                            cx,
                        ))
                        .child(div().w(px(6.0)))
                        .child(label("Write", &t))
                        .child(self.access_picker(
                            SharedString::from(format!("agents-ctx-w-{name}")),
                            k.write,
                            move |this, a, cx| this.agents_set_context(n2.clone(), true, a, cx),
                            cx,
                        ))
                        .into_any_element()
                })
                .collect()
        };
        col = col.child(card(ctx_rows, &t));
        col = col.child(
            div()
                .pt(px(2.0))
                .text_size(px(11.5))
                .text_color(t.muted)
                .child("Writes are apply, delete, scale, restart, exec and revealing secrets."),
        );
        col.into_any_element()
    }

    fn render_activity(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        if self.agents.activity.is_empty() {
            return div()
                .py(px(40.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(qubit_icon("robot", 22.0, t.muted))
                .child(div().text_size(px(13.0)).text_color(t.ink).child("No agent activity yet"))
                .child(div().text_size(px(12.0)).text_color(t.muted).child("Try `qubit status` in a terminal"))
                .into_any_element();
        }
        let rows: Vec<AnyElement> = self
            .agents
            .activity
            .iter()
            .map(|e| {
                let kind = AgentKind::from_id(&e.agent_id);
                let title = if e.target.is_empty() { e.op.clone() } else { format!("{} · {}", e.op, e.target) };
                let sub = if e.detail.is_empty() { e.agent.clone() } else { format!("{} — {}", e.agent, e.detail.replace('\n', ", ")) };
                row(&t)
                    .child(div().size(px(22.0)).flex().items_center().justify_center().child(agent_logo(kind, 16.0, &t)))
                    .child(title_and_sub(title, Some(sub.into()), false, &t))
                    .child(verdict_badge(e.verdict, &t))
                    .child(div().w(px(52.0)).flex().justify_end().text_size(px(11.5)).text_color(t.muted).child(ago_secs(e.at)))
                    .into_any_element()
            })
            .collect();
        card(rows, &t).into_any_element()
    }

    fn render_approval(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        if !self.agents.focus.is_focused(window) {
            window.focus(&self.agents.focus, cx);
        }
        let p = tween("agents-approval-p", 1.0, Transition::OVERLAY, window);
        let more = self.agents.pending.len().saturating_sub(1);
        let Pending { caller, kind, title, detail, target, write, kube, id, .. } = self.agents.pending.front().unwrap();
        let (id, write, kube) = (*id, *write, *kube);
        let who = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(agent_logo(*kind, 18.0, &t))
            .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(caller.name.clone()))
            .when(more > 0, |d| {
                d.child(div().flex_1()).child(div().text_size(px(11.5)).text_color(t.muted).child(format!("{more} more waiting")))
            });
        let answer_btn = |label: &'static str, tone: Tone, answer: Answer, cx: &mut Context<Self>| {
            btn(SharedString::from(format!("agents-answer-{id}-{label}")), label, None, tone, true, &t)
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| this.agents_answer(answer, window, cx)))
        };
        let card = div()
            .id("agents-approval-card")
            .w(px(480.0))
            .opacity(p)
            .mt(px((1.0 - p) * 8.0))
            .bg(t.popover)
            .border_1()
            .border_color(t.rule)
            .rounded(t.pane_radius)
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(who)
            .child(div().text_size(px(16.0)).line_height(px(21.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(title.clone()))
            .child(code_block(detail.clone(), None, &t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(qubit_icon(if kube { "brand-kubernetes" } else { "server" }, 13.0, t.muted))
                    .child(div().truncate().child(target.clone()))
                    .when(write, |d| d.child(div().flex_1()).child(badge("Write", yellow(), hex(0x111111), None))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(answer_btn("Deny", Tone::Secondary, Answer::Deny, cx))
                    .child(answer_btn("Allow for 1 hour", Tone::Secondary, Answer::ForAnHour, cx))
                    .child(answer_btn("Allow once", Tone::Primary, Answer::Once, cx)),
            );
        div()
            .id("agents-approval")
            .key_context("QubitAgentApproval")
            .track_focus(&self.agents.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "enter" => this.agents_answer(Answer::Once, window, cx),
                    "escape" => this.agents_answer(Answer::Deny, window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(t.obsidian, 0.36 * p))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(110.0))
            .child(card)
            .into_any_element()
    }
}
