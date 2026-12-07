//! The person's own profile: name, picture, email address and sessions.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use qubit_vault::proto::{OkResponse as OkBody, codes, normalize_email};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;
use uuid::Uuid;

use super::{AccountBundle, audit, avatar_url, bundle, clean_name, user_by_email, user_by_id, valid_email};
use crate::auth::{AuthUser, ClientIp, hash_token, new_token};
use crate::db::now_ms;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// The largest picture accepted, decoded. The dashboard uploads a 512x512 crop, well under this.
pub const AVATAR_MAX_BYTES: usize = 512 * 1024;

/// How long the link mailed to a new address works.
pub const EMAIL_CHANGE_TTL_MINUTES: u64 = 30;

fn rate_limited() -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, codes::RATE_LIMITED, "too many attempts; try again later")
}

fn email_taken() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, codes::EMAIL_TAKEN, "another account already uses that email address")
}

fn email_link_invalid() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        codes::EMAIL_LINK_INVALID,
        "this link has expired or was already used",
    )
}

// ---------------------------------------------------------------------------------------------
// Name
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct NameRequest {
    pub name: String,
}

/// `PUT /account/name`: answers with the updated account, like `GET /account`.
pub async fn put_name(
    State(st): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Json(req): Json<NameRequest>,
) -> ApiResult<Json<AccountBundle>> {
    let name = clean_name(&req.name, "name")?;
    sqlx::query("UPDATE users SET name = $1 WHERE id = $2")
        .bind(&name)
        .bind(user.id.to_string())
        .execute(&st.db.pool)
        .await?;
    audit(&st.db.pool, None, Some(user.id), &user.email, "account.name_changed", &name, ip.as_deref()).await?;
    Ok(Json(bundle(&user_by_id(&st, user.id).await?)))
}

// ---------------------------------------------------------------------------------------------
// Profile picture
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct AvatarRequest {
    pub content_type: String,
    /// Standard base64 of the image file.
    pub data: String,
}

#[derive(Serialize)]
pub struct AvatarResponse {
    pub avatar_url: String,
}

/// Whether `bytes` start the way a `content_type` file does.
fn magic_matches(content_type: &str, bytes: &[u8]) -> bool {
    match content_type {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

/// `PUT /account/avatar`: a PNG, JPEG or WebP, checked by its first bytes, at most 512 KiB.
pub async fn put_avatar(
    State(st): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Json(req): Json<AvatarRequest>,
) -> ApiResult<Json<AvatarResponse>> {
    if !matches!(req.content_type.as_str(), "image/png" | "image/jpeg" | "image/webp") {
        return Err(ApiError::bad_request("the picture must be a PNG, JPEG or WebP image"));
    }
    // Base64 is 4/3 the size: refuse an oversized upload before decoding it.
    if req.data.len() > AVATAR_MAX_BYTES.div_ceil(3) * 4 + 4 {
        return Err(too_large());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(req.data.trim())
        .map_err(|_| ApiError::bad_request("the picture isn't valid base64"))?;
    if bytes.len() > AVATAR_MAX_BYTES {
        return Err(too_large());
    }
    if !magic_matches(&req.content_type, &bytes) {
        return Err(ApiError::bad_request(format!("the picture isn't a {} file", &req.content_type["image/".len()..])));
    }
    let now = now_ms();
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let mut tx = st.db.pool.begin().await?;
    sqlx::query("DELETE FROM avatars WHERE user_id = $1")
        .bind(user.id.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO avatars (user_id, content_type, data, updated_at) VALUES ($1, $2, $3, $4)")
        .bind(user.id.to_string())
        .bind(&req.content_type)
        .bind(data)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    audit(&mut *tx, None, Some(user.id), &user.email, "account.avatar_changed", &user.email, ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(AvatarResponse {
        avatar_url: avatar_url(user.id, Some(now)).unwrap_or_default(),
    }))
}

fn too_large() -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        codes::BAD_REQUEST,
        format!("the picture must be at most {} KiB", AVATAR_MAX_BYTES / 1024),
    )
}

/// `DELETE /account/avatar`.
pub async fn delete_avatar(
    State(st): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
) -> ApiResult<Json<OkBody>> {
    let removed = sqlx::query("DELETE FROM avatars WHERE user_id = $1")
        .bind(user.id.to_string())
        .execute(&st.db.pool)
        .await?
        .rows_affected();
    if removed > 0 {
        audit(&st.db.pool, None, Some(user.id), &user.email, "account.avatar_removed", &user.email, ip.as_deref()).await?;
    }
    Ok(Json(OkBody { ok: true }))
}

/// `GET /users/{id}/avatar`: the caller's own picture, or that of someone in one of their
/// organizations. Anyone else's is a 404, the same as no picture, so accounts don't leak.
pub async fn get_avatar(State(st): State<AppState>, user: AuthUser, Path(id): Path<Uuid>) -> ApiResult<Response> {
    let not_found = || ApiError::not_found("no such picture");
    if id != user.id {
        let shared = sqlx::query(
            "SELECT 1 AS x FROM org_members a JOIN org_members b ON a.org_id = b.org_id \
             WHERE a.user_id = $1 AND b.user_id = $2 LIMIT 1",
        )
        .bind(user.id.to_string())
        .bind(id.to_string())
        .fetch_optional(&st.db.pool)
        .await?;
        if shared.is_none() {
            return Err(not_found());
        }
    }
    let row = sqlx::query("SELECT content_type, data FROM avatars WHERE user_id = $1")
        .bind(id.to_string())
        .fetch_optional(&st.db.pool)
        .await?
        .ok_or_else(not_found)?;
    let content_type: String = row.try_get("content_type")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(row.try_get::<String, _>("data")?)
        .map_err(anyhow::Error::from)?;
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&content_type).map_err(anyhow::Error::from)?);
    // Each upload has its own `?v=` URL, so a URL's picture never changes.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'"));
    Ok(res)
}

// ---------------------------------------------------------------------------------------------
// Email address
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct EmailChangeRequest {
    pub email: String,
}

/// `POST /account/email`: mail a confirmation link to the new address. Needs a master-password
/// session: an email-link session only proves the old address, and changing it is how an account
/// would be taken over.
pub async fn request_email_change(
    State(st): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Json(req): Json<EmailChangeRequest>,
) -> ApiResult<Json<OkBody>> {
    user.require_full()?;
    let email = normalize_email(&req.email);
    if !valid_email(&email) {
        return Err(ApiError::bad_request("invalid email address"));
    }
    if email == user.email {
        return Err(ApiError::bad_request("that's already your email address"));
    }
    let (Some(mailer), Some(web)) = (st.mailer(), crate::setup::web_url(&st.cfg)) else {
        return Err(super::admin::email_not_configured());
    };
    let user_key = format!("emailchange|{}", user.id);
    let ip_key = format!("emailchange|{}", ip.as_deref().unwrap_or("-"));
    if !st.limiter.check(&user_key) || !st.limiter.check(&ip_key) {
        return Err(rate_limited());
    }
    if user_by_email(&st, &email).await?.is_some() {
        return Err(email_taken());
    }
    let (token, token_hash) = new_token("qbe_");
    let now = now_ms();
    let ttl_ms = (EMAIL_CHANGE_TTL_MINUTES * 60 * 1000) as i64;
    let mut tx = st.db.pool.begin().await?;
    // One pending change per account: a new request replaces the last one.
    sqlx::query("DELETE FROM email_changes WHERE user_id = $1 OR expires_at < $2")
        .bind(user.id.to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO email_changes (token_hash, user_id, new_email, created_at, expires_at) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(token_hash)
    .bind(user.id.to_string())
    .bind(&email)
    .bind(now)
    .bind(now + ttl_ms)
    .execute(&mut *tx)
    .await?;
    audit(&mut *tx, None, Some(user.id), &user.email, "account.email_change_requested", &email, ip.as_deref()).await?;
    tx.commit().await?;
    let link = format!("{web}/account?confirm_email={token}");
    tokio::spawn(async move {
        if let Err(e) = mailer.send_email_change_confirm(&email, &link, EMAIL_CHANGE_TTL_MINUTES).await {
            tracing::warn!(error = %format!("{e:#}"), "email change confirmation failed");
        }
    });
    Ok(Json(OkBody { ok: true }))
}

#[derive(Deserialize)]
pub struct EmailConfirmRequest {
    pub token: String,
}

#[derive(Serialize)]
pub struct EmailConfirmResponse {
    pub email: String,
}

/// `POST /account/email/confirm`: no session needed; the mailed token is the proof that the new
/// address is theirs. The old address is told it changed.
pub async fn confirm_email_change(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<EmailConfirmRequest>,
) -> ApiResult<Json<EmailConfirmResponse>> {
    if !st.limiter.check(&format!("emailconfirm|{}", ip.as_deref().unwrap_or("-"))) {
        return Err(rate_limited());
    }
    if !req.token.starts_with("qbe_") || req.token.len() > 128 {
        return Err(email_link_invalid());
    }
    let mut tx = st.db.pool.begin().await?;
    let row = sqlx::query("SELECT user_id, new_email, expires_at FROM email_changes WHERE token_hash = $1")
        .bind(hash_token(&req.token))
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(email_link_invalid)?;
    let user_id = crate::db::get_uuid(&row, "user_id")?;
    let new_email: String = row.try_get("new_email")?;
    if row.try_get::<i64, _>("expires_at")? < now_ms() {
        return Err(email_link_invalid());
    }
    let taken = sqlx::query("SELECT 1 AS x FROM users WHERE email = $1 AND id <> $2")
        .bind(&new_email)
        .bind(user_id.to_string())
        .fetch_optional(&mut *tx)
        .await?;
    if taken.is_some() {
        return Err(email_taken());
    }
    let old: String = sqlx::query("SELECT email FROM users WHERE id = $1")
        .bind(user_id.to_string())
        .fetch_one(&mut *tx)
        .await?
        .try_get("email")?;
    sqlx::query("UPDATE users SET email = $1 WHERE id = $2")
        .bind(&new_email)
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM email_changes WHERE user_id = $1")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    let target = format!("{old} -> {new_email}");
    audit(&mut *tx, None, Some(user_id), &new_email, "account.email_changed", &target, ip.as_deref()).await?;
    tx.commit().await?;
    if let Some(mailer) = st.mailer() {
        let new = new_email.clone();
        tokio::spawn(async move {
            if let Err(e) = mailer.send_email_changed_notice(&old, &new).await {
                tracing::warn!(error = %format!("{e:#}"), "email changed notice failed");
            }
        });
    }
    Ok(Json(EmailConfirmResponse { email: new_email }))
}

// ---------------------------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------------------------

/// `POST /account/sessions/revoke-all`: sign out every device, this one included.
pub async fn revoke_all_sessions(
    State(st): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
) -> ApiResult<Json<OkBody>> {
    let mut tx = st.db.pool.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user.id.to_string())
        .execute(&mut *tx)
        .await?;
    audit(&mut *tx, None, Some(user.id), &user.email, "account.sessions_revoked", &user.email, ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(OkBody { ok: true }))
}

#[cfg(test)]
mod tests {
    use super::magic_matches;

    #[test]
    fn picture_types_are_checked_by_their_first_bytes() {
        assert!(magic_matches("image/png", b"\x89PNG\r\n\x1a\nrest"));
        assert!(magic_matches("image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(magic_matches("image/webp", b"RIFF\x10\0\0\0WEBPVP8 "));
        assert!(!magic_matches("image/png", &[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(!magic_matches("image/webp", b"RIFF\x10\0\0\0AVI "));
        assert!(!magic_matches("image/gif", b"GIF89a"));
        assert!(!magic_matches("image/webp", b"RIFF"));
    }
}
