//! First-run setup, the email provider saved from the dashboard, email sign-in links, web-only
//! sessions and the self-hosted dashboard (static files + cookie sessions), against a stub SMTP
//! server.

use std::sync::{Arc, Mutex};

use qubit_server::{App, Config};
use qubit_vault::proto::{KdfParams, RegisterRequest};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn fast_kdf() -> KdfParams {
    KdfParams {
        algorithm: "argon2id".into(),
        memory_kib: 19 * 1024,
        iterations: 2,
        parallelism: 1,
    }
}

fn registration(name: &str, email: &str) -> RegisterRequest {
    qubit_vault::registration::build(name, email, "correct horse battery", &fast_kdf())
        .unwrap()
        .request
}

/// A tiny SMTP server: accepts anyone (or refuses AUTH when `refuse_auth`), records messages.
#[derive(Clone, Default)]
struct Smtp {
    messages: Arc<Mutex<Vec<String>>>,
    refuse_auth: Arc<Mutex<bool>>,
}

async fn stub_smtp() -> (u16, Smtp) {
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

struct Server {
    url: String,
    host: String,
    app_state: qubit_server::state::AppState,
    _dir: tempfile::TempDir,
}

async fn start(web: bool) -> Server {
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

async fn call(method: &str, url: &str, token: Option<&str>, body: Option<Value>) -> (u16, Value) {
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

fn err(v: &Value) -> &str {
    v["error"].as_str().unwrap_or("")
}

async fn setup_token(s: &Server) -> String {
    qubit_server::setup::setup_token(&s.app_state.db, &s.app_state.keys).await.unwrap().unwrap()
}

#[tokio::test]
async fn setup_email_and_magic_links() {
    let s = start(true).await;
    let api = |p: &str| format!("{}/api/v1{p}", s.url);

    // A fresh server waits for setup; with the dashboard served here, sign-up is closed until then.
    let (_, info) = call("GET", &api("/server"), None, None).await;
    assert_eq!(info["setup_needed"], true);
    assert_eq!(info["magic_link"], false);
    let (st, body) = call("POST", &api("/auth/register"), None, Some(json!(registration("Eve", "eve@example.com")))).await;
    assert_eq!((st, err(&body)), (403, "signups_disabled"));

    let token = setup_token(&s).await;
    let (st, body) = call("POST", &api("/setup/check"), None, Some(json!({ "token": "qbsetup_nope" }))).await;
    assert_eq!((st, err(&body)), (401, "setup_token_invalid"));
    let (st, _) = call("POST", &api("/setup/check"), None, Some(json!({ "token": token }))).await;
    assert_eq!(st, 200);

    // The administrator account, created the way the browser does it.
    let reg = registration("Ada", "ada@example.com");
    let http = reqwest::Client::new();
    let res = http
        .post(api("/setup/account"))
        .header("x-qubit-setup", "qbsetup_wrong")
        .json(&reg)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 401);
    let res = http
        .post(api("/setup/account"))
        .header("x-qubit-setup", &token)
        .json(&reg)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let session: Value = res.json().await.unwrap();
    assert_eq!(session["account"]["is_admin"], true);
    let admin = session["token"].as_str().unwrap().to_string();

    // Setup happens once.
    let res = http
        .post(api("/setup/account"))
        .header("x-qubit-setup", &token)
        .json(&registration("Mallory", "m@example.com"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 409);
    let (_, info) = call("GET", &api("/server"), None, None).await;
    assert_eq!(info["setup_needed"], false);
    assert!(qubit_server::setup::setup_token(&s.app_state.db, &s.app_state.keys).await.unwrap().is_none());

    // Email: none yet; a provider that refuses the login is not saved.
    let (port, smtp) = stub_smtp().await;
    let (st, body) = call("GET", &api("/admin/overview"), Some(&admin), None).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["users"], 1);
    assert_eq!(body["email"]["configured"], false);
    let provider = json!({ "provider": "smtp", "host": "127.0.0.1", "port": port, "security": "none",
        "username": "qubit", "password": "smtp-pw-7Hq2", "from": "Qubit <noreply@example.com>" });
    *smtp.refuse_auth.lock().unwrap() = true;
    let (st, body) = call("PUT", &api("/admin/email"), Some(&admin), Some(provider.clone())).await;
    assert_eq!((st, err(&body)), (422, "email_failed"), "{body}");
    assert!(body["message"].as_str().unwrap().contains("535"), "{body}");
    *smtp.refuse_auth.lock().unwrap() = false;
    let (st, body) = call("PUT", &api("/admin/email"), Some(&admin), Some(provider)).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["provider"], "smtp");
    assert_eq!(body["smtp"]["username"], "qubit");
    assert!(!body.to_string().contains("smtp-pw-7Hq2"), "the password never comes back");
    // Saving again without the password keeps the saved one.
    let (st, _) = call(
        "PUT",
        &api("/admin/email"),
        Some(&admin),
        Some(json!({ "provider": "smtp", "host": "127.0.0.1", "port": port, "security": "none",
            "username": "qubit", "from": "Qubit <noreply@example.com>" })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, _) = call("POST", &api("/admin/email/test"), Some(&admin), Some(json!({}))).await;
    assert_eq!(st, 200);
    assert!(smtp.messages.lock().unwrap().last().unwrap().contains("Qubit test email"));
    // The secret is stored sealed, not in plain text.
    let raw: String = sqlx::query_scalar("SELECT value FROM server_meta WHERE name = 'email_settings'")
        .fetch_one(&s.app_state.db.pool)
        .await
        .unwrap();
    // Sealed text is random, so it can hold "pw" or "qubit" by chance (that failed CI once):
    // look for what it can't, the password with its dashes and the settings' quoted keys.
    assert!(!raw.contains("smtp-pw-7Hq2") && !raw.contains("\"username\""), "{raw}");

    // Email sign-in links.
    let (_, info) = call("GET", &api("/server"), None, None).await;
    assert_eq!(info["magic_link"], true);
    let before = smtp.messages.lock().unwrap().len();
    let (st, _) = call("POST", &api("/auth/magic/start"), None, Some(json!({ "email": "nobody@example.com" }))).await;
    assert_eq!(st, 200, "unknown addresses look the same");
    let (st, _) = call("POST", &api("/auth/magic/start"), None, Some(json!({ "email": "Ada@Example.com" }))).await;
    assert_eq!(st, 200);
    let mut mail = None;
    for _ in 0..50 {
        if smtp.messages.lock().unwrap().len() > before {
            mail = smtp.messages.lock().unwrap().last().cloned();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // Long lines go out quoted-printable; undo it the way a mail client does.
    let mail = mail.expect("sign-in email").replace("=\n", "").replace("=3D", "=");
    assert_eq!(smtp.messages.lock().unwrap().len(), before + 1, "only the real account got one");
    assert!(mail.contains("Sign in to Qubit"));
    let link_token = mail
        .split("#token=")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    assert!(mail.contains(&format!("{}/signin/magic#token=", s.url)));
    let (st, web) = call("POST", &api("/auth/magic/finish"), None, Some(json!({ "token": link_token }))).await;
    assert_eq!(st, 200, "{web}");
    let web_token = web["token"].as_str().unwrap().to_string();
    let (st, body) = call("POST", &api("/auth/magic/finish"), None, Some(json!({ "token": link_token }))).await;
    assert_eq!((st, err(&body)), (401, "magic_link_invalid"), "single use");

    // A web session manages but can't touch keys, vault data or the email provider.
    let (st, _) = call("GET", &api("/admin/overview"), Some(&web_token), None).await;
    assert_eq!(st, 200);
    let (st, body) = call("GET", &api("/admin/email"), Some(&web_token), None).await;
    assert_eq!((st, body["password_required"].as_bool()), (200, Some(true)));
    let (st, body) = call("DELETE", &api("/admin/email"), Some(&web_token), None).await;
    assert_eq!((st, err(&body)), (403, "password_required"));
    let (st, body) = call("POST", &api("/sync/pull"), Some(&web_token), Some(json!({ "cursors": {} }))).await;
    assert_eq!((st, err(&body)), (403, "password_required"));
    let (st, body) = call("POST", &api("/account/totp/begin"), Some(&web_token), None).await;
    assert_eq!((st, err(&body)), (403, "password_required"));

    // Remove the provider; links are off again.
    let (st, body) = call("DELETE", &api("/admin/email"), Some(&admin), None).await;
    assert_eq!((st, body["configured"].as_bool()), (200, Some(false)));
    let (st, body) = call("POST", &api("/auth/magic/start"), None, Some(json!({ "email": "ada@example.com" }))).await;
    assert_eq!((st, err(&body)), (409, "email_not_configured"));

    // Non-admins can't see the admin pages.
    let (st, other) = call("POST", &api("/auth/register"), None, Some(json!(registration("Bo", "bo@example.com")))).await;
    assert_eq!(st, 200, "{other}");
    assert_eq!(other["account"]["is_admin"], false);
    let (st, _) = call("GET", &api("/admin/overview"), other["token"].as_str(), None).await;
    assert_eq!(st, 403);
    let _ = s.host;
}

#[tokio::test]
async fn dashboard_files_and_cookie_sessions() {
    let s = start(true).await;
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let origin = s.url.clone();

    // Pages and hashed assets.
    for p in ["/", "/setup", "/signin/magic", "/orgs/abc/billing"] {
        let res = http.get(format!("{}{p}", s.url)).send().await.unwrap();
        assert_eq!(res.status().as_u16(), 200, "{p}");
        let csp = res.headers()["content-security-policy"].to_str().unwrap().to_string();
        assert!(csp.contains("'wasm-unsafe-eval'") && !csp.contains("upgrade-insecure-requests"), "{csp}");
        assert!(res.text().await.unwrap().contains("id=root"));
    }
    let res = http.get(format!("{}/app-assets/app-1.js", s.url)).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert!(res.headers()["cache-control"].to_str().unwrap().contains("immutable"));
    for p in ["/nope", "/app-assets/../app.html", "/orgs/a/b/c"] {
        assert_eq!(http.get(format!("{}{p}", s.url)).send().await.unwrap().status().as_u16(), 404, "{p}");
    }

    // Setup through the dashboard: the session comes back as an HttpOnly cookie only.
    let token = setup_token(&s).await;
    let res = http
        .post(format!("{}/api/v1/setup/account", s.url))
        .header("x-qubit-web", "1")
        .header("origin", &origin)
        .header("x-qubit-setup", &token)
        .json(&registration("Ada", "ada@example.com"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let cookie = res.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(cookie.starts_with("qubit_session=qbs_") && cookie.contains("HttpOnly") && !cookie.contains("Secure"), "{cookie}");
    let body: Value = res.json().await.unwrap();
    assert!(body.get("token").is_none());
    assert_eq!(body["account"]["is_admin"], true);
    let jar = cookie.split(';').next().unwrap().to_string();

    // The cookie authenticates reads, and writes marked as the dashboard's from this origin.
    let res = http.get(format!("{}/api/v1/account", s.url)).header("cookie", &jar).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let post = |path: &str| http.post(format!("{}/api/v1{path}", s.url)).header("cookie", &jar);
    let st = |r: reqwest::Response| r.status().as_u16();
    assert_eq!(st(post("/orgs").json(&json!({})).send().await.unwrap()), 403, "no X-Qubit-Web");
    let cross = post("/admin/email/test").header("x-qubit-web", "1").header("origin", "https://evil.example");
    assert_eq!(st(cross.send().await.unwrap()), 403, "cross-site");
    let app_only = post("/sync/pull").header("x-qubit-web", "1").header("origin", &origin).json(&json!({ "cursors": {} }));
    assert_eq!(st(app_only.send().await.unwrap()), 403, "sync stays in the app");
    let ok = post("/admin/email/test").header("x-qubit-web", "1").header("origin", &origin).json(&json!({}));
    let res = ok.send().await.unwrap();
    assert_eq!(st(res), 409, "authenticated (email just isn't configured)");

    // Sign out clears the cookie and the session.
    let res = post("/auth/logout").header("x-qubit-web", "1").header("origin", &origin).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert!(res.headers()["set-cookie"].to_str().unwrap().contains("Max-Age=0"));
    let res = http.get(format!("{}/api/v1/account", s.url)).header("cookie", &jar).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 401);
}

#[tokio::test]
async fn app_signup_on_a_server_without_the_dashboard_makes_the_first_admin() {
    let s = start(false).await;
    let api = |p: &str| format!("{}/api/v1{p}", s.url);
    // No dashboard here: the app signs up as before, and the first account is the administrator.
    let (st, a) = call("POST", &api("/auth/register"), None, Some(json!(registration("Ada", "ada@example.com")))).await;
    assert_eq!(st, 200, "{a}");
    assert_eq!(a["account"]["is_admin"], true);
    let (_, b) = call("POST", &api("/auth/register"), None, Some(json!(registration("Bo", "bo@example.com")))).await;
    assert_eq!(b["account"]["is_admin"], false);
    // The setup link is spent and the dashboard isn't served.
    assert!(qubit_server::setup::setup_token(&s.app_state.db, &s.app_state.keys).await.unwrap().is_none());
    assert_eq!(reqwest::get(format!("{}/setup", s.url)).await.unwrap().status().as_u16(), 404);
}
