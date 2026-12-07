//! k9s-compatible plugins and hotkeys.
//!
//! Reads k9s's `plugins.yaml` / `hotkeys.yaml` (from `$K9S_CONFIG_DIR`, `$XDG_CONFIG_HOME/k9s`,
//! `~/.config/k9s` and k9s's macOS default `~/Library/Application Support/k9s`, plus each
//! location's `plugins/` directory) and Qubit's own `~/.config/qubit/plugins.yaml` and
//! `~/.config/qubit/hotkeys.yaml` in the same format. Qubit's own entries win over k9s's on a
//! name clash. Also resolves k9s plugin variables (`$NAMESPACE`, `$NAME`, `$COL-STATUS`…).

use crate::types::ResourceKind;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(target_arch = "wasm32")]
pub use crate::remote::web::plugins::*;

/// Where a plugin or hotkey was defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ConfigSource {
    K9s,
    Qubit,
}

impl ConfigSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::K9s => "k9s",
            Self::Qubit => "Qubit",
        }
    }
}

/// One k9s plugin entry.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Plugin {
    pub name: String,
    pub shortcut: Option<Shortcut>,
    pub shortcut_label: String,
    pub description: String,
    pub scopes: Vec<String>,
    pub command: String,
    pub args: Vec<String>,
    pub background: bool,
    pub confirm: bool,
    pub dangerous: bool,
    pub overwrite_output: bool,
    pub source: ConfigSource,
    pub path: PathBuf,
}

impl Plugin {
    /// Whether this plugin applies to `kind` (or the k9s `containers` view when `container` is set).
    pub fn applies_to(&self, kind: ResourceKind, container_view: bool) -> bool {
        self.scopes.iter().any(|s| {
            let s = normalize_scope(s);
            s == "all"
                || (container_view && (s == "containers" || s == "container" || s == "co"))
                || kind_scope_names(kind).contains(&s.as_str())
        })
    }

    /// Menu label: the description, else the name.
    pub fn title(&self) -> &str {
        if self.description.trim().is_empty() {
            &self.name
        } else {
            self.description.trim()
        }
    }
}

/// A k9s hotkey: a key that jumps to a view.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Hotkey {
    pub name: String,
    pub shortcut: Option<Shortcut>,
    pub shortcut_label: String,
    pub description: String,
    pub command: String,
    pub source: ConfigSource,
}

/// What a hotkey's `command` resolves to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyTarget {
    /// A resource view, optionally scoped to a namespace (`None` = all namespaces).
    View { kind: ResourceKind, namespace: Option<Option<String>> },
    /// A kubeconfig context by name (`ctx <name>`).
    Context(String),
    Unknown(String),
}

/// A parsed key chord (`Ctrl-L`, `Shift-D`, `a`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
    /// Lower-case key name as GPUI reports it (`"l"`, `"1"`, `"f5"`, `"enter"`).
    pub key: String,
}

impl Shortcut {
    /// Parse a k9s shortcut string. Accepts `Ctrl-L`, `ctrl+l`, `Shift-D`, `Alt-1`, `Cmd-K`, `a`.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut sc = Shortcut { ctrl: false, shift: false, alt: false, cmd: false, key: String::new() };
        // Split on '-' or '+' but keep a trailing '-' / '+' as the key itself.
        let mut parts: Vec<&str> = Vec::new();
        let mut start = 0;
        let bytes = raw.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if (b == b'-' || b == b'+') && i > start && i + 1 < bytes.len() {
                parts.push(&raw[start..i]);
                start = i + 1;
            }
        }
        parts.push(&raw[start..]);
        let (key, mods) = parts.split_last()?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => sc.ctrl = true,
                "shift" => sc.shift = true,
                "alt" | "opt" | "option" | "meta" => sc.alt = true,
                "cmd" | "command" | "super" | "platform" => sc.cmd = true,
                _ => return None,
            }
        }
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        // A bare upper-case letter means Shift + letter, as in k9s (`D` == `Shift-D`).
        if key.chars().count() == 1 {
            let ch = key.chars().next()?;
            if ch.is_ascii_uppercase() && mods.is_empty() {
                sc.shift = true;
            }
            sc.key = ch.to_ascii_lowercase().to_string();
        } else {
            sc.key = match key.to_ascii_lowercase().as_str() {
                "esc" => "escape".into(),
                "return" => "enter".into(),
                "del" => "delete".into(),
                "pgup" => "pageup".into(),
                "pgdn" => "pagedown".into(),
                other => other.into(),
            };
        }
        Some(sc)
    }

    /// Does a key press match? `key` is GPUI's lower-case key, modifiers as pressed.
    pub fn matches(&self, key: &str, ctrl: bool, shift: bool, alt: bool, cmd: bool) -> bool {
        self.key.eq_ignore_ascii_case(key)
            && self.ctrl == ctrl
            && self.shift == shift
            && self.alt == alt
            && self.cmd == cmd
    }

    /// Display label in macOS style (`⌃L`, `⇧D`, `A`).
    pub fn display(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push('⌃');
        }
        if self.alt {
            s.push('⌥');
        }
        if self.shift {
            s.push('⇧');
        }
        if self.cmd {
            s.push('⌘');
        }
        if self.key.chars().count() == 1 {
            s.push_str(&self.key.to_ascii_uppercase());
        } else {
            let mut c = self.key.chars();
            if let Some(f) = c.next() {
                s.push(f.to_ascii_uppercase());
                s.push_str(c.as_str());
            }
        }
        s
    }
}

// ---------- YAML shapes ----------

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawPlugin {
    #[serde(default)]
    short_cut: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    command: String,
    #[serde(default)]
    args: Vec<serde_yaml::Value>,
    #[serde(default)]
    background: bool,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    dangerous: bool,
    #[serde(default)]
    overwrite_output: bool,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawHotkey {
    #[serde(default)]
    short_cut: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    command: String,
}

fn yaml_scalar(v: &serde_yaml::Value) -> Option<String> {
    match v {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        serde_yaml::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn plugin_from_raw(name: &str, raw: RawPlugin, source: ConfigSource, path: &Path) -> Option<Plugin> {
    if raw.command.trim().is_empty() {
        return None;
    }
    Some(Plugin {
        name: name.to_string(),
        shortcut: Shortcut::parse(&raw.short_cut),
        shortcut_label: raw.short_cut.trim().to_string(),
        description: raw.description,
        scopes: raw.scopes,
        command: raw.command.trim().to_string(),
        args: raw.args.iter().filter_map(yaml_scalar).collect(),
        background: raw.background,
        confirm: raw.confirm,
        dangerous: raw.dangerous,
        overwrite_output: raw.overwrite_output,
        source,
        path: path.to_path_buf(),
    })
}

/// Parse a plugins file. Accepts k9s's `plugins:` map, a bare map of plugins, or (for files in a
/// `plugins/` directory) one plugin per file named after the file.
pub fn parse_plugins(text: &str, source: ConfigSource, path: &Path) -> Result<Vec<Plugin>, String> {
    let doc: serde_yaml::Value = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let map = match &doc {
        serde_yaml::Value::Mapping(m) => m,
        serde_yaml::Value::Null => return Ok(out),
        _ => return Err("expected a map of plugins".into()),
    };
    let plugins_key = serde_yaml::Value::String("plugins".into());
    let inner = match map.get(&plugins_key) {
        Some(serde_yaml::Value::Mapping(m)) => m.clone(),
        Some(serde_yaml::Value::Null) => return Ok(out),
        Some(_) => return Err("`plugins` must be a map".into()),
        None => {
            // A single plugin per file (k9s `plugins/<name>.yaml`).
            if map.contains_key(serde_yaml::Value::String("command".into())) {
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("plugin")
                    .to_string();
                let raw: RawPlugin =
                    serde_yaml::from_value(doc.clone()).map_err(|e| format!("{name}: {e}"))?;
                if let Some(p) = plugin_from_raw(&name, raw, source, path) {
                    out.push(p);
                }
                return Ok(out);
            }
            map.clone()
        }
    };
    for (k, v) in inner {
        let Some(name) = yaml_scalar(&k) else { continue };
        let raw: RawPlugin = serde_yaml::from_value(v).map_err(|e| format!("{name}: {e}"))?;
        if let Some(p) = plugin_from_raw(&name, raw, source, path) {
            out.push(p);
        }
    }
    Ok(out)
}

/// Parse a hotkeys file (`hotKeys:` map, as in k9s).
pub fn parse_hotkeys(text: &str, source: ConfigSource) -> Result<Vec<Hotkey>, String> {
    let doc: serde_yaml::Value = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let map = match &doc {
        serde_yaml::Value::Mapping(m) => m,
        serde_yaml::Value::Null => return Ok(out),
        _ => return Err("expected a map".into()),
    };
    let inner = ["hotKeys", "hotkeys", "hotKey"]
        .iter()
        .find_map(|k| map.get(serde_yaml::Value::String((*k).into())))
        .cloned()
        .unwrap_or_else(|| doc.clone());
    let serde_yaml::Value::Mapping(inner) = inner else {
        return Ok(out);
    };
    for (k, v) in inner {
        let Some(name) = yaml_scalar(&k) else { continue };
        let raw: RawHotkey = serde_yaml::from_value(v).map_err(|e| format!("{name}: {e}"))?;
        if raw.command.trim().is_empty() {
            continue;
        }
        let label = if raw.short_cut.trim().is_empty() { name.clone() } else { raw.short_cut.clone() };
        out.push(Hotkey {
            name: name.clone(),
            shortcut: Shortcut::parse(&label),
            shortcut_label: label.trim().to_string(),
            description: raw.description,
            command: raw.command.trim().to_string(),
            source,
        });
    }
    Ok(out)
}

// ---------- Discovery ----------

/// Directories k9s may read its config from, most specific first, deduplicated.
pub fn k9s_config_dirs(home: &Path, xdg_config_home: Option<&Path>, k9s_config_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = k9s_config_dir {
        dirs.push(d.to_path_buf());
    }
    if let Some(x) = xdg_config_home {
        dirs.push(x.join("k9s"));
    }
    dirs.push(home.join(".config").join("k9s"));
    dirs.push(home.join("Library").join("Application Support").join("k9s"));
    let mut seen = Vec::new();
    dirs.retain(|d| {
        if seen.contains(d) {
            false
        } else {
            seen.push(d.clone());
            true
        }
    });
    dirs
}

/// Qubit's own config directory (`~/.config/qubit`).
pub fn qubit_config_dir(home: &Path) -> PathBuf {
    home.join(".config").join("qubit")
}

/// Everything read from disk: plugins, hotkeys, and any file that failed to parse.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ExtensionConfig {
    pub plugins: Vec<Plugin>,
    pub hotkeys: Vec<Hotkey>,
    pub files: Vec<PathBuf>,
    pub errors: Vec<String>,
}

impl ExtensionConfig {
    /// Plugins for a resource kind, in name order.
    pub fn plugins_for(&self, kind: ResourceKind, container_view: bool, read_only: bool) -> Vec<&Plugin> {
        self.plugins
            .iter()
            .filter(|p| p.applies_to(kind, container_view))
            .filter(|p| !(read_only && p.dangerous))
            .collect()
    }
}

/// Load from the real environment (`$HOME`, `$XDG_CONFIG_HOME`, `$K9S_CONFIG_DIR`). In the browser
/// build, what the host read at bootstrap.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_extensions() -> ExtensionConfig {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let k9s = std::env::var_os("K9S_CONFIG_DIR").map(PathBuf::from);
    load_extensions_from(&home, xdg.as_deref(), k9s.as_deref())
}

pub fn load_extensions_from(home: &Path, xdg: Option<&Path>, k9s_dir: Option<&Path>) -> ExtensionConfig {
    let mut cfg = ExtensionConfig::default();
    let mut plugins: BTreeMap<String, Plugin> = BTreeMap::new();
    let mut hotkeys: BTreeMap<String, Hotkey> = BTreeMap::new();

    let read_plugins = |path: &Path, source: ConfigSource, cfg: &mut ExtensionConfig, plugins: &mut BTreeMap<String, Plugin>| {
        let Ok(text) = std::fs::read_to_string(path) else { return };
        cfg.files.push(path.to_path_buf());
        match parse_plugins(&text, source, path) {
            Ok(list) => {
                for p in list {
                    // k9s locations: the first one wins; Qubit's own file overrides k9s.
                    let replace = match plugins.get(&p.name) {
                        None => true,
                        Some(prev) => prev.source == ConfigSource::K9s && source == ConfigSource::Qubit,
                    };
                    if replace {
                        plugins.insert(p.name.clone(), p);
                    }
                }
            }
            Err(e) => cfg.errors.push(format!("{}: {e}", path.display())),
        }
    };

    let mut sources: Vec<(PathBuf, ConfigSource)> = k9s_config_dirs(home, xdg, k9s_dir)
        .into_iter()
        .map(|d| (d, ConfigSource::K9s))
        .collect();
    sources.push((qubit_config_dir(home), ConfigSource::Qubit));

    for (dir, source) in &sources {
        read_plugins(&dir.join("plugins.yaml"), *source, &mut cfg, &mut plugins);
        read_plugins(&dir.join("plugins.yml"), *source, &mut cfg, &mut plugins);
        if let Ok(rd) = std::fs::read_dir(dir.join("plugins")) {
            let mut files: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("yaml" | "yml")))
                .collect();
            files.sort();
            for f in files {
                read_plugins(&f, *source, &mut cfg, &mut plugins);
            }
        }
        for name in ["hotkeys.yaml", "hotkeys.yml"] {
            let path = dir.join(name);
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            cfg.files.push(path.clone());
            match parse_hotkeys(&text, *source) {
                Ok(list) => {
                    for h in list {
                        let replace = match hotkeys.get(&h.name) {
                            None => true,
                            Some(prev) => prev.source == ConfigSource::K9s && *source == ConfigSource::Qubit,
                        };
                        if replace {
                            hotkeys.insert(h.name.clone(), h);
                        }
                    }
                }
                Err(e) => cfg.errors.push(format!("{}: {e}", path.display())),
            }
        }
    }
    cfg.plugins = plugins.into_values().collect();
    cfg.hotkeys = hotkeys.into_values().collect();
    cfg
}

// ---------- Scopes and aliases ----------

fn normalize_scope(s: &str) -> String {
    let s = s.trim().trim_start_matches(':').to_ascii_lowercase();
    // `apps/v1/deployments` → `deployments`
    s.rsplit('/').next().unwrap_or(&s).to_string()
}

/// Names a k9s scope or command may use for a kind: plural, singular and short names.
pub fn kind_scope_names(kind: ResourceKind) -> &'static [&'static str] {
    use ResourceKind as K;
    match kind {
        K::Pods => &["pods", "pod", "po"],
        K::Deployments => &["deployments", "deployment", "deploy", "dp"],
        K::DaemonSets => &["daemonsets", "daemonset", "ds"],
        K::StatefulSets => &["statefulsets", "statefulset", "sts"],
        K::ReplicaSets => &["replicasets", "replicaset", "rs"],
        K::Jobs => &["jobs", "job"],
        K::CronJobs => &["cronjobs", "cronjob", "cj"],
        K::Services => &["services", "service", "svc"],
        K::Ingresses => &["ingresses", "ingress", "ing"],
        K::Endpoints => &["endpoints", "endpoint", "ep"],
        K::NetworkPolicies => &["networkpolicies", "networkpolicy", "netpol", "np"],
        K::ConfigMaps => &["configmaps", "configmap", "cm"],
        K::Secrets => &["secrets", "secret", "sec"],
        K::Hpas => &["horizontalpodautoscalers", "horizontalpodautoscaler", "hpa"],
        K::Pvcs => &["persistentvolumeclaims", "persistentvolumeclaim", "pvc"],
        K::Pvs => &["persistentvolumes", "persistentvolume", "pv"],
        K::StorageClasses => &["storageclasses", "storageclass", "sc"],
        K::ServiceAccounts => &["serviceaccounts", "serviceaccount", "sa"],
        K::Roles => &["roles", "role", "ro"],
        K::ClusterRoles => &["clusterroles", "clusterrole", "cr"],
        K::RoleBindings => &["rolebindings", "rolebinding", "rb"],
        K::ClusterRoleBindings => &["clusterrolebindings", "clusterrolebinding", "crb"],
        K::Nodes => &["nodes", "node", "no"],
        K::Namespaces => &["namespaces", "namespace", "ns"],
        K::Events => &["events", "event", "ev"],
        K::HelmReleases => &["helm", "helmreleases", "releases", "hr"],
        K::Crds => &["customresourcedefinitions", "customresourcedefinition", "crds", "crd"],
        K::ArgoApps => &["applications", "application", "apps", "app", "argo"],
        K::Overview => &["overview", "pulses", "pulse", "pu"],
        K::PortForwards => &["portforwards", "portforward", "pf"],
        K::Forwards => &[],
        K::ApiResources => &["apiresources", "api-resources", "aliases"],
        // A discovered kind's own names aren't known here; plugins scoped to `all` still apply.
        K::Dynamic => &[],
        K::Xray => &["xray", "x"],
        K::Checks => &["popeye", "pop", "checks"],
        K::Permissions => &["rbac", "permissions", "policy"],
    }
}

/// Resolve a k9s command alias (`dp`, `pods`, `svc`) to a kind.
pub fn kind_for_alias(alias: &str) -> Option<ResourceKind> {
    let a = normalize_scope(alias);
    ResourceKind::ALL_TABLE_KINDS
        .iter()
        .copied()
        .chain([ResourceKind::Overview, ResourceKind::ArgoApps])
        .find(|k| kind_scope_names(*k).contains(&a.as_str()))
}

/// Resolve a hotkey command: `pods`, `:dp`, `pod kube-system`, `svc all`, `ctx kind-dev`.
pub fn resolve_hotkey_command(command: &str) -> HotkeyTarget {
    let mut words = command.split_whitespace();
    let Some(first) = words.next() else {
        return HotkeyTarget::Unknown(command.to_string());
    };
    let first = first.trim_start_matches(':');
    let rest: Vec<&str> = words.collect();
    if matches!(first.to_ascii_lowercase().as_str(), "ctx" | "context" | "contexts") {
        return match rest.first() {
            Some(name) => HotkeyTarget::Context((*name).to_string()),
            None => HotkeyTarget::Unknown(command.to_string()),
        };
    }
    match kind_for_alias(first) {
        Some(kind) => {
            let namespace = rest.first().map(|ns| {
                let ns = ns.trim();
                if ns == "all" || ns == "0" || ns == "-A" {
                    None
                } else {
                    Some(ns.to_string())
                }
            });
            HotkeyTarget::View { kind, namespace }
        }
        None => HotkeyTarget::Unknown(command.to_string()),
    }
}

/// `(group, version, plural)` for `$RESOURCE_GROUP` / `$RESOURCE_VERSION` / `$RESOURCE_NAME`.
pub fn kind_gvr(kind: ResourceKind) -> (&'static str, &'static str, &'static str) {
    use ResourceKind as K;
    match kind {
        K::Pods => ("", "v1", "pods"),
        K::Deployments => ("apps", "v1", "deployments"),
        K::DaemonSets => ("apps", "v1", "daemonsets"),
        K::StatefulSets => ("apps", "v1", "statefulsets"),
        K::ReplicaSets => ("apps", "v1", "replicasets"),
        K::Jobs => ("batch", "v1", "jobs"),
        K::CronJobs => ("batch", "v1", "cronjobs"),
        K::Services => ("", "v1", "services"),
        K::Ingresses => ("networking.k8s.io", "v1", "ingresses"),
        K::Endpoints => ("", "v1", "endpoints"),
        K::NetworkPolicies => ("networking.k8s.io", "v1", "networkpolicies"),
        K::ConfigMaps => ("", "v1", "configmaps"),
        K::Secrets => ("", "v1", "secrets"),
        K::Hpas => ("autoscaling", "v2", "horizontalpodautoscalers"),
        K::Pvcs => ("", "v1", "persistentvolumeclaims"),
        K::Pvs => ("", "v1", "persistentvolumes"),
        K::StorageClasses => ("storage.k8s.io", "v1", "storageclasses"),
        K::ServiceAccounts => ("", "v1", "serviceaccounts"),
        K::Roles => ("rbac.authorization.k8s.io", "v1", "roles"),
        K::ClusterRoles => ("rbac.authorization.k8s.io", "v1", "clusterroles"),
        K::RoleBindings => ("rbac.authorization.k8s.io", "v1", "rolebindings"),
        K::ClusterRoleBindings => ("rbac.authorization.k8s.io", "v1", "clusterrolebindings"),
        K::Nodes => ("", "v1", "nodes"),
        K::Namespaces => ("", "v1", "namespaces"),
        K::Events => ("", "v1", "events"),
        K::HelmReleases => ("", "v1", "helm"),
        K::Crds => ("apiextensions.k8s.io", "v1", "customresourcedefinitions"),
        K::ArgoApps => ("argoproj.io", "v1alpha1", "applications"),
        K::Overview | K::PortForwards | K::Forwards | K::ApiResources | K::Dynamic | K::Xray | K::Checks | K::Permissions => ("", "", ""),
    }
}

// ---------- Variables ----------

/// Values for a plugin run, from the selected row and the active context.
#[derive(Clone, Debug, Default)]
pub struct PluginVars {
    pub namespace: String,
    pub name: String,
    pub container: String,
    pub pod: String,
    pub context: String,
    pub cluster: String,
    pub user: String,
    pub groups: Vec<String>,
    pub kubeconfig: String,
    pub filter: String,
    pub resource_group: String,
    pub resource_version: String,
    pub resource_name: String,
    /// Table columns as `(header, value)`; exposed as `$COL-<HEADER>` (upper-case, spaces → `-`).
    pub columns: Vec<(String, String)>,
}

impl PluginVars {
    /// All variables as `(NAME, value)`.
    pub fn pairs(&self) -> Vec<(String, String)> {
        let mut v = vec![
            ("NAMESPACE".to_string(), self.namespace.clone()),
            ("NAME".to_string(), self.name.clone()),
            ("CONTAINER".to_string(), self.container.clone()),
            ("POD".to_string(), self.pod.clone()),
            ("CONTEXT".to_string(), self.context.clone()),
            ("CLUSTER".to_string(), self.cluster.clone()),
            ("USER".to_string(), self.user.clone()),
            ("GROUPS".to_string(), self.groups.join(",")),
            ("KUBECONFIG".to_string(), self.kubeconfig.clone()),
            ("FILTER".to_string(), self.filter.clone()),
            ("RESOURCE_GROUP".to_string(), self.resource_group.clone()),
            ("RESOURCE_VERSION".to_string(), self.resource_version.clone()),
            ("RESOURCE_NAME".to_string(), self.resource_name.clone()),
        ];
        for (h, val) in &self.columns {
            v.push((format!("COL-{}", column_var_name(h)), val.clone()));
        }
        v
    }

    fn lookup(&self, name: &str) -> Option<String> {
        let upper = name.to_ascii_uppercase();
        self.pairs().into_iter().find(|(k, _)| *k == upper).map(|(_, v)| v)
    }

    /// Replace `$VAR` and `${VAR}` with their values. A name that isn't a plugin variable is left
    /// as written so the shell can expand it (`$HOME`). `$NAME-suffix` resolves `$NAME` when
    /// `NAME-suffix` is not itself a variable. `$$` is a literal `$`.
    pub fn substitute(&self, input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out = String::with_capacity(input.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'$' {
                let ch = input[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8().max(1);
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                out.push('$');
                i += 2;
                continue;
            }
            // ${VAR}
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                if let Some(end) = input[i + 2..].find('}') {
                    let name = &input[i + 2..i + 2 + end];
                    if let Some(v) = self.lookup(name) {
                        out.push_str(&v);
                        i += 3 + end;
                        continue;
                    }
                }
                out.push('$');
                i += 1;
                continue;
            }
            // $VAR (letters, digits, '_' and '-')
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                end += 1;
            }
            if end == start {
                out.push('$');
                i += 1;
                continue;
            }
            // Longest match first, then shorter prefixes ending before a '-'.
            let token = &input[start..end];
            let mut matched = None;
            if let Some(v) = self.lookup(token) {
                matched = Some((token.len(), v));
            } else {
                let mut cut = token.len();
                while let Some(pos) = token[..cut].rfind('-') {
                    if let Some(v) = self.lookup(&token[..pos]) {
                        matched = Some((pos, v));
                        break;
                    }
                    cut = pos;
                }
            }
            match matched {
                Some((len, v)) => {
                    out.push_str(&v);
                    i = start + len;
                }
                None => {
                    out.push('$');
                    out.push_str(token);
                    i = end;
                }
            }
        }
        out
    }

    /// Environment variables exported to the plugin process (names valid for a shell).
    pub fn env(&self) -> Vec<(String, String)> {
        self.pairs()
            .into_iter()
            .filter(|(k, _)| !k.contains('-') && k != "USER" && k != "GROUPS")
            .collect()
    }
}

/// `Up-to-date` → `UP-TO-DATE`, `Last Seen` → `LAST-SEEN`.
pub fn column_var_name(header: &str) -> String {
    header
        .trim()
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c.to_ascii_uppercase() })
        .collect()
}

/// A command line for display: the program and its substituted args, shell-quoted.
pub fn display_command(program: &str, args: &[String]) -> String {
    let mut s = shell_quote(program);
    for a in args {
        s.push(' ');
        s.push_str(&shell_quote(a));
    }
    s
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Write a tiny kubeconfig that only sets `current-context`, so tools run by a plugin (kubectl,
/// helm, anything on client-go) target Qubit's active context when it is listed first in
/// `KUBECONFIG`. The user's own files are never modified. Returns the `KUBECONFIG` value to export.
pub fn context_kubeconfig(context: &str, dir: &Path) -> std::io::Result<String> {
    // Plugins run on the user's machine; the browser has no files (and `split_paths` panics there).
    if cfg!(target_arch = "wasm32") {
        return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, crate::remote::DESKTOP_ONLY));
    }
    let base = crate::kubeconfig::kubeconfig_env();
    std::fs::create_dir_all(dir)?;
    let safe: String = context
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let path = dir.join(format!("context-{safe}.yaml"));
    let body = format!(
        "apiVersion: v1\nkind: Config\ncurrent-context: {}\n",
        serde_json::to_string(context).unwrap_or_else(|_| format!("\"{context}\""))
    );
    std::fs::write(&path, body)?;
    // The platform's list separator (`;` on Windows, whose paths hold `:`).
    let mut parts = vec![path.clone()];
    parts.extend(std::env::split_paths(&base).filter(|p| !p.as_os_str().is_empty()));
    Ok(std::env::join_paths(parts)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const K9S_PLUGINS: &str = r#"
plugins:
  fred:
    shortCut: Ctrl-L
    override: false
    overwriteOutput: false
    confirm: false
    dangerous: false
    description: Pod logs
    scopes:
    - pods
    command: kubectl
    background: false
    args:
    - logs
    - -f
    - $NAME
    - -n
    - $NAMESPACE
    - --context
    - $CONTEXT
  restart-dp:
    shortCut: Shift-R
    description: Restart
    scopes: [apps/v1/deployments, sts]
    command: kubectl
    background: true
    confirm: true
    dangerous: true
    overwriteOutput: true
    args: [rollout, restart, $RESOURCE_NAME/$NAME, -n, $NAMESPACE]
  everywhere:
    shortCut: a
    scopes: [all]
    command: sh
    args: ["-c", "echo $COL-STATUS ${NAME} $HOME $$ 3"]
  broken-no-command:
    shortCut: b
    scopes: [all]
"#;

    #[test]
    fn parses_k9s_plugins_yaml() {
        let ps = parse_plugins(K9S_PLUGINS, ConfigSource::K9s, Path::new("/x/plugins.yaml")).unwrap();
        assert_eq!(ps.len(), 3, "entries without a command are skipped");
        let fred = ps.iter().find(|p| p.name == "fred").unwrap();
        assert_eq!(fred.description, "Pod logs");
        assert_eq!(fred.args, ["logs", "-f", "$NAME", "-n", "$NAMESPACE", "--context", "$CONTEXT"]);
        assert!(!fred.background);
        assert_eq!(
            fred.shortcut,
            Some(Shortcut { ctrl: true, shift: false, alt: false, cmd: false, key: "l".into() })
        );
        assert!(fred.applies_to(ResourceKind::Pods, false));
        assert!(!fred.applies_to(ResourceKind::Deployments, false));

        let r = ps.iter().find(|p| p.name == "restart-dp").unwrap();
        assert!(r.background && r.confirm && r.dangerous && r.overwrite_output);
        assert!(r.applies_to(ResourceKind::Deployments, false));
        assert!(r.applies_to(ResourceKind::StatefulSets, false));
        assert!(!r.applies_to(ResourceKind::Pods, false));

        let e = ps.iter().find(|p| p.name == "everywhere").unwrap();
        assert!(e.applies_to(ResourceKind::Nodes, false));
        assert_eq!(e.title(), "everywhere");
    }

    #[test]
    fn parses_single_plugin_file_and_bare_map() {
        let single = "shortCut: Shift-P\ndescription: Ping\nscopes: [pods]\ncommand: ping\nargs: [$NAME, 3]\n";
        let ps = parse_plugins(single, ConfigSource::K9s, Path::new("/x/plugins/ping.yaml")).unwrap();
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].name, "ping");
        assert_eq!(ps[0].args, ["$NAME", "3"]);

        let bare = "hello:\n  shortCut: h\n  scopes: [all]\n  command: echo\n";
        let ps = parse_plugins(bare, ConfigSource::Qubit, Path::new("/x/plugins.yaml")).unwrap();
        assert_eq!(ps[0].name, "hello");
        assert_eq!(ps[0].source, ConfigSource::Qubit);

        assert!(parse_plugins("plugins: [1, 2]", ConfigSource::K9s, Path::new("/x")).is_err());
        assert!(parse_plugins("", ConfigSource::K9s, Path::new("/x")).unwrap().is_empty());
    }

    #[test]
    fn parses_shortcuts() {
        let p = |s| Shortcut::parse(s).unwrap();
        assert_eq!(p("Shift-D"), Shortcut { ctrl: false, shift: true, alt: false, cmd: false, key: "d".into() });
        assert_eq!(p("D"), p("Shift-D"));
        assert_eq!(p("ctrl+k").key, "k");
        assert!(p("Alt-1").alt);
        assert_eq!(p("Shift--").key, "-");
        assert_eq!(p("Ctrl-Esc").key, "escape");
        assert_eq!(p("F5").key, "f5");
        assert!(Shortcut::parse("Hyper-X").is_none());
        assert!(Shortcut::parse("").is_none());
        assert!(p("Ctrl-L").matches("l", true, false, false, false));
        assert!(!p("Ctrl-L").matches("l", true, true, false, false));
        assert_eq!(p("Ctrl-Shift-L").display(), "⌃⇧L");
        assert_eq!(p("a").display(), "A");
    }

    #[test]
    fn substitutes_k9s_variables() {
        let vars = PluginVars {
            namespace: "kube-system".into(),
            name: "coredns-5d78c".into(),
            context: "kind-dev".into(),
            cluster: "kind-dev".into(),
            resource_name: "deployments".into(),
            columns: vec![("Status".into(), "Running".into()), ("Up-to-date".into(), "2".into())],
            ..Default::default()
        };
        assert_eq!(vars.substitute("$NAME"), "coredns-5d78c");
        assert_eq!(vars.substitute("-n=$NAMESPACE"), "-n=kube-system");
        assert_eq!(vars.substitute("${NAME}.log"), "coredns-5d78c.log");
        assert_eq!(vars.substitute("$NAME-copy"), "coredns-5d78c-copy");
        assert_eq!(vars.substitute("$RESOURCE_NAME/$NAME"), "deployments/coredns-5d78c");
        assert_eq!(vars.substitute("$COL-STATUS"), "Running");
        assert_eq!(vars.substitute("$COL-UP-TO-DATE"), "2");
        assert_eq!(vars.substitute("$col-status"), "Running", "names are case-insensitive");
        assert_eq!(vars.substitute("$HOME and $$ and $"), "$HOME and $ and $");
        assert_eq!(vars.substitute("${NOPE}"), "${NOPE}");
        assert_eq!(vars.substitute("héllo $CONTEXT"), "héllo kind-dev");
        // Env carries shell-safe names only.
        let env = vars.env();
        assert!(env.iter().any(|(k, v)| k == "NAMESPACE" && v == "kube-system"));
        assert!(!env.iter().any(|(k, _)| k.starts_with("COL-") || k == "USER"));
    }

    #[test]
    fn parses_hotkeys_and_resolves_commands() {
        let yaml = r#"
hotKeys:
  shift-0:
    shortCut: Shift-0
    description: Viewing pods
    command: pods
  shift-1:
    shortCut: Shift-1
    description: Deployments in kube-system
    command: :dp kube-system
  shift-2:
    shortCut: Shift-2
    command: ctx kind-dev
  shift-3:
    shortCut: Shift-3
    command: xray deploy
"#;
        let hk = parse_hotkeys(yaml, ConfigSource::K9s).unwrap();
        assert_eq!(hk.len(), 4);
        let by = |n: &str| hk.iter().find(|h| h.name == n).unwrap().clone();
        assert_eq!(by("shift-0").shortcut.as_ref().unwrap().key, "0");
        assert_eq!(
            resolve_hotkey_command(&by("shift-0").command),
            HotkeyTarget::View { kind: ResourceKind::Pods, namespace: None }
        );
        assert_eq!(
            resolve_hotkey_command(&by("shift-1").command),
            HotkeyTarget::View { kind: ResourceKind::Deployments, namespace: Some(Some("kube-system".into())) }
        );
        assert_eq!(resolve_hotkey_command("svc all"), HotkeyTarget::View { kind: ResourceKind::Services, namespace: Some(None) });
        assert_eq!(resolve_hotkey_command(&by("shift-2").command), HotkeyTarget::Context("kind-dev".into()));
        assert!(matches!(resolve_hotkey_command(&by("shift-3").command), HotkeyTarget::Unknown(_)));
    }

    #[test]
    fn loads_from_k9s_and_qubit_dirs_with_qubit_winning() {
        let dir = std::env::temp_dir().join(format!("qubit-plugins-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let mac = home.join("Library/Application Support/k9s");
        let qubit = home.join(".config/qubit");
        std::fs::create_dir_all(mac.join("plugins")).unwrap();
        std::fs::create_dir_all(&qubit).unwrap();
        std::fs::write(
            mac.join("plugins.yaml"),
            "plugins:\n  dup:\n    shortCut: x\n    scopes: [all]\n    command: from-k9s\n  only-k9s:\n    shortCut: y\n    scopes: [pods]\n    command: k\n",
        )
        .unwrap();
        std::fs::write(mac.join("plugins/extra.yaml"), "shortCut: z\nscopes: [svc]\ncommand: e\n").unwrap();
        std::fs::write(mac.join("hotkeys.yaml"), "hotKeys:\n  h:\n    shortCut: Shift-0\n    command: pods\n").unwrap();
        std::fs::write(
            qubit.join("plugins.yaml"),
            "plugins:\n  dup:\n    shortCut: x\n    scopes: [all]\n    command: from-qubit\n  danger:\n    shortCut: d\n    scopes: [all]\n    command: rm\n    dangerous: true\n",
        )
        .unwrap();
        std::fs::write(qubit.join("hotkeys.yaml"), "hotKeys: {bad: [}").unwrap();

        let cfg = load_extensions_from(&home, None, None);
        let dup = cfg.plugins.iter().find(|p| p.name == "dup").unwrap();
        assert_eq!(dup.command, "from-qubit");
        assert!(cfg.plugins.iter().any(|p| p.name == "extra" && p.applies_to(ResourceKind::Services, false)));
        assert_eq!(cfg.hotkeys.len(), 1);
        assert_eq!(cfg.errors.len(), 1, "the broken hotkeys file is reported: {:?}", cfg.errors);
        assert_eq!(cfg.plugins_for(ResourceKind::Nodes, false, false).len(), 2);
        assert_eq!(cfg.plugins_for(ResourceKind::Nodes, false, true).len(), 1, "read-only hides dangerous");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_kubeconfig_sets_only_current_context() {
        let dir = std::env::temp_dir().join(format!("qubit-ctx-test-{}", std::process::id()));
        let val = context_kubeconfig("kind-qubit \"x\"", &dir).unwrap();
        let first = std::env::split_paths(&val).next().unwrap();
        let body = std::fs::read_to_string(first).unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&body).unwrap();
        assert_eq!(parsed["current-context"].as_str(), Some("kind-qubit \"x\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn display_command_quotes() {
        assert_eq!(
            display_command("sh", &["-c".into(), "echo hi".into(), "a'b".into()]),
            "sh -c 'echo hi' 'a'\\''b'"
        );
    }
}
