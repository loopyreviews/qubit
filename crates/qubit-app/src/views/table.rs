//! Blazing-fast virtualized Kubernetes resource table using GPUI `uniform_list`.
//! Handles thousands of Pods/Events/CRDs at 120fps with Qubit pill filters, sorting, and status pills.

use crate::workspace::{SortColumn, Workspace};
use gpui::{
    Context, FontWeight, SharedString, Transformation, Window, div, prelude::*, radians,
    uniform_list,
};
use qubit_kube::ResourceRow;
use qubit_ui::{
    Ease, FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_pane, qubit_status_pill,
    spx as px, status_color, tween,
};

impl Workspace {
    pub(crate) fn render_resource_table(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let sort_dir_rot = tween(
            "sort-dir-rot",
            if self.sort_asc { 0.0 } else { 1.0 },
            Transition::MICRO,
            window,
        );
        // Casino slot-reel spin: each click spins 4 stops (one full cycle + next column) over 380ms
        let reel_target = (self.sort_spin_step * 4) as f32;
        let reel_pos = tween(
            "sort-casino-reel",
            reel_target,
            Transition::ms(380, Ease::SWIFT),
            window,
        );
        let reel_dist = (reel_target - reel_pos).abs();
        let blur_strength = (reel_dist / 1.1).clamp(0.0, 1.0).powf(0.55);
        let kind = self.active_kind;
        let all_columns = kind.columns();
        let inspector_open = self.selected_uid.is_some();
        // When the 520px right inspector is open, keep the highest-signal columns visible
        // (Namespace, Status/Type, Age) so nothing clips off-screen and every row stays crisp!
        let visible_cols: Vec<(usize, &'static str, f32)> = all_columns
            .iter()
            .enumerate()
            .filter(|(ci, (name, _))| {
                if !inspector_open {
                    true
                } else {
                    *ci == 0
                        || *name == "Status"
                        || *name == "Type"
                        || *name == "Ready"
                        || *name == "Age"
                        || *name == "Updated"
                }
            })
            .map(|(ci, (name, w))| {
                let adj_w = if inspector_open { (*w).min(118.0) } else { *w };
                (ci, *name, adj_w)
            })
            .collect();
        let filtered: Vec<ResourceRow> = self.filtered_rows();
        let total_all = self.snapshot.rows(kind).len();
        let shown_count = filtered.len();
        let selected_uid = self.selected_uid.clone();

        qubit_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            // Header toolbar: Editorial title + pill filter input + sort pills
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .flex_wrap()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(21.0))
                                    .line_height(px(26.0))
                                    .text_color(t.ink)
                                    .child(kind.label()),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child(if shown_count == total_all {
                                        format!("{total_all}")
                                    } else {
                                        format!("{shown_count} / {total_all}")
                                    }),
                            )
                            .when_some(self.selected_namespace.clone(), |d, ns| {
                                d.child(
                                    div()
                                        .id("clear-ns-chip")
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
                            .gap(px(8.0))
                            // Inline Qubit Pill Filter Input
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
                                                .id("clear-filter-btn")
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.filter_query.clear();
                                                    this.filter_input
                                                        .update(cx, |i, cx| i.clear(cx));
                                                    cx.notify();
                                                }))
                                                .child(qubit_icon("x", 12.0, t.muted)),
                                        )
                                    }),
                            )
                            // Rounded pill well with fully-rounded inner pills (zero square hover bleed!)
                            // + 120Hz motion-blurred casino slot-reel spin for Name / Status / Age
                            .child({
                                let row_h = 18.0f32;
                                let base_idx = reel_pos.floor() as isize;
                                let frac = reel_pos - reel_pos.floor();
                                let slot_label = |idx: isize| -> &'static str {
                                    match idx.rem_euclid(3) {
                                        0 => "Name",
                                        1 => "Status",
                                        _ => "Age",
                                    }
                                };
                                // Render 3 visible reel items around current fractional scroll position
                                let cur_lbl = slot_label(base_idx);
                                let next_lbl = slot_label(base_idx + 1);
                                let prev_lbl = slot_label(base_idx - 1);
                                // Dissolve crisp center glyph into a true 2D Gaussian + vertical motion-blur kernel while spinning
                                let sharp_alpha = (1.0 - blur_strength * 0.94).clamp(0.0, 1.0);

                                let render_reel_item = |lbl: &'static str, y_px: f32| {
                                    let mut slot = div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .top(px(y_px))
                                        .h(px(row_h))
                                        .flex()
                                        .items_center();

                                    if blur_strength > 0.02 {
                                        // 14-tap 2D Gaussian + vertical directional smear kernel
                                        let taps: &[(f32, f32, f32)] = &[
                                            (0.0, -7.0, 0.055),
                                            (-1.1, -5.0, 0.075),
                                            (1.1, -5.0, 0.075),
                                            (-0.8, -3.2, 0.095),
                                            (0.8, -3.2, 0.095),
                                            (-1.4, -1.4, 0.105),
                                            (1.4, -1.4, 0.105),
                                            (-1.4, 1.4, 0.105),
                                            (1.4, 1.4, 0.105),
                                            (-0.8, 3.2, 0.095),
                                            (0.8, 3.2, 0.095),
                                            (-1.1, 5.0, 0.075),
                                            (1.1, 5.0, 0.075),
                                            (0.0, 7.0, 0.055),
                                        ];
                                        for &(dx, dy, weight) in taps {
                                            slot = slot.child(
                                                div()
                                                    .absolute()
                                                    .left(px(dx * blur_strength))
                                                    .top(px(dy * blur_strength))
                                                    .h(px(row_h))
                                                    .flex()
                                                    .items_center()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(alpha(t.ink, weight * blur_strength))
                                                    .child(lbl),
                                            );
                                        }
                                    }

                                    if sharp_alpha > 0.02 {
                                        slot = slot.child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(alpha(t.ink, sharp_alpha))
                                                .child(lbl),
                                        );
                                    }
                                    slot
                                };

                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .p(px(2.0))
                                    .h(px(32.0))
                                    .rounded(px(999.0))
                                    .bg(t.pill_secondary)
                                    .child(
                                        div()
                                            .id("sort-field-btn")
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .h_full()
                                            .px(px(10.0))
                                            .rounded(px(999.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.pill_secondary_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sort_spin_step += 1;
                                                this.sort_col = match this.sort_col {
                                                    SortColumn::Name => SortColumn::Status,
                                                    SortColumn::Status => SortColumn::Age,
                                                    SortColumn::Age => SortColumn::Name,
                                                };
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .text_color(t.muted)
                                                    .child("Sort:"),
                                            )
                                            // Clipped casino reel viewport
                                            .child(
                                                div()
                                                    .relative()
                                                    .w(px(42.0))
                                                    .h(px(row_h))
                                                    .overflow_hidden()
                                                    .child(render_reel_item(
                                                        prev_lbl,
                                                        (-1.0 - frac) * row_h,
                                                    ))
                                                    .child(render_reel_item(
                                                        cur_lbl,
                                                        -frac * row_h,
                                                    ))
                                                    .child(render_reel_item(
                                                        next_lbl,
                                                        (1.0 - frac) * row_h,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("sort-dir-btn")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(28.0))
                                            .rounded(px(999.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.pill_secondary_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sort_asc = !this.sort_asc;
                                                cx.notify();
                                            }))
                                            .child(
                                                qubit_icon("arrow-up", 12.5, t.ink_soft)
                                                    .with_transformation(Transformation::rotate(
                                                        radians(sort_dir_rot * std::f32::consts::PI),
                                                    )),
                                            ),
                                    )
                            }),
                    ),
            )
            // Flat Card Table Surface (zero border, zero shadow)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(t.card)
                    .rounded(px(11.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    // Large Rounded Pill Column Header Bar
                    .child(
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
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.muted)
                                    .child("NAME"),
                            )
                            .children(visible_cols.iter().map(|(_, label, width)| {
                                div()
                                    .w(px(*width))
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.muted)
                                    .child(label.to_ascii_uppercase())
                            })),
                    )
                    // Virtualized Uniform List Body
                    .child(if filtered.is_empty() {
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .child(qubit_icon(kind.icon(), 26.0, t.muted))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(if self.loading {
                                        format!("Loading {}…", kind.label())
                                    } else {
                                        format!("No {} match this view", kind.label())
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child("Try clearing the namespace or search filter, or switch contexts with ⌘K."),
                            )
                            .into_any_element()
                    } else {
                        let rows = filtered;
                        let sel_uid = selected_uid;
                        let view_entity = cx.entity().clone();
                        let cols_for_list = visible_cols.clone();
                        uniform_list("resource-table-rows", rows.len(), move |range, _window, cx| {
                            let t = QubitTheme::of(cx);
                            range
                                .map(|ix| {
                                    let row = &rows[ix];
                                    let is_selected = sel_uid.as_deref() == Some(row.uid.as_str());
                                    let uid = row.uid.clone();
                                    let ent = view_entity.clone();

                                    let row_usage = row.usage;

                                    div()
                                        .w_full()
                                        .h(px(40.0))
                                        .px(px(8.0))
                                        .py(px(1.5))
                                        .child(
                                            div()
                                                .id(("tbl-row", ix))
                                                .w_full()
                                                .h_full()
                                                .flex()
                                                .items_center()
                                                .px(px(14.0))
                                                .gap(px(10.0))
                                                .rounded(px(9.0))
                                                .bg(if is_selected {
                                                    alpha(
                                                        t.violet,
                                                        if t.is_dark() { 0.14 } else { 0.08 },
                                                    )
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(if is_selected {
                                                        alpha(t.violet, 0.16)
                                                    } else {
                                                        t.hover
                                                    })
                                                })
                                                .on_click(move |_, window, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.select_resource_by_uid(
                                                            &uid, window, cx,
                                                        );
                                                    });
                                                })
                                                // Name cell (strict min_w_0 + flex_1 so columns align to the exact pixel!)
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .size(px(6.5))
                                                                .rounded(px(999.0))
                                                                .bg(status_color(&row.status, &t))
                                                                .flex_shrink_0(),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .font_family(FONT_SANS)
                                                                .font_weight(if is_selected {
                                                                    FontWeight::MEDIUM
                                                                } else {
                                                                    FontWeight::NORMAL
                                                                })
                                                                .text_size(px(13.0))
                                                                .text_color(t.ink)
                                                                .truncate()
                                                                .child(SharedString::from(
                                                                    row.name.clone(),
                                                                )),
                                                        ),
                                                )
                                                // Dynamic columns for this ResourceKind
                                                .children(cols_for_list.iter().map(
                                                    |(ci, col_name, width)| {
                                                        let val = row
                                                            .cells
                                                            .get(*ci)
                                                            .cloned()
                                                            .unwrap_or_else(|| "—".into());
                                                        let is_status_col = *col_name == "Status"
                                                            || *col_name == "Type";
                                                        let is_usage_col = *col_name == "Usage";
                                                        div()
                                                            .w(px(*width))
                                                            .flex_shrink_0()
                                                            .overflow_hidden()
                                                            .flex()
                                                            .items_center()
                                                            .child(if is_usage_col {
                                                                let u =
                                                                    row_usage.unwrap_or_default();
                                                                render_usage_bars(u, &t)
                                                                    .into_any_element()
                                                            } else if is_status_col
                                                                && !val.is_empty()
                                                                && val != "—"
                                                            {
                                                                qubit_status_pill(
                                                                    val.clone(),
                                                                    status_color(&val, &t),
                                                                    &t,
                                                                )
                                                                .into_any_element()
                                                            } else {
                                                                div()
                                                                    .w_full()
                                                                    .font_family(FONT_SANS)
                                                                    .text_size(px(12.5))
                                                                    .text_color(
                                                                        if *ci == 0
                                                                            && *col_name
                                                                                == "Namespace"
                                                                        {
                                                                            t.ink_soft
                                                                        } else {
                                                                            t.muted
                                                                        },
                                                                    )
                                                                    .truncate()
                                                                    .child(val)
                                                                    .into_any_element()
                                                            })
                                                    },
                                                )),
                                        )
                                })
                                .collect()
                        })
                        .size_full()
                        .track_scroll(self.table_scroll.clone())
                        .into_any_element()
                    }),
            )
    }
}

/// Three tightly packed stacked colored micro-bars (CPU, Disk, Memory) with aligned percentages.
fn render_usage_bars(u: qubit_kube::ResourceUsage, t: &QubitTheme) -> impl IntoElement {
    let cpu_col = if u.cpu_pct >= 88.0 { t.err } else { t.blue };
    let disk_col = if u.disk_pct >= 88.0 { t.err } else { t.amber };
    let mem_col = if u.mem_pct >= 88.0 { t.err } else { t.violet };

    let bar = |pct: f32, col: gpui::Hsla| {
        let ratio = if pct <= 0.001 {
            0.0
        } else {
            (pct / 100.0).clamp(0.05, 1.0)
        };
        div()
            .w_full()
            .h(px(3.5))
            .rounded(px(999.0))
            .bg(t.pill_secondary)
            .overflow_hidden()
            .when(ratio > 0.0, |d| {
                d.child(
                    div()
                        .h_full()
                        .w(gpui::relative(ratio))
                        .rounded(px(999.0))
                        .bg(col),
                )
            })
    };

    let pct_lbl = |pct: f32, col: gpui::Hsla| {
        let label = if pct <= 0.001 {
            "0%".to_string()
        } else if pct < 0.1 {
            "<1%".to_string()
        } else if pct < 1.0 {
            format!("{:.1}%", pct)
        } else {
            format!("{:.0}%", pct)
        };
        let txt_col = if pct <= 0.001 {
            alpha(t.muted, 0.55)
        } else if pct >= 88.0 {
            col
        } else {
            t.muted
        };
        div()
            .font_family(FONT_SANS)
            .text_size(px(9.5))
            .line_height(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(txt_col)
            .child(label)
    };

    let name_lbl = |text: &'static str| {
        div()
            .font_family(FONT_SANS)
            .text_size(px(9.5))
            .line_height(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.muted)
            .child(text)
    };

    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        // Left: Memory / Disk / CPU labels aligned 1:1 with each bar (pitch = 10.5px)
        .child(
            div()
                .w(px(38.0))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_start()
                .child(name_lbl("Memory"))
                .child(name_lbl("Disk"))
                .child(name_lbl("CPU")),
        )
        // Middle: 3 tightly stacked colored bars (pitch = 3.5 + 7.0 = 10.5px)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(bar(u.mem_pct, mem_col))
                .child(bar(u.disk_pct, disk_col))
                .child(bar(u.cpu_pct, cpu_col)),
        )
        // Right: 3 stacked percentages aligned 1:1 with each bar (pitch = 10.5px)
        .child(
            div()
                .w(px(28.0))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .child(pct_lbl(u.mem_pct, mem_col))
                .child(pct_lbl(u.disk_pct, disk_col))
                .child(pct_lbl(u.cpu_pct, cpu_col)),
        )
}
