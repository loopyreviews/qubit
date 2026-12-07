//! Argo CD view: every Application is a raised pastel block coloured by its state, enclosed in a
//! rounded group (ApplicationSet, app-of-apps children, or project). Dashed lines run from a parent
//! app to the groups it manages. Clicking a block opens it in the inspector.

use crate::workspace::Workspace;
use gpui::{
    BoxShadow, Bounds, Context, FontWeight, Hsla, PathBuilder, Pixels, Point, SharedString, Window, canvas,
    div, linear_color_stop, linear_gradient, point, prelude::*, px as gpx,
};
use qubit_kube::ResourceKind;
use qubit_kube::argo::{
    self, ArgoApp, ArgoGroupKey, ArgoHealth, ArgoSourceKind, ArgoSync, ArgoTone, Rect,
};
use qubit_ui::{FONT_MONO, FONT_SANS, QubitTheme, alpha, hex, mix, qubit_icon, qubit_pane, spx as px};

/// A block's pastel colours: the face's light and deeper stops, the slab side below it, and the
/// deep same-hue ink its text uses.
struct Tone {
    face_hi: Hsla,
    face_lo: Hsla,
    side: Hsla,
    ink: Hsla,
}

fn tone_colors(tone: ArgoTone) -> Tone {
    let (face_hi, face_lo, side, ink) = match tone {
        ArgoTone::Mint => (0xd9fbea, 0xa9ecca, 0x7fd5ac, 0x1c5a40),
        ArgoTone::Blue => (0xe1effc, 0xb7d8f6, 0x8dbfeb, 0x1d4f8f),
        ArgoTone::Peach => (0xffead6, 0xffc8a2, 0xf4a77c, 0x7a3816),
        ArgoTone::Red => (0xffe3e0, 0xffbdb6, 0xf2968d, 0x7c2620),
        ArgoTone::Slate => (0xe9eff7, 0xc9d7e9, 0xa7bad3, 0x2b4060),
        ArgoTone::Glass => (0xf4f4f8, 0xdcdce8, 0xbdbdd0, 0x3c3c55),
    };
    Tone { face_hi: hex(face_hi), face_lo: hex(face_lo), side: hex(side), ink: hex(ink) }
}

fn source_icon(kind: ArgoSourceKind) -> &'static str {
    match kind {
        ArgoSourceKind::Helm => "helm",
        ArgoSourceKind::Kustomize => "layers",
        ArgoSourceKind::Directory => "file-code",
    }
}

const BLOCK_RADIUS: f32 = 20.0;
/// How far the slab's side shows below the face.
const DEPTH: f32 = 9.0;

impl Workspace {
    pub(crate) fn render_argo(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let all = self.snapshot.rows(ResourceKind::ArgoApps);
        // The apps arrive with the second stage of a cluster load.
        let pending = !self.snapshot.resources.contains_key(&ResourceKind::ArgoApps) && (self.loading || self.fetching);
        let ns = self.selected_namespace.as_deref();
        let apps: Vec<ArgoApp> = all
            .iter()
            .filter(|r| r.matches_filter(self.filter_query.trim(), ns))
            .map(|r| argo::parse_app(&r.raw_json))
            .collect();
        let shown = apps.len();

        let count = |f: &dyn Fn(&ArgoApp) -> bool| apps.iter().filter(|a| f(a)).count();
        let summary = [
            (count(&|a| a.sync == ArgoSync::Synced), "Synced", t.ok),
            (count(&|a| a.sync == ArgoSync::OutOfSync), "OutOfSync", t.warn),
            (count(&|a| a.health == ArgoHealth::Progressing), "Progressing", t.blue),
            (count(&|a| a.health == ArgoHealth::Degraded), "Degraded", t.err),
            (count(&|a| a.health == ArgoHealth::Missing), "Missing", t.accent),
        ];

        let graph = argo::build_graph(apps);
        let layout = argo::layout(&graph);
        let selected = self.selected_uid.clone();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .flex_wrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(21.0))
                            .line_height(px(26.0))
                            .text_color(t.ink)
                            .child(ResourceKind::ArgoApps.label()),
                    )
                    .when(!pending, |d| d.child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .child(if shown == all.len() {
                                shown.to_string()
                            } else {
                                format!("{shown} / {}", all.len())
                            }),
                    ))
                    .children(summary.into_iter().filter(|(n, _, _)| *n > 0).map(
                        |(n, label, color)| {
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(999.0))
                                .bg(color)
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(11.0))
                                .line_height(px(14.0))
                                .text_color(hex(0xffffff))
                                .child(format!("{n} {label}"))
                        },
                    ))
                    .when_some(self.selected_namespace.clone(), |d, ns| {
                        d.child(
                            div()
                                .id("argo-clear-ns")
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(9.0))
                                .py(px(2.5))
                                .rounded(px(999.0))
                                .bg(t.card)
                                .font_family(FONT_SANS)
                                .text_size(px(11.5))
                                .text_color(t.ink)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.pill_secondary_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected_namespace = None;
                                    cx.notify();
                                }))
                                .child(format!("ns:{ns}"))
                                .child(qubit_icon("x", 11.0, t.muted)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .w(px(240.0))
                    .h(px(32.0))
                    .px(px(11.0))
                    .rounded(px(999.0))
                    .bg(t.card)
                    .child(qubit_icon("search", 13.0, t.muted))
                    .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
                    .when(!self.filter_query.is_empty(), |d| {
                        d.child(
                            div()
                                .id("argo-clear-filter")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.filter_query.clear();
                                    this.filter_input.update(cx, |i, cx| i.clear(cx));
                                    cx.notify();
                                }))
                                .child(qubit_icon("x", 12.0, t.muted)),
                        )
                    }),
            );

        let body = if graph.groups.is_empty() && pending {
            // Groups of app blocks, like the graph that's coming.
            let c = qubit_ui::bone_color(&t);
            let group = |n: usize, seed: usize| {
                div()
                    .w(px(280.0))
                    .flex_shrink_0()
                    .p(px(14.0))
                    .rounded(px(24.0))
                    .bg(alpha(t.ink, if t.is_dark() { 0.035 } else { 0.025 }))
                    .border_1()
                    .border_color(t.rule)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().h(px(22.0)).flex().items_center().gap(px(7.0)).child(qubit_ui::bone(13.0, 13.0, c).rounded(px(4.0))).child(qubit_ui::bone(110.0, 9.0, c)))
                    .children((0..n).map(move |i| {
                        div()
                            .h(px(62.0))
                            .px(px(14.0))
                            .rounded(px(20.0))
                            .bg(t.card)
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(qubit_ui::bone(22.0, 22.0, c).rounded(px(6.0)))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.0))
                                    .child(qubit_ui::bone_rel(qubit_ui::bone_width(seed + i) * 0.9, 9.0, c))
                                    .child(qubit_ui::bone_rel(0.35, 7.0, c)),
                            )
                    }))
            };
            qubit_ui::skeleton(window, cx)
                .flex_1()
                .p(px(18.0))
                .flex()
                .items_start()
                .gap(px(44.0))
                .child(group(3, 0))
                .child(group(2, 3))
                .child(group(4, 5))
                .into_any_element()
        } else if graph.groups.is_empty() {
            let (title, line) = if all.is_empty() {
                ("No Argo CD apps", "This cluster has no Argo CD Applications.")
            } else {
                ("No matches", "No app matches this filter.")
            };
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(qubit_icon("hierarchy-2", 28.0, t.muted))
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(15.0))
                        .text_color(t.ink)
                        .child(title),
                )
                .when(!line.is_empty(), |d| {
                    d.child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .child(line),
                    )
                })
                .into_any_element()
        } else {
            let edges: Vec<((f32, f32), (f32, f32))> =
                layout.edges.iter().map(|e| (e.from, e.to)).collect();
            // Opaque, so lines that share a trunk don't stack darker where they overlap.
            let edge_color = mix(t.muted, t.pane, 0.3);

            let mut content = div()
                .relative()
                .w(px(layout.width))
                .h(px(layout.height))
                // Parent → group links, drawn under everything else.
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds: Bounds<Pixels>, _, window, _| {
                            let scale = f32::from(window.rem_size()) / 16.0;
                            let at = |(x, y): (f32, f32)| {
                                Point::new(
                                    bounds.origin.x + gpx(x * scale),
                                    bounds.origin.y + gpx(y * scale),
                                )
                            };
                            // Each link leaves its parent block, runs to a trunk halfway across
                            // the column gap, and turns into its group. Siblings share the start
                            // and the trunk, so their dashes land on top of each other as one line.
                            let r = 10.0;
                            for &(from, to) in &edges {
                                let trunk_x = edges
                                    .iter()
                                    .filter(|(f, _)| *f == from)
                                    .map(|(_, t)| t.0)
                                    .fold(f32::MAX, f32::min);
                                let mid = from.0 + (trunk_x - from.0) / 2.0;
                                let dy = to.1 - from.1;
                                let mut b = PathBuilder::stroke(gpx(1.5 * scale))
                                    .dash_array(&[gpx(5.0 * scale), gpx(4.0 * scale)]);
                                b.move_to(at(from));
                                if dy.abs() < r * 2.0 {
                                    b.line_to(at((mid, from.1)));
                                    b.line_to(at((mid, to.1)));
                                } else {
                                    let sy = dy.signum();
                                    b.line_to(at((mid - r, from.1)));
                                    b.curve_to(at((mid, from.1 + sy * r)), at((mid, from.1)));
                                    b.line_to(at((mid, to.1 - sy * r)));
                                    b.curve_to(at((mid + r, to.1)), at((mid, to.1)));
                                }
                                b.line_to(at(to));
                                if let Ok(path) = b.build() {
                                    window.paint_path(path, edge_color);
                                }
                                for (p, r) in [(from, 3.0), (to, 3.5)] {
                                    let c = at(p);
                                    let mut dot = PathBuilder::fill();
                                    dot.add_polygon(
                                        &(0..16)
                                            .map(|i| {
                                                let a = i as f32 / 16.0 * std::f32::consts::TAU;
                                                Point::new(
                                                    c.x + gpx(a.cos() * r * scale),
                                                    c.y + gpx(a.sin() * r * scale),
                                                )
                                            })
                                            .collect::<Vec<_>>(),
                                        true,
                                    );
                                    if let Ok(path) = dot.build() {
                                        window.paint_path(path, edge_color);
                                    }
                                }
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                );

            for gl in &layout.groups {
                let g = &graph.groups[gl.group];
                content = content.child(group_frame(&g.key, g.apps.len(), gl.rect, &t));
            }
            for gl in &layout.groups {
                let g = &graph.groups[gl.group];
                for (app, rect) in g.apps.iter().zip(&gl.blocks) {
                    let is_selected = selected.as_deref() == Some(app.uid.as_str());
                    let uid = app.uid.clone();
                    content = content.child(
                        app_block(app, *rect, is_selected, &t, window, cx).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.select_resource_by_uid(&uid, window, cx);
                                cx.notify();
                            },
                        )),
                    );
                }
            }

            div()
                .id("argo-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .child(content)
                .into_any_element()
        };

        qubit_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            .child(header)
            .child(body)
    }
}

/// The rounded rectangle that encloses one group, with its name and size on top.
fn group_frame(key: &ArgoGroupKey, count: usize, r: Rect, t: &QubitTheme) -> impl IntoElement {
    let icon = match key {
        ArgoGroupKey::AppSet(_) => "stack-2",
        ArgoGroupKey::Children(_) => "hierarchy-2",
        ArgoGroupKey::Project(_) => "folder",
    };
    div()
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.w))
        .h(px(r.h))
        .rounded(px(24.0))
        .bg(alpha(t.ink, if t.is_dark() { 0.035 } else { 0.025 }))
        .border_1()
        .border_color(t.rule)
        .child(
            div()
                .h(px(argo::GROUP_HEADER))
                .px(px(16.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(qubit_icon(icon, 13.0, t.muted))
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.5))
                        .text_color(t.ink)
                        .truncate()
                        .child(SharedString::from(key.name().to_string())),
                )
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(count.to_string()),
                ),
        )
}

/// One app as a raised pastel slab: a glossy face over a deeper pastel side of the same hue,
/// with a soft shadow in that hue under it. Coloured by [`ArgoApp::tone`].
fn app_block(
    app: &ArgoApp,
    r: Rect,
    selected: bool,
    t: &QubitTheme,
    window: &mut Window,
    _cx: &mut Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    let tone = tone_colors(app.tone());
    let ink = tone.ink;
    let ink_soft = alpha(ink, 0.72);
    let white = hex(0xffffff);
    let face_h = r.h - DEPTH;
    let scale = f32::from(window.rem_size()) / 16.0;
    let shadow = BoxShadow {
        inset: false,
        color: if t.is_dark() { alpha(hex(0x000000), 0.55) } else { alpha(tone.side, 0.55) },
        offset: point(gpx(0.0), gpx(12.0 * scale)),
        blur_radius: gpx(22.0 * scale),
        spread_radius: gpx(-6.0 * scale),
    };

    let sync_label: SharedString = match app.operation.as_deref() {
        Some("Running") | Some("Terminating") => "Syncing".into(),
        Some("Failed") | Some("Error") => "Sync failed".into(),
        _ => app.sync.label().into(),
    };
    let badge = |label: SharedString| {
        div()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(999.0))
            .bg(alpha(white, 0.78))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::BOLD)
            .text_size(px(10.5))
            .line_height(px(13.0))
            .text_color(ink)
            .flex_shrink_0()
            .child(label)
    };
    // Only the namespace gives way when the line is tight; the revision and count stay whole.
    let meta = |icon: &'static str, text: String, mono: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(3.0))
            .min_w_0()
            .when(mono || text.len() < 5, |d| d.flex_shrink_0())
            .child(qubit_icon(icon, 11.0, ink_soft))
            .child(
                div()
                    .font_family(if mono { FONT_MONO } else { FONT_SANS })
                    .text_size(px(11.0))
                    .line_height(px(14.0))
                    .text_color(ink_soft)
                    .truncate()
                    .child(text),
            )
    };
    let source = if app.path.is_empty() {
        app.repo.clone()
    } else {
        format!("{}/{}", app.repo, app.path.trim_start_matches('/'))
    };

    div()
        .id(SharedString::from(format!("argo-app-{}", app.uid)))
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.w))
        .h(px(r.h))
        .cursor_pointer()
        .group("argo-block")
        .when(selected, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(-4.0))
                    .top(px(-4.0))
                    .w(px(r.w + 8.0))
                    .h(px(r.h + 8.0))
                    .rounded(px(BLOCK_RADIUS + 4.0))
                    .border_2()
                    .border_color(t.ink),
            )
        })
        // Side: the slab's deeper pastel edge showing below the face, and its shadow.
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(DEPTH))
                .w(px(r.w))
                .h(px(face_h))
                .rounded(px(BLOCK_RADIUS))
                .shadow(vec![shadow])
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(tone.side, 0.55),
                    linear_color_stop(mix(tone.side, tone.ink, 0.12), 1.0),
                )),
        )
        // Face
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .w(px(r.w))
                .h(px(face_h))
                .rounded(px(BLOCK_RADIUS))
                .overflow_hidden()
                .bg(linear_gradient(
                    160.0,
                    linear_color_stop(tone.face_hi, 0.0),
                    linear_color_stop(tone.face_lo, 1.0),
                ))
                .border_1()
                .border_color(alpha(white, 0.7))
                // Gloss across the top, like light on a keycap.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(r.w))
                        .h(px(face_h * 0.6))
                        .rounded_t(px(BLOCK_RADIUS))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(alpha(white, 0.55), 0.0),
                            linear_color_stop(alpha(white, 0.0), 1.0),
                        )),
                )
                // A little shade toward the bottom edge, so the face reads as rounded.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .w(px(r.w))
                        .h(px(face_h * 0.35))
                        .rounded_b(px(BLOCK_RADIUS))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(alpha(tone.side, 0.0), 0.0),
                            linear_color_stop(alpha(tone.side, 0.28), 1.0),
                        )),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(r.w))
                        .h(px(face_h))
                        .rounded(px(BLOCK_RADIUS))
                        .bg(alpha(white, 0.0))
                        .group_hover("argo-block", |s| s.bg(alpha(white, 0.18))),
                )
                .child(
                    div()
                        .relative()
                        .size_full()
                        .px(px(12.0))
                        .pt(px(10.0))
                        .pb(px(10.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(qubit_icon(source_icon(app.source_kind), 15.0, ink))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_family(FONT_SANS)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(14.0))
                                                .line_height(px(18.0))
                                                .text_color(ink)
                                                .truncate()
                                                .child(SharedString::from(app.name.clone())),
                                        )
                                        .when(app.auto_sync, |d| {
                                            d.child(qubit_icon("refresh", 12.0, ink_soft))
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.5))
                                        .line_height(px(14.0))
                                        .text_color(ink_soft)
                                        .truncate()
                                        .child(source),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(meta(
                                    "arrow-right",
                                    if app.dest_namespace.is_empty() {
                                        app.dest_cluster.clone()
                                    } else {
                                        app.dest_namespace.clone()
                                    },
                                    false,
                                ))
                                .when(!app.revision.is_empty(), |d| {
                                    d.child(meta("tag", app.revision.clone(), true))
                                })
                                .child(meta("cube", app.resource_count.to_string(), false)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(badge(sync_label))
                                .child(badge(app.health.label().into()))
                                .child(div().flex_1())
                                .when_some(app.synced_ago.clone(), |d, ago| {
                                    d.child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(10.5))
                                            .text_color(ink_soft)
                                            .child(ago),
                                    )
                                }),
                        ),
                ),
        )
}
