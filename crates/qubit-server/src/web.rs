//! The web dashboard, served by the server itself when `QUBIT_WEB_DIR` is set (the self-hosted
//! image), so first-run setup, email sign-in and the admin pages work without anything else.
//!
//! On Qubit Cloud the dashboard runs on usequbit.app behind a small Node proxy
//! (`website/server/api-proxy.js`) that keeps the session in an HttpOnly cookie. Here the server does
//! the same itself, with the same rules, so the dashboard code is identical in both places:
//!
//! - Requests marked `X-Qubit-Web: 1` that sign in (`/auth/login`, `/auth/magic/finish`,
//!   `/setup/account`) get the session as an HttpOnly `qubit_session` cookie, and the token is
//!   removed from the JSON.
//! - A request with that cookie and no `Authorization` header is authenticated by it. State-changing
//!   requests also need `X-Qubit-Web: 1` and a same-origin `Origin`, so another site can't ride the
//!   cookie. Account creation, recovery and vault sync stay app-only, as on the proxy.

use std::path::{Component, Path, PathBuf};

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use qubit_vault::proto::{API_PREFIX, ErrorBody};

use crate::state::AppState;

pub const SESSION_COOKIE: &str = "qubit_session";

/// Sign-in answers whose token becomes the cookie.
const SIGN_IN_PATHS: &[&str] = &["/auth/login", "/auth/magic/finish", "/setup/account"];
/// Never reachable with the cookie: they need the app's own cryptography.
const APP_ONLY_PATHS: &[&str] = &["/auth/register", "/sync/push", "/sync/pull"];
const APP_ONLY_PREFIXES: &[&str] = &["/auth/recover/"];

const MAX_SIGN_IN_BODY: usize = 1024 * 1024;

fn deny(status: StatusCode, code: &str, message: &str) -> Response {
    let body = ErrorBody {
        error: code.to_string(),
        message: message.to_string(),
    };
    (status, axum::Json(body)).into_response()
}

fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The host the browser addressed: `Host`, or the proxy's `X-Forwarded-Host` when trusted.
fn request_host(headers: &HeaderMap, trust_proxy: bool) -> Option<String> {
    let forwarded = trust_proxy
        .then(|| headers.get("x-forwarded-host"))
        .flatten()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next());
    forwarded
        .or_else(|| headers.get(header::HOST).and_then(|v| v.to_str().ok()))
        .map(|h| h.trim().to_ascii_lowercase())
}

/// Whether `Origin` names this site (scheme aside: TLS may end at a proxy in front of us).
fn same_origin(headers: &HeaderMap, trust_proxy: bool) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(rest) = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://")) else {
        return false;
    };
    request_host(headers, trust_proxy).is_some_and(|h| rest.eq_ignore_ascii_case(&h))
}

fn is_https(st: &AppState, headers: &HeaderMap) -> bool {
    let forwarded = st.cfg.trust_proxy
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("https"));
    forwarded || crate::setup::base_url(&st.cfg).starts_with("https://")
}

fn session_cookie(token: &str, expires: &chrono::DateTime<chrono::Utc>, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={token}; HttpOnly{secure}; SameSite=Lax; Path=/; Expires={}",
        expires.format("%a, %d %b %Y %H:%M:%S GMT")
    )
}

fn clear_cookie(secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{SESSION_COOKIE}=; HttpOnly{secure}; SameSite=Lax; Path=/; Max-Age=0")
}

fn cookie_safe(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-'))
}

/// Cookie sessions for the dashboard (see the module docs). Only installed with `QUBIT_WEB_DIR`.
pub async fn cookie_sessions(State(st): State<AppState>, mut req: Request, next: Next) -> Response {
    let Some(api_path) = req.uri().path().strip_prefix(API_PREFIX).map(str::to_string) else {
        return next.run(req).await;
    };
    let headers = req.headers();
    let web = headers.get("x-qubit-web").is_some_and(|v| v == "1");
    let bearer = headers.contains_key(header::AUTHORIZATION);
    let cookie = if bearer { None } else { read_cookie(headers, SESSION_COOKIE) };
    if !web && cookie.is_none() {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let safe = method == Method::GET || method == Method::HEAD;
    let trust = st.cfg.trust_proxy;
    if safe {
        if headers.contains_key(header::ORIGIN) && !same_origin(headers, trust) {
            return deny(StatusCode::FORBIDDEN, "forbidden", "cross-site request refused");
        }
    } else {
        let fetch_site_ok = headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .is_none_or(|v| v == "same-origin");
        if !web {
            return deny(StatusCode::FORBIDDEN, "forbidden", "missing X-Qubit-Web header");
        }
        if !same_origin(headers, trust) || !fetch_site_ok {
            return deny(StatusCode::FORBIDDEN, "forbidden", "cross-site request refused");
        }
    }
    let p = api_path.trim_end_matches('/');
    let app_only = APP_ONLY_PATHS.contains(&p) || APP_ONLY_PREFIXES.iter().any(|x| format!("{p}/").starts_with(x));
    if cookie.is_some() && app_only {
        return deny(StatusCode::FORBIDDEN, "forbidden", "not available on the web; use the Qubit app");
    }
    let secure = is_https(&st, req.headers());
    let sign_in = web && method == Method::POST && SIGN_IN_PATHS.contains(&p);
    if let Some(token) = &cookie
        && !sign_in
        && let Ok(v) = HeaderValue::from_str(&format!("Bearer {token}"))
    {
        req.headers_mut().insert(header::AUTHORIZATION, v);
    }

    let res = next.run(req).await;

    if sign_in && res.status() == StatusCode::OK {
        return sign_in_response(res, secure).await;
    }
    let mut res = res;
    let signed_out = p == "/auth/logout" || (res.status() == StatusCode::UNAUTHORIZED && cookie.is_some());
    if (cookie.is_some() || web)
        && signed_out
        && let Ok(v) = HeaderValue::from_str(&clear_cookie(secure))
    {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// Move the session token from a sign-in answer into the cookie.
async fn sign_in_response(res: Response, secure: bool) -> Response {
    let bad = || deny(StatusCode::INTERNAL_SERVER_ERROR, "internal", "unexpected sign-in answer");
    let Ok(bytes) = to_bytes(res.into_body(), MAX_SIGN_IN_BODY).await else {
        return bad();
    };
    let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return bad();
    };
    let Some(obj) = json.as_object_mut() else {
        return bad();
    };
    let token = obj.remove("token").and_then(|t| t.as_str().map(str::to_string));
    let expires = obj
        .get("expires_at")
        .and_then(|e| e.as_str())
        .and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok())
        .map(|e| e.with_timezone(&chrono::Utc));
    let (Some(token), Some(expires)) = (token, expires) else {
        return bad();
    };
    if !cookie_safe(&token) {
        return bad();
    }
    let mut out = axum::Json(json).into_response();
    if let Ok(v) = HeaderValue::from_str(&session_cookie(&token, &expires, secure)) {
        out.headers_mut().append(header::SET_COOKIE, v);
    }
    out.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out
}

// ---------------------------------------------------------------------------------------------
// Static files
// ---------------------------------------------------------------------------------------------

/// Paths the dashboard renders: each gets `app.html`.
pub fn is_app_route(path: &str) -> bool {
    let p = path.trim_end_matches('/');
    if matches!(p, "" | "/setup" | "/signin" | "/signin/magic" | "/admin" | "/account" | "/orgs") {
        return true;
    }
    let Some(rest) = p.strip_prefix("/orgs/") else {
        return false;
    };
    let (id, section) = rest.split_once('/').map_or((rest, None), |(a, b)| (a, Some(b)));
    let id_ok = (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    id_ok && matches!(section, None | Some("members" | "billing" | "audit"))
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A file under `root` for a URL path, refusing anything that could leave it.
fn resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let rel = url_path.strip_prefix('/')?;
    if rel.is_empty() || rel.contains('\\') || rel.contains('\0') || rel.contains("%") {
        return None;
    }
    let rel = Path::new(rel);
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(rel))
}

fn security_headers(res: &mut Response, https: bool, html: bool) {
    let h = res.headers_mut();
    let mut set = |k: &'static str, v: &str| {
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    };
    set("x-content-type-options", "nosniff");
    set("referrer-policy", "strict-origin-when-cross-origin");
    if https {
        set("strict-transport-security", "max-age=31536000");
    }
    if html {
        set("x-frame-options", "DENY");
        set("cross-origin-opener-policy", "same-origin");
        set("permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()");
        let mut csp = vec![
            "default-src 'none'",
            "img-src 'self' data:",
            "script-src 'self' 'wasm-unsafe-eval'",
            "worker-src 'self'",
            "connect-src 'self'",
            "style-src 'self'",
            "font-src 'self'",
            "base-uri 'none'",
            "form-action 'none'",
            "frame-ancestors 'none'",
        ];
        // Only over https: on a plain-http LAN install it would break every request.
        if https {
            csp.push("upgrade-insecure-requests");
        }
        set("content-security-policy", &csp.join("; "));
    }
}

async fn file_response(path: &Path, method: &Method, cache: &'static str) -> Option<Response> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    if !meta.is_file() {
        return None;
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(tokio::fs::read(path).await.ok()?)
    };
    let mut res = Response::new(body);
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(path)));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Some(res)
}

/// Fallback for everything that isn't the API: the dashboard's pages and files.
pub async fn serve(State(st): State<AppState>, req: Request) -> Response {
    let Some(root) = st.cfg.web_dir.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let https = is_https(&st, req.headers());
    let path = req.uri().path();
    if is_app_route(path) {
        if let Some(mut res) = file_response(&root.join("app.html"), &method, "no-cache").await {
            security_headers(&mut res, https, true);
            return res;
        }
    } else if let Some(f) = resolve(root, path)
        && f.file_name().is_some_and(|n| n != "app.html")
    {
        // Vite (app-assets/) and the site build (assets/) put a content hash in file names.
        let hashed = path.starts_with("/app-assets/") || path.starts_with("/assets/");
        let cache = if hashed { "public, max-age=31536000, immutable" } else { "public, max-age=86400" };
        if let Some(mut res) = file_response(&f, &method, cache).await {
            security_headers(&mut res, https, false);
            return res;
        }
    }
    let mut res = (StatusCode::NOT_FOUND, "Not found\n").into_response();
    security_headers(&mut res, https, false);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_routes() {
        for p in ["/", "/setup", "/signin", "/signin/magic", "/admin/", "/orgs", "/orgs/abc-1", "/orgs/abc/billing"] {
            assert!(is_app_route(p), "{p}");
        }
        for p in ["/orgs/abc/other", "/app.html", "/orgs/a/b/c", "/setupx", "/orgs/a_b"] {
            assert!(!is_app_route(p), "{p}");
        }
    }

    #[test]
    fn resolve_stays_inside() {
        let root = Path::new("/srv/web");
        assert_eq!(resolve(root, "/app-assets/a.js"), Some(PathBuf::from("/srv/web/app-assets/a.js")));
        for bad in ["/../etc/passwd", "/app-assets/../../x", "/a\\b", "/%2e%2e/x", "/"] {
            assert_eq!(resolve(root, bad), None, "{bad}");
        }
    }

    #[test]
    fn origin_checks() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("q.example.com"));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://q.example.com"));
        assert!(same_origin(&h, false));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
        assert!(!same_origin(&h, false));
        h.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(!same_origin(&h, false));
        let mut c = HeaderMap::new();
        c.insert(header::COOKIE, HeaderValue::from_static("a=1; qubit_session=qbs_x; b=2"));
        assert_eq!(read_cookie(&c, SESSION_COOKIE).as_deref(), Some("qbs_x"));
    }
}
