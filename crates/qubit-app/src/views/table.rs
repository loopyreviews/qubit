//! Blazing-fast virtualized Kubernetes resource table using GPUI `uniform_list`.
//! Handles thousands of Pods/Events/CRDs at 120fps with Qubit pill filters, sorting, and status pills.

use crate::workspace::{
    ActivePopover, GroupBy, InspectorTab, SortColumn, TABLE_PAGE_SIZES, TableEntry, Workspace,
    format_count,
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, SharedString,
    Transformation, Window, div, prelude::*, radians, uniform_list,
};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    Ease, FONT_SANS, QubitTheme, Transition, alpha, qubit_glyph, qubit_icon, qubit_pane, qubit_status_pill,
    spx as px, status_color, tween, tween_from,
};

fn hash_group_key(s: &str) -> usize {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h as usize
}

/// Render a vertical motion-blur slot label (14-tap 2D Gaussian + vertical directional smear kernel).
fn render_motion_blur_label(
    lbl: &'static str,
    y_px: f32,
    row_h: f32,
    opacity_scale: f32,
    blur_strength: f32,
    t: &QubitTheme,
) -> impl IntoElement {
    let sharp_alpha = ((1.0 - blur_strength * 0.90) * opacity_scale).clamp(0.0, 1.0);
    let mut slot = div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(y_px))
        .h(px(row_h))
        .flex()
        .items_center();

    if blur_strength > 0.02 && opacity_scale > 0.02 {
        let taps: &[(f32, f32, f32)] = &[
            (0.0, -6.5, 0.055),
            (-1.0, -4.6, 0.075),
            (1.0, -4.6, 0.075),
            (-0.8, -2.8, 0.095),
            (0.8, -2.8, 0.095),
            (-1.2, -1.2, 0.105),
            (1.2, -1.2, 0.105),
            (-1.2, 1.2, 0.105),
            (1.2, 1.2, 0.105),
            (-0.8, 2.8, 0.095),
            (0.8, 2.8, 0.095),
            (-1.0, 4.6, 0.075),
            (1.0, 4.6, 0.075),
            (0.0, 6.5, 0.055),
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
                    .text_color(alpha(t.ink, weight * blur_strength * opacity_scale))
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
}

impl Workspace {
    /// A kind's rows haven't arrived yet for this cluster (first load, or the second stage of a
    /// progressive load), so its count isn't known: draw a bone, not "0".
    pub(crate) fn kind_pending(&self, kind: ResourceKind) -> bool {
        (self.loading || self.fetching)
            && self.error.is_none()
            && !kind.is_tool_view()
            && !matches!(kind, ResourceKind::Overview | ResourceKind::PortForwards | ResourceKind::Forwards)
            && !self.snapshot.resources.contains_key(&kind)
    }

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
        let group_chev_rot = tween(
            "group-by-chev",
            if self.popover == ActivePopover::GroupByPicker {
                1.0
            } else {
                0.0
            },
            Transition::MICRO,
            window,
        );
        // Quick motion-blur reel transition for the Group By label when switching groups
        let group_label_p = if self.group_by_change_gen > 0 {
            tween_from(
                ("group-by-blur", self.group_by_change_gen),
                0.0,
                1.0,
                Transition::ms(300, Ease::SWIFT),
                window,
            )
        } else {
            1.0
        };
        // Smooth reorganization glide + directional blur when grouping, sorting, or flipping pages
        let table_reorg_p = if self.table_reorg_gen > 0 {
            tween_from(
                ("table-reorg", self.table_reorg_gen),
                0.0,
                1.0,
                Transition::ms(250, Ease::SWIFT),
                window,
            )
        } else {
            1.0
        };
        let expand_anim = self.last_expanded_group.as_ref().map(|(key, exp_gen)| {
            let p = tween_from(
                ("tbl-grp-open", *exp_gen as usize),
                0.0,
                1.0,
                Transition::ms(220, Ease::SWIFT),
                window,
            );
            (key.clone(), p)
        });

        let kind = self.active_kind;
        let active_group_by = self.group_by;
        let all_columns = self.table_columns();
        // Dragged widths are kept per kind (per API kind for generic tables).
        let col_table = format!("resources:{}", self.kubectl_resource_name(kind));
        let inspector_open = self.selected_uid.is_some();
        let hidden_for_kind = self.hidden_columns.get(&kind);
        let hidden_count = hidden_for_kind.map(|s| s.len()).unwrap_or(0);
        // Auto-hide whichever column we are currently grouping by (avoids repeating the group key on every row),
        // exclude user-hidden columns, and trim to highest-signal columns when the inspector is open.
        let visible_cols: Vec<(usize, &'static str, f32)> = all_columns
            .iter()
            .enumerate()
            .filter(|(_ci, (name, _))| {
                if hidden_for_kind.map(|s| s.contains(name)).unwrap_or(false) {
                    return false;
                }
                match active_group_by {
                    GroupBy::Status if *name == "Status" => return false,
                    GroupBy::Cell(_, grp_col) if *name == grp_col => return false,
                    _ => {}
                }
                if self.narrow {
                    // A phone: the name, and whether it's healthy and how old.
                    *name == "Status" || *name == "Type" || *name == "Age"
                } else if !inspector_open {
                    true
                } else {
                    *name == "Status"
                        || *name == "Type"
                        || *name == "Ready"
                        || *name == "Age"
                        || *name == "Updated"
                }
            })
            .map(|(ci, (name, w))| {
                // A width someone dragged wins; otherwise the default, narrowed beside the inspector.
                let adj_w = if self.narrow {
                    // On a phone the name gets the room; the status pill is enough without its counts.
                    (*w).min(if *name == "Age" { 52.0 } else { 132.0 })
                } else {
                    crate::columns::width(cx, &col_table, name)
                        .unwrap_or(if inspector_open { (*w).min(118.0) } else { *w })
                };
                (ci, *name, adj_w)
            })
            .collect();

        // On a phone the name column is too narrow for both: keep the name.
        let show_inline_ns = active_group_by != GroupBy::Namespace && !self.narrow;
        let total_all = self.snapshot.rows(kind).len();
        let shown_count = self.table_cache.filtered_count;
        let total_pages = self.table_cache.total_pages;
        let current_page = self.table_cache.current_page;
        let page_row_start = self.table_cache.page_row_start;
        let page_row_end = self.table_cache.page_row_end;
        let page_size = self.table_page_size;
        let paginated = total_pages > 1;
        let page_entries = self.table_cache.page_entries.clone();

        let selected_uid = self.selected_uid.clone();
        let selected_uids = self.selected_uids.clone();
        let mesh_marks = self.mesh_marks();
        let multi_rows: Vec<ResourceRow> = if selected_uids.len() > 1 {
            let all_rows = self.snapshot.rows(kind);
            self.table_cache
                .filtered_indices
                .iter()
                .filter_map(|&idx| {
                    let r = all_rows.get(idx)?;
                    selected_uids.contains(&r.uid).then(|| r.clone())
                })
                .collect()
        } else {
            Vec::new()
        };
        let multi_count = multi_rows.len();
        let bulk_bar_op = if multi_count > 1 {
            tween_from("bulk-bar-in", 0.0, 1.0, Transition::OVERLAY, window)
        } else {
            0.0
        };

        qubit_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            // Header toolbar: Editorial title + pill filter input + Group By pill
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
                                    .child(self.table_title()),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .when(shown_count == 0 && (self.loading || self.kind_pending(self.active_kind) || self.kb_table_loading()), |d| {
                                        let c = qubit_ui::bone_color(&t);
                                        d.child(qubit_ui::skeleton(window, cx).child(qubit_ui::bone(22.0, 9.0, c)))
                                    })
                                    .when(!(shown_count == 0 && (self.loading || self.kind_pending(self.active_kind) || self.kb_table_loading())), |d| d.child(if shown_count == total_all {
                                        format_count(total_all)
                                    } else {
                                        format!(
                                            "{} / {}",
                                            format_count(shown_count),
                                            format_count(total_all)
                                        )
                                    })),
                            )
                            .children(self.kb_table_header_extra(cx))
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
                                    .children(self.kb_filter_badge(cx))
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
                            // Subtle restore pill when any columns are hidden
                            .when(hidden_count > 0, |d| {
                                d.child(
                                    div()
                                        .id("restore-cols-btn")
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .h(px(32.0))
                                        .px(px(10.0))
                                        .rounded(px(999.0))
                                        .bg(t.pill_secondary)
                                        .text_size(px(12.0))
                                        .text_color(t.muted)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.pill_secondary_hover).text_color(t.ink))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.hidden_columns.remove(&kind);
                                            cx.notify();
                                        }))
                                        .child(qubit_icon("plus", 11.0, t.muted))
                                        .child(format!("{hidden_count} hidden")),
                                )
                            })
                            // Group By dropdown pill (arranges table into collapsible sidebar-style groups)
                            // Phones skip grouping: the filter field takes the row.
                            .when(!self.narrow, |d| d.child({
                                let is_grouped = active_group_by != GroupBy::None;
                                let picker_open = self.popover == ActivePopover::GroupByPicker;
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .p(px(2.0))
                                    .h(px(32.0))
                                    .rounded(px(999.0))
                                    .bg(if is_grouped || picker_open {
                                        t.card
                                    } else {
                                        t.pill_secondary
                                    })
                                    .child(
                                        div()
                                            .id("group-by-btn")
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .h_full()
                                            .px(px(10.0))
                                            .rounded(px(999.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.pill_secondary_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.popover = if this.popover
                                                    == ActivePopover::GroupByPicker
                                                {
                                                    ActivePopover::None
                                                } else {
                                                    ActivePopover::GroupByPicker
                                                };
                                                cx.notify();
                                            }))
                                            .child(qubit_icon(
                                                "layers",
                                                12.5,
                                                if is_grouped { t.ink } else { t.muted },
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .text_color(t.muted)
                                                    .child("Group by:"),
                                            )
                                            // Motion-blurred vertical reel swap for active Group By label
                                            .child({
                                                let cur_lbl = active_group_by.label();
                                                let prev_lbl = self.prev_group_by_label;
                                                let row_h = 18.0f32;
                                                let anim_active = group_label_p < 0.995
                                                    && cur_lbl != prev_lbl;
                                                let blur = if anim_active {
                                                    (1.0 - (2.0 * group_label_p - 1.0).abs())
                                                        .powf(0.6)
                                                } else {
                                                    0.0
                                                };
                                                if anim_active {
                                                    let est_w = ((cur_lbl
                                                        .len()
                                                        .max(prev_lbl.len())
                                                        as f32)
                                                        * 7.4
                                                        + 4.0)
                                                        .clamp(38.0, 120.0);
                                                    div()
                                                        .relative()
                                                        .w(px(est_w))
                                                        .h(px(row_h))
                                                        .overflow_hidden()
                                                        .child(render_motion_blur_label(
                                                            prev_lbl,
                                                            -group_label_p * row_h,
                                                            row_h,
                                                            (1.0 - group_label_p).powf(0.8),
                                                            blur,
                                                            &t,
                                                        ))
                                                        .child(render_motion_blur_label(
                                                            cur_lbl,
                                                            (1.0 - group_label_p) * row_h,
                                                            row_h,
                                                            group_label_p.powf(0.7),
                                                            blur,
                                                            &t,
                                                        ))
                                                        .into_any_element()
                                                } else {
                                                    div()
                                                        .h(px(row_h))
                                                        .flex()
                                                        .items_center()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t.ink)
                                                        .child(cur_lbl)
                                                        .into_any_element()
                                                }
                                            })
                                            .child(
                                                qubit_icon("chevron-down", 12.0, t.muted)
                                                    .with_transformation(Transformation::rotate(
                                                        radians(
                                                            group_chev_rot * std::f32::consts::PI,
                                                        ),
                                                    )),
                                            ),
                                    )
                                    .when(is_grouped, |d| {
                                        d.child(
                                            div()
                                                .id("group-by-clear-btn")
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(px(26.0))
                                                .rounded(px(999.0))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(t.pill_secondary_hover))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.set_group_by(GroupBy::None, cx);
                                                }))
                                                .child(qubit_icon("x", 11.5, t.muted)),
                                        )
                                    })
                            }))
                    ),
            )
            // Flat Card Table Surface (zero border, zero shadow)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(t.card)
                    .rounded(px(11.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    // Large Rounded Pill Column Header Bar (hover column name to reveal `×` delete button)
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
                            .child({
                                let name_active = self.sort_col == SortColumn::Name;
                                div()
                                    .id("col-hdr-name")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if name_active { t.ink } else { t.muted })
                                    .hover(|s| s.text_color(t.ink))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sort_by_column(SortColumn::Name, cx);
                                    }))
                                    .child("NAME")
                                    .when(name_active, |d| {
                                        d.child(
                                            qubit_icon("arrow-up", 10.0, t.ink)
                                                .with_transformation(Transformation::rotate(
                                                    radians(sort_dir_rot * std::f32::consts::PI),
                                                )),
                                        )
                                    })
                            })
                            .children(visible_cols.iter().map(|(ci, label, width)| {
                                let col_label = *label;
                                let col_idx = *ci;
                                let target_sort = match col_label {
                                    "Status" => SortColumn::Status,
                                    "Age" => SortColumn::Age,
                                    _ => SortColumn::Cell(col_idx, col_label),
                                };
                                let is_sorted = self.sort_col == target_sort;
                                let grp: SharedString = format!("col-hdr-{ci}").into();
                                div()
                                    .id(("col-hdr", *ci))
                                    .relative()
                                    .group(grp.clone())
                                    .w(px(*width))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.sort_by_column(target_sort, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if is_sorted { t.ink } else { t.muted })
                                            .hover(|s| s.text_color(t.ink))
                                            .truncate()
                                            .child(col_label.to_ascii_uppercase()),
                                    )
                                    .when(is_sorted, |d| {
                                        d.child(
                                            qubit_icon("arrow-up", 10.0, t.ink)
                                                .with_transformation(Transformation::rotate(
                                                    radians(sort_dir_rot * std::f32::consts::PI),
                                                )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(("col-hide-btn", *ci))
                                            .size(px(15.0))
                                            .rounded(px(999.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .cursor_pointer()
                                            .opacity(0.0)
                                            .group_hover(grp, |s| s.opacity(1.0))
                                            .hover(|s| s.bg(t.pill_secondary_hover))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.hidden_columns
                                                    .entry(kind)
                                                    .or_default()
                                                    .insert(col_label);
                                                cx.notify();
                                            }))
                                            .child(qubit_icon("x", 9.5, t.muted)),
                                    )
                                    .child(crate::columns::grip(&col_table, col_label, crate::columns::Edge::Left, &t, cx))
                            })),
                    )
                    // Virtualized Uniform List Body (renders only active page; 0 clones on hover/scroll!)
                    .child(if shown_count == 0 && (self.loading || self.kind_pending(self.active_kind) || self.kb_table_loading()) {
                        table_skeleton(&visible_cols, window, cx)
                    } else if shown_count == 0 {
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .child(qubit_glyph(kind.icon(), 26.0, t.muted))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(format!("No {} match this view", self.table_title())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child(qubit_ui::keys("Try clearing the namespace or search filter, or switch contexts with ⌘K.", "Try clearing the namespace or search filter, or switch contexts with Ctrl+K.")),
                            )
                            .into_any_element()
                    } else {
                        let entries = page_entries;
                        let sel_uid = selected_uid;
                        let multi_set = selected_uids;
                        let view_entity = cx.entity().clone();
                        let cols_for_list = visible_cols.clone();
                        let expand_anim_for_list = expand_anim.clone();
                        let reorg_p = table_reorg_p;
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(
                        uniform_list("resource-table-rows", entries.len(), move |range, window, cx| {
                            let t = QubitTheme::of(cx);
                            range
                                .map(|ix| {
                                    // Smooth staggered reorganization glide + quick velocity motion-blur
                                    let row_stagger = ((ix % 14) as f32) * 0.022;
                                    let r_p = if reorg_p < 0.995 {
                                        ((reorg_p - row_stagger) / (1.0 - row_stagger))
                                            .clamp(0.0, 1.0)
                                    } else {
                                        1.0
                                    };
                                    let reorg_y = (1.0 - r_p) * 9.0;
                                    let reorg_op = 0.25 + 0.75 * r_p;
                                    let reorg_blur = if r_p < 0.995 {
                                        (1.0 - (2.0 * r_p - 1.0).abs()).powf(0.7)
                                    } else {
                                        0.0
                                    };

                                    match &entries[ix] {
                                    TableEntry::GroupHeader {
                                        key,
                                        subtitle,
                                        count,
                                        collapsed,
                                    } => {
                                        let key_click = key.clone();
                                        let ent_toggle = view_entity.clone();
                                        let is_status_grp = active_group_by == GroupBy::Status
                                            || matches!(active_group_by, GroupBy::Cell(_, "Type"));
                                        let expanded = !*collapsed;
                                        let chev_rot = tween(
                                            ("tbl-grp-chev", hash_group_key(key)),
                                            if expanded { 1.0 } else { 0.0 },
                                            Transition::MICRO,
                                            window,
                                        );
                                        div()
                                            .w_full()
                                            .h(px(40.0))
                                            .px(px(8.0))
                                            .pt(px(5.0 + reorg_y * 0.5))
                                            .pb(px(1.5))
                                            .opacity(reorg_op)
                                            .child(
                                                div()
                                                    .id(("tbl-grp", ix))
                                                    .w_full()
                                                    .h_full()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .px(px(12.0))
                                                    .rounded(px(9.0))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.hover))
                                                    .on_click(move |_, _, cx| {
                                                        ent_toggle.update(cx, |this, cx| {
                                                            this.toggle_table_group(
                                                                &key_click, cx,
                                                            );
                                                        });
                                                    })
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(8.0))
                                                            .min_w_0()
                                                            .child(
                                                                qubit_icon(
                                                                    "chevron-right",
                                                                    12.0,
                                                                    t.muted,
                                                                )
                                                                .with_transformation(
                                                                    Transformation::rotate(radians(
                                                                        chev_rot
                                                                            * std::f32::consts::FRAC_PI_2,
                                                                    )),
                                                                ),
                                                            )
                                                            .child(if is_status_grp {
                                                                div()
                                                                    .size(px(7.0))
                                                                    .rounded(px(999.0))
                                                                    .bg(status_color(key, &t))
                                                                    .flex_shrink_0()
                                                                    .into_any_element()
                                                            } else {
                                                                qubit_icon(
                                                                    active_group_by.icon(),
                                                                    13.0,
                                                                    t.muted,
                                                                )
                                                                .into_any_element()
                                                            })
                                                            .child(
                                                                div()
                                                                    .font_family(FONT_SANS)
                                                                    .text_size(px(13.5))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(t.ink)
                                                                    .truncate()
                                                                    .child(SharedString::from(
                                                                        key.clone(),
                                                                    )),
                                                            )
                                                            .when_some(*subtitle, |d, sub| {
                                                                d.child(
                                                                    div()
                                                                        .font_family(FONT_SANS)
                                                                        .text_size(px(11.5))
                                                                        .text_color(t.muted)
                                                                        .flex_shrink_0()
                                                                        .child(sub),
                                                                )
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(8.0))
                                                            .py(px(1.5))
                                                            .rounded(px(999.0))
                                                            .bg(t.pane)
                                                            .font_family(FONT_SANS)
                                                            .text_size(px(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.muted)
                                                            .child(format_count(*count)),
                                                    ),
                                            )
                                            .into_any_element()
                                    }
                                    TableEntry::Row {
                                        row,
                                        flat_ix,
                                        grouped,
                                        is_last_in_group,
                                        group_key,
                                        pos_in_group,
                                    } => {
                                        let row_ix = *flat_ix;
                                        let is_grouped = *grouped;
                                        let is_last = *is_last_in_group;
                                        let is_inspected =
                                            sel_uid.as_deref() == Some(row.uid.as_str());
                                        let is_multi = multi_set.contains(&row.uid);
                                        let is_selected = is_inspected || is_multi;
                                        let uid_down = row.uid.clone();
                                        let uid_up = row.uid.clone();
                                        let uid_rclick = row.uid.clone();
                                        let ent_down = view_entity.clone();
                                        let ent_move = view_entity.clone();
                                        let ent_up = view_entity.clone();
                                        let ent_rclick = view_entity.clone();

                                        let row_usage = row.usage;

                                        // Staggered expand glide when user expands this row's parent group
                                        let (exp_op, exp_y) = match (&expand_anim_for_list, group_key)
                                        {
                                            (Some((exp_k, ep)), Some(gk))
                                                if exp_k == gk && *ep < 0.995 =>
                                            {
                                                let d = ((*pos_in_group).min(10) as f32) * 0.028;
                                                let p = ((*ep - d) / (1.0 - d)).clamp(0.0, 1.0);
                                                (p, (1.0 - p) * -7.0)
                                            }
                                            _ => (1.0, 0.0),
                                        };
                                        let final_op = (reorg_op * exp_op).clamp(0.0, 1.0);
                                        let slide_y = (reorg_y + exp_y).clamp(-8.0, 10.0);

                                        div()
                                            .relative()
                                            .w_full()
                                            .h(px(40.0))
                                            .pl(px(if is_grouped { 28.0 } else { 8.0 }))
                                            .pr(px(8.0))
                                            .pt(px((1.5 + slide_y).max(0.0)))
                                            .pb(px((1.5 - slide_y).max(0.0)))
                                            .opacity(final_op)
                                            // Sidebar-matching vertical tree guide line for grouped child rows
                                            .when(is_grouped, |d| {
                                                d.child(
                                                    div()
                                                        .absolute()
                                                        .left(px(20.0))
                                                        .top_0()
                                                        .w(px(1.0))
                                                        .h(if is_last {
                                                            px(30.0)
                                                        } else {
                                                            px(40.0)
                                                        })
                                                        .bg(alpha(t.ink, 0.09)),
                                                )
                                            })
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
                                                    .bg(if is_multi {
                                                        alpha(
                                                            t.accent,
                                                            if t.is_dark() { 0.20 } else { 0.12 },
                                                        )
                                                    } else if is_inspected {
                                                        alpha(
                                                            t.accent,
                                                            if t.is_dark() { 0.14 } else { 0.08 },
                                                        )
                                                    } else {
                                                        gpui::transparent_black()
                                                    })
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(if is_multi {
                                                            alpha(
                                                                t.accent,
                                                                if t.is_dark() {
                                                                    0.24
                                                                } else {
                                                                    0.16
                                                                },
                                                            )
                                                        } else if is_inspected {
                                                            alpha(t.accent, 0.16)
                                                        } else {
                                                            t.hover
                                                        })
                                                    })
                                                    // Left mouse down: Cmd-toggle, Shift-range, or start drag-select
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        move |ev: &MouseDownEvent, _window, cx| {
                                                            ent_down.update(cx, |this, cx| {
                                                                this.popover = ActivePopover::None;
                                                                if ev.modifiers.secondary(cx) {
                                                                    if !this
                                                                        .selected_uids
                                                                        .remove(&uid_down)
                                                                    {
                                                                        this.selected_uids.insert(
                                                                            uid_down.clone(),
                                                                        );
                                                                    }
                                                                    this.selection_anchor =
                                                                        Some(row_ix);
                                                                    this.row_drag_active = false;
                                                                } else if ev.modifiers.shift {
                                                                    let anchor = this
                                                                        .selection_anchor
                                                                        .unwrap_or(row_ix);
                                                                    let lo = anchor.min(row_ix);
                                                                    let hi = anchor.max(row_ix);
                                                                    let uids = this
                                                                        .visible_row_uids_range(
                                                                            lo, hi,
                                                                        );
                                                                    this.selected_uids.clear();
                                                                    for u in uids {
                                                                        this.selected_uids
                                                                            .insert(u);
                                                                    }
                                                                    this.row_drag_active = false;
                                                                } else {
                                                                    this.row_drag_active = true;
                                                                    this.row_drag_moved = false;
                                                                    this.row_drag_anchor =
                                                                        Some(row_ix);
                                                                }
                                                                cx.notify();
                                                            });
                                                        },
                                                    )
                                                    // Drag across rows to select a contiguous range
                                                    .on_mouse_move(
                                                        move |_ev: &MouseMoveEvent, _window, cx| {
                                                            ent_move.update(cx, |this, cx| {
                                                                if !this.row_drag_active {
                                                                    return;
                                                                }
                                                                let Some(anchor) =
                                                                    this.row_drag_anchor
                                                                else {
                                                                    return;
                                                                };
                                                                if anchor != row_ix
                                                                    || this.row_drag_moved
                                                                {
                                                                    this.row_drag_moved = true;
                                                                    let lo = anchor.min(row_ix);
                                                                    let hi = anchor.max(row_ix);
                                                                    let uids = this
                                                                        .visible_row_uids_range(
                                                                            lo, hi,
                                                                        );
                                                                    this.selected_uids.clear();
                                                                    for u in uids {
                                                                        this.selected_uids
                                                                            .insert(u);
                                                                    }
                                                                    this.selection_anchor =
                                                                        Some(anchor);
                                                                    cx.notify();
                                                                }
                                                            });
                                                        },
                                                    )
                                                    // Left mouse up: plain click opens Inspector; drag keeps multi-selection
                                                    .on_mouse_up(
                                                        MouseButton::Left,
                                                        move |ev, window, cx| {
                                                            if ev.modifiers.secondary(cx)
                                                                || ev.modifiers.shift
                                                            {
                                                                return;
                                                            }
                                                            ent_up.update(cx, |this, cx| {
                                                                let was_drag = this.row_drag_active
                                                                    && this.row_drag_moved;
                                                                this.row_drag_active = false;
                                                                this.row_drag_moved = false;
                                                                this.row_drag_anchor = None;
                                                                if !was_drag {
                                                                    this.selected_uids.clear();
                                                                    this.selection_anchor =
                                                                        Some(row_ix);
                                                                    this.select_resource_by_uid(
                                                                        &uid_up, window, cx,
                                                                    );
                                                                } else {
                                                                    cx.notify();
                                                                }
                                                            });
                                                        },
                                                    )
                                                    // Right-click context menu on row (preserves multi-select if right-clicking inside it)
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        move |ev: &MouseDownEvent, _window, cx| {
                                                            ent_rclick.update(cx, |this, cx| {
                                                                if !this
                                                                    .selected_uids
                                                                    .contains(&uid_rclick)
                                                                {
                                                                    this.selected_uids.clear();
                                                                    this.selected_uids.insert(
                                                                        uid_rclick.clone(),
                                                                    );
                                                                    this.selection_anchor =
                                                                        Some(row_ix);
                                                                }
                                                                this.context_menu_uid =
                                                                    Some(uid_rclick.clone());
                                                                this.mesh_route_uid(&uid_rclick);
                                                                this.context_menu_pos = Some((
                                                                    f32::from(ev.position.x),
                                                                    f32::from(ev.position.y),
                                                                ));
                                                                this.popover =
                                                                    ActivePopover::RowContextMenu;
                                                                cx.notify();
                                                            });
                                                            cx.stop_propagation();
                                                        },
                                                    )
                                                    // Name cell formatted as `namespace / name` with subtle gray `/`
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
                                                                    .bg(status_color(
                                                                        &row.status,
                                                                        &t,
                                                                    ))
                                                                    .flex_shrink_0(),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(5.0))
                                                                    .overflow_hidden()
                                                                    .when_some(
                                                                        mesh_marks.as_ref().and_then(|m| m.mark(&row.uid, 15.0, &t)),
                                                                        |d, mark| d.child(div().flex_shrink_0().mr(px(2.0)).child(mark)),
                                                                    )
                                                                    .when_some(
                                                                        if show_inline_ns {
                                                                            row.namespace
                                                                                .as_ref()
                                                                                .filter(|s| {
                                                                                    !s.is_empty()
                                                                                })
                                                                        } else {
                                                                            None
                                                                        },
                                                                        |d, ns| {
                                                                            d.child(
                                                                                div()
                                                                                    .max_w(px(
                                                                                        140.0,
                                                                                    ))
                                                                                    .flex_shrink_0()
                                                                                    .font_family(
                                                                                        FONT_SANS,
                                                                                    )
                                                                                    .text_size(px(
                                                                                        13.0,
                                                                                    ))
                                                                                    .text_color(
                                                                                        t.ink_soft,
                                                                                    )
                                                                                    .truncate()
                                                                                    .child(
                                                                                        SharedString::from(
                                                                                            ns.clone(),
                                                                                        ),
                                                                                    ),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex_shrink_0()
                                                                                    .font_family(
                                                                                        FONT_SANS,
                                                                                    )
                                                                                    .text_size(px(
                                                                                        13.0,
                                                                                    ))
                                                                                    .text_color(
                                                                                        alpha(
                                                                                            t.muted,
                                                                                            0.55,
                                                                                        ),
                                                                                    )
                                                                                    .child("/"),
                                                                            )
                                                                        },
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .relative()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .when(
                                                                                reorg_blur > 0.06,
                                                                                |d| {
                                                                                    let name_s =
                                                                                        SharedString::from(
                                                                                            row.name
                                                                                                .clone(),
                                                                                        );
                                                                                    d.child(
                                                                                        div()
                                                                                            .absolute()
                                                                                            .left_0()
                                                                                            .right_0()
                                                                                            .top(px(
                                                                                                -3.0 * reorg_blur,
                                                                                            ))
                                                                                            .font_family(
                                                                                                FONT_SANS,
                                                                                            )
                                                                                            .text_size(
                                                                                                px(13.0),
                                                                                            )
                                                                                            .text_color(
                                                                                                alpha(
                                                                                                    t.ink,
                                                                                                    0.20 * reorg_blur,
                                                                                                ),
                                                                                            )
                                                                                            .truncate()
                                                                                            .child(
                                                                                                name_s
                                                                                                    .clone(),
                                                                                            ),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .absolute()
                                                                                            .left_0()
                                                                                            .right_0()
                                                                                            .top(px(
                                                                                                3.0 * reorg_blur,
                                                                                            ))
                                                                                            .font_family(
                                                                                                FONT_SANS,
                                                                                            )
                                                                                            .text_size(
                                                                                                px(13.0),
                                                                                            )
                                                                                            .text_color(
                                                                                                alpha(
                                                                                                    t.ink,
                                                                                                    0.20 * reorg_blur,
                                                                                                ),
                                                                                            )
                                                                                            .truncate()
                                                                                            .child(
                                                                                                name_s,
                                                                                            ),
                                                                                    )
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .w_full()
                                                                                    .font_family(
                                                                                        FONT_SANS,
                                                                                    )
                                                                                    .font_weight(
                                                                                        if is_selected
                                                                                        {
                                                                                            FontWeight::MEDIUM
                                                                                        } else {
                                                                                            FontWeight::NORMAL
                                                                                        },
                                                                                    )
                                                                                    .text_size(px(
                                                                                        13.0,
                                                                                    ))
                                                                                    .text_color(
                                                                                        alpha(
                                                                                            t.ink,
                                                                                            (1.0 - reorg_blur
                                                                                                * 0.35)
                                                                                                .clamp(
                                                                                                    0.55,
                                                                                                    1.0,
                                                                                                ),
                                                                                        ),
                                                                                    )
                                                                                    .truncate()
                                                                                    .child(
                                                                                        SharedString::from(
                                                                                            row.name
                                                                                                .clone(),
                                                                                        ),
                                                                                    ),
                                                                            ),
                                                                    ),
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
                                                            let is_status_col = *col_name
                                                                == "Status"
                                                                || *col_name == "Type";
                                                            let is_usage_col =
                                                                *col_name == "Usage";
                                                            div()
                                                                .w(px(*width))
                                                                .flex_shrink_0()
                                                                .overflow_hidden()
                                                                .flex()
                                                                .items_center()
                                                                .child(if is_usage_col {
                                                                    let u = row_usage
                                                                        .unwrap_or_default();
                                                                    render_usage_bars(u, &t)
                                                                        .into_any_element()
                                                                } else if is_status_col
                                                                    && !val.is_empty()
                                                                    && val != "—"
                                                                {
                                                                    if let Some((
                                                                        st_part,
                                                                        cnt_part,
                                                                    )) = val.split_once(" | ")
                                                                    {
                                                                        let dot_col = status_color(
                                                                            st_part, &t,
                                                                        );
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap(px(6.0))
                                                                            .px(px(9.0))
                                                                            .py(px(3.0))
                                                                            .rounded(px(999.0))
                                                                            .bg(t.pill_secondary)
                                                                            .font_family(FONT_SANS)
                                                                            .font_weight(
                                                                                FontWeight::MEDIUM,
                                                                            )
                                                                            .text_size(px(11.5))
                                                                            .line_height(px(15.0))
                                                                            .flex_shrink_0()
                                                                            .child(
                                                                                div()
                                                                                    .size(px(6.0))
                                                                                    .rounded(px(
                                                                                        999.0,
                                                                                    ))
                                                                                    .bg(dot_col)
                                                                                    .flex_shrink_0(),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_color(
                                                                                        t.ink,
                                                                                    )
                                                                                    .child(
                                                                                        st_part
                                                                                            .to_string(),
                                                                                    ),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_color(
                                                                                        alpha(
                                                                                            t.muted,
                                                                                            0.5,
                                                                                        ),
                                                                                    )
                                                                                    .child("|"),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_color(
                                                                                        t.muted,
                                                                                    )
                                                                                    .child(
                                                                                        cnt_part
                                                                                            .to_string(),
                                                                                    ),
                                                                            )
                                                                            .into_any_element()
                                                                    } else {
                                                                        qubit_status_pill(
                                                                            val.clone(),
                                                                            status_color(&val, &t),
                                                                            &t,
                                                                        )
                                                                        .into_any_element()
                                                                    }
                                                                } else {
                                                                    div()
                                                                        .w_full()
                                                                        .font_family(FONT_SANS)
                                                                        .text_size(px(12.5))
                                                                        .text_color(t.muted)
                                                                        .truncate()
                                                                        .child(val)
                                                                        .into_any_element()
                                                                })
                                                        },
                                                    )),
                                            )
                                            .into_any_element()
                                    }
                                    }
                                })
                                .collect()
                        })
                        .size_full()
                        .track_scroll(&self.table_scroll),
                            )
                            .into_any_element()
                    })
                    // Floating Rounded Pill Pagination Bar (automatically shown when table exceeds 1 page, e.g. 13k Events)
                    .when(paginated, |d| {
                        let is_first = current_page == 0;
                        let is_last = current_page + 1 >= total_pages;
                        let range_text = if page_row_start > 0 && page_row_end >= page_row_start {
                            format!(
                                "Showing {}–{} of {}",
                                format_count(page_row_start),
                                format_count(page_row_end),
                                format_count(shown_count)
                            )
                        } else {
                            format!("{} items", format_count(shown_count))
                        };

                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .h(px(38.0))
                                .mx(px(8.0))
                                .mt(px(4.0))
                                .mb(px(8.0))
                                .px(px(12.0))
                                .rounded(px(999.0))
                                .bg(t.pane)
                                .flex_shrink_0()
                                // Left: item range + page size switcher
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .text_color(t.muted)
                                                .child(range_text),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .p(px(2.0))
                                                .rounded(px(999.0))
                                                .bg(t.card)
                                                .children(TABLE_PAGE_SIZES.into_iter().map(
                                                    |sz| {
                                                        let active = sz == page_size;
                                                        div()
                                                            .id(("page-sz", sz))
                                                            .px(px(7.5))
                                                            .py(px(2.0))
                                                            .rounded(px(999.0))
                                                            .bg(if active {
                                                                t.pill_secondary_hover
                                                            } else {
                                                                gpui::transparent_black()
                                                            })
                                                            .font_family(FONT_SANS)
                                                            .text_size(px(11.0))
                                                            .font_weight(if active {
                                                                FontWeight::MEDIUM
                                                            } else {
                                                                FontWeight::NORMAL
                                                            })
                                                            .text_color(if active {
                                                                t.ink
                                                            } else {
                                                                t.muted
                                                            })
                                                            .cursor_pointer()
                                                            .hover(|s| {
                                                                s.bg(t.pill_secondary_hover)
                                                                    .text_color(t.ink)
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.set_table_page_size(
                                                                        sz, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(format!("{sz}"))
                                                    },
                                                )),
                                        ),
                                )
                                // Right: First / Prev / Page X of Y / Next / Last
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .id("page-first-btn")
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .rounded(px(999.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .font_family(FONT_SANS)
                                                .text_size(px(11.5))
                                                .text_color(if is_first {
                                                    alpha(t.muted, 0.4)
                                                } else {
                                                    t.ink
                                                })
                                                .when(!is_first, |b| {
                                                    b.cursor_pointer()
                                                        .hover(|s| s.bg(t.hover))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.set_table_page(0, cx);
                                                        }))
                                                })
                                                .child("First"),
                                        )
                                        .child(
                                            div()
                                                .id("page-prev-btn")
                                                .h(px(26.0))
                                                .px(px(9.0))
                                                .rounded(px(999.0))
                                                .bg(t.card)
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_first {
                                                    alpha(t.muted, 0.4)
                                                } else {
                                                    t.ink
                                                })
                                                .when(!is_first, |b| {
                                                    b.cursor_pointer()
                                                        .hover(|s| s.bg(t.pill_secondary_hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.set_table_page(
                                                                    current_page.saturating_sub(1),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                })
                                                .child(qubit_icon(
                                                    "chevron-left",
                                                    12.0,
                                                    if is_first {
                                                        alpha(t.muted, 0.4)
                                                    } else {
                                                        t.ink
                                                    },
                                                ))
                                                .child("Prev"),
                                        )
                                        .child(
                                            div()
                                                .px(px(8.0))
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .text_color(t.muted)
                                                .child(format!(
                                                    "Page {} of {}",
                                                    format_count(current_page + 1),
                                                    format_count(total_pages)
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("page-next-btn")
                                                .h(px(26.0))
                                                .px(px(9.0))
                                                .rounded(px(999.0))
                                                .bg(t.card)
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_last {
                                                    alpha(t.muted, 0.4)
                                                } else {
                                                    t.ink
                                                })
                                                .when(!is_last, |b| {
                                                    b.cursor_pointer()
                                                        .hover(|s| s.bg(t.pill_secondary_hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.set_table_page(
                                                                    current_page + 1,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                })
                                                .child("Next")
                                                .child(qubit_icon(
                                                    "chevron-right",
                                                    12.0,
                                                    if is_last {
                                                        alpha(t.muted, 0.4)
                                                    } else {
                                                        t.ink
                                                    },
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("page-last-btn")
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .rounded(px(999.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .font_family(FONT_SANS)
                                                .text_size(px(11.5))
                                                .text_color(if is_last {
                                                    alpha(t.muted, 0.4)
                                                } else {
                                                    t.ink
                                                })
                                                .when(!is_last, |b| {
                                                    b.cursor_pointer()
                                                        .hover(|s| s.bg(t.hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.set_table_page(
                                                                    total_pages.saturating_sub(1),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                })
                                                .child("Last"),
                                        ),
                                ),
                        )
                    })
                    // Floating Bulk Action Bar when 2+ rows are drag- or Cmd/Shift-selected
                    .when(multi_count > 1, |d| {
                        let can_del = Self::is_deletable(kind) && !self.read_only();
                        let can_restart = kind.supports_restart() && !self.read_only();
                        let kill_label = if kind == ResourceKind::Pods {
                            format!("Kill {multi_count} Pods")
                        } else {
                            format!("Delete {multi_count}")
                        };
                        let del_targets: Vec<(ResourceKind, Option<String>, String)> = multi_rows
                            .iter()
                            .map(|r| (r.kind, r.namespace.clone(), r.name.clone()))
                            .collect();
                        let restart_targets: Vec<(ResourceKind, String, String)> = multi_rows
                            .iter()
                            .map(|r| {
                                (
                                    r.kind,
                                    r.namespace.clone().unwrap_or_else(|| "default".into()),
                                    r.name.clone(),
                                )
                            })
                            .collect();
                        let copy_names = multi_rows
                            .iter()
                            .map(|r| r.name.as_str())
                            .collect::<Vec<_>>()
                            .join("\n");

                        d.child(
                            div()
                                .id("bulk-action-bar")
                                .absolute()
                                .bottom(px(if paginated { 58.0 } else { 14.0 }))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .opacity(bulk_bar_op)
                                .child(
                                    div()
                                        .occlude()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .h(px(38.0))
                                        .px(px(8.0))
                                        .rounded(px(999.0))
                                        .bg(t.obsidian)
                                        .border_1()
                                        .border_color(t.obsidian_rule)
                                        .child(
                                            div()
                                                .pl(px(8.0))
                                                .pr(px(4.0))
                                                .font_family(FONT_SANS)
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_size(px(12.5))
                                                .text_color(t.obsidian_ink)
                                                .child(format!("{multi_count} selected")),
                                        )
                                        .when(can_restart, |b| {
                                            b.child(
                                                div()
                                                    .id("bulk-restart-btn")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .h(px(26.0))
                                                    .px(px(10.0))
                                                    .rounded(px(999.0))
                                                    .bg(alpha(t.obsidian_ink, 0.1))
                                                    .text_color(t.obsidian_ink)
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.18)))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.trigger_bulk_restart(
                                                            restart_targets.clone(),
                                                            cx,
                                                        );
                                                    }))
                                                    .child(qubit_icon(
                                                        "rotate-clockwise-2",
                                                        12.0,
                                                        t.obsidian_ink,
                                                    ))
                                                    .child("Restart"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id("bulk-copy-btn")
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .h(px(26.0))
                                                .px(px(10.0))
                                                .rounded(px(999.0))
                                                .bg(alpha(t.obsidian_ink, 0.1))
                                                .text_color(t.obsidian_ink)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .cursor_pointer()
                                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.18)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                                        copy_names.clone(),
                                                    ));
                                                    this.show_toast(format!("Copied {multi_count} names"), cx);
                                                }))
                                                .child(qubit_icon("copy", 12.0, t.obsidian_ink))
                                                .child("Copy Names"),
                                        )
                                        .when(can_del, |b| {
                                            b.child(
                                                div()
                                                    .id("bulk-kill-btn")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .h(px(26.0))
                                                    .px(px(11.0))
                                                    .rounded(px(999.0))
                                                    .bg(alpha(t.err, 0.22))
                                                    .text_color(t.err)
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(alpha(t.err, 0.34)))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.ka_confirm_delete(
                                                            del_targets.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(qubit_icon("trash", 12.0, t.err))
                                                    .child(kill_label),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id("bulk-clear-btn")
                                                .size(px(24.0))
                                                .rounded(px(999.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.14)))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selected_uids.clear();
                                                    this.selection_anchor = None;
                                                    cx.notify();
                                                }))
                                                .child(qubit_icon("x", 12.0, t.obsidian_muted)),
                                        ),
                                ),
                        )
                    }),
            )
    }

    /// Floating dropdown popover for selecting the active table Group By column (pure fade-in).
    pub(crate) fn render_group_by_popover(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let p = tween_from("group-by-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
        let mut options = GroupBy::available_for(self.active_kind);
        if self.mesh.active() {
            options.insert(1, GroupBy::Cluster);
        }
        let active = self.group_by;
        let right_offset = if self.selected_uid.is_some() {
            self.inspector_width + 28.0
        } else {
            20.0
        };

        div()
            .id("group-by-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.popover = ActivePopover::None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.popover = ActivePopover::None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("group-by-popover")
                    .absolute()
                    .top(px(96.0))
                    .right(px(right_offset))
                    .opacity(p)
                    .w(px(216.0))
                    .map(|d| qubit_ui::qubit_menu_style(d, &t))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(qubit_ui::menu_heading("Group by", &t))
                    .child(qubit_ui::menu_scroll("grp-scroll", 320.0, options.into_iter().enumerate().map(|(i, opt)| {
                        qubit_ui::menu_item(("grp-opt", i), opt.icon(), opt.label())
                            .checked(opt == active)
                            .render(&t)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_group_by(opt, cx);
                            }))
                            .into_any_element()
                    }), &t)),
            )
            .into_any_element()
    }

    /// Floating right-click context menu on table rows (supports single-row and multi-select bulk actions).
    pub(crate) fn render_row_context_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some((raw_x, raw_y)) = self.context_menu_pos else {
            return div().into_any_element();
        };
        let t = QubitTheme::of(cx);
        let p = tween_from("row-ctx-pop-in", 0.0, 1.0, Transition::OVERLAY, window);
        let all_rows = self.snapshot.rows(self.active_kind);
        let selected_rows: Vec<ResourceRow> = all_rows
            .iter()
            .filter(|r| self.selected_uids.contains(&r.uid))
            .cloned()
            .collect();
        let primary_row = self
            .context_menu_uid
            .as_deref()
            .and_then(|u| all_rows.iter().find(|r| r.uid == u).cloned())
            .or_else(|| selected_rows.first().cloned());
        let Some(row) = primary_row else {
            return div().into_any_element();
        };

        let is_bulk = selected_rows.len() > 1;
        let bulk_count = selected_rows.len();
        let kind = row.kind;
        let ro = self.read_only();
        let can_del = Self::is_deletable(kind) && !ro;
        let can_restart = kind.supports_restart() && !ro;

        // Opens at the pointer; `anchored` measures the menu and keeps it inside the window, and a
        // menu taller than the window scrolls.
        let max_h = f32::from(window.viewport_size().height) - 16.0;

        let row_uid_insp = row.uid.clone();
        let row_uid_logs = row.uid.clone();
        let row_uid_exec = row.uid.clone();
        let row_obj_fwd = row.raw_json.clone();
        let row_ns_fwd = row.name.clone();
        let row_name = row.name.clone();
        let row_ns = row.namespace.clone();
        let row_yaml = row.to_yaml(self.strip_managed_fields);
        let kubectl_cmd = match &row_ns {
            Some(ns) => format!(
                "kubectl get {} {} -n {} -o yaml",
                self.kubectl_resource_name(kind),
                row_name,
                ns
            ),
            None => format!("kubectl get {} {} -o yaml", self.kubectl_resource_name(kind), row_name),
        };
        let bulk_del_targets: Vec<(ResourceKind, Option<String>, String)> = selected_rows
            .iter()
            .map(|r| (r.kind, r.namespace.clone(), r.name.clone()))
            .collect();
        let bulk_restart_targets: Vec<(ResourceKind, String, String)> = selected_rows
            .iter()
            .map(|r| {
                (
                    r.kind,
                    r.namespace.clone().unwrap_or_else(|| "default".into()),
                    r.name.clone(),
                )
            })
            .collect();
        let bulk_names = selected_rows
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let menu_row = |id: &'static str, icon: &'static str, label: String, danger: bool| {
            qubit_ui::menu_item(id, icon, label).danger(danger).render(&t)
        };
        let ka_rows = if is_bulk {
            Vec::new()
        } else {
            self.ka_menu_rows(&row, |id, icon, label| menu_row(id, icon, label.to_string(), false), cx)
        };

        div()
            .id("row-ctx-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.popover = ActivePopover::None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.popover = ActivePopover::None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                gpui::anchored()
                    .position(gpui::point(gpui::px(raw_x), gpui::px(raw_y)))
                    .snap_to_window_with_margin(gpui::px(8.0))
                    .child(
                div()
                    .id("row-ctx-menu")
                    .opacity(p)
                    .w(px(232.0))
                    .map(|d| qubit_ui::qubit_menu_style(d, &t))
                    .max_h(gpui::px(max_h))
                    .overflow_y_scroll()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(if is_bulk {
                        let kill_lbl = if kind == ResourceKind::Pods {
                            format!("Kill {bulk_count} Pods")
                        } else {
                            format!("Delete {bulk_count} {}", kind.label())
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(qubit_ui::menu_heading(format!("{bulk_count} {} selected", kind.label()), &t))
                            .when(can_restart, |d| {
                                d.child(
                                    menu_row(
                                        "ctx-bulk-restart",
                                        "rotate-clockwise-2",
                                        format!("Restart {bulk_count} {}", kind.label()),
                                        false,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.popover = ActivePopover::None;
                                        this.trigger_bulk_restart(bulk_restart_targets.clone(), cx);
                                    })),
                                )
                            })
                            .child(
                                menu_row(
                                    "ctx-bulk-copy",
                                    "copy",
                                    format!("Copy {bulk_count} Names"),
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        bulk_names.clone(),
                                    ));
                                    this.popover = ActivePopover::None;
                                    this.show_toast(format!("Copied {bulk_count} names"), cx);
                                })),
                            )
                            .child(
                                menu_row(
                                    "ctx-bulk-clear",
                                    "x",
                                    "Clear Selection".into(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.popover = ActivePopover::None;
                                    this.selected_uids.clear();
                                    this.selection_anchor = None;
                                    cx.notify();
                                })),
                            )
                            .when(can_del, |d| {
                                d.child(qubit_ui::menu_separator(&t))
                                    .child(
                                        menu_row("ctx-bulk-kill", "trash", kill_lbl, true)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.popover = ActivePopover::None;
                                                this.ka_confirm_delete(
                                                    bulk_del_targets.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                            })
                            .into_any_element()
                    } else {
                        let popout_row = row.clone();
                        let name_cp = row_name.clone();
                        let name_restart = row_name.clone();
                        let ns_restart = row_ns.clone().unwrap_or_else(|| "default".into());
                        let name_del = row_name.clone();
                        let ns_del = row_ns.clone();
                        let del_lbl = if kind == ResourceKind::Pods {
                            "Kill Pod".to_string()
                        } else {
                            "Delete".to_string()
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                menu_row("ctx-inspect", "eye", "Inspect".into(), false).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.popover = ActivePopover::None;
                                        this.select_resource_by_uid(&row_uid_insp, window, cx);
                                        this.set_inspector_tab(InspectorTab::Overview, window, cx);
                                    }),
                                ),
                            )
                            .child(
                                menu_row("ctx-popout", "arrow-up-right", "Open in Popout Window".into(), false)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.popover = ActivePopover::None;
                                        this.open_popout_panel(popout_row.clone(), InspectorTab::Overview, window, cx);
                                    })),
                            )
                            .when(kind.supports_logs(), |d| {
                                d.child(
                                    menu_row("ctx-logs", "file-text", "View Logs".into(), false)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.popover = ActivePopover::None;
                                            this.select_resource_by_uid(&row_uid_logs, window, cx);
                                            this.set_inspector_tab(InspectorTab::Logs, window, cx);
                                        })),
                                )
                            })
                            .when(kind.supports_exec() && !ro, |d| {
                                d.child(
                                    menu_row("ctx-exec", "terminal", "Exec Shell".into(), false)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.popover = ActivePopover::None;
                                            this.select_resource_by_uid(&row_uid_exec, window, cx);
                                            this.set_inspector_tab(InspectorTab::Exec, window, cx);
                                        })),
                                )
                            })
                            .when(kind.supports_forward(), |d| {
                                d.child(
                                    menu_row("ctx-forward", "arrows-exchange", "Forward as .qubit".into(), false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.popover = ActivePopover::None;
                                            this.forward_object(kind, &row_obj_fwd, cx);
                                        })),
                                )
                            })
                            .when(kind == ResourceKind::Namespaces, |d| {
                                d.child(
                                    menu_row("ctx-forward-ns", "arrows-exchange", "Forward namespace".into(), false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.popover = ActivePopover::None;
                                            this.forward_namespace(&row_ns_fwd, cx);
                                        })),
                                )
                            })
                            .when(can_restart, |d| {
                                d.child(
                                    menu_row(
                                        "ctx-restart",
                                        "rotate-clockwise-2",
                                        "Rollout Restart".into(),
                                        false,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.popover = ActivePopover::None;
                                        this.trigger_restart(
                                            kind,
                                            ns_restart.clone(),
                                            name_restart.clone(),
                                            cx,
                                        );
                                    })),
                                )
                            })
                            // Port forward, edit, set image, CronJob/node actions (views/ka)
                            .children(ka_rows)
                            .children(self.kb_row_actions(&row, cx))
                            .child(qubit_ui::menu_separator(&t))
                            .child(
                                menu_row("ctx-copy-name", "copy", "Copy Name".into(), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            name_cp.clone(),
                                        ));
                                        this.popover = ActivePopover::None;
                                        this.show_toast("Copied resource name".into(), cx);
                                    })),
                            )
                            .child(
                                menu_row("ctx-copy-yaml", "file-code", "Copy YAML".into(), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            row_yaml.clone(),
                                        ));
                                        this.popover = ActivePopover::None;
                                        this.show_toast("Copied YAML".into(), cx);
                                    })),
                            )
                            .child(
                                menu_row(
                                    "ctx-copy-kubectl",
                                    qubit_ui::keys("command", "terminal"),
                                    "Copy kubectl Command".into(),
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        kubectl_cmd.clone(),
                                    ));
                                    this.popover = ActivePopover::None;
                                    this.show_toast("Copied kubectl command".into(), cx);
                                })),
                            )
                            // Plugins and Helm release actions
                            .children(self.kc_menu_rows(&row, crate::kc::MenuPlace::RowContextMenu, cx))
                            .when(can_del, |d| {
                                d.child(qubit_ui::menu_separator(&t))
                                    .child(menu_row("ctx-kill", "trash", del_lbl, true).on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            this.popover = ActivePopover::None;
                                            this.selected_uids.clear();
                                            this.ka_confirm_delete(
                                                vec![(kind, ns_del.clone(), name_del.clone())],
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                            })
                            .when(ro, |d| {
                                d.child(qubit_ui::menu_separator(&t))
                                    .child(self.ka_read_only_row(&t))
                            })
                            .into_any_element()
                    }),
                    ),
            )
            .into_any_element()
    }
}

/// Three tightly packed stacked colored micro-bars (CPU, Disk, Memory) with aligned percentages.
fn render_usage_bars(u: qubit_kube::ResourceUsage, t: &QubitTheme) -> impl IntoElement {
    let cpu_col = if u.cpu_pct >= 88.0 { t.err } else { t.blue };
    let disk_col = if u.disk_pct >= 88.0 { t.err } else { t.amber };
    let mem_col = if u.mem_pct >= 88.0 { t.err } else { t.accent };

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

/// Rows of bones laid out like the table's rows (same insets, the status dot, and one bone under
/// each visible column header), shown until the first listing arrives.
pub(crate) fn table_skeleton(cols: &[(usize, &'static str, f32)], window: &mut Window, cx: &mut App) -> AnyElement {
    let t = QubitTheme::of(cx);
    let c = qubit_ui::bone_color(&t);
    const ROWS: usize = 14;
    qubit_ui::skeleton(window, cx)
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .children((0..ROWS).map(|i| {
            div()
                .h(px(40.0))
                .px(px(8.0))
                .opacity(qubit_ui::row_fade(i, ROWS))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .px(px(14.0))
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(qubit_ui::bone_round(6.5, c))
                                .child(qubit_ui::bone_rel(qubit_ui::bone_width(i) * 0.75, 9.0, c)),
                        )
                        .children(cols.iter().enumerate().map(|(ci, (_, _, w))| {
                            let frac = 0.35 + 0.4 * qubit_ui::bone_width(i + ci * 3);
                            div().w(px(*w)).flex_shrink_0().child(qubit_ui::bone_rel(frac, 8.0, c))
                        })),
                )
        }))
        .into_any_element()
}
