//! The Release inspector tab for Helm releases: values (user-supplied or computed), manifest,
//! notes and revision history, with rollback per revision and uninstall.
//!
//! Rollback and uninstall run natively (see `qubit_kube::helm_ops`); a release whose operation
//! has hooks goes through the `helm` binary instead, and the confirm modal and toast say so.

use super::Confirm;
use crate::ssh::widgets::{Tone, badge, btn, green, neutral, red, yellow};
use crate::workspace::{Workspace, tokio_rt};
use chrono::Local;
use gpui::{AnyElement, ClipboardItem, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_kube::helm_ops::{self, HelmOpError, HelmRevision};
use qubit_kube::ResourceRow;
use qubit_ui::{
    FONT_MONO, FONT_SANS, QubitTheme, alpha, hex, qubit_obsidian_pane, qubit_obsidian_pill,
    selectable_highlighted_text, spx as px, yaml_document_highlights,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelmSection {
    #[default]
    Values,
    Manifest,
    Notes,
    History,
}

impl HelmSection {
    const ALL: [HelmSection; 4] = [Self::Values, Self::Manifest, Self::Notes, Self::History];
    fn label(self) -> &'static str {
        match self {
            Self::Values => "Values",
            Self::Manifest => "Manifest",
            Self::Notes => "Notes",
            Self::History => "History",
        }
    }
}

#[derive(Default)]
pub struct HelmView {
    pub uid: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    /// Newest first.
    pub history: Vec<HelmRevision>,
    pub section: HelmSection,
    pub all_values: bool,
    pub generation: u64,
}

/// Hooks a release defines for an operation, e.g. "pre-delete hooks".
pub(super) fn hooks_for(rev: &HelmRevision, events: &[&str]) -> Option<String> {
    let found: Vec<String> = rev.hook_events().into_iter().filter(|e| events.contains(&e.as_str())).collect();
    (!found.is_empty()).then(|| format!("{} hooks", found.join(" and ")))
}

fn status_badge(status: &str, t: &QubitTheme) -> gpui::Div {
    let (bg, fg) = match status {
        "deployed" => (green(), gpui::white()),
        "failed" => (red(), gpui::white()),
        s if s.starts_with("pending") || s == "uninstalling" => (yellow(), hex(0x111111)),
        _ => (neutral(t), gpui::white()),
    };
    let label = match status {
        "deployed" => "Deployed".to_string(),
        "superseded" => "Superseded".to_string(),
        "failed" => "Failed".to_string(),
        "uninstalled" => "Uninstalled".to_string(),
        other => {
            let mut s = other.replace('-', " ");
            if let Some(f) = s.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            s
        }
    };
    badge(label, bg, fg, None)
}

impl Workspace {
    /// Load the history of a release (demo releases get a made-up one).
    pub fn kc_load_helm(&mut self, row: &ResourceRow, cx: &mut Context<Self>) {
        let is_demo = self.is_demo_active();
        let h = &mut self.kc.helm;
        h.uid = Some(row.uid.clone());
        h.error = None;
        h.generation = h.generation.wrapping_add(1);
        let g = h.generation;
        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        if is_demo {
            let cell = |i: usize| row.cells.get(i).cloned().unwrap_or_default();
            let rev = cell(2).parse().unwrap_or(1);
            h.history = helm_ops::demo_history(&row.name, &ns, &cell(0), &cell(1), rev);
            h.loading = false;
            cx.notify();
            return;
        }
        h.loading = true;
        h.history.clear();
        let ctx_name = self.active_context_name();
        let name = row.name.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let _ = tx.send(helm_ops::release_history(&ctx_name, &ns, &name).await);
        });
        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| {
                if ws.kc.helm.generation != g {
                    return;
                }
                ws.kc.helm.loading = false;
                match res {
                    Ok(h) => ws.kc.helm.history = h,
                    Err(e) => ws.kc.helm.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn kc_ask_rollback(&mut self, row: &ResourceRow, to: i64, cx: &mut Context<Self>) {
        if self.kc_read_only() {
            self.show_toast("Read-only mode".into(), cx);
            return;
        }
        let Some(target) = self.kc.helm.history.iter().find(|r| r.version == to) else { return };
        let hooks = hooks_for(target, &["pre-rollback", "post-rollback"]);
        let next = self.kc.helm.history.first().map(|r| r.version + 1).unwrap_or(to + 1);
        let namespace = row.namespace.clone().unwrap_or_else(|| "default".into());
        self.kc_open_confirm(Confirm::HelmRollback { namespace, name: row.name.clone(), to, next, hooks }, cx);
    }

    pub fn kc_ask_uninstall(&mut self, row: &ResourceRow, cx: &mut Context<Self>) {
        if self.kc_read_only() {
            self.show_toast("Read-only mode".into(), cx);
            return;
        }
        // History may not be loaded when this comes from the row menu; hooks are then checked
        // by the native uninstall itself, which falls back to helm.
        let hooks = self
            .kc
            .helm
            .history
            .first()
            .filter(|_| self.kc.helm.uid.as_deref() == Some(row.uid.as_str()))
            .and_then(|r| hooks_for(r, &["pre-delete", "post-delete"]));
        let namespace = row.namespace.clone().unwrap_or_else(|| "default".into());
        self.kc_open_confirm(Confirm::HelmUninstall { namespace, name: row.name.clone(), hooks }, cx);
    }

    fn kc_finish_helm_op(&mut self, res: Result<helm_ops::HelmOpOutcome, String>, cx: &mut Context<Self>) {
        self.kc.confirm_busy = false;
        self.kc.confirm = None;
        match res {
            Ok(out) => {
                let via = if out.via_helm { " (via helm)" } else { "" };
                self.show_toast(format!("{}{via}", out.summary), cx);
            }
            Err(e) => self.show_toast(e, cx),
        }
        // Reload the history and the cluster so the table reflects the new revision.
        self.kc.helm.uid = None;
        self.refresh_cluster(cx);
        cx.notify();
    }

    pub fn kc_helm_rollback(&mut self, namespace: String, name: String, to: i64, cx: &mut Context<Self>) {
        if self.is_demo_active() {
            // Simulate: a new deployed revision that copies `to`.
            let h = &mut self.kc.helm;
            if let (Some(cur), Some(target)) = (h.history.first().cloned(), h.history.iter().find(|r| r.version == to).cloned()) {
                let now = Local::now().to_rfc3339();
                let rel = helm_ops::build_rollback_release(&cur.release, &target.release, &now);
                for r in h.history.iter_mut().filter(|r| r.status == "deployed") {
                    helm_ops::set_status(&mut r.release, "superseded", None);
                    r.status = "superseded".into();
                }
                let mut rel = rel;
                helm_ops::set_status(&mut rel, "deployed", Some(&format!("Rollback to {to}")));
                let rev = HelmRevision::from_release(rel, helm_ops::release_secret_name(&name, cur.version + 1));
                h.history.insert(0, rev);
            }
            self.kc.confirm_busy = false;
            self.kc.confirm = None;
            self.show_toast(format!("Rolled back {name} to revision {to}"), cx);
            return;
        }
        let ctx_name = self.active_context_name();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = match helm_ops::rollback(&ctx_name, &namespace, &name, to).await {
                Ok(o) => Ok(o),
                Err(HelmOpError::NeedsHelm(_)) => helm_ops::rollback_with_helm(&ctx_name, &namespace, &name, to).await.map_err(|e| format!("{e:#}")),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| ws.kc_finish_helm_op(res, cx));
        })
        .detach();
    }

    pub fn kc_helm_uninstall(&mut self, namespace: String, name: String, cx: &mut Context<Self>) {
        if self.is_demo_active() {
            self.kc.confirm_busy = false;
            self.kc.confirm = None;
            self.show_toast("The demo cluster can't uninstall releases".into(), cx);
            return;
        }
        let ctx_name = self.active_context_name();
        let (tx, rx) = futures::channel::oneshot::channel();
        tokio_rt().spawn(async move {
            let res = match helm_ops::uninstall(&ctx_name, &namespace, &name).await {
                Ok(o) => Ok(o),
                Err(HelmOpError::NeedsHelm(_)) => helm_ops::uninstall_with_helm(&ctx_name, &namespace, &name).await.map_err(|e| format!("{e:#}")),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| ws.kc_finish_helm_op(res, cx));
        })
        .detach();
    }

    /// The Release inspector tab.
    pub fn kc_render_release(&self, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let h = &self.kc.helm;
        let section = h.section;
        let current = h.history.first();

        let seg = div().flex().items_center().gap(px(2.0)).children(HelmSection::ALL.into_iter().map(|s| {
            qubit_obsidian_pill(SharedString::from(format!("kc-helm-{}", s.label())), s.label(), s == section, &t).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.kc.helm.section = s;
                    cx.notify();
                },
            ))
        }));

        let text: Option<String> = current.map(|r| match section {
            HelmSection::Values => {
                if h.all_values {
                    helm_ops::values_yaml(&r.computed_values())
                } else {
                    helm_ops::values_yaml(&r.user_values())
                }
            }
            HelmSection::Manifest => r.manifest().trim().to_string(),
            HelmSection::Notes => r.notes().trim_end().to_string(),
            HelmSection::History => String::new(),
        });

        let right = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .when(section == HelmSection::Values, |d| {
                d.child(
                    qubit_obsidian_pill("kc-helm-user", "User", !h.all_values, &t).on_click(cx.listener(|this, _, _, cx| {
                        this.kc.helm.all_values = false;
                        cx.notify();
                    })),
                )
                .child(
                    qubit_obsidian_pill("kc-helm-all", "All", h.all_values, &t).on_click(cx.listener(|this, _, _, cx| {
                        this.kc.helm.all_values = true;
                        cx.notify();
                    })),
                )
            })
            .when_some(text.clone().filter(|s| !s.is_empty()), |d, txt| {
                d.child(qubit_obsidian_pill("kc-helm-copy", "Copy", false, &t).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(txt.clone()));
                    this.show_toast("Copied".into(), cx);
                })))
            });

        let toolbar = div()
            .mx(px(10.0))
            .mt(px(10.0))
            .px(px(4.0))
            .py(px(3.0))
            .rounded(px(999.0))
            .bg(t.obsidian_code)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(seg)
            .child(right);

        let muted = |s: String| {
            div()
                .p(px(14.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .font_family(FONT_SANS)
                .text_size(px(12.0))
                .text_color(t.obsidian_muted)
                .child(s)
        };

        let body: AnyElement = if h.loading {
            qubit_ui::skeleton(window, cx)
                .size_full()
                .overflow_hidden()
                .child(qubit_ui::skeleton_lines(18, true, qubit_ui::obsidian_bone_color(&t)))
                .into_any_element()
        } else if let Some(err) = &h.error {
            div()
                .p(px(14.0))
                .font_family(FONT_MONO)
                .text_size(px(11.5))
                .text_color(t.code_err())
                .child(err.clone())
                .into_any_element()
        } else if current.is_none() {
            muted("No revisions found".into()).into_any_element()
        } else if section == HelmSection::History {
            self.kc_render_history(row, cx)
        } else {
            let text = text.unwrap_or_default();
            if text.trim().is_empty() || text.trim() == "{}" {
                let msg = match section {
                    HelmSection::Values if !h.all_values => "No user-supplied values",
                    HelmSection::Values => "No values",
                    HelmSection::Manifest => "Empty manifest",
                    _ => "This chart has no notes",
                };
                muted(msg.into()).into_any_element()
            } else {
                let lines: Vec<String> = text.lines().take(5000).map(String::from).collect();
                let nums: String = (1..=lines.len()).map(|n| format!("{n:>4}")).collect::<Vec<_>>().join("\n");
                let (doc, hl) = if section == HelmSection::Notes {
                    (SharedString::from(lines.join("\n")), Vec::new())
                } else {
                    yaml_document_highlights(&lines, &t)
                };
                div()
                    .id(SharedString::from(format!("kc-helm-scroll-{}", section.label())))
                    .flex_1()
                    .overflow_scroll()
                    .p(px(12.0))
                    .font_family(FONT_MONO)
                    .text_size(px(11.5))
                    .line_height(px(18.0))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.0))
                            .when(section != HelmSection::Notes, |d| {
                                d.child(
                                    div()
                                        .w(px(34.0))
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .text_color(alpha(t.obsidian_muted, 0.55))
                                        .child(nums),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when(section != HelmSection::Notes, |d| d.whitespace_nowrap())
                                    .text_color(t.obsidian_ink)
                                    .child(selectable_highlighted_text(
                                        format!("kc-helm-{}-{}-{}", row.uid, section.label(), h.all_values),
                                        doc,
                                        hl,
                                        alpha(t.accent, 0.38),
                                    )),
                            ),
                    )
                    .into_any_element()
            }
        };

        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }

    fn kc_render_history(&self, row: &ResourceRow, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let read_only = self.kc_read_only();
        let h = &self.kc.helm;
        let current = h.history.first().map(|r| r.version);
        div()
            .id("kc-helm-history")
            .flex_1()
            .overflow_y_scroll()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(h.history.iter().enumerate().map(|(i, r)| {
                let is_current = Some(r.version) == current;
                let when = r
                    .updated
                    .map(|d| d.with_timezone(&Local).format("%b %-d %Y, %H:%M").to_string())
                    .unwrap_or_default();
                let to = r.version;
                let row_c = row.clone();
                div()
                    .id(("kc-helm-rev", i))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .bg(if is_current { alpha(t.obsidian_ink, 0.06) } else { gpui::transparent_black() })
                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.08)))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(30.0))
                            .flex_shrink_0()
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.0))
                            .text_color(t.obsidian_ink)
                            .child(format!("{}", r.version)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(status_badge(&r.status, &t))
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(12.5))
                                            .text_color(t.obsidian_ink)
                                            .truncate()
                                            .child(r.chart.clone()),
                                    )
                                    .when(!r.app_version.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .text_color(t.obsidian_muted)
                                                .child(format!("app {}", r.app_version)),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(11.5))
                                    .text_color(t.obsidian_muted)
                                    .truncate()
                                    .child(if r.description.is_empty() { when.clone() } else { format!("{when} · {}", r.description) }),
                            ),
                    )
                    .when(!is_current && !read_only, |d| {
                        d.child(
                            btn(("kc-helm-rollback", i), "Roll back", Some("arrow-back-up"), Tone::Secondary, true, &t)
                                .h(px(26.0))
                                .px(px(10.0))
                                .text_size(px(12.0))
                                .on_click(cx.listener(move |this, _, _, cx| this.kc_ask_rollback(&row_c, to, cx))),
                        )
                    })
            }))
            .into_any_element()
    }
}
