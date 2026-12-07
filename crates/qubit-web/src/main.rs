//! `qubit-web`: serves Qubit's browser build and runs its Kubernetes calls on this machine.
//!
//! ```text
//! qubit-web --static <dir> [--port 8787] [--allow-writes] [--no-auth]
//!           [--allow-login <email>]... [--allow-origin <origin>]...
//! ```
//!
//! Listens on 127.0.0.1 only. Put it on your tailnet with `tailscale serve --bg 8787`: Tailscale
//! adds a `Tailscale-User-Login` header to every request it proxies, and `/api/*` requires it
//! (`--allow-login` narrows it to those people). `--no-auth` drops that for local testing; then
//! only requests for `localhost` / `127.0.0.1` are answered.
//!
//! - `/` and everything else: the files in `--static` (`index.html` for paths without an
//!   extension, so the app's own routes load it).
//! - `/api/kube/bootstrap`, `/api/kube/call/{name}`, `/api/kube/stream/{name}`: see
//!   `qubit_kube::remote`. Without `--allow-writes` everything that changes a cluster (or runs
//!   something in a container) is refused with "Read-only".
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
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const USAGE: &str = "qubit-web --static <dir> [--port 8787] [--allow-writes] [--no-auth] [--allow-login <email>]... [--allow-origin <origin>]...

Serves Qubit's browser build from <dir> on 127.0.0.1:<port> and runs its Kubernetes calls with this
machine's kubeconfig. Share it on your tailnet with `tailscale serve --bg <port>`.

  --static <dir>          the web build (index.html, .wasm, .js)
  --port <port>           default 8787
  --allow-writes          allow changes (restart, scale, delete, apply, drain, helm, exec…); read-only otherwise
  --no-auth               don't require Tailscale's identity header (local testing; localhost only)
  --allow-login <email>   only these Tailscale users (repeatable)
  --allow-origin <origin> also accept API calls from this page origin, with CORS (repeatable)";

/// The identity header `tailscale serve` adds (and strips from what clients send).
const LOGIN_HEADER: &str = "tailscale-user-login";

#[derive(Debug)]
struct Opts {
    port: u16,
    static_dir: PathBuf,
    allow_writes: bool,
    no_auth: bool,
    allow_logins: Vec<String>,
    allow_origins: Vec<String>,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Opts> {
    let mut port = 8787;
    let mut static_dir = None;
    let mut allow_writes = false;
    let mut no_auth = false;
    let mut allow_logins = Vec::new();
    let mut allow_origins = Vec::new();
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
            "--static" => static_dir = Some(PathBuf::from(value("--static")?)),
            "--allow-writes" => allow_writes = true,
            "--no-auth" => no_auth = true,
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
    Ok(Opts {
        port,
        static_dir,
        allow_writes,
        no_auth,
        allow_logins,
        allow_origins,
    })
}

struct AppState {
    opts: Opts,
}

type Shared = Arc<AppState>;

#[tokio::main]
async fn main() -> Result<()> {
    let opts = parse_args(std::env::args().skip(1))?;
    if !opts.static_dir.join("index.html").is_file() {
        bail!("{} has no index.html", opts.static_dir.display());
    }
    // PATH for kubeconfig exec plugins (aws, gcloud…) and the TLS provider, as the app does.
    qubit_kube::ensure_cli_path();

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", opts.port))
        .await
        .with_context(|| format!("could not listen on 127.0.0.1:{}", opts.port))?;
    eprintln!(
        "qubit-web {}: serving {} on http://127.0.0.1:{} ({}, {})",
        env!("CARGO_PKG_VERSION"),
        opts.static_dir.display(),
        opts.port,
        if opts.allow_writes {
            "changes allowed"
        } else {
            "read-only"
        },
        match (opts.no_auth, opts.allow_logins.is_empty()) {
            (true, _) => "no auth: localhost only".to_string(),
            (false, true) => "any Tailscale user".to_string(),
            (false, false) => format!("Tailscale users: {}", opts.allow_logins.len()),
        },
    );
    if !opts.no_auth {
        eprintln!(
            "qubit-web: share it with `tailscale serve --bg {}`",
            opts.port
        );
    }

    let state: Shared = Arc::new(AppState { opts });
    let app = Router::new()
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

async fn bootstrap(State(st): State<Shared>) -> Response {
    json_response(200, host::bootstrap_json(st.opts.allow_writes).await)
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

/// Who may call: Tailscale's identity header (or, with `--no-auth`, a request for localhost, so a
/// page on another name resolving here can't), from this page's own origin (or an allowed one).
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
        let Some(login) = get(LOGIN_HEADER) else {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "open Qubit through `tailscale serve`",
            ));
        };
        if !opts.allow_logins.is_empty() && !opts.allow_logins.contains(&login.to_ascii_lowercase())
        {
            return Err(error(
                StatusCode::FORBIDDEN,
                "this Tailscale user isn't allowed",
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
            port: 8787,
            static_dir: PathBuf::from("."),
            allow_writes: false,
            no_auth,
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

    #[test]
    fn args_parse() {
        let o = parse_args(
            [
                "--static",
                "web",
                "--allow-writes",
                "--allow-login",
                "A@B.c",
            ]
            .map(String::from),
        )
        .unwrap();
        assert_eq!((o.port, o.allow_writes, o.no_auth), (8787, true, false));
        assert_eq!(o.allow_logins, vec!["a@b.c"]);
        assert!(parse_args(["--port", "x", "--static", "w"].map(String::from)).is_err());
        assert!(parse_args(Vec::<String>::new()).is_err());
    }

    #[test]
    fn auth() {
        let o = opts(false);
        assert!(check(&o, &req(&[("host", "mac.ts.net")])).is_err());
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), (LOGIN_HEADER, "Me@example.com")])
            )
            .is_ok()
        );
        assert!(
            check(
                &o,
                &req(&[("host", "mac.ts.net"), (LOGIN_HEADER, "them@example.com")])
            )
            .is_err()
        );
        // Cross-origin pages are refused, the page's own origin and allowed ones aren't.
        let me = (LOGIN_HEADER, "me@example.com");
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
    fn content_types() {
        assert_eq!(content_type(Path::new("a/app_bg.wasm")), "application/wasm");
        assert_eq!(content_type(Path::new("app.js")), "text/javascript");
        assert_eq!(
            content_type(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
    }
}
