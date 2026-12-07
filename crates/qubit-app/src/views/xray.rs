//! Xray: trees of related resources (Deployment → ReplicaSets → Pods → containers and the
//! ConfigMaps, Secrets, PVCs and ServiceAccount they use; Service → Pods and Endpoints; Ingress →
//! Services …), coloured by health. Clicking a node opens it in the inspector.

use crate::ssh::widgets;
use crate::workspace::Workspace;
use gpui::{Context, FontWeight, Hsla, SharedString, Window, div, prelude::*};
use qubit_kube::filter::TableFilter;
use qubit_kube::xray::{self as kx, Health, XrayNode};
use qubit_ui::{
    QubitTheme, Transition, alpha, qubit_glyph, qubit_icon, spx as px, tween, tween_from,
};
use std::rc::Rc;

const INDENT: f32 = 22.0;

pub(crate) fn health_color(h: Health, t: &QubitTheme) -> Hsla {
    match h {
        Health::Ok => t.ok,
        Health::Warn => t.warn,
        Health::Error => t.err,
        Health::Neutral => t.muted,
    }
}

/// One row of the flattened tree, owned so the virtualized list can draw any row on demand.
pub(crate) struct XrayRow {
    depth: usize,
    path: String,
    collapsed: bool,
    has_children: bool,
    kind: qubit_kube::ResourceKind,
    kind_label: &'static str,
    icon: &'static str,
    name: SharedString,
    namespace: Option<SharedString>,
    status: SharedString,
    /// A root's colour is its subtree's worst health.
    shown_health: Health,
    health: Health,
    missing: bool,
    uid: Option<String>,
    /// For roots: how many things hang under it.
    descendants: usize,
}

/// The rows to draw and the header's counts, rebuilt only when the tree, the filter or what's
/// collapsed changes (never per frame).
pub(crate) struct XrayFlat {
    rows: Vec<XrayRow>,
    roots: usize,
    forest_len: usize,
    issues: usize,
}

fn flatten(
    nodes: &[XrayNode],
    depth: usize,
    parent: &str,
    collapsed: &std::collections::HashSet<String>,
    out: &mut Vec<XrayRow>,
) {
    for n in nodes {
        let path = format!("{parent}>{}", n.key());
        let is_collapsed = collapsed.contains(&path);
        let is_root = depth == 0;
        out.push(XrayRow {
            depth,
            path: path.clone(),
            collapsed: is_collapsed,
            has_children: !n.children.is_empty(),
            kind: n.kind,
            kind_label: n.kind_label,
            icon: node_icon(n),
            name: n.name.clone().into(),
            namespace: n.namespace.clone().map(Into::into),
            status: n.status.clone().into(),
            shown_health: if is_root { n.worst() } else { n.health },
            health: n.health,
            missing: n.missing,
            uid: n.uid.clone(),
            descendants: if is_root { n.count() - 1 } else { 0 },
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

    /// The flattened, filtered rows, cached until the tree, filter or collapsed set changes.
    /// When they change, the list is told its new length.
    fn xray_flat(&self) -> (Rc<XrayFlat>, Rc<Vec<XrayNode>>) {
        let forest = self.xray_forest();
        let key = (
            self.snapshot_gen,
            self.kb.xray_root,
            self.selected_namespace.clone(),
            self.filter_query.clone(),
            self.kb.xray_collapsed_gen,
        );
        if let Some((k, flat)) = self.kb.xray_flat.borrow().as_ref()
            && *k == key
        {
            return (flat.clone(), forest);
        }
        let tf = TableFilter::parse(&self.filter_query);
        let rows_by_uid: std::collections::HashMap<&str, &qubit_kube::ResourceRow> = if tf.is_empty() {
            Default::default()
        } else {
            self.snapshot.rows(self.kb.xray_root).iter().map(|r| (r.uid.as_str(), r)).collect()
        };
        let roots: Vec<&XrayNode> = forest
            .iter()
            .filter(|n| {
                if tf.is_empty() {
                    return true;
                }
                match n.uid.as_deref().and_then(|u| rows_by_uid.get(u)) {
                    Some(row) => tf.matches(row, None),
                    None => n.name.contains(&tf.text),
                }
            })
            .collect();
        let issues = roots.iter().filter(|n| matches!(n.worst(), Health::Warn | Health::Error)).count();
        let mut rows = Vec::new();
        for n in &roots {
            flatten(std::slice::from_ref(*n), 0, "", &self.kb.xray_collapsed, &mut rows);
        }
        let flat = Rc::new(XrayFlat { roots: roots.len(), forest_len: forest.len(), issues, rows });
        // Same root, namespace and filter (a live refresh, a node expanded): keep the scroll
        // position. Anything else is a new list and starts at the top.
        let same_view = self.kb.xray_flat.borrow().as_ref().is_some_and(|(k, _)| k.1 == key.1 && k.2 == key.2 && k.3 == key.3);
        let n = flat.rows.len();
        if same_view {
            let top = self.kb.xray_list.logical_scroll_top();
            self.kb.xray_list.reset(n);
            if n > 0 {
                self.kb.xray_list.scroll_to(gpui::ListOffset { item_ix: top.item_ix.min(n - 1), offset_in_item: top.offset_in_item });
            }
        } else {
            self.kb.xray_list.reset(n);
        }
        *self.kb.xray_flat.borrow_mut() = Some((key, flat.clone()));
        (flat, forest)
    }

    pub(crate) fn render_xray(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let (flat, forest) = self.xray_flat();
        let issues = flat.issues;

        let enter_p = tween_from(
            ("xray-in", self.kb.xray_root as usize),
            0.0,
            1.0,
            Transition::PANEL,
            window,
        );
        let count = if flat.roots == flat.forest_len {
            format!("{} {}", flat.roots, self.kb.xray_root.label())
        } else {
            format!(
                "{} / {} {}",
                flat.roots,
                flat.forest_len,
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
                    this.kb.xray_collapsed_gen += 1;
                },
                cx,
            )));

        let body = if flat.rows.is_empty() && (self.cluster_cold_loading() || self.kind_pending(self.kb.xray_root)) {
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
        } else if flat.rows.is_empty() {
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
            // Only the rows in view are built, so a cluster with thousands of objects scrolls
            // and repaints as quickly as a small one.
            gpui::list(
                self.kb.xray_list.clone(),
                cx.processor(move |this, ix, window, cx| this.render_xray_row(ix, p, window, cx)),
            )
            .flex_1()
            .min_h_0()
            .py(px(6.0))
            .into_any_element()
        };
        widgets::list_page(header, body, &t)
    }

    fn render_xray_row(&mut self, ix: usize, p: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = QubitTheme::of(cx);
        let Some(flat) = self.kb.xray_flat.borrow().as_ref().map(|(_, f)| f.clone()) else {
            return div().into_any_element();
        };
        let Some(n) = flat.rows.get(ix) else {
            return div().into_any_element();
        };
        let is_root = n.depth == 0;
        let has_children = n.has_children;
        let color = health_color(n.shown_health, &t);
        let selected = n.uid.is_some() && n.uid == self.selected_uid;
        let rot = tween(
            ("xray-chev", ix),
            if n.collapsed { 0.0 } else { 1.0 },
            Transition::MICRO,
            window,
        );
        let path_toggle = n.path.clone();
        let target = n.uid.clone().map(|u| (n.kind, u));
        let row = div()
            .id(("xray-row", ix))
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(if is_root { 34.0 } else { 28.0 }))
            .mx(px(6.0))
            .pl(px(10.0 + n.depth as f32 * INDENT))
            .pr(px(12.0))
            .rounded(px(9.0))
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
                                this.kb.xray_collapsed_gen += 1;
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
            .child(qubit_glyph(n.icon, if is_root { 14.0 } else { 13.0 }, t.muted))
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
                        .child(format!("{}", n.descendants)),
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
        // Roots sit a little apart from the tree above them.
        div()
            .when(is_root && ix > 0, |d| d.pt(px(4.0)))
            .child(widgets::row_settle(row, ix, p))
            .into_any_element()
    }
}

fn node_icon(n: &XrayNode) -> &'static str {
    match n.kind_label {
        "Container" | "InitContainer" => "box",
        _ => n.kind.icon(),
    }
}
