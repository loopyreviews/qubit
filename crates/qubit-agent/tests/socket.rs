//! The socket server end to end: a real Unix socket, a fake backend, the blocking client.

use qubit_agent::client::Client;
use qubit_agent::proto::*;
use qubit_agent::server::{self, Backend, BoxFuture, Session};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Default)]
struct Fake {
    saw_disconnect: AtomicBool,
}

impl Backend for Fake {
    fn handle(self: Arc<Self>, req: Request, mut s: Session) -> BoxFuture {
        Box::pin(async move {
            match req.op {
                Op::Status => {
                    s.send(Frame::Result {
                        data: serde_json::json!({"caller": req.caller.name}),
                        text: Some(format!("hello {}", req.caller.name)),
                    });
                    s.send(Frame::Exit { code: 0 });
                }
                Op::SshRun { command, stdin_b64, .. } => {
                    s.send(Frame::Wait { reason: WaitReason::Approval, message: "Waiting for approval".into() });
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    s.send(Frame::out(1, format!("ran {command}\n").as_bytes()));
                    if let Some(b) = stdin_b64 {
                        s.send(Frame::out(1, &unb64(&b).unwrap()));
                    }
                    s.send(Frame::out(2, b"warning\n"));
                    s.send(Frame::Exit { code: 42 });
                }
                Op::SshPut { size, .. } => {
                    s.send(Frame::Ready);
                    let mut got = Vec::new();
                    while let Some(f) = s.recv().await {
                        match f {
                            ClientFrame::Data { b64 } => got.extend(unb64(&b64).unwrap()),
                            ClientFrame::Eof => break,
                        }
                    }
                    assert_eq!(got.len() as u64, size);
                    s.send(Frame::Result { data: serde_json::json!({"bytes": got.len()}), text: None });
                    s.send(Frame::Exit { code: 0 });
                }
                Op::KubeLogs { .. } => {
                    // Follow forever, until the command goes away.
                    let gone = s.gone();
                    tokio::pin!(gone);
                    loop {
                        tokio::select! {
                            _ = &mut gone => break,
                            _ = tokio::time::sleep(Duration::from_millis(5)) => {
                                if !s.send(Frame::out(1, b"line\n")) { break; }
                            }
                        }
                    }
                    self.saw_disconnect.store(true, Ordering::SeqCst);
                }
                Op::SshHosts => {
                    // Forgets its last frame: the server ends the stream anyway.
                    s.send(Frame::Result { data: serde_json::json!([]), text: None });
                }
                _ => {
                    s.send(Frame::error(ErrorCode::Disabled, "Off"));
                }
            }
        })
    }
}

fn caller() -> Caller {
    Caller { id: "codex".into(), name: "Codex".into(), pid: std::process::id(), cwd: None }
}

fn req(op: Op) -> Request {
    Request { v: PROTOCOL_VERSION, caller: caller(), op }
}

fn drain(c: &mut Client) -> Vec<Frame> {
    let mut out = Vec::new();
    while let Some(f) = c.next_frame().unwrap() {
        let last = f.is_last();
        out.push(f);
        if last {
            break;
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_requests_over_a_private_socket() {
    let dir = tempfile::tempdir().unwrap();
    let sock = socket_path(dir.path());
    let fake = Arc::new(Fake::default());
    let running = server::start(sock.clone(), fake.clone()).await.unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // A second app can't take a live socket.
    assert!(server::bind(&sock).await.is_err());

    let sock2 = sock.clone();
    let frames = tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();

        let mut c = Client::connect(&sock2).unwrap();
        c.send(&req(Op::Status)).unwrap();
        all.push(drain(&mut c));

        let mut c = Client::connect(&sock2).unwrap();
        c.send(&req(Op::SshRun { host: "web".into(), command: "uptime".into(), stdin_b64: Some(b64(b"in\n")) })).unwrap();
        all.push(drain(&mut c));

        let mut c = Client::connect(&sock2).unwrap();
        let file = vec![7u8; CHUNK * 2 + 10];
        c.send(&req(Op::SshPut { host: "web".into(), remote_path: "/tmp/x".into(), size: file.len() as u64 })).unwrap();
        assert_eq!(c.next_frame().unwrap(), Some(Frame::Ready));
        for chunk in file.chunks(CHUNK) {
            c.send_frame(&ClientFrame::Data { b64: b64(chunk) }).unwrap();
        }
        c.send_frame(&ClientFrame::Eof).unwrap();
        all.push(drain(&mut c));

        let mut c = Client::connect(&sock2).unwrap();
        c.send(&req(Op::SshHosts)).unwrap();
        all.push(drain(&mut c));

        let mut c = Client::connect(&sock2).unwrap();
        c.send(&req(Op::KubeContexts)).unwrap();
        all.push(drain(&mut c));

        // A garbled request gets a usage error, not a hang.
        #[cfg(unix)]
        let mut raw = std::os::unix::net::UnixStream::connect(&sock2).unwrap();
        // A named pipe opens like a file.
        #[cfg(windows)]
        let mut raw = std::fs::OpenOptions::new().read(true).write(true).open(&sock2).unwrap();
        use std::io::{BufRead, Write};
        raw.write_all(b"{\"nope\":1}\n").unwrap();
        let mut line = String::new();
        std::io::BufReader::new(raw).read_line(&mut line).unwrap();
        let f: Frame = decode(line.as_bytes()).unwrap();
        assert!(matches!(f, Frame::Error { code: ErrorCode::Usage, .. }), "{f:?}");

        // A protocol from another version is refused with a reason.
        let mut c = Client::connect(&sock2).unwrap();
        let mut r = req(Op::Status);
        r.v = 99;
        c.send(&r).unwrap();
        all.push(drain(&mut c));
        all
    })
    .await
    .unwrap();

    assert_eq!(frames[0].last(), Some(&Frame::Exit { code: 0 }));
    assert!(matches!(&frames[0][0], Frame::Result { text: Some(t), .. } if t == "hello Codex"));

    let run = &frames[1];
    assert!(matches!(run[0], Frame::Wait { reason: WaitReason::Approval, .. }));
    let stdout: Vec<u8> = run
        .iter()
        .filter_map(|f| match f {
            Frame::Out { fd: 1, b64 } => Some(unb64(b64).unwrap()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(String::from_utf8(stdout).unwrap(), "ran uptime\nin\n");
    assert_eq!(run.last(), Some(&Frame::Exit { code: 42 }));

    assert!(matches!(&frames[2][0], Frame::Result { data, .. } if data["bytes"] == CHUNK * 2 + 10));
    assert_eq!(frames[3].last(), Some(&Frame::Exit { code: 0 }), "the server closes a stream the backend left open");
    assert!(matches!(frames[4].last(), Some(Frame::Error { code: ErrorCode::Disabled, .. })));
    assert!(matches!(&frames[5][0], Frame::Error { code: ErrorCode::Usage, message } if message.contains("protocol 99")));

    // Ctrl-C during a follow: the backend sees the command go.
    let sock3 = sock.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = Client::connect(&sock3).unwrap();
        c.send(&req(Op::KubeLogs {
            target: KubeTarget::default(),
            pod: "p".into(),
            container: None,
            tail: None,
            since_seconds: None,
            previous: false,
            timestamps: false,
        }))
        .unwrap();
        for _ in 0..3 {
            assert!(matches!(c.next_frame().unwrap(), Some(Frame::Out { .. })));
        }
        drop(c);
    })
    .await
    .unwrap();
    for _ in 0..100 {
        if fake.saw_disconnect.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.saw_disconnect.load(Ordering::SeqCst), "a follow stops when the command goes away");

    drop(running);
    // A named pipe goes once the aborted server task lets go of it.
    for _ in 0..100 {
        if !sock.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!sock.exists(), "the socket is removed when the app stops serving");
}
