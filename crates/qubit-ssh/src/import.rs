//! Importers for OpenSSH client files: `~/.ssh/config` and `known_hosts`.

use crate::ImportedHost;
use crate::keys;
use anyhow::{Context, Result};
use qubit_model::KnownHost;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// OpenSSH-style wildcard match: `*` (any run), `?` (one char). Case-insensitive, like ssh.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    fn inner(p: &[u8], t: &[u8]) -> bool {
        let (mut pi, mut ti) = (0usize, 0usize);
        let (mut star, mut mark) = (None::<usize>, 0usize);
        while ti < t.len() {
            if pi < p.len() && (p[pi] == b'?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
                pi += 1;
                ti += 1;
            } else if pi < p.len() && p[pi] == b'*' {
                star = Some(pi);
                mark = ti;
                pi += 1;
            } else if let Some(s) = star {
                pi = s + 1;
                mark += 1;
                ti = mark;
            } else {
                return false;
            }
        }
        while pi < p.len() && p[pi] == b'*' {
            pi += 1;
        }
        pi == p.len()
    }
    inner(pattern.as_bytes(), text.as_bytes())
}

/// `host` for port 22, `[host]:port` otherwise (the `known_hosts` convention).
pub fn host_label(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

fn has_wildcard(s: &str) -> bool {
    s.contains('*') || s.contains('?')
}

/// Whether a comma/space separated OpenSSH pattern list matches `name`, honoring `!negation`.
fn pattern_list_matches(patterns: &[String], name: &str) -> bool {
    let mut matched = false;
    for p in patterns {
        if let Some(neg) = p.strip_prefix('!') {
            if wildcard_match(neg, name) {
                return false;
            }
        } else if wildcard_match(p, name) {
            matched = true;
        }
    }
    matched
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Expand a leading `~` / `~/` and the `%d` (home) token.
pub fn expand_tilde(path: &str) -> PathBuf {
    let home = home_dir();
    let mut s = path.to_string();
    if let Some(home) = &home {
        let h = home.to_string_lossy();
        if s == "~" {
            s = h.to_string();
        } else if let Some(rest) = s.strip_prefix("~/") {
            s = format!("{h}/{rest}");
        }
        s = s.replace("%d", &h);
    }
    PathBuf::from(s)
}

/// Split a config line into keyword and arguments (`Key value`, `Key=value`, quoted args).
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (key, rest) = match line.find(|c: char| c.is_whitespace() || c == '=') {
        Some(i) => (&line[..i], &line[i..]),
        None => (line, ""),
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    for c in rest.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            '#' if !in_quotes && !has_token => break,
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    args.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(cur);
    }
    Some((key.to_ascii_lowercase(), args))
}

#[derive(Debug, Default)]
struct Block {
    /// `Host` patterns; `None` for `Match` blocks (never applied on import).
    patterns: Option<Vec<String>>,
    options: Vec<(String, Vec<String>)>,
}

/// Expand an `Include` argument (relative to `~/.ssh`, globs allowed) into existing files.
fn expand_include(arg: &str, base_dir: &Path) -> Vec<PathBuf> {
    let expanded = expand_tilde(arg);
    let full = if expanded.is_absolute() {
        expanded
    } else {
        base_dir.join(expanded)
    };
    let full_str = full.to_string_lossy().to_string();
    if !has_wildcard(&full_str) {
        return if full.is_file() {
            vec![full]
        } else {
            Vec::new()
        };
    }
    // Glob component by component.
    let mut current = vec![PathBuf::from("/")];
    for comp in full.components().skip(1) {
        let comp = comp.as_os_str().to_string_lossy().to_string();
        let mut next = Vec::new();
        for dir in &current {
            if has_wildcard(&comp) {
                if let Ok(rd) = std::fs::read_dir(dir) {
                    let mut names: Vec<String> = rd
                        .filter_map(|e| e.ok())
                        .map(|e| e.file_name().to_string_lossy().to_string())
                        .filter(|n| !n.starts_with('.') || comp.starts_with('.'))
                        .filter(|n| glob_component_match(&comp, n))
                        .collect();
                    names.sort();
                    next.extend(names.into_iter().map(|n| dir.join(n)));
                }
            } else {
                next.push(dir.join(&comp));
            }
        }
        current = next;
    }
    current.into_iter().filter(|p| p.is_file()).collect()
}

/// Case-sensitive glob match for file names.
fn glob_component_match(pattern: &str, name: &str) -> bool {
    // Reuse the wildcard matcher but keep it case-sensitive for paths.
    fn inner(p: &[u8], t: &[u8]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some(b'*'), _) => inner(&p[1..], t) || (!t.is_empty() && inner(p, &t[1..])),
            (Some(b'?'), Some(_)) => inner(&p[1..], &t[1..]),
            (Some(a), Some(b)) if a == b => inner(&p[1..], &t[1..]),
            _ => false,
        }
    }
    inner(pattern.as_bytes(), name.as_bytes())
}

fn parse_config_file(
    path: &Path,
    base_dir: &Path,
    blocks: &mut Vec<Block>,
    visited: &mut HashSet<PathBuf>,
    depth: usize,
) -> Result<()> {
    if depth > 16 {
        return Ok(());
    }
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canonical) {
        return Ok(());
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    for line in text.lines() {
        let Some((key, args)) = split_line(line) else {
            continue;
        };
        match key.as_str() {
            "host" => blocks.push(Block {
                patterns: Some(
                    args.iter()
                        .flat_map(|a| a.split(',').map(str::to_string).collect::<Vec<_>>())
                        .filter(|s| !s.is_empty())
                        .collect(),
                ),
                options: Vec::new(),
            }),
            "match" => blocks.push(Block {
                patterns: None,
                options: Vec::new(),
            }),
            "include" => {
                for arg in &args {
                    for file in expand_include(arg, base_dir) {
                        // Included files' Host blocks stand alone; settings outside a Host in
                        // the included file belong to the enclosing block, as in OpenSSH.
                        let _ = parse_config_file(&file, base_dir, blocks, visited, depth + 1);
                    }
                }
            }
            _ => {
                if blocks.is_empty() {
                    blocks.push(Block {
                        patterns: Some(vec!["*".into()]),
                        options: Vec::new(),
                    });
                }
                if let Some(b) = blocks.last_mut() {
                    b.options.push((key, args));
                }
            }
        }
    }
    Ok(())
}

pub fn import_ssh_config(path: &Path) -> Result<Vec<ImportedHost>> {
    let base_dir = path
        .parent()
        .map(Path::to_path_buf)
        .or_else(|| home_dir().map(|h| h.join(".ssh")))
        .unwrap_or_else(|| PathBuf::from("."));
    let mut blocks = Vec::new();
    let mut visited = HashSet::new();
    parse_config_file(path, &base_dir, &mut blocks, &mut visited, 0)?;

    // Concrete aliases in order of first appearance.
    let mut aliases: Vec<String> = Vec::new();
    for b in &blocks {
        for p in b.patterns.iter().flatten() {
            if p.starts_with('!') || has_wildcard(p) {
                continue;
            }
            if !aliases.iter().any(|a| a == p) {
                aliases.push(p.clone());
            }
        }
    }

    let mut hosts = Vec::new();
    for alias in aliases {
        // OpenSSH semantics: walk every matching block in order; the first value wins.
        let mut hostname: Option<String> = None;
        let mut port: Option<u16> = None;
        let mut user: Option<String> = None;
        let mut identity_files: Vec<PathBuf> = Vec::new();
        let mut proxy_jump: Option<Option<String>> = None;
        let mut forward_agent: Option<bool> = None;
        for b in &blocks {
            let Some(patterns) = &b.patterns else {
                continue;
            };
            if !pattern_list_matches(patterns, &alias) {
                continue;
            }
            for (key, args) in &b.options {
                let Some(first) = args.first() else { continue };
                match key.as_str() {
                    "hostname" if hostname.is_none() => {
                        hostname = Some(first.replace("%h", &alias))
                    }
                    "port" if port.is_none() => port = first.parse().ok(),
                    "user" if user.is_none() => user = Some(first.clone()),
                    "identityfile" => {
                        if !first.eq_ignore_ascii_case("none") {
                            let p = expand_tilde(&first.replace("%h", &alias));
                            if !identity_files.contains(&p) {
                                identity_files.push(p);
                            }
                        }
                    }
                    "proxyjump" if proxy_jump.is_none() => {
                        proxy_jump = Some(if first.eq_ignore_ascii_case("none") {
                            None
                        } else {
                            // `a,b` means a then b: the hop right before this host is the last.
                            first
                                .split(',')
                                .map(str::trim)
                                .rfind(|s| !s.is_empty())
                                .map(str::to_string)
                        });
                    }
                    "forwardagent" if forward_agent.is_none() => {
                        forward_agent = Some(matches!(
                            first.to_ascii_lowercase().as_str(),
                            "yes" | "true"
                        ));
                    }
                    _ => {}
                }
            }
        }
        hosts.push(ImportedHost {
            hostname: hostname.unwrap_or_else(|| alias.clone()),
            alias,
            port: port.unwrap_or(22),
            user,
            identity_files,
            proxy_jump: proxy_jump.flatten(),
            forward_agent: forward_agent.unwrap_or(false),
        });
    }
    Ok(hosts)
}

/// Parse `known_hosts` text into trusted keys (one entry per host name).
pub fn parse_known_hosts(text: &str) -> Vec<KnownHost> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(mut first) = fields.next() else {
            continue;
        };
        if first.starts_with('@') {
            // `@cert-authority` lines are CA keys, `@revoked` lines are distrusted: neither is a
            // trusted host key.
            continue;
        }
        if first.starts_with("|1|") {
            continue; // hashed: the host name cannot be recovered
        }
        let (Some(key_type), Some(blob)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Some(key) = keys::parse_public_key(key_type, blob) else {
            continue;
        };
        let fingerprint = keys::fingerprint(&key);
        let key_type = key.algorithm().as_str().to_string();
        first = first.trim();
        for host in first.split(',') {
            let host = host.trim();
            if host.is_empty() || host.starts_with('!') || host.starts_with("|1|") {
                continue;
            }
            out.push(KnownHost {
                host: normalize_known_host(host),
                key_type: key_type.clone(),
                public_key: blob.to_string(),
                fingerprint: fingerprint.clone(),
                added_at: None,
            });
        }
    }
    out
}

/// `[host]:22` is the same as `host`.
fn normalize_known_host(host: &str) -> String {
    if let Some(rest) = host.strip_prefix('[')
        && let Some((h, port)) = rest.split_once("]:")
        && port == "22"
    {
        return h.to_string();
    }
    host.to_string()
}

pub fn import_known_hosts(path: &Path) -> Result<Vec<KnownHost>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    Ok(parse_known_hosts(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qubit-ssh-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn wildcard() {
        assert!(wildcard_match("*.example.com", "a.example.com"));
        assert!(wildcard_match("10.0.*", "10.0.1.2"));
        assert!(wildcard_match("h?st", "HOST"));
        assert!(!wildcard_match("*.example.com", "example.com"));
        assert!(wildcard_match("*", ""));
        assert!(pattern_list_matches(
            &["*".into(), "!bastion".into()],
            "web"
        ));
        assert!(!pattern_list_matches(
            &["*".into(), "!bastion".into()],
            "bastion"
        ));
    }

    #[test]
    fn ssh_config_blocks_and_includes() {
        let dir = tmpdir("cfg");
        std::fs::create_dir_all(dir.join("config.d")).unwrap();
        std::fs::write(
            dir.join("config.d/10-work"),
            "Host work-*\n  User worker\n\nHost work-db\n  HostName db.internal\n  ProxyJump bastion\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("config.d/20-extra"),
            "Host extra\n  HostName=extra.example.com\n  Port=2200\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("config"),
            "# global\n\
             Include config.d/*\n\
             \n\
             Host bastion jump2\n\
             \tHostName bastion.example.com\n\
             \tUser admin   # trailing comment\n\
             \tPort 2222\n\
             \tIdentityFile ~/.ssh/id_bastion\n\
             \tIdentityFile \"/keys/with space\"\n\
             \tForwardAgent yes\n\
             \n\
             Host *.example.com !secret.example.com\n\
             \tUser wildcard\n\
             \n\
             Host app\n\
             \tHostName %h.prod.example.com\n\
             \tProxyJump bastion,jump2\n\
             \n\
             Match host foo\n\
             \tUser matched\n\
             \n\
             Host *\n\
             \tUser fallback\n\
             \tIdentityFile ~/.ssh/id_ed25519\n",
        )
        .unwrap();
        let hosts = import_ssh_config(&dir.join("config")).unwrap();
        let names: Vec<_> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["work-db", "extra", "bastion", "jump2", "app"]);
        let home = home_dir().unwrap();

        let b = &hosts[2];
        assert_eq!(b.hostname, "bastion.example.com");
        assert_eq!(b.port, 2222);
        assert_eq!(b.user.as_deref(), Some("admin"));
        assert!(b.forward_agent);
        assert_eq!(
            b.identity_files,
            vec![
                home.join(".ssh/id_bastion"),
                PathBuf::from("/keys/with space"),
                home.join(".ssh/id_ed25519")
            ]
        );
        assert_eq!(hosts[3].hostname, "bastion.example.com"); // jump2 shares the block

        let w = &hosts[0];
        assert_eq!(w.hostname, "db.internal");
        assert_eq!(w.user.as_deref(), Some("worker"));
        assert_eq!(w.proxy_jump.as_deref(), Some("bastion"));
        assert!(!w.forward_agent);

        let e = &hosts[1];
        assert_eq!((e.hostname.as_str(), e.port), ("extra.example.com", 2200));
        assert_eq!(e.user.as_deref(), Some("fallback"));

        let a = &hosts[4];
        assert_eq!(a.hostname, "app.prod.example.com");
        assert_eq!(a.proxy_jump.as_deref(), Some("jump2"));
        assert_eq!(a.port, 22);
        assert_eq!(a.user.as_deref(), Some("fallback"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn include_cycle_is_safe() {
        let dir = tmpdir("cycle");
        std::fs::write(
            dir.join("a"),
            format!("Include {}\nHost one\n", dir.join("b").display()),
        )
        .unwrap();
        std::fs::write(
            dir.join("b"),
            format!("Include {}\nHost two\n", dir.join("a").display()),
        )
        .unwrap();
        let hosts = import_ssh_config(&dir.join("a")).unwrap();
        assert_eq!(hosts.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const ED: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJqEFygCOshGVndcj8dVwTO8Li1wCU2VqtKjpHkKDlor";

    #[test]
    fn known_hosts_parsing() {
        let text = format!(
            "# comment\n\
             github.com,140.82.112.3 ssh-ed25519 {ED}\n\
             [git.example.com]:2222 ssh-ed25519 {ED} some comment\n\
             [plain.example.com]:22 ssh-ed25519 {ED}\n\
             |1|abc=|def= ssh-ed25519 {ED}\n\
             @cert-authority *.example.com ssh-ed25519 {ED}\n\
             @revoked bad.example.com ssh-ed25519 {ED}\n\
             broken ssh-ed25519 notbase64!!\n\
             \n"
        );
        let hosts = parse_known_hosts(&text);
        let names: Vec<_> = hosts.iter().map(|h| h.host.as_str()).collect();
        assert_eq!(
            names,
            [
                "github.com",
                "140.82.112.3",
                "[git.example.com]:2222",
                "plain.example.com"
            ]
        );
        for h in &hosts {
            assert_eq!(h.key_type, "ssh-ed25519");
            assert_eq!(h.public_key, ED);
            assert_eq!(
                h.fingerprint,
                "SHA256:JLWYuba9vCb9E5BVgIl8qt2KkGTZmDJAjlmxsSMVrAQ"
            );
        }
    }
}
