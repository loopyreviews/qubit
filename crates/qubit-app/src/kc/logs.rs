//! The Logs tab: one container, every container ("All containers", lines prefixed), or every pod
//! behind a workload merged by time with a colour per pod. Since/tail presets, wrap, timestamps,
//! previous container, follow, clear, copy all/visible, save to a file, and a filter that either
//! hides non-matching lines or highlights matches, as plain text or a regex.
//!
//! The buffer holds up to `MAX_LINES` lines and the view is a virtualised `gpui::list`, so only
//! the visible lines are laid out; filtering is incremental as lines arrive.

use super::KcMenu;
use crate::ssh::widgets::{menu_option, menu_panel};
use crate::views::inspector::obsidian_bar_icon_btn;
use crate::workspace::{Workspace, deployment_group_for, tokio_rt};
use chrono::{Local, Utc};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, HighlightStyle, ListAlignment, ListOffset,
    Focusable, ListState, SharedString, Window, anchored, deferred, div, list, prelude::*,
};
use qubit_kube::logs::{ContainerSel, LogEvent, LogLine, LogOptions, LogScope, kind_has_logs};
use qubit_kube::{ResourceKind, ResourceRow};
use qubit_ui::{
    FONT_MONO, FONT_SANS, QubitTheme, Transition, alpha, qubit_icon, qubit_obsidian_pane,
    qubit_spinner, selectable_line, spx as px, tween, tween_from,
};
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A character's width in the log's 11.5px monospace font.
const CHAR_W: f32 = 6.9;
/// The container column's widest; longer names end in an ellipsis.
const CTR_MAX_CHARS: usize = 10;

/// Lines kept in memory; older lines are dropped from the front.
pub const MAX_LINES: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    All,
    M1,
    M5,
    M15,
    H1,
    H6,
}

impl Since {
    pub const ALL: [Since; 6] = [Since::M1, Since::M5, Since::M15, Since::H1, Since::H6, Since::All];
    pub fn secs(self) -> Option<i64> {
        match self {
            Self::All => None,
            Self::M1 => Some(60),
            Self::M5 => Some(300),
            Self::M15 => Some(900),
            Self::H1 => Some(3600),
            Self::H6 => Some(21600),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::M1 => "1m",
            Self::M5 => "5m",
            Self::M15 => "15m",
            Self::H1 => "1h",
            Self::H6 => "6h",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    L100,
    L500,
    L1k,
    L5k,
    All,
}

impl Tail {
    pub const ALL: [Tail; 5] = [Tail::L100, Tail::L500, Tail::L1k, Tail::L5k, Tail::All];
    pub fn lines(self) -> Option<i64> {
        match self {
            Self::L100 => Some(100),
            Self::L500 => Some(500),
            Self::L1k => Some(1000),
            Self::L5k => Some(5000),
            Self::All => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::L100 => "100",
            Self::L500 => "500",
            Self::L1k => "1k",
            Self::L5k => "5k",
            Self::All => "All",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PodSource {
    pub name: String,
    pub short: String,
    pub color: usize,
    pub active: usize,
    pub gone: bool,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FilterSig {
    query: String,
    regex: bool,
    only: bool,
    hidden: Vec<String>,
}

enum Matcher {
    None,
    Plain(String),
    Regex(regex::Regex),
    Invalid,
}

impl Matcher {
    fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        match self {
            Matcher::None | Matcher::Invalid => Vec::new(),
            Matcher::Plain(q) => {
                let hay = text.to_ascii_lowercase();
                let mut out = Vec::new();
                let mut from = 0;
                while let Some(pos) = hay[from..].find(q.as_str()) {
                    let s = from + pos;
                    out.push(s..s + q.len());
                    from = s + q.len().max(1);
                    if from >= hay.len() {
                        break;
                    }
                }
                out
            }
            Matcher::Regex(re) => re.find_iter(text).filter(|m| !m.is_empty()).map(|m| m.range()).collect(),
        }
    }

    fn is_match(&self, text: &str) -> bool {
        match self {
            Matcher::None | Matcher::Invalid => true,
            Matcher::Plain(q) => text.to_ascii_lowercase().contains(q.as_str()),
            Matcher::Regex(re) => re.is_match(text),
        }
    }

    fn active(&self) -> bool {
        matches!(self, Matcher::Plain(_) | Matcher::Regex(_))
    }
}

pub struct LogView {
    pub uid: Option<String>,
    pub kind: ResourceKind,
    pub name: String,
    pub lines: VecDeque<LogLine>,
    /// Lines dropped from the front so far (absolute index = dropped + position).
    pub dropped: u64,
    /// Absolute indices of visible lines.
    pub filtered: VecDeque<u64>,
    filtered_upto: u64,
    sig: Option<FilterSig>,
    matcher: Matcher,
    pub match_count: usize,
    pub list: ListState,
    pub all_containers: bool,
    pub since: Since,
    pub tail: Tail,
    pub wrap: bool,
    /// How far unwrapped lines are scrolled sideways (a trackpad's left and right swipe).
    pub h_scroll: f32,
    /// The longest line's length in characters, which bounds `h_scroll`.
    widest: usize,
    pub use_regex: bool,
    pub only_matching: bool,
    pub pods: Vec<PodSource>,
    containers_seen: HashSet<Arc<str>>,
    pub error: Option<String>,
    pub generation: u64,
    /// When the current stream opened. The tail arrives within moments; until then (or a few
    /// seconds of silence) the pane shows a skeleton rather than "Waiting for logs".
    pub opened_at: Option<Instant>,
}

impl LogView {
    pub fn new() -> Self {
        Self {
            uid: None,
            kind: ResourceKind::Pods,
            name: String::new(),
            lines: VecDeque::new(),
            dropped: 0,
            filtered: VecDeque::new(),
            filtered_upto: 0,
            sig: None,
            matcher: Matcher::None,
            match_count: 0,
            list: ListState::new(0, ListAlignment::Bottom, gpui::px(600.0)),
            all_containers: false,
            since: Since::All,
            tail: Tail::L500,
            wrap: false,
            h_scroll: 0.0,
            widest: 0,
            use_regex: false,
            only_matching: true,
            pods: Vec::new(),
            containers_seen: HashSet::new(),
            error: None,
            generation: 0,
            opened_at: None,
        }
    }

    fn reset_target(&mut self, row: &ResourceRow) {
        self.uid = Some(row.uid.clone());
        self.kind = row.kind;
        self.name = row.name.clone();
        self.all_containers = row.containers.len() > 1;
    }

    /// Drop every line but keep the stream running (k9s "clear").
    pub fn clear(&mut self) {
        self.dropped += self.lines.len() as u64;
        self.lines.clear();
        self.filtered.clear();
        self.filtered_upto = self.dropped;
        self.match_count = 0;
        self.widest = 0;
        self.h_scroll = 0.0;
        self.list.reset(0);
    }

    fn reset_sources(&mut self) {
        self.clear();
        self.pods.clear();
        self.containers_seen.clear();
        self.error = None;
    }

    /// The pod and container columns' widths, sized to the longest name.
    fn column_widths(&self) -> (f32, f32) {
        let pod = self.pods.iter().map(|p| p.short.chars().count()).max().unwrap_or(4).clamp(3, 22) as f32 * CHAR_W;
        // Capped short: one long sidecar name shouldn't push every line's message far right.
        let ctr = self.containers_seen.iter().map(|c| c.chars().count()).max().unwrap_or(3).clamp(3, CTR_MAX_CHARS) as f32 * CHAR_W;
        (pod, ctr)
    }

    /// How far lines can scroll sideways in a list `view_w` wide: until the longest line's end
    /// shows. Timestamps, pods and containers stay put, so only the message column scrolls.
    fn max_h_scroll(&self, view_w: f32, timestamps: bool) -> f32 {
        let (pod_w, ctr_w) = self.column_widths();
        let mut fixed = 24.0;
        if timestamps {
            fixed += 12.0 * CHAR_W + 8.0;
        }
        if self.multi_pod() {
            fixed += pod_w + 8.0;
        }
        if self.multi_container() {
            fixed += ctr_w + 8.0;
        }
        (self.widest as f32 * CHAR_W + 12.0 - (view_w - fixed)).max(0.0)
    }

    pub fn multi_pod(&self) -> bool {
        self.pods.len() > 1
    }

    pub fn multi_container(&self) -> bool {
        self.containers_seen.len() > 1
    }

    fn pod_mut(&mut self, pod: &str) -> &mut PodSource {
        if let Some(i) = self.pods.iter().position(|p| p.name == pod) {
            return &mut self.pods[i];
        }
        let color = self.pods.len();
        let short = short_pod_name(pod, &self.name, self.kind);
        self.pods.push(PodSource { name: pod.to_string(), short, color, active: 0, gone: false, hidden: false });
        self.pods.last_mut().unwrap()
    }

    fn line_visible(&self, l: &LogLine) -> bool {
        if !l.pod.is_empty() && self.pods.iter().any(|p| p.hidden && *p.name == *l.pod) {
            return false;
        }
        !self.only_matching || !self.matcher.active() || l.pod.is_empty() || self.matcher.is_match(&l.text)
    }

    /// Recompute the filter when the query, mode or hidden pods changed.
    pub fn sync_filter(&mut self, query: &str) {
        let sig = FilterSig {
            query: query.to_string(),
            regex: self.use_regex,
            only: self.only_matching,
            hidden: self.pods.iter().filter(|p| p.hidden).map(|p| p.name.clone()).collect(),
        };
        if self.sig.as_ref() == Some(&sig) {
            return;
        }
        let q = query.trim();
        self.matcher = if q.is_empty() {
            Matcher::None
        } else if self.use_regex {
            match regex::RegexBuilder::new(q).case_insensitive(true).size_limit(1 << 20).build() {
                Ok(re) => Matcher::Regex(re),
                Err(_) => Matcher::Invalid,
            }
        } else {
            Matcher::Plain(q.to_ascii_lowercase())
        };
        self.sig = Some(sig);
        self.filtered.clear();
        self.filtered_upto = self.dropped;
        self.match_count = 0;
        self.extend_filter(false);
        self.list.reset(self.filtered.len());
    }

    pub fn regex_invalid(&self) -> bool {
        matches!(self.matcher, Matcher::Invalid)
    }

    fn extend_filter(&mut self, splice: bool) {
        let start_len = self.filtered.len();
        let end = self.dropped + self.lines.len() as u64;
        let mut abs = self.filtered_upto.max(self.dropped);
        while abs < end {
            let l = &self.lines[(abs - self.dropped) as usize];
            if self.matcher.active() && !l.pod.is_empty() && self.matcher.is_match(&l.text) {
                self.match_count += 1;
            }
            if self.line_visible(l) {
                self.filtered.push_back(abs);
            }
            abs += 1;
        }
        self.filtered_upto = end;
        if splice {
            let added = self.filtered.len() - start_len;
            if added > 0 {
                self.list.splice(start_len..start_len, added);
            }
        }
    }

    /// Add lines, keeping the buffer ordered by timestamp across sources.
    pub fn ingest(&mut self, mut batch: Vec<LogLine>) {
        if batch.is_empty() {
            return;
        }
        let now = Utc::now();
        for l in &mut batch {
            if let Some(plain) = strip_ansi(&l.text) {
                l.text = plain;
            }
            if l.ts.is_none() {
                l.ts = Some(self.lines.back().and_then(|b| b.ts).unwrap_or(now));
            }
            self.containers_seen.insert(l.container.clone());
            self.widest = self.widest.max(l.text.chars().count());
        }
        self.containers_seen.remove("");
        batch.sort_by_key(|l| l.ts);
        let min_ts = batch[0].ts;
        let mut k = self.lines.len();
        while k > 0 && self.lines[k - 1].ts > min_ts {
            k -= 1;
        }
        let insert_abs = self.dropped + k as u64;
        if k == self.lines.len() {
            self.lines.extend(batch);
        } else {
            // Merge the tail that is newer than the batch's oldest line with the batch.
            let tail: Vec<LogLine> = self.lines.drain(k..).collect();
            let (mut a, mut b) = (tail.into_iter().peekable(), batch.into_iter().peekable());
            loop {
                let take_a = match (a.peek(), b.peek()) {
                    (Some(x), Some(y)) => x.ts <= y.ts,
                    (Some(_), None) => true,
                    (None, Some(_)) => false,
                    (None, None) => break,
                };
                let next = if take_a { a.next() } else { b.next() };
                self.lines.extend(next);
            }
        }
        if insert_abs < self.filtered_upto {
            let keep = self.filtered.partition_point(|&i| i < insert_abs);
            let removed = self.filtered.len() - keep;
            self.filtered.truncate(keep);
            if removed > 0 {
                self.list.splice(keep..keep + removed, 0);
            }
            self.filtered_upto = insert_abs;
            self.match_count = self.recount_matches_before(insert_abs);
        }
        if self.lines.len() > MAX_LINES {
            let n = self.lines.len() - MAX_LINES;
            self.lines.drain(..n);
            self.dropped += n as u64;
            let k2 = self.filtered.partition_point(|&i| i < self.dropped);
            if k2 > 0 {
                self.filtered.drain(..k2);
                self.list.splice(0..k2, 0);
            }
            self.match_count = self.recount_matches_before(self.filtered_upto.max(self.dropped));
        }
        self.extend_filter(true);
    }

    fn recount_matches_before(&self, upto: u64) -> usize {
        if !self.matcher.active() {
            return 0;
        }
        let end = (upto.saturating_sub(self.dropped) as usize).min(self.lines.len());
        self.lines.iter().take(end).filter(|l| !l.pod.is_empty() && self.matcher.is_match(&l.text)).count()
    }

    fn notice(&mut self, text: String) {
        self.ingest(vec![LogLine { pod: Arc::from(""), container: Arc::from(""), ts: Some(Utc::now()), text }]);
    }

    pub fn following(&self) -> bool {
        self.list.logical_scroll_top().item_ix >= self.list.item_count()
    }

    /// A line as plain text, prefixed the way it is shown.
    pub fn plain_line(&self, l: &LogLine, timestamps: bool) -> String {
        let mut s = String::new();
        if let (true, Some(ts)) = (timestamps, l.ts) {
            s.push_str(&ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            s.push(' ');
        }
        if self.multi_pod() && !l.pod.is_empty() {
            s.push_str(&l.pod);
            s.push(' ');
        }
        if self.multi_container() && !l.container.is_empty() {
            s.push('[');
            s.push_str(&l.container);
            s.push_str("] ");
        }
        s.push_str(&l.text);
        s
    }

    fn line_at(&self, ix: usize) -> Option<(u64, &LogLine)> {
        let abs = *self.filtered.get(ix)?;
        let rel = abs.checked_sub(self.dropped)? as usize;
        self.lines.get(rel).map(|l| (abs, l))
    }

    /// Indices (into `filtered`) currently on screen.
    pub fn visible_range(&self) -> Range<usize> {
        let count = self.list.item_count();
        if count == 0 {
            return 0..0;
        }
        let vp = self.list.viewport_bounds();
        let on_screen = |ix: usize| {
            self.list
                .bounds_for_item(ix)
                .is_some_and(|b| b.bottom() > vp.top() && b.top() < vp.bottom())
        };
        let top = self.list.logical_scroll_top().item_ix.min(count - 1);
        let (mut lo, mut hi) = if self.following() {
            let mut lo = count - 1;
            while lo > 0 && on_screen(lo - 1) {
                lo -= 1;
            }
            (lo, count)
        } else {
            let mut hi = top;
            while hi < count && on_screen(hi) {
                hi += 1;
            }
            (top, hi.max(top + 1))
        };
        lo = lo.min(count);
        hi = hi.min(count);
        lo..hi
    }
}

/// `chatter-6c7d8b9f4-x2k9p` under Deployment `chatter` → `x2k9p`; `db-0` → `db-0`.
pub fn short_pod_name(pod: &str, workload: &str, kind: ResourceKind) -> String {
    let rest = pod.strip_prefix(workload).and_then(|r| r.strip_prefix('-'));
    match (kind, rest) {
        (ResourceKind::Pods, _) => pod.to_string(),
        (ResourceKind::StatefulSets, Some(r)) => format!("{workload}-{r}"),
        (_, Some(r)) => r.rsplit('-').next().unwrap_or(r).to_string(),
        (_, None) => pod.rsplit('-').next().unwrap_or(pod).to_string(),
    }
}

fn pod_color(i: usize, t: &QubitTheme) -> gpui::Hsla {
    let palette = [t.sky, t.ok, t.amber, t.operator, t.accent, t.blue];
    palette[i % palette.len()]
}

impl Workspace {
    /// Start (or restart) the log stream for the selected resource with the current options.
    pub fn kc_start_logs(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_resource().cloned() else { return };
        if !kind_has_logs(row.kind) {
            return;
        }
        if self.kc.logs.uid.as_deref() != Some(row.uid.as_str()) {
            self.kc.logs.reset_target(&row);
        }
        self.kc.logs.reset_sources();
        self.kc.logs.generation = self.kc.logs.generation.wrapping_add(1);
        let g = self.kc.logs.generation;
        let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
        let one = self
            .active_container
            .clone()
            .filter(|c| row.containers.iter().any(|x| &x.name == c))
            .or_else(|| row.containers.first().map(|c| c.name.clone()));
        let containers = match (self.kc.logs.all_containers, one) {
            (true, _) | (false, None) => ContainerSel::All,
            (false, Some(c)) => ContainerSel::One(c),
        };
        let opts = LogOptions {
            tail_lines: self.kc.logs.tail.lines(),
            since_seconds: self.kc.logs.since.secs(),
            previous: self.log_previous,
            follow: !self.log_previous,
        };

        if self.is_demo_active() {
            let pods: Vec<ResourceRow> = if row.kind == ResourceKind::Pods {
                vec![row.clone()]
            } else {
                self.snapshot
                    .rows(ResourceKind::Pods)
                    .iter()
                    .filter(|p| p.namespace == row.namespace && (deployment_group_for(p).0 == row.name || p.name.starts_with(&format!("{}-", row.name))))
                    .cloned()
                    .collect()
            };
            let mut batch = Vec::new();
            for p in &pods {
                let names: Vec<String> = match &containers {
                    ContainerSel::All => p.containers.iter().map(|c| c.name.clone()).collect(),
                    ContainerSel::One(c) => vec![p.containers.iter().find(|x| &x.name == c).or(p.containers.first()).map(|c| c.name.clone()).unwrap_or_else(|| c.clone())],
                };
                self.kc.logs.pod_mut(&p.name).active = names.len();
                for c in names {
                    batch.extend(qubit_kube::logs::demo_lines(&p.name, &c));
                }
            }
            self.kc.logs.ingest(batch);
            self.log_streaming = false;
            self.log_task = None;
            cx.notify();
            return;
        }

        let scope = if row.kind == ResourceKind::Pods {
            LogScope::Pod { namespace: ns, pod: row.name.clone(), containers }
        } else {
            LogScope::Workload { kind: row.kind, namespace: ns, name: row.name.clone(), containers }
        };
        let ctx_name = self.active_context_name();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<LogEvent>();
        let tx_err = tx.clone();
        tokio_rt().spawn(async move {
            if let Err(e) = qubit_kube::logs::stream_logs(&ctx_name, scope, opts, tx).await {
                let _ = tx_err.send(LogEvent::Error(format!("{e:#}")));
            }
        });
        self.log_streaming = true;
        self.kc.logs.opened_at = Some(Instant::now());
        cx.notify();

        self.log_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                let mut events = Vec::new();
                let mut closed = false;
                while events.len() < 25_000 {
                    match rx.try_recv() {
                        Ok(ev) => events.push(ev),
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                            closed = true;
                            break;
                        }
                    }
                }
                if events.is_empty() && !closed {
                    continue;
                }
                let alive = this
                    .update(cx, |ws, cx| {
                        if ws.kc.logs.generation != g {
                            return false;
                        }
                        ws.kc_apply_log_events(events);
                        if closed {
                            ws.log_streaming = false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive || closed {
                    break;
                }
            }
        }));
    }

    fn kc_apply_log_events(&mut self, events: Vec<LogEvent>) {
        let lv = &mut self.kc.logs;
        let mut batch = Vec::new();
        for ev in events {
            match ev {
                LogEvent::Line(l) => {
                    if !l.pod.is_empty() && !lv.pods.iter().any(|p| *p.name == *l.pod) {
                        lv.pod_mut(&l.pod);
                    }
                    batch.push(l);
                }
                LogEvent::SourceStarted { pod, .. } => {
                    let p = lv.pod_mut(&pod);
                    p.active += 1;
                    p.gone = false;
                }
                LogEvent::SourceEnded { pod, .. } => {
                    let p = lv.pod_mut(&pod);
                    p.active = p.active.saturating_sub(1);
                }
                LogEvent::PodGone { pod } => {
                    lv.pod_mut(&pod).gone = true;
                    lv.ingest(std::mem::take(&mut batch));
                    lv.notice(format!("{pod} terminated"));
                }
                LogEvent::Notice(n) => {
                    lv.ingest(std::mem::take(&mut batch));
                    lv.notice(n);
                }
                LogEvent::Error(e) => lv.error = Some(e),
            }
        }
        lv.ingest(batch);
    }

    fn kc_copy_logs(&mut self, visible_only: bool, cx: &mut Context<Self>) {
        let lv = &self.kc.logs;
        let range = if visible_only { lv.visible_range() } else { 0..lv.filtered.len() };
        let n = range.len();
        let text = range
            .filter_map(|ix| lv.line_at(ix))
            .map(|(_, l)| lv.plain_line(l, self.log_timestamps))
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(format!("Copied {} lines", crate::workspace::format_count(n)), cx);
    }

    fn kc_save_logs(&mut self, cx: &mut Context<Self>) {
        let lv = &self.kc.logs;
        let text = (0..lv.filtered.len())
            .filter_map(|ix| lv.line_at(ix))
            .map(|(_, l)| lv.plain_line(l, self.log_timestamps))
            .collect::<Vec<_>>()
            .join("\n");
        let n = lv.filtered.len();
        let name = format!("{}-{}.log", lv.name, Local::now().format("%Y%m%d-%H%M%S"));
        let dir = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Downloads")).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let res = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { std::fs::write(&path, text + "\n") }
                })
                .await;
            let _ = this.update(cx, |ws, cx| {
                let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                match res {
                    Ok(()) => ws.show_toast(format!("Saved {} lines to {file}", crate::workspace::format_count(n)), cx),
                    Err(e) => ws.show_toast(format!("Save failed: {e}"), cx),
                }
            });
        })
        .detach();
    }

    /// One rendered log line (called by the virtualised list for visible rows only).
    fn kc_render_log_line(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let lv = &self.kc.logs;
        let Some((abs, l)) = lv.line_at(ix) else {
            return div().h(px(18.0)).into_any_element();
        };
        let wrap = lv.wrap;
        let base = div()
            .id(("kc-log-line", abs as usize))
            .w_full()
            .flex()
            .items_start()
            .gap(px(8.0))
            .px(px(12.0))
            .font_family(FONT_MONO)
            .text_size(px(11.5))
            .line_height(px(18.0));
        if l.pod.is_empty() {
            return base
                .text_color(t.obsidian_muted)
                .child(div().flex_shrink_0().pt(px(3.0)).child(qubit_icon("info-circle", 12.0, t.obsidian_muted)))
                .child(div().flex_1().min_w_0().child(l.text.clone()))
                .into_any_element();
        }
        let show_pod = lv.multi_pod();
        let show_ctr = lv.multi_container();
        let pod = lv.pods.iter().find(|p| *p.name == *l.pod);
        let (pod_w, ctr_w) = lv.column_widths();
        let shift = if wrap { 0.0 } else { lv.h_scroll };
        let ts_label = self
            .log_timestamps
            .then(|| l.ts.map(|ts| ts.with_timezone(&Local).format("%H:%M:%S%.3f").to_string()))
            .flatten();

        let mut hl = Vec::new();
        qubit_ui::syntax::log_line_highlights_at(&l.text, 0, &t, &mut hl);
        let matches: Vec<(Range<usize>, HighlightStyle)> = lv
            .matcher
            .ranges(&l.text)
            .into_iter()
            .map(|r| (r, HighlightStyle { background_color: Some(alpha(t.amber, 0.42)), color: Some(t.obsidian_ink), ..Default::default() }))
            .collect();
        let hl: Vec<_> = if matches.is_empty() { hl } else { gpui::combine_highlights(hl, matches).collect() };

        base.text_color(t.obsidian_ink)
            .when_some(ts_label, |d, ts| d.child(div().flex_shrink_0().text_color(alpha(t.obsidian_muted, 0.85)).child(ts)))
            .when(show_pod, |d| {
                let (short, color, gone) = pod
                    .map(|p| (p.short.clone(), pod_color(p.color, &t), p.gone))
                    .unwrap_or_else(|| (l.pod.to_string(), t.obsidian_muted, false));
                d.child(
                    div()
                        .flex_shrink_0()
                        .w(px(pod_w))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(if gone { alpha(color, 0.55) } else { color })
                        .child(short),
                )
            })
            .when(show_ctr, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .w(px(ctr_w))
                        .truncate()
                        .text_color(alpha(t.obsidian_ink, 0.5))
                        .child(l.container.to_string()),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!wrap, |d| d.whitespace_nowrap().overflow_hidden())
                    .child(div().ml(px(-shift)).child(selectable_line(
                        "kc-log",
                        abs,
                        SharedString::from(l.text.clone()),
                        hl,
                        alpha(t.accent, 0.38),
                    ))),
            )
            .into_any_element()
    }

    /// The Logs inspector tab.
    pub fn kc_render_logs(&self, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let lv = &self.kc.logs;
        let search_p = tween("kc-log-search", if self.log_search_open { 1.0 } else { 0.0 }, Transition::PANEL, window);
        let following = lv.following();
        let count = lv.filtered.len();
        let restarts = row
            .containers
            .iter()
            .find(|c| self.active_container.as_deref() == Some(c.name.as_str()))
            .or_else(|| row.containers.first())
            .map(|c| c.restarts)
            .unwrap_or(0);
        let ctr_label = if lv.all_containers || row.containers.is_empty() {
            "All containers".to_string()
        } else {
            self.active_container
                .clone()
                .filter(|c| row.containers.iter().any(|x| &x.name == c))
                .or_else(|| row.containers.first().map(|c| c.name.clone()))
                .unwrap_or_else(|| "All containers".into())
        };
        let can_pick = row.containers.len() > 1;
        let range_label = match (lv.since, lv.tail) {
            (crate::kc::logs::Since::All, Tail::All) => "All lines".to_string(),
            (crate::kc::logs::Since::All, tail) => format!("{} lines", tail.label()),
            (since, Tail::All) => since.label().to_string(),
            (since, tail) => format!("{} · {}", since.label(), tail.label()),
        };
        let menu = self.kc.menu;
        let regex_bad = lv.regex_invalid();
        let has_query = !self.log_filter_query.trim().is_empty();

        let bar_btn = |id: &'static str, icon: &'static str, active: bool| obsidian_bar_icon_btn(id, icon, active, &t).flex_shrink_0();
        let text_pill = |id: &'static str, label: String, open: bool| {
            div()
                .id(id)
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(999.0))
                .bg(if open { alpha(t.obsidian_ink, 0.16) } else { alpha(t.obsidian_ink, 0.08) })
                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.16)))
                .flex()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .cursor_pointer()
                .font_family(FONT_SANS)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(11.5))
                .text_color(alpha(t.obsidian_ink, 0.85))
                .child(label)
        };

        // ---- Toolbar ----
        let left = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .child(if can_pick {
                text_pill("kc-log-ctr", ctr_label, menu == Some(KcMenu::LogContainer))
                    .child(qubit_icon("chevron-down", 11.0, alpha(t.obsidian_ink, 0.6)))
                    .on_click(cx.listener(|this, _, _, cx| this.kc_toggle_menu(KcMenu::LogContainer, cx)))
                    .into_any_element()
            } else {
                div()
                    .pl(px(8.0))
                    .font_family(FONT_SANS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(11.5))
                    .text_color(alpha(t.obsidian_ink, 0.85))
                    .truncate()
                    .child(ctr_label)
                    .into_any_element()
            })
            .when(menu == Some(KcMenu::LogContainer), |d| d.child(self.kc_render_container_menu(row, window, cx)));

        let search = bar_btn("kc-log-search-btn", "search", self.log_search_open || has_query).on_click(cx.listener(|this, _, window, cx| {
            this.log_search_open = true;
            window.focus(&this.log_filter_input.read(cx).focus_handle(cx));
            cx.notify();
        }));

        // Search row under the toolbar: query, match count, Regex and Only matching toggles.
        let chip = |id: &'static str, label: &'static str, on: bool, bad: bool| {
            let (bg, fg) = if bad {
                (t.err, gpui::white())
            } else if on {
                (t.obsidian_ink, t.obsidian)
            } else {
                (alpha(t.obsidian_ink, 0.1), alpha(t.obsidian_ink, 0.75))
            };
            div()
                .id(id)
                .h(px(20.0))
                .px(px(8.0))
                .rounded(px(999.0))
                .flex()
                .items_center()
                .flex_shrink_0()
                .cursor_pointer()
                .bg(bg)
                .hover(move |s| s.bg(alpha(bg, 0.85)))
                .font_family(FONT_SANS)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(11.0))
                .text_color(fg)
                .child(label)
        };
        let search_row = (search_p > 0.02).then(|| {
            div()
                .mx(px(10.0))
                .mt(px(6.0 * search_p))
                .h(px(30.0 * search_p))
                .overflow_hidden()
                .opacity(search_p)
                .pl(px(10.0))
                .pr(px(4.0))
                .rounded(px(999.0))
                .bg(t.obsidian_code)
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(qubit_icon("search", 12.0, alpha(t.obsidian_ink, 0.55)))
                .child(div().flex_1().min_w_0().child(self.log_filter_input.clone()))
                .when(has_query && !regex_bad, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.0))
                            .font_family(FONT_SANS)
                            .text_size(px(11.0))
                            .text_color(alpha(t.obsidian_ink, 0.6))
                            .child(format!(
                                "{} {}",
                                crate::workspace::format_count(lv.match_count),
                                if lv.match_count == 1 { "match" } else { "matches" }
                            )),
                    )
                })
                .child(chip("kc-log-regex", "Regex", lv.use_regex, regex_bad).on_click(cx.listener(|this, _, _, cx| {
                    this.kc.logs.use_regex = !this.kc.logs.use_regex;
                    cx.notify();
                })))
                .child(chip("kc-log-only", "Only matching", lv.only_matching, false).on_click(cx.listener(|this, _, _, cx| {
                    this.kc.logs.only_matching = !this.kc.logs.only_matching;
                    cx.notify();
                })))
                .child(
                    div()
                        .id("kc-log-search-close")
                        .size(px(22.0))
                        .rounded(px(999.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .hover(|s| s.bg(alpha(t.obsidian_ink, 0.14)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.log_search_open = false;
                            this.log_filter_query.clear();
                            this.log_filter_input.update(cx, |i, cx| i.clear(cx));
                            window.focus(&this.focus_handle);
                            cx.notify();
                        }))
                        .child(qubit_icon("x", 11.0, t.obsidian_muted)),
                )
        });

        let right = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(3.0))
            .flex_shrink_0()
            .child(search)
            .child(
                div()
                    .relative()
                    .child(
                        text_pill("kc-log-range", range_label, menu == Some(KcMenu::LogRange))
                            .on_click(cx.listener(|this, _, _, cx| this.kc_toggle_menu(KcMenu::LogRange, cx))),
                    )
                    .when(menu == Some(KcMenu::LogRange), |d| d.child(self.kc_render_range_menu(window, cx))),
            )
            .child(bar_btn("kc-log-wrap", "text-wrap", lv.wrap).on_click(cx.listener(|this, _, _, cx| {
                this.kc.logs.wrap = !this.kc.logs.wrap;
                let n = this.kc.logs.filtered.len();
                let following = this.kc.logs.following();
                this.kc.logs.list.reset(n);
                if !following {
                    this.kc.logs.list.scroll_to(ListOffset { item_ix: n.saturating_sub(1), offset_in_item: gpui::px(0.0) });
                }
                cx.notify();
            })))
            .child(bar_btn("kc-log-ts", "clock", self.log_timestamps).on_click(cx.listener(|this, _, _, cx| {
                this.log_timestamps = !this.log_timestamps;
                cx.notify();
            })))
            .when(restarts > 0 || self.log_previous, |d| {
                d.child(bar_btn("kc-log-prev", "history", self.log_previous).on_click(cx.listener(|this, _, _, cx| {
                    this.log_previous = !this.log_previous;
                    this.start_log_stream(cx);
                })))
            })
            .child(bar_btn("kc-log-follow", "arrow-down", following).on_click(cx.listener(|this, _, _, cx| {
                let lv = &mut this.kc.logs;
                if lv.following() {
                    lv.list.scroll_by(gpui::px(-1.0));
                } else {
                    let n = lv.list.item_count();
                    lv.list.scroll_to(ListOffset { item_ix: n, offset_in_item: gpui::px(0.0) });
                }
                cx.notify();
            })))
            .child(
                div()
                    .relative()
                    .child(
                        bar_btn("kc-log-more", "dots", menu == Some(KcMenu::LogMore))
                            .on_click(cx.listener(|this, _, _, cx| this.kc_toggle_menu(KcMenu::LogMore, cx))),
                    )
                    .when(menu == Some(KcMenu::LogMore), |d| d.child(self.kc_render_more_menu(window, cx))),
            );

        // ---- Pod legend (workloads with several pods) ----
        let legend = lv.multi_pod().then(|| {
            div()
                .mx(px(12.0))
                .mt(px(8.0))
                .flex()
                .flex_wrap()
                .gap(px(4.0))
                .children(lv.pods.iter().enumerate().map(|(i, p)| {
                    let color = pod_color(p.color, &t);
                    let dim = p.hidden || p.gone;
                    let name = p.name.clone();
                    div()
                        .id(("kc-log-pod", i))
                        .h(px(20.0))
                        .px(px(7.0))
                        .rounded(px(999.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .bg(alpha(t.obsidian_ink, if p.hidden { 0.03 } else { 0.08 }))
                        .hover(|s| s.bg(alpha(t.obsidian_ink, 0.14)))
                        .opacity(if dim { 0.5 } else { 1.0 })
                        .child(div().size(px(6.0)).rounded(px(999.0)).bg(if p.hidden { alpha(color, 0.4) } else { color }))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(10.5))
                                .text_color(alpha(t.obsidian_ink, 0.8))
                                .when(p.hidden, |d| d.line_through())
                                .child(p.short.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.kc.logs.pods.iter_mut().find(|p| p.name == name) {
                                p.hidden = !p.hidden;
                            }
                            cx.notify();
                        }))
                }))
        });

        // ---- Body ----
        let body: AnyElement = if let Some(err) = lv.error.clone().filter(|_| lv.lines.is_empty()) {
            div()
                .p(px(14.0))
                .font_family(FONT_MONO)
                .text_size(px(11.5))
                .line_height(px(18.0))
                .text_color(t.code_err())
                .child(err)
                .into_any_element()
        } else if self.log_streaming
            && lv.lines.is_empty()
            && lv.opened_at.is_some_and(|t0| t0.elapsed() < Duration::from_secs(3))
        {
            qubit_ui::skeleton(window, cx)
                .size_full()
                .overflow_hidden()
                .child(qubit_ui::skeleton_lines(22, false, qubit_ui::obsidian_bone_color(&t)))
                .into_any_element()
        } else if count == 0 {
            let waiting = self.log_streaming && lv.lines.is_empty();
            div()
                .p(px(14.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .font_family(FONT_SANS)
                .text_size(px(12.0))
                .text_color(t.obsidian_muted)
                .when(waiting, |d| d.child(qubit_spinner(12.0, t.obsidian_muted, window, cx)))
                .child(if waiting {
                    "Waiting for logs"
                } else if lv.lines.is_empty() {
                    "No logs"
                } else {
                    "No matching lines"
                })
                .into_any_element()
        } else {
            div()
                .id("kc-log-list")
                .size_full()
                // A sideways swipe (or shift-scroll) slides unwrapped lines left and right; the
                // list itself only scrolls up and down.
                .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, window, cx| {
                    let lv = &mut this.kc.logs;
                    if lv.wrap {
                        return;
                    }
                    let scale = f32::from(window.rem_size()) / 16.0;
                    let d = ev.delta.pixel_delta(gpui::px(20.0));
                    let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                    if dx == 0.0 || dx.abs() < dy.abs() * 0.5 {
                        return;
                    }
                    let view_w = f32::from(lv.list.viewport_bounds().size.width) / scale;
                    let max = lv.max_h_scroll(view_w, this.log_timestamps);
                    let next = (lv.h_scroll - dx / scale).clamp(0.0, max);
                    if next != lv.h_scroll {
                        lv.h_scroll = next;
                        cx.notify();
                    }
                }))
                .child(list(lv.list.clone(), cx.processor(|this, ix, window, cx| this.kc_render_log_line(ix, window, cx))).size_full().py(px(8.0)))
                .into_any_element()
        };

        qubit_obsidian_pane(&t)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .mx(px(10.0))
                    .mt(px(10.0))
                    .p(px(3.0))
                    .rounded(px(999.0))
                    .bg(t.obsidian_code)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(left)
                    .child(right),
            )
            .children(search_row)
            .children(legend)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .when(!following && count > 0, |d| {
                        d.child(
                            div()
                                .id("kc-logs-latest")
                                .absolute()
                                .bottom(px(12.0))
                                .right(px(12.0))
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(999.0))
                                .bg(t.obsidian_ink)
                                .text_color(t.obsidian)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.5))
                                .cursor_pointer()
                                .hover(|s| s.bg(alpha(t.obsidian_ink, 0.88)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let n = this.kc.logs.list.item_count();
                                    this.kc.logs.list.scroll_to(ListOffset { item_ix: n, offset_in_item: gpui::px(0.0) });
                                    cx.notify();
                                }))
                                .child(qubit_icon("arrow-down", 12.0, t.obsidian))
                                .child("Latest"),
                        )
                    }),
            )
    }

    fn kc_menu_shell(&self, id: &'static str, width: f32, right_align: bool, children: Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let p = tween_from(("kc-menu-in", self.kc.menu_gen), 0.0, 1.0, Transition::OVERLAY, window);
        div()
            .absolute()
            .top(px(28.0))
            .when(right_align, |d| d.right_0())
            .when(!right_align, |d| d.left_0())
            .child(
                deferred(
                    anchored().snap_to_window_with_margin(gpui::px(8.0)).child(
                        menu_panel(&t)
                            .id(id)
                            .occlude()
                            .w(px(width))
                            .opacity(p)
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.kc_close_menu(cx);
                            }))
                            .children(children),
                    ),
                )
                .with_priority(1),
            )
            .into_any_element()
    }

    fn kc_render_container_menu(&self, row: &ResourceRow, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let all = self.kc.logs.all_containers;
        let current = self.active_container.clone().or_else(|| row.containers.first().map(|c| c.name.clone()));
        let mut items: Vec<AnyElement> = vec![
            menu_option("kc-ctr-all", "stack-2", None, "All containers", None, all, &t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kc.menu = None;
                    this.kc.logs.all_containers = true;
                    this.log_previous = false;
                    this.start_log_stream(cx);
                }))
                .into_any_element(),
        ];
        for (i, c) in row.containers.iter().enumerate() {
            let name = c.name.clone();
            let desc = if row.kind == ResourceKind::Pods {
                if c.restarts > 0 { format!("{} · {} restarts", c.state, c.restarts) } else { c.state.clone() }
            } else {
                c.image.clone()
            };
            items.push(
                menu_option(("kc-ctr", i), "cube", None, c.name.clone(), Some(desc.into()), !all && current.as_deref() == Some(c.name.as_str()), &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kc.menu = None;
                        this.kc.logs.all_containers = false;
                        this.active_container = Some(name.clone());
                        this.log_previous = false;
                        this.start_log_stream(cx);
                    }))
                    .into_any_element(),
            );
        }
        self.kc_menu_shell("kc-ctr-menu", 280.0, false, items, window, cx)
    }

    fn kc_render_range_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let lv = &self.kc.logs;
        let chip = |id: SharedString, label: &'static str, on: bool| {
            div()
                .id(id)
                .h(px(26.0))
                .flex_1()
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .font_family(FONT_SANS)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(12.0))
                .bg(if on { t.ink } else { t.pill_secondary })
                .text_color(if on { t.page } else { t.ink_soft })
                .hover(move |s| if on { s } else { s.bg(t.pill_secondary_hover) })
                .child(label)
        };
        let label = |s: &'static str| {
            div()
                .px(px(4.0))
                .pt(px(4.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.muted)
                .child(s)
        };
        let since_row = div().flex().gap(px(4.0)).p(px(4.0)).children(Since::ALL.into_iter().map(|s| {
            chip(SharedString::from(format!("kc-since-{}", s.label())), s.label(), lv.since == s).on_click(cx.listener(move |this, _, _, cx| {
                this.kc.logs.since = s;
                this.start_log_stream(cx);
            }))
        }));
        let tail_row = div().flex().gap(px(4.0)).p(px(4.0)).children(Tail::ALL.into_iter().map(|tl| {
            chip(SharedString::from(format!("kc-tail-{}", tl.label())), tl.label(), lv.tail == tl).on_click(cx.listener(move |this, _, _, cx| {
                this.kc.logs.tail = tl;
                this.start_log_stream(cx);
            }))
        }));
        let items = vec![
            label("Since").into_any_element(),
            since_row.into_any_element(),
            label("Lines per container").into_any_element(),
            tail_row.into_any_element(),
        ];
        self.kc_menu_shell("kc-range-menu", 300.0, true, items, window, cx)
    }

    fn kc_render_more_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let n = self.kc.logs.filtered.len();
        let items = vec![
            menu_option("kc-log-copy-all", "copy", None, "Copy all", Some(format!("{} lines", crate::workspace::format_count(n)).into()), false, &t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kc.menu = None;
                    this.kc_copy_logs(false, cx);
                }))
                .into_any_element(),
            menu_option("kc-log-copy-vis", "eye", None, "Copy visible", None, false, &t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kc.menu = None;
                    this.kc_copy_logs(true, cx);
                }))
                .into_any_element(),
            menu_option("kc-log-save", "download", None, "Save to file", None, false, &t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kc.menu = None;
                    this.kc_save_logs(cx);
                }))
                .into_any_element(),
            menu_option("kc-log-clear", "eraser", None, "Clear", None, false, &t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kc.menu = None;
                    this.kc.logs.clear();
                    cx.notify();
                }))
                .into_any_element(),
        ];
        self.kc_menu_shell("kc-more-menu", 240.0, true, items, window, cx)
    }

    fn kc_close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.kc.menu.take() {
            self.kc.menu_closed = Some((m, std::time::Instant::now()));
            cx.notify();
        }
    }
}

/// The line without terminal escape sequences (colours, cursor moves), or None when it has none.
/// Many servers colour their logs for a terminal; drawn as text, the codes would show as
/// `[33;1m` noise around the message.
fn strip_ansi(s: &str) -> Option<String> {
    if !s.contains('\x1b') {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters and intermediates, then one final byte in @..~.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC (titles, links): up to BEL or ESC \.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            // Charset and similar (ESC ( B): one intermediate, then the final character.
            Some(c) if (' '..='/').contains(&c) => {
                chars.next();
            }
            // Any other escape is two characters long.
            _ => {}
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn strips_terminal_colours() {
        assert_eq!(super::strip_ansi("plain"), None);
        assert_eq!(
            super::strip_ansi("\x1b[33;1m[02:29:57 WARN]\x1b[m [ClientGuard]: flood\x1b[0m").as_deref(),
            Some("[02:29:57 WARN] [ClientGuard]: flood")
        );
        assert_eq!(super::strip_ansi("\x1b]0;title\x07ok\x1b(B!").as_deref(), Some("ok!"));
    }

    use super::*;
    use chrono::TimeZone;

    fn line(pod: &str, sec: i64, text: &str) -> LogLine {
        LogLine {
            pod: Arc::from(pod),
            container: Arc::from("c"),
            ts: Some(Utc.timestamp_opt(1_700_000_000 + sec, 0).unwrap()),
            text: text.to_string(),
        }
    }

    fn texts(lv: &LogView) -> Vec<String> {
        (0..lv.filtered.len()).filter_map(|i| lv.line_at(i)).map(|(_, l)| l.text.clone()).collect()
    }

    #[test]
    fn merges_sources_by_time() {
        let mut lv = LogView::new();
        lv.ingest(vec![line("a", 1, "a1"), line("a", 3, "a3"), line("a", 5, "a5")]);
        lv.ingest(vec![line("b", 2, "b2"), line("b", 4, "b4")]);
        lv.ingest(vec![line("a", 6, "a6")]);
        assert_eq!(texts(&lv), ["a1", "b2", "a3", "b4", "a5", "a6"]);
        assert_eq!(lv.list.item_count(), 6);
    }

    #[test]
    fn filters_plain_regex_and_hidden_pods() {
        let mut lv = LogView::new();
        lv.ingest(vec![line("a", 1, "GET /ok 200"), line("b", 2, "ERROR boom"), line("a", 3, "GET /fail 500")]);
        lv.sync_filter("get");
        assert_eq!(texts(&lv), ["GET /ok 200", "GET /fail 500"]);
        assert_eq!(lv.match_count, 2);
        lv.use_regex = true;
        lv.sync_filter(r"\b5\d\d$");
        assert_eq!(texts(&lv), ["GET /fail 500"]);
        lv.sync_filter("(");
        assert!(lv.regex_invalid());
        assert_eq!(texts(&lv).len(), 3, "an invalid regex filters nothing");
        lv.only_matching = false;
        lv.use_regex = false;
        lv.sync_filter("get");
        assert_eq!(texts(&lv).len(), 3, "highlight mode keeps every line");
        assert_eq!(lv.match_count, 2);
        lv.pod_mut("a");
        lv.pod_mut("b");
        lv.pods[0].hidden = true;
        lv.sync_filter("get");
        assert_eq!(texts(&lv), ["ERROR boom"]);
        // New lines respect the filter incrementally.
        lv.ingest(vec![line("b", 4, "more")]);
        assert_eq!(texts(&lv), ["ERROR boom", "more"]);
        assert_eq!(lv.list.item_count(), 2);
    }

    #[test]
    fn caps_the_buffer() {
        let mut lv = LogView::new();
        let batch: Vec<LogLine> = (0..(MAX_LINES as i64 + 10)).map(|i| line("a", i, "x")).collect();
        lv.ingest(batch);
        assert_eq!(lv.lines.len(), MAX_LINES);
        assert_eq!(lv.filtered.len(), MAX_LINES);
        assert_eq!(lv.list.item_count(), MAX_LINES);
        assert_eq!(lv.dropped, 10);
        lv.clear();
        assert!(lv.filtered.is_empty() && lv.list.item_count() == 0);
    }

    #[test]
    fn shortens_pod_names() {
        assert_eq!(short_pod_name("chatter-6c7d8b9f4-x2k9p", "chatter", ResourceKind::Deployments), "x2k9p");
        assert_eq!(short_pod_name("db-0", "db", ResourceKind::StatefulSets), "db-0");
        assert_eq!(short_pod_name("node-agent-abcde", "node-agent", ResourceKind::DaemonSets), "abcde");
        assert_eq!(short_pod_name("web-1", "web", ResourceKind::Pods), "web-1");
    }
}
