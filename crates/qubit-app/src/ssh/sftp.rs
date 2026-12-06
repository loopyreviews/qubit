//! SFTP browser on an open session: list, navigate, multi-select, upload (picker or drop from
//! Finder, folders too), download to ~/Downloads, new folder, rename, delete. Transfers show as
//! cards in the bottom-right corner.

use super::modal::{Modal, Sheet};
use super::widgets::{
    Tone, btn, bytes, empty_state, field, icon_btn, list_page, menu_option, menu_panel, menu_row,
    page_header, parse_color, red,
};
use super::sftp_view::{ClosingTab, OpenFile, archive_of};
use super::{F, SshView, SshWorkspace, validate};
use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, ExternalPaths, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ScrollStrategy, SharedString, UniformListScrollHandle, Window,
    div, prelude::*, uniform_list,
};
use qubit_model::{ItemId, ItemKind, RemoteEntry, SshStatus, VaultItem};
use qubit_ssh::SftpSession;
use qubit_ui::{
    Ease, FONT_MONO, FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_spinner,
    spx as px, tween, tween_from,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW_H: f32 = 34.0;

pub struct SftpState {
    pub tab_id: u64,
    pub title: String,
    pub session: Option<Arc<SftpSession>>,
    pub cwd: String,
    pub entries: Vec<RemoteEntry>,
    pub loading: bool,
    pub error: Option<String>,
    /// Selected entry names in `cwd`.
    pub selected: HashSet<String>,
    /// Row that shift-click ranges extend from.
    pub anchor: Option<usize>,
    /// Row a drag-select started on, and whether the pointer has left it.
    pub drag: Option<usize>,
    pub drag_moved: bool,
    /// Set by a row's press so the press bubbling to the list doesn't clear the selection.
    row_pressed: bool,
    /// Right-click menu position.
    pub menu: Option<(f32, f32)>,
    /// Folder being opened; the breadcrumb shows it while its listing loads.
    pub pending: Option<String>,
    /// Bumped per listing request so a slow, superseded response is dropped.
    pub req: u64,
    pub list_gen: usize,
    pub scroll: UniformListScrollHandle,
    /// Demo listing (no server behind it).
    pub fake: bool,
    /// Files open in the split pane, and the one showing.
    pub files: Vec<OpenFile>,
    pub active: usize,
    pub next_file: u64,
    /// Width of the file pane, and the pointer x and width a resize started from.
    pub split_w: f32,
    pub split_drag: Option<(f32, f32)>,
    /// The last tab was closed: the pane is sliding shut and drops its file once it has.
    pub collapsing: bool,
    /// Closed tabs shrinking away, and where each tab sat in the last frame.
    pub closing_tabs: Vec<ClosingTab>,
    pub tab_slots: Vec<(u64, f32, f32)>,
    /// The path bar is a text field (double-clicked), and whether it has had focus yet.
    pub path_edit: bool,
    path_focused: bool,
    /// Remote home, for paths starting with `~`.
    pub home: String,
}

impl SftpState {
    pub fn new(tab_id: u64, title: String) -> Self {
        Self {
            tab_id,
            title,
            session: None,
            cwd: String::new(),
            entries: Vec::new(),
            loading: true,
            error: None,
            selected: HashSet::new(),
            anchor: None,
            drag: None,
            drag_moved: false,
            row_pressed: false,
            menu: None,
            pending: None,
            req: 0,
            list_gen: 0,
            scroll: UniformListScrollHandle::new(),
            fake: false,
            files: Vec::new(),
            active: 0,
            next_file: 0,
            split_w: 560.0,
            split_drag: None,
            collapsing: false,
            closing_tabs: Vec::new(),
            tab_slots: Vec::new(),
            path_edit: false,
            path_focused: false,
            home: String::new(),
        }
    }

    /// Selected entries, in listing order.
    fn selection(&self) -> Vec<RemoteEntry> {
        self.entries.iter().filter(|e| self.selected.contains(&e.name)).cloned().collect()
    }

    fn select_range(&mut self, a: usize, b: usize) {
        let (lo, hi) = (a.min(b), a.max(b));
        self.selected = self.entries.iter().skip(lo).take(hi - lo + 1).map(|e| e.name.clone()).collect();
    }
}

pub struct Transfer {
    pub id: u64,
    pub name: String,
    pub upload: bool,
    pub done: u64,
    pub total: u64,
    pub finished: bool,
    pub error: Option<String>,
    pub started: Instant,
    /// Where a download lands (removed again if it fails or is cancelled).
    pub saved: Vec<PathBuf>,
    /// Remote folder an upload goes into.
    pub dest: String,
    cancel: Option<futures::channel::oneshot::Sender<()>>,
}

impl Transfer {
    pub fn new(id: u64, name: String, upload: bool) -> Self {
        Self {
            id,
            name,
            upload,
            done: 0,
            total: 0,
            finished: false,
            error: None,
            started: Instant::now(),
            saved: Vec::new(),
            dest: String::new(),
            cancel: None,
        }
    }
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

fn batch_name(names: &[String]) -> String {
    match names {
        [one] => one.clone(),
        many => format!("{} items", many.len()),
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
        self.sftp = Some(SftpState::new(tab_id, title));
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
                        st.home = home.clone();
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

    /// Open `path`. The breadcrumb moves at once; the old listing dims under a spinner until
    /// the new one arrives, and a newer navigation supersedes this one.
    pub fn sftp_list(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_mut() else { return };
        st.menu = None;
        let Some(session) = st.session.clone() else {
            if st.fake {
                st.cwd = path;
                st.entries.clear();
                st.selected.clear();
                st.list_gen += 1;
                cx.notify();
            }
            return;
        };
        if path != st.cwd {
            st.pending = Some(path.clone());
        }
        st.req += 1;
        st.loading = true;
        st.error = None;
        let (tab_id, req) = (st.tab_id, st.req);
        cx.notify();
        let p = path.clone();
        self.spawn_tokio(cx, async move { session.list_dir(&p).await }, move |s, res, cx| {
            let Some(st) = s.sftp.as_mut().filter(|st| st.tab_id == tab_id && st.req == req) else { return };
            st.loading = false;
            st.pending = None;
            match res {
                Ok(entries) => {
                    if st.cwd != path {
                        st.selected.clear();
                        st.anchor = None;
                        st.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        st.list_gen += 1;
                    } else {
                        // A refresh: keep whatever is still there selected.
                        st.selected.retain(|n| entries.iter().any(|e| &e.name == n));
                    }
                    st.cwd = path;
                    st.entries = entries;
                }
                Err(e) => {
                    if st.entries.is_empty() {
                        st.error = Some(format!("{e:#}"));
                    }
                    s.toast(format!("Opening {path} failed: {e:#}"), cx);
                }
            }
            cx.notify();
        });
    }

    pub(crate) fn sftp_refresh(&mut self, cx: &mut Context<Self>) {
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
            Err(e) => {
                s.toast(format!("{what} failed: {e:#}"), cx);
                s.sftp_refresh(cx);
            }
        });
    }

    /// Delete each `(path, is_dir)`.
    pub fn sftp_remove(&mut self, items: Vec<(String, bool)>, cx: &mut Context<Self>) {
        self.sftp_op("Delete", cx, move |s| {
            Box::pin(async move {
                for (path, is_dir) in items {
                    s.remove(&path, is_dir).await?;
                }
                Ok(())
            })
        });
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

    pub fn sheet_sftp_delete(&self, items: &[(String, bool)]) -> Sheet {
        let title = match items {
            [(path, _)] => format!("Delete {}?", path.rsplit('/').next().unwrap_or(path)),
            many => format!("Delete {} items?", many.len()),
        };
        let line = match items {
            [(_, true)] => "The folder and everything in it is removed from the server.",
            [(_, false)] => "The file is removed from the server.",
            _ => "They're removed from the server, folders with everything in them.",
        };
        Sheet::new(title).line(line).primary("Delete", Tone::Danger, true).width(400.0)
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
            if let Some(st) = self.sftp.as_mut() {
                st.selected = HashSet::from([name.clone()]);
            }
            self.sftp_op("Rename", cx, move |s| Box::pin(async move { s.rename(&from, &target).await }));
        }
    }

    // -----------------------------------------------------------------------------------
    // Transfers
    // -----------------------------------------------------------------------------------

    /// Start a transfer card and run `run` (given the progress sender) on Tokio. The card's
    /// × cancels it by dropping the future.
    fn run_transfer<Fut>(
        &mut self,
        mut tr: Transfer,
        cx: &mut Context<Self>,
        run: impl FnOnce(tokio::sync::mpsc::UnboundedSender<(u64, u64)>) -> Fut,
    ) where
        Fut: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let id = tr.id;
        let (cancel_tx, cancel_rx) = futures::channel::oneshot::channel::<()>();
        tr.cancel = Some(cancel_tx);
        self.transfers.retain(|t| !t.finished || t.error.is_some());
        self.transfers.push(tr);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, u64)>();
        // Progress: coalesce bursts into one repaint each.
        cx.spawn(async move |this, cx| {
            while let Some(mut latest) = rx.recv().await {
                while let Ok(p) = rx.try_recv() {
                    latest = p;
                }
                let alive = this.update(cx, |s, cx| {
                    if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
                        (t.done, t.total) = latest;
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
        })
        .detach();
        let work = run(tx);
        let fut = async move {
            match futures::future::select(Box::pin(work), cancel_rx).await {
                futures::future::Either::Left((res, _)) => res,
                futures::future::Either::Right(_) => Err(anyhow::anyhow!("Cancelled")),
            }
        };
        self.spawn_tokio(cx, fut, move |s, res, cx| s.finish_transfer(id, res, cx));
        cx.notify();
    }

    fn next_transfer_id(&self) -> u64 {
        self.transfers.iter().map(|t| t.id).max().unwrap_or(0) + 1
    }

    fn finish_transfer(&mut self, id: u64, res: anyhow::Result<()>, cx: &mut Context<Self>) {
        let Some(ix) = self.transfers.iter().position(|t| t.id == id) else { return };
        let cancelled = matches!(&res, Err(e) if e.to_string() == "Cancelled");
        let t = &mut self.transfers[ix];
        t.finished = true;
        t.cancel = None;
        if res.is_err() && !t.upload {
            for p in &t.saved {
                let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
            }
        }
        match res {
            Ok(()) => {
                t.total = t.total.max(t.done);
                t.done = t.total;
            }
            Err(e) => t.error = Some(format!("{e:#}")),
        }
        let (upload, dest) = (t.upload, t.dest.clone());
        if cancelled {
            self.transfers.remove(ix);
        } else if self.transfers[ix].error.is_none() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = this.update(cx, |s, cx| {
                    s.transfers.retain(|t| !(t.id == id && t.finished && t.error.is_none()));
                    cx.notify();
                });
            })
            .detach();
        }
        if upload && self.sftp.as_ref().is_some_and(|s| s.cwd == dest) {
            self.sftp_refresh(cx);
        }
        cx.notify();
    }

    fn cancel_transfer(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(c) = self.transfers.iter_mut().find(|t| t.id == id).and_then(|t| t.cancel.take()) {
            let _ = c.send(());
        }
        self.transfers.retain(|t| !(t.id == id && t.finished));
        cx.notify();
    }

    /// Download entries of the current folder (folders recursively) into ~/Downloads.
    pub fn sftp_download(&mut self, entries: Vec<RemoteEntry>, cx: &mut Context<Self>) {
        if entries.is_empty() {
            return;
        }
        let Some(st) = self.sftp.as_ref() else { return };
        let Some(session) = st.session.clone() else {
            self.toast("Download failed: SFTP isn't connected".into(), cx);
            return;
        };
        let items: Vec<(String, PathBuf, bool)> =
            entries.iter().map(|e| (join(&st.cwd, &e.name), unique_download_path(&e.name), e.is_dir)).collect();
        let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        let mut tr = Transfer::new(self.next_transfer_id(), batch_name(&names), false);
        tr.saved = items.iter().map(|i| i.1.clone()).collect();
        self.run_transfer(tr, cx, move |tx| async move { session.download_many(items, tx).await });
    }

    /// Download one file by its full path (an open tab's file, wherever the listing is).
    pub(crate) fn sftp_download_path(&mut self, path: String, e: RemoteEntry, cx: &mut Context<Self>) {
        let Some(session) = self.sftp.as_ref().and_then(|s| s.session.clone()) else {
            self.toast("Download failed: SFTP isn't connected".into(), cx);
            return;
        };
        let items = vec![(path, unique_download_path(&e.name), false)];
        let mut tr = Transfer::new(self.next_transfer_id(), e.name.clone(), false);
        tr.saved = items.iter().map(|i| i.1.clone()).collect();
        self.run_transfer(tr, cx, move |tx| async move { session.download_many(items, tx).await });
    }

    /// Upload local files and folders into the current folder.
    pub fn sftp_upload_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let Some(st) = self.sftp.as_ref() else { return };
        let Some(session) = st.session.clone() else {
            self.toast("Upload failed: SFTP isn't connected".into(), cx);
            return;
        };
        let dest = st.cwd.clone();
        let names: Vec<String> =
            paths.iter().map(|p| p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string()).collect();
        let mut tr = Transfer::new(self.next_transfer_id(), batch_name(&names), true);
        tr.dest = dest.clone();
        self.run_transfer(tr, cx, move |tx| async move { session.upload_many(paths, &dest, tx).await });
    }

    pub fn sftp_upload(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: true, multiple: true, prompt: Some("Upload".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |s, cx| s.sftp_upload_paths(paths, cx));
        })
        .detach();
    }

    // -----------------------------------------------------------------------------------
    // Typed paths
    // -----------------------------------------------------------------------------------

    pub(crate) fn sftp_begin_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_mut() else { return };
        let dir = st.pending.clone().unwrap_or_else(|| st.cwd.clone());
        st.path_edit = true;
        st.path_focused = false;
        st.menu = None;
        self.set_val(F::SftpPath, &dir, cx);
        self.inputs[&F::SftpPath].update(cx, |i, cx| i.select_everything(cx));
        self.focus(F::SftpPath, window, cx);
        cx.notify();
    }

    pub(crate) fn sftp_end_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(st) = self.sftp.as_mut() {
            st.path_edit = false;
        }
        window.blur();
        cx.notify();
    }

    /// Go to the typed path: a folder opens in the list, a file opens its folder and then the
    /// file in the pane (archives extract).
    pub(crate) fn sftp_submit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.val(F::SftpPath, cx);
        let Some(st) = self.sftp.as_ref() else { return };
        let path = resolve_path(&typed, &st.cwd, &st.home);
        self.sftp_end_path_edit(window, cx);
        let Some(st) = self.sftp.as_ref() else { return };
        if path == st.cwd {
            return;
        }
        let Some(session) = st.session.clone() else {
            // Demo: everything is a folder.
            self.sftp_list(path, cx);
            return;
        };
        let p = path.clone();
        self.spawn_tokio(
            cx,
            async move {
                match session.list_dir(&p).await {
                    Ok(_) => Ok(None),
                    Err(e) => {
                        let name = p.rsplit('/').next().unwrap_or_default().to_string();
                        let file = session.list_dir(&parent(&p)).await.ok().and_then(|es| es.into_iter().find(|x| x.name == name && !x.is_dir));
                        file.map(Some).ok_or(e)
                    }
                }
            },
            move |s, res, cx| match res {
                Ok(None) => s.sftp_list(path, cx),
                Ok(Some(file)) => {
                    let dir = parent(&path);
                    if s.sftp.as_ref().is_some_and(|st| st.cwd != dir) {
                        s.sftp_list(dir, cx);
                    }
                    if let Some(st) = s.sftp.as_mut() {
                        st.selected = HashSet::from([file.name.clone()]);
                    }
                    if archive_of(&file.name).is_some() {
                        s.toast(format!("{} is an archive: double-click it to extract", file.name), cx);
                    } else {
                        s.sftp_open_path(path, &file, cx);
                    }
                }
                Err(e) => s.toast(format!("Can't open {path}: {e:#}"), cx),
            },
        );
    }

    fn sftp_open_entry(&mut self, e: &RemoteEntry, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_ref() else { return };
        let base = st.pending.clone().unwrap_or_else(|| st.cwd.clone());
        if e.is_dir {
            self.sftp_list(join(&base, &e.name), cx);
        } else if archive_of(&e.name).is_some() {
            self.sftp_extract(e, cx);
        } else {
            self.sftp_open_file(e, cx);
        }
    }

    fn sftp_delete_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_ref() else { return };
        let items: Vec<(String, bool)> = st.selection().into_iter().map(|e| (join(&st.cwd, &e.name), e.is_dir)).collect();
        if !items.is_empty() {
            self.open_modal(Modal::SftpDelete { items }, window, cx);
        }
    }

    fn sftp_download_selection(&mut self, cx: &mut Context<Self>) {
        let sel = self.sftp.as_ref().map(|s| s.selection()).unwrap_or_default();
        self.sftp_download(sel, cx);
    }

    fn sftp_copy_paths(&mut self, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_ref() else { return };
        let paths: Vec<String> = st.selection().iter().map(|e| join(&st.cwd, &e.name)).collect();
        let n = paths.len();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(paths.join("\n")));
        self.toast(if n == 1 { "Copied path".into() } else { format!("Copied {n} paths") }, cx);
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

    // -----------------------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------------------

    pub(crate) fn render_sftp(&mut self, enter: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let Some(st) = self.sftp.as_ref() else {
            return self.render_sftp_chooser(enter, window, cx).into_any_element();
        };
        let shown_dir = st.pending.clone().unwrap_or_else(|| st.cwd.clone());
        let title = st.title.clone();
        let loading = st.loading;
        let navigating = loading && st.pending.is_some();
        let error = st.error.clone();
        let count = st.entries.len();
        let connected = st.session.is_some() || st.fake;
        let (req, list_gen) = (st.req, st.list_gen);
        let scroll = st.scroll.clone();
        let multi = st.selected.len();

        // Clicking away from the path field puts the breadcrumb back.
        let focused = self.is_focused(F::SftpPath, window, cx);
        let path_edit = st.path_edit && !(st.path_focused && !focused);
        let st = self.sftp.as_mut().expect("checked above");
        if st.path_edit && !path_edit {
            st.path_edit = false;
        } else if path_edit && focused {
            st.path_focused = true;
        }
        // Breadcrumb: each segment navigates.
        let mut crumbs: Vec<AnyElement> = Vec::new();
        let mut acc = String::new();
        let segs: Vec<String> = shown_dir.split('/').filter(|s| !s.is_empty()).map(String::from).collect();
        crumbs.push(crumb("sftp-crumb-root", "/".into(), segs.is_empty(), "/".into(), &t, cx));
        for (i, seg) in segs.iter().enumerate() {
            acc = format!("{acc}/{seg}");
            let last = i + 1 == segs.len();
            if i > 0 {
                crumbs.push(qubit_icon("chevron-right", 11.0, t.muted).into_any_element());
            }
            crumbs.push(crumb(SharedString::from(format!("sftp-crumb-{i}")), seg.clone(), last, acc.clone(), &t, cx));
        }

        // Double-click the breadcrumb (or the space after it) to type a path instead.
        let path_bar: AnyElement = if path_edit {
            div()
                .flex_1()
                .min_w_0()
                .h(px(28.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .rounded(px(999.0))
                .bg(t.card)
                .border_1()
                .border_color(t.rule_strong)
                .child(qubit_icon("folder", 13.0, t.muted))
                .child(div().flex_1().min_w_0().child(self.input(F::SftpPath).clone()))
                .into_any_element()
        } else {
            div()
                .id("sftp-crumbs")
                .flex()
                .items_center()
                .gap(px(2.0))
                .min_w_0()
                .flex_1()
                .h(px(26.0))
                .overflow_hidden()
                .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                    if ev.click_count() >= 2 {
                        this.sftp_begin_path_edit(window, cx);
                    }
                }))
                .children(crumbs)
                .into_any_element()
        };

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
                    let dir = shown_dir.clone();
                    move |this, _, _, cx| this.sftp_list(parent(&dir), cx)
                })),
            )
            .child(icon_btn("sftp-refresh", "refresh", &t).on_click(cx.listener(|this, _, _, cx| this.sftp_refresh(cx))))
            .child(path_bar)
            .when(loading && !navigating && count > 0, |d| d.child(qubit_spinner(13.0, t.muted, window, cx)));

        // While a folder opens: the old listing dims and a spinner sits over it. Eased in, so
        // a fast listing never flashes.
        let wait = if navigating {
            tween_from(("sftp-wait", req as usize), 0.0, 1.0, Transition::ms(220, Ease::OUT), window)
        } else {
            0.0
        };
        let settle = tween_from(("sftp-settle", list_gen), 0.0, 1.0, Transition::ms(130, Ease::OUT), window);

        let list: AnyElement = if count == 0 && loading {
            // Rows like the listing's: a file icon, a name, then size and date on the right.
            qubit_ui::skeleton(window, cx)
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(qubit_ui::skeleton_list(
                    16,
                    qubit_ui::SkelRow { height: 34.0, lead: Some((16.0, false)), sub: false, trailing: &[44.0, 72.0] },
                    qubit_ui::bone_color(&t),
                ))
                .into_any_element()
        } else if let Some(e) = error.filter(|_| count == 0) {
            empty_state("alert-triangle", "Can't open this folder", Some(e.into()), None, &t).into_any_element()
        } else if count == 0 {
            empty_state("folder", "Empty folder", Some("Drop files here to upload.".into()), None, &t).into_any_element()
        } else {
            uniform_list("sftp-list", count, cx.processor(|this, range, window, cx| this.sftp_rows(range, window, cx)))
                .track_scroll(scroll)
                .flex_1()
                .min_h_0()
                .py(px(4.0))
                .opacity((0.55 + 0.45 * settle) * (1.0 - 0.6 * wait))
                .into_any_element()
        };

        let body = div()
            .id("sftp-body")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(11.0))
            .border_2()
            .border_color(gpui::transparent_black())
            .drag_over::<ExternalPaths>({
                let (bg, rim) = (alpha(t.accent, 0.07), t.accent);
                move |s, _, _, _| s.bg(bg).border_color(rim)
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.sftp_upload_paths(paths.paths().to_vec(), cx)))
            // A press on empty space clears the selection; a release anywhere ends a drag.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(st) = this.sftp.as_mut() {
                    if std::mem::take(&mut st.row_pressed) {
                        return;
                    }
                    st.selected.clear();
                    st.menu = None;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
                if let Some(st) = this.sftp.as_mut() {
                    st.drag = None;
                }
            }))
            .child(toolbar)
            .child(list)
            .when(wait > 0.01, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(40.0))
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(wait)
                        .child(
                            div()
                                .size(px(44.0))
                                .rounded(px(999.0))
                                .bg(t.popover)
                                .border_1()
                                .border_color(t.rule)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(qubit_spinner(18.0, t.ink_soft, window, cx)),
                        ),
                )
            })
            .when(multi > 1, |d| d.child(self.sftp_bulk_bar(multi, window, cx)));

        // The file pane slides open with its first file and shut after its last.
        let pane = self.sftp.as_ref().filter(|s| !s.files.is_empty()).map(|s| {
            let target = if s.collapsing { 0.0 } else { 1.0 };
            (s.collapsing, tween_from("sftp-pane", 0.0, target, Transition::ms(260, Ease::SWIFT), window))
        });
        let pane = match pane {
            Some((true, p)) if p <= 0.01 => {
                if let Some(st) = self.sftp.as_mut() {
                    st.files.clear();
                    st.closing_tabs.clear();
                    st.collapsing = false;
                    st.active = 0;
                }
                None
            }
            other => other.map(|(_, p)| p),
        };
        if let Some(p) = pane {
            let split = self.sftp_split(body.into_any_element(), p, window, cx);
            return qubit_ui::qubit_pane(&t)
                .size_full()
                .flex()
                .flex_col()
                .p(px(14.0))
                .gap(px(10.0))
                .child(header)
                .child(div().flex_1().min_h_0().child(split))
                .into_any_element();
        }
        list_page(header, body, &t).into_any_element()
    }

    /// The visible rows of the listing (virtualized: only these are built).
    fn sftp_rows(&mut self, range: std::ops::Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = QubitTheme::of(cx);
        let Some(st) = self.sftp.as_ref() else { return Vec::new() };
        let sel_bg = alpha(t.accent, 0.16);
        let end = range.end.min(st.entries.len());
        let start = range.start.min(end);
        st.entries[start..end]
            .iter()
            .enumerate()
            .map(|(off, e)| {
                let ix = start + off;
                let is_sel = st.selected.contains(&e.name);
                let entry = e.clone();
                let (n_down, n_up, n_right) = (e.name.clone(), e.name.clone(), e.name.clone());
                let row = div()
                    .id(SharedString::from(format!("sftp-{ix}")))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(ROW_H))
                    .flex_1()
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .bg(if is_sel { sel_bg } else { gpui::transparent_black() })
                    .when(!is_sel, |d| d.hover(|s| s.bg(t.hover)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        let Some(st) = this.sftp.as_mut() else { return };
                        st.row_pressed = true;
                        st.menu = None;
                        if ev.modifiers.secondary() {
                            if !st.selected.remove(&n_down) {
                                st.selected.insert(n_down.clone());
                            }
                            st.anchor = Some(ix);
                            st.drag = None;
                        } else if ev.modifiers.shift {
                            st.select_range(st.anchor.unwrap_or(ix), ix);
                            st.drag = None;
                        } else {
                            st.drag = Some(ix);
                            st.drag_moved = false;
                        }
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let Some(st) = this.sftp.as_mut() else { return };
                        let Some(a) = st.drag else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            st.drag = None;
                            return;
                        }
                        if a != ix || st.drag_moved {
                            st.drag_moved = true;
                            st.select_range(a, ix);
                            st.anchor = Some(a);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                        if ev.modifiers.secondary() || ev.modifiers.shift {
                            return;
                        }
                        let Some(st) = this.sftp.as_mut() else { return };
                        let was_drag = st.drag.is_some() && st.drag_moved;
                        st.drag = None;
                        st.drag_moved = false;
                        if !was_drag {
                            st.selected = HashSet::from([n_up.clone()]);
                            st.anchor = Some(ix);
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        if ev.click_count() >= 2 && !ev.modifiers().secondary() && !ev.modifiers().shift {
                            this.sftp_open_entry(&entry, cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let Some(st) = this.sftp.as_mut() else { return };
                        if !st.selected.contains(&n_right) {
                            st.selected = HashSet::from([n_right.clone()]);
                            st.anchor = Some(ix);
                        }
                        st.menu = Some((f32::from(ev.position.x), f32::from(ev.position.y)));
                        cx.notify();
                    }))
                    .child(
                        qubit_ui::file_icons::file_glyph(&e.name, &join(&st.cwd, &e.name), e.is_dir, 16.0, t.ink_soft, &t)
                            .map(IntoElement::into_any_element)
                            .unwrap_or_else(|| {
                                div()
                                    .size(px(16.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(qubit_icon(if e.is_dir { "folder" } else { "file" }, 15.0, if e.is_dir { t.blue } else { t.ink_soft }))
                                    .into_any_element()
                            }),
                    )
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
                    .child(div().w(px(80.0)).flex_shrink_0().text_right().text_size(px(12.0)).text_color(t.muted).child(if e.is_dir { "—".to_string() } else { bytes(e.size) }))
                    .child(div().w(px(90.0)).flex_shrink_0().text_right().text_size(px(12.0)).text_color(t.muted).child(e.modified.map(super::widgets::ago).unwrap_or_default()))
                    .child(div().w(px(92.0)).flex_shrink_0().font_family(FONT_MONO).text_size(px(11.0)).text_color(t.muted).child(e.permissions.clone()));
                div().w_full().flex().px(px(6.0)).child(row).into_any_element()
            })
            .collect()
    }

    /// Floating bar for a multi-selection, like the pods table's.
    fn sftp_bulk_bar(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let p = tween_from("sftp-bulk-in", 0.0, 1.0, Transition::OVERLAY, window);
        let ink = t.obsidian_ink;
        let pill = |id: &'static str, icon: &'static str, label: &'static str, danger: bool| {
            let (bg, hover) = if danger { (red(), alpha(red(), 0.86)) } else { (alpha(ink, 0.1), alpha(ink, 0.18)) };
            let fg = if danger { gpui::white() } else { ink };
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(999.0))
                .bg(bg)
                .text_color(fg)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(qubit_icon(icon, 12.0, fg))
                .child(label)
        };
        div()
            .absolute()
            .bottom(px(14.0 - 6.0 * (1.0 - p)))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .opacity(p)
            .child(
                div()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(38.0))
                    .px(px(8.0))
                    .rounded(px(999.0))
                    .bg(t.obsidian)
                    .border_1()
                    .border_color(t.obsidian_rule)
                    .child(
                        div()
                            .pl(px(8.0))
                            .pr(px(4.0))
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.5))
                            .text_color(ink)
                            .child(format!("{n} selected")),
                    )
                    .child(pill("sftp-bulk-dl", "download", "Download", false).on_click(cx.listener(|this, _, _, cx| this.sftp_download_selection(cx))))
                    .child(pill("sftp-bulk-copy", "copy", "Copy paths", false).on_click(cx.listener(|this, _, _, cx| this.sftp_copy_paths(cx))))
                    .child(pill("sftp-bulk-rm", "trash", "Delete", true).on_click(cx.listener(|this, _, window, cx| this.sftp_delete_selection(window, cx))))
                    .child(
                        div()
                            .id("sftp-bulk-clear")
                            .size(px(26.0))
                            .rounded(px(999.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(alpha(ink, 0.14)))
                            .child(qubit_icon("x", 13.0, alpha(ink, 0.8)))
                            .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(st) = this.sftp.as_mut() {
                                st.selected.clear();
                            }
                            cx.notify();
                        })),
                    ),
            )
            .into_any_element()
    }

    /// Right-click menu over the listing.
    pub(crate) fn render_sftp_menu(&mut self, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let Some(st) = self.sftp.as_ref() else { return div().into_any_element() };
        let sel = st.selection();
        let single = (sel.len() == 1).then(|| sel[0].clone());
        let cwd = st.cwd.clone();
        let p = tween_from(("sftp-ctx", (x as usize) ^ (y as usize)), 0.0, 1.0, Transition::OVERLAY, window);
        let vp = window.viewport_size();
        let w = 200.0f32;
        let rows = 2 + usize::from(single.is_some()) * 3;
        let h = rows as f32 * (qubit_ui::MENU_ROW_H + 1.0) + qubit_ui::MENU_PAD * 2.0;
        let x = x.min(f32::from(vp.width) - w - 10.0).max(8.0);
        let y = y.min(f32::from(vp.height) - h - 10.0).max(8.0);
        let close = |this: &mut Self| {
            if let Some(st) = this.sftp.as_mut() {
                st.menu = None;
            }
        };
        let mut panel = menu_panel(&t)
            .absolute()
            .left(gpui::px(x))
            .top(gpui::px(y))
            .w(px(w))
            .opacity(p)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(e) = single.clone() {
            let (icon, label) = match () {
                _ if e.is_dir => ("folder", "Open"),
                _ if archive_of(&e.name).is_some() => ("package", "Extract here"),
                _ => ("file-text", "Open"),
            };
            panel = panel.child(menu_row("sftp-ctx-open", icon, label, false, &t).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.sftp_open_entry(&e, cx);
            })));
        }
        panel = panel.child(menu_row("sftp-ctx-dl", "download", "Download", false, &t).on_click(cx.listener(move |this, _, _, cx| {
            close(this);
            this.sftp_download_selection(cx);
        })));
        if let Some(e) = single {
            let from = join(&cwd, &e.name);
            panel = panel
                .child(menu_row("sftp-ctx-mv", "pencil", "Rename", false, &t).on_click(cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.open_modal(Modal::SftpName { mkdir: false, from: Some(from.clone()) }, window, cx);
                })))
                .child(menu_row("sftp-ctx-copy", "copy", "Copy path", false, &t).on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.sftp_copy_paths(cx);
                })));
        }
        panel = panel.child(menu_row("sftp-ctx-rm", "trash", "Delete", true, &t).on_click(cx.listener(move |this, _, window, cx| {
            close(this);
            this.sftp_delete_selection(window, cx);
        })));
        div()
            .id("sftp-ctx-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                close(this);
                cx.notify();
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                close(this);
                cx.notify();
                cx.stop_propagation();
            }))
            .child(panel)
            .into_any_element()
    }

    /// Transfer cards stacked in the bottom-right corner, newest at the bottom. `lift` moves
    /// them up while the shared toast sits there.
    pub fn render_transfers(&mut self, lift: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.transfers.is_empty() {
            return div().into_any_element();
        }
        let t = QubitTheme::of(cx);
        let skip = self.transfers.len().saturating_sub(4);
        let cards: Vec<AnyElement> = self
            .transfers
            .iter()
            .skip(skip)
            .map(|tr| {
                let id = tr.id;
                let p = tween_from(("sftp-tr-in", id as usize), 0.0, 1.0, Transition::ms(200, Ease::SWIFT), window);
                let frac = if tr.total > 0 { (tr.done as f32 / tr.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                let shown = tween(("sftp-tr", id as usize), frac, Transition::MICRO, window);
                let running = !tr.finished;
                let (tile, glyph) = match (&tr.error, tr.finished) {
                    (Some(_), _) => (red(), "alert-triangle"),
                    (None, true) => (super::widgets::green(), "check"),
                    (None, false) => (t.blue, if tr.upload { "upload" } else { "download" }),
                };
                let status = match (&tr.error, tr.finished) {
                    (Some(e), _) => e.clone(),
                    (None, true) if tr.upload => format!("Uploaded to {}", tr.dest.rsplit('/').find(|s| !s.is_empty()).unwrap_or("/")),
                    (None, true) => "Saved to Downloads".into(),
                    (None, false) if tr.total > 0 => {
                        let secs = tr.started.elapsed().as_secs_f64().max(0.25);
                        let rate = (tr.done as f64 / secs) as u64;
                        format!("{} of {} · {}/s", bytes(tr.done), bytes(tr.total), bytes(rate))
                    }
                    _ => "Preparing…".into(),
                };
                let reveal = (tr.finished && tr.error.is_none() && !tr.upload).then(|| tr.saved.first().cloned()).flatten();
                div()
                    .id(SharedString::from(format!("sftp-tr-{id}")))
                    .occlude()
                    .w(px(330.0))
                    .mt(px(8.0 * (1.0 - p)))
                    .opacity(p)
                    .rounded(px(12.0))
                    .bg(t.card)
                    .border_1()
                    .border_color(alpha(t.ink, 0.14))
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .p(px(10.0))
                            .child(
                                div()
                                    .size(px(30.0))
                                    .rounded(px(9.0))
                                    .bg(tile)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(qubit_icon(glyph, 15.0, gpui::white())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(div().truncate().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(tr.name.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(if tr.error.is_some() { red() } else { t.muted })
                                            .child(status),
                                    ),
                            )
                            .when_some(reveal, |d, path| {
                                d.child(btn(SharedString::from(format!("sftp-tr-show-{id}")), "Show", None, Tone::Secondary, true, &t).h(px(24.0)).px(px(10.0)).on_click(move |_, _, _| {
                                    crate::platform::reveal_path(&path);
                                }))
                            })
                            .child(icon_btn(SharedString::from(format!("sftp-tr-x-{id}")), "x", &t).on_click(cx.listener(move |this, _, _, cx| this.cancel_transfer(id, cx)))),
                    )
                    .when(running, |d| {
                        d.child(div().h(px(3.0)).w_full().bg(t.pill_secondary).child(div().h_full().w(gpui::relative(shown)).bg(t.blue)))
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .absolute()
            .right(px(18.0))
            .bottom(px(18.0 + lift))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(8.0))
            .children(cards)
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
        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
            if ev.click_count() == 1 {
                this.sftp_list(path.clone(), cx);
            }
        }))
        .child(label)
        .into_any_element()
}

/// An absolute, normalised remote path from what was typed: `~` is the home folder, a relative
/// path is taken from `cwd`, and `.` / `..` are resolved.
pub fn resolve_path(typed: &str, cwd: &str, home: &str) -> String {
    let typed = typed.trim();
    let full = if typed.is_empty() {
        cwd.to_string()
    } else if typed == "~" {
        home.to_string()
    } else if let Some(rest) = typed.strip_prefix("~/") {
        join(home, rest)
    } else if typed.starts_with('/') {
        typed.to_string()
    } else {
        join(cwd, typed)
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in full.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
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

#[cfg(test)]
mod tests {
    use super::resolve_path;

    #[test]
    fn typed_paths() {
        let (cwd, home) = ("/home/deploy/app", "/home/deploy");
        assert_eq!(resolve_path("/etc/nginx/", cwd, home), "/etc/nginx");
        assert_eq!(resolve_path("~", cwd, home), "/home/deploy");
        assert_eq!(resolve_path("~/logs", cwd, home), "/home/deploy/logs");
        assert_eq!(resolve_path("../backups/./x", cwd, home), "/home/deploy/backups/x");
        assert_eq!(resolve_path("src", cwd, home), "/home/deploy/app/src");
        assert_eq!(resolve_path("/../..", cwd, home), "/");
        assert_eq!(resolve_path("  ", cwd, home), "/home/deploy/app");
    }
}
