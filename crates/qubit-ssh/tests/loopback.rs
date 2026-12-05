//! Engine tests against an in-process russh server on 127.0.0.1 (no network, runs in CI).
//!
//! Covers password and keyboard-interactive auth (the `Prompt` flow), the auth failure report,
//! PTY size + resize, exit codes, and measures the engine's own overhead: time to first byte,
//! keystroke echo round trip and bulk output throughput with the network taken out.

use qubit_model::{KeyAlgorithm, KnownHost, SshStatus};
use qubit_ssh::*;
use russh::keys::{PrivateKey, PublicKey};
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const USER: &str = "qubit";
const PASSWORD: &str = "pw";
const OTP: &str = "123456";

#[derive(Clone, Default)]
struct Shared {
    pty: Arc<Mutex<Vec<(String, u32, u32)>>>,
    env: Arc<Mutex<Vec<(String, String)>>>,
    authorized: Arc<Mutex<Option<PublicKey>>>,
    /// Trusted user-certificate authority.
    user_ca: Arc<Mutex<Option<PublicKey>>>,
    cert_logins: Arc<Mutex<Vec<String>>>,
    blast_bytes: usize,
}

struct Server {
    shared: Shared,
    line: Vec<u8>,
    otp_only: bool,
}

impl server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if !self.otp_only && user == USER && password == PASSWORD {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_openssh_certificate(
        &mut self,
        user: &str,
        certificate: &ssh_key::Certificate,
    ) -> Result<Auth, Self::Error> {
        let ca = self.shared.user_ca.lock().unwrap().clone();
        let ok = ca.is_some_and(|ca| {
            certificate
                .validate([&ca.fingerprint(ssh_key::HashAlg::Sha256)])
                .is_ok()
                && certificate.valid_principals().iter().any(|p| p == user)
        });
        if ok {
            self.shared
                .cert_logins
                .lock()
                .unwrap()
                .push(certificate.key_id().to_string());
        }
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let ok = user == USER
            && self
                .shared
                .authorized
                .lock()
                .unwrap()
                .as_ref()
                .map(|k| k.key_data())
                == Some(key.public_key.key_data());
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        match response {
            None => Ok(Auth::Partial {
                name: "Two-factor".into(),
                instructions: "Enter the code from your app".into(),
                prompts: vec![("Verification code: ".into(), false)].into(),
            }),
            Some(mut r) => {
                let answer = r.next().map(|b| String::from_utf8_lossy(&b).to_string());
                Ok(if answer.as_deref() == Some(OTP) {
                    Auth::Accept
                } else {
                    Auth::reject()
                })
            }
        }
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shared
            .env
            .lock()
            .unwrap()
            .push((name.into(), value.into()));
        session.channel_success(channel)?;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shared
            .pty
            .lock()
            .unwrap()
            .push((term.into(), cols, rows));
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, b"READY\r\n$ ".to_vec())?;
        Ok(())
    }

    /// `exec`: echoes the command to stdout, "err" to stderr, then exits 7.
    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, format!("ran:{}\n", String::from_utf8_lossy(data)).into_bytes())?;
        session.extended_data(channel, 1, b"err\n".to_vec())?;
        session.exit_status_request(channel, 7)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shared
            .pty
            .lock()
            .unwrap()
            .push(("resize".into(), cols, rows));
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        // A tiny "shell": echo keystrokes; act on whole lines.
        session.data(channel, data.to_vec())?;
        for &b in data {
            if b != b'\r' && b != b'\n' {
                self.line.push(b);
                continue;
            }
            let line = String::from_utf8_lossy(&self.line).to_string();
            self.line.clear();
            match line.as_str() {
                "blast" => {
                    let handle = session.handle();
                    let total = self.shared.blast_bytes;
                    tokio::spawn(async move {
                        // Text with newlines, like a log being cat'ed.
                        let mut chunk = Vec::with_capacity(32 * 1024);
                        while chunk.len() + 80 <= 32 * 1024 {
                            chunk.extend_from_slice(&[b'x'; 78]);
                            chunk.extend_from_slice(b"\r\n");
                        }
                        let chunk = bytes::Bytes::from(chunk);
                        let mut sent = 0;
                        while sent < total {
                            if handle.data(channel, chunk.clone()).await.is_err() {
                                return;
                            }
                            sent += chunk.len();
                        }
                        let _ = handle.data(channel, b"BLAST_DONE\r\n".to_vec()).await;
                    });
                }
                "exit" => {
                    session.exit_status_request(channel, 3)?;
                    session.eof(channel)?;
                    session.close(channel)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

struct TestServer {
    port: u16,
    host_key: PublicKey,
    shared: Shared,
}

async fn start_server(otp_only: bool, blast_bytes: usize) -> TestServer {
    let key = PrivateKey::random(
        &mut ssh_key::rand_core::UnwrapErr(ssh_key::getrandom::SysRng),
        ssh_key::Algorithm::Ed25519,
    )
    .unwrap();
    let host_key = key.public_key().clone();
    let methods: &[MethodKind] = if otp_only {
        &[MethodKind::KeyboardInteractive]
    } else {
        &[
            MethodKind::Password,
            MethodKind::PublicKey,
            MethodKind::KeyboardInteractive,
        ]
    };
    let config = Arc::new(server::Config {
        keys: vec![key],
        methods: MethodSet::from(methods),
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        nodelay: true,
        window_size: 16 * 1024 * 1024,
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let shared = Shared {
        blast_bytes,
        ..Default::default()
    };
    let s2 = shared.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let _ = sock.set_nodelay(true);
            let handler = Server {
                shared: s2.clone(),
                line: Vec::new(),
                otp_only,
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, sock, handler).await {
                    let _ = session.await;
                }
            });
        }
    });
    TestServer {
        port,
        host_key,
        shared,
    }
}

fn known(server: &TestServer) -> Vec<KnownHost> {
    let line = server.host_key.to_openssh().unwrap();
    let b64 = line.split_whitespace().nth(1).unwrap().to_string();
    vec![KnownHost {
        host: format!("[127.0.0.1]:{}", server.port),
        key_type: "ssh-ed25519".into(),
        fingerprint: fingerprint_of("ssh-ed25519", &b64).unwrap(),
        public_key: b64,
        added_at: None,
    }]
}

fn config(server: &TestServer, auth: Vec<SshAuth>) -> SshConfig {
    SshConfig {
        host: "127.0.0.1".into(),
        port: server.port,
        username: USER.into(),
        auth,
        term: "xterm-256color".into(),
        cols: 100,
        rows: 30,
        known_hosts: known(server),
        ..Default::default()
    }
}

/// (name, instructions, prompts) of one `SshEvent::Prompt`.
type PromptSeen = (String, String, Vec<(String, bool)>);

struct Driver {
    handle: SshSessionHandle,
    rx: mpsc::UnboundedReceiver<SshEvent>,
    out: Vec<u8>,
    outputs: usize,
    statuses: Vec<SshStatus>,
    prompts: Vec<PromptSeen>,
    answer: Option<Vec<String>>,
    host_keys: usize,
    exit: Option<Option<u32>>,
}

impl Driver {
    fn new(config: SshConfig) -> Self {
        let (handle, rx) = spawn_ssh_session(config);
        Driver {
            handle,
            rx,
            out: Vec::new(),
            outputs: 0,
            statuses: vec![],
            prompts: vec![],
            answer: None,
            host_keys: 0,
            exit: None,
        }
    }
    async fn until(&mut self, secs: u64, pred: impl Fn(&Driver) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
        loop {
            if pred(self) {
                return true;
            }
            if self.exit.is_some() {
                return false;
            }
            match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                Ok(Some(ev)) => match ev {
                    SshEvent::Status(s) => self.statuses.push(s),
                    SshEvent::HostKey { reply, .. } => {
                        self.host_keys += 1;
                        reply.trust();
                    }
                    SshEvent::Prompt {
                        name,
                        instructions,
                        prompts,
                    } => {
                        self.prompts.push((name, instructions, prompts));
                        if let Some(a) = &self.answer {
                            self.handle.answer_prompt(a.clone());
                        }
                    }
                    SshEvent::Output(b) => {
                        self.outputs += 1;
                        self.out.extend_from_slice(&b);
                    }
                    SshEvent::Latency(_) => {}
                    SshEvent::Exit(c) => self.exit = Some(c),
                },
                _ => return pred(self),
            }
        }
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).to_string()
    }
    fn reason(&self) -> String {
        self.statuses
            .iter()
            .find_map(|s| {
                if let SshStatus::Disconnected(r) = s {
                    Some(r.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn password_pty_env_resize_exit() {
    let server = start_server(false, 0).await;
    let mut cfg = config(&server, vec![SshAuth::Password(PASSWORD.into())]);
    cfg.env = vec![("LANG".into(), "en_US.UTF-8".into())];
    let t0 = Instant::now();
    let mut d = Driver::new(cfg);
    assert!(
        d.until(10, |d| d.text().contains("READY")).await,
        "{}",
        d.reason()
    );
    println!("loopback: connected + first byte in {:?}", t0.elapsed());
    assert_eq!(
        d.host_keys, 0,
        "known [127.0.0.1]:port key must be trusted without a prompt"
    );
    assert_eq!(
        server.shared.pty.lock().unwrap()[0],
        ("xterm-256color".into(), 100, 30)
    );
    assert_eq!(
        server.shared.env.lock().unwrap()[0],
        ("LANG".into(), "en_US.UTF-8".into())
    );

    d.handle.resize(120, 40);
    d.handle.resize(121, 41); // coalesced or not, the last one must win
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        server.shared.pty.lock().unwrap().last().unwrap(),
        &("resize".into(), 121, 41)
    );

    // Keystroke echo round trip through the whole engine (no network).
    let mut rtts = Vec::new();
    for i in 0..50 {
        let before = d.out.len();
        let marker = format!("k{i};");
        let t = Instant::now();
        d.handle.write(marker.clone().into_bytes());
        assert!(
            d.until(5, |d| String::from_utf8_lossy(&d.out[before..])
                .contains(&marker))
                .await
        );
        rtts.push(t.elapsed());
    }
    rtts.sort();
    println!(
        "loopback keystroke echo: median {:?}, p99 {:?}",
        rtts[rtts.len() / 2],
        rtts[rtts.len() - 1]
    );

    d.handle.write(b"\rexit\r".to_vec());
    assert!(d.until(5, |d| d.exit.is_some()).await);
    assert_eq!(d.exit, Some(Some(3)));
    assert_eq!(d.reason(), "Shell exited with code 3");
}

#[tokio::test(flavor = "multi_thread")]
async fn keyboard_interactive_prompt_flow() {
    let server = start_server(true, 0).await;
    // Correct code.
    let mut d = Driver::new(config(&server, vec![]));
    d.answer = Some(vec![OTP.into()]);
    assert!(
        d.until(10, |d| d.text().contains("READY")).await,
        "{}",
        d.reason()
    );
    assert_eq!(d.prompts.len(), 1);
    let (name, instructions, prompts) = &d.prompts[0];
    assert_eq!(name, "Two-factor");
    assert_eq!(instructions, "Enter the code from your app");
    assert_eq!(prompts, &vec![("Verification code: ".to_string(), false)]);
    let labels: Vec<_> = d.statuses.iter().map(|s| s.label().to_string()).collect();
    assert_eq!(
        &labels[..],
        ["Resolving", "Connecting", "Authenticating", "Connected"]
    );

    // Wrong code: clean failure that lists what was tried and what the server accepts.
    let mut d = Driver::new(config(&server, vec![SshAuth::Password("nope".into())]));
    d.answer = Some(vec!["000000".into()]);
    assert!(!d.until(10, |d| d.text().contains("READY")).await);
    assert_eq!(d.exit, Some(None));
    let reason = d.reason();
    println!("{reason}");
    assert!(
        reason.starts_with("Authentication failed for qubit@[127.0.0.1]:"),
        "{reason}"
    );
    assert!(reason.contains("keyboard-interactive"), "{reason}");
    assert!(
        reason.contains("Server accepts: keyboard-interactive"),
        "{reason}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn key_auth_and_wrong_key() {
    let server = start_server(false, 0).await;
    let good = generate_key(KeyAlgorithm::EcdsaP256, "good", Some("pass")).unwrap();
    *server.shared.authorized.lock().unwrap() =
        Some(PublicKey::from_openssh(&good.public_key).unwrap());
    let bad = generate_key(KeyAlgorithm::Ed25519, "bad", None).unwrap();
    let key = |k: &qubit_model::SshKey| SshAuth::Key {
        private_key: k.private_key.clone(),
        passphrase: k.passphrase.clone(),
        certificate: None,
    };
    // Bad key first, then the good (passphrase-protected) one.
    let mut d = Driver::new(config(&server, vec![key(&bad), key(&good)]));
    assert!(
        d.until(10, |d| d.text().contains("READY")).await,
        "{}",
        d.reason()
    );

    // Only the bad key, and no prompt answers: fails with a clear report.
    let mut d = Driver::new(config(
        &server,
        vec![
            key(&bad),
            SshAuth::Key {
                private_key: "garbage".into(),
                passphrase: None,
                certificate: None,
            },
        ],
    ));
    d.answer = Some(vec!["x".into()]);
    assert!(!d.until(10, |d| d.text().contains("READY")).await);
    let reason = d.reason();
    println!("{reason}");
    assert!(reason.contains(&bad.fingerprint), "{reason}");
    assert!(reason.contains("key unusable"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_port_host_key_prompts_with_bracket_label() {
    let server = start_server(false, 0).await;
    let mut cfg = config(&server, vec![SshAuth::Password(PASSWORD.into())]);
    cfg.known_hosts.clear();
    let (handle, mut rx) = spawn_ssh_session(cfg);
    let mut label = None;
    while let Some(ev) = rx.recv().await {
        match ev {
            SshEvent::HostKey { info, reply } => {
                label = Some(info.host.clone());
                assert!(info.previous_fingerprint.is_none());
                reply.trust();
            }
            SshEvent::Status(SshStatus::Connected) => break,
            SshEvent::Exit(_) => panic!("exited"),
            _ => {}
        }
    }
    assert_eq!(label.unwrap(), format!("[127.0.0.1]:{}", server.port));
    drop(handle);
    // Dropping the handle ends the session with a final Exit.
    let mut exited = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
        if matches!(ev, SshEvent::Exit(None)) {
            exited = true;
        }
    }
    assert!(exited);
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_output_throughput() {
    const TOTAL: usize = 64 * 1024 * 1024;
    let server = start_server(false, TOTAL).await;
    let mut d = Driver::new(config(&server, vec![SshAuth::Password(PASSWORD.into())]));
    assert!(
        d.until(10, |d| d.text().contains("READY")).await,
        "{}",
        d.reason()
    );
    let before = d.out.len();
    let outputs_before = d.outputs;
    let t = Instant::now();
    d.handle.write(b"blast\r".to_vec());
    assert!(
        d.until(60, |d| d.out.len() - before >= TOTAL
            && d.out[d.out.len().saturating_sub(64)..]
                .windows(10)
                .any(|w| w == b"BLAST_DONE"))
            .await
    );
    let elapsed = t.elapsed();
    let got = d.out.len() - before;
    println!(
        "loopback bulk output: {} MB in {:?} = {:.0} MB/s over {} Output events (avg {} KB)",
        got / 1_000_000,
        elapsed,
        got as f64 / 1e6 / elapsed.as_secs_f64(),
        d.outputs - outputs_before,
        got / (d.outputs - outputs_before).max(1) / 1024
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn certificate_auth() {
    let server = start_server(false, 0).await;
    let mut rng = ssh_key::rand_core::UnwrapErr(ssh_key::getrandom::SysRng);
    let ca = PrivateKey::random(&mut rng, ssh_key::Algorithm::Ed25519).unwrap();
    *server.shared.user_ca.lock().unwrap() = Some(ca.public_key().clone());
    // The user's key is NOT authorized on its own: only the certificate gets it in.
    let user_key = generate_key(KeyAlgorithm::Ed25519, "user", None).unwrap();
    let subject = PublicKey::from_openssh(&user_key.public_key).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut builder = ssh_key::certificate::Builder::new_with_random_nonce(
        &mut rng,
        subject.key_data().clone(),
        now - 60,
        now + 3600,
    )
    .unwrap();
    builder.key_id("qubit-test-cert").unwrap();
    builder
        .cert_type(ssh_key::certificate::CertType::User)
        .unwrap();
    builder.valid_principal(USER).unwrap();
    let cert = builder.sign(&ca).unwrap().to_openssh().unwrap();

    let auth = SshAuth::Key {
        private_key: user_key.private_key.clone(),
        passphrase: None,
        certificate: Some(cert),
    };
    let mut d = Driver::new(config(&server, vec![auth]));
    assert!(
        d.until(10, |d| d.text().contains("READY")).await,
        "{}",
        d.reason()
    );
    assert_eq!(
        server.shared.cert_logins.lock().unwrap().as_slice(),
        ["qubit-test-cert"]
    );

    // Without the certificate the same key is refused.
    let auth = SshAuth::Key {
        private_key: user_key.private_key,
        passphrase: None,
        certificate: None,
    };
    let mut d = Driver::new(config(&server, vec![auth]));
    d.answer = Some(vec!["wrong".into()]); // the keyboard-interactive fallback asks for a code
    assert!(!d.until(10, |d| d.text().contains("READY")).await);
    assert!(
        d.reason().contains("Authentication failed"),
        "{}",
        d.reason()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unattended_exec_streams_and_returns_the_exit_code() {
    let server = start_server(false, 0).await;
    let cfg = config(&server, vec![SshAuth::Password(PASSWORD.into())]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let code = exec(cfg, "uname -a".into(), None, tx).await.expect("exec runs");
    assert_eq!(code, Some(7));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    while let Ok(o) = rx.try_recv() {
        match o {
            ExecOutput::Stdout(b) => out.extend(b),
            ExecOutput::Stderr(b) => err.extend(b),
        }
    }
    assert_eq!(String::from_utf8_lossy(&out), "ran:uname -a\n");
    assert_eq!(String::from_utf8_lossy(&err), "err\n");
    assert!(server.shared.pty.lock().unwrap().is_empty(), "exec must not ask for a PTY");

    // An unknown host key is refused, never prompted.
    let mut cfg = config(&server, vec![SshAuth::Password(PASSWORD.into())]);
    cfg.known_hosts.clear();
    let (tx, _rx) = mpsc::unbounded_channel();
    let e = exec(cfg, "true".into(), None, tx).await.unwrap_err().to_string();
    assert!(e.contains("doesn't trust"), "{e}");
}
