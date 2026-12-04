//! SSH pieces of the shared top bar: the vault picker pill and the lock button.

use super::widgets::menu_option;
use super::{Dropdown, SshWorkspace};
use gpui::{AnyElement, Context, FontWeight, SharedString, Transformation, Window, div, prelude::*, radians};
use qubit_model::VaultOwner;
use qubit_ui::{QubitTheme, Transition, qubit_icon, spx as px, tween};

impl SshWorkspace {
    pub fn render_vault_pill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        if !self.is_unlocked() {
            return div().into_any_element();
        }
        let open = self.dropdown == Some(Dropdown::VaultPicker);
        let chev = tween("ssh-vault-chev", if open { 1.0 } else { 0.0 }, Transition::MICRO, window);
        let label = match self.vault_filter {
            None => "All vaults".to_string(),
            Some(v) => self.vault_name(v),
        };
        let current = self.vault_filter;
        let total: u32 = self.vaults.iter().map(|v| v.item_count).sum();
        let mut opts: Vec<AnyElement> = vec![
            menu_option("vault-all", "layers", None, "All vaults", Some(format!("{total} items").into()), current.is_none(), &t)
                .on_click(cx.listener(|this, _, _, cx| this.pick_vault(None, cx)))
                .into_any_element(),
        ];
        let vaults = self.vaults.clone();
        for v in vaults {
            let id = v.id;
            let (icon, desc) = match v.owner {
                VaultOwner::Personal => ("user", format!("Only you · {} items", v.item_count)),
                VaultOwner::Org(_) => ("building", format!("{} · {} items", v.my_role.label(), v.item_count)),
            };
            opts.push(
                menu_option(SharedString::from(format!("vault-{id}")), icon, None, self.vault_name(id), Some(desc.into()), current == Some(id), &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_vault(Some(id), cx)))
                    .into_any_element(),
            );
        }
        let menu = open.then(|| self.dropdown_menu(Dropdown::VaultPicker, 300.0, 34.0, opts, window, cx));
        div()
            .relative()
            .child(
                div()
                    .id("ssh-vault-pill")
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(30.0))
                    .px(px(11.0))
                    .rounded(px(999.0))
                    .bg(if open { t.pill_secondary_hover } else { t.pill_secondary })
                    .cursor_pointer()
                    .hover(|s| s.bg(t.pill_secondary_hover))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_dropdown(Dropdown::VaultPicker, cx)))
                    .child(qubit_icon("shield-lock", 12.5, t.muted))
                    .child(div().max_w(px(200.0)).truncate().font_weight(FontWeight::MEDIUM).text_size(px(12.5)).text_color(t.ink).child(label))
                    .child(qubit_icon("chevron-down", 12.0, t.muted).with_transformation(Transformation::rotate(radians(chev * std::f32::consts::PI)))),
            )
            .when_some(menu, |d, m| d.child(m))
            .into_any_element()
    }

    fn pick_vault(&mut self, v: Option<qubit_model::VaultId>, cx: &mut Context<Self>) {
        self.dropdown = None;
        if self.vault_filter != v {
            self.vault_filter = v;
            self.reorg_gen = self.reorg_gen.wrapping_add(1);
        }
        cx.notify();
    }
}
