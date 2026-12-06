//! `qubit`: Kubernetes and SSH for people and coding agents, through the Qubit app.
//! See `help.rs` for the commands; `qubit_agent::proto` for what goes over the socket.

mod args;
mod help;

use args::{Action, AgentVerb, Globals, Remote};
use qubit_agent::caller::{self, AgentKind};
use qubit_agent::client::Client;
use qubit_agent::proto::{self, ClientFrame, ErrorCode, Frame, Op, PROTOCOL_VERSION, Request, WaitReason};
use qubit_agent::skills;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let code = match args::parse_args(&argv) {
        Ok((g, action)) => run(&g, action),
        Err(msg) => {
            let json = argv.iter().any(|a| a == "--json");
            fail(json, ErrorCode::Usage, &msg)
        }
    };
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}

fn fail(json: bool, code: ErrorCode, message: &str) -> i32 {
    if json {
        let v = serde_json::json!({"error": {"code": code, "message": message}});
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
    } else {
        eprintln!("qubit: {message}");
    }
    code.exit_code()
}

fn run(g: &Globals, action: Action) -> i32 {
    match action {
        Action::Help(topic) => {
            print!("{}", help::topic(topic.as_deref()));
            0
        }
        Action::Version => {
            println!("qubit {VERSION}");
            0
        }
        Action::Agent { verb, agents } => agent_command(g, verb, &agents),
        Action::Remote(r) => match remote(g, r) {
            Ok(code) => code,
            Err((code, msg)) => fail(g.json, code, &msg),
        },
    }
}

// ---------------------------------------------------------------------------------------------
// Talking to the app
// ---------------------------------------------------------------------------------------------

type Failure = (ErrorCode, String);

fn failed(e: impl std::fmt::Display) -> Failure {
    (ErrorCode::Failed, e.to_string())
}

/// Connects, starting the app when it isn't running.
fn connect() -> Result<Client, Failure> {
    let socket = proto::socket_path(&proto::default_data_dir());
    if let Ok(c) = Client::connect(&socket) {
        return Ok(c);
    }
    eprintln!("qubit: starting Qubit…");
    launch_app()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(c) = Client::connect(&socket) {
            return Ok(c);
        }
    }
    Err((
        ErrorCode::Unavailable,
        "Qubit didn't answer. Open Qubit and try again.".into(),
    ))
}

/// `open -g -b app.tryloopy.qubit`, or `$QUBIT_APP` (an .app to `open`, or a binary to start).
fn launch_app() -> Result<(), Failure> {
    let unavailable = |why: String| (ErrorCode::Unavailable, why);
    let status = match std::env::var_os("QUBIT_APP").filter(|p| !p.is_empty()) {
        Some(p) if Path::new(&p).extension().is_some_and(|e| e == "app") => {
            std::process::Command::new("/usr/bin/open").arg("-g").arg("-a").arg(&p).status()
        }
        Some(p) => {
            return std::process::Command::new(&p)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| unavailable(format!("couldn't start {}: {e}", Path::new(&p).display())));
        }
        // Windows: Qubit.exe in the install folder this command's `bin` sits in.
        None if cfg!(windows) => {
            let app = std::env::current_exe()
                .ok()
                .and_then(|e| Some(e.parent()?.parent()?.join("Qubit.exe")))
                .filter(|p| p.is_file())
                .ok_or_else(|| unavailable("Qubit isn't installed. Get it from https://usequbit.app, then try again.".into()))?;
            return std::process::Command::new(&app)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| unavailable(format!("couldn't start {}: {e}", app.display())));
        }
        // Linux: `Qubit` beside this command's `bin` folder, or the AppImage it was mirrored from.
        None if !cfg!(target_os = "macos") => {
            let bundle = std::env::current_exe()
                .ok()
                .and_then(|e| e.canonicalize().ok())
                .and_then(|e| Some(e.parent()?.parent()?.to_path_buf()));
            let app = bundle
                .as_ref()
                .map(|b| b.join("Qubit"))
                .filter(|p| p.is_file())
                .or_else(|| {
                    let noted = std::fs::read_to_string(bundle.as_ref()?.join("APPIMAGE")).ok()?;
                    Some(std::path::PathBuf::from(noted.trim())).filter(|p| p.is_file())
                })
                .ok_or_else(|| unavailable("Qubit isn't installed. Get it from https://usequbit.app, then try again.".into()))?;
            let mut cmd = std::process::Command::new(&app);
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            return cmd
                .spawn()
                .map(|_| ())
                .map_err(|e| unavailable(format!("couldn't start {}: {e}", app.display())));
        }
        None => std::process::Command::new("/usr/bin/open")
            .args(["-g", "-b", proto::APP_BUNDLE_ID])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status(),
    };
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => Err(unavailable(
            "Qubit isn't installed. Get it from https://usequbit.app, then try again.".into(),
        )),
    }
}

fn read_stdin() -> Result<Vec<u8>, Failure> {
    let mut buf = Vec::new();
    std::io::stdin().read_to_end(&mut buf).map_err(|e| failed(format!("reading stdin: {e}")))?;
    Ok(buf)
}

fn remote(g: &Globals, mut r: Remote) -> Result<i32, Failure> {
    let usage = |m: String| (ErrorCode::Usage, m);
    // Local inputs first, so a typo fails before anyone is asked to approve anything.
    if r.read_stdin {
        let bytes = read_stdin()?;
        match &mut r.op {
            Op::SshRun { stdin_b64, .. } | Op::KubeExec { stdin_b64, .. } => *stdin_b64 = Some(proto::b64(&bytes)),
            _ => {}
        }
    }
    if let (Some(file), Op::KubeApply { manifest, .. }) = (&r.manifest, &mut r.op) {
        let bytes = if file == "-" {
            read_stdin()?
        } else {
            std::fs::read(file).map_err(|e| usage(format!("{file}: {e}")))?
        };
        *manifest = String::from_utf8(bytes).map_err(|_| usage(format!("{file} isn't text")))?;
    }
    let mut upload = None;
    if let (Some(local), Op::SshPut { size, .. }) = (&r.upload, &mut r.op) {
        let meta = std::fs::metadata(local).map_err(|e| usage(format!("{local}: {e}")))?;
        if meta.is_dir() {
            return Err(usage(format!("{local} is a folder; tar it first, then put the archive")));
        }
        *size = meta.len();
        upload = Some(std::fs::File::open(local).map_err(|e| usage(format!("{local}: {e}")))?);
    }
    let mut download: Option<Box<dyn Write>> = None;
    let mut download_path: Option<PathBuf> = None;
    if let Some(local) = &r.download {
        if local == "-" {
            download = Some(Box::new(std::io::stdout()));
        } else {
            let mut path = PathBuf::from(local);
            if path.is_dir()
                && let Op::SshGet { remote_path, .. } = &r.op
            {
                path = path.join(remote_path.rsplit('/').next().unwrap_or("download"));
            }
            let tmp = path.with_extension("qubit-part");
            let f = std::fs::File::create(&tmp).map_err(|e| usage(format!("{}: {e}", tmp.display())))?;
            download = Some(Box::new(std::io::BufWriter::new(f)));
            download_path = Some(path);
        }
    }

    let streams_output = matches!(r.op, Op::SshRun { .. } | Op::KubeExec { .. });
    let mut client = connect()?;
    let request = Request { v: PROTOCOL_VERSION, caller: caller::caller(g.agent.as_deref()), op: r.op };
    client.send(&request).map_err(failed)?;

    let mut captured: (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    let mut downloaded: u64 = 0;
    let mut waited: Option<WaitReason> = None;
    let mut result: Option<(serde_json::Value, Option<String>)> = None;
    loop {
        let frame = client.next_frame().map_err(failed)?.ok_or_else(|| failed("Qubit closed the connection"))?;
        match frame {
            Frame::Wait { reason, message } => {
                if waited != Some(reason) {
                    eprintln!("qubit: {message}");
                    waited = Some(reason);
                }
            }
            Frame::Out { fd, b64 } => {
                let bytes = proto::unb64(&b64).map_err(failed)?;
                if g.json && streams_output {
                    if fd == 2 { captured.1.extend(bytes) } else { captured.0.extend(bytes) }
                } else if fd == 2 {
                    let _ = std::io::stderr().write_all(&bytes);
                } else {
                    let mut out = std::io::stdout();
                    if out.write_all(&bytes).is_err() {
                        return Ok(0); // stdout closed (`| head`): stop quietly.
                    }
                    let _ = out.flush();
                }
            }
            Frame::Ready => {
                let mut f = upload.take().ok_or_else(|| failed("Qubit asked for an upload nobody started"))?;
                let mut buf = vec![0u8; proto::CHUNK];
                loop {
                    let n = f.read(&mut buf).map_err(failed)?;
                    if n == 0 {
                        break;
                    }
                    client.send_frame(&ClientFrame::Data { b64: proto::b64(&buf[..n]) }).map_err(failed)?;
                }
                client.send_frame(&ClientFrame::Eof).map_err(failed)?;
            }
            Frame::Data { b64 } => {
                let bytes = proto::unb64(&b64).map_err(failed)?;
                downloaded += bytes.len() as u64;
                if let Some(w) = download.as_mut() {
                    w.write_all(&bytes).map_err(failed)?;
                }
            }
            Frame::Result { data, text } => result = Some((data, text)),
            Frame::Exit { code } => {
                if let Some(mut w) = download.take() {
                    w.flush().map_err(failed)?;
                    drop(w);
                    if let Some(path) = &download_path {
                        std::fs::rename(path.with_extension("qubit-part"), path).map_err(failed)?;
                    }
                }
                if g.json && streams_output {
                    let v = serde_json::json!({
                        "exit_code": code,
                        "stdout": String::from_utf8_lossy(&captured.0),
                        "stderr": String::from_utf8_lossy(&captured.1),
                    });
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                } else if let Some((data, text)) = result {
                    if g.json {
                        println!("{}", serde_json::to_string_pretty(&data).unwrap());
                    } else if let Some(t) = text {
                        print!("{t}");
                        if !t.is_empty() && !t.ends_with('\n') {
                            println!();
                        }
                    } else {
                        println!("{}", serde_json::to_string_pretty(&data).unwrap());
                    }
                } else if g.json && download_path.is_some() {
                    println!("{}", serde_json::json!({"bytes": downloaded, "path": download_path}));
                }
                return Ok(code);
            }
            Frame::Error { code, message } => {
                if let Some(path) = &download_path {
                    let _ = std::fs::remove_file(path.with_extension("qubit-part"));
                }
                return Err((code, message));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// qubit agent install | remove | status (local, no app needed)
// ---------------------------------------------------------------------------------------------

/// `Contents/Resources/agents` next to this binary (`Contents/Resources/bin/qubit`), or
/// `$QUBIT_AGENT_RESOURCES`.
fn agent_resources() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("QUBIT_AGENT_RESOURCES").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let res = exe.parent()?.parent()?.join("agents");
    res.join("skills").is_dir().then_some(res)
}

fn agent_command(g: &Globals, verb: AgentVerb, names: &[String]) -> i32 {
    let mut wanted = Vec::new();
    for n in names {
        match AgentKind::from_id(n) {
            Some(k) => wanted.push(k),
            None => return fail(g.json, ErrorCode::Usage, &format!("unknown agent `{n}`: use claude, codex or muse")),
        }
    }
    let Some(resources) = agent_resources() else {
        return fail(
            g.json,
            ErrorCode::Unavailable,
            "This qubit isn't the one inside Qubit.app, so it has no skill to install. Use /usr/local/bin/qubit or the app's Agents settings.",
        );
    };
    let env: std::collections::HashMap<String, String> = std::env::vars().collect();
    let home = proto::home_dir();
    let (path, found) = skills::detect(&env);
    let mut env_for_agents = env.clone();
    env_for_agents.insert("PATH".into(), path);
    let surroundings = skills::Surroundings {
        resources,
        env: env_for_agents,
        home,
        records: skills::Records::in_data_dir(&proto::default_data_dir()),
    };
    let mut rows = Vec::new();
    let mut code = 0;
    for (kind, exe) in found {
        if !wanted.is_empty() && !wanted.contains(&kind) {
            continue;
        }
        let Some(exe) = exe else {
            rows.push(serde_json::json!({"agent": kind.id(), "name": kind.name(), "installed": false, "state": "not installed"}));
            continue;
        };
        let plan = skills::plan(kind, &exe, &surroundings);
        let state = match verb {
            AgentVerb::Status => match skills::plan_state(&plan) {
                Ok(s) => format!("{s:?}").to_lowercase(),
                Err(e) => {
                    code = 1;
                    format!("failed: {e:#}")
                }
            },
            AgentVerb::Install | AgentVerb::Remove => {
                let o = skills::reconcile_plan(&plan, verb == AgentVerb::Install);
                if matches!(o, skills::Outcome::Failed(_)) {
                    code = 1;
                }
                o.label()
            }
        };
        rows.push(serde_json::json!({"agent": kind.id(), "name": kind.name(), "installed": true, "path": exe, "state": state}));
    }
    if g.json {
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
    } else {
        for r in &rows {
            println!("{:<12} {}", r["name"].as_str().unwrap_or(""), r["state"].as_str().unwrap_or(""));
        }
    }
    code
}
