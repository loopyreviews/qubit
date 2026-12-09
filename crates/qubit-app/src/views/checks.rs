//! Checks (k9s Popeye): lint findings per resource kind with severity and a score per section,
//! for the selected namespace or the whole cluster. Clicking a finding opens its resource.

use crate::ssh::widgets;
use crate::workspace::Workspace;
use gpui::{AnyElement, Context, FontWeight, Hsla, Window, div, prelude::*};
use qubit_kube::checks::{self as kc, Finding, Report, Section, Severity};
use qubit_ui::{QubitTheme, Transition, hex, qubit_glyph, qubit_icon, spx as px, tween_from};
use std::rc::Rc;

/// Fill and text colour for a letter grade.
fn grade_colors(grade: char) -> (Hsla, Hsla) {
    match grade {
        'A' => (widgets::green(), gpui::white()),
        'B' => (hex(0x65a30d), gpui::white()),
        'C' => (widgets::yellow(), hex(0x111111)),
        'D' => (hex(0xe06832), gpui::white()),
        _ => (widgets::red(), gpui::white()),
    }
}

fn severity_badge(s: Severity) -> gpui::Div {
    match s {
        Severity::Error => widgets::badge("ERROR", widgets::red(), gpui::white(), None),
        Severity::Warn => widgets::badge("WARN", widgets::yellow(), hex(0x111111), None),
        Severity::Info => widgets::badge("INFO", hex(0x3b6ff5), gpui::white(), None),
    }
}

/// One line of the findings list: a section's header or one of its findings.
enum ChecksItem {
    Section { sec: usize, shown: usize },
    Finding { sec: usize, f: usize, row: usize },
}

/// The report with the severity floor and filter applied, rebuilt only when one of them or the
/// report changes (never per frame).
pub(crate) struct ChecksFlat {
    report: Rc<Report>,
    items: Vec<ChecksItem>,
}

impl Workspace {
    fn checks_flat(&self) -> Rc<ChecksFlat> {
        let report = self.checks_report();
        let rkey = self.kb.checks_cache.borrow().as_ref().map(|(k, _)| k.clone()).expect("report cached");
        let min = self.kb.checks_min;
        let q = self.filter_query.trim().to_ascii_lowercase();
        let key = (rkey, min, q.clone());
        if let Some((k, flat)) = self.kb.checks_flat.borrow().as_ref()
            && *k == key
        {
            return flat.clone();
        }
        let keep = |f: &Finding| {
            f.severity >= min
                && (q.is_empty()
                    || f.name.to_ascii_lowercase().contains(&q)
                    || f.message.to_ascii_lowercase().contains(&q)
                    || f.namespace.as_deref().is_some_and(|n| n.contains(&q))
                    || f.subject.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains(&q)))
        };
        let mut items = Vec::new();
        let mut row = 0usize;
        for (sec, section) in report.sections.iter().enumerate() {
            let shown: Vec<usize> = section.findings.iter().enumerate().filter(|(_, f)| keep(f)).map(|(i, _)| i).collect();
            if !q.is_empty() && shown.is_empty() {
                continue;
            }
            items.push(ChecksItem::Section { sec, shown: shown.len() });
            for f in shown {
                items.push(ChecksItem::Finding { sec, f, row });
                row += 1;
            }
        }
        let flat = Rc::new(ChecksFlat { report, items });
        // Same namespace, floor and filter (a live refresh): keep the scroll position. Anything
        // else is a new list and starts at the top.
        let same_view = self.kb.checks_flat.borrow().as_ref().is_some_and(|(k, _)| k.0.1 == key.0.1 && k.1 == key.1 && k.2 == key.2);
        let n = flat.items.len();
        if same_view {
            let top = self.kb.checks_list.logical_scroll_top();
            self.kb.checks_list.reset(n);
            if n > 0 {
                self.kb.checks_list.scroll_to(gpui::ListOffset { item_ix: top.item_ix.min(n - 1), offset_in_item: top.offset_in_item });
            }
        } else {
            self.kb.checks_list.reset(n);
        }
        *self.kb.checks_flat.borrow_mut() = Some((key, flat.clone()));
        flat
    }

    fn checks_report(&self) -> Rc<Report> {
        let ctx = self.primary_context_name();
        let pdbs = self
            .kb
            .pdbs
            .as_ref()
            .filter(|(c, _)| *c == ctx)
            .map(|(_, v)| v.as_slice());
        let key = (
            self.snapshot_gen,
            self.selected_namespace.clone(),
            pdbs.is_some(),
        );
        if let Some((k, r)) = self.kb.checks_cache.borrow().as_ref()
            && *k == key
        {
            return r.clone();
        }
        let report = Rc::new(kc::run(
            &self.snapshot,
            pdbs,
            self.selected_namespace.as_deref(),
        ));
        *self.kb.checks_cache.borrow_mut() = Some((key, report.clone()));
        report
    }

    pub(crate) fn render_checks(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let min = self.kb.checks_min;
        let flat = (!self.cluster_cold_loading()).then(|| self.checks_flat());
        let scanned: usize = flat.as_ref().map_or(0, |f| f.report.sections.iter().map(|s| s.scanned).sum());
        let enter_p = tween_from(
            ("checks-in", self.mode_gen),
            0.0,
            1.0,
            Transition::PANEL,
            window,
        );

        let header = widgets::page_header(
            "Checks",
            (!self.cluster_cold_loading()).then(|| format!("{scanned} resources")),
            enter_p,
            [
                self.kb_ns_chip(cx),
                Some(self.kb_segmented(
                    "checks-sev",
                    &[
                        (Severity::Info, "All"),
                        (Severity::Warn, "Warnings"),
                        (Severity::Error, "Errors"),
                    ],
                    min,
                    |this, s, _| this.kb.checks_min = s,
                    cx,
                )),
                Some(self.kb_search_field(220.0, cx)),
            ]
            .into_iter()
            .flatten()
            .collect(),
            &t,
        );

        // Until the cluster's rows arrive there is nothing to grade: no "A, score 100".
        if self.cluster_cold_loading() {
            let c = qubit_ui::bone_color(&t);
            let body = qubit_ui::skeleton(window, cx)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .px(px(16.0))
                        .py(px(12.0))
                        .child(qubit_ui::bone(42.0, 42.0, c).rounded(px(10.0)))
                        .child(div().flex().flex_col().gap(px(9.0)).child(qubit_ui::bone(96.0, 11.0, c)).child(qubit_ui::bone(230.0, 8.0, c))),
                )
                .child(widgets::hairline(&t))
                .child(qubit_ui::skeleton_list(
                    9,
                    qubit_ui::SkelRow { height: 52.0, lead: Some((15.0, false)), sub: true, trailing: &[58.0] },
                    c,
                ));
            return widgets::list_page(header, body, &t);
        }
        let flat = flat.expect("built unless cold loading");
        let report = &flat.report;

        let (g_bg, g_fg) = grade_colors(report.grade());
        let counts = [
            (report.count(Severity::Error), "Errors", widgets::red()),
            (report.count(Severity::Warn), "Warnings", widgets::yellow()),
            (report.count(Severity::Info), "Info", hex(0x3b6ff5)),
        ];
        let summary = div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(
                div()
                    .size(px(42.0))
                    .rounded(px(10.0))
                    .bg(g_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .text_size(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(g_fg)
                    .child(report.grade().to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.ink)
                            .child(format!("Score {}", report.score)),
                    )
                    .child(div().flex().items_center().gap(px(12.0)).children(
                        counts.into_iter().map(|(n, label, color)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child(widgets::status_dot(color, 7.0))
                                .child(format!("{n} {label}"))
                        }),
                    )),
            )
            .child(div().flex_1())
            .child(div().text_size(px(12.0)).text_color(t.muted).child(
                match &self.selected_namespace {
                    Some(ns) => format!("Namespace {ns}"),
                    None => "All namespaces".to_string(),
                },
            ));

        let p = tween_from(
            ("checks-rows", min as usize),
            0.0,
            1.0,
            Transition::PANEL,
            window,
        );

        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(summary)
            .child(widgets::hairline(&t))
            .child(if flat.items.is_empty() {
                widgets::empty_state("shield-check", "Nothing to show", None, None, &t)
                    .into_any_element()
            } else {
                // Only the rows in view are built, so thousands of findings scroll and repaint
                // as quickly as a handful.
                gpui::list(
                    self.kb.checks_list.clone(),
                    cx.processor(move |this, ix, _window, cx| this.render_checks_item(ix, p, cx)),
                )
                .flex_1()
                .min_h_0()
                .pb(px(8.0))
                .into_any_element()
            });
        widgets::list_page(header, body, &t)
    }

    fn render_checks_item(&mut self, ix: usize, p: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(flat) = self.kb.checks_flat.borrow().as_ref().map(|(_, f)| f.clone()) else {
            return div().into_any_element();
        };
        match flat.items.get(ix) {
            Some(ChecksItem::Section { sec, shown }) => self.render_checks_section_header(&flat.report.sections[*sec], *shown, cx),
            Some(ChecksItem::Finding { sec, f, row }) => self.render_finding_row(*row, &flat.report.sections[*sec].findings[*f], p, cx),
            None => div().into_any_element(),
        }
    }

    fn render_checks_section_header(
        &self,
        s: &Section,
        shown: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let grade = kc::grade(s.score);
        let (bg, fg) = grade_colors(grade);
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(22.0))
            .pt(px(14.0))
            .pb(px(4.0))
            .child(qubit_glyph(s.kind.icon(), 14.0, t.muted))
            .child(widgets::section_title(s.kind.label(), &t))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(t.muted)
                    .child(format!("{} scanned", s.scanned)),
            )
            .child(div().flex_1())
            .when(shown == 0, |d| {
                d.child(qubit_icon("circle-check", 14.0, widgets::green()))
            })
            .child(widgets::badge(format!("{grade} {}", s.score), bg, fg, None))
            .into_any_element()
    }

    fn render_finding_row(
        &self,
        ix: usize,
        f: &Finding,
        p: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let (kind, uid) = (f.kind, f.uid.clone());
        let selected = self.selected_uid.as_deref() == Some(f.uid.as_str());
        let row = widgets::list_row(("finding", ix), &t)
            .h(px(32.0))
            .cursor_pointer()
            .when(selected, |d| d.bg(t.pane))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.kb_inspect(kind, &uid, window, cx);
            }))
            .child(
                div()
                    .w(px(54.0))
                    .flex_shrink_0()
                    .flex()
                    .child(severity_badge(f.severity)),
            )
            .child(
                div()
                    .w(px(280.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .when(self.selected_namespace.is_none(), |d| {
                        d.when_some(f.namespace.clone(), |d, ns| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child(format!("{ns}/")),
                            )
                        })
                    })
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.ink)
                            .child(f.name.clone()),
                    ),
            )
            .when_some(f.subject.clone(), |d, s| d.child(widgets::chip(s, &t)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(t.ink_soft)
                    .child(f.message.clone()),
            );
        widgets::row_settle(row, ix, p).into_any_element()
    }
}
