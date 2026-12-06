//! Xray: trees of related resources (Deployment → ReplicaSets → Pods → containers and the
//! ConfigMaps, Secrets, PVCs and ServiceAccount they use; Service → Pods and Endpoints; Ingress →
//! Services …), coloured by health. Clicking a node opens it in the inspector.

use crate::ssh::widgets;
use crate::workspace::Workspace;
use gpui::{Context, FontWeight, Hsla, Window, div, prelude::*};
use qubit_kube::filter::TableFilter;
use qubit_kube::xray::{self as kx, Health, XrayNode};
use qubit_ui::{
    QubitTheme, Transition, alpha, qubit_glyph, qubit_icon, spx as px, tween, tween_from,
};
use std::rc::Rc;

const INDENT: f32 = 22.0;
/// Rows drawn at most (huge clusters stay responsive; the filter narrows it down).
const MAX_ROWS: usize = 2500;

pub(crate) fn health_color(h: Health, t: &QubitTheme) -> Hsla {
    match h {
        Health::Ok => t.ok,
        Health::Warn => t.warn,
        Health::Error => t.err,
        Health::Neutral => t.muted,
    }
}

struct Flat<'a> {
    node: &'a XrayNode,
    depth: usize,
    path: String,
    collapsed: bool,
}

fn flatten<'a>(
    nodes: &'a [XrayNode],
    depth: usize,
    parent: &str,
    collapsed: &std::collections::HashSet<String>,
    out: &mut Vec<Flat<'a>>,
) {
    for n in nodes {
        if out.len() >= MAX_ROWS {
            return;
        }
        let path = format!("{parent}>{}", n.key());
        let is_collapsed = collapsed.contains(&path);
        out.push(Flat {
            node: n,
            depth,
            path: path.clone(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            flatten(&n.children, depth + 1, &path, collapsed, out);
        }
    }
}

impl Workspace {
    /// The forest for the current root kind and namespace, cached per snapshot.
    fn xray_forest(&self) -> Rc<Vec<XrayNode>> {
        let key = (
            self.snapshot_gen,
            self.kb.xray_root,
            self.selected_namespace.clone(),
        );
        if let Some((k, forest)) = self.kb.xray_cache.borrow().as_ref()
            && *k == key
        {
            return forest.clone();
        }
        let forest = Rc::new(kx::build(
            &self.snapshot,
            self.kb.xray_root,
            self.selected_namespace.as_deref(),
        ));
        *self.kb.xray_cache.borrow_mut() = Some((key, forest.clone()));
        forest
    }

    pub(crate) fn render_xray(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let forest = self.xray_forest();
        let tf = TableFilter::parse(&self.filter_query);
        let root_rows = self.snapshot.rows(self.kb.xray_root);
        let roots: Vec<XrayNode> = forest
            .iter()
            .filter(|n| {
                if tf.is_empty() {
                    return true;
                }
                match n
                    .uid
                    .as_deref()
                    .and_then(|u| root_rows.iter().find(|r| r.uid == u))
                {
                    Some(row) => tf.matches(row, None),
                    None => n.name.contains(&tf.text),
                }
            })
            .cloned()
            .collect();
        let issues = roots
            .iter()
            .filter(|n| matches!(n.worst(), Health::Warn | Health::Error))
            .count();
        let mut flat = Vec::new();
        flatten(&roots, 0, "", &self.kb.xray_collapsed, &mut flat);
        let truncated = flat.len() >= MAX_ROWS;

        let enter_p = tween_from(
            ("xray-in", self.kb.xray_root as usize),
            0.0,
            1.0,
            Transition::PANEL,
            window,
        );
        let count = if roots.len() == forest.len() {
            format!("{} {}", roots.len(), self.kb.xray_root.label())
        } else {
            format!(
                "{} / {} {}",
                roots.len(),
                forest.len(),
                self.kb.xray_root.label()
            )
        };
        let header = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(widgets::page_header(
                "Xray",
                (!self.cluster_cold_loading()).then_some(count),
                enter_p,
                [
                    (issues > 0).then(|| {
                        widgets::badge(
                            format!("{issues} need attention"),
                            widgets::yellow(),
                            qubit_ui::hex(0x111111),
                            Some("alert-triangle"),
                        )
                        .into_any_element()
                    }),
                    self.kb_ns_chip(cx),
                    Some(self.kb_search_field(240.0, cx)),
                ]
                .into_iter()
                .flatten()
                .collect(),
                &t,
            ))
            .child(div().flex().child(self.kb_segmented(
                "xray-root",
                &kx::XRAY_ROOTS.map(|k| (k, k.label())),
                self.kb.xray_root,
                |this, k, _| {
                    this.kb.xray_root = k;
                    this.kb.xray_collapsed.clear();
                },
                cx,
            )));

        let body = if flat.is_empty() && self.cluster_cold_loading() {
            // A tree in outline: owners, then what they own, indented like the real rows.
            const DEPTH: [usize; 14] = [0, 1, 2, 2, 1, 2, 0, 1, 2, 0, 1, 2, 2, 0];
            let c = qubit_ui::bone_color(&t);
            qubit_ui::skeleton(window, cx)
                .flex()
                .flex_col()
                .py(px(6.0))
                .children(DEPTH.iter().enumerate().map(|(i, d)| {
                    div()
                        .h(px(32.0))
                        .mx(px(6.0))
                        .pl(px(10.0 + 20.0 * *d as f32))
                        .pr(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .opacity(qubit_ui::row_fade(i, DEPTH.len()))
                        .child(qubit_ui::bone(14.0, 14.0, c).rounded(px(4.0)))
                        .child(qubit_ui::bone(160.0 * qubit_ui::bone_width(i) + 60.0, 9.0, c))
                        .child(div().flex_1())
                        .child(qubit_ui::bone(54.0, 16.0, c).rounded(px(999.0)))
                }))
                .into_any_element()
        } else if flat.is_empty() {
            let title = if forest.is_empty() {
                format!("No {}", self.kb.xray_root.label())
            } else {
                "Nothing matches".to_string()
            };
            widgets::empty_state("hierarchy-2", title, None, None, &t).into_any_element()
        } else {
            let p = tween_from(
                ("xray-rows", self.kb.xray_root as usize),
                0.0,
                1.0,
                Transition::PANEL,
                window,
            );
            div()
                .id("xray-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .py(px(6.0))
                .children(
                    flat.into_iter()
                        .enumerate()
                        .map(|(ix, f)| self.render_xray_row(ix, f, p, window, cx)),
                )
                .when(truncated, |d| {
                    d.child(
                        div()
                            .px(px(18.0))
                            .py(px(10.0))
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child(format!(
                                "Showing the first {MAX_ROWS} nodes. Filter to narrow it down."
                            )),
                    )
                })
                .into_any_element()
        };
        widgets::list_page(header, body, &t)
    }

    fn render_xray_row(
        &self,
        ix: usize,
        f: Flat<'_>,
        p: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = QubitTheme::of(cx);
        let n = f.node;
        let is_root = f.depth == 0;
        let has_children = !n.children.is_empty();
        let color = health_color(if is_root { n.worst() } else { n.health }, &t);
        let selected = n.uid.is_some() && n.uid == self.selected_uid;
        let rot = tween(
            ("xray-chev", ix),
            if f.collapsed { 0.0 } else { 1.0 },
            Transition::MICRO,
            window,
        );
        let path_toggle = f.path.clone();
        let target = n.uid.clone().map(|u| (n.kind, u));
        let row = div()
            .id(("xray-row", ix))
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(if is_root { 34.0 } else { 28.0 }))
            .mx(px(6.0))
            .pl(px(10.0 + f.depth as f32 * INDENT))
            .pr(px(12.0))
            .rounded(px(9.0))
            .when(is_root && ix > 0, |d| d.mt(px(4.0)))
            .when(selected, |d| d.bg(t.pane))
            .when(!selected, |d| d.hover(|s| s.bg(t.hover)))
            .when(target.is_some(), |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some((kind, uid)) = &target {
                    this.kb_inspect(*kind, uid, window, cx);
                }
            }))
            // Expand / collapse
            .child(
                div()
                    .id(("xray-chev-btn", ix))
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .rounded(px(999.0))
                    .when(has_children, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(t.pill_secondary_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !this.kb.xray_collapsed.remove(&path_toggle) {
                                    this.kb.xray_collapsed.insert(path_toggle.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                qubit_icon("chevron-right", 11.0, t.muted).with_transformation(
                                    gpui::Transformation::rotate(gpui::radians(
                                        rot * std::f32::consts::FRAC_PI_2,
                                    )),
                                ),
                            )
                    }),
            )
            .child(widgets::status_dot(color, 7.0))
            .child(qubit_glyph(
                node_icon(n),
                if is_root { 14.0 } else { 13.0 },
                t.muted,
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .text_color(t.muted)
                    .child(n.kind_label),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(if is_root { 13.0 } else { 12.5 }))
                    .font_weight(if is_root {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if n.missing { t.err } else { t.ink })
                    .child(n.name.clone()),
            )
            .when(is_root && self.selected_namespace.is_none(), |d| {
                d.when_some(n.namespace.clone(), |d, ns| d.child(widgets::chip(ns, &t)))
            })
            .when(is_root && has_children, |d| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(alpha(t.muted, 0.8))
                        .child(format!("{}", n.count() - 1)),
                )
            })
            .child(div().flex_1())
            .when(n.missing, |d| {
                d.child(widgets::badge(
                    "MISSING",
                    widgets::red(),
                    gpui::white(),
                    None,
                ))
            })
            .when(!n.missing && !n.status.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .max_w(px(260.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(if matches!(n.health, Health::Error | Health::Warn) {
                                    health_color(n.health, &t)
                                } else {
                                    t.muted
                                })
                                .child(n.status.clone()),
                        ),
                )
            });
        widgets::row_settle(row, ix, p).into_any_element()
    }
}

fn node_icon(n: &XrayNode) -> &'static str {
    match n.kind_label {
        "Container" | "InitContainer" => "box",
        _ => n.kind.icon(),
    }
}
