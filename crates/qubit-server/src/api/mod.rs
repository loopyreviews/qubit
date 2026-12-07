//! JSON API (`/api/v1`) and shared handler helpers.

mod account;
mod admin;
pub mod billing;
mod orgs;
mod profile;
mod ssh;
mod sync;

use std::collections::BTreeSet;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post, put};
use qubit_model::{MemberStatus, Role};
use qubit_vault::crypto;
use qubit_vault::proto::{AccountBundle, KdfParams, KeyGrant, PublicKeys, b64d};
use sqlx::{Any, Row as _};
use uuid::Uuid;

use crate::db::{self, get_uuid, now_ms, parse_role, parse_status};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Body limit for sync pushes and key-rotation uploads (every item of a vault re-encrypted).
pub const SYNC_BODY_LIMIT: usize = 32 * 1024 * 1024;

pub fn router() -> Router<AppState> {
    let sync_routes = Router::new()
        .route("/sync/push", post(sync::push))
        .route("/sync/pull", post(sync::pull))
        .route("/orgs/{org}/members/{user}/remove", post(orgs::remove_member))
        .layer(DefaultBodyLimit::max(SYNC_BODY_LIMIT));

    Router::new()
        .route("/server", get(account::server_info))
        .route("/auth/prelogin", post(account::prelogin))
        .route("/auth/register", post(account::register))
        .route("/auth/login", post(account::login))
        .route("/auth/logout", post(account::logout))
        .route("/auth/magic/start", post(admin::magic_start))
        .route("/auth/magic/finish", post(admin::magic_finish))
        .route("/setup/check", post(admin::setup_check))
        .route("/setup/account", post(admin::setup_account))
        .route("/admin/overview", get(admin::overview))
        .route("/admin/email", get(admin::get_email).put(admin::put_email).delete(admin::delete_email))
        .route("/admin/email/test", post(admin::test_email))
        .route("/auth/recover/start", post(account::recover_start))
        .route("/auth/recover/finish", post(account::recover_finish))
        .route("/account", get(account::get_account))
        .route("/account/name", put(profile::put_name))
        .route("/account/avatar", put(profile::put_avatar).delete(profile::delete_avatar))
        .route("/users/{id}/avatar", get(profile::get_avatar))
        .route("/account/email", post(profile::request_email_change))
        .route("/account/email/confirm", post(profile::confirm_email_change))
        .route("/account/sessions/revoke-all", post(profile::revoke_all_sessions))
        .route("/account/totp/begin", post(account::totp_begin))
        .route("/account/totp/confirm", post(account::totp_confirm))
        .route("/sync/state", get(sync::state))
        .route("/orgs", get(orgs::list).post(orgs::create))
        .route("/orgs/{org}/vaults", post(orgs::create_vault))
        .route("/orgs/{org}/members", get(orgs::members))
        .route("/orgs/{org}/members/{user}/role", put(orgs::set_role))
        .route("/orgs/{org}/members/{user}/confirm", post(orgs::confirm_member))
        .route("/orgs/{org}/invites", get(orgs::list_invites).post(orgs::invite))
        .route("/invites/accept", post(orgs::accept_invite))
        .route("/invites/{id}", delete(orgs::revoke_invite))
        .route("/orgs/{org}/audit", get(orgs::audit_log))
        .route("/orgs/{org}/billing", get(billing::view))
        .route("/orgs/{org}/billing/checkout", post(billing::checkout))
        .route("/orgs/{org}/billing/portal", post(billing::portal))
        .route("/orgs/{org}/policies", get(orgs::list_policies).post(orgs::create_policy))
        .route("/policies/{id}", put(orgs::update_policy).delete(orgs::delete_policy))
        .route("/orgs/{org}/ca", get(ssh::ca_public_key))
        .route("/orgs/{org}/ca.pub", get(ssh::ca_public_key_text))
        .route("/orgs/{org}/certificates", post(ssh::issue_certificate))
        .merge(sync_routes)
}

/// Landing page for `QUBIT_PUBLIC_URL/invite/<token>` links sent by email.
pub use orgs::invite_landing;

// ---------------------------------------------------------------------------------------------
// Users
// ---------------------------------------------------------------------------------------------

pub struct UserRow {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub kdf_salt: String,
    pub kdf: KdfParams,
    pub auth_hash: String,
    pub recovery_auth_hash: String,
    pub wrapped_user_key: String,
    pub recovery_wrapped_user_key: String,
    pub public_keys: PublicKeys,
    pub encrypted_private_keys: String,
    pub key_fingerprint: String,
    pub totp_secret: Option<String>,
    pub totp_pending: Option<String>,
    pub totp_last_step: i64,
    pub personal_vault_id: Uuid,
    pub is_admin: bool,
    /// The profile picture's `updated_at`, when there is one.
    pub avatar_version: Option<i64>,
}

const USER_COLS: &str = "id, email, name, kdf_salt, kdf_params, auth_hash, recovery_auth_hash, \
    wrapped_user_key, recovery_wrapped_user_key, public_keys, encrypted_private_keys, \
    key_fingerprint, totp_secret, totp_pending, totp_last_step, personal_vault_id, is_admin, \
    (SELECT a.updated_at FROM avatars a WHERE a.user_id = users.id) AS avatar_version";

/// Where a user's profile picture is served; the version makes each upload a new, cacheable URL.
pub fn avatar_url(user: Uuid, version: Option<i64>) -> Option<String> {
    version.map(|v| format!("/api/v1/users/{user}/avatar?v={v}"))
}

fn user_from_row(r: &sqlx::any::AnyRow) -> anyhow::Result<UserRow> {
    Ok(UserRow {
        id: get_uuid(r, "id")?,
        email: r.try_get("email")?,
        name: r.try_get("name")?,
        kdf_salt: r.try_get("kdf_salt")?,
        kdf: serde_json::from_str(&r.try_get::<String, _>("kdf_params")?)?,
        auth_hash: r.try_get("auth_hash")?,
        recovery_auth_hash: r.try_get("recovery_auth_hash")?,
        wrapped_user_key: r.try_get("wrapped_user_key")?,
        recovery_wrapped_user_key: r.try_get("recovery_wrapped_user_key")?,
        public_keys: serde_json::from_str(&r.try_get::<String, _>("public_keys")?)?,
        encrypted_private_keys: r.try_get("encrypted_private_keys")?,
        key_fingerprint: r.try_get("key_fingerprint")?,
        totp_secret: r.try_get("totp_secret")?,
        totp_pending: r.try_get("totp_pending")?,
        totp_last_step: r.try_get("totp_last_step")?,
        personal_vault_id: get_uuid(r, "personal_vault_id")?,
        is_admin: r.try_get::<i64, _>("is_admin")? != 0,
        avatar_version: r.try_get("avatar_version")?,
    })
}

pub async fn user_by_email(state: &AppState, email: &str) -> ApiResult<Option<UserRow>> {
    let sql = format!("SELECT {USER_COLS} FROM users WHERE email = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(email)
        .fetch_optional(&state.db.pool)
        .await?;
    Ok(row.as_ref().map(user_from_row).transpose()?)
}

pub async fn user_by_id(state: &AppState, id: Uuid) -> ApiResult<UserRow> {
    let sql = format!("SELECT {USER_COLS} FROM users WHERE id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id.to_string())
        .fetch_optional(&state.db.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("no such user"))?;
    Ok(user_from_row(&row)?)
}

pub fn bundle(u: &UserRow) -> AccountBundle {
    AccountBundle {
        user_id: u.id,
        email: u.email.clone(),
        name: u.name.clone(),
        kdf_salt: u.kdf_salt.clone(),
        kdf: u.kdf.clone(),
        wrapped_user_key: u.wrapped_user_key.clone(),
        recovery_wrapped_user_key: u.recovery_wrapped_user_key.clone(),
        encrypted_private_keys: u.encrypted_private_keys.clone(),
        public_keys: u.public_keys.clone(),
        totp_enabled: u.totp_secret.is_some(),
        personal_vault_id: u.personal_vault_id,
        is_admin: u.is_admin,
        avatar_url: avatar_url(u.id, u.avatar_version),
    }
}

pub async fn public_keys_of<'c, E>(e: E, user: Uuid) -> ApiResult<(String, PublicKeys)>
where
    E: sqlx::Executor<'c, Database = Any>,
{
    let row = sqlx::query("SELECT email, public_keys FROM users WHERE id = $1")
        .bind(user.to_string())
        .fetch_optional(e)
        .await?
        .ok_or_else(|| ApiError::not_found("no such user"))?;
    let pk: PublicKeys = serde_json::from_str(&row.try_get::<String, _>("public_keys")?)
        .map_err(anyhow::Error::from)?;
    Ok((row.try_get("email")?, pk))
}

// ---------------------------------------------------------------------------------------------
// Membership and vault access
// ---------------------------------------------------------------------------------------------

pub async fn membership<'c, E>(e: E, org: Uuid, user: Uuid) -> ApiResult<Option<(Role, MemberStatus)>>
where
    E: sqlx::Executor<'c, Database = Any>,
{
    let row = sqlx::query("SELECT role, status FROM org_members WHERE org_id = $1 AND user_id = $2")
        .bind(org.to_string())
        .bind(user.to_string())
        .fetch_optional(e)
        .await?;
    match row {
        None => Ok(None),
        Some(r) => Ok(Some((
            parse_role(&r.try_get::<String, _>("role")?)?,
            parse_status(&r.try_get::<String, _>("status")?)?,
        ))),
    }
}

/// Any membership (accepted or confirmed). Non-members get 404 so org ids do not leak.
pub async fn require_member(state: &AppState, org: Uuid, user: Uuid) -> ApiResult<(Role, MemberStatus)> {
    membership(&state.db.pool, org, user)
        .await?
        .ok_or_else(|| ApiError::not_found("organization not found"))
}

pub async fn require_confirmed(state: &AppState, org: Uuid, user: Uuid) -> ApiResult<Role> {
    match require_member(state, org, user).await? {
        (role, MemberStatus::Confirmed) => Ok(role),
        (_, MemberStatus::Accepted) => Err(ApiError::forbidden(
            "your membership is waiting for an admin to confirm it",
        )),
    }
}

/// Confirmed Owner or Admin.
pub async fn require_admin(state: &AppState, org: Uuid, user: Uuid) -> ApiResult<Role> {
    let role = require_confirmed(state, org, user).await?;
    if !role.can_manage_members() {
        return Err(ApiError::forbidden("only organization owners and admins can do this"));
    }
    Ok(role)
}

#[derive(Clone, Debug)]
pub struct AccessibleVault {
    pub id: Uuid,
    pub org_id: Option<Uuid>,
    pub name: String,
    pub key_generation: u32,
    pub role: Role,
}

/// The personal vault plus every vault of each org where `user` is a confirmed member.
pub async fn accessible_vaults<'c, E>(e: E, user: Uuid) -> ApiResult<Vec<AccessibleVault>>
where
    E: sqlx::Executor<'c, Database = Any>,
{
    let rows = sqlx::query(
        "SELECT v.id, v.org_id, v.name, v.key_generation, m.role FROM vaults v \
           JOIN org_members m ON m.org_id = v.org_id \
           WHERE m.user_id = $1 AND m.status = 'confirmed' \
         UNION ALL \
         SELECT v.id, v.org_id, v.name, v.key_generation, 'owner' AS role FROM vaults v \
           WHERE v.owner_user_id = $1",
    )
    .bind(user.to_string())
    .fetch_all(e)
    .await?;
    rows.iter()
        .map(|r| {
            let org: Option<String> = r.try_get("org_id")?;
            Ok(AccessibleVault {
                id: get_uuid(r, "id")?,
                org_id: org.as_deref().map(db::parse_uuid).transpose()?,
                name: r.try_get("name")?,
                key_generation: r.try_get::<i64, _>("key_generation")? as u32,
                role: parse_role(&r.try_get::<String, _>("role")?)?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Into::into)
}

/// Ids of confirmed members of `org`.
pub async fn confirmed_members<'c, E>(e: E, org: Uuid) -> ApiResult<BTreeSet<Uuid>>
where
    E: sqlx::Executor<'c, Database = Any>,
{
    let rows = sqlx::query("SELECT user_id FROM org_members WHERE org_id = $1 AND status = 'confirmed'")
        .bind(org.to_string())
        .fetch_all(e)
        .await?;
    rows.iter()
        .map(|r| get_uuid(r, "user_id"))
        .collect::<anyhow::Result<_>>()
        .map_err(Into::into)
}

/// (vault id, current key generation) of every vault of `org`.
pub async fn org_vaults<'c, E>(e: E, org: Uuid) -> ApiResult<Vec<(Uuid, u32)>>
where
    E: sqlx::Executor<'c, Database = Any>,
{
    let rows = sqlx::query("SELECT id, key_generation FROM vaults WHERE org_id = $1")
        .bind(org.to_string())
        .fetch_all(e)
        .await?;
    rows.iter()
        .map(|r| Ok((get_uuid(r, "id")?, r.try_get::<i64, _>("key_generation")? as u32)))
        .collect::<anyhow::Result<_>>()
        .map_err(Into::into)
}

// ---------------------------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------------------------

/// Base64 field with an exact or bounded decoded length.
pub fn b64_field(s: &str, field: &str, min: usize, max: usize) -> ApiResult<Vec<u8>> {
    let v = b64d(s).map_err(|_| ApiError::bad_request(format!("{field}: invalid base64")))?;
    if v.len() < min || v.len() > max {
        return Err(ApiError::bad_request(format!("{field}: wrong length")));
    }
    Ok(v)
}

pub fn validate_public_keys(pk: &PublicKeys) -> ApiResult<String> {
    crypto::key_fingerprint(pk).map_err(|e| ApiError::bad_request(format!("public_keys: {e}")))
}

/// Check that a grant is for `vault`/`recipient`/`generation`, was made by `granter`, and carries
/// a valid hybrid signature by the granter's published keys.
pub fn check_grant(
    g: &KeyGrant,
    vault: Uuid,
    recipient: Uuid,
    generation: u32,
    granter: Uuid,
    granter_pk: &PublicKeys,
) -> ApiResult<()> {
    if g.vault_id != vault || g.user_id != recipient || g.key_generation != generation || g.granted_by != granter {
        return Err(ApiError::bad_request("key grant does not match its vault, recipient, generation or granter"));
    }
    if g.wrapped_key.len() > 512 || g.kem_ct_mlkem768.len() > 4096 || g.kem_ct_x25519.len() > 128 {
        return Err(ApiError::bad_request("key grant is too large"));
    }
    crypto::verify_grant(g, granter_pk)
        .map_err(|_| ApiError::bad_request("key grant signature does not verify"))
}

pub fn clean_name(s: &str, field: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > 100 || s.chars().any(char::is_control) {
        return Err(ApiError::bad_request(format!("{field} must be 1-100 printable characters")));
    }
    Ok(s.to_string())
}

pub fn valid_email(email: &str) -> bool {
    let e = email.trim();
    e.len() <= 254
        && e.split_once('@').is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.starts_with('.'))
        && !e.chars().any(|c| c.is_whitespace() || c.is_control())
}

// ---------------------------------------------------------------------------------------------
// Audit
// ---------------------------------------------------------------------------------------------

pub async fn audit<'c, E>(
    e: E,
    org: Option<Uuid>,
    actor: Option<Uuid>,
    actor_email: &str,
    action: &str,
    target: &str,
    ip: Option<&str>,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'c, Database = Any>,
{
    tracing::info!(target: "audit", org = ?org, actor = actor_email, action, target, ip = ?ip);
    sqlx::query(
        "INSERT INTO audit_events (id, org_id, actor_user_id, actor_email, action, target, ip, at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(org.map(|o| o.to_string()))
    .bind(actor.map(|a| a.to_string()))
    .bind(actor_email.to_string())
    .bind(action.to_string())
    .bind(target.to_string())
    .bind(ip.map(str::to_string))
    .bind(now_ms())
    .execute(e)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_validation() {
        assert!(valid_email("a@b.co"));
        assert!(!valid_email("a@b"));
        assert!(!valid_email("@b.co"));
        assert!(!valid_email("a b@c.de"));
    }
}
