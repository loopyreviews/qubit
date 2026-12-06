//! Live integration tests against a real SSH server.
//!
//! They are `#[ignore]`d so CI never needs the host. Run them with:
//!
//! ```sh
//! QUBIT_SSH_TEST_HOST=user@host QUBIT_SSH_TEST_KEY=~/.ssh/id_ed25519 \
//!     cargo test -p qubit-ssh --test live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The key must already be authorized on the host. Tests only touch fresh directories under
//! `/tmp/qubit-ssh-test-*` on the server and remove them afterwards; servers they start (python
//! http.server) are bound to 127.0.0.1 and stopped at the end.

use qubit_model::{ForwardKind, HostKeyInfo, KeyAlgorithm, KnownHost, SshStatus};
use qubit_ssh::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

struct Target {
    user: String,
    host: String,
    key_pem: String,
}

fn target() -> Target {
    let spec = std::env::var("QUBIT_SSH_TEST_HOST").expect(
        "set QUBIT_SSH_TEST_HOST=user@host (and QUBIT_SSH_TEST_KEY=path) to run live tests",
    );
    let (user, host) = spec
        .split_once('@')
        .expect("QUBIT_SSH_TEST_HOST must be user@host");
    let key_path =
        std::env::var("QUBIT_SSH_TEST_KEY").expect("set QUBIT_SSH_TEST_KEY=path/to/private/key");
    let key_path = match key_path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap()).join(rest),
        None => PathBuf::from(key_path),
    };
    Target {
        user: user.to_string(),
        host: host.to_string(),
        key_pem: std::fs::read_to_string(&key_path).expect("read test key"),
    }
}

fn key_auth(pem: &str) -> SshAuth {
    SshAuth::Key {
        private_key: pem.to_string(),
        passphrase: None,
        certificate: None,
    }
}

fn base_config(t: &Target) -> SshConfig {
    SshConfig {
        host: t.host.clone(),
        port: 22,
        username: t.user.clone(),
        auth: vec![key_auth(&t.key_pem)],
        keepalive_secs: 5,
        term: "xterm-256color".into(),
        cols: 80,
        rows: 24,
        ..Default::default()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum HostKeyPolicy {
    Trust,
    Reject,
    Drop,
}

/// Drives a session's events and records everything.
struct Live {
    handle: SshSessionHandle,
    rx: mpsc::UnboundedReceiver<SshEvent>,
    policy: HostKeyPolicy,
    out: Vec<u8>,
    host_keys: Vec<HostKeyInfo>,
    statuses: Vec<SshStatus>,
    prompts: usize,
    latencies: Vec<Duration>,
    exit: Option<Option<u32>>,
    started: Instant,
    first_output: Option<Duration>,
    connected_at: Option<Duration>,
}

impl Live {
    fn spawn(config: SshConfig, policy: HostKeyPolicy) -> Self {
        let started = Instant::now();
        let (handle, rx) = spawn_ssh_session(config);
        Live {
            handle,
            rx,
            policy,
            out: Vec::new(),
            host_keys: Vec::new(),
            statuses: Vec::new(),
            prompts: 0,
            latencies: Vec::new(),
            exit: None,
            started,
            first_output: None,
            connected_at: None,
        }
    }

    fn handle_event(&mut self, ev: SshEvent) {
        match ev {
            SshEvent::Status(s) => {
                if s == SshStatus::Connected {
                    self.connected_at = Some(self.started.elapsed());
                }
                self.statuses.push(s);
            }
            SshEvent::HostKey { info, reply } => {
                self.host_keys.push(info);
                match self.policy {
                    HostKeyPolicy::Trust => reply.trust(),
                    HostKeyPolicy::Reject => reply.reject(),
                    HostKeyPolicy::Drop => drop(reply),
                }
            }
            SshEvent::Prompt { prompts, .. } => {
                self.prompts += 1;
                self.handle
                    .answer_prompt(vec![String::new(); prompts.len()]);
            }
            SshEvent::Output(bytes) => {
                if self.first_output.is_none() && self.connected_at.is_some() {
                    self.first_output = Some(self.started.elapsed());
                }
                self.out.extend_from_slice(&bytes);
            }
            SshEvent::Latency(d) => self.latencies.push(d),
            SshEvent::Exit(code) => self.exit = Some(code),
        }
    }

    /// Process events until `pred` holds (or the session ends / times out).
    async fn until(&mut self, secs: u64, pred: impl Fn(&Live) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
        loop {
            if pred(self) {
                return true;
            }
            if self.exit.is_some() {
                return false;
            }
            match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                Ok(Some(ev)) => self.handle_event(ev),
                Ok(None) | Err(_) => return pred(self),
            }
        }
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.out).to_string()
    }

    fn connected(&self) -> bool {
        self.statuses.contains(&SshStatus::Connected)
    }

    fn disconnect_reason(&self) -> String {
        self.statuses
            .iter()
            .rev()
            .find_map(|s| match s {
                SshStatus::Disconnected(r) => Some(r.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn run(&self, cmd: &str) {
        self.handle.write(format!("{cmd}\n").into_bytes());
    }

    async fn close(mut self) {
        self.handle.close();
        self.until(10, |l| l.exit.is_some()).await;
    }
}

/// Learn the host key through the prompt flow, so other tests start from a trusted state.
async fn trusted(t: &Target, host: &str) -> Vec<KnownHost> {
    let mut config = base_config(t);
    config.host = host.to_string();
    let mut live = Live::spawn(config, HostKeyPolicy::Trust);
    assert!(
        live.until(30, |l| l.connected()).await,
        "connect failed: {}",
        live.disconnect_reason()
    );
    let known = live
        .host_keys
        .iter()
        .map(|i| KnownHost {
            host: i.host.clone(),
            key_type: i.key_type.clone(),
            public_key: i.public_key.clone(),
            fingerprint: i.fingerprint.clone(),
            added_at: None,
        })
        .collect();
    live.close().await;
    known
}

fn unique(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    format!("{prefix}-{}-{nanos}", std::process::id())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn host_key_prompt_then_trust() {
    let t = target();

    // Unknown key: prompt with no previous fingerprint, then trust.
    let mut live = Live::spawn(base_config(&t), HostKeyPolicy::Trust);
    assert!(
        live.until(30, |l| l.connected()).await,
        "{}",
        live.disconnect_reason()
    );
    assert_eq!(live.host_keys.len(), 1);
    let info = live.host_keys[0].clone();
    assert_eq!(info.host, t.host);
    assert!(
        info.fingerprint.starts_with("SHA256:"),
        "{}",
        info.fingerprint
    );
    assert_eq!(info.previous_fingerprint, None);
    assert_eq!(
        fingerprint_of(&info.key_type, &info.public_key).as_deref(),
        Some(info.fingerprint.as_str())
    );
    let order: Vec<_> = live
        .statuses
        .iter()
        .map(|s| s.label().to_string())
        .collect();
    println!("status order: {order:?}");
    assert_eq!(
        &order[..],
        [
            "Resolving",
            "Connecting",
            "Verifying host key",
            "Connecting",
            "Authenticating",
            "Connected"
        ]
    );
    live.close().await;

    // Known key: no prompt.
    let known = vec![KnownHost {
        host: info.host.clone(),
        key_type: info.key_type.clone(),
        public_key: info.public_key.clone(),
        fingerprint: info.fingerprint.clone(),
        added_at: None,
    }];
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.connected()).await,
        "{}",
        live.disconnect_reason()
    );
    assert!(live.host_keys.is_empty());
    live.close().await;

    // Changed key (same type, different blob): prompt carries the old fingerprint; reject.
    let fake = generate_key(KeyAlgorithm::Ed25519, "fake", None).unwrap();
    let fake_b64 = fake
        .public_key
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_string();
    let mut config = base_config(&t);
    config.known_hosts = vec![KnownHost {
        host: info.host.clone(),
        key_type: "ssh-ed25519".into(),
        public_key: fake_b64,
        fingerprint: fake.fingerprint.clone(),
        added_at: None,
    }];
    let mut live = Live::spawn(config.clone(), HostKeyPolicy::Reject);
    assert!(!live.until(30, |l| l.connected()).await);
    assert_eq!(live.exit, Some(None));
    if info.key_type == "ssh-ed25519" {
        assert_eq!(
            live.host_keys[0].previous_fingerprint.as_deref(),
            Some(fake.fingerprint.as_str())
        );
        assert!(
            live.disconnect_reason().contains("CHANGED"),
            "{}",
            live.disconnect_reason()
        );
    }
    println!("rejected: {}", live.disconnect_reason());

    // Dropped reply counts as reject.
    let mut config = base_config(&t);
    config.known_hosts.clear();
    let mut live = Live::spawn(config, HostKeyPolicy::Drop);
    assert!(!live.until(30, |l| l.connected()).await);
    assert_eq!(live.exit, Some(None));
    assert!(
        live.disconnect_reason().contains("dismissed"),
        "{}",
        live.disconnect_reason()
    );
    println!("dropped: {}", live.disconnect_reason());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn shell_output_exit_code_and_latency() {
    let t = target();
    let mut config = base_config(&t);
    config.known_hosts = trusted(&t, &t.host).await;
    config.env = vec![("LC_QUBIT_TEST".into(), "1".into())];
    config.startup_command = Some("echo QUBIT_$((6*7))".into());
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.output().contains("QUBIT_42")).await,
        "{}\n{}",
        live.disconnect_reason(),
        live.output()
    );
    println!(
        "connected after {:?}, first output after {:?}",
        live.connected_at.unwrap(),
        live.first_output.unwrap()
    );
    assert!(live.until(10, |l| !l.latencies.is_empty()).await);
    println!("keepalive RTT: {:?}", live.latencies);

    // Keystroke echo round trip (what a user feels when typing).
    let mut echo = Vec::new();
    for i in 0..10 {
        let marker = format!("Z{i}Q");
        let before = live.out.len();
        let t0 = Instant::now();
        live.handle.write(marker.clone().into_bytes());
        assert!(
            live.until(5, |l| String::from_utf8_lossy(&l.out[before..])
                .contains(&marker))
                .await
        );
        echo.push(t0.elapsed());
        live.handle.write(vec![0x15]); // ^U: clear the line
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    echo.sort();
    println!(
        "keystroke echo RTT: min {:?} median {:?} max {:?}",
        echo[0],
        echo[echo.len() / 2],
        echo[echo.len() - 1]
    );

    live.run("exit 7");
    assert!(live.until(10, |l| l.exit.is_some()).await);
    assert_eq!(live.exit, Some(Some(7)));
    assert!(
        live.disconnect_reason().contains("code 7"),
        "{}",
        live.disconnect_reason()
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn resize_changes_pty_size() {
    let t = target();
    let mut config = base_config(&t);
    config.known_hosts = trusted(&t, &t.host).await;
    config.cols = 90;
    config.rows = 30;
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(live.until(30, |l| l.connected()).await);
    live.run("echo SIZE=$(stty size | tr ' ' x)");
    assert!(
        live.until(10, |l| l.output().contains("SIZE=30x90")).await,
        "{}",
        live.output()
    );
    live.handle.resize(132, 43);
    tokio::time::sleep(Duration::from_millis(200)).await;
    live.run("echo SIZE=$(stty size | tr ' ' x)");
    assert!(
        live.until(10, |l| l.output().contains("SIZE=43x132")).await,
        "{}",
        live.output()
    );
    live.close().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn sftp_round_trip() {
    let t = target();
    let mut config = base_config(&t);
    config.known_hosts = trusted(&t, &t.host).await;
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    // sftp() waits for the connection to be authenticated by itself (events keep queueing).
    let t0 = Instant::now();
    let sftp = tokio::time::timeout(Duration::from_secs(30), live.handle.sftp())
        .await
        .expect("sftp timed out")
        .expect("sftp");
    println!("SFTP ready {:?} after spawn", t0.elapsed());
    assert!(live.until(5, |l| l.connected()).await);
    let home = sftp.home_dir().await.unwrap();
    assert!(home.starts_with('/'), "{home}");

    let dir = format!("/tmp/{}", unique("qubit-ssh-test"));
    sftp.mkdir(&dir).await.unwrap();
    sftp.mkdir(&format!("{dir}/sub")).await.unwrap();

    // 3 MiB of pseudo-random data.
    let local_dir = std::env::temp_dir().join(unique("qubit-ssh-local"));
    std::fs::create_dir_all(&local_dir).unwrap();
    let src = local_dir.join("up.bin");
    let mut data = vec![0u8; 3 * 1024 * 1024 + 123];
    let mut x: u64 = 0x9E3779B97F4A7C15;
    for b in data.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
    std::fs::write(&src, &data).unwrap();

    let (ptx, mut prx) = mpsc::unbounded_channel();
    let t0 = Instant::now();
    sftp.upload(&src, &format!("{dir}/up.bin"), ptx)
        .await
        .unwrap();
    let up_time = t0.elapsed();
    let mut last = (0, 0);
    let mut steps = 0;
    while let Ok(p) = prx.try_recv() {
        assert!(p.0 >= last.0);
        last = p;
        steps += 1;
    }
    assert_eq!(last, (data.len() as u64, data.len() as u64));
    assert!(steps > 2, "progress should stream ({steps} updates)");

    let entries = sftp.list_dir(&dir).await.unwrap();
    let names: Vec<_> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.is_dir))
        .collect();
    assert_eq!(names, [("sub", true), ("up.bin", false)]);
    let file = &entries[1];
    assert_eq!(file.size, data.len() as u64);
    assert!(file.permissions.starts_with("-rw"), "{}", file.permissions);
    assert!(file.modified.is_some());
    assert!(entries[0].permissions.starts_with('d'));

    sftp.rename(&format!("{dir}/up.bin"), &format!("{dir}/sub/renamed.bin"))
        .await
        .unwrap();
    let dst = local_dir.join("down.bin");
    let (ptx, mut prx) = mpsc::unbounded_channel();
    let t0 = Instant::now();
    sftp.download(&format!("{dir}/sub/renamed.bin"), &dst, ptx)
        .await
        .unwrap();
    let down_time = t0.elapsed();
    let mut last = (0, 0);
    while let Ok(p) = prx.try_recv() {
        last = p;
    }
    assert_eq!(last.0, data.len() as u64);
    assert_eq!(std::fs::read(&dst).unwrap(), data);
    let mb = data.len() as f64 / 1e6;
    println!(
        "SFTP {mb:.1} MB: upload {:?} ({:.1} MB/s), download {:?} ({:.1} MB/s)",
        up_time,
        mb / up_time.as_secs_f64(),
        down_time,
        mb / down_time.as_secs_f64()
    );

    sftp.remove(&format!("{dir}/sub/renamed.bin"), false)
        .await
        .unwrap();
    assert!(
        sftp.list_dir(&format!("{dir}/sub"))
            .await
            .unwrap()
            .is_empty()
    );
    // A folder tree plus a loose file up in one batch, then back down.
    let tree = local_dir.join("tree");
    std::fs::create_dir_all(tree.join("a/b")).unwrap();
    std::fs::write(tree.join("top.txt"), b"top").unwrap();
    std::fs::write(tree.join("a/b/deep.bin"), &data[..200_000]).unwrap();
    let (ptx, mut prx) = mpsc::unbounded_channel();
    sftp.upload_many(vec![tree.clone(), src.clone()], &dir, ptx).await.unwrap();
    let mut last = (0, 0);
    while let Ok(p) = prx.try_recv() {
        last = p;
    }
    assert_eq!(last, (data.len() as u64 + 200_003, data.len() as u64 + 200_003));
    assert_eq!(sftp.list_dir(&format!("{dir}/tree/a/b")).await.unwrap()[0].size, 200_000);
    let back = local_dir.join("back");
    let (ptx, _prx) = mpsc::unbounded_channel();
    sftp.download_many(
        vec![(format!("{dir}/tree"), back.join("tree"), true), (format!("{dir}/up.bin"), back.join("up.bin"), false)],
        ptx,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(back.join("tree/a/b/deep.bin")).unwrap(), &data[..200_000]);
    assert_eq!(std::fs::read(back.join("tree/top.txt")).unwrap(), b"top");
    assert_eq!(std::fs::read(back.join("up.bin")).unwrap(), data);
    // Uploading the same folder again merges into it.
    let (ptx, _prx) = mpsc::unbounded_channel();
    sftp.upload_many(vec![tree.clone()], &dir, ptx).await.unwrap();

    // Recursive delete of a non-empty tree.
    sftp.mkdir(&format!("{dir}/sub/deeper")).await.unwrap();
    let (ptx, _prx) = mpsc::unbounded_channel();
    sftp.upload(&src, &format!("{dir}/sub/deeper/x.bin"), ptx)
        .await
        .unwrap();
    sftp.remove(&dir, true).await.unwrap();
    assert!(sftp.list_dir(&dir).await.is_err());
    assert!(sftp.list_dir("/definitely/not/here").await.is_err());

    let _ = std::fs::remove_dir_all(&local_dir);
    drop(sftp);
    live.close().await;
}

/// Starts `python3 -m http.server` on 127.0.0.1:<port> on the host, serving a temp dir.
async fn start_remote_http(t: &Target, known: &[KnownHost]) -> (Live, u16, String) {
    let port = 20000 + (std::process::id() % 20000) as u16;
    let dir = format!("/tmp/{}", unique("qubit-ssh-test-http"));
    let mut config = base_config(t);
    config.known_hosts = known.to_vec();
    config.startup_command = Some(format!(
        "mkdir -p {dir} && cd {dir} && echo qubit-forward-ok > index.html && exec python3 -m http.server {port} --bind 127.0.0.1"
    ));
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.output().contains("Serving HTTP"))
            .await,
        "http server did not start: {}",
        live.output()
    );
    (live, port, dir)
}

async fn stop_remote_http(t: &Target, known: &[KnownHost], live: Live, dir: &str) {
    live.handle.write(vec![0x03]); // ^C python, then the shell exits (it was exec'd)
    live.close().await;
    // Clean the temp dir.
    let mut config = base_config(t);
    config.known_hosts = known.to_vec();
    config.startup_command = Some(format!("rm -rf {dir}; exit"));
    let mut cleanup = Live::spawn(config, HostKeyPolicy::Reject);
    cleanup.until(20, |l| l.exit.is_some()).await;
}

async fn http_get(mut stream: TcpStream) -> String {
    stream
        .write_all(b"GET /index.html HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&resp).to_string()
}

async fn forward_events_until(
    rx: &mut mpsc::UnboundedReceiver<ForwardEvent>,
    secs: u64,
    mut pred: impl FnMut(&ForwardEvent) -> bool,
) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        println!("  forward event: {ev:?}");
        if let ForwardEvent::HostKey { reply, .. } = ev {
            reply.reject();
            continue;
        }
        if pred(&ev) {
            return true;
        }
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn local_and_dynamic_forwards() {
    let t = target();
    let known = trusted(&t, &t.host).await;
    let (http, port, dir) = start_remote_http(&t, &known).await;

    // -L 127.0.0.1:0 -> 127.0.0.1:port on the host
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    let (mut fwd, mut rx) = spawn_port_forward(
        config.clone(),
        ForwardSpec {
            kind: ForwardKind::Local,
            bind_address: "127.0.0.1".into(),
            bind_port: 0,
            remote_host: "127.0.0.1".into(),
            remote_port: port,
        },
    );
    let mut addr = String::new();
    assert!(
        forward_events_until(&mut rx, 30, |ev| match ev {
            ForwardEvent::Listening(a) => {
                addr = a.clone();
                true
            }
            _ => false,
        })
        .await
    );
    for _ in 0..3 {
        let resp = http_get(TcpStream::connect(&addr).await.unwrap()).await;
        assert!(
            resp.contains("200") && resp.contains("qubit-forward-ok"),
            "{resp}"
        );
    }
    let mut saw_bytes = false;
    assert!(
        forward_events_until(&mut rx, 5, |ev| {
            if let ForwardEvent::BytesTransferred { up, down } = ev {
                saw_bytes = *up > 0 && *down > 0;
            }
            saw_bytes
        })
        .await
    );
    fwd.stop();
    assert!(
        forward_events_until(&mut rx, 10, |ev| matches!(ev, ForwardEvent::Stopped(None))).await
    );

    // -D: SOCKS5, by domain name and by IPv4.
    let (mut socks, mut rx) = spawn_port_forward(
        config.clone(),
        ForwardSpec {
            kind: ForwardKind::Dynamic,
            bind_address: String::new(),
            bind_port: 0,
            remote_host: String::new(),
            remote_port: 0,
        },
    );
    let mut addr = String::new();
    assert!(
        forward_events_until(&mut rx, 30, |ev| match ev {
            ForwardEvent::Listening(a) => {
                addr = a.clone();
                true
            }
            _ => false,
        })
        .await
    );
    for target in [&b"\x03\x09localhost"[..], &[0x01, 127, 0, 0, 1][..]] {
        let mut s = TcpStream::connect(&addr).await.unwrap();
        s.write_all(&[5, 1, 0]).await.unwrap();
        let mut hello = [0u8; 2];
        s.read_exact(&mut hello).await.unwrap();
        assert_eq!(hello, [5, 0]);
        let mut req = vec![5, 1, 0];
        req.extend_from_slice(target);
        req.extend_from_slice(&port.to_be_bytes());
        s.write_all(&req).await.unwrap();
        let mut reply = [0u8; 10];
        s.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0, "SOCKS reply {reply:?}");
        let resp = http_get(s).await;
        assert!(resp.contains("qubit-forward-ok"), "{resp}");
    }
    // Unreachable target -> SOCKS error, not a hang.
    let mut s = TcpStream::connect(&addr).await.unwrap();
    s.write_all(&[5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 1])
        .await
        .unwrap(); // port 1
    let mut buf = [0u8; 12];
    s.read_exact(&mut buf[..2]).await.unwrap();
    s.read_exact(&mut buf[2..12]).await.unwrap();
    assert_ne!(buf[3], 0, "expected a SOCKS failure code, got {buf:?}");
    socks.stop();
    assert!(
        forward_events_until(&mut rx, 10, |ev| matches!(ev, ForwardEvent::Stopped(None))).await
    );

    stop_remote_http(&t, &known, http, &dir).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn remote_forward() {
    let t = target();
    let known = trusted(&t, &t.host).await;
    // Local target the server will connect back to.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let _ = s.write_all(b"hello-from-qubit-local\n").await;
        }
    });
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    let remote_port = 40000 + (std::process::id() % 20000) as u16;
    let (mut fwd, mut rx) = spawn_port_forward(
        config.clone(),
        ForwardSpec {
            kind: ForwardKind::Remote,
            bind_address: "127.0.0.1".into(),
            bind_port: remote_port,
            remote_host: "127.0.0.1".into(),
            remote_port: local_port,
        },
    );
    assert!(forward_events_until(&mut rx, 30, |ev| matches!(ev, ForwardEvent::Listening(_))).await);
    config.startup_command = Some(format!("nc -w 3 127.0.0.1 {remote_port} </dev/null; exit"));
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.output().contains("hello-from-qubit-local"))
            .await,
        "{}",
        live.output()
    );
    live.until(10, |l| l.exit.is_some()).await;
    fwd.stop();
    assert!(
        forward_events_until(&mut rx, 10, |ev| matches!(ev, ForwardEvent::Stopped(None))).await
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn imported_key_auth_and_wrong_key() {
    let t = target();
    let known = trusted(&t, &t.host).await;

    // Import the key into vault form, then authenticate with what the vault would store.
    let imported = import_private_key("macbook", &t.key_pem, None).unwrap();
    assert!(imported.fingerprint.starts_with("SHA256:"));
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    config.auth = vec![SshAuth::Key {
        private_key: imported.private_key.clone(),
        passphrase: imported.passphrase.clone(),
        certificate: None,
    }];
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.connected()).await,
        "{}",
        live.disconnect_reason()
    );
    live.close().await;

    // Same key re-encrypted with a passphrase.
    let enc =
        import_private_key("macbook-enc", &imported.private_key, Some("correct horse")).unwrap();
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    config.auth = vec![SshAuth::Key {
        private_key: enc.private_key,
        passphrase: enc.passphrase,
        certificate: None,
    }];
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.connected()).await,
        "{}",
        live.disconnect_reason()
    );
    live.close().await;

    // A key the server does not know: clean failure listing what was tried.
    let wrong = generate_key(KeyAlgorithm::Ed25519, "wrong", None).unwrap();
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    config.auth = vec![
        key_auth(&wrong.private_key),
        SshAuth::Password("not-the-password".into()),
    ];
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(!live.until(60, |l| l.connected()).await);
    assert_eq!(live.exit, Some(None));
    let reason = live.disconnect_reason();
    println!("wrong key: {reason} (prompts shown: {})", live.prompts);
    assert!(reason.contains("Authentication failed"), "{reason}");
    assert!(reason.contains(&wrong.fingerprint), "{reason}");
    assert!(reason.contains("Server accepts"), "{reason}");

    // Agent first, then the key (agent keys may or may not be accepted; the key must be).
    let mut config = base_config(&t);
    config.known_hosts = known;
    config.auth = vec![SshAuth::Agent, key_auth(&t.key_pem)];
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(
        live.until(30, |l| l.connected()).await,
        "{}",
        live.disconnect_reason()
    );
    live.close().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn jump_host_to_itself() {
    let t = target();
    let known = trusted(&t, &t.host).await;
    let mut jump = base_config(&t);
    jump.known_hosts = known.clone();
    let mut config = base_config(&t);
    config.host = "127.0.0.1".into();
    config.jump = Some(Box::new(jump));
    config.startup_command = Some("echo JUMPED_$((40+2)) $SSH_CONNECTION".into());
    let mut live = Live::spawn(config, HostKeyPolicy::Trust);
    assert!(
        live.until(40, |l| l.output().contains("JUMPED_42")).await,
        "{}\n{}",
        live.disconnect_reason(),
        live.output()
    );
    // The second hop's key is prompted under its own name; the jump's is already trusted.
    assert_eq!(live.host_keys.len(), 1, "{:?}", live.host_keys);
    assert_eq!(live.host_keys[0].host, "127.0.0.1");
    // The inner connection really comes from localhost.
    assert!(live.until(5, |l| l.output().contains("127.0.0.1")).await);
    println!("jump connected after {:?}", live.connected_at.unwrap());
    live.close().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn throughput_cat_large_file() {
    let t = target();
    let known = trusted(&t, &t.host).await;
    let mut config = base_config(&t);
    config.known_hosts = known.clone();
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    assert!(live.until(30, |l| l.connected()).await);
    let dir = format!("/tmp/{}", unique("qubit-ssh-test-cat"));
    // ~8 MB of base64 text (newlines every 76 chars, like real logs).
    live.run(&format!(
        "mkdir -p {dir} && head -c 6000000 /dev/urandom | base64 -b 76 > {dir}/blob && wc -c < {dir}/blob | tr -d ' ' | sed 's/^/BLOBSIZE=/'"
    ));
    assert!(
        live.until(30, |l| l.output().contains("BLOBSIZE=")).await,
        "{}",
        live.output()
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(ev) = live.rx.try_recv() {
        live.handle_event(ev);
    }
    let size: usize = live
        .output()
        .rsplit("BLOBSIZE=")
        .next()
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .unwrap();
    let before = live.out.len();
    let t0 = Instant::now();
    live.run(&format!("cat {dir}/blob; echo CAT_DONE_$((1+1))"));
    assert!(
        live.until(120, |l| String::from_utf8_lossy(&l.out[before..])
            .contains("CAT_DONE_2"))
            .await,
        "cat did not finish"
    );
    let elapsed = t0.elapsed();
    let got = live.out.len() - before;
    println!(
        "cat {size} bytes ({got} bytes on the wire after PTY \\r\\n translation) in {elapsed:?}: {:.1} MB/s",
        got as f64 / 1e6 / elapsed.as_secs_f64()
    );
    assert!(got >= size);
    live.run(&format!("rm -rf {dir}; exit"));
    live.until(10, |l| l.exit.is_some()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn agent_forwarding_reaches_local_agent() {
    if std::env::var_os("SSH_AUTH_SOCK").is_none() {
        println!("no local ssh-agent: skipping");
        return;
    }
    let t = target();
    let mut config = base_config(&t);
    config.known_hosts = trusted(&t, &t.host).await;
    config.agent_forwarding = true;
    // ssh-add exits 0 (keys) or 1 (no keys) when it reaches an agent, 2 when it cannot.
    config.startup_command = Some("ssh-add -l >/dev/null 2>&1; echo AGENT_RC=$?; exit".into());
    let mut live = Live::spawn(config, HostKeyPolicy::Reject);
    // (The echoed command line also contains "AGENT_RC=$?": wait for a digit.)
    let rc_of = |out: &str| {
        out.match_indices("AGENT_RC=")
            .filter_map(|(i, m)| out[i + m.len()..].chars().next())
            .find(char::is_ascii_digit)
    };
    assert!(
        live.until(30, |l| rc_of(&l.output()).is_some()).await,
        "{}",
        live.output()
    );
    let out = live.output();
    let rc = rc_of(&out).unwrap();
    println!("remote ssh-add -l exit code through the forwarded agent: {rc}");
    assert!(rc == '0' || rc == '1', "agent not reachable: {out}");
    live.until(10, |l| l.exit.is_some()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn sftp_read_write_run() {
    let t = target();
    let mut config = base_config(&t);
    config.known_hosts = trusted(&t, &t.host).await;
    let live = Live::spawn(config, HostKeyPolicy::Reject);
    let sftp = tokio::time::timeout(Duration::from_secs(30), live.handle.sftp())
        .await
        .expect("sftp timed out")
        .expect("sftp");
    let dir = format!("/tmp/{}", unique("qubit-ssh-test"));
    sftp.mkdir(&dir).await.unwrap();
    let path = format!("{dir}/nginx.conf");

    // Write, read back whole, then only the first bytes.
    let text = "server {\r\n\tlisten 80;\r\n}\r\n";
    sftp.write_file(&path, text.as_bytes().to_vec()).await.unwrap();
    let (got, total) = sftp.read_file(&path, 1 << 20).await.unwrap();
    assert_eq!(got, text.as_bytes());
    assert_eq!(total, text.len() as u64);
    let (head, total) = sftp.read_file(&path, 6).await.unwrap();
    assert_eq!(head, b"server");
    assert_eq!(total, text.len() as u64);
    // A shorter write truncates.
    sftp.write_file(&path, b"x".to_vec()).await.unwrap();
    assert_eq!(sftp.read_file(&path, 100).await.unwrap().0, b"x");

    // Commands on the same connection: output, exit code, stderr.
    let (code, out, _) = sftp.run(&format!("cd '{dir}' && tar -czf a.tar.gz nginx.conf && echo ok")).await.unwrap();
    assert_eq!((code, out.trim()), (Some(0), "ok"));
    let (code, out, _) = sftp.run(&format!("mkdir -p '{dir}/a' && tar -xf '{dir}/a.tar.gz' -C '{dir}/a' && cat '{dir}/a/nginx.conf'")).await.unwrap();
    assert_eq!((code, out.as_str()), (Some(0), "x"));
    let (code, _, err) = sftp.run("ls /definitely/not/here").await.unwrap();
    assert_ne!(code, Some(0));
    assert!(!err.is_empty());

    sftp.remove(&dir, true).await.unwrap();
}
