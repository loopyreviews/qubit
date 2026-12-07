//! Who may do what: agent access on or off, and per host and per Kubernetes context an access
//! level (Off, Ask, Allow), with Kubernetes split into reading and writing. Stored on this Mac
//! only (`agents.json` in the data folder), never synced: it is about this Mac's agents.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
// std's on native; the browser's clock on wasm, where std's `SystemTime::now()` panics.
use web_time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Off,
    #[default]
    Ask,
    Allow,
}

impl Access {
    pub const ALL: [Access; 3] = [Access::Off, Access::Ask, Access::Allow];

    pub fn label(self) -> &'static str {
        match self {
            Access::Off => "Off",
            Access::Ask => "Ask",
            Access::Allow => "Allow",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KubeAccess {
    pub read: Access,
    pub write: Access,
}

impl Default for KubeAccess {
    /// Reading a cluster is allowed; anything that changes it, or reveals a Secret, asks.
    fn default() -> Self {
        Self { read: Access::Allow, write: Access::Ask }
    }
}

/// What a request touches, as the policy sees it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// A vault host, by item id.
    Host(String),
    Kube { context: String, write: bool },
}

impl Target {
    /// The key an "Allow for 1 hour" answer is remembered under.
    fn grant_key(&self) -> String {
        match self {
            Target::Host(id) => format!("host/{id}"),
            Target::Kube { context, write } => {
                format!("kube/{context}/{}", if *write { "write" } else { "read" })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// A person answers in the app first.
    Ask,
    Deny(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    /// Agent access at all. Off refuses every request but `status`.
    pub enabled: bool,
    /// For hosts without their own level.
    pub default_host: Access,
    /// For contexts without their own levels.
    pub default_kube: KubeAccess,
    /// Vault host item id → level.
    pub hosts: BTreeMap<String, Access>,
    /// Kube context name → levels.
    pub contexts: BTreeMap<String, KubeAccess>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: true,
            default_host: Access::Ask,
            default_kube: KubeAccess::default(),
            hosts: BTreeMap::new(),
            contexts: BTreeMap::new(),
        }
    }
}

impl Policy {
    pub fn host(&self, id: &str) -> Access {
        self.hosts.get(id).copied().unwrap_or(self.default_host)
    }

    pub fn context(&self, name: &str) -> KubeAccess {
        self.contexts.get(name).copied().unwrap_or(self.default_kube)
    }

    pub fn level(&self, target: &Target) -> Access {
        match target {
            Target::Host(id) => self.host(id),
            Target::Kube { context, write } => {
                let a = self.context(context);
                if *write { a.write } else { a.read }
            }
        }
    }

    /// The answer for one request, before any person is asked. A standing "Allow for 1 hour"
    /// from `grants` turns Ask into Allow for that agent and target; it never overrides Off.
    pub fn decide(&self, agent: &str, target: &Target, grants: &Grants, now: SystemTime) -> Decision {
        if !self.enabled {
            return Decision::Deny("Agent access is turned off in Qubit (Settings → Agents).".into());
        }
        match self.level(target) {
            Access::Off => Decision::Deny(match target {
                Target::Host(_) => "Agents can't use this host. Its access is Off in Qubit.".into(),
                Target::Kube { write: false, .. } => {
                    "Agents can't read this context. Its read access is Off in Qubit.".into()
                }
                Target::Kube { write: true, .. } => {
                    "Agents can't change this context. Its write access is Off in Qubit.".into()
                }
            }),
            Access::Allow => Decision::Allow,
            Access::Ask if grants.covers(agent, target, now) => Decision::Allow,
            Access::Ask => Decision::Ask,
        }
    }

    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("agents.json")
    }

    /// The saved policy, or the default when there is none (or it can't be read).
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(Self::path(data_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

/// A person's answer to an approval prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Once,
    ForAnHour,
    Deny,
}

impl Answer {
    pub fn allows(self) -> bool {
        !matches!(self, Answer::Deny)
    }
}

pub const GRANT_TTL: Duration = Duration::from_secs(3600);

/// "Allow for 1 hour" answers, kept in memory only: a restart of the app forgets them.
#[derive(Clone, Debug, Default)]
pub struct Grants {
    until: BTreeMap<(String, String), SystemTime>,
}

impl Grants {
    pub fn grant(&mut self, agent: &str, target: &Target, now: SystemTime) {
        self.until.insert((agent.to_string(), target.grant_key()), now + GRANT_TTL);
    }

    pub fn covers(&self, agent: &str, target: &Target, now: SystemTime) -> bool {
        self.until
            .get(&(agent.to_string(), target.grant_key()))
            .is_some_and(|until| *until > now)
    }

    /// Forget every standing grant (access turned off, or a level lowered).
    pub fn clear(&mut self) {
        self.until.clear();
    }

    pub fn active(&self, now: SystemTime) -> usize {
        self.until.values().filter(|u| **u > now).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Target {
        Target::Host("h1".into())
    }
    fn read() -> Target {
        Target::Kube { context: "prod".into(), write: false }
    }
    fn write() -> Target {
        Target::Kube { context: "prod".into(), write: true }
    }

    #[test]
    fn defaults_read_freely_and_ask_before_changes() {
        let p = Policy::default();
        let g = Grants::default();
        let now = SystemTime::now();
        assert!(p.enabled);
        assert_eq!(p.decide("claude", &read(), &g, now), Decision::Allow);
        assert_eq!(p.decide("claude", &write(), &g, now), Decision::Ask);
        assert_eq!(p.decide("claude", &host(), &g, now), Decision::Ask);
    }

    #[test]
    fn off_denies_and_wins_over_grants() {
        let mut p = Policy::default();
        let mut g = Grants::default();
        let now = SystemTime::now();
        g.grant("claude", &host(), now);
        p.hosts.insert("h1".into(), Access::Off);
        assert!(matches!(p.decide("claude", &host(), &g, now), Decision::Deny(_)));
        p.contexts.insert("prod".into(), KubeAccess { read: Access::Off, write: Access::Allow });
        assert!(matches!(p.decide("claude", &read(), &g, now), Decision::Deny(m) if m.contains("read")));
        assert_eq!(p.decide("claude", &write(), &g, now), Decision::Allow);
        p.enabled = false;
        assert!(matches!(p.decide("claude", &write(), &g, now), Decision::Deny(m) if m.contains("turned off")));
    }

    #[test]
    fn an_hour_grant_is_per_agent_and_target_and_expires() {
        let p = Policy::default();
        let mut g = Grants::default();
        let now = SystemTime::now();
        g.grant("claude", &write(), now);
        assert_eq!(p.decide("claude", &write(), &g, now), Decision::Allow);
        assert_eq!(p.decide("codex", &write(), &g, now), Decision::Ask, "another agent still asks");
        assert_eq!(p.decide("claude", &host(), &g, now), Decision::Ask, "another target still asks");
        let other = Target::Kube { context: "staging".into(), write: true };
        assert_eq!(p.decide("claude", &other, &g, now), Decision::Ask);
        let later = now + GRANT_TTL + Duration::from_secs(1);
        assert_eq!(p.decide("claude", &write(), &g, later), Decision::Ask, "expired");
        assert_eq!(g.active(now), 1);
        g.clear();
        assert_eq!(g.active(now), 0);
    }

    #[test]
    fn saves_and_loads_and_tolerates_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Policy::load(dir.path()), Policy::default());
        let mut p = Policy::default();
        p.hosts.insert("h1".into(), Access::Allow);
        p.contexts.insert("kind".into(), KubeAccess { read: Access::Allow, write: Access::Allow });
        p.save(dir.path()).unwrap();
        assert_eq!(Policy::load(dir.path()), p);
        std::fs::write(Policy::path(dir.path()), br#"{"enabled": false}"#).unwrap();
        let partial = Policy::load(dir.path());
        assert!(!partial.enabled);
        assert_eq!(partial.default_kube, KubeAccess::default());
    }
}
