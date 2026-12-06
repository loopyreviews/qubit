//! Known hosts: server keys you've trusted, with remove and import from `~/.ssh/known_hosts`.

use super::modal::{Modal, Sheet};
use super::widgets::{
    Tone, ago, btn, check, empty_state, icon_btn, list_page, list_row, mono_pill, page_header,
    row_settle, search_field,
};
use super::{F, SshWorkspace};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_model::{ItemId, ItemKind, KnownHost, VaultItem};
use qubit_ui::{Ease, FONT_MONO, QubitTheme, Transition, qubit_icon, spx as px, tween_from};
use std::collections::HashSet;

impl SshWorkspace {
    pub fn start_import_known_hosts(&mut self, cx: &mut Context<Self>) {
        let path = super::hosts::home().join(".ssh/known_hosts");
        self.spawn_tokio(cx, async move { qubit_ssh::import_known_hosts(&path) }, |s, res, cx| {
            let (entries, error) = match res {
                Ok(e) => (e, None),
                Err(e) => (Vec::new(), Some(format!("{e:#}"))),
            };
            let have: HashSet<(String, String)> = s
                .all_of(ItemKind::KnownHost)
                .filter_map(|i| match &i.item {
                    VaultItem::KnownHost(k) => Some((k.host.clone(), k.fingerprint.clone())),
                    _ => None,
                })
                .collect();
            let selected = entries
                .iter()
                .enumerate()
                .filter(|(_, k)| !have.contains(&(k.host.clone(), k.fingerprint.clone())))
                .map(|(i, _)| i)
                .collect();
            s.modal = Some(Modal::ImportKnownHosts { entries, selected, error });
            s.modal_gen = s.modal_gen.wrapping_add(1);
            cx.notify();
        });
    }

    pub fn sheet_import_known_hosts(
        &mut self,
        entries: Vec<KnownHost>,
        selected: HashSet<usize>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> Sheet {
        let t = QubitTheme::of(cx);
        let n = selected.len();
        let body = if let Some(e) = error {
            super::widgets::error_line(e).into_any_element()
        } else if entries.is_empty() {
            div().text_size(px(12.5)).text_color(t.muted).child("No readable entries. Hashed entries are skipped.").into_any_element()
        } else {
            div()
                .id("import-kh-list")
                .max_h(px(360.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(entries.iter().enumerate().map(|(i, k)| {
                    let on = selected.contains(&i);
                    div()
                        .id(("import-kh", i))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Modal::ImportKnownHosts { selected, .. }) = this.modal.as_mut()
                                && !selected.remove(&i)
                            {
                                selected.insert(i);
                            }
                            cx.notify();
                        }))
                        .child(check(on, &t))
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(k.host.clone()))
                        .child(div().flex_1().min_w_0().truncate().font_family(FONT_MONO).text_size(px(11.0)).text_color(t.muted).child(k.fingerprint.clone()))
                        .child(mono_pill(k.key_type.clone(), &t))
                }))
                .into_any_element()
        };
        Sheet::new("Import from ~/.ssh/known_hosts")
            .body(body)
            .primary(if n == 1 { "Import 1 key".to_string() } else { format!("Import {n} keys") }, Tone::Create, n > 0)
            .width(560.0)
    }

    pub fn submit_import_known_hosts(&mut self, entries: Vec<KnownHost>, selected: HashSet<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vault_id) = self.target_vault() else { return };
        let picked: Vec<KnownHost> = entries
            .into_iter()
            .enumerate()
            .filter(|(i, _)| selected.contains(i))
            .map(|(_, mut k)| {
                k.added_at.get_or_insert_with(chrono::Utc::now);
                k
            })
            .collect();
        let n = picked.len();
        self.close_modal(window, cx);
        self.vault_op(
            cx,
            "Importing known hosts",
            move |v| async move {
                for k in picked {
                    v.save_item(vault_id, None, VaultItem::KnownHost(k)).await?;
                }
                Ok(())
            },
            move |s, _, cx| s.toast(if n == 1 { "Imported 1 key".into() } else { format!("Imported {n} keys") }, cx),
        );
    }

    pub(crate) fn render_known_hosts(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let settle = tween_from(("ssh-kh-settle", self.reorg_gen + self.view_gen * 7919), 0.0, 1.0, Transition::ms(260, Ease::SWIFT), window);
        let q = self.filter.trim().to_ascii_lowercase();
        let rows: Vec<(ItemId, KnownHost)> = self
            .scoped(ItemKind::KnownHost)
            .filter_map(|i| match &i.item {
                VaultItem::KnownHost(k) => Some((i.id, k.clone())),
                _ => None,
            })
            .filter(|(_, k)| {
                let hay = format!("{} {} {}", k.host, k.key_type, k.fingerprint).to_ascii_lowercase();
                q.is_empty() || q.split_whitespace().all(|w| hay.contains(w))
            })
            .collect();
        let total = self.scoped(ItemKind::KnownHost).count();
        let header = page_header(
            "Known hosts",
            Some(if rows.len() == total { total.to_string() } else { format!("{} / {total}", rows.len()) }),
            enter,
            vec![
                search_field(self.input(F::Filter), 220.0, &t).into_any_element(),
                btn("kh-import", "Import", Some("download"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.start_import_known_hosts(cx)))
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
                    "fingerprint",
                    "No trusted keys yet",
                    Some("Keys you trust when connecting appear here.".into()),
                    Some(
                        btn("kh-empty", "Import known_hosts", Some("download"), Tone::Secondary, true, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.start_import_known_hosts(cx)))
                            .into_any_element(),
                    ),
                    &t,
                ),
                &t,
            );
        }
        if rows.is_empty() {
            return list_page(header, empty_state("search", "No keys match", None, None, &t), &t);
        }
        let items: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, (id, k))| {
                let title = k.host.clone();
                let row = list_row(SharedString::from(format!("kh-{id}")), &t)
                    .child(qubit_icon("fingerprint", 15.0, t.ink_soft))
                    .child(
                        div()
                            .w(px(240.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.ink)
                            .child(k.host.clone()),
                    )
                    .child(mono_pill(k.key_type.clone(), &t))
                    .child(div().flex_1().min_w_0().truncate().font_family(FONT_MONO).text_size(px(11.5)).text_color(t.muted).child(k.fingerprint.clone()))
                    .when_some(k.added_at, |d, at| d.child(div().flex_shrink_0().text_size(px(11.5)).text_color(t.muted).child(ago(at))))
                    .child(
                        icon_btn(SharedString::from(format!("kh-del-{id}")), "trash", &t).on_click(cx.listener(move |this, _, window, cx| {
                            this.open_modal(Modal::ConfirmDelete { id, title: title.clone() }, window, cx)
                        })),
                    );
                row_settle(row, ix, settle).into_any_element()
            })
            .collect();
        list_page(header, div().id("kh-scroll").size_full().overflow_y_scroll().py(px(6.0)).children(items), &t)
    }
}
