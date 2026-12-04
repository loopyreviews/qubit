//! SSH sidebar, drawn like the Kubernetes one: accordion groups with a rotating chevron, a
//! tree guide, a gliding active pill and live counts.

use super::{SshView, SshWorkspace};
use gpui::{Context, FontWeight, Transformation, Window, div, prelude::*, radians};
use qubit_model::{ItemKind, MemberStatus};
use qubit_ui::{FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_pane, spx as px, tween, tween_from};

const ROW_H: f32 = 28.0;
const ROW_GAP: f32 = 1.5;

const GROUPS: [(&str, &[SshView]); 3] = [
    ("Connect", &[SshView::Hosts, SshView::Terminal, SshView::Forwarding, SshView::Sftp]),
    ("Keychain", &[SshView::Keychain, SshView::Snippets, SshView::KnownHosts]),
    ("Organization", &[SshView::Members, SshView::Vaults, SshView::Policies, SshView::Authority, SshView::Audit]),
];

impl SshWorkspace {
    fn sidebar_label(v: SshView) -> &'static str {
        match v {
            SshView::Keychain => "Keys",
            SshView::Authority => "Certificates",
            other => other.label(),
        }
    }

    fn sidebar_count(&self, v: SshView) -> (Option<String>, bool) {
        let n = |k: ItemKind| self.scoped(k).count();
        match v {
            SshView::Hosts => (Some(n(ItemKind::Host).to_string()), false),
            SshView::Terminal => ((!self.tabs.is_empty()).then(|| self.tabs.len().to_string()), !self.host_keys.is_empty()),
            SshView::Forwarding => {
                let running = self.forwards.values().filter(|r| r.running()).count();
                (Some(if running > 0 { format!("{running} on") } else { n(ItemKind::PortForward).to_string() }), false)
            }
            SshView::Keychain => (Some((n(ItemKind::SshKey) + n(ItemKind::Identity)).to_string()), false),
            SshView::Snippets => (Some(n(ItemKind::Snippet).to_string()), false),
            SshView::KnownHosts => (Some(n(ItemKind::KnownHost).to_string()), false),
            SshView::Members => {
                let pending = self.org.members.iter().filter(|m| m.status == MemberStatus::Accepted).count();
                if pending > 0 {
                    (Some(format!("{pending} to confirm")), true)
                } else {
                    ((!self.org.members.is_empty()).then(|| self.org.members.len().to_string()), false)
                }
            }
            SshView::Policies => ((!self.org.policies.is_empty()).then(|| self.org.policies.len().to_string()), false),
            _ => (None, false),
        }
    }

    pub fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let active_view = self.view;
        let groups: Vec<_> = GROUPS
            .iter()
            .enumerate()
            .map(|(gi, (name, views))| {
                let expanded = !self.sidebar_collapsed.contains(&gi);
                let rot = tween(("ssh-grp-chev", gi), if expanded { 1.0 } else { 0.0 }, Transition::MICRO, window);
                let fade = if expanded { tween_from(("ssh-grp-body", gi), 0.0, 1.0, Transition::MICRO, window) } else { 0.0 };
                let pill = if expanded {
                    views.iter().position(|v| *v == active_view).map(|idx| {
                        let y = tween(("ssh-sb-pill-y", gi), idx as f32 * (ROW_H + ROW_GAP), Transition::PANEL, window);
                        let op = tween_from(("ssh-sb-pill-op", gi * 100 + idx), 0.0, 1.0, Transition::MICRO, window);
                        (y, op)
                    })
                } else {
                    None
                };
                (gi, *name, *views, expanded, rot, fade, pill)
            })
            .collect();

        let settings_active = active_view == SshView::Settings;
        qubit_pane(&t)
            .w_full()
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("ssh-sidebar-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(8.0))
                    .py(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(groups.into_iter().map(|(gi, name, views, expanded, rot, fade, pill)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .id(("ssh-grp-hdr", gi))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(999.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.sidebar_collapsed.remove(&gi) {
                                            this.sidebar_collapsed.insert(gi);
                                        }
                                        cx.notify();
                                    }))
                                    .child(div().font_family(FONT_SANS).text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(name))
                                    .child(
                                        qubit_icon("chevron-right", 12.0, t.muted)
                                            .with_transformation(Transformation::rotate(radians(rot * std::f32::consts::FRAC_PI_2))),
                                    ),
                            )
                            .when(expanded, |d| {
                                d.child(
                                    div()
                                        .relative()
                                        .ml(px(13.0))
                                        .pl(px(8.0))
                                        .opacity(fade)
                                        .border_l_1()
                                        .border_color(alpha(t.ink, 0.09))
                                        .flex()
                                        .flex_col()
                                        .gap(px(ROW_GAP))
                                        .when_some(pill, |d, (y, op)| {
                                            d.child(div().absolute().left(px(8.0)).right_0().top(px(y)).h(px(ROW_H)).rounded(px(999.0)).bg(t.card).opacity(op))
                                        })
                                        .children(views.iter().copied().map(|v| {
                                            let active = v == active_view;
                                            let (count, warn) = self.sidebar_count(v);
                                            div()
                                                .id(("ssh-nav", v as usize))
                                                .relative()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .h(px(ROW_H))
                                                .px(px(10.0))
                                                .rounded(px(999.0))
                                                .cursor_pointer()
                                                .text_size(px(12.5))
                                                .text_color(if active { t.ink } else { t.muted })
                                                .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                                .when(!active, |r| r.hover(|s| s.bg(t.hover).text_color(t.ink)))
                                                .on_click(cx.listener(move |this, _, window, cx| this.set_view(v, window, cx)))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .min_w_0()
                                                        .child(qubit_icon(v.icon(), 13.5, if active { t.ink } else { t.muted }))
                                                        .child(div().truncate().child(Self::sidebar_label(v))),
                                                )
                                                .when_some(count, |r, c| {
                                                    r.child(div().font_family(FONT_SANS).text_size(px(11.5)).text_color(if warn { t.warn } else { t.muted }).child(c))
                                                })
                                        })),
                                )
                            })
                    })),
            )
            .child(
                div().px(px(8.0)).pb(px(10.0)).child(
                    div()
                        .id("ssh-nav-settings")
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(999.0))
                        .cursor_pointer()
                        .bg(if settings_active { t.card } else { gpui::transparent_black() })
                        .when(!settings_active, |d| d.hover(|s| s.bg(t.hover)))
                        .text_size(px(12.5))
                        .font_weight(if settings_active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(if settings_active { t.ink } else { t.muted })
                        .on_click(cx.listener(|this, _, window, cx| this.set_view(SshView::Settings, window, cx)))
                        .child(qubit_icon("settings", 13.5, if settings_active { t.ink } else { t.muted }))
                        .child("Settings"),
                ),
            )
    }
}
