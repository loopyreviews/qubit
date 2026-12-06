//! Snippets: saved commands you can type into an open session or run on a host (which opens
//! a new tab with the snippet as its startup command).

use super::modal::{Modal, Sheet};
use super::widgets::{
    Tone, btn, chips, empty_state, field, form_field, icon_btn, list_page, list_row, menu_option,
    page_header, parse_color, row_settle, search_field,
};
use super::{F, SshWorkspace, validate};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_model::{ItemId, ItemKind, Snippet, SshStatus, VaultItem};
use qubit_ui::{Ease, FONT_MONO, QubitTheme, Transition, qubit_icon, spx as px, tween_from};

impl SshWorkspace {
    pub fn prefill_snippet(&mut self, id: Option<ItemId>, cx: &mut Context<Self>) {
        let s = id
            .and_then(|i| match self.item(i).map(|x| &x.item) {
                Some(VaultItem::Snippet(s)) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();
        self.set_val(F::SLabel, &s.label, cx);
        self.set_val(F::SScript, &s.script, cx);
        self.set_val(F::STags, &s.tags.join(", "), cx);
    }

    pub fn submit_snippet(&mut self, id: Option<ItemId>, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.val(F::SLabel, cx).trim().to_string();
        let script = self.val(F::SScript, cx);
        if label.is_empty() || script.trim().is_empty() {
            cx.notify();
            return;
        }
        let tags = validate::split_list(&self.val(F::STags, cx));
        let vault_id = id.and_then(|i| self.item(i).map(|x| x.vault_id)).or_else(|| self.target_vault());
        let Some(vault_id) = vault_id else { return };
        self.close_modal(window, cx);
        let snip = Snippet { label, script, tags };
        self.vault_op(
            cx,
            "Saving the snippet",
            move |v| async move { v.save_item(vault_id, id, VaultItem::Snippet(snip)).await },
            |_, _, _| {},
        );
    }

    pub fn sheet_snippet(&mut self, id: Option<ItemId>, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let label_err = self.err(F::SLabel, |v| validate::required(v, "a label"), cx);
        let script_err = self.err(F::SScript, |v| validate::required(v, "a command"), cx);
        let ok = !self.val(F::SLabel, cx).trim().is_empty() && !self.val(F::SScript, cx).trim().is_empty();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(form_field("Label", field(self.input(F::SLabel), None, label_err, self.is_focused(F::SLabel, window, cx), &t), &t))
            .child(form_field("Script", field(self.input(F::SScript), None, script_err, self.is_focused(F::SScript, window, cx), &t), &t))
            .child(form_field("Tags", field(self.input(F::STags), Some("tag"), None, self.is_focused(F::STags, window, cx), &t), &t));
        Sheet::new(if id.is_some() { "Edit snippet" } else { "New snippet" })
            .body(body)
            .primary(if id.is_some() { "Save" } else { "Create" }, Tone::Create, ok)
            .width(480.0)
    }

    /// Run on: open sessions first (typed in), then hosts (new tab with the snippet at start).
    pub fn sheet_run_snippet(&mut self, id: ItemId, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let label = self.label_of(id).unwrap_or_default();
        let sessions: Vec<(u64, String)> = self
            .tabs
            .iter()
            .filter(|tab| tab.status == SshStatus::Connected)
            .map(|tab| (tab.id, tab.title.to_string()))
            .collect();
        let hosts: Vec<(ItemId, String, &'static str, Option<String>)> = self
            .all_of(ItemKind::Host)
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => Some((i.id, super::resolve::display_name(h), super::widgets::host_glyph(h.icon.as_deref(), h.os.as_deref()), h.color.clone())),
                _ => None,
            })
            .collect();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (tab, title) in sessions {
            rows.push(
                menu_option(SharedString::from(format!("run-tab-{tab}")), "terminal", Some(super::widgets::green()), title, Some("Open session".into()), false, &t)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.modal = None;
                        this.run_snippet_in_tab(id, tab, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        for (host, name, os, color) in hosts {
            rows.push(
                menu_option(
                    SharedString::from(format!("run-host-{host}")),
                    os,
                    parse_color(color.as_deref()),
                    name,
                    Some("New session".into()),
                    false,
                    &t,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.modal = None;
                    this.run_snippet_on_host(id, host, window, cx);
                }))
                .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(div().p(px(8.0)).text_size(px(12.5)).text_color(t.muted).child("Add a host first.").into_any_element());
        }
        Sheet::new(format!("Run {label}"))
            .body(div().id("run-snippet-list").max_h(px(360.0)).overflow_y_scroll().flex().flex_col().gap(px(2.0)).children(rows))
            .width(420.0)
    }

    pub fn run_snippet_on_host(&mut self, snippet: ItemId, host: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        let script = match self.item(snippet).map(|i| &i.item) {
            Some(VaultItem::Snippet(s)) => s.script.clone(),
            _ => return,
        };
        self.connect_with(host, true, Some(script), window, cx);
    }

    pub(crate) fn render_snippets(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let settle = tween_from(("ssh-sn-settle", self.reorg_gen + self.view_gen * 7919), 0.0, 1.0, Transition::ms(260, Ease::SWIFT), window);
        let q = self.filter.trim().to_ascii_lowercase();
        let rows: Vec<(ItemId, Snippet)> = self
            .scoped(ItemKind::Snippet)
            .filter_map(|i| match &i.item {
                VaultItem::Snippet(s) => Some((i.id, s.clone())),
                _ => None,
            })
            .filter(|(_, s)| {
                let hay = format!("{} {} {}", s.label, s.script, s.tags.join(" ")).to_ascii_lowercase();
                q.is_empty() || q.split_whitespace().all(|w| hay.contains(w))
            })
            .collect();
        let total = self.scoped(ItemKind::Snippet).count();
        let header = page_header(
            "Snippets",
            Some(if rows.len() == total { total.to_string() } else { format!("{} / {total}", rows.len()) }),
            enter,
            vec![
                search_field(self.input(F::Filter), 220.0, &t).into_any_element(),
                btn("sn-new", "New snippet", Some("plus"), Tone::Create, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::Snippet { id: None }, window, cx)))
                    .into_any_element(),
            ],
            &t,
        );
        if total == 0 && self.first_sync_pending() {
            return list_page(header, self.sync_skeleton(qubit_ui::SkelRow::LIST, window, cx), &t);
        }
        if total == 0 {
            return list_page(
                header,
                empty_state(
                    "code",
                    "No snippets yet",
                    Some("Save commands you type often.".into()),
                    Some(
                        btn("sn-empty", "New snippet", Some("plus"), Tone::Create, true, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::Snippet { id: None }, window, cx)))
                            .into_any_element(),
                    ),
                    &t,
                ),
                &t,
            );
        }
        if rows.is_empty() {
            return list_page(header, empty_state("search", "No snippets match", None, None, &t), &t);
        }
        let can_type = self.active().is_some_and(|a| a.status == SshStatus::Connected);
        let items: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, (id, s))| {
                let first = s.script.lines().next().unwrap_or("").to_string();
                let more = s.script.lines().count().saturating_sub(1);
                let title = s.label.clone();
                let row = list_row(SharedString::from(format!("sn-{id}")), &t)
                    .h(px(52.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Snippet { id: Some(id) }, window, cx)))
                    .child(qubit_icon("code", 15.0, t.ink_soft))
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
                                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(s.label.clone()))
                                    .child(chips(&s.tags, 3, &t)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(div().min_w_0().truncate().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.muted).child(first))
                                    .when(more > 0, |d| d.child(div().flex_shrink_0().text_size(px(11.5)).text_color(t.muted).child(format!("+{more} lines")))),
                            ),
                    )
                    .when(can_type, |d| {
                        d.child(
                            btn(SharedString::from(format!("sn-type-{id}")), "Type", Some("terminal"), Tone::Secondary, true, &t)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.set_view(super::SshView::Terminal, window, cx);
                                    this.run_snippet_in_active(id, window, cx);
                                })),
                        )
                    })
                    .child(
                        btn(SharedString::from(format!("sn-run-{id}")), "Run", Some("player-play"), Tone::Primary, true, &t)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_modal(Modal::RunSnippet { id }, window, cx);
                            })),
                    )
                    .child(
                        icon_btn(SharedString::from(format!("sn-del-{id}")), "trash", &t).on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_modal(Modal::ConfirmDelete { id, title: title.clone() }, window, cx)
                        })),
                    );
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        list_page(header, div().id("sn-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(items), &t)
    }
}
