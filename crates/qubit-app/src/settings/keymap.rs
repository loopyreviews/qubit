//! Every keyboard shortcut Qubit binds, in one table: the settings page lists it, a recorded
//! shortcut overrides a default, and `bind_all` registers the result (again after each change).

use crate::workspace::*;
use gpui::{App, KeyBinding, Keystroke};
use std::collections::BTreeMap;

/// Where a shortcut applies; used for the context predicate and for spotting conflicts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Anywhere, settings included (Quit, zoom, settings itself).
    Global,
    /// Both modes.
    Workspace,
    /// Both modes, but not while a terminal or code editor has the keys.
    Text,
    Kubernetes,
    /// While the terminal dock has focus.
    Dock,
    Ssh,
}

impl Scope {
    fn context(self) -> Option<&'static str> {
        match self {
            Scope::Global => None,
            Scope::Workspace => Some("QubitWorkspace && !QubitSettings"),
            Scope::Text => Some("QubitWorkspace && !GhosttyTerminal && !CodeEditor && !QubitSettings"),
            Scope::Kubernetes => Some("QubitWorkspace && !ssh_mode && !QubitSettings"),
            Scope::Dock => Some("QubitWorkspace && !ssh_mode && QubitDock && !QubitSettings"),
            Scope::Ssh => Some("QubitWorkspace && ssh_mode && !QubitSettings"),
        }
    }

    /// Whether one key could reach both scopes' commands.
    pub fn overlaps(self, other: Scope) -> bool {
        use Scope::*;
        match (self, other) {
            (Global, _) | (_, Global) => true,
            (Workspace | Text, Workspace | Text | Kubernetes | Ssh) => true,
            (Kubernetes | Ssh, Workspace | Text) => true,
            (Dock, Dock) => true,
            (a, b) => a == b,
        }
    }
}

pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub defaults: &'static [&'static str],
    pub scope: Scope,
    make: fn(&str, Option<&str>, &App) -> Option<KeyBinding>,
}

macro_rules! cmd {
    ($id:literal, $label:literal, $group:literal, [$($k:literal),*], $scope:ident, $action:ident) => {
        Command {
            id: $id,
            label: $label,
            group: $group,
            defaults: &[$($k),*],
            scope: Scope::$scope,
            make: |ks, ctx, cx| {
                let pred = ctx.and_then(|c| gpui::KeyBindingContextPredicate::parse(c).ok()).map(std::rc::Rc::new);
                KeyBinding::load(ks, Box::new($action), pred, false, None, cx).ok()
            },
        }
    };
}

/// The groups, in the order the settings page shows them.
pub const GROUPS: [&str; 6] = ["General", "View", "Lists", "Kubernetes", "Terminal dock", "SSH"];

/// Every command, in registration order: later entries win at the same context depth, so SSH's
/// keys (last) take ⌘T and ⌘1–9 in SSH mode.
pub fn commands() -> Vec<Command> {
    vec![
        cmd!("quit", "Quit", "General", ["cmd-q"], Global, Quit),
        cmd!("settings", "Settings", "General", ["cmd-,"], Global, OpenSettings),
        cmd!("palette", "Command palette", "General", ["cmd-k"], Workspace, OpenPalette),
        cmd!("mode", "Switch Kubernetes and SSH", "General", ["cmd-shift-m"], Workspace, ToggleMode),
        cmd!("refresh", "Refresh", "General", ["cmd-r"], Workspace, RefreshCluster),
        cmd!("theme", "Light or dark", "General", ["cmd-shift-l"], Workspace, ToggleTheme),
        cmd!("sidebar", "Sidebar", "View", ["cmd-b"], Workspace, ToggleSidebar),
        cmd!("find", "Find", "View", ["cmd-f"], Workspace, FocusFilter),
        cmd!("zoom-in", "Zoom in", "View", ["cmd-=", "cmd-+"], Global, ZoomIn),
        cmd!("zoom-out", "Zoom out", "View", ["cmd--"], Global, ZoomOut),
        cmd!("zoom-reset", "Actual size", "View", ["cmd-0"], Global, ZoomReset),
        cmd!("copy", "Copy", "Lists", ["cmd-c"], Text, CopySelection),
        cmd!("select-all", "Select all", "Lists", ["cmd-a"], Text, SelectAllText),
        cmd!("back", "Close or back", "Lists", ["escape"], Text, EscapeAll),
        cmd!("up", "Previous row", "Lists", ["up"], Text, NavUp),
        cmd!("down", "Next row", "Lists", ["down"], Text, NavDown),
        cmd!("open", "Open row", "Lists", ["enter"], Text, NavConfirm),
        cmd!("jump-overview", "Overview", "Kubernetes", ["cmd-1"], Workspace, JumpOverview),
        cmd!("jump-pods", "Pods", "Kubernetes", ["cmd-2"], Workspace, JumpPods),
        cmd!("jump-deployments", "Deployments", "Kubernetes", ["cmd-3"], Workspace, JumpDeployments),
        cmd!("jump-nodes", "Nodes", "Kubernetes", ["cmd-4"], Workspace, JumpNodes),
        cmd!("jump-services", "Services", "Kubernetes", ["cmd-5"], Workspace, JumpServices),
        cmd!("jump-events", "Events", "Kubernetes", ["cmd-6"], Workspace, JumpEvents),
        cmd!("dock", "Terminal dock", "Terminal dock", ["ctrl-`"], Kubernetes, ToggleDock),
        cmd!("dock-new", "New tab", "Terminal dock", ["cmd-t"], Kubernetes, DockNewTab),
        cmd!("dock-close", "Close tab", "Terminal dock", ["cmd-w"], Kubernetes, DockCloseTab),
        cmd!("dock-next", "Next tab", "Terminal dock", ["cmd-shift-]", "cmd-}", "ctrl-tab"], Kubernetes, DockNextTab),
        cmd!("dock-prev", "Previous tab", "Terminal dock", ["cmd-shift-[", "cmd-{", "ctrl-shift-tab"], Kubernetes, DockPrevTab),
        cmd!("dock-1", "Tab 1", "Terminal dock", ["cmd-1"], Dock, DockTab1),
        cmd!("dock-2", "Tab 2", "Terminal dock", ["cmd-2"], Dock, DockTab2),
        cmd!("dock-3", "Tab 3", "Terminal dock", ["cmd-3"], Dock, DockTab3),
        cmd!("dock-4", "Tab 4", "Terminal dock", ["cmd-4"], Dock, DockTab4),
        cmd!("dock-5", "Tab 5", "Terminal dock", ["cmd-5"], Dock, DockTab5),
        cmd!("dock-6", "Tab 6", "Terminal dock", ["cmd-6"], Dock, DockTab6),
        cmd!("dock-7", "Tab 7", "Terminal dock", ["cmd-7"], Dock, DockTab7),
        cmd!("dock-8", "Tab 8", "Terminal dock", ["cmd-8"], Dock, DockTab8),
        cmd!("dock-9", "Tab 9", "Terminal dock", ["cmd-9"], Dock, DockTab9),
        cmd!("ssh-new", "New connection", "SSH", ["cmd-t"], Ssh, SshNewConnection),
        cmd!("ssh-close", "Close tab", "SSH", ["cmd-w"], Ssh, SshCloseTab),
        cmd!("ssh-next", "Next tab", "SSH", ["cmd-shift-]", "cmd-}", "ctrl-tab"], Ssh, SshNextTab),
        cmd!("ssh-prev", "Previous tab", "SSH", ["cmd-shift-[", "cmd-{", "ctrl-shift-tab"], Ssh, SshPrevTab),
        cmd!("ssh-host", "New host", "SSH", ["cmd-n"], Ssh, SshNewHost),
        cmd!("ssh-lock", "Lock vault", "SSH", ["cmd-l"], Ssh, SshLock),
        cmd!("ssh-1", "Tab 1", "SSH", ["cmd-1"], Ssh, SshTab1),
        cmd!("ssh-2", "Tab 2", "SSH", ["cmd-2"], Ssh, SshTab2),
        cmd!("ssh-3", "Tab 3", "SSH", ["cmd-3"], Ssh, SshTab3),
        cmd!("ssh-4", "Tab 4", "SSH", ["cmd-4"], Ssh, SshTab4),
        cmd!("ssh-5", "Tab 5", "SSH", ["cmd-5"], Ssh, SshTab5),
        cmd!("ssh-6", "Tab 6", "SSH", ["cmd-6"], Ssh, SshTab6),
        cmd!("ssh-7", "Tab 7", "SSH", ["cmd-7"], Ssh, SshTab7),
        cmd!("ssh-8", "Tab 8", "SSH", ["cmd-8"], Ssh, SshTab8),
        cmd!("ssh-9", "Tab 9", "SSH", ["cmd-9"], Ssh, SshTab9),
    ]
}

/// The keys a command answers to: its override (empty = none), or its defaults. The table is
/// written in macOS's ⌘; elsewhere `native` turns it into Ctrl.
pub fn effective(cmd: &Command, overrides: &BTreeMap<String, String>) -> Vec<String> {
    let keys: Vec<String> = match overrides.get(cmd.id) {
        Some(k) if k.is_empty() => Vec::new(),
        Some(k) => vec![k.clone()],
        None => cmd.defaults.iter().map(|s| s.to_string()).collect(),
    };
    let mut out: Vec<String> = Vec::new();
    for k in keys.iter().map(|k| native(k, cmd.scope)) {
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// A ⌘ keystroke as this platform presses it. On Windows and Linux, ⌘ is Ctrl where a terminal
/// can't have focus (lists, text). Where one can, a letter takes Ctrl+Shift, as in Windows
/// Terminal, so Ctrl+W, Ctrl+L, Ctrl+R and the rest still reach the shell; digits, zoom and
/// Ctrl+, stay plain Ctrl. `secondary_plain` binds the plain Ctrl too, outside terminals.
pub fn native(ks: &str, scope: Scope) -> String {
    if cfg!(target_os = "macos") || !ks.contains("cmd-") {
        return ks.to_string();
    }
    let key = ks.rsplit('-').next().unwrap_or("");
    let plain = scope == Scope::Text
        || key.is_empty() // `cmd--`
        || key.chars().all(|c| c.is_ascii_digit())
        || matches!(key, "," | "=" | "+" | "0");
    if plain {
        ks.replace("cmd-", "ctrl-")
    } else if ks.contains("shift-") {
        ks.replace("cmd-", "ctrl-")
    } else {
        ks.replace("cmd-", "ctrl-shift-")
    }
}

/// The plain-Ctrl twin of a Ctrl+Shift letter `native` made from a ⌘ default, for when no terminal
/// or editor has focus (Ctrl+K opens the palette from a list).
fn secondary_plain(default: &str, bound: &str) -> Option<String> {
    (!cfg!(target_os = "macos") && default.starts_with("cmd-") && !default.contains("shift-") && bound.starts_with("ctrl-shift-"))
        .then(|| default.replace("cmd-", "ctrl-"))
}

/// Register every command's keys. The first time from `main`; after a change, `rebind`.
pub fn bind_all(cx: &mut App, overrides: &BTreeMap<String, String>) {
    let mut bindings = Vec::new();
    for c in commands() {
        for ks in effective(&c, overrides) {
            // A key that no longer parses (hand-edited prefs) is skipped, not a crash.
            if Keystroke::parse_with_os(&ks, crate::settings::keymap::host_os()).is_ok() {
                bindings.extend((c.make)(&ks, c.scope.context(), cx));
            }
        }
        if !overrides.contains_key(c.id) {
            for d in c.defaults {
                if let Some(plain) = secondary_plain(d, &native(d, c.scope)) {
                    let ctx = format!("{} && !GhosttyTerminal && !CodeEditor", c.scope.context().unwrap_or("QubitWorkspace"));
                    if Keystroke::parse_with_os(&plain, crate::settings::keymap::host_os()).is_ok() {
                        bindings.extend((c.make)(&plain, Some(&ctx), cx));
                    }
                }
            }
        }
    }
    // Sheets' Enter and Escape: fixed, like a text field's.
    use crate::ssh::modal::{SHEET_CONTEXT, SheetCancel, SheetConfirm};
    bindings.push(KeyBinding::new("enter", SheetConfirm, Some(SHEET_CONTEXT)));
    bindings.push(KeyBinding::new("escape", SheetCancel, Some(SHEET_CONTEXT)));
    cx.bind_keys(bindings);
}

/// Swap in a changed keymap: GPUI only clears everything, so the text fields' keys go back too.
pub fn rebind(cx: &mut App, overrides: &BTreeMap<String, String>) {
    cx.clear_key_bindings();
    qubit_ui::input::bind_keys(cx);
    bind_all(cx, overrides);
}

/// Commands whose keys collide with `cmd`'s, where at least one side was changed by hand (the
/// defaults' overlaps, like ⌘1 in each mode, are on purpose).
pub fn conflicts(cmd: &Command, all: &[Command], overrides: &BTreeMap<String, String>) -> Vec<&'static str> {
    let mine = effective(cmd, overrides);
    if mine.is_empty() {
        return Vec::new();
    }
    all.iter()
        .filter(|o| o.id != cmd.id && o.scope.overlaps(cmd.scope))
        .filter(|o| overrides.contains_key(cmd.id) || overrides.contains_key(o.id))
        .filter(|o| effective(o, overrides).iter().any(|k| mine.contains(k)))
        .map(|o| o.label)
        .collect()
}

/// A keystroke as macOS writes it: ⌃⌥⇧⌘ then the key. On Windows and Linux: Ctrl+Shift+K.
pub fn pretty(ks: &str) -> String {
    let Ok(k) = Keystroke::parse_with_os(ks, crate::settings::keymap::host_os()) else { return ks.to_string() };
    let m = k.modifiers;
    if !cfg!(target_os = "macos") {
        let mut parts: Vec<String> = Vec::new();
        if m.control || m.platform {
            parts.push("Ctrl".into());
        }
        if m.alt {
            parts.push("Alt".into());
        }
        if m.shift {
            parts.push("Shift".into());
        }
        let key = match k.key.as_str() {
            "enter" => "Enter".to_string(),
            "escape" => "Esc".to_string(),
            "backspace" => "Backspace".to_string(),
            "pageup" => "PgUp".to_string(),
            "pagedown" => "PgDn".to_string(),
            k if k.len() == 1 => k.to_uppercase(),
            k => {
                let mut c = k.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        };
        parts.push(key);
        return parts.join("+");
    }
    let mut out = String::new();
    if m.control {
        out.push('⌃');
    }
    if m.alt {
        out.push('⌥');
    }
    if m.shift {
        out.push('⇧');
    }
    if m.platform {
        out.push('⌘');
    }
    let key = match k.key.as_str() {
        "enter" => "↩".to_string(),
        "escape" => "esc".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "tab" => "⇥".to_string(),
        "backspace" => "⌫".to_string(),
        "delete" => "⌦".to_string(),
        "space" => "Space".to_string(),
        "home" => "↖".to_string(),
        "end" => "↘".to_string(),
        "pageup" => "⇞".to_string(),
        "pagedown" => "⇟".to_string(),
        k if k.len() == 1 => k.to_uppercase(),
        k if k.starts_with('f') && k[1..].parse::<u8>().is_ok() => k.to_uppercase(),
        k => k.to_string(),
    };
    out.push_str(&key);
    out
}

pub(crate) fn host_os() -> gpui::OperatingSystem {
    if cfg!(target_os = "macos") {
        gpui::OperatingSystem::Mac
    } else if cfg!(windows) {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Linux
    }
}

/// A recorded keystroke in the keymap's own spelling, or None for a bare modifier.
pub fn record(k: &Keystroke) -> Option<String> {
    if matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function" | "fn" | "") {
        return None;
    }
    let mut k = k.clone();
    k.key_char = None;
    Some(k.unparse(host_os()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_and_ids_are_unique() {
        let all = commands();
        let mut ids = std::collections::HashSet::new();
        for c in &all {
            assert!(ids.insert(c.id), "duplicate id {}", c.id);
            assert!(GROUPS.contains(&c.group), "unknown group {}", c.group);
            for k in c.defaults {
                assert!(Keystroke::parse_with_os(k, crate::settings::keymap::host_os()).is_ok(), "{k}");
            }
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn pretty_reads_like_macos() {
        assert_eq!(pretty("cmd-shift-l"), "⇧⌘L");
        assert_eq!(pretty("ctrl-`"), "⌃`");
        assert_eq!(pretty("cmd--"), "⌘-");
        assert_eq!(pretty("escape"), "esc");
    }

    #[test]
    fn conflicts_only_for_changed_keys() {
        let all = commands();
        let none = BTreeMap::new();
        let palette = all.iter().find(|c| c.id == "palette").unwrap();
        assert!(conflicts(palette, &all, &none).is_empty());
        let mut o = BTreeMap::new();
        o.insert("palette".to_string(), "cmd-b".to_string());
        assert_eq!(conflicts(palette, &all, &o), vec!["Sidebar"]);
    }
}
