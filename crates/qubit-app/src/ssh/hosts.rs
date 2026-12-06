//! Hosts: a filterable list (or grid) grouped by host group, with the table's staggered
//! reorganize glide and motion blur, double-click / Enter to connect, a context menu, and import
//! from `~/.ssh/config`.

use super::modal::{Modal, Sheet};
use super::widgets::{
    host_glyph, host_squircle,
    Tone, ago, blur_of, blur_text, btn, check, chips, empty_state, menu_row, page_header,
    parse_color, search_field, status_dot,
};
use super::{SshView, SshWorkspace, resolve};
use chrono::{DateTime, Utc};
use gpui::{
    Context, FontWeight, Hsla, MouseButton, MouseDownEvent, SharedString, Transformation, Window,
    div, prelude::*, radians, uniform_list,
};
use qubit_model::{Host, HostGroup, ItemId, ItemKind, SshStatus, VaultItem};
use qubit_ssh::ImportedHost;
use qubit_ui::{
    Ease, FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_pane, spx as px, tween,
    tween_from,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum HostEntry {
    Group {
        key: Option<ItemId>,
        name: SharedString,
        color: Option<Hsla>,
        count: usize,
        collapsed: bool,
    },
    Host(HostRow),
}

#[derive(Clone, Debug)]
pub struct HostRow {
    pub id: ItemId,
    pub label: SharedString,
    pub target: SharedString,
    pub os: Option<String>,
    pub icon: Option<String>,
    pub color: Option<Hsla>,
    pub tags: Vec<String>,
    pub last: Option<DateTime<Utc>>,
    pub grouped: bool,
    pub is_last: bool,
    pub pos: usize,
    pub group: Option<ItemId>,
}

fn group_path(id: ItemId, groups: &HashMap<ItemId, &HostGroup>) -> String {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = Some(id);
    while let Some(c) = cur {
        if !seen.insert(c) {
            break;
        }
        let Some(g) = groups.get(&c) else { break };
        names.push(g.name.clone());
        cur = g.parent;
    }
    names.reverse();
    names.join(" / ")
}

pub fn target_of(h: &Host) -> String {
    let mut s = String::new();
    if !h.username.is_empty() {
        s.push_str(&h.username);
        s.push('@');
    }
    s.push_str(&h.address);
    if h.effective_port() != 22 {
        s.push_str(&format!(":{}", h.effective_port()));
    }
    s
}

impl SshWorkspace {
    pub fn host_entries(&self) -> Vec<HostEntry> {
        let q = self.filter.trim().to_ascii_lowercase();
        let groups: HashMap<ItemId, &HostGroup> = self
            .all_of(ItemKind::Group)
            .filter_map(|i| match &i.item {
                VaultItem::Group(g) => Some((i.id, g)),
                _ => None,
            })
            .collect();
        let mut buckets: BTreeMap<(bool, String, Option<ItemId>), Vec<HostRow>> = BTreeMap::new();
        for it in self.scoped(ItemKind::Host) {
            let VaultItem::Host(h) = &it.item else { continue };
            let gname = h.group.map(|g| group_path(g, &groups)).unwrap_or_default();
            if !q.is_empty() {
                let hay = format!(
                    "{} {} {} {} {}",
                    h.label, h.address, h.username, h.tags.join(" "), gname
                )
                .to_ascii_lowercase();
                if !q.split_whitespace().all(|w| hay.contains(w)) {
                    continue;
                }
            }
            let group_color = h
                .group
                .and_then(|g| groups.get(&g))
                .and_then(|g| parse_color(g.color.as_deref()));
            let row = HostRow {
                id: it.id,
                label: resolve::display_name(h).into(),
                target: target_of(h).into(),
                os: h.os.clone(),
                icon: h.icon.clone(),
                color: parse_color(h.color.as_deref()).or(group_color),
                tags: h.tags.clone(),
                last: self.prefs.last_connected.get(&it.id).copied(),
                grouped: false,
                is_last: false,
                pos: 0,
                group: h.group.filter(|g| groups.contains_key(g)),
            };
            let key_group = row.group;
            let sort_name = if key_group.is_some() { gname.to_ascii_lowercase() } else { String::new() };
            buckets
                .entry((key_group.is_none(), sort_name, key_group))
                .or_default()
                .push(row);
        }
        let use_groups = buckets.keys().any(|(_, _, g)| g.is_some());
        let mut out = Vec::new();
        for ((_, _, key), mut rows) in buckets {
            if !use_groups {
                out.extend(rows.into_iter().map(HostEntry::Host));
                continue;
            }
            let collapsed = self.collapsed.contains(&key) && q.is_empty();
            let (name, color) = match key.and_then(|g| groups.get(&g).map(|gg| (g, gg))) {
                Some((g, gg)) => (group_path(g, &groups), parse_color(gg.color.as_deref())),
                None => ("Ungrouped".to_string(), None),
            };
            out.push(HostEntry::Group {
                key,
                name: name.into(),
                color,
                count: rows.len(),
                collapsed,
            });
            if !collapsed {
                let n = rows.len();
                for (i, r) in rows.iter_mut().enumerate() {
                    r.grouped = true;
                    r.is_last = i + 1 == n;
                    r.pos = i;
                }
                out.extend(rows.into_iter().map(HostEntry::Host));
            }
        }
        out
    }

    pub fn visible_host_ids(&self) -> Vec<ItemId> {
        self.host_entries()
            .into_iter()
            .filter_map(|e| match e {
                HostEntry::Host(r) => Some(r.id),
                _ => None,
            })
            .collect()
    }

    pub fn move_host_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        let ids = self.visible_host_ids();
        if ids.is_empty() {
            return;
        }
        let cur = self
            .selected_host
            .and_then(|s| ids.iter().position(|i| *i == s));
        let next = match cur {
            Some(c) => (c as i32 + delta).clamp(0, ids.len() as i32 - 1) as usize,
            None => 0,
        };
        self.select_host(ids[next], cx);
    }

    pub fn select_host(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if self.selected_host != Some(id) {
            self.flush_autosave(cx);
            self.selected_host = Some(id);
            self.open_editor(Some(id), cx);
        }
        cx.notify();
    }

    pub fn toggle_group(&mut self, key: Option<ItemId>, cx: &mut Context<Self>) {
        if self.collapsed.remove(&key) {
            self.expand_anim = Some((key, self.reorg_gen.wrapping_add(1)));
            self.reorg_gen = self.reorg_gen.wrapping_add(1);
        } else {
            self.collapsed.insert(key);
            self.expand_anim = None;
            self.reorg_gen = self.reorg_gen.wrapping_add(1);
        }
        cx.notify();
    }

    /// Live session state per host for the status dots.
    pub fn host_session_status(&self) -> HashMap<ItemId, SshStatus> {
        let mut out = HashMap::new();
        for tab in &self.tabs {
            if let Some(h) = tab.host_id {
                let better = match (out.get(&h), &tab.status) {
                    (Some(SshStatus::Connected), _) => false,
                    _ => true,
                };
                if better {
                    out.insert(h, tab.status.clone());
                }
            }
        }
        out
    }

    pub fn copy_ssh_command(&mut self, id: ItemId, cx: &mut Context<Self>) {
        let ix = resolve::ItemIndex::new(&self.items, &self.vaults);
        match resolve::ssh_command(id, &ix) {
            Some(cmd) => {
                self.copy("ssh-cmd", cmd, cx);
                self.toast("Copied ssh command".into(), cx);
            }
            None => self.toast("Copy failed: host not found".into(), cx),
        }
    }

    pub fn duplicate_host(&mut self, id: ItemId, cx: &mut Context<Self>) {
        let Some(it) = self.item(id).cloned() else { return };
        let VaultItem::Host(mut h) = it.item else { return };
        h.label = format!("{} copy", resolve::display_name(&h));
        let vault_id = it.vault_id;
        self.vault_op(
            cx,
            "Duplicate",
            move |v| async move { v.save_item(vault_id, None, VaultItem::Host(h)).await },
            |s, new_id, cx| {
                s.refresh(cx);
                s.select_host(new_id, cx);
            },
        );
    }

    pub fn delete_item(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if self.selected_host == Some(id) {
            self.selected_host = None;
            self.close_editor(cx);
        }
        let label = self.label_of(id).unwrap_or_default();
        self.vault_op(cx, "Delete", move |v| async move { v.delete_item(id).await }, move |s, _, cx| {
            s.toast(format!("Deleted {label}"), cx);
        });
    }

    pub fn start_import_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = home().join(".ssh/config");
        self.spawn_tokio(
            cx,
            async move { qubit_ssh::import_ssh_config(&path) },
            |s, res, cx| {
                let (hosts, error) = match res {
                    Ok(h) => (h, None),
                    Err(e) => (Vec::new(), Some(format!("{e:#}"))),
                };
                let existing: HashSet<String> = s
                    .all_of(ItemKind::Host)
                    .filter_map(|i| match &i.item {
                        VaultItem::Host(h) => Some(h.label.to_ascii_lowercase()),
                        _ => None,
                    })
                    .collect();
                let selected = hosts
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| !existing.contains(&h.alias.to_ascii_lowercase()))
                    .map(|(i, _)| i)
                    .collect();
                s.modal = Some(Modal::ImportConfig { hosts, selected, error });
                s.modal_gen = s.modal_gen.wrapping_add(1);
                cx.notify();
            },
        );
        let _ = window;
    }

    pub fn sheet_import_config(
        &mut self,
        hosts: Vec<ImportedHost>,
        selected: HashSet<usize>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> Sheet {
        let t = QubitTheme::of(cx);
        let n = selected.len();
        let body = if let Some(e) = error {
            super::widgets::error_line(e).into_any_element()
        } else if hosts.is_empty() {
            div()
                .text_size(px(12.5))
                .text_color(t.muted)
                .child("No hosts in ~/.ssh/config.")
                .into_any_element()
        } else {
            div()
                .id("import-config-list")
                .max_h(px(360.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(hosts.iter().enumerate().map(|(i, h)| {
                    let on = selected.contains(&i);
                    let mut detail = String::new();
                    if let Some(u) = &h.user {
                        detail.push_str(u);
                        detail.push('@');
                    }
                    detail.push_str(if h.hostname.is_empty() { &h.alias } else { &h.hostname });
                    if h.port != 0 && h.port != 22 {
                        detail.push_str(&format!(":{}", h.port));
                    }
                    div()
                        .id(("import-cfg", i))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Modal::ImportConfig { selected, .. }) = this.modal.as_mut()
                                && !selected.remove(&i)
                            {
                                selected.insert(i);
                            }
                            cx.notify();
                        }))
                        .child(check(on, &t))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.ink)
                                .child(h.alias.clone()),
                        )
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).text_color(t.muted).child(detail))
                        .when_some(h.proxy_jump.clone(), |d, j| d.child(super::widgets::chip(format!("via {j}"), &t)))
                        .when(!h.identity_files.is_empty(), |d| d.child(qubit_icon("key", 12.0, t.muted)))
                }))
                .into_any_element()
        };
        Sheet::new("Import from ~/.ssh/config")
            .body(body)
            .primary(
                if n == 1 { "Import 1 host".to_string() } else { format!("Import {n} hosts") },
                Tone::Create,
                n > 0,
            )
            .width(520.0)
    }

    pub fn submit_import_config(
        &mut self,
        hosts: Vec<ImportedHost>,
        selected: HashSet<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault_id) = self.target_vault() else {
            self.toast("Import failed: no vault to save into".into(), cx);
            return;
        };
        let keepalive = self.prefs.default_keepalive_secs;
        let picked: Vec<ImportedHost> = hosts
            .into_iter()
            .enumerate()
            .filter(|(i, _)| selected.contains(i))
            .map(|(_, h)| h)
            .collect();
        self.close_modal(window, cx);
        self.vault_op(
            cx,
            "Import",
            move |v| async move {
                let mut ids: HashMap<String, ItemId> = HashMap::new();
                let mut keys: HashMap<std::path::PathBuf, ItemId> = HashMap::new();
                let mut skipped_keys = 0u32;
                let mut saved: Vec<(ItemId, Host, Option<String>)> = Vec::new();
                for h in &picked {
                    let mut key = None;
                    for path in &h.identity_files {
                        if let Some(k) = keys.get(path) {
                            key = Some(*k);
                            break;
                        }
                        let label = path
                            .file_name()
                            .map(|f| f.to_string_lossy().to_string())
                            .unwrap_or_else(|| "imported key".into());
                        match std::fs::read_to_string(path)
                            .map_err(anyhow::Error::from)
                            .and_then(|pem| qubit_ssh::import_private_key(&label, &pem, None))
                        {
                            Ok(k) => {
                                let id = v.save_item(vault_id, None, VaultItem::SshKey(k)).await?;
                                keys.insert(path.clone(), id);
                                key = Some(id);
                                break;
                            }
                            Err(_) => skipped_keys += 1,
                        }
                    }
                    let host = Host {
                        label: h.alias.clone(),
                        address: if h.hostname.is_empty() { h.alias.clone() } else { h.hostname.clone() },
                        port: if h.port == 0 { 22 } else { h.port },
                        username: h.user.clone().unwrap_or_default(),
                        key,
                        agent_forwarding: h.forward_agent,
                        keepalive_secs: keepalive,
                        ..Default::default()
                    };
                    let id = v.save_item(vault_id, None, VaultItem::Host(host.clone())).await?;
                    ids.insert(h.alias.clone(), id);
                    saved.push((id, host, h.proxy_jump.clone()));
                }
                for (id, mut host, jump) in saved.iter().cloned() {
                    if let Some(j) = jump.and_then(|j| ids.get(&j).copied()) {
                        host.jump_host = Some(j);
                        v.save_item(vault_id, Some(id), VaultItem::Host(host)).await?;
                    }
                }
                Ok((saved.len(), skipped_keys))
            },
            |s, (n, skipped), cx| {
                let mut msg = format!("Imported {n} host{}", if n == 1 { "" } else { "s" });
                if skipped > 0 {
                    msg.push_str(&format!(" ({skipped} encrypted keys skipped: import them in Keychain)"));
                }
                s.toast(msg, cx);
            },
        );
    }

    pub(crate) fn render_hosts(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let entries = Arc::new(self.host_entries());
        let total = self.scoped(ItemKind::Host).count();
        let shown = entries.iter().filter(|e| matches!(e, HostEntry::Host(_))).count();
        let grid = self.prefs.grid_layout;
        let layout_x = tween("ssh-host-layout", if grid { 1.0 } else { 0.0 }, Transition::PANEL, window);

        let reorg_p = if self.reorg_gen > 0 {
            tween_from(("ssh-host-reorg", self.reorg_gen), 0.0, 1.0, Transition::ms(250, Ease::SWIFT), window)
        } else {
            1.0
        };
        let expand = self.expand_anim.and_then(|(key, g)| {
            let p = tween_from(("ssh-host-exp", g), 0.0, 1.0, Transition::ms(220, Ease::SWIFT), window);
            (p < 0.995).then_some((key, p))
        });

        let layout_toggle = div()
            .flex()
            .items_center()
            .p(px(2.0))
            .h(px(32.0))
            .rounded(px(999.0))
            .bg(t.pill_secondary)
            .child(
                div()
                    .relative()
                    .flex()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(layout_x * 30.0))
                            .size(px(28.0))
                            .rounded(px(999.0))
                            .bg(t.card),
                    )
                    .children([("list", false), ("layout-grid", true)].into_iter().map(|(icon, g)| {
                        div()
                            .id(SharedString::from(format!("host-layout-{icon}")))
                            .relative()
                            .size(px(28.0))
                            .mr(px(if g { 0.0 } else { 2.0 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.prefs.grid_layout != g {
                                    this.prefs.grid_layout = g;
                                    this.reorg_gen = this.reorg_gen.wrapping_add(1);
                                    this.save_prefs(cx);
                                }
                                cx.notify();
                            }))
                            .child(qubit_icon(icon, 13.5, if g == grid { t.ink } else { t.muted }))
                    })),
            );

        let header = page_header(
            "Hosts",
            Some(if shown == total { total.to_string() } else { format!("{shown} / {total}") }),
            enter,
            vec![
                search_field(self.input(super::F::Filter), 220.0, &t).into_any_element(),
                layout_toggle.into_any_element(),
                btn("hosts-import", "Import", Some("download"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.start_import_config(window, cx)))
                    .into_any_element(),
                btn("hosts-new", "New host", Some("plus"), Tone::Create, true, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.new_host(window, cx)))
                    .into_any_element(),
            ],
            &t,
        );

        let status = self.host_session_status();
        let selected = self.selected_host;
        let body = if total == 0 && self.first_sync_pending() {
            self.sync_skeleton(qubit_ui::SkelRow { height: 52.0, lead: Some((28.0, false)), sub: true, trailing: &[] }, window, cx).into_any_element()
        } else if total == 0 {
            empty_state(
                "server",
                "No hosts yet",
                Some("Add one, or import your ~/.ssh/config.".into()),
                Some(
                    btn("hosts-empty-new", "New host", Some("plus"), Tone::Create, true, &t)
                        .on_click(cx.listener(|this, _, window, cx| this.new_host(window, cx)))
                        .into_any_element(),
                ),
                &t,
            )
            .into_any_element()
        } else if shown == 0 && !self.filter.is_empty() {
            empty_state("search", "No hosts match", None, None, &t).into_any_element()
        } else if grid {
            self.render_host_grid(entries, status, selected, reorg_p, cx).into_any_element()
        } else {
            self.render_host_list(entries, status, selected, reorg_p, expand, cx).into_any_element()
        };

        qubit_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(10.0))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(11.0))
                    .bg(t.card)
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }

    fn render_host_list(
        &mut self,
        entries: Arc<Vec<HostEntry>>,
        status: HashMap<ItemId, SshStatus>,
        selected: Option<ItemId>,
        reorg_p: f32,
        expand: Option<(Option<ItemId>, f32)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity().clone();
        div().flex_1().min_h_0().py(px(6.0)).child(
            uniform_list("ssh-host-rows", entries.len(), move |range, window, cx| {
                let t = QubitTheme::of(cx);
                range
                    .map(|ix| {
                        let stagger = ((ix % 14) as f32) * 0.022;
                        let r_p = if reorg_p < 0.995 {
                            ((reorg_p - stagger) / (1.0 - stagger)).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let slide = (1.0 - r_p) * 9.0;
                        let op = 0.25 + 0.75 * r_p;
                        let blur = blur_of(r_p);
                        match &entries[ix] {
                            HostEntry::Group { key, name, color, count, collapsed } => {
                                let key = *key;
                                let rot = tween(
                                    ("ssh-grp-chev", key.map(|k| k.as_u128() as usize).unwrap_or(0)),
                                    if *collapsed { 0.0 } else { 1.0 },
                                    Transition::MICRO,
                                    window,
                                );
                                let v = view.clone();
                                div()
                                    .w_full()
                                    .h(px(40.0))
                                    .px(px(8.0))
                                    .pt(px(4.0 + slide * 0.5))
                                    .opacity(op)
                                    .child(
                                        div()
                                            .id(("ssh-grp", ix))
                                            .h(px(34.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px(px(12.0))
                                            .rounded(px(9.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.hover))
                                            .on_click(move |_, _, cx| {
                                                v.update(cx, |this, cx| this.toggle_group(key, cx));
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(qubit_icon("chevron-right", 12.0, t.muted).with_transformation(
                                                        Transformation::rotate(radians(rot * std::f32::consts::FRAC_PI_2)),
                                                    ))
                                                    .child(status_dot(color.unwrap_or(alpha(t.muted, 0.6)), 7.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(13.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.ink)
                                                            .child(blur_text(name.clone(), 13.5, FontWeight::SEMIBOLD, t.ink, blur)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .px(px(8.0))
                                                    .py(px(1.5))
                                                    .rounded(px(999.0))
                                                    .bg(t.pane)
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.muted)
                                                    .child(count.to_string()),
                                            ),
                                    )
                                    .into_any_element()
                            }
                            HostEntry::Host(row) => {
                                let (e_op, e_y) = match &expand {
                                    Some((k, p)) if row.grouped && *k == row.group => {
                                        let d = (row.pos.min(10) as f32) * 0.028;
                                        let p = ((*p - d) / (1.0 - d)).clamp(0.0, 1.0);
                                        (p, (1.0 - p) * -7.0)
                                    }
                                    _ => (1.0, 0.0),
                                };
                                let y = (slide + e_y).clamp(-8.0, 10.0);
                                let id = row.id;
                                let is_sel = selected == Some(id);
                                let st = status.get(&id).cloned();
                                let v_click = view.clone();
                                let v_menu = view.clone();
                                let v_dots = view.clone();
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(40.0))
                                    .pl(px(if row.grouped { 28.0 } else { 8.0 }))
                                    .pr(px(8.0))
                                    .pt(px((1.5 + y).max(0.0)))
                                    .pb(px((1.5 - y).max(0.0)))
                                    .opacity((op * e_op).clamp(0.0, 1.0))
                                    .when(row.grouped, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .left(px(20.0))
                                                .top_0()
                                                .w(px(1.0))
                                                .h(px(if row.is_last { 20.0 } else { 40.0 }))
                                                .bg(alpha(t.ink, 0.09)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(("ssh-host-row", ix))
                                            .group("ssh-host-row")
                                            .size_full()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .px(px(12.0))
                                            .rounded(px(9.0))
                                            .bg(if is_sel {
                                                alpha(t.accent, if t.is_dark() { 0.14 } else { 0.08 })
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .cursor_pointer()
                                            .when(!is_sel, |d| d.hover(|s| s.bg(t.hover)))
                                            .on_click(move |ev, window, cx| {
                                                let double = ev.click_count() >= 2;
                                                v_click.update(cx, |this, cx| {
                                                    if double {
                                                        this.connect(id, false, window, cx);
                                                    } else {
                                                        this.select_host(id, cx);
                                                    }
                                                });
                                            })
                                            .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                                                let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                                                v_menu.update(cx, |this, cx| {
                                                    this.context_menu = Some((id, x, y));
                                                    cx.notify();
                                                });
                                                cx.stop_propagation();
                                            })
                                            .child(host_squircle(host_glyph(row.icon.as_deref(), row.os.as_deref()), row.color, alpha(t.ink, 0.08), t.ink_soft, 22.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_baseline()
                                                    .gap(px(9.0))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .max_w(px(260.0))
                                                            .overflow_hidden()
                                                            .font_family(FONT_SANS)
                                                            .child(blur_text(
                                                                row.label.clone(),
                                                                13.0,
                                                                if is_sel { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM },
                                                                t.ink,
                                                                blur,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(12.0))
                                                            .text_color(t.muted)
                                                            .child(row.target.clone()),
                                                    ),
                                            )
                                            .child(chips(&row.tags, 3, &t))
                                            .when_some(row.last, |d, at| {
                                                d.child(
                                                    div()
                                                        .w(px(62.0))
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .justify_end()
                                                        .text_size(px(11.5))
                                                        .text_color(t.muted)
                                                        .child(ago(at)),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .w(px(10.0))
                                                    .flex()
                                                    .justify_center()
                                                    .when_some(st, |d, s| d.child(status_dot(session_color(&s, &t), 7.0))),
                                            )
                                            .child(
                                                div()
                                                    .id(("ssh-host-dots", ix))
                                                    .size(px(24.0))
                                                    .rounded(px(999.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_shrink_0()
                                                    .hover(|s| s.bg(t.pill_secondary_hover))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                    .on_click(move |ev, _, cx| {
                                                        let pos = ev.position();
                                                        v_dots.update(cx, |this, cx| {
                                                            this.context_menu = Some((
                                                                id,
                                                                f32::from(pos.x) - 200.0,
                                                                f32::from(pos.y) + 8.0,
                                                            ));
                                                            cx.notify();
                                                        });
                                                        cx.stop_propagation();
                                                    })
                                                    .child(qubit_icon("dots", 14.0, t.muted)),
                                            ),
                                    )
                                    .into_any_element()
                            }
                        }
                    })
                    .collect()
            })
            .track_scroll(self.host_scroll.clone())
            .size_full(),
        )
    }

    fn render_host_grid(
        &mut self,
        entries: Arc<Vec<HostEntry>>,
        status: HashMap<ItemId, SshStatus>,
        selected: Option<ItemId>,
        reorg_p: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let mut sections: Vec<(Option<(SharedString, Option<Hsla>)>, Vec<HostRow>)> = Vec::new();
        for e in entries.iter() {
            match e {
                HostEntry::Group { name, color, .. } => sections.push((Some((name.clone(), *color)), Vec::new())),
                HostEntry::Host(r) => {
                    if sections.is_empty() {
                        sections.push((None, Vec::new()));
                    }
                    if let Some(last) = sections.last_mut() {
                        last.1.push(r.clone());
                    }
                }
            }
        }
        let mut n = 0usize;
        div()
            .id("ssh-host-grid")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .children(sections.into_iter().map(|(head, rows)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .when_some(head, |d, (name, color)| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(4.0))
                                .child(status_dot(color.unwrap_or(alpha(t.muted, 0.6)), 7.0))
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(name)),
                        )
                    })
                    .child(div().flex().flex_wrap().gap(px(8.0)).children(rows.into_iter().map(|row| {
                        n += 1;
                        let stagger = ((n % 14) as f32) * 0.022;
                        let r_p = if reorg_p < 0.995 {
                            ((reorg_p - stagger) / (1.0 - stagger)).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let id = row.id;
                        let is_sel = selected == Some(id);
                        let st = status.get(&id).cloned();
                        div()
                            .id(SharedString::from(format!("host-card-{id}")))
                            .w(px(226.0))
                            .h(px(78.0))
                            .p(px(12.0))
                            .mt(px((1.0 - r_p) * 8.0))
                            .opacity(0.25 + 0.75 * r_p)
                            .rounded(px(11.0))
                            .bg(if is_sel { alpha(t.accent, if t.is_dark() { 0.14 } else { 0.08 }) } else { t.pane })
                            .flex()
                            .flex_col()
                            .justify_between()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover))
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                if ev.click_count() >= 2 {
                                    this.connect(id, false, window, cx);
                                } else {
                                    this.select_host(id, cx);
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.context_menu = Some((id, f32::from(ev.position.x), f32::from(ev.position.y)));
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(host_squircle(host_glyph(row.icon.as_deref(), row.os.as_deref()), row.color, alpha(t.ink, 0.08), t.ink_soft, 24.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.ink)
                                            .child(row.label.clone()),
                                    )
                                    .when_some(st, |d, s| d.child(status_dot(session_color(&s, &t), 7.0))),
                            )
                            .child(div().truncate().text_size(px(11.5)).text_color(t.muted).child(row.target.clone()))
                            .child(chips(&row.tags, 2, &t))
                    })))
            }))
    }

    pub(crate) fn render_host_context_menu(
        &mut self,
        id: ItemId,
        raw_x: f32,
        raw_y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let p = tween_from(("ssh-host-ctx", id.as_u128() as usize), 0.0, 1.0, Transition::OVERLAY, window);
        let vp = window.viewport_size();
        let (w, h) = (220.0f32, 222.0f32);
        let x = raw_x.min(f32::from(vp.width) - w - 10.0).max(8.0);
        let y = raw_y.min(f32::from(vp.height) - h - 10.0).max(8.0);
        let label = self.label_of(id).unwrap_or_default();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.context_menu = None;
            cx.notify();
        };
        div()
            .id("ssh-host-ctx-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                close(this, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                close(this, cx);
                cx.stop_propagation();
            }))
            .child(
                super::widgets::menu_panel(&t)
                    .absolute()
                    .left(gpui::px(x))
                    .top(gpui::px(y))
                    .w(px(w))
                    .opacity(p)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(menu_row("hctx-connect", "terminal", "Connect", false, &t).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.context_menu = None;
                            this.connect(id, false, window, cx);
                        },
                    )))
                    .child(menu_row("hctx-newtab", "plus", "Connect in new tab", false, &t).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.context_menu = None;
                            this.connect(id, true, window, cx);
                        },
                    )))
                    .child(menu_row("hctx-edit", "pencil", "Edit", false, &t).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.context_menu = None;
                            if this.view != SshView::Hosts {
                                this.set_view(SshView::Hosts, window, cx);
                            }
                            this.select_host(id, cx);
                        },
                    )))
                    .child(menu_row("hctx-dup", "copy", "Duplicate", false, &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.context_menu = None;
                            this.duplicate_host(id, cx);
                        },
                    )))
                    .child(menu_row("hctx-cmd", "code", "Copy ssh command", false, &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_ssh_command(id, cx);
                        },
                    )))
                    .child(menu_row("hctx-del", "trash", "Delete", true, &t).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_modal(Modal::ConfirmDelete { id, title: label.clone() }, window, cx);
                        },
                    ))),
            )
    }
}

pub fn session_color(s: &SshStatus, t: &QubitTheme) -> Hsla {
    match s {
        SshStatus::Connected => t.ok,
        SshStatus::Disconnected(r) if r.is_empty() => t.muted,
        SshStatus::Disconnected(_) => t.err,
        SshStatus::VerifyingHostKey => t.accent,
        _ => t.amber,
    }
}

pub fn home() -> std::path::PathBuf {
    std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default()
}
