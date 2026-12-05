//! Which agent a `qubit` command runs under: `--agent <name>`, else what the environment says
//! (each agent sets its own variables for the commands it runs), else "Terminal".

use crate::proto::Caller;
use std::collections::HashMap;

/// The agents Qubit installs itself into and knows by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Muse,
}

impl AgentKind {
    pub const ALL: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Muse];

    pub fn id(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Muse => "muse",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Muse => "Muse",
        }
    }

    /// The command on the login shell's `PATH`.
    pub fn executable(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Muse => "muse",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().replace([' ', '_'], "-").as_str() {
            "claude" | "claude-code" | "claudecode" => Some(AgentKind::ClaudeCode),
            "codex" | "openai-codex" => Some(AgentKind::Codex),
            "muse" | "meta-muse" => Some(AgentKind::Muse),
            _ => None,
        }
    }

    /// Variables the agent sets for the commands it runs, and not ones a person exports for it
    /// (`CODEX_HOME`, API keys), which would mislabel a plain terminal.
    fn markers(self) -> &'static [&'static str] {
        match self {
            AgentKind::ClaudeCode => &["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT"],
            AgentKind::Codex => &[
                "CODEX_THREAD_ID",
                "CODEX_SANDBOX",
                "CODEX_SANDBOX_NETWORK_DISABLED",
                "CODEX_SESSION_ID",
            ],
            AgentKind::Muse => &["MUSE_CURRENT_SESSION_LOG", "MUSE_SESSION_ID", "MUSE_SESSIONS"],
        }
    }
}

pub const TERMINAL_ID: &str = "terminal";

/// `(id, display name)` for the caller.
pub fn identify(explicit: Option<&str>, env: &HashMap<String, String>) -> (String, String) {
    if let Some(name) = explicit.map(str::trim).filter(|n| !n.is_empty()) {
        return match AgentKind::from_id(name) {
            Some(kind) => (kind.id().into(), kind.name().into()),
            None => {
                let clean: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
                (clean.to_ascii_lowercase(), clean)
            }
        };
    }
    for kind in AgentKind::ALL {
        if kind.markers().iter().any(|m| env.get(*m).is_some_and(|v| !v.is_empty())) {
            return (kind.id().into(), kind.name().into());
        }
    }
    (TERMINAL_ID.into(), "Terminal".into())
}

pub fn caller(explicit: Option<&str>) -> Caller {
    let env: HashMap<String, String> = std::env::vars().collect();
    let (id, name) = identify(explicit, &env);
    Caller {
        id,
        name,
        pid: std::process::id(),
        cwd: std::env::current_dir().ok().map(|d| d.display().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn explicit_name_wins_and_normalises() {
        let e = env(&[("CLAUDECODE", "1")]);
        assert_eq!(identify(Some("codex"), &e), ("codex".into(), "Codex".into()));
        assert_eq!(identify(Some("Claude Code"), &e), ("claude".into(), "Claude Code".into()));
        assert_eq!(identify(Some("Cursor"), &e), ("cursor".into(), "Cursor".into()));
        assert_eq!(identify(Some("  "), &e).0, "claude");
    }

    #[test]
    fn detects_each_agent_from_its_own_variables() {
        assert_eq!(identify(None, &env(&[("CLAUDECODE", "1")])).1, "Claude Code");
        assert_eq!(identify(None, &env(&[("CODEX_THREAD_ID", "t")])).1, "Codex");
        assert_eq!(identify(None, &env(&[("CODEX_SANDBOX", "seatbelt")])).1, "Codex");
        assert_eq!(identify(None, &env(&[("MUSE_CURRENT_SESSION_LOG", "/x")])).1, "Muse");
    }

    #[test]
    fn exported_config_variables_are_not_an_agent() {
        let e = env(&[("CODEX_HOME", "/x"), ("CODEX_API_KEY", "k"), ("PATH", "/bin")]);
        assert_eq!(identify(None, &e), ("terminal".into(), "Terminal".into()));
    }
}
