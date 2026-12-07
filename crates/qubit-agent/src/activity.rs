//! The activity log: one JSON line per agent request, with what was decided and how it ended.
//! Local only (`agent-activity.jsonl` in the data folder). It names commands and targets, never
//! output or secrets.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
// std's on native; the browser's clock on wasm, where std's `SystemTime::now()` panics.
use web_time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The policy allowed it.
    Allowed,
    /// A person allowed it once.
    Approved,
    /// A person allowed it for an hour, or an earlier answer still covered it.
    ApprovedForHour,
    /// A person said no, or nobody answered.
    Denied,
    /// The policy said no (Off).
    Blocked,
    /// It never got that far (locked, bad request, unknown host).
    Failed,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Allowed => "Allowed",
            Verdict::Approved => "Approved",
            Verdict::ApprovedForHour => "Approved 1h",
            Verdict::Denied => "Denied",
            Verdict::Blocked => "Blocked",
            Verdict::Failed => "Failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub at: u64,
    pub agent_id: String,
    pub agent: String,
    /// `ssh run`, `kube apply`, …
    pub op: String,
    /// The host's label, or `context/namespace`.
    pub target: String,
    /// The command line or the object, as the approval prompt showed it.
    pub detail: String,
    pub verdict: Verdict,
    /// `exit 0`, `exit 1`, or the error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-activity.jsonl")
}

/// Appends one line. The file is created 0600.
pub fn append(data_dir: &Path, entry: &Entry) -> anyhow::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path(data_dir))?;
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    f.write_all(&line)?;
    Ok(())
}

/// The newest `limit` entries, newest first. Lines that don't parse are skipped.
pub fn recent(data_dir: &Path, limit: usize) -> Vec<Entry> {
    let Ok(f) = std::fs::File::open(path(data_dir)) else {
        return Vec::new();
    };
    let mut all: Vec<Entry> = std::io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect();
    all.reverse();
    all.truncate(limit);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(op: &str, verdict: Verdict) -> Entry {
        Entry {
            at: now_secs(),
            agent_id: "codex".into(),
            agent: "Codex".into(),
            op: op.into(),
            target: "web-1".into(),
            detail: "uptime".into(),
            verdict,
            outcome: Some("exit 0".into()),
        }
    }

    #[test]
    fn appends_and_reads_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recent(dir.path(), 10).is_empty());
        append(dir.path(), &entry("ssh run", Verdict::Approved)).unwrap();
        append(dir.path(), &entry("kube get", Verdict::Allowed)).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(path(dir.path()))
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        append(dir.path(), &entry("kube delete", Verdict::Denied)).unwrap();
        let got = recent(dir.path(), 2);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].op, "kube delete");
        assert_eq!(got[1].op, "kube get");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(dir.path())).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
