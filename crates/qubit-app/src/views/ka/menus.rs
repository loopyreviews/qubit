//! Menu rows and small controls the shared views place at their hook points.

use crate::workspace::{ActivePopover, InspectorTab, Workspace};
use gpui::{AnyElement, Context, Stateful, div, prelude::*};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{QubitTheme, alpha, qubit_icon, qubit_obsidian_pill, spx as px};

impl Workspace {
    /// This slice's rows for a resource menu, built with the host menu's own row style
    /// (`make(id, icon, label)`); clicking one closes the menu and runs the action.
    pub(crate) fn ka_menu_rows(
        &self,
        row: &ResourceRow,
        make: impl Fn(&'static str, &'static str, &'static str) -> Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.ka_menu_actions(row)
            .into_iter()
            .map(|a| {
                let uid = row.uid.clone();
                make(a.id(), a.icon(), a.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.popover = ActivePopover::None;
                        this.run_ka_action(a, &uid, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// Bottom row of a menu in read-only mode, saying why changes are missing.
    pub(crate) fn ka_read_only_row(&self, t: &QubitTheme) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(9.0))
            .h(px(30.0))
            .px(px(10.0))
            .child(qubit_icon("lock", 13.5, t.muted))
            .child(div().text_size(px(12.5)).text_color(t.muted).child("Read-only"))
            .into_any_element()
    }

    /// Shell / Attach switch in the Exec tab's bar (pods only).
    pub(crate) fn ka_exec_mode_pills(&self, row: &ResourceRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        if row.kind != ResourceKind::Pods {
            return None;
        }
        let t = QubitTheme::of(cx);
        let attach = self.ka.attach_uid.as_deref() == Some(row.uid.as_str());
        let pill = |id: &'static str, label: &'static str, active: bool, to_attach: bool, uid: String, cx: &mut Context<Self>| {
            qubit_obsidian_pill(id, label, active, &t).h(px(24.0)).when(!active, |p| {
                p.on_click(cx.listener(move |this, _, window, cx| {
                    this.ka.attach_uid = to_attach.then(|| uid.clone());
                    this.set_inspector_tab(InspectorTab::Exec, window, cx);
                    this.start_exec_session(window, cx);
                }))
            })
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(999.0))
                .bg(alpha(t.obsidian_ink, 0.05))
                .child(pill("ka-exec-shell", "Shell", !attach, false, row.uid.clone(), cx))
                .child(pill("ka-exec-attach", "Attach", attach, true, row.uid.clone(), cx))
                .into_any_element(),
        )
    }
}

impl Workspace {
    /// Lock in the topbar's context pill while the context is read-only.
    pub(crate) fn ka_context_pill_lock(&self, t: &QubitTheme) -> Option<AnyElement> {
        self.read_only().then(|| qubit_icon("lock", 11.5, t.muted).into_any_element())
    }

    /// Lock next to a read-only context in the context picker.
    pub(crate) fn ka_context_row_lock(&self, context: &str, t: &QubitTheme) -> Option<AnyElement> {
        (self.ka.ro_forced || self.ka.ro.is_on(context)).then(|| qubit_icon("lock", 12.0, t.muted).into_any_element())
    }

    /// Read-only switches at the bottom of the context picker.
    pub(crate) fn render_ka_read_only_toggles(&self, window: &mut gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let ctx = self.active_context_name();
        let here = self.read_only();
        let default_on = self.ka.ro.default_on;
        let forced = self.ka.ro_forced;
        let row = |id: &'static str, label: String, on: bool, window: &mut gpui::Window| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .h(px(qubit_ui::MENU_ROW_H + 2.0))
                .px(px(10.0))
                .rounded(px(qubit_ui::MENU_ROW_RADIUS))
                .when(!forced, |d| d.cursor_pointer().hover(|s| s.bg(qubit_ui::menu_hover(&t))))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(qubit_ui::MENU_TEXT))
                        .text_color(t.ink)
                        .child(label),
                )
                .child(crate::ssh::widgets::switch((id, 1usize), on, window, &t))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(qubit_ui::menu_separator(&t))
            .child(row("ka-ro-here", format!("Read-only for {}", self.context_label(&ctx)), here, window).when(!forced, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.toggle_read_only_context(cx)))
            }))
            .child(row("ka-ro-default", "Read-only by default".into(), default_on, window).when(!forced, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| this.set_read_only_default(!default_on, cx)))
            }))
            .into_any_element()
    }
}
