//! Sessions, the authenticated-user extractor and client IP resolution.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use base64::Engine as _;
use qubit_vault::crypto;
use sqlx::Row as _;
use uuid::Uuid;

use crate::db::{self, now_ms};
use crate::error::ApiError;
use crate::state::AppState;

/// The caller, resolved from `Authorization: Bearer <token>`.
#[derive(Clone, Debug)]
pub struct AuthUser {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub token_hash: String,
    pub ip: Option<String>,
    pub scope: Scope,
    /// Server administrator (`users.is_admin`).
    pub is_admin: bool,
}

/// What a session may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Master password, recovery or first-run setup: everything.
    Full,
    /// Email sign-in link: manage orgs, members, invites and billing in the dashboard; nothing
    /// that touches keys, vault data or SSH certificates.
    Web,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Full => "full",
            Scope::Web => "web",
        }
    }
}

impl AuthUser {
    /// Refuse web (email link) sessions.
    pub fn require_full(&self) -> Result<(), ApiError> {
        match self.scope {
            Scope::Full => Ok(()),
            Scope::Web => Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                qubit_vault::proto::codes::PASSWORD_REQUIRED,
                "sign in with your master password to do this",
            )),
        }
    }

    /// Server administrators only.
    pub fn require_server_admin(&self) -> Result<(), ApiError> {
        if self.is_admin {
            Ok(())
        } else {
            Err(ApiError::forbidden("only server administrators can do this"))
        }
    }
}

/// Client IP: the socket peer, or the LAST `X-Forwarded-For` entry when `QUBIT_TRUST_PROXY=true`
/// (the entry appended by the trusted proxy directly in front of us; earlier entries are
/// client-controlled).
#[derive(Clone, Debug)]
pub struct ClientIp(pub Option<String>);

pub fn client_ip(parts: &Parts, trust_proxy: bool) -> Option<String> {
    if trust_proxy
        && let Some(last) = parts
            .headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .rfind(|v| !v.is_empty())
    {
        return Some(last.to_string());
    }
    parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
}

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        Ok(ClientIp(client_ip(parts, state.cfg.trust_proxy)))
    }
}

pub fn hash_token(token: &str) -> String {
    hex(&crypto::sha256(token.as_bytes()))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// New opaque random token: `qbs_` + base64url(32 bytes). Returns (token, sha256 hex).
pub fn new_token(prefix: &str) -> (String, String) {
    let raw = crypto::random_bytes::<32>();
    let token = format!(
        "{prefix}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
    );
    let h = hash_token(&token);
    (token, h)
}

pub async fn create_session(
    conn: &mut sqlx::AnyConnection,
    state: &AppState,
    user_id: Uuid,
    ip: Option<&str>,
    device: Option<&str>,
    scope: Scope,
) -> Result<(String, chrono::DateTime<chrono::Utc>), sqlx::Error> {
    let (token, h) = new_token("qbs_");
    let now = now_ms();
    // Email-link sessions are short: a day at most.
    let ttl = match scope {
        Scope::Full => state.cfg.session_ttl,
        Scope::Web => state.cfg.session_ttl.min(std::time::Duration::from_secs(24 * 3600)),
    };
    let expires = now + ttl.as_millis() as i64;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at, ip, device, scope) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(h)
    .bind(user_id.to_string())
    .bind(now)
    .bind(expires)
    .bind(ip.map(str::to_string))
    .bind(device.map(|d| d.chars().take(100).collect::<String>()))
    .bind(scope.as_str())
    .execute(&mut *conn)
    .await?;
    // Opportunistic cleanup of expired sessions.
    sqlx::query("DELETE FROM sessions WHERE expires_at < $1")
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok((token, db::ms_to_dt(expires)))
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?
            .trim();
        let h = hash_token(token);
        // Lookup is by SHA-256 of the token (an index lookup on a uniformly random value, so it
        // leaks nothing useful through timing).
        let row = sqlx::query(
            "SELECT u.id, u.email, u.name, u.is_admin, s.expires_at, s.scope FROM sessions s \
             JOIN users u ON u.id = s.user_id WHERE s.token_hash = $1",
        )
        .bind(&h)
        .fetch_optional(&state.db.pool)
        .await?
        .ok_or_else(|| ApiError::unauthorized("session expired or invalid; sign in again"))?;
        let expires: i64 = row.try_get("expires_at")?;
        if expires < now_ms() {
            return Err(ApiError::unauthorized("session expired; sign in again"));
        }
        Ok(AuthUser {
            id: db::get_uuid(&row, "id")?,
            email: row.try_get("email")?,
            name: row.try_get("name")?,
            token_hash: h,
            ip: client_ip(parts, state.cfg.trust_proxy),
            scope: match row.try_get::<String, _>("scope")?.as_str() {
                "full" => Scope::Full,
                _ => Scope::Web,
            },
            is_admin: row.try_get::<i64, _>("is_admin")? != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    fn parts(xff: &[&str]) -> Parts {
        let mut b = Request::builder();
        for v in xff {
            b = b.header("x-forwarded-for", *v);
        }
        let (mut p, _) = b.body(()).unwrap().into_parts();
        p.extensions
            .insert(ConnectInfo::<SocketAddr>("10.1.2.3:5555".parse().unwrap()));
        p
    }

    #[test]
    fn forwarded_for_only_when_trusted_and_last_entry() {
        let p = parts(&["1.1.1.1, 2.2.2.2", "3.3.3.3"]);
        assert_eq!(client_ip(&p, false).as_deref(), Some("10.1.2.3"));
        assert_eq!(client_ip(&p, true).as_deref(), Some("3.3.3.3"));
        let p = parts(&["9.9.9.9, 8.8.8.8"]);
        assert_eq!(client_ip(&p, true).as_deref(), Some("8.8.8.8"));
        let p = parts(&[]);
        assert_eq!(client_ip(&p, true).as_deref(), Some("10.1.2.3"));
    }

    #[test]
    fn tokens_are_random_and_hashed() {
        let (a, ha) = new_token("qbs_");
        let (b, _) = new_token("qbs_");
        assert_ne!(a, b);
        assert!(a.starts_with("qbs_"));
        assert_eq!(hash_token(&a), ha);
        assert_eq!(ha.len(), 64);
    }
}
