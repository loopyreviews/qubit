//! 1:1 Qubit Bento Sidebar Pane (`--pane`, `--pane-radius: 14px`) with:
//! - Accordion resource groups styled after `.scripting-card` on Qubit design system
//! - Crisp flat active pill rows + live resource counts

use crate::workspace::Workspace;
use gpui::{Context, FontWeight, Transformation, Window, div, prelude::*, radians};
use qubit_kube::{ResourceGroup, ResourceKind};
use qubit_ui::{
    FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_pane, spx as px, tween, tween_from,
};

impl Workspace {
    pub(crate) fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let ov = &self.snapshot.overview;
        let ns_filter = self.selected_namespace.as_deref();

        const ROW_H: f32 = 28.0;
        const ROW_GAP: f32 = 1.5;

        let group_anim: Vec<(ResourceGroup, bool, f32, f32, Option<(f32, f32)>)> =
            ResourceGroup::ALL
                .into_iter()
                .map(|group| {
                    let expanded = !self.collapsed_groups.contains(&group);
                    let rot = tween(
                        ("grp-chev", group as usize),
                        if expanded { 1.0 } else { 0.0 },
                        Transition::MICRO,
                        window,
                    );
                    let fade = if expanded {
                        tween_from(
                            ("grp-body", group as usize),
                            0.0,
                            1.0,
                            Transition::MICRO,
                            window,
                        )
                    } else {
                        0.0
                    };
                    let active_pill = if expanded {
                        group
                            .kinds()
                            .iter()
                            .position(|&k| k == self.active_kind)
                            .map(|idx| {
                                let y = tween(
                                    ("sb-pill-y", group as usize),
                                    (idx as f32) * (ROW_H + ROW_GAP),
                                    Transition::PANEL,
                                    window,
                                );
                                let op = tween_from(
                                    ("sb-pill-op", group as usize),
                                    0.0,
                                    1.0,
                                    Transition::MICRO,
                                    window,
                                );
                                (y, op)
                            })
                    } else {
                        None
                    };
                    (group, expanded, rot, fade, active_pill)
                })
                .collect();

        qubit_pane(&t)
            .w_full()
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            // Scrollable Hierarchical Accordion Resource Tree
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(8.0))
                    .py(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(group_anim.into_iter().map(
                        |(group, expanded, rot, fade, active_pill)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            // Bold, larger Parent Group Header with smooth rotating chevron
                            .child(
                                div()
                                    .id(("grp-hdr", group as usize))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(999.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.collapsed_groups.contains(&group) {
                                            this.collapsed_groups.remove(&group);
                                        } else {
                                            this.collapsed_groups.insert(group);
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink)
                                            .child(group.label()),
                                    )
                                    .child(
                                        qubit_icon("chevron-right", 12.0, t.muted)
                                            .with_transformation(Transformation::rotate(radians(
                                                rot * std::f32::consts::FRAC_PI_2,
                                            ))),
                                    ),
                            )
                            // Indented Hierarchical Child Tabs with gliding active pill & vertical tree guide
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
                                        // Smoothly gliding active tab pill within group
                                        .when_some(active_pill, |d, (pill_y, pill_op)| {
                                            d.child(
                                                div()
                                                    .absolute()
                                                    .left(px(8.0))
                                                    .right_0()
                                                    .top(px(pill_y))
                                                    .h(px(ROW_H))
                                                    .rounded(px(999.0))
                                                    .bg(t.card)
                                                    .opacity(pill_op),
                                            )
                                        })
                                        .children(group.kinds().iter().copied().map(|kind| {
                                            let active = self.active_kind == kind;
                                            let count = self.snapshot.count(kind, ns_filter);
                                            let is_warn = kind == ResourceKind::Events
                                                && self.snapshot.overview.warning_events > 0;
                                            let mut row = div()
                                                .id(("nav-kind", kind as usize))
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
                                                .font_weight(if active {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.select_kind(kind, cx);
                                                }));

                                            if !active {
                                                row = row.hover(|s| s.bg(t.hover).text_color(t.ink));
                                            }

                                            row.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .min_w_0()
                                                    .child(qubit_icon(
                                                        kind.icon(),
                                                        13.5,
                                                        if active { t.ink } else { t.muted },
                                                    ))
                                                    .child(div().truncate().child(kind.label())),
                                            )
                                            .when(kind != ResourceKind::Overview, |r| {
                                                r.child(
                                                    div()
                                                        .font_family(FONT_SANS)
                                                        .text_size(px(11.5))
                                                        .text_color(if is_warn { t.warn } else { t.muted })
                                                        .child(count.to_string()),
                                                )
                                            })
                                        })),
                                )
                            })
                    })),
            )
            // Floating Large Rounded Pill Footer (clean status pill, no Demo button)
            .child(
                div()
                    .mx(px(8.0))
                    .mt(px(6.0))
                    .mb(px(8.0))
                    .h(px(34.0))
                    .px(px(12.0))
                    .rounded(px(999.0))
                    .bg(t.card)
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(11.5))
                    .text_color(t.muted)
                    .child(
                        div()
                            .size(px(6.0))
                            .rounded(px(999.0))
                            .bg(if self.error.is_some() { t.err } else { t.ok }),
                    )
                    .child(format!(
                        "{} pods · {} namespaces",
                        ov.pods_total, ov.namespaces_total
                    )),
            )
    }
}
