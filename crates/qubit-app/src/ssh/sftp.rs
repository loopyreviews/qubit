//! SFTP browser on an open session: list, navigate, upload (file picker), download to
//! ~/Downloads with progress, new folder, rename, delete.

use super::modal::{Modal, Sheet};
use super::widgets::{
    Tone, btn, bytes, empty_state, field, icon_btn, list_page, menu_option, page_header,
    parse_color, red, row_settle,
};
use super::{F, SshView, SshWorkspace, validate};
use chrono::Utc;
use gpui::{AnyElement, ClickEvent, Context, FontWeight, SharedString, Window, div, prelude::*};
use qubit_model::{ItemId, ItemKind, RemoteEntry, SshStatus, VaultItem};
use qubit_ssh::SftpSession;
use qubit_ui::{Ease, FONT_MONO, QubitTheme, Transition, qubit_icon, qubit_spinner, spx as px, tween_from};
use std::path::PathBuf;
use std::sync::Arc;

pub struct SftpState {
    pub tab_id: u64,
    pub title: String,
    pub session: Option<Arc<SftpSession>>,
    pub cwd: String,
    pub entries: Vec<RemoteEntry>,
    pub loading: bool,
    pub error: Option<String>,
    pub selected: Option<String>,
    pub list_gen: usize,
    /// Demo listing (no server behind it).
    pub fake: bool,
}

pub struct Transfer {
    pub id: u64,
    pub name: String,
    pub upload: bool,
    pub done: u64,
    pub total: u64,
    pub finished: bool,
    pub error: Option<String>,
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub fn parent(dir: &str) -> String {
    let trimmed = dir.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => trimmed[..i].to_string(),
    }
}

impl SshWorkspace {
    /// Open SFTP on a tab's connection (waits for it to finish authenticating).
    pub fn open_sftp(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else { return };
        let title = tab.title.to_string();
        let handle = tab.handle.clone();
        if self.sftp.as_ref().is_some_and(|s| s.tab_id == tab_id && s.session.is_some()) {
            return;
        }
        self.sftp = Some(SftpState {
            tab_id,
            title,
            session: None,
            cwd: String::new(),
            entries: Vec::new(),
            loading: true,
            error: None,
            selected: None,
            list_gen: 0,
            fake: false,
        });
        cx.notify();
        let Some(handle) = handle else {
            self.sftp_failed(tab_id, "the session isn't connected".into(), cx);
            return;
        };
        self.spawn_tokio(
            cx,
            async move {
                let s = handle.sftp().await?;
                let home = s.home_dir().await.unwrap_or_else(|_| "/".into());
                Ok((Arc::new(s), home))
            },
            move |s, res, cx| match res {
                Ok((session, home)) => {
                    if let Some(st) = s.sftp.as_mut().filter(|st| st.tab_id == tab_id) {
                        st.session = Some(session);
                        st.cwd = home.clone();
                    }
                    s.sftp_list(home, cx);
                }
                Err(e) => {
                    if s.demo {
                        s.fake_sftp(tab_id, cx);
                    } else {
                        s.sftp_failed(tab_id, format!("{e:#}"), cx);
                    }
                }
            },
        );
    }

    fn sftp_failed(&mut self, tab_id: u64, e: String, cx: &mut Context<Self>) {
        if let Some(st) = self.sftp.as_mut().filter(|st| st.tab_id == tab_id) {
            st.loading = false;
            st.error = Some(e.clone());
        }
        self.toast(format!("SFTP failed: {e}"), cx);
    }

    /// Demo-only listing so the browser can be seen without a server.
    pub(crate) fn fake_sftp(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let now = Utc::now();
        let e = |name: &str, dir: bool, size: u64, mins: i64, perm: &str| RemoteEntry {
            name: name.into(),
            is_dir: dir,
            is_symlink: false,
            size,
            modified: Some(now - chrono::Duration::minutes(mins)),
            permissions: perm.into(),
        };
        if let Some(st) = self.sftp.as_mut().filter(|st| st.tab_id == tab_id) {
            st.fake = true;
            st.loading = false;
            st.cwd = "/home/deploy".into();
            st.entries = vec![
                e("app", true, 0, 12, "drwxr-xr-x"),
                e("backups", true, 0, 60 * 26, "drwxr-x---"),
                e("logs", true, 0, 3, "drwxr-xr-x"),
                e(".ssh", true, 0, 60 * 24 * 40, "drwx------"),
                e("docker-compose.yml", false, 2_184, 60 * 5, "-rw-r--r--"),
                e("deploy.sh", false, 4_912, 60 * 30, "-rwxr-xr-x"),
                e("release-2026.12.03.tar.gz", false, 48_302_112, 60 * 20, "-rw-r--r--"),
                e("nginx.conf", false, 3_301, 60 * 24 * 3, "-rw-r--r--"),
                e(".env", false, 611, 60 * 24 * 9, "-rw-------"),
            ];
            st.list_gen += 1;
        }
        cx.notify();
    }

    pub fn sftp_list(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_mut() else { return };
        let Some(session) = st.session.clone() else {
            if st.fake {
                st.cwd = path;
                st.entries.clear();
                st.list_gen += 1;
                cx.notify();
            }
            return;
        };
        st.loading = true;
        st.error = None;
        let tab_id = st.tab_id;
        cx.notify();
        let p = path.clone();
        self.spawn_tokio(cx, async move { session.list_dir(&p).await }, move |s, res, cx| {
            let Some(st) = s.sftp.as_mut().filter(|st| st.tab_id == tab_id) else { return };
            st.loading = false;
            match res {
                Ok(entries) => {
                    st.cwd = path;
                    st.entries = entries;
                    st.selected = None;
                    st.list_gen += 1;
                }
                Err(e) => {
                    st.error = Some(format!("{e:#}"));
                    s.toast(format!("Listing {path} failed: {e:#}"), cx);
                }
            }
        });
    }

    fn sftp_refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(cwd) = self.sftp.as_ref().map(|s| s.cwd.clone()) {
            self.sftp_list(cwd, cx);
        }
    }

    fn sftp_op(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        f: impl FnOnce(Arc<SftpSession>) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send>>,
    ) {
        let Some(session) = self.sftp.as_ref().and_then(|s| s.session.clone()) else {
            self.toast(format!("{what} failed: SFTP isn't connected"), cx);
            return;
        };
        let fut = f(session);
        self.spawn_tokio(cx, fut, move |s, res, cx| match res {
            Ok(()) => s.sftp_refresh(cx),
            Err(e) => s.toast(format!("{what} failed: {e:#}"), cx),
        });
    }

    pub fn sftp_remove(&mut self, path: String, is_dir: bool, cx: &mut Context<Self>) {
        self.sftp_op("Delete", cx, move |s| Box::pin(async move { s.remove(&path, is_dir).await }));
    }

    pub fn sheet_sftp_name(&mut self, mkdir: bool, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let t = QubitTheme::of(cx);
        let err = self.err(F::Name, validate::path_name, cx);
        let ok = validate::path_name(&self.val(F::Name, cx)).is_none() && !self.val(F::Name, cx).trim().is_empty();
        Sheet::new(if mkdir { "New folder" } else { "Rename" })
            .body(field(self.input(F::Name), Some(if mkdir { "folder" } else { "pencil" }), err, self.is_focused(F::Name, window, cx), &t))
            .primary(if mkdir { "Create" } else { "Rename" }, if mkdir { Tone::Create } else { Tone::Primary }, ok)
            .width(380.0)
    }

    pub fn submit_sftp_name(&mut self, mkdir: bool, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.val(F::Name, cx).trim().to_string();
        if validate::path_name(&name).is_some() || name.is_empty() {
            cx.notify();
            return;
        }
        let Some(cwd) = self.sftp.as_ref().map(|s| s.cwd.clone()) else { return };
        self.close_modal(window, cx);
        let target = join(&cwd, &name);
        if mkdir {
            self.sftp_op("New folder", cx, move |s| Box::pin(async move { s.mkdir(&target).await }));
        } else if let Some(from) = from {
            self.sftp_op("Rename", cx, move |s| Box::pin(async move { s.rename(&from, &target).await }));
        }
    }

    fn start_transfer(&mut self, name: String, upload: bool, cx: &mut Context<Self>) -> (u64, tokio::sync::mpsc::UnboundedSender<(u64, u64)>) {
        let id = self.transfers.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        self.transfers.retain(|t| !t.finished || t.error.is_some());
        self.transfers.push(Transfer { id, name, upload, done: 0, total: 0, finished: false, error: None });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, u64)>();
        cx.spawn(async move |this, cx| {
            while let Some((done, total)) = rx.recv().await {
                let mut latest = (done, total);
                while let Ok(p) = rx.try_recv() {
                    latest = p;
                }
                if this
                    .update(cx, |s, cx| {
                        if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
                            t.done = latest.0;
                            t.total = latest.1;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
        (id, tx)
    }

    fn finish_transfer(&mut self, id: u64, res: anyhow::Result<()>, cx: &mut Context<Self>) {
        let mut name = String::new();
        let mut upload = false;
        if let Some(t) = self.transfers.iter_mut().find(|t| t.id == id) {
            t.finished = true;
            name = t.name.clone();
            upload = t.upload;
            if let Err(e) = &res {
                t.error = Some(format!("{e:#}"));
            } else if t.total == 0 {
                t.total = t.done.max(1);
                t.done = t.total;
            }
        }
        match res {
            Ok(()) => {
                if upload {
                    self.sftp_refresh(cx);
                } else {
                    self.toast(format!("Downloaded {name} to Downloads"), cx);
                }
            }
            Err(e) => self.toast(format!("{} {name} failed: {e:#}", if upload { "Upload of" } else { "Download of" }), cx),
        }
        let id2 = id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            let _ = this.update(cx, |s, cx| {
                s.transfers.retain(|t| !(t.id == id2 && t.finished && t.error.is_none()));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sftp_download(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_ref() else { return };
        let remote = join(&st.cwd, &name);
        let Some(session) = st.session.clone() else {
            self.toast("Download failed: SFTP isn't connected".into(), cx);
            return;
        };
        let local = unique_download_path(&name);
        let (id, tx) = self.start_transfer(name, false, cx);
        self.spawn_tokio(cx, async move { session.download(&remote, &local, tx).await }, move |s, res, cx| s.finish_transfer(id, res, cx));
    }

    pub fn sftp_upload(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.sftp.as_ref().and_then(|s| s.session.clone()) else {
            self.toast("Upload failed: SFTP isn't connected".into(), cx);
            return;
        };
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Upload".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |s, cx| {
                let Some(cwd) = s.sftp.as_ref().map(|st| st.cwd.clone()) else { return };
                for path in paths {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                    let remote = join(&cwd, &name);
                    let (id, tx) = s.start_transfer(name, true, cx);
                    let session = session.clone();
                    s.spawn_tokio(cx, async move { session.upload(&path, &remote, tx).await }, move |s, res, cx| s.finish_transfer(id, res, cx));
                }
            });
        })
        .detach();
    }

    fn sftp_open_entry(&mut self, e: &RemoteEntry, cx: &mut Context<Self>) {
        let Some(cwd) = self.sftp.as_ref().map(|s| s.cwd.clone()) else { return };
        if e.is_dir {
            self.sftp_list(join(&cwd, &e.name), cx);
        } else {
            self.sftp_download(e.name.clone(), cx);
        }
    }

    fn sftp_pick_host(&mut self, host: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        let existing = self
            .tabs
            .iter()
            .find(|t| t.host_id == Some(host) && !matches!(t.status, SshStatus::Disconnected(_)))
            .map(|t| t.id);
        let tab = existing.or_else(|| self.connect_with(host, false, None, window, cx));
        self.set_view(SshView::Sftp, window, cx);
        if let Some(tab) = tab {
            self.open_sftp(tab, cx);
        }
    }

    pub(crate) fn render_sftp(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let Some(st) = self.sftp.as_ref() else {
            return self.render_sftp_chooser(enter, window, cx).into_any_element();
        };
        let settle = tween_from(("ssh-sftp-settle", st.list_gen), 0.0, 1.0, Transition::ms(240, Ease::SWIFT), window);
        let cwd = st.cwd.clone();
        let title = st.title.clone();
        let loading = st.loading;
        let error = st.error.clone();
        let entries = st.entries.clone();
        let connected = st.session.is_some() || st.fake;

        // Breadcrumb: each segment navigates.
        let mut crumbs: Vec<AnyElement> = Vec::new();
        let mut acc = String::new();
        let segs: Vec<String> = cwd.split('/').filter(|s| !s.is_empty()).map(String::from).collect();
        crumbs.push(crumb("sftp-crumb-root", "/".into(), segs.is_empty(), "/".into(), &t, cx));
        for (i, seg) in segs.iter().enumerate() {
            acc = format!("{acc}/{seg}");
            let last = i + 1 == segs.len();
            if i > 0 {
                crumbs.push(qubit_icon("chevron-right", 11.0, t.muted).into_any_element());
            }
            crumbs.push(crumb(SharedString::from(format!("sftp-crumb-{i}")), seg.clone(), last, acc.clone(), &t, cx));
        }

        let header = page_header(
            title,
            None,
            enter,
            vec![
                btn("sftp-close", "Hosts", Some("server"), Tone::Secondary, true, &t)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sftp = None;
                        cx.notify();
                    }))
                    .into_any_element(),
                btn("sftp-mkdir", "New folder", Some("folder-plus"), Tone::Secondary, connected, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_modal(Modal::SftpName { mkdir: true, from: None }, window, cx)))
                    .into_any_element(),
                btn("sftp-upload", "Upload", Some("upload"), Tone::Create, connected, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.sftp_upload(cx)))
                    .into_any_element(),
            ],
            &t,
        );

        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(40.0))
            .px(px(10.0))
            .border_b_1()
            .border_color(t.rule)
            .child(
                icon_btn("sftp-up", "corner-left-up", &t).on_click(cx.listener({
                    let cwd = cwd.clone();
                    move |this, _, _, cx| this.sftp_list(parent(&cwd), cx)
                })),
            )
            .child(icon_btn("sftp-refresh", "refresh", &t).on_click(cx.listener(|this, _, _, cx| this.sftp_refresh(cx))))
            .child(div().flex().items_center().gap(px(2.0)).min_w_0().flex_1().overflow_hidden().children(crumbs))
            .when(loading, |d| d.child(qubit_spinner(13.0, t.muted, window, cx)));

        let list: AnyElement = if let Some(e) = error.filter(|_| entries.is_empty()) {
            empty_state("alert-triangle", "Can't open this folder", Some(e.into()), None, &t).into_any_element()
        } else if entries.is_empty() && !loading {
            empty_state("folder", "Empty folder", None, None, &t).into_any_element()
        } else {
            let selected = self.sftp.as_ref().and_then(|s| s.selected.clone());
            div()
                .id("sftp-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .py(px(4.0))
                .children(entries.into_iter().enumerate().map(|(ix, e)| {
                    let name = e.name.clone();
                    let is_sel = selected.as_deref() == Some(&e.name);
                    let path = join(&cwd, &e.name);
                    let entry = e.clone();
                    let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
                    let (p1, p2) = (path.clone(), path.clone());
                    let is_dir = e.is_dir;
                    let row = div()
                        .id(SharedString::from(format!("sftp-{ix}")))
                        .group("sftp-row")
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .h(px(36.0))
                        .mx(px(6.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .bg(if is_sel { t.pane } else { gpui::transparent_black() })
                        .hover(|s| s.bg(t.hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            if ev.click_count() >= 2 {
                                this.sftp_open_entry(&entry, cx);
                            } else if let Some(st) = this.sftp.as_mut() {
                                st.selected = Some(n1.clone());
                                cx.notify();
                            }
                        }))
                        .child(qubit_icon(if e.is_dir { "folder" } else { "file" }, 15.0, if e.is_dir { t.blue } else { t.ink_soft }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.0))
                                .font_weight(if e.is_dir { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                .text_color(t.ink)
                                .child(e.name.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .invisible()
                                .group_hover("sftp-row", |s| s.visible())
                                .when(!is_dir, |d| {
                                    d.child(icon_btn(SharedString::from(format!("sftp-dl-{ix}")), "download", &t).on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.sftp_download(n2.clone(), cx);
                                    })))
                                })
                                .child(icon_btn(SharedString::from(format!("sftp-mv-{ix}")), "pencil", &t).on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_modal(Modal::SftpName { mkdir: false, from: Some(p1.clone()) }, window, cx);
                                })))
                                .child(icon_btn(SharedString::from(format!("sftp-rm-{ix}")), "trash", &t).on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    let _ = &n3;
                                    this.open_modal(Modal::SftpDelete { path: p2.clone(), is_dir }, window, cx);
                                }))),
                        )
                        .child(div().w(px(80.0)).flex_shrink_0().text_right().text_size(px(12.0)).text_color(t.muted).child(if e.is_dir { "—".to_string() } else { bytes(e.size) }))
                        .child(div().w(px(90.0)).flex_shrink_0().text_right().text_size(px(12.0)).text_color(t.muted).child(e.modified.map(super::widgets::ago).unwrap_or_default()))
                        .child(div().w(px(92.0)).flex_shrink_0().font_family(FONT_MONO).text_size(px(11.0)).text_color(t.muted).child(e.permissions.clone()));
                    row_settle(row, ix, settle)
                }))
                .into_any_element()
        };

        let transfers: Vec<AnyElement> = self
            .transfers
            .iter()
            .map(|tr| {
                let frac = if tr.total > 0 { (tr.done as f32 / tr.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                let shown = tween(("sftp-tr", tr.id as usize), frac, Transition::MICRO, window);
                let color = if tr.error.is_some() { red() } else if tr.finished { super::widgets::green() } else { t.blue };
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .h(px(34.0))
                    .child(qubit_icon(if tr.upload { "upload" } else { "download" }, 13.0, t.ink_soft))
                    .child(div().w(px(220.0)).truncate().text_size(px(12.0)).text_color(t.ink).child(tr.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .h(px(5.0))
                            .rounded(px(999.0))
                            .bg(t.pill_secondary)
                            .child(div().h_full().w(gpui::relative(shown)).rounded(px(999.0)).bg(color)),
                    )
                    .child(
                        div()
                            .w(px(150.0))
                            .text_right()
                            .text_size(px(11.5))
                            .text_color(if tr.error.is_some() { red() } else { t.muted })
                            .truncate()
                            .child(match (&tr.error, tr.finished) {
                                (Some(e), _) => e.clone(),
                                (None, true) => "Done".into(),
                                (None, false) if tr.total > 0 => format!("{} / {}", bytes(tr.done), bytes(tr.total)),
                                _ => "Starting…".into(),
                            }),
                    )
                    .into_any_element()
            })
            .collect();
        let has_transfers = !transfers.is_empty();

        list_page(
            header,
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(toolbar)
                .child(list)
                .when(has_transfers, |d| {
                    d.child(div().border_t_1().border_color(t.rule).py(px(4.0)).children(transfers))
                }),
            &t,
        )
        .into_any_element()
    }

    fn render_sftp_chooser(&mut self, enter: f32, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let header = page_header("SFTP", None, enter, vec![], &t);
        let sessions: Vec<(u64, String, SshStatus)> = self
            .tabs
            .iter()
            .filter(|tab| !matches!(tab.status, SshStatus::Disconnected(_)))
            .map(|tab| (tab.id, tab.title.to_string(), tab.status.clone()))
            .collect();
        let hosts: Vec<(ItemId, String, String, &'static str, Option<String>)> = self
            .scoped(ItemKind::Host)
            .filter_map(|i| match &i.item {
                VaultItem::Host(h) => Some((i.id, super::resolve::display_name(h), super::hosts::target_of(h), super::widgets::host_glyph(h.icon.as_deref(), h.os.as_deref()), h.color.clone())),
                _ => None,
            })
            .collect();
        if sessions.is_empty() && hosts.is_empty() {
            return list_page(header, empty_state("folder", "No hosts yet", Some("Add a host to browse its files.".into()), None, &t), &t);
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for (tab, title, status) in sessions {
            rows.push(
                menu_option(SharedString::from(format!("sftp-tab-{tab}")), "terminal", Some(super::hosts::session_color(&status, &t)), title, Some("Open session".into()), false, &t)
                    .mx(px(6.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_sftp(tab, cx)))
                    .into_any_element(),
            );
        }
        for (id, name, target, os, color) in hosts {
            rows.push(
                menu_option(SharedString::from(format!("sftp-host-{id}")), os, parse_color(color.as_deref()), name, Some(target.into()), false, &t)
                    .mx(px(6.0))
                    .on_click(cx.listener(move |this, _, window, cx| this.sftp_pick_host(id, window, cx)))
                    .into_any_element(),
            );
        }
        list_page(header, div().id("sftp-choose").size_full().overflow_y_scroll().py(px(6.0)).flex().flex_col().gap(px(2.0)).children(rows), &t)
    }
}

fn crumb(id: impl Into<gpui::ElementId>, label: String, last: bool, path: String, t: &QubitTheme, cx: &mut Context<SshWorkspace>) -> AnyElement {
    div()
        .id(id)
        .px(px(6.0))
        .h(px(24.0))
        .flex()
        .items_center()
        .rounded(px(6.0))
        .flex_shrink_0()
        .text_size(px(12.5))
        .font_weight(if last { FontWeight::MEDIUM } else { FontWeight::NORMAL })
        .text_color(if last { t.ink } else { t.muted })
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .on_click(cx.listener(move |this, _, _, cx| this.sftp_list(path.clone(), cx)))
        .child(label)
        .into_any_element()
}

fn unique_download_path(name: &str) -> PathBuf {
    let dir = super::hosts::home().join("Downloads");
    let mut p = dir.join(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut n = 1;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    p
}

use qubit_ui::tween;
