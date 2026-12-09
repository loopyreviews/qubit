//! `qubit-web`: serves Qubit's browser build and runs its Kubernetes calls on this machine.
//!
//! ```text
//! qubit-web --static <dir> [--listen 127.0.0.1:8787] [--port 8787] [--allow-writes] [--kube-only]
//!           [--no-auth] [--login-header <name>] [--allow-login <email>]... [--allow-origin <origin>]...
//! qubit-web healthcheck [<addr:port>]
//! ```
//!
//! Listens on 127.0.0.1 unless `--listen` says otherwise (`0.0.0.0:8787` in a container). Put it
//! on your tailnet with `tailscale serve --bg 8787`: Tailscale adds a `Tailscale-User-Login`
//! header to every request it proxies, and `/api/*` requires it (`--allow-login` narrows it to
//! those people). Behind another proxy that signs people in, `--login-header` names the header it
//! sets instead (oauth2-proxy `X-Forwarded-Email`, Cloudflare Access
//! `Cf-Access-Authenticated-User-Email`); that proxy must be the only way to reach the port.
//! `--no-auth` drops that for local testing; then only requests for `localhost` / `127.0.0.1` are
//! answered, and it refuses to start on anything but a loopback address.
//!
//! Most options also read a `QUBIT_WEB_*` environment variable (see [`USAGE`]); flags win.
//!
//! - `/healthz`: `ok`, without auth (container and Kubernetes probes; `qubit-web healthcheck`).
//! - `/` and everything else: the files in `--static` (`index.html` for paths without an
//!   extension, so the app's own routes load it).
//! - `/api/kube/bootstrap`, `/api/kube/call/{name}`, `/api/kube/stream/{name}`: see
//!   `qubit_kube::remote`. Without `--allow-writes` everything that changes a cluster (or runs
//!   something in a container) is refused with "Read-only". With `--kube-only` the bootstrap
//!   says so and the browser build offers no SSH mode at all (the host only ever served the
//!   Kubernetes API above; the flag locks the interface to match).
//!
//! Logs one line per API request (name, status, milliseconds); never arguments or results.

use anyhow::{Context as _, Result, bail};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures::StreamExt;
use qubit_kube::remote::host;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const USAGE: &str = "qubit-web --static <dir> [--listen 127.0.0.1:8787] [--port 8787] [--allow-writes] [--kube-only] [--no-auth] [--login-header <name>] [--allow-login <email>]... [--allow-origin <origin>]...
qubit-web healthcheck [<addr:port>]

Serves Qubit's browser build from <dir> and runs its Kubernetes calls with this machine's kubeconfig
(in a pod without one: its ServiceAccount). Share it on your tailnet with `tailscale serve --bg <port>`,
or put it behind a proxy that signs people in and name the header that proxy sets.

  --static <dir>          the web build (index.html, .wasm, .js)
  --listen <addr[:port]>  default 127.0.0.1:8787; 0.0.0.0:8787 in a container
  --port <port>           the port alone, default 8787
  --allow-writes          allow changes (restart, scale, delete, apply, drain, helm, exec…); read-only otherwise
  --kube-only             Kubernetes only: the web app has no SSH mode (no switch, no SSH actions)
  --login-header <name>   the header with the signed-in user, set by the proxy in front: Tailscale-User-Login
                          (default), X-Forwarded-Email (oauth2-proxy), Cf-Access-Authenticated-User-Email
                          (Cloudflare Access). Only that proxy may be able to reach the port.
  --allow-login <email>   only these users (repeatable)
  --allow-origin <origin> also accept API calls from this page origin, with CORS (repeatable)
  --no-auth               no identity header (local testing: loopback address and localhost only)

  healthcheck             GET /healthz on <addr:port> (default QUBIT_WEB_LISTEN, else 127.0.0.1:8787);
                          exits 0 when it answers 200

Environment (flags win; lists are comma-separated): QUBIT_WEB_STATIC, QUBIT_WEB_LISTEN,
QUBIT_WEB_ALLOW_WRITES=true, QUBIT_WEB_KUBE_ONLY=true, QUBIT_WEB_LOGIN_HEADER, QUBIT_WEB_ALLOW_LOGINS,
QUBIT_WEB_ALLOW_ORIGINS.";

/// The identity header `tailscale serve` adds (and strips from what clients send).
const TAILSCALE_LOGIN_HEADER: &str = "tailscale-user-login";

const DEFAULT_PORT: u16 = 8787;

#[derive(Debug)]
struct Opts {
    listen: SocketAddr,
    static_dir: PathBuf,
    allow_writes: bool,
    /// Kubernetes-only: the browser build never offers SSH mode.
    kube_only: bool,
    no_auth: bool,
    /// Lowercase header name whose value is the signed-in user.
    login_header: String,
    allow_logins: Vec<String>,
    allow_origins: Vec<String>,
}

/// `QUBIT_WEB_ALLOW_LOGINS=a@x, b@x`: comma- or space-separated.
fn env_list(v: &str) -> impl Iterator<Item = String> + '_ {
    v.split([',', ' ', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn env_bool(name: &str, v: &str) -> Result<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "" | "0" | "false" | "no" | "off" => Ok(false),
        other => bail!("{name}: `{other}` isn't true or false"),
    }
}

/// `addr:port` sets both; a bare address keeps the port.
fn parse_listen(v: &str, ip: &mut IpAddr, port: &mut u16) -> Result<()> {
    let v = v.trim();
    if let Ok(a) = v.parse::<SocketAddr>() {
        (*ip, *port) = (a.ip(), a.port());
    } else if let Ok(a) = v.trim_matches(['[', ']']).parse::<IpAddr>() {
        *ip = a;
    } else if v == "localhost" {
        *ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    } else {
        bail!("--listen: `{v}` isn't an address (127.0.0.1:8787, 0.0.0.0:8787, [::]:8787)");
    }
    Ok(())
}

/// Headers that never carry a proxy's verdict about who someone is.
fn check_login_header(name: &str) -> Result<String> {
    let name = name.trim().to_ascii_lowercase();
    axum::http::HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| anyhow::anyhow!("--login-header: `{name}` isn't a header name"))?;
    if matches!(
        name.as_str(),
        "host"
            | "origin"
            | "referer"
            | "cookie"
            | "authorization"
            | "content-type"
            | "user-agent"
            | "x-forwarded-for"
            | "x-forwarded-host"
            | "x-real-ip"
    ) {
        bail!("--login-header: `{name}` doesn't name a user");
    }
    Ok(name)
}

/// Options from `QUBIT_WEB_*` (through `env`), then the flags in `args`.
fn parse_args(
    args: impl IntoIterator<Item = String>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Opts> {
    let mut ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut port = DEFAULT_PORT;
    let mut static_dir = env("QUBIT_WEB_STATIC")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut allow_writes = match env("QUBIT_WEB_ALLOW_WRITES") {
        Some(v) => env_bool("QUBIT_WEB_ALLOW_WRITES", &v)?,
        None => false,
    };
    let mut kube_only = match env("QUBIT_WEB_KUBE_ONLY") {
        Some(v) => env_bool("QUBIT_WEB_KUBE_ONLY", &v)?,
        None => false,
    };
    let mut no_auth = false;
    let mut login_header = match env("QUBIT_WEB_LOGIN_HEADER").filter(|v| !v.trim().is_empty()) {
        Some(v) => check_login_header(&v).context("QUBIT_WEB_LOGIN_HEADER")?,
        None => TAILSCALE_LOGIN_HEADER.to_string(),
    };
    let mut allow_logins: Vec<String> = env("QUBIT_WEB_ALLOW_LOGINS")
        .as_deref()
        .map(|v| env_list(v).map(|l| l.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    let mut allow_origins: Vec<String> = env("QUBIT_WEB_ALLOW_ORIGINS")
        .as_deref()
        .map(|v| {
            env_list(v)
                .map(|o| o.trim_end_matches('/').to_string())
                .collect()
        })
        .unwrap_or_default();
    if let Some(v) = env("QUBIT_WEB_LISTEN").filter(|v| !v.trim().is_empty()) {
        parse_listen(&v, &mut ip, &mut port).context("QUBIT_WEB_LISTEN")?;
    }
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .with_context(|| format!("{name} needs a value\n\n{USAGE}"))
        };
        match a.as_str() {
            "--port" => {
                port = value("--port")?
                    .parse()
                    .context("--port: not a port number")?
            }
            "--listen" => parse_listen(&value("--listen")?, &mut ip, &mut port)?,
            "--static" => static_dir = Some(PathBuf::from(value("--static")?)),
            "--allow-writes" => allow_writes = true,
            "--kube-only" => kube_only = true,
            "--no-auth" => no_auth = true,
            "--login-header" => login_header = check_login_header(&value("--login-header")?)?,
            "--allow-login" => allow_logins.push(value("--allow-login")?.to_ascii_lowercase()),
            "--allow-origin" => {
                allow_origins.push(value("--allow-origin")?.trim_end_matches('/').to_string())
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("qubit-web {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => bail!("unknown argument `{other}`\n\n{USAGE}"),
        }
    }
    let static_dir =
        static_dir.with_context(|| format!("--static <dir> is required\n\n{USAGE}"))?;
    let listen = SocketAddr::new(ip, port);
    // `--no-auth` answers anyone who asks for `localhost`, which is only this machine on loopback.
    if no_auth && !ip.is_loopback() {
        bail!(
            "--no-auth only works on a loopback address (127.0.0.1, ::1), not {listen}: anyone who \
             can reach it would use this kubeconfig. Put a proxy that signs people in in front and \
             pass --login-header instead."
        );
    }
    Ok(Opts {
        listen,
        static_dir,
        allow_writes,
        kube_only,
        no_auth,
        login_header,
        allow_logins,
        allow_origins,
    })
}

/// Where `qubit-web healthcheck` asks: `addr:port`, else `QUBIT_WEB_LISTEN`, else 127.0.0.1:8787;
/// a wildcard address (`0.0.0.0`, `::`) means this machine.
fn health_target(arg: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Result<SocketAddr> {
    let mut ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut port = DEFAULT_PORT;
    if let Some(v) = arg
        .map(str::to_string)
        .or_else(|| env("QUBIT_WEB_LISTEN"))
        .filter(|v| !v.trim().is_empty())
    {
        parse_listen(&v, &mut ip, &mut port)?;
    }
    if ip.is_unspecified() {
        ip = match ip {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
    }
    Ok(SocketAddr::new(ip, port))
}

/// `qubit-web healthcheck`: the distroless image has no curl for Docker's HEALTHCHECK.
fn healthcheck(addr: SocketAddr) -> Result<()> {
    let timeout = std::time::Duration::from_secs(3);
    let mut s = TcpStream::connect_timeout(&addr, timeout)
        .with_context(|| format!("could not connect to {addr}"))?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut head = [0u8; 16];
    let n = s.read(&mut head)?;
    let line = String::from_utf8_lossy(&head[..n]);
    if !line.starts_with("HTTP/1.1 200") && !line.starts_with("HTTP/1.0 200") {
        bail!("{addr}/healthz answered `{}`", line.trim());
    }
    Ok(())
}

struct AppState {
    opts: Opts,
}

type Shared = Arc<AppState>;

#[tokio::main]
async fn main() -> Result<()> {
    let env = |k: &str| std::env::var(k).ok();
    let mut argv = std::env::args().skip(1).peekable();
    if argv.peek().map(String::as_str) == Some("healthcheck") {
        let target = health_target(argv.nth(1).as_deref(), env)?;
        return healthcheck(target);
    }
    let opts = parse_args(argv, env)?;
    if !opts.static_dir.join("index.html").is_file() {
        bail!("{} has no index.html", opts.static_dir.display());
    }
    // PATH for kubeconfig exec plugins (aws, gcloud…) and the TLS provider, as the app does.
    qubit_kube::ensure_cli_path();

    let listener = tokio::net::TcpListener::bind(opts.listen)
        .await
        .with_context(|| format!("could not listen on {}", opts.listen))?;
    let tailscale = opts.login_header == TAILSCALE_LOGIN_HEADER;
    eprintln!(
        "qubit-web {}: serving {} on http://{} ({}, {})",
        env!("CARGO_PKG_VERSION"),
        opts.static_dir.display(),
        opts.listen,
        match (opts.allow_writes, opts.kube_only) {
            (true, true) => "changes allowed, Kubernetes-only",
            (true, false) => "changes allowed",
            (false, true) => "read-only, Kubernetes-only",
            (false, false) => "read-only",
        },
        match (opts.no_auth, tailscale, opts.allow_logins.len()) {
            (true, _, _) => "no auth: localhost only".to_string(),
            (false, true, 0) => "any Tailscale user".to_string(),
            (false, true, n) => format!("Tailscale users: {n}"),
            (false, false, 0) => format!("any user named by {}", opts.login_header),
            (false, false, n) => format!("{n} users named by {}", opts.login_header),
        },
    );
    if !opts.no_auth {
        if !opts.listen.ip().is_loopback() {
            eprintln!(
                "qubit-web: trusting {} as the signed-in user: only the proxy that sets it may reach {}",
                opts.login_header, opts.listen
            );
        } else if tailscale {
            eprintln!(
                "qubit-web: share it with `tailscale serve --bg {}`",
                opts.listen.port()
            );
        }
    }

    let state: Shared = Arc::new(AppState { opts });
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/api/kube/bootstrap", get(bootstrap))
        .route("/api/kube/call/{name}", post(call))
        .route("/api/kube/stream/{name}", post(stream))
        .fallback(static_file)
        .layer(middleware::from_fn_with_state(state.clone(), api_guard))
        .with_state(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .context("server failed")
}

// ---------- API ----------

fn json_response(status: u16, body: Value) -> Response {
    let mut r = (
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        axum::Json(body),
    )
        .into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

fn error(status: StatusCode, msg: &str) -> Response {
    json_response(status.as_u16(), json!({ "err": msg }))
}

/// Unauthenticated liveness for probes: no cluster call, no state.
async fn healthz() -> Response {
    let mut r = "ok\n".into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

async fn bootstrap(State(st): State<Shared>) -> Response {
    json_response(
        200,
        host::bootstrap_json(st.opts.allow_writes, st.opts.kube_only).await,
    )
}

/// The arguments: a JSON object (an empty body is no arguments).
fn args(headers: &HeaderMap, body: &Bytes) -> Result<Value, Response> {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.trim_start()
                .to_ascii_lowercase()
                .starts_with("application/json")
        });
    // A JSON content type means a cross-site page can't send it without a CORS preflight.
    if !json {
        return Err(error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be application/json",
        ));
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|e| {
        error(
            StatusCode::BAD_REQUEST,
            &format!("the body isn't JSON: {e}"),
        )
    })
}

async fn call(
    State(st): State<Shared>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let args = match args(&headers, &body) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let (status, body) = host::call_reply(&name, args, st.opts.allow_writes).await;
    let mut r = json_response(status, body);
    if accepts_gzip(&headers) {
        let (parts, body) = r.into_parts();
        if let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await {
            r = if bytes.len() < 1024 {
                Response::from_parts(parts, Body::from(bytes))
            } else {
                let mut r = Response::from_parts(parts, Body::from(gzip(&bytes)));
                set_gzip_headers(r.headers_mut());
                r
            };
        } else {
            r = error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the reply",
            );
        }
    }
    r
}

// ---------- compression ----------

/// Whether the client takes `Content-Encoding: gzip` (every browser does).
fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|e| {
            let mut parts = e.split(';');
            let name = parts.next().unwrap_or("").trim();
            let refused = parts.any(|p| p.trim().replace(' ', "") == "q=0");
            name.eq_ignore_ascii_case("gzip") && !refused
        })
}

fn set_gzip_headers(h: &mut HeaderMap) {
    h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    h.remove(header::CONTENT_LENGTH);
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(5));
    let _ = enc.write_all(bytes);
    enc.finish().unwrap_or_default()
}

/// Gzip for a stream that has to arrive as it's written: every chunk ends in a sync flush, so
/// the browser can decode each line the moment it lands. The window carries across chunks, so
/// a cluster's rows still shrink about tenfold.
fn gzip_stream(
    inner: impl futures::Stream<Item = Vec<u8>> + Send + 'static,
) -> impl futures::Stream<Item = Bytes> + Send + 'static {
    use std::io::Write as _;
    let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(5));
    futures::stream::unfold(
        (Box::pin(inner), Some(enc)),
        |(mut inner, mut enc)| async move {
            let e = enc.as_mut()?;
            let out = match inner.next().await {
                Some(chunk) => {
                    let _ = e.write_all(&chunk);
                    let _ = e.flush();
                    std::mem::take(e.get_mut())
                }
                None => enc.take()?.finish().unwrap_or_default(),
            };
            Some((Bytes::from(out), (inner, enc)))
        },
    )
}

/// Marks a response whose log line is written when its body ends.
#[derive(Clone)]
struct LoggedAtEnd;

/// Writes the stream's log line when the body is dropped (finished, or the browser went away).
struct EndLog {
    label: String,
    started: Instant,
}

impl Drop for EndLog {
    fn drop(&mut self) {
        log_line(&self.label, 200, self.started);
    }
}

async fn stream(
    State(st): State<Shared>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let started = Instant::now();
    let args = match args(&headers, &body) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let lines = match host::start(&name, args, st.opts.allow_writes) {
        Ok(s) => s,
        Err((status, body)) => return json_response(status, body),
    };
    let guard = EndLog {
        label: format!("stream/{name}"),
        started,
    };
    let gz = accepts_gzip(&headers);
    let lines = host::lines(lines);
    let body = if gz {
        Body::from_stream(gzip_stream(lines).map(move |b| {
            let _ = &guard;
            Ok::<_, Infallible>(b)
        }))
    } else {
        Body::from_stream(lines.map(move |b| {
            let _ = &guard;
            Ok::<_, Infallible>(Bytes::from(b))
        }))
    };
    let mut r = Response::new(body);
    let h = r.headers_mut();
    if gz {
        set_gzip_headers(h);
    }
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    r.extensions_mut().insert(LoggedAtEnd);
    r
}

fn log_line(label: &str, status: u16, started: Instant) {
    eprintln!("{label} {status} {}ms", started.elapsed().as_millis());
}

/// `host[:port]` of an origin (`https://a.b:1` → `a.b:1`).
fn origin_host(origin: &str) -> &str {
    origin
        .split_once("://")
        .map_or(origin, |(_, rest)| rest)
        .trim_end_matches('/')
}

fn host_is_local(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

/// Who may call: the proxy's identity header (`--login-header`, Tailscale's by default; or, with
/// `--no-auth`, a request for localhost, so a page on another name resolving here can't), from
/// this page's own origin (or an allowed one).
fn check(opts: &Opts, req: &Request) -> Result<(), Response> {
    let h = req.headers();
    let get = |name: &str| {
        h.get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let host = get(header::HOST.as_str());
    if opts.no_auth {
        if !host.is_some_and(host_is_local) {
            return Err(error(
                StatusCode::FORBIDDEN,
                "with --no-auth only localhost is answered",
            ));
        }
    } else {
        let tailscale = opts.login_header == TAILSCALE_LOGIN_HEADER;
        let Some(login) = get(&opts.login_header) else {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                &if tailscale {
                    "open Qubit through `tailscale serve`".to_string()
                } else {
                    format!(
                        "sign in through the proxy (no {} header)",
                        opts.login_header
                    )
                },
            ));
        };
        if !opts.allow_logins.is_empty() && !opts.allow_logins.contains(&login.to_ascii_lowercase())
        {
            return Err(error(
                StatusCode::FORBIDDEN,
                if tailscale {
                    "this Tailscale user isn't allowed"
                } else {
                    "this user isn't allowed"
                },
            ));
        }
    }
    if let Some(origin) = get(header::ORIGIN.as_str()) {
        let own = [host, get("x-forwarded-host")]
            .into_iter()
            .flatten()
            .any(|h| h.eq_ignore_ascii_case(origin_host(origin)));
        if !own
            && !opts
                .allow_origins
                .iter()
                .any(|o| o == origin.trim_end_matches('/'))
        {
            return Err(error(StatusCode::FORBIDDEN, "cross-origin request refused"));
        }
    } else if get("sec-fetch-site") == Some("cross-site") {
        return Err(error(StatusCode::FORBIDDEN, "cross-origin request refused"));
    }
    Ok(())
}

/// Auth, `Cache-Control: no-store`, CORS for `--allow-origin`, and the log line, for `/api/*`.
async fn api_guard(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }
    let started = Instant::now();
    let label = path.strip_prefix("/api/kube/").unwrap_or(&path).to_string();
    let cors_origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .filter(|o| {
            st.opts
                .allow_origins
                .iter()
                .any(|a| a == o.trim_end_matches('/'))
        })
        .map(str::to_string);

    let mut resp = if req.method() == Method::OPTIONS && cors_origin.is_some() {
        let mut r = StatusCode::NO_CONTENT.into_response();
        let h = r.headers_mut();
        h.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("content-type"),
        );
        h.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
        r
    } else {
        match check(&st.opts, &req) {
            Ok(()) => next.run(req).await,
            Err(r) => r,
        }
    };

    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(o) = cors_origin.and_then(|o| HeaderValue::from_str(&o).ok()) {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, o);
        h.insert(header::VARY, HeaderValue::from_static("Origin"));
    }
    if resp.extensions().get::<LoggedAtEnd>().is_none() {
        log_line(&label, resp.status().as_u16(), started);
    }
    resp
}

// ---------- static files ----------

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// The encodings the request accepts that the build ships copies for, best first.
fn accepted_encodings(headers: &HeaderMap) -> Vec<(&'static str, &'static str)> {
    let accept = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    // `br;q=0` refuses br; any other weight accepts it.
    let takes = |name: &str| {
        accept.split(',').any(|part| {
            let mut it = part.split(';').map(str::trim);
            let enc = it.next().unwrap_or_default();
            let q = it
                .find_map(|p| p.strip_prefix("q="))
                .and_then(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            enc.eq_ignore_ascii_case(name) && q > 0.0
        })
    };
    [("br", "br"), ("gzip", "gz")]
        .into_iter()
        .filter(|(name, _)| takes(name))
        .collect()
}

/// `path`, or its `.br`/`.gz` copy from the build when the browser takes that encoding.
async fn file_response(path: &Path, headers: &HeaderMap) -> Option<Response> {
    let mut encoding = None;
    let mut bytes = None;
    for (name, ext) in accepted_encodings(headers) {
        let mut packed = path.as_os_str().to_owned();
        packed.push(".");
        packed.push(ext);
        if let Ok(b) = tokio::fs::read(&packed).await {
            encoding = Some(name);
            bytes = Some(b);
            break;
        }
    }
    let bytes = match bytes {
        Some(b) => b,
        None => tokio::fs::read(path).await.ok()?,
    };
    let mut r = Response::new(Body::from(bytes));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(path)),
    );
    if let Some(name) = encoding {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static(name));
    }
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    // A content-hashed name never changes meaning, so browsers keep it; anything else (index.html,
    // the icon) is checked every time.
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if is_hashed(path) {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    Some(r)
}

/// `name-<16 hex>.ext`, as scripts/build-web.sh names the wasm and its JS.
fn is_hashed(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.rsplit_once('-'))
        .is_some_and(|(_, h)| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A file from `--static`, `index.html` for `/` and for paths without an extension (the app's
/// routes), else 404.
async fn static_file(
    State(st): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if uri.path().starts_with("/api/") {
        return error(StatusCode::NOT_FOUND, "no such endpoint");
    }
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let root = &st.opts.static_dir;
    let rel = Path::new(uri.path().trim_start_matches('/'));
    let mut path = root.clone();
    for c in rel.components() {
        match c {
            Component::Normal(part) => path.push(part),
            _ => return StatusCode::NOT_FOUND.into_response(),
        }
    }
    if path.is_dir() {
        path.push("index.html");
    }
    if path.is_file()
        && let Some(r) = file_response(&path, &headers).await
    {
        return r;
    }
    if rel.extension().is_none()
        && let Some(r) = file_response(&root.join("index.html"), &headers).await
    {
        return r;
    }
    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_only_when_taken() {
        let with = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::ACCEPT_ENCODING, HeaderValue::from_str(v).unwrap());
            accepts_gzip(&h)
        };
        assert!(with("gzip, deflate, br, zstd"));
        assert!(with("br;q=1.0, GZIP;q=0.5"));
        assert!(!with("br, gzip;q=0"));
        assert!(!with("identity"));
        assert!(!accepts_gzip(&HeaderMap::new()));
    }

    #[tokio::test]
    async fn gzip_stream_decodes_line_by_line() {
        use std::io::Read as _;
        let lines = vec![b"{\"item\":1}\n".to_vec(), b"{\"ok\":null}\n".to_vec()];
        let chunks: Vec<Bytes> = gzip_stream(futures::stream::iter(lines)).collect().await;
        assert_eq!(chunks.len(), 3, "one per line, then the trailer");
        // The first chunk alone already decodes to the first line.
        let mut first = String::new();
        let _ = flate2::read::GzDecoder::new(&chunks[0][..]).read_to_string(&mut first);
        assert_eq!(first, "{\"item\":1}\n");
        let all: Vec<u8> = chunks.concat();
        let mut out = String::new();
        flate2::read::GzDecoder::new(&all[..])
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "{\"item\":1}\n{\"ok\":null}\n");
    }

    #[test]
    fn hashed_names() {
        assert!(is_hashed(Path::new("site/qubit-0123456789abcdef.wasm")));
        assert!(is_hashed(Path::new("qubit-0123456789abcdef.js")));
        assert!(!is_hashed(Path::new("index.html")));
        assert!(!is_hashed(Path::new("qubit_bg.wasm")));
        assert!(!is_hashed(Path::new("my-0123456789abcdeg.js")));
    }

    #[test]
    fn picks_encodings_the_browser_takes() {
        let with = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::ACCEPT_ENCODING, HeaderValue::from_str(v).unwrap());
            accepted_encodings(&h)
                .into_iter()
                .map(|(n, _)| n)
                .collect::<Vec<_>>()
        };
        assert_eq!(with("gzip, deflate, br, zstd"), ["br", "gzip"]);
        assert_eq!(with("gzip;q=1.0, br;q=0"), ["gzip"]);
        assert_eq!(with("identity"), Vec::<&str>::new());
        assert!(accepted_encodings(&HeaderMap::new()).is_empty());
    }

    fn opts(no_auth: bool) -> Opts {
        Opts {
            listen: SocketAddr::from(([127, 0, 0, 1], 8787)),
            static_dir: PathBuf::from("."),
            allow_writes: false,
            kube_only: false,
            no_auth,
            login_header: TAILSCALE_LOGIN_HEADER.into(),
            allow_logins: vec!["me@example.com".into()],
            allow_origins: vec!["https://ok.example".into()],
        }
    }

    fn req(headers: &[(&str, &str)]) -> Request {
        let mut b = Request::builder().uri("/api/kube/bootstrap");
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.body(Body::empty()).unwrap()
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn parse(args: &[&str]) -> Result<Opts> {
        parse_args(args.iter().map(|a| a.to_string()), no_env)
    }

    #[test]
    fn args_parse() {
        let o = parse(&[
            "--static",
            "web",
            "--allow-writes",
            "--allow-login",
            "A@B.c",
        ])
        .unwrap();
        assert_eq!(o.listen, SocketAddr::from(([127, 0, 0, 1], 8787)));
        assert_eq!((o.allow_writes, o.no_auth), (true, false));
        assert_eq!(o.login_header, TAILSCALE_LOGIN_HEADER);
        assert_eq!(o.allow_logins, vec!["a@b.c"]);
        assert!(parse(&["--port", "x", "--static", "w"]).is_err());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn kube_only_flag_and_env() {
        assert!(!parse(&["--static", "w"]).unwrap().kube_only);
        assert!(parse(&["--static", "w", "--kube-only"]).unwrap().kube_only);
        let env = |k: &str| (k == "QUBIT_WEB_KUBE_ONLY").then(|| "true".to_string());
        let via_env =
            parse_args(["--static", "w"].map(String::from), env).unwrap();
        assert!(via_env.kube_only);
        let off = |k: &str| (k == "QUBIT_WEB_KUBE_ONLY").then(|| "false".to_string());
        assert!(!parse_args(["--static", "w"].map(String::from), off).unwrap().kube_only);
        let bad = |k: &str| (k == "QUBIT_WEB_KUBE_ONLY").then(|| "sometimes".to_string());
        assert!(parse_args(["--static", "w"].map(String::from), bad).is_err());
    }

    #[test]
    fn listen_addresses() {
        let at = |args: &[&str]| {
            let mut a = vec!["--static", "w"];
            a.extend_from_slice(args);
            parse(&a).map(|o| o.listen.to_string())
        };
        assert_eq!(at(&["--port", "9000"]).unwrap(), "127.0.0.1:9000");
        assert_eq!(at(&["--listen", "0.0.0.0:8080"]).unwrap(), "0.0.0.0:8080");
        assert_eq!(at(&["--listen", "0.0.0.0"]).unwrap(), "0.0.0.0:8787");
        assert_eq!(
            at(&["--port", "9000", "--listen", "0.0.0.0"]).unwrap(),
            "0.0.0.0:9000"
        );
        assert_eq!(
            at(&["--listen", "0.0.0.0:1", "--port", "2"]).unwrap(),
            "0.0.0.0:2"
        );
        assert_eq!(at(&["--listen", "[::]:8787"]).unwrap(), "[::]:8787");
        assert_eq!(at(&["--listen", "::1"]).unwrap(), "[::1]:8787");
        assert_eq!(at(&["--listen", "localhost"]).unwrap(), "127.0.0.1:8787");
        assert!(at(&["--listen", "localhost:1"]).is_err());
        assert!(at(&["--listen", "example.com"]).is_err());
    }

    #[test]
    fn no_auth_only_on_loopback() {
        let at = |listen: &str| parse(&["--static", "w", "--no-auth", "--listen", listen]);
        assert!(at("127.0.0.1:8787").is_ok());
        assert!(at("[::1]:8787").is_ok());
        assert!(at("0.0.0.0:8787").is_err());
        assert!(at("[::]:8787").is_err());
        assert!(at("192.168.1.10:8787").is_err());
        // The env var counts too.
        let env = |k: &str| (k == "QUBIT_WEB_LISTEN").then(|| "0.0.0.0:8787".to_string());
        assert!(parse_args(["--static", "w", "--no-auth"].map(String::from), env).is_err());
    }

    #[test]
    fn login_header_names() {
        let o = parse(&["--static", "w", "--login-header", "X-Forwarded-Email"]).unwrap();
        assert_eq!(o.login_header, "x-forwarded-email");
        for bad in [
            "Host",
            "origin",
            "Cookie",
            "authorization",
            "x-forwarded-for",
            "not a header",
            "",
        ] {
            assert!(
                parse(&["--static", "w", "--login-header", bad]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn env_vars() {
        let env = |k: &str| {
            match k {
                "QUBIT_WEB_STATIC" => Some("/srv/web"),
                "QUBIT_WEB_LISTEN" => Some("0.0.0.0:8787"),
                "QUBIT_WEB_ALLOW_WRITES" => Some("true"),
                "QUBIT_WEB_LOGIN_HEADER" => Some("Cf-Access-Authenticated-User-Email"),
                "QUBIT_WEB_ALLOW_LOGINS" => Some("A@x.com, b@x.com"),
                "QUBIT_WEB_ALLOW_ORIGINS" => Some("https://a.example/,https://b.example"),
                _ => None,
            }
            .map(String::from)
        };
        let o = parse_args(Vec::<String>::new(), env).unwrap();
        assert_eq!(o.static_dir, PathBuf::from("/srv/web"));
        assert_eq!(o.listen.to_string(), "0.0.0.0:8787");
        assert!(o.allow_writes);
        assert_eq!(o.login_header, "cf-access-authenticated-user-email");
        assert_eq!(o.allow_logins, ["a@x.com", "b@x.com"]);
        assert_eq!(o.allow_origins, ["https://a.example", "https://b.example"]);
        // Flags win over the environment, and lists add to it.
        let o = parse_args(
            [
                "--static",
                "w",
                "--listen",
                "127.0.0.1:1",
                "--allow-login",
                "c@x.com",
            ]
            .map(String::from),
            env,
        )
        .unwrap();
        assert_eq!(o.static_dir, PathBuf::from("w"));
        assert_eq!(o.listen.to_string(), "127.0.0.1:1");
        assert_eq!(o.allow_logins, ["a@x.com", "b@x.com", "c@x.com"]);
        let bad = |k: &'static str, v: &'static str| move |q: &str| (q == k).then(|| v.to_string());
        let w = || ["--static", "w"].map(String::from);
        assert!(parse_args(w(), bad("QUBIT_WEB_ALLOW_WRITES", "maybe")).is_err());
        assert!(
            !parse_args(w(), bad("QUBIT_WEB_ALLOW_WRITES", "false"))
                .unwrap()
                .allow_writes
        );
        assert!(parse_args(w(), bad("QUBIT_WEB_LISTEN", "nope")).is_err());
        assert!(parse_args(w(), bad("QUBIT_WEB_LOGIN_HEADER", "host")).is_err());
    }

    #[test]
    fn health_targets() {
        let t = |arg: Option<&str>, listen: Option<&'static str>| {
            health_target(arg, move |k: &str| {
                (k == "QUBIT_WEB_LISTEN")
                    .then(|| listen.map(String::from))
                    .flatten()
            })
            .unwrap()
            .to_string()
        };
        assert_eq!(t(None, None), "127.0.0.1:8787");
        assert_eq!(t(None, Some("0.0.0.0:9000")), "127.0.0.1:9000");
        assert_eq!(t(None, Some("[::]:9000")), "[::1]:9000");
        assert_eq!(t(Some("10.0.0.2:1"), Some("0.0.0.0:9000")), "10.0.0.2:1");
    }

    #[test]
    fn auth() {
        let o = opts(false);
        let login = TAILSCALE_LOGIN_HEADER;
        assert!(check(&o, &req(&[("host", "mac.ts.net")])).is_err());
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), (login, "Me@example.com")])
            )
            .is_ok()
        );
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), (login, "them@example.com")])
            )
            .is_err()
        );
        // Cross-origin pages are refused, the page's own origin and allowed ones aren't.
        let me = (login, "me@example.com");
        assert!(
            check(
                &o,
                &req(&[
                    ("host", "mac.ts.net"),
                    me,
                    ("origin", "https://evil.example")
                ])
            )
            .is_err()
        );
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), me, ("origin", "https://mac.ts.net")])
            )
            .is_ok()
        );
        assert!(
            check(
                &o,
                &req(&[
                    ("host", "127.0.0.1:8787"),
                    ("x-forwarded-host", "mac.ts.net"),
                    me,
                    ("origin", "https://mac.ts.net")
                ])
            )
            .is_ok()
        );
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), me, ("origin", "https://ok.example")])
            )
            .is_ok()
        );
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), me, ("sec-fetch-site", "cross-site")])
            )
            .is_err()
        );

        let local = opts(true);
        assert!(check(&local, &req(&[("host", "127.0.0.1:8787")])).is_ok());
        assert!(check(&local, &req(&[("host", "localhost:8787")])).is_ok());
        assert!(check(&local, &req(&[("host", "rebound.evil.example:8787")])).is_err());
    }

    #[test]
    fn auth_with_proxy_header() {
        let mut o = opts(false);
        o.listen = SocketAddr::from(([0, 0, 0, 0], 8787));
        o.login_header = "x-forwarded-email".into();
        let host = ("host", "qubit.example.com");
        // Only the configured header counts: Tailscale's is ignored.
        assert!(
            check(
                &o,
                &req(&[host, (TAILSCALE_LOGIN_HEADER, "me@example.com")])
            )
            .is_err()
        );
        assert!(check(&o, &req(&[host, ("x-forwarded-email", "")])).is_err());
        assert!(check(&o, &req(&[host, ("X-Forwarded-Email", "ME@example.com")])).is_ok());
        assert!(check(&o, &req(&[host, ("x-forwarded-email", "them@example.com")])).is_err());
        // Origin checks still apply behind the proxy.
        let me = ("x-forwarded-email", "me@example.com");
        assert!(
            check(
                &o,
                &req(&[host, me, ("origin", "https://qubit.example.com")])
            )
            .is_ok()
        );
        assert!(check(&o, &req(&[host, me, ("origin", "https://evil.example")])).is_err());
        assert!(check(&o, &req(&[host, me, ("sec-fetch-site", "cross-site")])).is_err());
        // Without --allow-login, anyone the proxy signed in.
        o.allow_logins.clear();
        assert!(check(&o, &req(&[host, ("x-forwarded-email", "them@example.com")])).is_ok());
        let r = check(&o, &req(&[host])).unwrap_err();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type(Path::new("a/app_bg.wasm")), "application/wasm");
        assert_eq!(content_type(Path::new("app.js")), "text/javascript");
        assert_eq!(
            content_type(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
    }
}
