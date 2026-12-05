//! Turning `argv` into what to do. Hand-written so `qubit` starts instantly and so flags read the
//! way kubectl and ssh users (and the agents trained on them) expect: `-n ns`, `-A`, `-l k=v`,
//! `-o yaml`, `kind/name`, and everything after `--` (or after the host) as the remote command.

use qubit_agent::proto::{KubeTarget, Op, Output};
use std::collections::HashMap;

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Action {
    Help(Option<String>),
    Version,
    /// Send to the app.
    Remote(Remote),
    /// `qubit agent …`, done here without the app.
    Agent { verb: AgentVerb, agents: Vec<String> },
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum AgentVerb {
    Install,
    Remove,
    Status,
}

/// A request for the app, plus what the command does locally around it.
#[derive(Debug, PartialEq)]
pub struct Remote {
    pub op: Op,
    /// `ssh run -i` / `kube exec -i`: read stdin and send it.
    pub read_stdin: bool,
    /// `ssh put`: the local file to upload.
    pub upload: Option<String>,
    /// `ssh get`: where to write the download (`-` for stdout).
    pub download: Option<String>,
    /// `kube apply -f`: the file to read (`-` for stdin).
    pub manifest: Option<String>,
}

impl Remote {
    fn op(op: Op) -> Self {
        Self { op, read_stdin: false, upload: None, download: None, manifest: None }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Globals {
    pub json: bool,
    pub agent: Option<String>,
}

pub type Fail = String;

/// Flag spellings → canonical name, and whether each takes a value.
const FLAGS: &[(&str, &str, bool)] = &[
    ("--json", "json", false),
    ("--agent", "agent", true),
    ("--context", "context", true),
    ("-n", "namespace", true),
    ("--namespace", "namespace", true),
    ("-A", "all-namespaces", false),
    ("--all-namespaces", "all-namespaces", false),
    ("-l", "selector", true),
    ("--selector", "selector", true),
    ("-o", "output", true),
    ("--output", "output", true),
    ("-c", "container", true),
    ("--container", "container", true),
    ("--tail", "tail", true),
    ("--since", "since", true),
    ("-p", "previous", false),
    ("--previous", "previous", false),
    ("--timestamps", "timestamps", false),
    ("-i", "stdin", false),
    ("--stdin", "stdin", false),
    ("-f", "filename", true),
    ("--filename", "filename", true),
    ("--dry-run", "dry-run", false),
    ("--replicas", "replicas", true),
    ("--for", "for", true),
    ("--show-secrets", "show-secrets", false),
    ("-h", "help", false),
    ("--help", "help", false),
];

fn lookup(token: &str) -> Option<(&'static str, bool)> {
    FLAGS.iter().find(|(spelling, _, _)| *spelling == token).map(|(_, name, takes)| (*name, *takes))
}

#[derive(Debug, Default)]
struct Parsed {
    positionals: Vec<String>,
    flags: HashMap<&'static str, String>,
    /// Everything after `--`, or after the `command_after`-th positional.
    command: Option<Vec<String>>,
}

impl Parsed {
    fn has(&self, name: &str) -> bool {
        self.flags.contains_key(name)
    }
    fn get(&self, name: &str) -> Option<String> {
        self.flags.get(name).cloned()
    }
}

/// `command_after`: once that many positionals are in, the rest of the line is the remote
/// command (flags of ours may still sit before a `--`).
fn parse(tokens: &[String], command_after: Option<usize>) -> Result<Parsed, Fail> {
    let mut p = Parsed::default();
    let dashdash = tokens.iter().position(|t| t == "--");
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if Some(i) == dashdash {
            p.command = Some(tokens[i + 1..].to_vec());
            break;
        }
        if let Some(n) = command_after
            && p.positionals.len() == n
            && dashdash.is_none()
        {
            p.command = Some(tokens[i..].to_vec());
            break;
        }
        if t.starts_with('-') && t.len() > 1 && t.parse::<f64>().is_err() {
            let (name_part, inline) = match t.split_once('=') {
                Some((n, v)) if n.starts_with("--") || n.len() == 2 => (n.to_string(), Some(v.to_string())),
                _ => (t.clone(), None),
            };
            let Some((name, takes)) = lookup(&name_part) else {
                return Err(format!("unknown flag {name_part}. Run `qubit help` for the flags each command takes."));
            };
            if takes {
                let value = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        tokens.get(i).cloned().ok_or_else(|| format!("{name_part} needs a value"))?
                    }
                };
                p.flags.insert(name, value);
            } else {
                p.flags.insert(name, String::new());
            }
        } else {
            p.positionals.push(t.clone());
        }
        i += 1;
    }
    Ok(p)
}

fn target(p: &Parsed) -> KubeTarget {
    KubeTarget { context: p.get("context"), namespace: p.get("namespace") }
}

/// `kind name` or `kind/name`.
fn kind_and_name(pos: &[String], what: &str) -> Result<(String, String), Fail> {
    match pos {
        [one] if one.contains('/') => {
            let (k, n) = one.split_once('/').unwrap();
            if k.is_empty() || n.is_empty() {
                return Err(format!("{what} needs a kind and a name, like `deploy/web` or `deploy web`"));
            }
            Ok((k.into(), n.into()))
        }
        [k, n] => Ok((k.clone(), n.clone())),
        _ => Err(format!("{what} needs a kind and a name, like `deploy/web` or `deploy web`")),
    }
}

/// `5m`, `90s`, `2h`, `1d`, or plain seconds.
pub fn duration_secs(s: &str) -> Option<i64> {
    let s = s.trim();
    let (num, mult) = match s.chars().last()? {
        's' => (&s[..s.len() - 1], 1),
        'm' => (&s[..s.len() - 1], 60),
        'h' => (&s[..s.len() - 1], 3600),
        'd' => (&s[..s.len() - 1], 86400),
        c if c.is_ascii_digit() => (s, 1),
        _ => return None,
    };
    num.parse::<i64>().ok().filter(|n| *n >= 0).map(|n| n * mult)
}

/// `host:path`.
fn remote_spec(s: &str) -> Option<(String, String)> {
    let (h, p) = s.split_once(':')?;
    (!h.is_empty() && !p.is_empty()).then(|| (h.to_string(), p.to_string()))
}

/// Pulls `--json`, `--agent` and `--help` out wherever they are (not past `--`).
fn globals(args: &mut Vec<String>) -> Result<(Globals, bool), Fail> {
    let mut g = Globals::default();
    let mut help = false;
    let stop = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let mut i = 0;
    let mut end = stop;
    while i < end {
        let a = args[i].clone();
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n == "--agent" => (n.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        match name.as_str() {
            "--json" => {
                g.json = true;
                args.remove(i);
                end -= 1;
            }
            "-h" | "--help" => {
                help = true;
                args.remove(i);
                end -= 1;
            }
            "--agent" => {
                args.remove(i);
                end -= 1;
                let v = match inline {
                    Some(v) => v,
                    None => {
                        if i >= end {
                            return Err("--agent needs a name, like --agent claude".into());
                        }
                        end -= 1;
                        args.remove(i)
                    }
                };
                g.agent = Some(v);
            }
            _ => i += 1,
        }
    }
    Ok((g, help))
}

pub fn parse_args(argv: &[String]) -> Result<(Globals, Action), Fail> {
    let mut args: Vec<String> = argv.to_vec();
    let (g, help) = globals(&mut args)?;
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if help {
        let topic = words.iter().take_while(|w| !w.starts_with('-')).take(2).cloned().collect::<Vec<_>>().join(" ");
        return Ok((g, Action::Help((!topic.is_empty()).then_some(topic))));
    }
    let rest = |n: usize| args[n.min(args.len())..].to_vec();
    let action = match words.as_slice() {
        [] | ["help"] => Action::Help(None),
        ["help", topic @ ..] => Action::Help(Some(topic.join(" "))),
        ["version"] | ["--version"] | ["-V"] => Action::Version,
        ["status", ..] => {
            parse(&rest(1), None)?;
            Action::Remote(Remote::op(Op::Status))
        }
        ["ssh"] => Action::Help(Some("ssh".into())),
        ["ssh", "hosts" | "ls" | "list", ..] => Action::Remote(Remote::op(Op::SshHosts)),
        ["ssh", "run" | "exec", ..] => {
            let p = parse(&rest(2), Some(1))?;
            let host = p.positionals.first().cloned().ok_or("ssh run needs a host: qubit ssh run <host> -- <command>")?;
            let mut command = p.command.clone().unwrap_or_default();
            if command.is_empty() {
                command = p.positionals[1..].to_vec();
            }
            if command.is_empty() {
                return Err("ssh run needs a command: qubit ssh run <host> -- <command>".into());
            }
            Action::Remote(Remote {
                read_stdin: p.has("stdin"),
                ..Remote::op(Op::SshRun { host, command: command.join(" "), stdin_b64: None })
            })
        }
        ["ssh", "put" | "upload", ..] => {
            let p = parse(&rest(2), None)?;
            let [local, remote] = p.positionals.as_slice() else {
                return Err("ssh put needs a local file and <host>:<path>".into());
            };
            let (host, remote_path) = remote_spec(remote).ok_or("ssh put needs <host>:<path> as its second argument")?;
            Action::Remote(Remote {
                upload: Some(local.clone()),
                ..Remote::op(Op::SshPut { host, remote_path, size: 0 })
            })
        }
        ["ssh", "get" | "download", ..] => {
            let p = parse(&rest(2), None)?;
            let (remote, local) = match p.positionals.as_slice() {
                [r] => (r.clone(), None),
                [r, l] => (r.clone(), Some(l.clone())),
                _ => return Err("ssh get needs <host>:<path> and a local path (or - for stdout)".into()),
            };
            let (host, remote_path) = remote_spec(&remote).ok_or("ssh get needs <host>:<path> as its first argument")?;
            let local = local.unwrap_or_else(|| {
                remote_path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("download").to_string()
            });
            Action::Remote(Remote { download: Some(local), ..Remote::op(Op::SshGet { host, remote_path }) })
        }
        ["ssh", other, ..] => return Err(format!("unknown command `ssh {other}`. Try: qubit help ssh")),
        ["kube" | "k8s" | "k"] => Action::Help(Some("kube".into())),
        ["kube" | "k8s" | "k", "contexts" | "ctx", ..] => Action::Remote(Remote::op(Op::KubeContexts)),
        ["kube" | "k8s" | "k", "get", ..] => {
            let p = parse(&rest(2), None)?;
            let (kind, name) = match p.positionals.as_slice() {
                [k] if k.contains('/') => {
                    let (a, b) = k.split_once('/').unwrap();
                    (a.to_string(), Some(b.to_string()))
                }
                [k] => (k.clone(), None),
                [k, n] => (k.clone(), Some(n.clone())),
                [] => return Err("kube get needs a kind, like `qubit kube get pods`".into()),
                _ => return Err("kube get takes a kind and at most one name".into()),
            };
            let output = match p.get("output") {
                Some(o) => Output::parse(&o).ok_or(format!("-o {o}: use json, yaml, wide or name"))?,
                None => Output::Table,
            };
            Action::Remote(Remote::op(Op::KubeGet {
                target: target(&p),
                kind,
                name,
                all_namespaces: p.has("all-namespaces"),
                selector: p.get("selector"),
                output,
                show_secrets: p.has("show-secrets"),
            }))
        }
        ["kube" | "k8s" | "k", "describe", ..] => {
            let p = parse(&rest(2), None)?;
            let (kind, name) = kind_and_name(&p.positionals, "kube describe")?;
            Action::Remote(Remote::op(Op::KubeDescribe { target: target(&p), kind, name }))
        }
        ["kube" | "k8s" | "k", "logs" | "log", ..] => {
            let p = parse(&rest(2), None)?;
            let pod = match p.positionals.as_slice() {
                [pod] => pod.trim_start_matches("pod/").trim_start_matches("pods/").to_string(),
                _ => return Err("kube logs needs one pod: qubit kube logs <pod> [-c container]".into()),
            };
            let tail = match p.get("tail") {
                Some(t) => Some(t.parse::<i64>().map_err(|_| format!("--tail {t}: use a number of lines"))?),
                None => None,
            };
            let since_seconds = match p.get("since") {
                Some(s) => Some(duration_secs(&s).ok_or(format!("--since {s}: use 30s, 5m, 2h or 1d"))?),
                None => None,
            };
            Action::Remote(Remote::op(Op::KubeLogs {
                target: target(&p),
                pod,
                container: p.get("container"),
                tail,
                since_seconds,
                previous: p.has("previous"),
                timestamps: p.has("timestamps"),
            }))
        }
        ["kube" | "k8s" | "k", "exec", ..] => {
            let p = parse(&rest(2), Some(1))?;
            let pod = p.positionals.first().cloned().ok_or("kube exec needs a pod: qubit kube exec <pod> -- <command>")?;
            let mut command = p.command.clone().unwrap_or_default();
            if command.is_empty() {
                command = p.positionals[1..].to_vec();
            }
            if command.is_empty() {
                return Err("kube exec needs a command: qubit kube exec <pod> -- <command>".into());
            }
            Action::Remote(Remote {
                read_stdin: p.has("stdin"),
                ..Remote::op(Op::KubeExec {
                    target: target(&p),
                    pod: pod.trim_start_matches("pod/").to_string(),
                    container: p.get("container"),
                    command,
                    stdin_b64: None,
                })
            })
        }
        ["kube" | "k8s" | "k", "events" | "ev", ..] => {
            let p = parse(&rest(2), None)?;
            Action::Remote(Remote::op(Op::KubeEvents {
                target: target(&p),
                all_namespaces: p.has("all-namespaces"),
                for_object: p.get("for").or_else(|| p.positionals.first().cloned()),
            }))
        }
        ["kube" | "k8s" | "k", "apply", ..] => {
            let p = parse(&rest(2), None)?;
            let file = p.get("filename").ok_or("kube apply needs -f <file> (or -f - for stdin)")?;
            Action::Remote(Remote {
                manifest: Some(file),
                ..Remote::op(Op::KubeApply { target: target(&p), manifest: String::new(), dry_run: p.has("dry-run") })
            })
        }
        ["kube" | "k8s" | "k", "delete", ..] => {
            let p = parse(&rest(2), None)?;
            let (kind, name) = kind_and_name(&p.positionals, "kube delete")?;
            Action::Remote(Remote::op(Op::KubeDelete { target: target(&p), kind, name }))
        }
        ["kube" | "k8s" | "k", "scale", ..] => {
            let p = parse(&rest(2), None)?;
            let (kind, name) = kind_and_name(&p.positionals, "kube scale")?;
            let r = p.get("replicas").ok_or("kube scale needs --replicas N")?;
            let replicas = r.parse::<i32>().ok().filter(|n| *n >= 0).ok_or(format!("--replicas {r}: use a number, 0 or more"))?;
            Action::Remote(Remote::op(Op::KubeScale { target: target(&p), kind, name, replicas }))
        }
        ["kube" | "k8s" | "k", "restart" | "rollout-restart", ..] => {
            let p = parse(&rest(2), None)?;
            let (kind, name) = kind_and_name(&p.positionals, "kube restart")?;
            Action::Remote(Remote::op(Op::KubeRestart { target: target(&p), kind, name }))
        }
        ["kube" | "k8s" | "k", other, ..] => return Err(format!("unknown command `kube {other}`. Try: qubit help kube")),
        ["agent" | "agents"] => Action::Help(Some("agent".into())),
        ["agent" | "agents", verb, names @ ..] => {
            let verb = match *verb {
                "install" | "update" => AgentVerb::Install,
                "remove" | "uninstall" => AgentVerb::Remove,
                "status" => AgentVerb::Status,
                other => return Err(format!("unknown command `agent {other}`. Use install, remove or status")),
            };
            Action::Agent { verb, agents: names.iter().map(|s| s.to_string()).collect() }
        }
        [other, ..] => return Err(format!("unknown command `{other}`. Run `qubit help`.")),
    };
    Ok((g, action))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Result<(Globals, Action), Fail> {
        let argv: Vec<String> = line.split_whitespace().map(String::from).collect();
        parse_args(&argv)
    }

    fn op(line: &str) -> Op {
        match p(line).unwrap().1 {
            Action::Remote(r) => r.op,
            a => panic!("{line}: {a:?}"),
        }
    }

    #[test]
    fn ssh_run_takes_the_rest_as_the_command() {
        assert_eq!(
            op("ssh run web-1 -- ls -la /var/log"),
            Op::SshRun { host: "web-1".into(), command: "ls -la /var/log".into(), stdin_b64: None }
        );
        // Without `--`, everything after the host is the command, flags included.
        assert_eq!(
            op("ssh run web-1 ls -la"),
            Op::SshRun { host: "web-1".into(), command: "ls -la".into(), stdin_b64: None }
        );
        // Our flags may sit before `--`, and globals anywhere before it.
        let (g, a) = p("--agent codex ssh run web-1 -i --json -- grep -n x").unwrap();
        assert!(g.json);
        assert_eq!(g.agent.as_deref(), Some("codex"));
        let Action::Remote(r) = a else { panic!() };
        assert!(r.read_stdin);
        assert_eq!(r.op, Op::SshRun { host: "web-1".into(), command: "grep -n x".into(), stdin_b64: None });
        // --json after `--` belongs to the remote command.
        let (g, a) = p("ssh run web-1 -- jq --json").unwrap();
        assert!(!g.json);
        assert!(matches!(a, Action::Remote(Remote { op: Op::SshRun { command, .. }, .. }) if command == "jq --json"));
        assert!(p("ssh run web-1").is_err());
        assert!(p("ssh run").is_err());
    }

    #[test]
    fn ssh_put_and_get() {
        let Action::Remote(r) = p("ssh put ./app.conf web-1:/etc/app.conf").unwrap().1 else { panic!() };
        assert_eq!(r.upload.as_deref(), Some("./app.conf"));
        assert_eq!(r.op, Op::SshPut { host: "web-1".into(), remote_path: "/etc/app.conf".into(), size: 0 });
        let Action::Remote(r) = p("ssh get web-1:/var/log/syslog -").unwrap().1 else { panic!() };
        assert_eq!(r.download.as_deref(), Some("-"));
        let Action::Remote(r) = p("ssh get web-1:/var/log/syslog").unwrap().1 else { panic!() };
        assert_eq!(r.download.as_deref(), Some("syslog"));
        assert!(p("ssh put a b").is_err());
    }

    #[test]
    fn kube_get_flags() {
        assert_eq!(
            op("kube get po -n kube-system -l app=dns -o wide --context kind-x"),
            Op::KubeGet {
                target: KubeTarget { context: Some("kind-x".into()), namespace: Some("kube-system".into()) },
                kind: "po".into(),
                name: None,
                all_namespaces: false,
                selector: Some("app=dns".into()),
                output: Output::Wide,
                show_secrets: false,
            }
        );
        assert!(matches!(op("kube get deploy/web -o=yaml"), Op::KubeGet { name: Some(n), output: Output::Yaml, .. } if n == "web"));
        assert!(matches!(op("k get pods -A"), Op::KubeGet { all_namespaces: true, .. }));
        assert!(p("kube get pods -o xml").is_err());
        assert!(p("kube get").is_err());
        assert!(p("kube get pods --bogus").unwrap_err().contains("unknown flag"));
    }

    #[test]
    fn kube_logs_exec_and_writes() {
        assert_eq!(
            op("kube logs web-7f9 -c app --tail 50 --since 5m -p -n prod"),
            Op::KubeLogs {
                target: KubeTarget { context: None, namespace: Some("prod".into()) },
                pod: "web-7f9".into(),
                container: Some("app".into()),
                tail: Some(50),
                since_seconds: Some(300),
                previous: true,
                timestamps: false,
            }
        );
        assert!(matches!(op("kube exec web-7f9 -c app -- sh -c 'echo hi'"), Op::KubeExec { command, container: Some(c), .. } if command[0] == "sh" && c == "app"));
        assert!(matches!(op("kube scale deploy/web --replicas 3"), Op::KubeScale { replicas: 3, .. }));
        assert!(matches!(op("kube restart deployment web -n prod"), Op::KubeRestart { kind, name, .. } if kind == "deployment" && name == "web"));
        assert!(matches!(op("kube delete pod web-1"), Op::KubeDelete { .. }));
        assert!(p("kube scale deploy/web").is_err());
        assert!(p("kube scale deploy/web --replicas -1").is_err());
        let Action::Remote(r) = p("kube apply -f - --dry-run").unwrap().1 else { panic!() };
        assert_eq!(r.manifest.as_deref(), Some("-"));
        assert!(matches!(r.op, Op::KubeApply { dry_run: true, .. }));
        assert!(matches!(op("kube events --for deploy/web"), Op::KubeEvents { for_object: Some(o), .. } if o == "deploy/web"));
    }

    #[test]
    fn help_version_and_agents() {
        assert_eq!(p("").unwrap().1, Action::Help(None));
        assert_eq!(p("help kube").unwrap().1, Action::Help(Some("kube".into())));
        assert_eq!(p("kube get --help").unwrap().1, Action::Help(Some("kube get".into())));
        assert_eq!(p("--version").unwrap().1, Action::Version);
        assert_eq!(
            p("agent install codex muse").unwrap().1,
            Action::Agent { verb: AgentVerb::Install, agents: vec!["codex".into(), "muse".into()] }
        );
        assert!(p("frobnicate").is_err());
        assert!(p("--agent").is_err());
    }

    #[test]
    fn durations() {
        assert_eq!(duration_secs("90"), Some(90));
        assert_eq!(duration_secs("90s"), Some(90));
        assert_eq!(duration_secs("5m"), Some(300));
        assert_eq!(duration_secs("2h"), Some(7200));
        assert_eq!(duration_secs("1d"), Some(86400));
        assert_eq!(duration_secs("soon"), None);
        assert_eq!(duration_secs("-5m"), None);
    }
}
