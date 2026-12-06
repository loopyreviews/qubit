//! The `qubit` command's wire protocol: newline-delimited JSON over a Unix socket in the vault's
//! data folder. The command sends one `Request` line, then (for uploads) `ClientFrame`s; the app
//! answers with a stream of `Frame`s that ends in exactly one `Exit` or `Error`.
//!
//! Nothing secret crosses it: hosts are named by label, keys and passwords stay in the app, kube
//! credentials stay in the app, and Secret values are redacted unless asked for and allowed.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PROTOCOL_VERSION: u32 = 1;

/// The bundle identifier `open -b` starts the app by.
pub const APP_BUNDLE_ID: &str = "app.tryloopy.qubit";

/// Who is asking: the agent the command runs under, as detected or named with `--agent`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    /// `claude`, `codex`, `muse`, `terminal`, or a name given with `--agent`.
    pub id: String,
    /// What the approval prompt and the activity log show: "Claude Code", "Codex", …
    pub name: String,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub v: u32,
    pub caller: Caller,
    #[serde(flatten)]
    pub op: Op,
}

/// `-o` for `kube get`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    #[default]
    Table,
    Wide,
    Json,
    Yaml,
    Name,
}

impl Output {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "table" | "" => Output::Table,
            "wide" => Output::Wide,
            "json" => Output::Json,
            "yaml" | "yml" => Output::Yaml,
            "name" => Output::Name,
            _ => return None,
        })
    }
}

/// Where a Kubernetes request points. `context` empty means the kubeconfig's current context.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KubeTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Status,
    SshHosts,
    SshRun {
        host: String,
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin_b64: Option<String>,
    },
    /// The app answers `Ready`, then the command sends the file as `ClientFrame::Data` + `Eof`.
    SshPut {
        host: String,
        remote_path: String,
        size: u64,
    },
    /// The app sends the file as `Frame::Data`, then `Exit`.
    SshGet {
        host: String,
        remote_path: String,
    },
    KubeContexts,
    KubeGet {
        #[serde(flatten)]
        target: KubeTarget,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default)]
        all_namespaces: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selector: Option<String>,
        #[serde(default)]
        output: Output,
        /// Secret values in clear. Needs write access to the context.
        #[serde(default)]
        show_secrets: bool,
    },
    KubeDescribe {
        #[serde(flatten)]
        target: KubeTarget,
        kind: String,
        name: String,
    },
    KubeLogs {
        #[serde(flatten)]
        target: KubeTarget,
        pod: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tail: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_seconds: Option<i64>,
        #[serde(default)]
        previous: bool,
        #[serde(default)]
        timestamps: bool,
    },
    KubeExec {
        #[serde(flatten)]
        target: KubeTarget,
        pod: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container: Option<String>,
        command: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin_b64: Option<String>,
    },
    KubeEvents {
        #[serde(flatten)]
        target: KubeTarget,
        #[serde(default)]
        all_namespaces: bool,
        /// `kind/name` or a bare name: only events about it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        for_object: Option<String>,
    },
    KubeApply {
        #[serde(flatten)]
        target: KubeTarget,
        manifest: String,
        #[serde(default)]
        dry_run: bool,
    },
    KubeDelete {
        #[serde(flatten)]
        target: KubeTarget,
        kind: String,
        name: String,
    },
    KubeScale {
        #[serde(flatten)]
        target: KubeTarget,
        kind: String,
        name: String,
        replicas: i32,
    },
    KubeRestart {
        #[serde(flatten)]
        target: KubeTarget,
        kind: String,
        name: String,
    },
}

impl Op {
    /// The command as the activity log names it.
    pub fn verb(&self) -> &'static str {
        match self {
            Op::Status => "status",
            Op::SshHosts => "ssh hosts",
            Op::SshRun { .. } => "ssh run",
            Op::SshPut { .. } => "ssh put",
            Op::SshGet { .. } => "ssh get",
            Op::KubeContexts => "kube contexts",
            Op::KubeGet { .. } => "kube get",
            Op::KubeDescribe { .. } => "kube describe",
            Op::KubeLogs { .. } => "kube logs",
            Op::KubeExec { .. } => "kube exec",
            Op::KubeEvents { .. } => "kube events",
            Op::KubeApply { .. } => "kube apply",
            Op::KubeDelete { .. } => "kube delete",
            Op::KubeScale { .. } => "kube scale",
            Op::KubeRestart { .. } => "kube restart",
        }
    }
}

/// Why a request ended without running. Each has its own exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Usage,
    /// Turned off for this host or context, or for agents altogether.
    Disabled,
    /// A person said no, or nobody answered in time.
    Denied,
    Locked,
    NotFound,
    Unavailable,
    Failed,
}

impl ErrorCode {
    pub fn exit_code(self) -> i32 {
        match self {
            ErrorCode::Failed => 1,
            ErrorCode::Usage => 2,
            ErrorCode::Denied | ErrorCode::Disabled => 3,
            ErrorCode::Unavailable => 4,
            ErrorCode::Locked => 5,
            ErrorCode::NotFound => 6,
        }
    }
}

/// What the app is waiting on before the request runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitReason {
    Approval,
    Unlock,
}

/// App → command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    Wait { reason: WaitReason, message: String },
    /// Output to print: `fd` 1 is stdout, 2 is stderr.
    Out { fd: u8, b64: String },
    /// Send the upload now.
    Ready,
    /// A chunk of a downloaded file.
    Data { b64: String },
    /// Structured result for `--json`, with the text to print without it.
    Result {
        data: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// The last frame of a request that ran.
    Exit { code: i32 },
    /// The last frame of a request that didn't.
    Error { code: ErrorCode, message: String },
}

impl Frame {
    pub fn out(fd: u8, bytes: &[u8]) -> Self {
        Frame::Out { fd, b64: b64(bytes) }
    }

    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Frame::Error { code, message: message.into() }
    }

    pub fn is_last(&self) -> bool {
        matches!(self, Frame::Exit { .. } | Frame::Error { .. })
    }
}

/// Command → app, after the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientFrame {
    Data { b64: String },
    Eof,
}

/// One JSON value per line.
pub fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    let mut line = serde_json::to_vec(value).expect("protocol types serialize");
    line.push(b'\n');
    line
}

pub fn decode<'a, T: Deserialize<'a>>(line: &'a [u8]) -> anyhow::Result<T> {
    let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
    Ok(serde_json::from_slice(trimmed)?)
}

pub fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn unb64(text: &str) -> anyhow::Result<Vec<u8>> {
    Ok(base64::engine::general_purpose::STANDARD.decode(text)?)
}

/// A request line is never larger than this (a manifest for `apply`, stdin for `run`).
pub const MAX_LINE: usize = 32 * 1024 * 1024;

/// Upload and download chunk size.
pub const CHUNK: usize = 256 * 1024;

/// The user's home folder: `%USERPROFILE%` on Windows, `$HOME` elsewhere.
pub fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_default()
}

/// The vault's data folder: `$QUBIT_DATA_DIR`, else what `qubit_vault::QubitVault::default_data_dir`
/// answers (kept the same here so the command needn't link the vault).
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("QUBIT_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = home_dir();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Qubit")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
            .join("Qubit")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("qubit")
    }
}

/// A short tag naming a data folder, so two vaults never share a socket or pipe.
fn folder_tag(data_dir: &Path) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(data_dir.as_os_str().as_encoded_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// Where the app listens. On Unix, `agent.sock` in the data folder; a socket path holds at most
/// 104 bytes on macOS, so a data folder too deep for it gets a socket in the per-user temporary
/// folder instead, named after the data folder. On Windows, a named pipe named after the data
/// folder.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        return PathBuf::from(format!(r"\\.\pipe\qubit-agent-{}", folder_tag(data_dir)));
    }
    let path = data_dir.join("agent.sock");
    if path.as_os_str().len() <= 100 {
        return path;
    }
    let tmp = std::env::var_os("TMPDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    tmp.join(format!("qubit-{}.sock", folder_tag(data_dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller() -> Caller {
        Caller { id: "claude".into(), name: "Claude Code".into(), pid: 42, cwd: None }
    }

    #[test]
    fn request_round_trips_as_one_flat_line() {
        let req = Request {
            v: PROTOCOL_VERSION,
            caller: caller(),
            op: Op::KubeGet {
                target: KubeTarget { context: Some("kind-x".into()), namespace: Some("default".into()) },
                kind: "po".into(),
                name: None,
                all_namespaces: false,
                selector: Some("app=web".into()),
                output: Output::Wide,
                show_secrets: false,
            },
        };
        let line = encode(&req);
        assert_eq!(*line.last().unwrap(), b'\n');
        assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
        let text = String::from_utf8(line.clone()).unwrap();
        assert!(text.contains(r#""op":"kube_get""#), "{text}");
        assert!(text.contains(r#""context":"kind-x""#), "{text}");
        assert!(text.contains(r#""output":"wide""#), "{text}");
        let back: Request = decode(&line).unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn frames_round_trip_and_carry_binary_output() {
        let bytes = [0u8, 159, 146, 150, b'\n'];
        let frames = vec![
            Frame::Wait { reason: WaitReason::Approval, message: "Waiting".into() },
            Frame::out(2, &bytes),
            Frame::Ready,
            Frame::Result { data: serde_json::json!({"a": 1}), text: Some("a 1".into()) },
            Frame::Exit { code: 7 },
            Frame::error(ErrorCode::Denied, "no"),
        ];
        for f in &frames {
            let back: Frame = decode(&encode(f)).unwrap();
            assert_eq!(&back, f);
        }
        let Frame::Out { b64: data, .. } = &frames[1] else { unreachable!() };
        assert_eq!(unb64(data).unwrap(), bytes);
        assert!(frames[4].is_last() && frames[5].is_last() && !frames[0].is_last());
        assert_eq!(encode(&ClientFrame::Eof), b"{\"t\":\"eof\"}\n");
    }

    #[test]
    fn error_codes_map_to_distinct_exit_codes() {
        let codes = [
            ErrorCode::Failed,
            ErrorCode::Usage,
            ErrorCode::Denied,
            ErrorCode::Unavailable,
            ErrorCode::Locked,
            ErrorCode::NotFound,
        ];
        let mut seen: Vec<i32> = codes.iter().map(|c| c.exit_code()).collect();
        seen.dedup();
        assert_eq!(seen.len(), codes.len());
        assert_eq!(ErrorCode::Disabled.exit_code(), ErrorCode::Denied.exit_code());
    }

    #[test]
    #[cfg(windows)]
    fn socket_path_is_a_pipe_per_data_folder() {
        let a = socket_path(Path::new(r"C:\Users\a\AppData\Roaming\Qubit"));
        assert!(a.to_string_lossy().starts_with(r"\\.\pipe\qubit-agent-"), "{}", a.display());
        assert_eq!(a, socket_path(Path::new(r"C:\Users\a\AppData\Roaming\Qubit")), "stable for one data folder");
        assert_ne!(a, socket_path(Path::new(r"C:\Users\b\AppData\Roaming\Qubit")));
    }

    #[test]
    #[cfg(unix)]
    fn socket_path_stays_inside_the_unix_limit() {
        let short = socket_path(Path::new("/Users/a/Library/Application Support/Qubit"));
        assert_eq!(short, Path::new("/Users/a/Library/Application Support/Qubit/agent.sock"));
        let deep = PathBuf::from(format!("/private/tmp/{}", "x".repeat(120)));
        let fallback = socket_path(&deep);
        assert!(fallback.as_os_str().len() < 104 || std::env::var_os("TMPDIR").is_some());
        assert!(fallback.file_name().unwrap().to_string_lossy().starts_with("qubit-"));
        assert_eq!(fallback, socket_path(&deep), "stable for one data folder");
        assert_ne!(fallback, socket_path(&deep.join("other")));
    }
}
