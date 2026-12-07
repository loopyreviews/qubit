//! Helpers shared by the integration tests: a server on a temporary SQLite database, a stub SMTP
//! server that records what it is sent, and a small JSON client.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use qubit_server::{App, Config};
use qubit_vault::proto::{KdfParams, RegisterRequest};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

pub fn fast_kdf() -> KdfParams {
    KdfParams {
        algorithm: "argon2id".into(),
        memory_kib: 19 * 1024,
        iterations: 2,
        parallelism: 1,
    }
}

pub fn registration(name: &str, email: &str) -> RegisterRequest {
    qubit_vault::registration::build(name, email, "correct horse battery", &fast_kdf())
        .unwrap()
        .request
}

/// A tiny SMTP server: accepts anyone (or refuses AUTH when `refuse_auth`), records messages.
#[derive(Clone, Default)]
pub struct Smtp {
    pub messages: Arc<Mutex<Vec<String>>>,
    pub refuse_auth: Arc<Mutex<bool>>,
}

pub async fn stub_smtp() -> (u16, Smtp) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let smtp = Smtp::default();
    let shared = smtp.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            let shared = shared.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut lines = BufReader::new(r).lines();
                w.write_all(b"220 stub ESMTP\r\n").await.unwrap();
                let mut data: Option<String> = None;
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(d) = data.as_mut() {
                        if line == "." {
                            shared.messages.lock().unwrap().push(std::mem::take(d));
                            data = None;
                            w.write_all(b"250 queued\r\n").await.unwrap();
                        } else {
                            d.push_str(&line);
                            d.push('\n');
                        }
                        continue;
                    }
                    let upper = line.to_ascii_uppercase();
                    let reply: &[u8] = if upper.starts_with("EHLO") {
                        b"250-stub\r\n250 AUTH PLAIN LOGIN\r\n"
                    } else if upper.starts_with("AUTH") {
                        if *shared.refuse_auth.lock().unwrap() {
                            b"535 Authentication Credentials Invalid\r\n"
                        } else {
                            b"235 ok\r\n"
                        }
                    } else if upper.starts_with("DATA") {
                        data = Some(String::new());
                        b"354 go\r\n"
                    } else if upper.starts_with("QUIT") {
                        let _ = w.write_all(b"221 bye\r\n").await;
                        return;
                    } else {
                        b"250 ok\r\n"
                    };
                    w.write_all(reply).await.unwrap();
                }
            });
        }
    });
    (port, smtp)
}

pub struct Server {
    pub url: String,
    pub host: String,
    pub app_state: qubit_server::state::AppState,
    pub _dir: tempfile::TempDir,
}

pub async fn start(web: bool) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_database(format!("sqlite://{}/qubit.db", dir.path().display()));
    if web {
        let web_dir = dir.path().join("web");
        std::fs::create_dir_all(web_dir.join("app-assets")).unwrap();
        std::fs::write(web_dir.join("app.html"), "<!doctype html><div id=root></div>").unwrap();
        std::fs::write(web_dir.join("app-assets/app-1.js"), "console.log(1)").unwrap();
        cfg.web_dir = Some(web_dir);
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    cfg.public_url = Some(format!("http://{host}"));
    let app = App::new(cfg).await.unwrap();
    let app_state = app.state.clone();
    tokio::spawn(app.serve(listener, None, std::future::pending()));
    Server {
        url: format!("http://{host}"),
        host,
        app_state,
        _dir: dir,
    }
}

pub async fn call(method: &str, url: &str, token: Option<&str>, body: Option<Value>) -> (u16, Value) {
    let http = reqwest::Client::new();
    let mut req = http.request(method.parse().unwrap(), url);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

pub fn err(v: &Value) -> &str {
    v["error"].as_str().unwrap_or("")
}

pub async fn setup_token(s: &Server) -> String {
    qubit_server::setup::setup_token(&s.app_state.db, &s.app_state.keys).await.unwrap().unwrap()
}


/// Waits up to 2.5 s for the stub to record more than `before` messages; returns the last one with
/// quoted-printable soft breaks and `=3D` undone, the way a mail client shows it.
pub async fn next_mail(smtp: &Smtp, before: usize) -> String {
    for _ in 0..50 {
        if smtp.messages.lock().unwrap().len() > before {
            let m = smtp.messages.lock().unwrap().last().cloned().unwrap();
            return m.replace("=\n", "").replace("=3D", "=");
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no email arrived");
}
