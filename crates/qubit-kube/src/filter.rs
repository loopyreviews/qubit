//! Table filters in k9s syntax, parsed once per keystroke and applied to every row:
//! - `text`: substring over name, namespace, status and cells (the default)
//! - `-f text`: fuzzy (characters in order) over the name
//! - `-l app=web,tier!=db,env in (a,b),!canary,team`: label selector
//! - `!text`: inverse substring
//!
//! Also the cell comparator every column sorts with (numbers, quantities, durations, ratios).

use crate::types::{ResourceKind, ResourceRow};
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterMode {
    Substring,
    Fuzzy,
    Labels,
    Inverse,
}

impl FilterMode {
    /// Short badge text shown in the filter field.
    pub fn badge(&self) -> &'static str {
        match self {
            Self::Substring => "",
            Self::Fuzzy => "FUZZY",
            Self::Labels => "LABELS",
            Self::Inverse => "NOT",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LabelReq {
    Eq(String, String),
    NotEq(String, String),
    In(String, Vec<String>),
    NotIn(String, Vec<String>),
    Exists(String),
    NotExists(String),
}

impl LabelReq {
    fn matches(&self, labels: &[(String, String)]) -> bool {
        let get = |k: &str| {
            labels
                .iter()
                .find(|(lk, _)| lk == k)
                .map(|(_, v)| v.as_str())
        };
        match self {
            Self::Eq(k, v) => get(k) == Some(v.as_str()),
            Self::NotEq(k, v) => get(k) != Some(v.as_str()),
            Self::In(k, vs) => get(k).is_some_and(|x| vs.iter().any(|v| v == x)),
            Self::NotIn(k, vs) => get(k).is_none_or(|x| !vs.iter().any(|v| v == x)),
            Self::Exists(k) => get(k).is_some(),
            Self::NotExists(k) => get(k).is_none(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableFilter {
    pub mode: FilterMode,
    /// Lower-cased text for substring / fuzzy / inverse.
    pub text: String,
    pub labels: Vec<LabelReq>,
    /// The selector didn't parse; nothing matches until it does.
    pub invalid: bool,
}

impl TableFilter {
    pub fn parse(query: &str) -> Self {
        let q = query.trim();
        let plain = |mode: FilterMode, text: &str| Self {
            mode,
            text: text.trim().to_ascii_lowercase(),
            labels: Vec::new(),
            invalid: false,
        };
        if let Some(rest) = q.strip_prefix("-f ").or_else(|| (q == "-f").then_some("")) {
            return plain(FilterMode::Fuzzy, rest);
        }
        if let Some(rest) = q.strip_prefix("-l ").or_else(|| (q == "-l").then_some("")) {
            return match parse_selector(rest) {
                Some(labels) => Self {
                    mode: FilterMode::Labels,
                    text: String::new(),
                    labels,
                    invalid: false,
                },
                None => Self {
                    mode: FilterMode::Labels,
                    text: String::new(),
                    labels: Vec::new(),
                    invalid: true,
                },
            };
        }
        if let Some(rest) = q.strip_prefix('!') {
            return plain(FilterMode::Inverse, rest);
        }
        plain(FilterMode::Substring, q)
    }

    pub fn is_empty(&self) -> bool {
        !self.invalid && self.text.is_empty() && self.labels.is_empty()
    }

    /// Row passes the namespace scope and this filter.
    pub fn matches(&self, row: &ResourceRow, namespace: Option<&str>) -> bool {
        if let Some(ns) = namespace {
            let scoped = match row.kind {
                ResourceKind::Dynamic => row.namespace.is_some(),
                k => k.is_namespaced(),
            };
            if scoped && !row.in_namespace(ns) {
                return false;
            }
        }
        if self.invalid {
            return false;
        }
        match self.mode {
            FilterMode::Substring => self.text.is_empty() || substring_hit(row, &self.text),
            FilterMode::Inverse => self.text.is_empty() || !substring_hit(row, &self.text),
            FilterMode::Fuzzy => {
                self.text.is_empty() || fuzzy_score(&row.name, &self.text).is_some()
            }
            FilterMode::Labels => self.labels.iter().all(|r| r.matches(&row.labels)),
        }
    }
}

fn substring_hit(row: &ResourceRow, q: &str) -> bool {
    let has = |s: &str| s.to_ascii_lowercase().contains(q);
    has(&row.name)
        || has(&row.status)
        || has(&row.subtitle)
        || row.namespace.as_deref().is_some_and(has)
        || row.owner.as_deref().is_some_and(has)
        || row.cells.iter().any(|c| has(c))
        || row.labels.iter().any(|(k, v)| has(k) || has(v))
}

/// Characters of `needle` appear in order in `hay` (case-insensitive). Higher is better:
/// consecutive runs and matches at word starts score more.
pub fn fuzzy_score(hay: &str, needle: &str) -> Option<i32> {
    let hay: Vec<char> = hay.to_ascii_lowercase().chars().collect();
    let mut score = 0;
    let mut hi = 0;
    let mut prev: Option<usize> = None;
    for nc in needle
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
    {
        let pos = (hi..hay.len()).find(|&i| hay[i] == nc)?;
        score += 1;
        if prev.is_some_and(|p| p + 1 == pos) {
            score += 3;
        }
        if pos == 0 || matches!(hay[pos - 1], '-' | '.' | '_' | '/') {
            score += 2;
        }
        prev = Some(pos);
        hi = pos + 1;
    }
    Some(score)
}

/// Parse a Kubernetes label selector. `None` when malformed.
pub fn parse_selector(s: &str) -> Option<Vec<LabelReq>> {
    let mut out = Vec::new();
    for part in split_top_level(s) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let valid_key = |k: &str| {
            !k.is_empty()
                && k.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        };
        if let Some(k) = p.strip_prefix('!') {
            let k = k.trim();
            if !valid_key(k) {
                return None;
            }
            out.push(LabelReq::NotExists(k.into()));
        } else if let Some((k, v)) = p.split_once("!=") {
            if !valid_key(k.trim()) {
                return None;
            }
            out.push(LabelReq::NotEq(k.trim().into(), v.trim().into()));
        } else if let Some((k, v)) = p.split_once("==").or_else(|| p.split_once('=')) {
            if !valid_key(k.trim()) {
                return None;
            }
            out.push(LabelReq::Eq(k.trim().into(), v.trim().into()));
        } else if let Some((k, rest)) = split_set_op(p, " notin ") {
            out.push(LabelReq::NotIn(k, parse_set(rest)?));
        } else if let Some((k, rest)) = split_set_op(p, " in ") {
            out.push(LabelReq::In(k, parse_set(rest)?));
        } else if valid_key(p) {
            out.push(LabelReq::Exists(p.into()));
        } else {
            return None;
        }
    }
    Some(out)
}

fn split_top_level(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    parts.push(cur);
    parts
}

fn split_set_op(p: &str, op: &str) -> Option<(String, String)> {
    let i = p.find(op)?;
    Some((
        p[..i].trim().to_string(),
        p[i + op.len()..].trim().to_string(),
    ))
}

fn parse_set(s: String) -> Option<Vec<String>> {
    let inner = s.trim().strip_prefix('(')?.strip_suffix(')')?;
    Some(
        inner
            .split(',')
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect(),
    )
}

// ---------- Sorting ----------

fn cell_head(s: &str) -> Option<&str> {
    let s = s.trim();
    if s.is_empty() || s == "—" || s == "-" {
        return None;
    }
    let head = s.split([' ', '/', ',', '|']).next().unwrap_or(s).trim();
    Some(head.trim_end_matches('%'))
}

/// `45s`, `12m`, `3h`, `14d`, `2y`, and compound `3h12m`, in seconds.
fn cell_duration(s: &str) -> Option<f64> {
    let head = cell_head(s)?;
    let mut total = 0.0;
    let mut num = String::new();
    let mut any = false;
    for c in head.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let n: f64 = num.parse().ok()?;
        num.clear();
        let mult = match c {
            's' => 1.0,
            'm' => 60.0,
            'h' => 3600.0,
            'd' => 86_400.0,
            'y' => 31_536_000.0,
            _ => return None,
        };
        total += n * mult;
        any = true;
    }
    (any && num.is_empty()).then_some(total)
}

/// Plain numbers (incl. `2/3` ratios, `12%`) and Kubernetes quantities (`500m`, `16Gi`).
fn cell_quantity(s: &str) -> Option<f64> {
    let head = cell_head(s)?;
    if let Ok(n) = head.parse::<f64>() {
        return Some(n);
    }
    let units: [(&str, f64); 12] = [
        ("Ki", 1024.0),
        ("Mi", 1024.0 * 1024.0),
        ("Gi", 1024.0 * 1024.0 * 1024.0),
        ("Ti", 1024f64.powi(4)),
        ("Pi", 1024f64.powi(5)),
        ("k", 1e3),
        ("K", 1e3),
        ("M", 1e6),
        ("G", 1e9),
        ("T", 1e12),
        ("m", 1e-3),
        ("u", 1e-6),
    ];
    units.iter().find_map(|(suffix, mult)| {
        head.strip_suffix(suffix)
            .and_then(|v| v.parse::<f64>().ok())
            .map(|n| n * mult)
    })
}

/// Compare two cells: numerically when both parse, else case-insensitive text; empty last.
pub fn compare_cells(a: &str, b: &str) -> Ordering {
    let empty = |s: &str| matches!(s.trim(), "" | "—" | "-" | "<none>");
    match (empty(a), empty(b)) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    if let (Some(x), Some(y)) = (cell_duration(a), cell_duration(b)) {
        return x.total_cmp(&y);
    }
    match (cell_quantity(a), cell_quantity(b)) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        _ => a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_snapshot;

    fn rows(kind: ResourceKind) -> Vec<ResourceRow> {
        demo_snapshot().rows(kind).to_vec()
    }

    #[test]
    fn parses_modes() {
        assert_eq!(TableFilter::parse("api").mode, FilterMode::Substring);
        assert_eq!(TableFilter::parse("-f agw").mode, FilterMode::Fuzzy);
        assert_eq!(TableFilter::parse("!api").mode, FilterMode::Inverse);
        let l = TableFilter::parse("-l app=web,tier!=db");
        assert_eq!(l.mode, FilterMode::Labels);
        assert_eq!(
            l.labels,
            vec![
                LabelReq::Eq("app".into(), "web".into()),
                LabelReq::NotEq("tier".into(), "db".into())
            ]
        );
        let set = parse_selector("env in (prod, staging),!canary,team").unwrap();
        assert_eq!(
            set[0],
            LabelReq::In("env".into(), vec!["prod".into(), "staging".into()])
        );
        assert_eq!(set[1], LabelReq::NotExists("canary".into()));
        assert_eq!(set[2], LabelReq::Exists("team".into()));
        assert!(TableFilter::parse("-l app=(").invalid || parse_selector("a b").is_none());
    }

    #[test]
    fn fuzzy_inverse_and_labels_filter_rows() {
        let pods = rows(ResourceKind::Pods);
        let f = TableFilter::parse("-f apigw");
        let hits: Vec<_> = pods
            .iter()
            .filter(|r| f.matches(r, None))
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(
            hits.iter().filter(|n| n.starts_with("api-gateway")).count(),
            3
        );
        assert!(!hits.iter().any(|n| n.starts_with("redis")));
        let inv = TableFilter::parse("!api-gateway");
        let n_inv = pods.iter().filter(|r| inv.matches(r, None)).count();
        assert_eq!(n_inv, pods.len() - 3);
        let lab = TableFilter::parse("-l env=production");
        assert!(
            pods.iter()
                .filter(|r| lab.matches(r, None))
                .all(|r| r.namespace.as_deref() == Some("production"))
        );
        assert!(pods.iter().any(|r| lab.matches(r, None)));
        let ns = TableFilter::parse("");
        assert!(
            pods.iter()
                .filter(|r| ns.matches(r, Some("staging")))
                .all(|r| r.namespace.as_deref() == Some("staging"))
        );
    }

    #[test]
    fn compares_quantities_durations_and_text() {
        assert_eq!(compare_cells("500m", "2"), Ordering::Less);
        assert_eq!(compare_cells("16Gi", "512Mi"), Ordering::Greater);
        assert_eq!(compare_cells("45s", "3m"), Ordering::Less);
        assert_eq!(compare_cells("2d", "23h"), Ordering::Greater);
        assert_eq!(compare_cells("2/3", "10/10"), Ordering::Less);
        assert_eq!(compare_cells("—", "1"), Ordering::Greater);
        assert_eq!(compare_cells("beta", "Alpha"), Ordering::Greater);
        assert_eq!(compare_cells("80%", "9%"), Ordering::Greater);
    }
}
