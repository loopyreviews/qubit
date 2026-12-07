//! Settings › Clusters: each context's display name and icon, and the kubeconfig files.

use super::Page;
use super::view::{Row, row};
use crate::clusters::{CLUSTER_COLORS, CLUSTER_ICONS, CLUSTER_PRESETS, auto_look, squircle, tilde};
use crate::ssh::widgets::{Tone, btn, field, form_field, host_squircle, parse_color};
use crate::workspace::Workspace;
use gpui::{
    AnyElement, Context, Anchor, Focusable, SharedString, Window, anchored, deferred, div, prelude::*,
};
use qubit_kube::KubeContextInfo;
use qubit_ui::{QubitTheme, Transition, alpha, qubit_icon, spx as px, tween_from};
use std::path::PathBuf;
use std::time::Instant;

impl Workspace {
    /// Read which kubeconfig files there are and how many contexts each has.
    pub(crate) fn refresh_kube_files(&mut self) {
        let added = &self.settings.prefs.kubeconfigs;
        self.settings.kube_files = qubit_kube::kubeconfig_paths()
            .into_iter()
            .filter(|p| p.exists() || added.iter().any(|a| PathBuf::from(a) == *p))
            .map(|p| {
                let n = qubit_kube::contexts_in(&p).map(|c| c.len());
                (p, n)
            })
            .collect();
    }

    pub(crate) fn open_cluster_editor(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.cluster_look(&name).and_then(|l| l.name.clone()).unwrap_or_default();
        let placeholder = name.clone();
        self.settings.cluster_name.update(cx, |i, cx| {
            i.set_placeholder(&placeholder, cx);
            i.set_text(&current, cx);
        });
        self.settings.cluster_edit = Some(name);
        self.settings.cluster_edit_gen += 1;
        self.settings.dropdown = None;
        window.focus(&self.settings.cluster_name.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(crate) fn close_cluster_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.settings.cluster_edit.take() {
            self.settings.cluster_edit_closed = Some((name, Instant::now()));
            window.focus(&self.settings.focus, cx);
            cx.notify();
        }
    }

    /// A row per context (its icon, name and an Edit button), then the kubeconfig files.
    pub(super) fn cluster_rows(&mut self, rows: &mut Vec<Row>, window: &mut Window, cx: &mut Context<Self>) {
        let t = QubitTheme::of(cx);
        let contexts: Vec<(usize, KubeContextInfo)> =
            self.contexts.iter().cloned().enumerate().filter(|(_, c)| !c.is_demo).collect();
        for (idx, info) in contexts {
            let label = self.context_label(&info.name);
            let open = self.settings.cluster_edit.as_deref() == Some(info.name.as_str());
            let name = info.name.clone();
            let edit = btn(SharedString::from(format!("set-ctx-edit-{idx}")), "Edit", Some("pencil"), Tone::Secondary, true, &t)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let just_closed = this
                        .settings
                        .cluster_edit_closed
                        .as_ref()
                        .is_some_and(|(n, at)| *n == name && at.elapsed().as_millis() < 250);
                    if this.settings.cluster_edit.as_deref() == Some(name.as_str()) || just_closed {
                        this.close_cluster_editor(window, cx);
                    } else {
                        this.open_cluster_editor(name.clone(), window, cx);
                    }
                }));
            let control = div().relative().child(edit).when(open, |d| {
                d.child(
                    div().absolute().top(px(36.0)).right_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::TopRight)
                                .snap_to_window_with_margin(gpui::px(8.0))
                                .child(self.cluster_editor(&info, window, cx)),
                        )
                        .with_priority(3),
                    ),
                )
            });
            let mut r = row(Page::Clusters, "Contexts", label.clone(), None, control);
            if label != info.name {
                r.why = Some(info.name.clone().into());
            }
            r.lead = Some(squircle(&info, self.cluster_look(&info.name), 30.0, &t));
            r.clip = true;
            rows.push(r);
        }

        let added = self.settings.prefs.kubeconfigs.clone();
        for (i, (path, n)) in self.settings.kube_files.clone().into_iter().enumerate() {
            let key = path.display().to_string();
            let is_added = added.contains(&key);
            let control: AnyElement = if is_added {
                btn(SharedString::from(format!("set-kc-rm-{i}")), "Remove", Some("trash"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_kubeconfig(&key, cx)))
                    .into_any_element()
            } else {
                div().into_any_element()
            };
            // The file's name, then how many contexts it has and the folder it's in.
            let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| tilde(&path));
            let dir = path.parent().map(tilde).unwrap_or_default();
            let mut r = row(Page::Clusters, "Kubeconfigs", file, None, control);
            r.clip = true;
            match n {
                Some(n) => r.why = Some(format!("{n} context{} · {dir}", if n == 1 { "" } else { "s" }).into()),
                None if !path.exists() => r.warn = Some(format!("File not found · {dir}").into()),
                None => r.warn = Some(format!("Can't be read · {dir}").into()),
            }
            rows.push(r);
        }
        let add = btn("set-kc-add", "Add", Some("plus"), Tone::Create, true, &t)
            .on_click(cx.listener(|this, _, _, cx| this.add_kubeconfigs(cx)));
        rows.push(row(Page::Clusters, "Kubeconfigs", "Add kubeconfig", Some("Its contexts join the list"), add));
    }

    /// The name field, the icon (a provider's mark, or a glyph in a colour) and a picture.
    fn cluster_editor(&mut self, info: &KubeContextInfo, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let look = self.cluster_look(&info.name).cloned().unwrap_or_default();
        let (auto_glyph, auto_color) = auto_look(info);
        let icon_now = look.icon.clone();
        let color_now = look.color.clone();
        let has_image = look.image.is_some();
        let fill = parse_color(color_now.as_deref());
        let p = tween_from(("ctx-edit-in", self.settings.cluster_edit_gen), 0.0, 1.0, Transition::OVERLAY, window);
        let focused = self.settings.cluster_name.read(cx).focus_handle(cx).is_focused(window);
        let ctx = info.name.clone();

        let tile = |id: SharedString, on: bool, art: AnyElement| {
            div()
                .id(id)
                .cursor_pointer()
                .rounded(px(9.0))
                .p(px(2.0))
                .border_2()
                .border_color(if on { t.ink } else { gpui::transparent_black() })
                .when(!on, |d| d.hover(|s| s.opacity(0.8)))
                .child(art)
        };

        let presets = div().flex().flex_wrap().gap(px(3.0)).children(CLUSTER_PRESETS.iter().map(|pr| {
            let on = !has_image
                && icon_now.as_deref() == Some(pr.glyph)
                && color_now.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(pr.color));
            let (glyph, color) = (pr.glyph, pr.color);
            let ctx = ctx.clone();
            tile(
                SharedString::from(format!("ctx-preset-{glyph}")),
                on,
                host_squircle(glyph, parse_color(Some(color)), t.hover, t.ink_soft, 24.0).into_any_element(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_cluster_look(&ctx, cx, |l| {
                    l.icon = Some(glyph.to_string());
                    l.color = Some(color.to_string());
                })
            }))
        }));

        // The guess first (picking it clears the icon and colour), then plain glyphs in the colour.
        let glyphs = div().flex().flex_wrap().gap(px(3.0)).children(
            std::iter::once(None).chain(CLUSTER_ICONS.iter().map(|g| Some(*g))).map(|choice| {
                let on = !has_image
                    && match choice {
                        None => icon_now.is_none() && color_now.is_none(),
                        Some(g) => icon_now.as_deref() == Some(g),
                    };
                let art = match choice {
                    None => host_squircle(auto_glyph, parse_color(auto_color), alpha(t.ink, 0.07), t.ink_soft, 24.0),
                    Some(g) => host_squircle(g, fill, alpha(t.ink, 0.07), t.ink_soft, 24.0),
                };
                let ctx = ctx.clone();
                tile(SharedString::from(format!("ctx-icon-{}", choice.unwrap_or("auto"))), on, art.into_any_element()).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.set_cluster_look(&ctx, cx, |l| match choice {
                            None => {
                                l.icon = None;
                                l.color = None;
                            }
                            Some(g) => l.icon = Some(g.to_string()),
                        })
                    }),
                )
            }),
        );

        let colors = div().flex().gap(px(7.0)).px(px(2.0)).children(CLUSTER_COLORS.iter().map(|c| {
            let col = parse_color(Some(c)).unwrap_or(t.muted);
            let on = color_now.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(c));
            let (c_s, ctx) = (c.to_string(), ctx.clone());
            div()
                .id(SharedString::from(format!("ctx-color-{c}")))
                .size(px(22.0))
                .rounded(px(999.0))
                .bg(col)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(on, |d| d.child(qubit_icon("check", 12.0, gpui::white())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let v = if on { None } else { Some(c_s.clone()) };
                    this.set_cluster_look(&ctx, cx, |l| l.color = v)
                }))
        }));

        let (ctx_up, ctx_rm, ctx_reset) = (ctx.clone(), ctx.clone(), ctx.clone());
        let picture = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(2.0))
            .child(
                btn("ctx-img-up", if has_image { "Replace" } else { "Upload" }, Some("upload"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_cluster_image(ctx_up.clone(), cx))),
            )
            .when(has_image, |d| {
                d.child(
                    btn("ctx-img-rm", "Remove", Some("trash"), Tone::Secondary, true, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.clear_cluster_image(&ctx_rm, cx))),
                )
            });

        div()
            .id("ctx-editor")
            .occlude()
            .w(px(352.0))
            .opacity(p)
            .map(|d| qubit_ui::qubit_menu_style(d, &t))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_cluster_editor(window, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(squircle(info, Some(&look), 34.0, &t))
                    .child(div().flex_1().min_w_0().child(field(&self.settings.cluster_name, None, None, focused, &t))),
            )
            .child(form_field("Icon", div().flex().flex_col().gap(px(6.0)).child(presets).child(glyphs), &t))
            .child(form_field("Color", colors, &t))
            .child(form_field("Picture", picture, &t))
            .when(!look.is_empty(), |d| {
                d.child(
                    div().flex().justify_end().child(
                        div()
                            .id("ctx-reset")
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(t.ink_soft)
                            .hover(|s| s.bg(t.pill_secondary))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.clear_cluster_image(&ctx_reset, cx);
                                this.set_cluster_look(&ctx_reset, cx, |l| *l = Default::default());
                                this.settings.cluster_name.update(cx, |i, cx| i.set_text("", cx));
                                window.focus(&this.settings.cluster_name.read(cx).focus_handle(cx), cx);
                            }))
                            .child(qubit_icon("arrow-back-up", 13.0, t.ink_soft))
                            .child("Reset"),
                    ),
                )
            })
    }
}
