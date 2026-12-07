//! What Qubit adds to coding agents, and keeping it current without touching the owner's own
//! changes. A port of Loopy for Mac's agent integrations:
//!
//! - Claude Code: one plugin, read in place from a marketplace folder inside the app
//!   (`claude plugin marketplace add` + `claude plugin install … --scope user`).
//! - Codex: each skill copied into `~/.codex/skills/<name>` (`$CODEX_HOME` honoured).
//! - Muse: each skill installed with `muse skills install <path> --scope user --name <n> --force`.
//!
//! Each piece is read from the agent's own files or command every time, never remembered, and
//! brought to what the owner chose by `reconcile`: installed when wanted and absent, updated when
//! Qubit put it there and this copy ships something newer, removed when not wanted, and left alone
//! (`Kept`) wherever the owner has made it theirs. The digest of the files Qubit last wrote
//! (`agent-skills.json`) is how an edit by the owner is told from Qubit's own older copy.

use crate::caller::AgentKind;
use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
// std's on native; the browser's clock on wasm, where std's `Instant::now()` panics.
use web_time::Instant;

// ---------------------------------------------------------------------------------------------
// States and outcomes
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Absent,
    /// What this copy of Qubit ships is what the agent has.
    Current,
    /// Qubit put it there, and this copy ships something newer or sits somewhere else.
    Outdated,
    /// The agent has it, but not as Qubit left it (the owner's copy, an edit, a plugin they
    /// turned off). It is theirs: never updated, never removed.
    Kept,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Unchanged,
    Installed,
    Updated,
    Removed,
    Kept,
    Failed(String),
}

impl Outcome {
    pub fn label(&self) -> String {
        match self {
            Outcome::Unchanged => "Up to date".into(),
            Outcome::Installed => "Installed".into(),
            Outcome::Updated => "Updated".into(),
            Outcome::Removed => "Removed".into(),
            Outcome::Kept => "Kept your copy".into(),
            Outcome::Failed(why) => format!("Failed: {why}"),
        }
    }

    /// One outcome for an agent with several pieces: a failure first (it needs the owner), then
    /// whatever changed, then that some of it is the owner's own.
    pub fn combined(outcomes: &[Outcome]) -> Outcome {
        if let Some(f) = outcomes.iter().find(|o| matches!(o, Outcome::Failed(_))) {
            return f.clone();
        }
        [Outcome::Installed, Outcome::Updated, Outcome::Removed, Outcome::Kept]
            .into_iter()
            .find(|c| outcomes.contains(c))
            .unwrap_or(Outcome::Unchanged)
    }
}

/// One agent's side of one piece of Qubit.
pub trait Integration: Send + Sync {
    fn state(&self) -> Result<State>;
    /// Installs, or replaces what an earlier copy of Qubit installed.
    fn install(&self) -> Result<()>;
    fn remove(&self) -> Result<()>;
}

/// Brings one piece to the owner's choice.
pub fn reconcile(integration: &dyn Integration, wanted: bool) -> Outcome {
    let run = || -> Result<Outcome> {
        Ok(match (integration.state()?, wanted) {
            (State::Absent, true) => {
                integration.install()?;
                Outcome::Installed
            }
            (State::Outdated, true) => {
                integration.install()?;
                Outcome::Updated
            }
            (State::Current | State::Outdated, false) => {
                integration.remove()?;
                Outcome::Removed
            }
            (State::Kept, _) => Outcome::Kept,
            (State::Current, true) | (State::Absent, false) => Outcome::Unchanged,
        })
    };
    run().unwrap_or_else(|e| Outcome::Failed(format!("{e:#}")))
}

// ---------------------------------------------------------------------------------------------
// Skill folders
// ---------------------------------------------------------------------------------------------

fn files_under(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            files_under(root, &path, out);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// SHA-256 of every file's relative path and bytes, in path order. `None` when there's no folder.
pub fn digest(folder: &Path) -> Option<String> {
    if !folder.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    files_under(folder, folder, &mut files);
    files.sort();
    let mut hash = Sha256::new();
    for rel in files {
        let Ok(bytes) = std::fs::read(folder.join(&rel)) else { continue };
        hash.update(rel.as_bytes());
        hash.update([0u8]);
        hash.update(&bytes);
    }
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// How an installed copy stands against the shipped one and what Qubit last put there. A copy
/// Qubit never installed, or one changed since, is the owner's. A skill this copy no longer
/// ships has no shipped digest, so Qubit's own copy of it reads as outdated, to be removed.
pub fn folder_state(installed: Option<&str>, shipped: Option<&str>, recorded: Option<&str>) -> State {
    let Some(installed) = installed else {
        return State::Absent;
    };
    if Some(installed) != recorded {
        return State::Kept;
    }
    if Some(installed) == shipped { State::Current } else { State::Outdated }
}

pub fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?;
        } else {
            std::fs::copy(e.path(), &target)?;
        }
    }
    Ok(())
}

/// What Qubit last installed, by the digest of the files it wrote, keyed `agent/skill`.
#[derive(Clone, Debug)]
pub struct Records {
    file: PathBuf,
}

impl Records {
    pub fn new(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("agent-skills.json"))
    }

    fn all(&self) -> BTreeMap<String, String> {
        std::fs::read(&self.file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn digest(&self, agent: AgentKind, name: &str) -> Option<String> {
        self.all().get(&format!("{}/{name}", agent.id())).cloned()
    }

    /// The skills Qubit has installed in an agent, ones this copy no longer ships among them.
    pub fn names(&self, agent: AgentKind) -> Vec<String> {
        let prefix = format!("{}/", agent.id());
        self.all().keys().filter_map(|k| k.strip_prefix(&prefix).map(String::from)).collect()
    }

    pub fn record(&self, agent: AgentKind, name: &str, digest: Option<String>) -> Result<()> {
        let mut all = self.all();
        let key = format!("{}/{name}", agent.id());
        match digest {
            Some(d) => all.insert(key, d),
            None => all.remove(&key),
        };
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.file, serde_json::to_vec_pretty(&all)?)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Running an agent's own command
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn combined(&self) -> String {
        format!("{}{}", self.stdout, self.stderr).trim().to_string()
    }
}

/// Runs `exe args…` with `env` (replacing the environment), stdin closed, killed at `timeout`.
pub fn run(exe: &Path, args: &[&str], env: &HashMap<String, String>, timeout: Duration) -> Result<Output> {
    let mut child = Command::new(exe)
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("{}: {e}", exe.display()))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err.read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = String::from_utf8_lossy(&out_t.join().unwrap_or_default()).to_string();
    let stderr = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).to_string();
    match status {
        Some(s) => Ok(Output { code: s.code(), stdout, stderr }),
        None => bail!("{} {} took longer than {}s", exe.display(), args.join(" "), timeout.as_secs()),
    }
}

/// An agent's command line: the real one, or a script in tests.
pub trait Runner: Send + Sync {
    fn run(&self, args: &[&str]) -> Result<Output>;

    /// Runs it and hands back its output, or fails with what it said.
    fn succeed(&self, args: &[&str]) -> Result<Output> {
        let out = self.run(args)?;
        if out.code != Some(0) {
            let said = out.combined();
            bail!("{}", if said.is_empty() { format!("{} failed", args.join(" ")) } else { said });
        }
        Ok(out)
    }
}

/// The agent's executable as detection found it, with the login shell's `PATH`.
pub struct AgentCommand {
    pub executable: PathBuf,
    pub env: HashMap<String, String>,
}

impl Runner for AgentCommand {
    fn run(&self, args: &[&str]) -> Result<Output> {
        // Installing a plugin or a skill is a few file writes; anything longer has stalled.
        run(&self.executable, args, &self.env, Duration::from_secs(60))
    }
}

// ---------------------------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------------------------

pub const MARKETPLACE: &str = "qubit-for-mac";
pub const PLUGIN_ID: &str = "qubit@qubit-for-mac";

/// Qubit in Claude Code: a plugin holding the skill, installed from a marketplace folder inside
/// the app. Claude Code reads such a plugin in place, so an app update is a plugin update.
pub struct ClaudePlugin {
    pub marketplace: PathBuf,
    pub command: Box<dyn Runner>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedPlugin {
    id: String,
    #[serde(default = "yes")]
    enabled: bool,
    read_from_folder: Option<String>,
}

fn yes() -> bool {
    true
}

fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

impl ClaudePlugin {
    fn plugin_folder(&self) -> PathBuf {
        self.marketplace.join("qubit")
    }
}

impl Integration for ClaudePlugin {
    fn state(&self) -> Result<State> {
        let out = self.command.succeed(&["plugin", "list", "--json"])?;
        let listed: Vec<ListedPlugin> = serde_json::from_str(out.stdout.trim())
            .map_err(|e| anyhow!("claude plugin list said something unexpected: {e}"))?;
        let Some(p) = listed.into_iter().find(|p| p.id == PLUGIN_ID) else {
            return Ok(State::Absent);
        };
        // Turned off in Claude Code is the owner's answer, and stays theirs.
        if !p.enabled {
            return Ok(State::Kept);
        }
        let reads_this_copy = p
            .read_from_folder
            .is_some_and(|f| same_path(Path::new(&f), &self.plugin_folder()));
        Ok(if reads_this_copy { State::Current } else { State::Outdated })
    }

    /// The marketplace is registered again each time, so one a moved copy of Qubit left is replaced.
    fn install(&self) -> Result<()> {
        let _ = self.command.run(&["plugin", "uninstall", PLUGIN_ID]);
        let _ = self.command.run(&["plugin", "marketplace", "remove", MARKETPLACE]);
        let folder = self.marketplace.to_string_lossy().to_string();
        self.command.succeed(&["plugin", "marketplace", "add", &folder])?;
        self.command.succeed(&["plugin", "install", PLUGIN_ID, "--scope", "user"])?;
        Ok(())
    }

    fn remove(&self) -> Result<()> {
        self.command.succeed(&["plugin", "uninstall", PLUGIN_ID])?;
        let _ = self.command.run(&["plugin", "marketplace", "remove", MARKETPLACE]);
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------------------------

/// A skill as a folder Qubit copies into Codex's own skills folder.
pub struct CopiedSkill {
    pub agent: AgentKind,
    pub name: String,
    pub shipped: PathBuf,
    pub installed: PathBuf,
    pub records: Records,
}

/// Codex's personal skills, under `$CODEX_HOME` when the owner has moved it.
pub fn codex_skills(env: &HashMap<String, String>, home: &Path) -> PathBuf {
    env.get("CODEX_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
        .join("skills")
}

impl Integration for CopiedSkill {
    fn state(&self) -> Result<State> {
        Ok(folder_state(
            digest(&self.installed).as_deref(),
            digest(&self.shipped).as_deref(),
            self.records.digest(self.agent, &self.name).as_deref(),
        ))
    }

    fn install(&self) -> Result<()> {
        if self.installed.exists() {
            std::fs::remove_dir_all(&self.installed)?;
        }
        copy_dir(&self.shipped, &self.installed)?;
        self.records.record(self.agent, &self.name, digest(&self.installed))
    }

    fn remove(&self) -> Result<()> {
        std::fs::remove_dir_all(&self.installed)?;
        self.records.record(self.agent, &self.name, None)
    }
}

// ---------------------------------------------------------------------------------------------
// Muse
// ---------------------------------------------------------------------------------------------

/// A skill in Muse, installed and removed with `muse skills`. Qubit reads the folder Muse put it
/// in to tell whether it is still as installed.
pub struct MuseSkill {
    pub name: String,
    pub shipped: PathBuf,
    pub installed: PathBuf,
    pub command: Box<dyn Runner>,
    pub records: Records,
}

/// Where `muse skills install --scope user` puts skills.
pub fn muse_skills(env: &HashMap<String, String>, home: &Path) -> PathBuf {
    env.get("XDG_CONFIG_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("muse/skills")
}

impl Integration for MuseSkill {
    fn state(&self) -> Result<State> {
        Ok(folder_state(
            digest(&self.installed).as_deref(),
            digest(&self.shipped).as_deref(),
            self.records.digest(AgentKind::Muse, &self.name).as_deref(),
        ))
    }

    /// `--force` replaces the copy an earlier Qubit installed; `state` has ruled out the owner's.
    fn install(&self) -> Result<()> {
        let path = self.shipped.to_string_lossy().to_string();
        self.command
            .succeed(&["skills", "install", &path, "--scope", "user", "--name", &self.name, "--force", "--json"])?;
        self.records.record(AgentKind::Muse, &self.name, digest(&self.installed))
    }

    fn remove(&self) -> Result<()> {
        self.command.succeed(&["skills", "uninstall", &self.name, "--json"])?;
        self.records.record(AgentKind::Muse, &self.name, None)
    }
}

// ---------------------------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------------------------

/// Where this copy of Qubit keeps what it adds to agents, and where each agent keeps its own.
#[derive(Clone, Debug)]
pub struct Surroundings {
    /// `Contents/Resources/agents`: `claude/` (the marketplace) and `skills/<name>/`.
    pub resources: PathBuf,
    pub env: HashMap<String, String>,
    pub home: PathBuf,
    pub records: Records,
}

impl Surroundings {
    pub fn skills(&self) -> PathBuf {
        self.resources.join("skills")
    }

    /// The skills this copy ships, by folder name.
    pub fn shipped(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.skills())
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// What this copy ships, and what an earlier one installed that it no longer does.
    fn names(&self, agent: AgentKind) -> Vec<String> {
        let mut all = self.shipped();
        for n in self.records.names(agent) {
            if !all.contains(&n) {
                all.push(n);
            }
        }
        all.sort();
        all
    }
}

/// One piece, and whether this copy still offers it (one it no longer ships is only removed).
pub struct Planned {
    pub integration: Box<dyn Integration>,
    pub offered: bool,
}

pub fn plan(agent: AgentKind, executable: &Path, s: &Surroundings) -> Vec<Planned> {
    let command = || -> Box<dyn Runner> {
        Box::new(AgentCommand { executable: executable.to_path_buf(), env: s.env.clone() })
    };
    let shipped = s.shipped();
    match agent {
        AgentKind::ClaudeCode => vec![Planned {
            integration: Box::new(ClaudePlugin { marketplace: s.resources.join("claude"), command: command() }),
            offered: true,
        }],
        AgentKind::Codex => {
            let dir = codex_skills(&s.env, &s.home);
            s.names(agent)
                .into_iter()
                .map(|name| Planned {
                    offered: shipped.contains(&name),
                    integration: Box::new(CopiedSkill {
                        agent,
                        shipped: s.skills().join(&name),
                        installed: dir.join(&name),
                        records: s.records.clone(),
                        name,
                    }),
                })
                .collect()
        }
        AgentKind::Muse => {
            let dir = muse_skills(&s.env, &s.home);
            s.names(agent)
                .into_iter()
                .map(|name| Planned {
                    offered: shipped.contains(&name),
                    integration: Box::new(MuseSkill {
                        shipped: s.skills().join(&name),
                        installed: dir.join(&name),
                        command: command(),
                        records: s.records.clone(),
                        name,
                    }),
                })
                .collect()
        }
    }
}

/// Brings one agent to the owner's choice, piece by piece, and says the whole of what happened.
pub fn reconcile_plan(plan: &[Planned], chosen: bool) -> Outcome {
    let outcomes: Vec<Outcome> = plan.iter().map(|p| reconcile(p.integration.as_ref(), chosen && p.offered)).collect();
    Outcome::combined(&outcomes)
}

/// How an agent stands without changing anything: the combined state of its pieces.
pub fn plan_state(plan: &[Planned]) -> Result<State> {
    let mut states = Vec::new();
    for p in plan.iter().filter(|p| p.offered) {
        states.push(p.integration.state()?);
    }
    Ok(if states.is_empty() || states.iter().all(|s| *s == State::Absent) {
        State::Absent
    } else if states.contains(&State::Kept) {
        State::Kept
    } else if states.iter().all(|s| *s == State::Current) {
        State::Current
    } else {
        State::Outdated
    })
}

// ---------------------------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------------------------

const PATH_MARKER: &str = "__QUBIT_PATH__";

fn extract_path(output: &str) -> Option<String> {
    let parts: Vec<&str> = output.split(PATH_MARKER).collect();
    (parts.len() >= 3 && !parts[1].is_empty()).then(|| parts[1].to_string())
}

/// An app inherits launchd's bare `PATH`, not the one the owner's terminal has, so agents are
/// looked up on the `PATH` their login shell builds: the interactive login shell's (where
/// `~/.zshrc` adds Homebrew and version managers), then the plain login shell's, then ours.
/// On Windows the app's `PATH` is already the user's: no login shell to ask.
pub fn login_shell_path(env: &HashMap<String, String>) -> String {
    // In the browser (wasm) there is no shell to ask, nor threads to ask it on.
    if cfg!(any(windows, target_arch = "wasm32")) {
        return env.get("PATH").or_else(|| env.get("Path")).cloned().unwrap_or_default();
    }
    let inherited = env.get("PATH").cloned().unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let shell = PathBuf::from(env.get("SHELL").cloned().unwrap_or_else(|| "/bin/zsh".into()));
    let script = format!("printf '{PATH_MARKER}%s{PATH_MARKER}' \"$PATH\"");
    let ask = |args: Vec<String>| {
        let shell = shell.clone();
        let env = env.clone();
        std::thread::spawn(move || {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run(&shell, &refs, &env, Duration::from_secs(10)).ok().and_then(|o| extract_path(&o.stdout))
        })
    };
    let interactive = ask(vec!["-i".into(), "+m".into(), "-l".into(), "-c".into(), script.clone()]);
    let login = ask(vec!["-l".into(), "-c".into(), script]);
    interactive
        .join()
        .ok()
        .flatten()
        .or_else(|| login.join().ok().flatten())
        .unwrap_or(inherited)
}

#[cfg(unix)]
pub fn locate(name: &str, path: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    path.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join(name)).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// The browser (wasm) has no programs to find.
#[cfg(not(any(unix, windows)))]
pub fn locate(_name: &str, _path: &str) -> Option<PathBuf> {
    None
}

/// `name` on `path` (`;`-separated) with each of `PATHEXT`'s extensions (`claude.exe`, `codex.cmd`).
#[cfg(windows)]
pub fn locate(name: &str, path: &str) -> Option<PathBuf> {
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let exts: Vec<String> = exts.split(';').filter(|e| !e.is_empty()).map(|e| e.to_ascii_lowercase()).collect();
    path.split(';').filter(|d| !d.is_empty()).find_map(|d| {
        exts.iter()
            .map(|e| Path::new(d.trim_matches('"')).join(format!("{name}{e}")))
            .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file()))
    })
}

/// Each agent and where its command is, when it's installed.
pub fn detect(env: &HashMap<String, String>) -> (String, Vec<(AgentKind, Option<PathBuf>)>) {
    let path = login_shell_path(env);
    let found = AgentKind::ALL.iter().map(|k| (*k, locate(k.executable(), &path))).collect();
    (path, found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A fake `claude`: answers `plugin list --json` from `listed`, records every call.
    struct FakeClaude {
        listed: Arc<Mutex<String>>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Runner for FakeClaude {
        fn run(&self, args: &[&str]) -> Result<Output> {
            self.calls.lock().unwrap().push(args.join(" "));
            let stdout = if args == ["plugin", "list", "--json"] { self.listed.lock().unwrap().clone() } else { String::new() };
            Ok(Output { code: Some(0), stdout, stderr: String::new() })
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn digest_covers_paths_and_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        assert_eq!(digest(&a), None);
        write(&a.join("SKILL.md"), "hi");
        write(&a.join("refs/x.md"), "x");
        copy_dir(&a, &b).unwrap();
        assert_eq!(digest(&a), digest(&b));
        write(&b.join("refs/x.md"), "y");
        assert_ne!(digest(&a), digest(&b));
        std::fs::rename(b.join("refs/x.md"), b.join("refs/z.md")).unwrap();
        write(&b.join("refs/z.md"), "x");
        assert_ne!(digest(&a), digest(&b), "a renamed file is a different skill");
    }

    #[test]
    fn folder_states() {
        assert_eq!(folder_state(None, Some("s"), None), State::Absent);
        assert_eq!(folder_state(Some("s"), Some("s"), Some("s")), State::Current);
        assert_eq!(folder_state(Some("old"), Some("new"), Some("old")), State::Outdated);
        assert_eq!(folder_state(Some("old"), None, Some("old")), State::Outdated, "no longer shipped");
        assert_eq!(folder_state(Some("edited"), Some("s"), Some("s")), State::Kept);
        assert_eq!(folder_state(Some("s"), Some("s"), None), State::Kept, "never installed by Qubit");
    }

    #[test]
    fn copied_skill_installs_updates_keeps_edits_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let shipped = dir.path().join("app/skills/qubit");
        let installed = dir.path().join("codex/skills/qubit");
        let records = Records::new(dir.path().join("records.json"));
        write(&shipped.join("SKILL.md"), "v1");
        let skill = CopiedSkill {
            agent: AgentKind::Codex,
            name: "qubit".into(),
            shipped: shipped.clone(),
            installed: installed.clone(),
            records: records.clone(),
        };

        assert_eq!(reconcile(&skill, false), Outcome::Unchanged);
        assert_eq!(reconcile(&skill, true), Outcome::Installed);
        assert_eq!(std::fs::read_to_string(installed.join("SKILL.md")).unwrap(), "v1");
        assert_eq!(reconcile(&skill, true), Outcome::Unchanged);

        // A new copy of the app ships v2: Qubit's own copy updates.
        write(&shipped.join("SKILL.md"), "v2");
        assert_eq!(skill.state().unwrap(), State::Outdated);
        assert_eq!(reconcile(&skill, true), Outcome::Updated);
        assert_eq!(std::fs::read_to_string(installed.join("SKILL.md")).unwrap(), "v2");

        // The owner edits it: theirs from now on, neither updated nor removed.
        write(&installed.join("SKILL.md"), "mine");
        write(&shipped.join("SKILL.md"), "v3");
        assert_eq!(reconcile(&skill, true), Outcome::Kept);
        assert_eq!(reconcile(&skill, false), Outcome::Kept);
        assert_eq!(std::fs::read_to_string(installed.join("SKILL.md")).unwrap(), "mine");

        // Back to Qubit's copy, then unwanted: removed and forgotten.
        write(&installed.join("SKILL.md"), "v2");
        assert_eq!(reconcile(&skill, false), Outcome::Removed);
        assert!(!installed.exists());
        assert_eq!(records.digest(AgentKind::Codex, "qubit"), None);
    }

    #[test]
    fn a_skill_no_longer_shipped_is_removed_not_offered() {
        let dir = tempfile::tempdir().unwrap();
        let res = dir.path().join("app");
        write(&res.join("skills/qubit/SKILL.md"), "v1");
        let home = dir.path().join("home");
        let s = Surroundings {
            resources: res.clone(),
            env: HashMap::new(),
            home: home.clone(),
            records: Records::new(dir.path().join("records.json")),
        };
        // An earlier copy installed "old-skill".
        let old = home.join(".codex/skills/old-skill");
        write(&old.join("SKILL.md"), "old");
        s.records.record(AgentKind::Codex, "old-skill", digest(&old)).unwrap();

        let p = plan(AgentKind::Codex, Path::new("/usr/bin/true"), &s);
        assert_eq!(p.len(), 2);
        assert_eq!(reconcile_plan(&p, true), Outcome::Installed);
        assert!(home.join(".codex/skills/qubit/SKILL.md").exists());
        assert!(!old.exists(), "Qubit's own copy of a dropped skill goes");
        assert_eq!(plan_state(&plan(AgentKind::Codex, Path::new("/usr/bin/true"), &s)).unwrap(), State::Current);
    }

    #[test]
    fn codex_home_is_honoured() {
        let env: HashMap<String, String> = [("CODEX_HOME".to_string(), "/custom".to_string())].into();
        assert_eq!(codex_skills(&env, Path::new("/h")), Path::new("/custom/skills"));
        assert_eq!(codex_skills(&HashMap::new(), Path::new("/h")), Path::new("/h/.codex/skills"));
        assert_eq!(muse_skills(&HashMap::new(), Path::new("/h")), Path::new("/h/.config/muse/skills"));
    }

    #[test]
    fn claude_plugin_states_and_install_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let market = dir.path().join("agents/claude");
        std::fs::create_dir_all(market.join("qubit")).unwrap();
        let listed = Arc::new(Mutex::new("[]".to_string()));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let plugin = ClaudePlugin {
            marketplace: market.clone(),
            command: Box::new(FakeClaude { listed: listed.clone(), calls: calls.clone() }),
        };
        assert_eq!(plugin.state().unwrap(), State::Absent);
        assert_eq!(reconcile(&plugin, true), Outcome::Installed);
        let c = calls.lock().unwrap().clone();
        assert!(c.contains(&format!("plugin marketplace add {}", market.display())));
        assert!(c.contains(&"plugin install qubit@qubit-for-mac --scope user".to_string()));

        let row = |folder: &Path, enabled: bool| {
            format!(
                r#"[{{"id":"qubit@qubit-for-mac","enabled":{enabled},"readFromFolder":{}}}]"#,
                serde_json::to_string(&folder.display().to_string()).unwrap()
            )
        };
        *listed.lock().unwrap() = row(&market.join("qubit"), true);
        assert_eq!(plugin.state().unwrap(), State::Current);
        *listed.lock().unwrap() = row(Path::new("/Applications/Old Qubit.app/x"), true);
        assert_eq!(plugin.state().unwrap(), State::Outdated);
        *listed.lock().unwrap() = row(&market.join("qubit"), false);
        assert_eq!(plugin.state().unwrap(), State::Kept, "turned off by the owner");
        assert_eq!(reconcile(&plugin, false), Outcome::Kept);
    }

    #[test]
    fn combined_outcome_prefers_failures_then_changes() {
        use Outcome::*;
        assert_eq!(Outcome::combined(&[Unchanged, Installed, Kept]), Installed);
        assert_eq!(Outcome::combined(&[Unchanged, Kept]), Kept);
        assert_eq!(Outcome::combined(&[Installed, Failed("x".into())]), Failed("x".into()));
        assert_eq!(Outcome::combined(&[]), Unchanged);
    }

    #[test]
    fn path_markers_cut_shell_banners() {
        assert_eq!(extract_path("motd\n__QUBIT_PATH__/a:/b__QUBIT_PATH__"), Some("/a:/b".into()));
        assert_eq!(extract_path("nothing"), None);
        assert_eq!(extract_path("__QUBIT_PATH____QUBIT_PATH__"), None);
    }
}
