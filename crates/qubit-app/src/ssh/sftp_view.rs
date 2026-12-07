//! Files opened from the SFTP browser: a pane split off to the right with a tab per file. Text
//! opens in the code editor (⌘S writes it back), images show as images, anything else offers a
//! download. Archives extract into a folder beside them instead.

use super::SshWorkspace;
use super::modal::Modal;
use super::sftp::{join, parent};
use super::terminal::{TAB_GAP, TAB_H, obsidian_icon, obsidian_pill, raised, tab_well, tab_width};
use super::widgets::{bytes, empty_state};
use crate::views::ka::code_editor::{CodeEditor, CodeEditorEvent};
use gpui::{
    AnyElement, App, Hsla, Context, Entity, FontWeight, ImageFormat, MouseButton, MouseDownEvent,
    MouseMoveEvent, ObjectFit, SharedString, Subscription, Window, div, img, prelude::*,
};
use qubit_model::RemoteEntry;
use qubit_ui::{FONT_MONO, FONT_SANS, QubitTheme, Spring, alpha, qubit_icon, spring, spring_from, spx as px};
use std::sync::Arc;

/// Text past this size isn't opened (offered as a download instead).
const TEXT_LIMIT: u64 = 2 * 1024 * 1024;
const IMAGE_LIMIT: u64 = 25 * 1024 * 1024;
pub const SPLIT_MIN: f32 = 340.0;
/// Narrowest a file tab gets before the strip scrolls.
const TAB_MIN: f32 = 108.0;

pub enum FileBody {
    Loading,
    Text {
        editor: Entity<CodeEditor>,
        /// Editor version last written to the server.
        saved: u64,
        saving: bool,
        crlf: bool,
    },
    Image(Arc<gpui::Image>),
    Binary,
    TooLarge,
    Failed(String),
}

/// A closed tab shrinking away where it sat.
pub struct ClosingTab {
    pub id: u64,
    pub name: String,
    pub x: f32,
    pub w: f32,
}

pub struct OpenFile {
    pub id: u64,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub body: FileBody,
    _sub: Option<Subscription>,
}

impl OpenFile {
    pub fn dirty(&self, cx: &App) -> bool {
        matches!(&self.body, FileBody::Text { editor, saved, .. } if editor.read(cx).version != *saved)
    }
}

fn ext(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn image_format(name: &str) -> Option<ImageFormat> {
    Some(match ext(name).as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        _ => return None,
    })
}

/// A file's tab icon: its file-icons glyph (in Atom's colour for a dark theme, since the pane is
/// always dark) on the tab's grey squircle, with the unsaved dot on its corner.
fn file_tab_icon(name: &str, path: &str, dot: Option<Hsla>, t: &QubitTheme) -> gpui::Div {
    let dark = QubitTheme { mode: qubit_ui::Mode::Dark, ..*t };
    let glyph = qubit_ui::file_icons::file_glyph(name, path, false, 14.0, t.obsidian_ink, &dark)
        .map(IntoElement::into_any_element)
        .unwrap_or_else(|| qubit_icon("file-text", 12.0, t.obsidian_ink).into_any_element());
    div()
        .relative()
        .flex_shrink_0()
        .child(
            div()
                .size(px(20.0))
                .rounded(px(6.0))
                .bg(alpha(t.obsidian_ink, 0.13))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph),
        )
        .when_some(dot, |d, c| {
            d.child(
                div()
                    .absolute()
                    .right(px(-2.5))
                    .bottom(px(-2.5))
                    .size(px(9.0))
                    .rounded(px(999.0))
                    .border_2()
                    .border_color(qubit_ui::hex(0x1b1b1e))
                    .bg(c),
            )
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Archive {
    Zip,
    Tar,
    /// A single gzipped file.
    Gz,
}

/// The kind of archive `name` is, and its name without the archive suffix.
pub fn archive_of(name: &str) -> Option<(Archive, String)> {
    use Archive::*;
    let lower = name.to_ascii_lowercase();
    const KINDS: &[(&str, Archive)] = &[
        (".tar.gz", Tar),
        (".tgz", Tar),
        (".tar.bz2", Tar),
        (".tbz2", Tar),
        (".tbz", Tar),
        (".tar.xz", Tar),
        (".txz", Tar),
        (".tar.zst", Tar),
        (".tzst", Tar),
        (".tar", Tar),
        (".zip", Zip),
        (".gz", Gz),
    ];
    KINDS
        .iter()
        .find(|(suffix, _)| lower.ends_with(suffix) && lower.len() > suffix.len())
        .map(|(suffix, kind)| (*kind, name[..name.len() - suffix.len()].to_string()))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// One `sh -c` command that extracts `archive` into `dest` (a folder, or the output file for
/// a lone `.gz`), leaving the archive in place. Wrapped in `sh` so it runs the same whatever the
/// login shell is.
pub fn extract_command(kind: Archive, archive: &str, dest: &str) -> String {
    let (a, d) = (sh_quote(archive), sh_quote(dest));
    let script = match kind {
        Archive::Zip => format!(
            "mkdir -p {d} && {{ unzip -q -o {a} -d {d} 2>/dev/null || python3 -m zipfile -e {a} {d} 2>/dev/null || bsdtar -xf {a} -C {d}; }} || {{ rmdir {d} 2>/dev/null; echo 'No unzip, python3 or bsdtar on the server' >&2; exit 1; }}"
        ),
        Archive::Tar => format!("mkdir -p {d} && tar -xf {a} -C {d} || {{ rmdir {d} 2>/dev/null; exit 1; }}"),
        Archive::Gz => format!("gzip -dc {a} > {d} || {{ rm -f {d}; exit 1; }}"),
    };
    format!("sh -c {}", sh_quote(&script))
}

/// `name`, or `name 2`, `name 3`… whichever isn't taken in the folder.
fn free_name(name: &str, taken: &[RemoteEntry]) -> String {
    let used = |n: &str| taken.iter().any(|e| e.name == n);
    if !used(name) {
        return name.to_string();
    }
    (2..).map(|i| format!("{name} {i}")).find(|n| !used(n)).unwrap_or_else(|| name.to_string())
}

/// Contents shown for files in the demo listing.
fn demo_text(name: &str) -> &'static str {
    match name {
        "docker-compose.yml" => {
            "services:\n  api:\n    image: ghcr.io/acme/api:2026.12.03\n    restart: unless-stopped\n    env_file: .env\n    ports:\n      - \"127.0.0.1:8080:8080\"\n    depends_on:\n      - postgres\n      - redis\n    healthcheck:\n      test: [\"CMD\", \"curl\", \"-f\", \"http://localhost:8080/healthz\"]\n      interval: 10s\n      retries: 5\n\n  worker:\n    image: ghcr.io/acme/api:2026.12.03\n    command: [\"worker\", \"--queues\", \"default,mail\"]\n    env_file: .env\n    depends_on:\n      - redis\n\n  postgres:\n    image: postgres:17\n    volumes:\n      - pgdata:/var/lib/postgresql/data\n    environment:\n      POSTGRES_DB: acme\n      POSTGRES_USER: acme\n\n  redis:\n    image: redis:7-alpine\n\nvolumes:\n  pgdata:\n"
        }
        "nginx.conf" => {
            "user www-data;\nworker_processes auto;\n\nevents {\n\tworker_connections 1024;\n}\n\nhttp {\n\tsendfile on;\n\tkeepalive_timeout 65;\n\tgzip on;\n\n\t# API behind the compose stack\n\tupstream api {\n\t\tserver 127.0.0.1:8080;\n\t}\n\n\tserver {\n\t\tlisten 443 ssl http2;\n\t\tserver_name api.example.com;\n\n\t\tssl_certificate     /etc/letsencrypt/live/api.example.com/fullchain.pem;\n\t\tssl_certificate_key /etc/letsencrypt/live/api.example.com/privkey.pem;\n\n\t\tlocation / {\n\t\t\tproxy_pass http://api;\n\t\t\tproxy_set_header Host $host;\n\t\t\tproxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n\t\t}\n\t}\n}\n"
        }
        "deploy.sh" => {
            "#!/usr/bin/env bash\nset -euo pipefail\n\n# Pull the new image and restart the stack without downtime.\ncd /home/deploy\nTAG=\"${1:?usage: deploy.sh <tag>}\"\n\nsed -i \"s|acme/api:.*|acme/api:${TAG}|\" docker-compose.yml\ndocker compose pull api worker\ndocker compose up -d --no-deps api worker\ndocker image prune -f\n\necho \"deployed ${TAG}\"\n"
        }
        ".env" => "DATABASE_URL=postgres://acme@postgres/acme\nREDIS_URL=redis://redis:6379\nLOG_LEVEL=info\nMAIL_FROM=noreply@example.com\n",
        _ => "",
    }
}

impl SshWorkspace {
    /// Open a file of the current folder in the split pane, or bring its tab forward.
    pub(crate) fn sftp_open_file(&mut self, e: &RemoteEntry, cx: &mut Context<Self>) {
        let Some(cwd) = self.sftp.as_ref().map(|st| st.cwd.clone()) else { return };
        self.sftp_open_path(join(&cwd, &e.name), e, cx);
    }

    /// Bring the next (`delta` 1) or previous (-1) file tab forward. False when no files are open.
    pub(crate) fn sftp_cycle_file(&mut self, delta: i32, cx: &mut Context<Self>) -> bool {
        let Some(st) = self.sftp.as_mut() else { return false };
        if st.files.is_empty() || st.collapsing {
            return false;
        }
        let n = st.files.len() as i32;
        st.active = (st.active as i32 + delta).rem_euclid(n) as usize;
        cx.notify();
        true
    }

    /// Open the file at `path` (described by `e`) in the split pane, or bring its tab forward.
    pub(crate) fn sftp_open_path(&mut self, path: String, e: &RemoteEntry, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_mut() else { return };
        // Opened again while the pane was closing: it stays open with just this file.
        if st.collapsing {
            st.collapsing = false;
            st.files.clear();
            st.closing_tabs.clear();
            st.active = 0;
        }
        if let Some(ix) = st.files.iter().position(|f| f.path == path) {
            st.active = ix;
            cx.notify();
            return;
        }
        st.next_file += 1;
        let id = st.next_file;
        st.files.push(OpenFile { id, path: path.clone(), name: e.name.clone(), size: e.size, body: FileBody::Loading, _sub: None });
        st.active = st.files.len() - 1;
        cx.notify();
        if st.fake {
            let text = demo_text(&e.name).as_bytes().to_vec();
            let n = text.len() as u64;
            self.sftp_file_loaded(id, Ok((text, n)), cx);
            return;
        }
        let Some(session) = st.session.clone() else {
            self.sftp_file_loaded(id, Err(anyhow::anyhow!("SFTP isn't connected")), cx);
            return;
        };
        let limit = if image_format(&e.name).is_some() { IMAGE_LIMIT } else { TEXT_LIMIT };
        self.spawn_tokio(cx, async move { session.read_file(&path, limit).await }, move |s, res, cx| s.sftp_file_loaded(id, res, cx));
    }

    fn sftp_file_loaded(&mut self, id: u64, res: anyhow::Result<(Vec<u8>, u64)>, cx: &mut Context<Self>) {
        let Some(name) = self.sftp.as_ref().and_then(|st| st.files.iter().find(|f| f.id == id)).map(|f| f.name.clone()) else {
            return;
        };
        let mut size = None;
        let mut sub = None;
        let body = match res {
            Err(e) => FileBody::Failed(format!("{e:#}")),
            Ok((data, total)) => {
                size = Some(total);
                let partial = (data.len() as u64) < total;
                if let Some(fmt) = image_format(&name) {
                    if partial { FileBody::TooLarge } else { FileBody::Image(Arc::new(gpui::Image::from_bytes(fmt, data))) }
                } else if partial {
                    FileBody::TooLarge
                } else if data.contains(&0) {
                    FileBody::Binary
                } else {
                    match String::from_utf8(data) {
                        Err(_) => FileBody::Binary,
                        Ok(text) => {
                            let crlf = text.contains("\r\n");
                            let yaml = matches!(ext(&name).as_str(), "yml" | "yaml");
                            let editor = cx.new(|cx| {
                                let mut ed = CodeEditor::new(cx);
                                ed.yaml = yaml;
                                ed.set_text(&text, cx);
                                ed
                            });
                            let saved = editor.read(cx).version;
                            sub = Some(cx.subscribe(&editor, move |this, _, ev: &CodeEditorEvent, cx| match ev {
                                CodeEditorEvent::Save => this.sftp_save_file(id, cx),
                                CodeEditorEvent::Changed => cx.notify(),
                                CodeEditorEvent::Escape => {}
                            }));
                            FileBody::Text { editor, saved, saving: false, crlf }
                        }
                    }
                }
            }
        };
        if let Some(f) = self.sftp.as_mut().and_then(|st| st.files.iter_mut().find(|f| f.id == id)) {
            f.body = body;
            f._sub = sub;
            if let Some(n) = size {
                f.size = n;
            }
        }
        cx.notify();
    }

    /// Write a text tab back to the server.
    pub(crate) fn sftp_save_file(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_mut() else { return };
        let (fake, session, cwd) = (st.fake, st.session.clone(), st.cwd.clone());
        let Some(f) = st.files.iter_mut().find(|f| f.id == id) else { return };
        let path = f.path.clone();
        let FileBody::Text { editor, saved, saving, crlf } = &mut f.body else { return };
        if *saving {
            return;
        }
        let (mut text, version) = {
            let ed = editor.read(cx);
            (ed.text(), ed.version)
        };
        if *crlf {
            text = text.replace('\n', "\r\n");
        }
        if fake {
            *saved = version;
            cx.notify();
            return;
        }
        let Some(session) = session else {
            self.toast("Save failed: SFTP isn't connected".into(), cx);
            return;
        };
        *saving = true;
        cx.notify();
        let p = path.clone();
        self.spawn_tokio(cx, async move { session.write_file(&p, text.into_bytes()).await }, move |s, res, cx| {
            if let Some(OpenFile { body: FileBody::Text { saved, saving, .. }, .. }) =
                s.sftp.as_mut().and_then(|st| st.files.iter_mut().find(|f| f.id == id))
            {
                *saving = false;
                if res.is_ok() {
                    *saved = version;
                }
            }
            match res {
                Ok(()) if parent(&path) == cwd => s.sftp_refresh(cx),
                Ok(()) => {}
                Err(e) => s.toast(format!("Saving {} failed: {e:#}", path.rsplit('/').next().unwrap_or(&path)), cx),
            }
            cx.notify();
        });
    }

    /// ⌘W: close the file tab in front (asking first when it has unsaved changes).
    pub(crate) fn sftp_close_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.sftp.as_ref().filter(|st| !st.collapsing).and_then(|st| st.files.get(st.active)).map(|f| f.id) else {
            return;
        };
        self.sftp_close_file(id, window, cx);
    }

    /// Close a tab, asking first when it has unsaved changes.
    pub(crate) fn sftp_close_file(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.sftp.as_ref().and_then(|st| st.files.iter().find(|f| f.id == id)) else { return };
        if f.dirty(cx) {
            let name = f.name.clone();
            self.open_modal(Modal::SftpDiscard { id, name }, window, cx);
        } else {
            self.sftp_drop_file(id, cx);
        }
    }

    pub(crate) fn sftp_drop_file(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(st) = self.sftp.as_mut() else { return };
        let Some(ix) = st.files.iter().position(|f| f.id == id) else { return };
        if st.files.len() == 1 {
            // The last one: the pane slides shut around it, then lets it go.
            st.collapsing = true;
            cx.notify();
            return;
        }
        if let Some(&(_, x, w)) = st.tab_slots.iter().find(|s| s.0 == id) {
            st.closing_tabs.push(ClosingTab { id, name: st.files[ix].name.clone(), x, w });
        }
        st.files.remove(ix);
        if ix < st.active {
            st.active -= 1;
        }
        st.active = st.active.min(st.files.len().saturating_sub(1));
        cx.notify();
    }

    /// Extract an archive of the current folder into a folder named after it.
    pub(crate) fn sftp_extract(&mut self, e: &RemoteEntry, cx: &mut Context<Self>) {
        let Some((kind, stem)) = archive_of(&e.name) else { return };
        let Some(st) = self.sftp.as_mut() else { return };
        let out = free_name(&stem, &st.entries);
        let (archive, dest) = (join(&st.cwd, &e.name), join(&st.cwd, &out));
        if st.fake {
            st.entries.insert(0, RemoteEntry { name: out.clone(), is_dir: kind != Archive::Gz, is_symlink: false, size: 0, modified: Some(chrono::Utc::now()), permissions: "drwxr-xr-x".into() });
            st.selected = std::collections::HashSet::from([out.clone()]);
            self.toast(format!("Extracted to {out}"), cx);
            return;
        }
        let Some(session) = st.session.clone() else {
            self.toast("Extract failed: SFTP isn't connected".into(), cx);
            return;
        };
        self.toast(format!("Extracting {}…", e.name), cx);
        let cmd = extract_command(kind, &archive, &dest);
        self.spawn_tokio(cx, async move { session.run(&cmd).await }, move |s, res, cx| {
            match res {
                Ok((Some(0), _, _)) => {
                    if let Some(st) = s.sftp.as_mut() {
                        st.selected = std::collections::HashSet::from([out.clone()]);
                    }
                    s.toast(format!("Extracted to {out}"), cx);
                }
                Ok((_, _, err)) => {
                    let why = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it exited with an error").trim().to_string();
                    s.toast(format!("Extract failed: {why}"), cx);
                }
                Err(e) => s.toast(format!("Extract failed: {e:#}"), cx),
            }
            s.sftp_refresh(cx);
        });
    }

    // -----------------------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------------------

    /// The listing card and the file pane side by side, with a handle between them to resize.
    pub(crate) fn sftp_split(&mut self, list: AnyElement, p: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let Some(st) = self.sftp.as_ref() else { return list };
        let max = (f32::from(window.viewport_size().width) - 560.0).max(SPLIT_MIN);
        let w = st.split_w.clamp(SPLIT_MIN, max);
        let dragging = st.split_drag.is_some();
        let card = || div().rounded(px(11.0)).bg(t.card).flex().flex_col().overflow_hidden();
        let grip = if dragging { alpha(t.ink, 0.35) } else { gpui::transparent_black() };
        div()
            .id("sftp-split")
            .size_full()
            .flex()
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let Some(st) = this.sftp.as_mut() else { return };
                let Some((x0, w0)) = st.split_drag else { return };
                if !ev.dragging() {
                    st.split_drag = None;
                    cx.notify();
                    return;
                }
                st.split_w = (w0 - (f32::from(ev.position.x) - x0)).clamp(SPLIT_MIN, max);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(st) = this.sftp.as_mut().filter(|st| st.split_drag.is_some()) {
                    st.split_drag = None;
                    cx.notify();
                }
            }))
            .child(card().flex_1().min_w_0().child(list))
            .child(
                div()
                    .id("sftp-split-handle")
                    .group("sftp-split-handle")
                    .w(px(10.0 * p))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_col_resize()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        if let Some(st) = this.sftp.as_mut() {
                            st.split_drag = Some((f32::from(ev.position.x), w));
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(36.0))
                            .rounded(px(999.0))
                            .bg(grip)
                            .group_hover("sftp-split-handle", |s| s.bg(alpha(t.ink, 0.25))),
                    ),
            )
            // Sliding open or shut: the pane's width eases while its content keeps its own, so
            // nothing reflows mid-animation.
            .child(
                qubit_ui::qubit_obsidian_pane(&t)
                    .rounded(px(11.0))
                    .w(px(w * p))
                    .flex_shrink_0()
                    .opacity(p.min(1.0))
                    // Pinned to the right edge, so it slides out like a drawer.
                    .flex()
                    .justify_end()
                    .child(div().w(px(w)).h_full().flex_shrink_0().child(self.sftp_viewer(w, window, cx))),
            )
            .into_any_element()
    }

    /// The file pane, dressed like the terminal: tabs in an inset strip with one raised pill
    /// springing to the active tab, the file's actions as pills on the right.
    fn sftp_viewer(&mut self, pane_w: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        // The pane is always dark, so empty states take the obsidian inks.
        let ot = QubitTheme { ink: t.obsidian_ink, ink_soft: t.obsidian_ink, muted: t.obsidian_muted, ..t };
        let zoom = window.rem_size() / gpui::px(16.0);
        let Some(st) = self.sftp.as_ref() else { return div().into_any_element() };
        let active = st.active.min(st.files.len().saturating_sub(1));
        let dirty_now = st.files.get(active).is_some_and(|f| f.dirty(cx) || matches!(f.body, FileBody::Text { saving: true, .. }));
        // Tabs share the strip like the terminal's, narrowing to fit the pane before it scrolls.
        let room = pane_w - 26.0 - 30.0 - if dirty_now { 70.0 } else { 0.0 };
        let n = st.files.len().max(1) as f32;
        let fit = ((room - TAB_GAP * (n - 1.0)) / n).max(TAB_MIN);

        let mut slot_x = 0.0;
        let mut active_slot = None;
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(st.files.len());
        let mut slots = Vec::with_capacity(st.files.len());
        // Closed tabs shrink away in place while the rest slide over.
        let mut gone = Vec::new();
        for c in &st.closing_tabs {
            let p = spring_from(("sftp-tab-close", c.id as usize), 1.0, 0.0, Spring::SNAPPY, window).max(0.0);
            if p <= 0.02 {
                gone.push(c.id);
            }
            tabs.push(
                div()
                    .absolute()
                    .top_0()
                    .left(px(c.x))
                    .w(px(c.w * p))
                    .h(px(TAB_H))
                    .overflow_hidden()
                    .opacity(p.min(1.0))
                    .child(
                        div()
                            .w(px(c.w))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(5.0))
                            .child(file_tab_icon(&c.name, &c.name, None, &t))
                            .child(div().flex_1().min_w_0().truncate().font_family(FONT_SANS).text_size(px(12.0)).text_color(t.obsidian_muted).child(c.name.clone())),
                    )
                    .into_any_element(),
            );
        }
        for (ix, f) in st.files.iter().enumerate() {
            let on = ix == active;
            let id = f.id;
            let w = tab_width(&f.name).min(fit);
            let x = spring_from(("sftp-tab-x", id as usize), slot_x, slot_x, Spring::BOUNCY, window);
            slots.push((id, x, w));
            slot_x += w + TAB_GAP;
            if on {
                active_slot = Some((x, w));
            }
            let open = spring_from(("sftp-tab-open", id as usize), 0.0, 1.0, Spring::BOUNCY, window).max(0.0);
            let dirty = f.dirty(cx).then_some(t.accent);
            tabs.push(
                div()
                    .id(SharedString::from(format!("sftp-tab-{id}")))
                    .absolute()
                    .top_0()
                    .left(px(x))
                    .w(px(w * open))
                    .h(px(TAB_H))
                    .overflow_hidden()
                    .opacity(open.min(1.0))
                    .rounded(px(999.0))
                    .when(!on, |d| d.hover(|s| s.bg(alpha(t.obsidian_ink, 0.06))))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        if let Some(st) = this.sftp.as_mut() {
                            st.active = ix;
                        }
                        cx.notify();
                    }))
                    .on_mouse_up(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.sftp_close_file(id, window, cx)))
                    .child(
                        div()
                            .w(px(w))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(5.0))
                            .child(file_tab_icon(&f.name, &f.path, dirty, &t))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.0))
                                    .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                    .text_color(if on { t.obsidian_ink } else { t.obsidian_muted })
                                    .child(f.name.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("sftp-tab-x-{id}")))
                                    .size(px(20.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .hover(|s| s.bg(alpha(t.obsidian_ink, 0.14)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.sftp_close_file(id, window, cx);
                                    }))
                                    .child(qubit_icon("x", 11.0, t.obsidian_muted)),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if let Some(st) = self.sftp.as_mut() {
            st.tab_slots = slots;
            st.closing_tabs.retain(|c| !gone.contains(&c.id));
        }
        let Some(st) = self.sftp.as_ref() else { return div().into_any_element() };
        let strip_w = spring("sftp-tab-strip-w", (slot_x - TAB_GAP).max(0.0), Spring::BOUNCY, window);
        let indicator = active_slot.map(|(x, w)| {
            let ix = spring("sftp-tab-ind-x", x, Spring::BOUNCY, window);
            let iw = spring("sftp-tab-ind-w", w, Spring::BOUNCY, window);
            div().absolute().top_0().left(px(ix)).w(px(iw.max(0.0))).h(px(TAB_H)).rounded(px(999.0)).map(|d| raised(d, 1.0, zoom, &t))
        });

        let Some(f) = st.files.get(active) else { return div().into_any_element() };
        let id = f.id;
        let dirty = f.dirty(cx);
        let saving = matches!(f.body, FileBody::Text { saving: true, .. });
        let entry = RemoteEntry { name: f.name.clone(), is_dir: false, is_symlink: false, size: f.size, modified: None, permissions: String::new() };
        let download = {
            let path = f.path.clone();
            move |this: &mut Self, cx: &mut Context<Self>| this.sftp_download_path(path.clone(), entry.clone(), cx)
        };

        let well = tab_well(&t)
            .child(
                div()
                    .id("sftp-tab-strip")
                    .flex_1()
                    .min_w_0()
                    .h(px(TAB_H))
                    .overflow_x_scroll()
                    .child(div().relative().h(px(TAB_H)).w(px(strip_w)).children(indicator).children(tabs)),
            )
            .child(obsidian_icon("sftp-file-dl", "download", &t).on_click(cx.listener({
                let download = download.clone();
                move |this, _, _, cx| download(this, cx)
            })))
            .when(dirty || saving, |d| {
                d.child(
                    div()
                        .id("sftp-file-save")
                        .flex_shrink_0()
                        .h(px(26.0))
                        .px(px(12.0))
                        .rounded(px(999.0))
                        .flex()
                        .items_center()
                        .bg(t.obsidian_ink)
                        .when(!saving, |d| d.cursor_pointer().hover(|s| s.bg(alpha(t.obsidian_ink, 0.86))))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.obsidian)
                        .child(if saving { "Saving…" } else { "Save" })
                        .on_click(cx.listener(move |this, _, _, cx| this.sftp_save_file(id, cx))),
                )
            });

        let path_line = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(30.0))
            .flex_shrink_0()
            .px(px(16.0))
            .font_family(FONT_MONO)
            .text_size(px(11.0))
            .text_color(t.obsidian_muted)
            .child(div().flex_1().min_w_0().truncate().child(f.path.clone()))
            .child(div().flex_shrink_0().font_family(FONT_SANS).child(bytes(f.size)));

        let dl_pill = || {
            obsidian_pill("sftp-file-dl-big", "download", "Download", &t)
                .on_click(cx.listener({
                    let download = download.clone();
                    move |this, _, _, cx| download(this, cx)
                }))
                .into_any_element()
        };
        let content: AnyElement = match &f.body {
            FileBody::Loading => div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(qubit_ui::skeleton(window, cx).child(qubit_ui::skeleton_lines(28, true, qubit_ui::obsidian_bone_color(&t))))
                .into_any_element(),
            FileBody::Text { editor, .. } => div().flex_1().min_h_0().child(editor.clone()).into_any_element(),
            FileBody::Image(image) => div()
                .flex_1()
                .min_h_0()
                .p(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .child(img(image.clone()).size_full().object_fit(ObjectFit::ScaleDown))
                .into_any_element(),
            FileBody::Binary => empty_state("file", "No preview", Some(bytes(f.size).into()), Some(dl_pill()), &ot).into_any_element(),
            FileBody::TooLarge => empty_state("file", "Too large to preview", Some(bytes(f.size).into()), Some(dl_pill()), &ot).into_any_element(),
            FileBody::Failed(e) => empty_state("alert-triangle", "Can't open", Some(e.clone().into()), None, &ot).into_any_element(),
        };

        div().size_full().flex().flex_col().child(well).child(path_line).child(content).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_are_recognised() {
        assert_eq!(archive_of("release-2026.12.03.tar.gz"), Some((Archive::Tar, "release-2026.12.03".into())));
        assert_eq!(archive_of("site.ZIP"), Some((Archive::Zip, "site".into())));
        assert_eq!(archive_of("dump.sql.gz"), Some((Archive::Gz, "dump.sql".into())));
        assert_eq!(archive_of("a.tgz"), Some((Archive::Tar, "a".into())));
        assert_eq!(archive_of(".zip"), None);
        assert_eq!(archive_of("notes.txt"), None);
    }

    #[test]
    #[cfg(unix)] // The command runs on the (Unix) host; this runs it with the local sh.
    fn extract_command_runs_with_awkward_paths() {
        let dir = crate::platform::temp_dir().join(format!("qubit-extract-{}", crate::platform::process_id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("it's here");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), "hi").unwrap();
        let archive = dir.join("it's here.tar.gz");
        let ok = std::process::Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&src).arg("a.txt").status().unwrap();
        assert!(ok.success());
        let dest = dir.join("out $HOME `x`");
        let cmd = extract_command(Archive::Tar, archive.to_str().unwrap(), dest.to_str().unwrap());
        let st = std::process::Command::new("sh").arg("-c").arg(&cmd).status().unwrap();
        assert!(st.success(), "{cmd}");
        assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "hi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn free_names() {
        let e = |n: &str| RemoteEntry { name: n.into(), is_dir: true, is_symlink: false, size: 0, modified: None, permissions: String::new() };
        assert_eq!(free_name("app", &[e("logs")]), "app");
        assert_eq!(free_name("app", &[e("app"), e("app 2")]), "app 3");
    }
}
