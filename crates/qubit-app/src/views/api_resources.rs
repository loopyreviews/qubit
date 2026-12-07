//! API Resources: every kind the cluster serves, grouped by API group and searchable. Clicking a
//! kind opens its hand-made view, or the generic table for kinds Qubit has no view for.

use crate::ssh::widgets;
use crate::workspace::Workspace;
use gpui::{Context, FontWeight, Window, div, prelude::*};
use qubit_kube::discovery::ApiKind;
use qubit_ui::{FONT_MONO, QubitTheme, Transition, qubit_glyph, spx as px, tween_from};

const COL_RESOURCE: f32 = 250.0;
const COL_SHORT: f32 = 150.0;
const COL_SCOPE: f32 = 96.0;
const TABLE: &str = "api-resources";

/// The fixed columns' widths: dragged, or the defaults.
fn col_widths(cx: &gpui::App) -> [f32; 3] {
    let w = |col, d| crate::columns::width(cx, TABLE, col).unwrap_or(d);
    [w("RESOURCE", COL_RESOURCE), w("SHORT NAMES", COL_SHORT), w("SCOPE", COL_SCOPE)]
}

impl Workspace {
    pub(crate) fn render_api_resources(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let q = self.filter_query.trim().to_ascii_lowercase();
        let kinds: Vec<&ApiKind> = self
            .kb
            .kinds
            .iter()
            .filter(|k| {
                q.is_empty()
                    || k.kind.to_ascii_lowercase().contains(&q)
                    || k.plural.contains(&q)
                    || k.group.contains(&q)
                    || k.short_names.iter().any(|s| s.contains(&q))
            })
            .collect();
        let enter_p = tween_from(
            ("api-res-in", self.mode_gen),
            0.0,
            1.0,
            Transition::PANEL,
            window,
        );
        let count = if kinds.len() == self.kb.kinds.len() {
            format!("{} kinds", kinds.len())
        } else {
            format!("{} / {} kinds", kinds.len(), self.kb.kinds.len())
        };

        let header = widgets::page_header(
            "API Resources",
            (!(self.kb.kinds.is_empty() && self.kb.discovering)).then_some(count),
            enter_p,
            self.kb_ns_chip(cx)
                .into_iter()
                .chain(Some(self.kb_search_field(240.0, cx)))
                .collect(),
            &t,
        );

        // Group consecutive kinds (discovery sorts core, then *.k8s.io, then the rest).
        let mut groups: Vec<(String, String, Vec<&ApiKind>)> = Vec::new();
        for k in kinds {
            match groups.last_mut() {
                Some((g, _, list)) if *g == k.group => list.push(k),
                _ => groups.push((k.group.clone(), k.version.clone(), vec![k])),
            }
        }

        let empty = groups.is_empty();
        let widths = col_widths(cx);
        let mut group_els: Vec<gpui::AnyElement> = Vec::new();
        for (gi, (group, version, list)) in groups.into_iter().enumerate() {
            let label = if group.is_empty() {
                "core".to_string()
            } else {
                group
            };
            let rows: Vec<gpui::AnyElement> = list
                .into_iter()
                .map(|k| self.render_api_kind_row(k, widths, cx).into_any_element())
                .collect();
            group_els.push(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(22.0))
                            .pt(px(if gi == 0 { 6.0 } else { 14.0 }))
                            .pb(px(4.0))
                            .child(widgets::section_title(label, &t))
                            .child(widgets::mono_pill(version, &t))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.muted)
                                    .child(rows.len().to_string()),
                            ),
                    )
                    .children(rows)
                    .into_any_element(),
            );
        }

        let header_row = || {
            div()
                .flex()
                .items_center()
                .h(px(36.0))
                .mx(px(8.0))
                .mt(px(8.0))
                .mb(px(4.0))
                .px(px(14.0))
                .rounded(px(999.0))
                .bg(t.pane)
                .gap(px(10.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.muted)
                .child(div().flex_1().child("KIND"))
                .children(["RESOURCE", "SHORT NAMES", "SCOPE"].into_iter().zip(widths).map(|(label, w)| {
                    div()
                        .relative()
                        .w(px(w))
                        .flex_shrink_0()
                        .child(label)
                        .child(crate::columns::grip(TABLE, label, crate::columns::Edge::Left, &t, cx))
                }))
        };
        let body = if empty && self.kb.discovering {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(header_row())
                .child(super::table::table_skeleton(
                    &[(0, "", widths[0]), (1, "", widths[1]), (2, "", widths[2])],
                    window,
                    cx,
                ))
                .into_any_element()
        } else if empty {
            let (icon, title, line): (&str, &str, Option<String>) = if let Some(e) = &self.kb.discovery_error {
                ("alert-triangle", "Discovery failed", Some(e.clone()))
            } else {
                ("search", "No kinds match", None)
            };
            widgets::empty_state(icon, title, line.map(Into::into), None, &t).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                // Column header, styled like the resource table's.
                .child(header_row())
                .when(!self.kb.warnings.is_empty(), |d| {
                    d.child(
                        div()
                            .px(px(18.0))
                            .pb(px(4.0))
                            .child(widgets::error_line(format!(
                                "Skipped {} unavailable API group{}: {}",
                                self.kb.warnings.len(),
                                if self.kb.warnings.len() == 1 { "" } else { "s" },
                                self.kb.warnings.join("; ")
                            ))),
                    )
                })
                .child(
                    div()
                        .id("api-res-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .pb(px(8.0))
                        .children(group_els),
                )
                .into_any_element()
        };

        widgets::list_page(header, body, &t)
    }

    fn render_api_kind_row(&self, k: &ApiKind, widths: [f32; 3], cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let builtin = k.builtin_view();
        let icon = builtin.map(|b| b.icon()).unwrap_or("table");
        let kind = k.clone();
        let active = self.active_kind == qubit_kube::ResourceKind::Dynamic
            && self.kb.active.as_ref() == Some(k);
        widgets::list_row(
            gpui::ElementId::Name(format!("api-kind-{}", k.key()).into()),
            &t,
        )
        .h(px(34.0))
        .cursor_pointer()
        .when(active, |d| d.bg(t.pane))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.kb_open_api_kind(kind.clone(), cx);
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(qubit_glyph(
                    icon,
                    14.0,
                    if builtin.is_some() {
                        t.ink_soft
                    } else {
                        t.muted
                    },
                ))
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.ink)
                        .child(k.kind.clone()),
                ),
        )
        .child(
            div()
                .w(px(widths[0]))
                .flex_shrink_0()
                .truncate()
                .font_family(FONT_MONO)
                .text_size(px(11.5))
                .text_color(t.muted)
                .child(k.plural.clone()),
        )
        .child(
            div()
                .w(px(widths[1]))
                .flex_shrink_0()
                .overflow_hidden()
                .child(widgets::chips(&k.short_names, 3, &t)),
        )
        .child(
            div()
                .w(px(widths[2]))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(if k.namespaced {
                    "Namespaced"
                } else {
                    "Cluster"
                }),
        )
    }
}
