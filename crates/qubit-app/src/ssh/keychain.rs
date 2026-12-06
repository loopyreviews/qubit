//! Keychain: SSH keys (generate, import from paste or file, copy public key) and identities
//! (username + password and/or key, reused across hosts).

use super::editor::short_fp;
use super::modal::{Modal, Sheet};
use super::widgets::{
    Tone, badge, btn, copy_btn, empty_state, field, form_field, icon_btn, list_page, list_row,
    choice_option, mono_pill, page_header, row_settle, row_title, search_field, section_title,
};
use super::{Dropdown, F, SshWorkspace, validate};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*};
use qubit_model::{Identity, ItemId, ItemKind, KeyAlgorithm, VaultItem};
use qubit_ui::{Ease, QubitTheme, Transition, qubit_icon, spx as px, tween_from};

const ALGORITHMS: [(KeyAlgorithm, &str); 4] = [
    (KeyAlgorithm::Ed25519, "Fast and small. Use this unless a server can't."),
    (KeyAlgorithm::EcdsaP256, "For servers that want NIST curves"),
    (KeyAlgorithm::EcdsaP384, "Stronger NIST curve"),
    (KeyAlgorithm::Rsa4096, "For old servers"),
];

impl SshWorkspace {
    fn matches_filter(&self, hay: &str) -> bool {
        let q = self.filter.trim().to_ascii_lowercase();
        q.is_empty() || q.split_whitespace().all(|w| hay.to_ascii_lowercase().contains(w))
    }

    pub fn prefill_identity(&mut self, id: Option<ItemId>, cx: &mut Context<Self>) {
        let ident = id
            .and_then(|i| match self.item(i).map(|x| &x.item) {
                Some(VaultItem::Identity(v)) => Some(v.clone()),
                _ => None,
            })
            .unwrap_or_default();
        self.set_val(F::ILabel, &ident.label, cx);
        self.set_val(F::IUsername, &ident.username, cx);
        self.set_val(F::IPassword, ident.password.as_deref().unwrap_or(""), cx);
    }

    pub fn submit_generate_key(&mut self, algorithm: KeyAlgorithm, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.val(F::KLabel, cx).trim().to_string();
        if validate::required(&label, "a label").is_some() {
            cx.notify();
            return;
        }
        let pass = self.val(F::KPassphrase, cx);
        let Some(vault_id) = self.target_vault() else { return };
        self.close_modal(window, cx);
        let pass = (!pass.is_empty()).then_some(pass);
        self.vault_op(
            cx,
            "Generating the key",
            move |v| async move {
                let key = tokio::task::spawn_blocking(move || qubit_ssh::generate_key(algorithm, &label, pass.as_deref()))
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))??;
                v.save_item(vault_id, None, VaultItem::SshKey(key)).await
            },
            |s, _, cx| s.toast("Key generated".into(), cx),
        );
    }

    pub fn submit_import_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.val(F::KLabel, cx).trim().to_string();
        let pem = self.val(F::KPrivate, cx);
        if validate::required(&label, "").is_some() || validate::required(&pem, "").is_some() {
            cx.notify();
            return;
        }
        let pass = self.val(F::KPassphrase, cx);
        let Some(vault_id) = self.target_vault() else { return };
        let pass = (!pass.is_empty()).then_some(pass);
        match qubit_ssh::import_private_key(&label, &pem, pass.as_deref()) {
            Ok(key) => {
                self.close_modal(window, cx);
                self.vault_op(
                    cx,
                    "Saving the key",
                    move |v| async move { v.save_item(vault_id, None, VaultItem::SshKey(key)).await },
                    |s, _, cx| s.toast("Key imported".into(), cx),
                );
            }
            Err(e) => self.toast(format!("Key import failed: {e:#}"), cx),
        }
    }

    /// Fill the import form from a key file the user picks.
    fn pick_key_file(&mut self, cx: &mut Context<Self>) {
        let start = super::hosts::home().join(".ssh");
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        let _ = start;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = std::fs::read_to_string(&path);
            let _ = this.update(cx, |s, cx| match read {
                Ok(text) => {
                    s.set_val(F::KPrivate, text.trim_end(), cx);
                    if s.val(F::KLabel, cx).trim().is_empty() {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("key").to_string();
                        s.set_val(F::KLabel, &name, cx);
                    }
                }
                Err(e) => s.toast(format!("Reading {} failed: {e}", path.display()), cx),
            });
        })
        .detach();
    }

    pub fn submit_identity(&mut self, id: Option<ItemId>, key: Option<ItemId>, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.val(F::ILabel, cx).trim().to_string();
        let username = self.val(F::IUsername, cx).trim().to_string();
        if validate::required(&label, "").is_some() || validate::username(&username).is_some() || username.is_empty() {
            cx.notify();
            return;
        }
        let password = self.val(F::IPassword, cx);
        let vault_id = id
            .and_then(|i| self.item(i).map(|x| x.vault_id))
            .or_else(|| self.target_vault());
        let Some(vault_id) = vault_id else { return };
        let ident = Identity { label, username, password: (!password.is_empty()).then_some(password), key };
        self.close_modal(window, cx);
        self.vault_op(
            cx,
            "Saving the identity",
            move |v| async move { v.save_item(vault_id, id, VaultItem::Identity(ident)).await },
            |_, _, _| {},
        );
    }

    pub fn sheet_generate_key(&mut self, algorithm: KeyAlgorithm, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let label_err = self.err(F::KLabel, |v| validate::required(v, "a label"), cx);
        let ok = !self.val(F::KLabel, cx).trim().is_empty();
        let opts: Vec<AnyElement> = ALGORITHMS
            .iter()
            .map(|(alg, desc)| {
                let alg = *alg;
                choice_option(
                    SharedString::from(format!("alg-{alg:?}")),
                    "key",
                    None,
                    alg.label(),
                    Some((*desc).into()),
                    alg == algorithm,
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dropdown = None;
                    if let Some(Modal::GenerateKey { algorithm }) = this.modal.as_mut() {
                        *algorithm = alg;
                    }
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        let picker = self.picker(Dropdown::KeyAlgorithm, "key", algorithm.label().into(), false, opts, window, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(form_field("Label", field(self.input(F::KLabel), None, label_err, self.is_focused(F::KLabel, window, cx), &t), &t))
            .child(form_field("Algorithm", picker, &t))
            .child(form_field(
                "Passphrase",
                field(self.input(F::KPassphrase), Some("lock"), None, self.is_focused(F::KPassphrase, window, cx), &t),
                &t,
            ));
        Sheet::new("Generate key").body(body).primary("Generate", Tone::Create, ok).width(420.0)
    }

    pub fn sheet_import_key(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let label_err = self.err(F::KLabel, |v| validate::required(v, "a label"), cx);
        let key_err = self.err(F::KPrivate, |v| {
            validate::required(v, "the private key").or_else(|| {
                (!v.contains("PRIVATE KEY")).then(|| "Paste an OpenSSH or PEM private key".to_string())
            })
        }, cx);
        let ok = !self.val(F::KLabel, cx).trim().is_empty() && !self.val(F::KPrivate, cx).trim().is_empty();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(form_field("Label", field(self.input(F::KLabel), None, label_err, self.is_focused(F::KLabel, window, cx), &t), &t))
            .child(form_field(
                "Private key",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(field(self.input(F::KPrivate), None, key_err, self.is_focused(F::KPrivate, window, cx), &t))
                    .child(
                        div().flex().child(
                            btn("key-file", "Choose file", Some("folder"), Tone::Secondary, true, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.pick_key_file(cx))),
                        ),
                    ),
                &t,
            ))
            .child(form_field(
                "Passphrase",
                field(self.input(F::KPassphrase), Some("lock"), None, self.is_focused(F::KPassphrase, window, cx), &t),
                &t,
            ));
        Sheet::new("Import key").body(body).primary("Import", Tone::Create, ok).width(460.0)
    }

    pub fn sheet_identity(&mut self, id: Option<ItemId>, key: Option<ItemId>, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let label_err = self.err(F::ILabel, |v| validate::required(v, "a label"), cx);
        let user_err = self.err(F::IUsername, |v| validate::required(v, "a username").or_else(|| validate::username(v)), cx);
        let ok = !self.val(F::ILabel, cx).trim().is_empty()
            && !self.val(F::IUsername, cx).trim().is_empty()
            && validate::username(&self.val(F::IUsername, cx)).is_none();
        let mut opts: Vec<AnyElement> = vec![
            choice_option("ik-none", "minus", None, "No key", Some("Password only".into()), key.is_none(), &t)
                .on_click(cx.listener(|this, _, _, cx| this.set_identity_key(None, cx)))
                .into_any_element(),
        ];
        let keys: Vec<(ItemId, String, String)> = self
            .all_of(ItemKind::SshKey)
            .filter_map(|i| match &i.item {
                VaultItem::SshKey(k) => Some((i.id, k.label.clone(), format!("{} · {}", k.algorithm.label(), short_fp(&k.fingerprint)))),
                _ => None,
            })
            .collect();
        for (kid, label, desc) in keys {
            opts.push(
                choice_option(SharedString::from(format!("ik-{kid}")), "key", None, label, Some(desc.into()), key == Some(kid), &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_identity_key(Some(kid), cx)))
                    .into_any_element(),
            );
        }
        let key_label = key.and_then(|k| self.label_of(k)).unwrap_or_else(|| "No key".into());
        let picker = self.picker(Dropdown::IdentityKey, "key", key_label, key.is_none(), opts, window, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(form_field("Label", field(self.input(F::ILabel), None, label_err, self.is_focused(F::ILabel, window, cx), &t), &t))
            .child(form_field("Username", field(self.input(F::IUsername), Some("user"), user_err, self.is_focused(F::IUsername, window, cx), &t), &t))
            .child(form_field("Password", field(self.input(F::IPassword), Some("lock"), None, self.is_focused(F::IPassword, window, cx), &t), &t))
            .child(form_field("Key", picker, &t));
        Sheet::new(if id.is_some() { "Edit identity" } else { "New identity" })
            .body(body)
            .primary(if id.is_some() { "Save" } else { "Create" }, Tone::Create, ok)
            .width(420.0)
    }

    fn set_identity_key(&mut self, key: Option<ItemId>, cx: &mut Context<Self>) {
        self.dropdown = None;
        if let Some(Modal::Identity { key: k, .. }) = self.modal.as_mut() {
            *k = key;
        }
        cx.notify();
    }

    pub(crate) fn render_keychain(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let settle = tween_from(("ssh-kc-settle", self.reorg_gen + self.view_gen * 7919), 0.0, 1.0, Transition::ms(260, Ease::SWIFT), window);

        let keys: Vec<(ItemId, String, KeyAlgorithm, String, String, bool, bool)> = self
            .scoped(ItemKind::SshKey)
            .filter_map(|i| match &i.item {
                VaultItem::SshKey(k) => Some((
                    i.id,
                    k.label.clone(),
                    k.algorithm,
                    k.fingerprint.clone(),
                    k.public_key.clone(),
                    k.certificate.is_some(),
                    k.passphrase.is_some(),
                )),
                _ => None,
            })
            .filter(|k| self.matches_filter(&format!("{} {} {}", k.1, k.2.label(), k.3)))
            .collect();
        let idents: Vec<(ItemId, Identity)> = self
            .scoped(ItemKind::Identity)
            .filter_map(|i| match &i.item {
                VaultItem::Identity(v) => Some((i.id, v.clone())),
                _ => None,
            })
            .filter(|(_, v)| self.matches_filter(&format!("{} {}", v.label, v.username)))
            .collect();
        let total = self.scoped(ItemKind::SshKey).count() + self.scoped(ItemKind::Identity).count();

        let header = page_header(
            "Keychain",
            Some(total.to_string()),
            enter,
            vec![
                search_field(self.input(F::Filter), 200.0, &t).into_any_element(),
                btn("kc-ident", "New identity", Some("user-plus"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::Identity { id: None, key: None }, window, cx)))
                    .into_any_element(),
                btn("kc-import", "Import", Some("download"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::ImportKey, window, cx)))
                    .into_any_element(),
                btn("kc-gen", "Generate key", Some("plus"), Tone::Create, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_modal(Modal::GenerateKey { algorithm: KeyAlgorithm::Ed25519 }, window, cx)
                    }))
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
                    "key",
                    "No keys yet",
                    Some("Generate one, or import an existing private key.".into()),
                    Some(
                        btn("kc-empty-gen", "Generate key", Some("plus"), Tone::Create, true, &t)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_modal(Modal::GenerateKey { algorithm: KeyAlgorithm::Ed25519 }, window, cx)
                            }))
                            .into_any_element(),
                    ),
                    &t,
                ),
                &t,
            );
        }

        let mut ix = 0usize;
        let mut key_rows: Vec<AnyElement> = Vec::new();
        for (id, label, alg, fp, public, cert, pass) in keys {
            let copy_key = format!("pub-{id}");
            let copied = self.just_copied(&copy_key);
            let row = list_row(SharedString::from(format!("kc-key-{id}")), &t)
                .child(qubit_icon("key", 15.0, t.ink_soft))
                .child(row_title(label.clone(), Some(short_fp(&fp).into()), &t))
                .child(mono_pill(alg.label(), &t))
                .when(cert, |d| d.child(badge("CERT", t.accent, gpui::white(), Some("certificate"))))
                .when(pass, |d| d.child(qubit_icon("lock", 12.0, t.muted)))
                .child(
                    copy_btn(SharedString::from(format!("kc-copy-{id}")), copied, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.copy(&copy_key, public.clone(), cx))),
                )
                .child(
                    icon_btn(SharedString::from(format!("kc-del-{id}")), "trash", &t).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.open_modal(Modal::ConfirmDelete { id, title: label.clone() }, window, cx)
                        },
                    )),
                );
            key_rows.push(row_settle(row, ix, settle).into_any_element());
            ix += 1;
        }

        let mut ident_rows: Vec<AnyElement> = Vec::new();
        for (id, v) in idents {
            let key_name = v.key.and_then(|k| self.label_of(k));
            let title = v.label.clone();
            let key = v.key;
            let row = list_row(SharedString::from(format!("kc-id-{id}")), &t)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Identity { id: Some(id), key }, window, cx)))
                .child(qubit_icon("user", 15.0, t.ink_soft))
                .child(row_title(v.label.clone(), Some(v.username.clone().into()), &t))
                .when_some(key_name, |d, k| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(qubit_icon("key", 12.0, t.muted))
                            .child(div().text_size(px(12.0)).text_color(t.ink_soft).child(k)),
                    )
                })
                .when(v.password.is_some(), |d| d.child(qubit_icon("lock", 12.0, t.muted)))
                .child(
                    icon_btn(SharedString::from(format!("kc-id-del-{id}")), "trash", &t).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_modal(Modal::ConfirmDelete { id, title: title.clone() }, window, cx)
                        },
                    )),
                );
            ident_rows.push(row_settle(row, ix, settle).into_any_element());
            ix += 1;
        }

        let none_match = key_rows.is_empty() && ident_rows.is_empty();
        let section = |title: &'static str, rows: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().px(px(16.0)).pt(px(12.0)).pb(px(4.0)).child(section_title(title, &t)))
                .children(rows)
        };
        let body = if none_match {
            empty_state("search", "Nothing matches", None, None, &t).into_any_element()
        } else {
            div()
                .id("kc-scroll")
                .size_full()
                .overflow_y_scroll()
                .pb(px(8.0))
                .when(!key_rows.is_empty(), |d| d.child(section("Keys", key_rows)))
                .when(!ident_rows.is_empty(), |d| d.child(section("Identities", ident_rows)))
                .into_any_element()
        };
        list_page(header, body, &t)
    }
}
