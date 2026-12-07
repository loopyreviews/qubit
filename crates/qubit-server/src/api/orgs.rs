//! Organizations, vaults, members, invites, audit log and access policies.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Html;
use qubit_model::{AccessPolicy, AuditEvent, Invite, Member, MemberStatus, Org, Role, VaultInfo};
use qubit_vault::proto::{
    AcceptInviteRequest, AuditPage, ConfirmMemberRequest, CreateOrgRequest, CreateVaultRequest,
    IdResponse, InviteRequest, InviteResponse, MemberWithKeys, OkResponse as OkBody, PublicKeys,
    RemoveMemberRequest, SavePolicyRequest, SetRoleRequest, codes, normalize_email,
};
use serde::Deserialize;
use sqlx::Row as _;
use uuid::Uuid;

use super::account::insert_grant;
use super::sync::{list_orgs, vault_info};
use super::{
    AccessibleVault, audit, check_grant, clean_name, confirmed_members, membership,
    org_vaults, public_keys_of, require_admin, require_confirmed, require_member, valid_email,
};
use crate::auth::{AuthUser, hash_token, new_token};
use crate::db::{get_uuid, ms_to_dt, next_seq, now_ms, parse_role, parse_status, role_str, status_str};
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Metrics, Purpose};

async fn org_name(st: &AppState, org: Uuid) -> ApiResult<String> {
    let row = sqlx::query("SELECT name FROM orgs WHERE id = $1")
        .bind(org.to_string())
        .fetch_optional(&st.db.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("organization not found"))?;
    Ok(row.try_get("name")?)
}

async fn org_for(st: &AppState, org: Uuid, user: Uuid) -> ApiResult<Org> {
    list_orgs(st, user)
        .await?
        .into_iter()
        .find(|o| o.id == org)
        .ok_or_else(|| ApiError::not_found("organization not found"))
}

pub async fn list(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Vec<Org>>> {
    Ok(Json(list_orgs(&st, user.id).await?))
}

/// Create an org (caller = Owner) with its first shared vault and an SSH CA key.
pub async fn create(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateOrgRequest>,
) -> ApiResult<Json<Org>> {
    user.require_full()?;
    let name = clean_name(&req.name, "organization name")?;
    let vault_name = clean_name(&req.vault.name, "vault name")?;
    let (_, my_pk) = public_keys_of(&st.db.pool, user.id).await?;
    if req.vault.grants.len() != 1 {
        return Err(ApiError::bad_request("the first vault needs exactly one key grant (to you)"));
    }
    check_grant(&req.vault.grants[0], req.vault.id, user.id, 1, user.id, &my_pk)?;

    let (ca_sealed, ca_public) = crate::ca::generate(&st.keys, req.id, &name)?;
    let now = now_ms();
    let mut tx = st.db.begin_write().await?;
    sqlx::query(
        "INSERT INTO orgs (id, name, ca_private_key, ca_public_key, created_by, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(req.id.to_string())
    .bind(&name)
    .bind(ca_sealed)
    .bind(ca_public)
    .bind(user.id.to_string())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO org_members (org_id, user_id, role, status, joined_at) VALUES ($1, $2, 'owner', 'confirmed', $3)",
    )
    .bind(req.id.to_string())
    .bind(user.id.to_string())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO vaults (id, org_id, owner_user_id, name, key_generation, created_at) VALUES ($1, $2, NULL, $3, 1, $4)",
    )
    .bind(req.vault.id.to_string())
    .bind(req.id.to_string())
    .bind(&vault_name)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    insert_grant(&mut tx, &req.vault.grants[0]).await?;
    let ip = user.ip.as_deref();
    audit(&mut *tx, Some(req.id), Some(user.id), &user.email, "org.created", &name, ip).await?;
    audit(&mut *tx, Some(req.id), Some(user.id), &user.email, "vault.created", &vault_name, ip).await?;
    tx.commit().await?;
    Ok(Json(org_for(&st, req.id, user.id).await?))
}

pub async fn create_vault(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
    Json(req): Json<CreateVaultRequest>,
) -> ApiResult<Json<VaultInfo>> {
    user.require_full()?;
    let role = require_admin(&st, org, user.id).await?;
    let name = clean_name(&req.vault.name, "vault name")?;
    let (_, my_pk) = public_keys_of(&st.db.pool, user.id).await?;
    let mut tx = st.db.begin_write().await?;
    let members = confirmed_members(&mut *tx, org).await?;
    let recipients: BTreeSet<Uuid> = req.vault.grants.iter().map(|g| g.user_id).collect();
    if recipients != members || req.vault.grants.len() != members.len() {
        return Err(ApiError::conflict(
            "the vault key must be granted to exactly the confirmed members; refresh and retry",
        ));
    }
    for g in &req.vault.grants {
        check_grant(g, req.vault.id, g.user_id, 1, user.id, &my_pk)?;
    }
    sqlx::query(
        "INSERT INTO vaults (id, org_id, owner_user_id, name, key_generation, created_at) VALUES ($1, $2, NULL, $3, 1, $4)",
    )
    .bind(req.vault.id.to_string())
    .bind(org.to_string())
    .bind(&name)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    for g in &req.vault.grants {
        insert_grant(&mut tx, g).await?;
    }
    audit(&mut *tx, Some(org), Some(user.id), &user.email, "vault.created", &name, user.ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(vault_info(
        &AccessibleVault {
            id: req.vault.id,
            org_id: Some(org),
            name,
            key_generation: 1,
            role,
        },
        0,
    )))
}

pub async fn members(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
) -> ApiResult<Json<Vec<MemberWithKeys>>> {
    require_member(&st, org, user.id).await?;
    let rows = sqlx::query(
        "SELECT u.id, u.email, u.name, u.public_keys, u.key_fingerprint, m.role, m.status, m.joined_at, \
         av.updated_at AS avatar_version \
         FROM org_members m JOIN users u ON u.id = m.user_id LEFT JOIN avatars av ON av.user_id = u.id \
         WHERE m.org_id = $1 ORDER BY m.joined_at",
    )
    .bind(org.to_string())
    .fetch_all(&st.db.pool)
    .await?;
    let out = rows
        .iter()
        .map(|r| {
            let pk: PublicKeys = serde_json::from_str(&r.try_get::<String, _>("public_keys")?)?;
            Ok(MemberWithKeys {
                member: Member {
                    user_id: get_uuid(r, "id")?,
                    email: r.try_get("email")?,
                    name: r.try_get("name")?,
                    role: parse_role(&r.try_get::<String, _>("role")?)?,
                    status: parse_status(&r.try_get::<String, _>("status")?)?,
                    key_fingerprint: r.try_get("key_fingerprint")?,
                    joined_at: ms_to_dt(r.try_get("joined_at")?),
                    avatar_url: super::avatar_url(get_uuid(r, "id")?, r.try_get("avatar_version")?),
                },
                public_keys: pk,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(Json(out))
}

async fn owner_count(tx: &mut crate::db::Tx, org: Uuid) -> ApiResult<i64> {
    let r = sqlx::query("SELECT COUNT(*) AS n FROM org_members WHERE org_id = $1 AND role = 'owner'")
        .bind(org.to_string())
        .fetch_one(&mut **tx)
        .await?;
    Ok(r.try_get("n")?)
}

fn last_owner() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        codes::LAST_OWNER,
        "an organization needs at least one owner; promote someone else first",
    )
}

pub async fn set_role(
    State(st): State<AppState>,
    user: AuthUser,
    Path((org, target)): Path<(Uuid, Uuid)>,
    Json(req): Json<SetRoleRequest>,
) -> ApiResult<Json<OkBody>> {
    let my_role = require_admin(&st, org, user.id).await?;
    let mut tx = st.db.begin_write().await?;
    let (current, _) = membership(&mut *tx, org, target)
        .await?
        .ok_or_else(|| ApiError::not_found("member not found"))?;
    if (req.role == Role::Owner || current == Role::Owner) && my_role != Role::Owner {
        return Err(ApiError::forbidden("only owners can grant or change the owner role"));
    }
    if current == Role::Owner && req.role != Role::Owner && owner_count(&mut tx, org).await? <= 1 {
        return Err(last_owner());
    }
    sqlx::query("UPDATE org_members SET role = $1 WHERE org_id = $2 AND user_id = $3")
        .bind(role_str(req.role))
        .bind(org.to_string())
        .bind(target.to_string())
        .execute(&mut *tx)
        .await?;
    let (email, _) = public_keys_of(&mut *tx, target).await?;
    let t = format!("{email}: {} -> {}", current.label(), req.role.label());
    audit(&mut *tx, Some(org), Some(user.id), &user.email, "member.role_changed", &t, user.ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(OkBody { ok: true }))
}

/// Second step of joining: an admin, after comparing fingerprints, uploads grants of every org
/// vault key to the accepted member.
pub async fn confirm_member(
    State(st): State<AppState>,
    user: AuthUser,
    Path((org, target)): Path<(Uuid, Uuid)>,
    Json(req): Json<ConfirmMemberRequest>,
) -> ApiResult<Json<OkBody>> {
    user.require_full()?;
    require_admin(&st, org, user.id).await?;
    let (_, my_pk) = public_keys_of(&st.db.pool, user.id).await?;
    let mut tx = st.db.begin_write().await?;
    match membership(&mut *tx, org, target).await? {
        None => return Err(ApiError::not_found("member not found")),
        Some((_, MemberStatus::Confirmed)) => return Err(ApiError::conflict("member is already confirmed")),
        Some((_, MemberStatus::Accepted)) => {}
    }
    let vaults = org_vaults(&mut *tx, org).await?;
    let by_vault: BTreeMap<Uuid, &qubit_vault::proto::KeyGrant> =
        req.grants.iter().map(|g| (g.vault_id, g)).collect();
    if by_vault.len() != req.grants.len() || by_vault.len() != vaults.len() {
        return Err(ApiError::conflict("grants must cover every org vault exactly once; refresh and retry"));
    }
    for (vault, generation) in &vaults {
        let g = by_vault
            .get(vault)
            .ok_or_else(|| ApiError::conflict("missing grant for an org vault; refresh and retry"))?;
        if g.key_generation != *generation {
            return Err(ApiError::conflict("vault key generation changed; refresh and retry"));
        }
        check_grant(g, *vault, target, *generation, user.id, &my_pk)?;
    }
    for g in &req.grants {
        insert_grant(&mut tx, g).await?;
    }
    sqlx::query("UPDATE org_members SET status = $1 WHERE org_id = $2 AND user_id = $3")
        .bind(status_str(MemberStatus::Confirmed))
        .bind(org.to_string())
        .bind(target.to_string())
        .execute(&mut *tx)
        .await?;
    let (email, _) = public_keys_of(&mut *tx, target).await?;
    audit(&mut *tx, Some(org), Some(user.id), &user.email, "member.confirmed", &email, user.ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(OkBody { ok: true }))
}

/// Remove a member. When they were confirmed, the request must carry a key rotation of every org
/// vault (new generation, grants to the remaining members, all live items re-encrypted), which is
/// applied atomically with the removal.
pub async fn remove_member(
    State(st): State<AppState>,
    user: AuthUser,
    Path((org, target)): Path<(Uuid, Uuid)>,
    Json(req): Json<RemoveMemberRequest>,
) -> ApiResult<Json<OkBody>> {
    user.require_full()?;
    let my_role = require_admin(&st, org, user.id).await?;
    let (_, my_pk) = public_keys_of(&st.db.pool, user.id).await?;
    let mut tx = st.db.begin_write().await?;
    let (target_role, target_status) = membership(&mut *tx, org, target)
        .await?
        .ok_or_else(|| ApiError::not_found("member not found"))?;
    if target_role == Role::Owner {
        if my_role != Role::Owner {
            return Err(ApiError::forbidden("only owners can remove an owner"));
        }
        if owner_count(&mut tx, org).await? <= 1 {
            return Err(last_owner());
        }
    }
    let (target_email, _) = public_keys_of(&mut *tx, target).await?;
    let vaults = org_vaults(&mut *tx, org).await?;
    let mut remaining = confirmed_members(&mut *tx, org).await?;
    remaining.remove(&target);

    let rotate = target_status == MemberStatus::Confirmed;
    if !rotate && !req.rotations.is_empty() {
        return Err(ApiError::bad_request("no key rotation is needed for an unconfirmed member"));
    }
    if rotate {
        if req.rotations.len() != vaults.len() {
            return Err(ApiError::conflict("a key rotation for every org vault is required; refresh and retry"));
        }
        let rot: BTreeMap<Uuid, &qubit_vault::proto::VaultRotation> =
            req.rotations.iter().map(|r| (r.vault_id, r)).collect();
        let now = now_ms();
        let total_items: usize = req.rotations.iter().map(|r| r.items.len()).sum();
        let mut seq = if total_items > 0 { next_seq(&mut tx, total_items as u64).await? } else { 0 };
        for (vault, generation) in &vaults {
            let r = rot
                .get(vault)
                .ok_or_else(|| ApiError::conflict("missing rotation for an org vault; refresh and retry"))?;
            if r.new_generation != generation + 1 {
                return Err(ApiError::conflict("vault key generation changed; refresh and retry"));
            }
            let recipients: BTreeSet<Uuid> = r.grants.iter().map(|g| g.user_id).collect();
            if recipients != remaining || r.grants.len() != remaining.len() {
                return Err(ApiError::conflict("membership changed during rotation; refresh and retry"));
            }
            for g in &r.grants {
                check_grant(g, *vault, g.user_id, r.new_generation, user.id, &my_pk)?;
            }
            let live: BTreeSet<Uuid> = sqlx::query("SELECT id FROM items WHERE vault_id = $1 AND deleted = 0")
                .bind(vault.to_string())
                .fetch_all(&mut *tx)
                .await?
                .iter()
                .map(|row| get_uuid(row, "id"))
                .collect::<anyhow::Result<_>>()?;
            let sent: BTreeSet<Uuid> = r.items.iter().map(|i| i.id).collect();
            if live != sent || sent.len() != r.items.len() {
                return Err(ApiError::conflict(
                    "the vault changed while it was being re-encrypted; sync and retry",
                ));
            }
            for it in &r.items {
                if it.ciphertext.len() > 2 * 1024 * 1024 || it.ciphertext.is_empty() {
                    return Err(ApiError::bad_request("bad rotated ciphertext"));
                }
                sqlx::query(
                    "UPDATE items SET ciphertext = $1, key_generation = $2, revision = revision + 1, \
                     seq = $3, updated_at = $4, updated_by = $5 WHERE id = $6",
                )
                .bind(&it.ciphertext)
                .bind(i64::from(r.new_generation))
                .bind(seq as i64)
                .bind(now)
                .bind(user.id.to_string())
                .bind(it.id.to_string())
                .execute(&mut *tx)
                .await?;
                seq += 1;
            }
            for g in &r.grants {
                insert_grant(&mut tx, g).await?;
            }
            sqlx::query("UPDATE vaults SET key_generation = $1 WHERE id = $2")
                .bind(i64::from(r.new_generation))
                .bind(vault.to_string())
                .execute(&mut *tx)
                .await?;
            let t = format!("vault {vault} -> generation {}", r.new_generation);
            audit(&mut *tx, Some(org), Some(user.id), &user.email, "vault.key_rotated", &t, user.ip.as_deref()).await?;
            Metrics::inc(&st.metrics.key_rotations);
        }
    }
    for (vault, _) in &vaults {
        sqlx::query("DELETE FROM key_grants WHERE vault_id = $1 AND user_id = $2")
            .bind(vault.to_string())
            .bind(target.to_string())
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM org_members WHERE org_id = $1 AND user_id = $2")
        .bind(org.to_string())
        .bind(target.to_string())
        .execute(&mut *tx)
        .await?;
    audit(&mut *tx, Some(org), Some(user.id), &user.email, "member.removed", &target_email, user.ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(OkBody { ok: true }))
}

// ---------------------------------------------------------------------------------------------
// Invites
// ---------------------------------------------------------------------------------------------

fn invite_link(st: &AppState, token: &str) -> Option<String> {
    st.cfg.public_url.as_ref().map(|u| format!("{u}/invite/{token}"))
}

pub async fn invite(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
    Json(req): Json<InviteRequest>,
) -> ApiResult<Json<InviteResponse>> {
    let my_role = require_admin(&st, org, user.id).await?;
    let email = normalize_email(&req.email);
    if !valid_email(&email) {
        return Err(ApiError::bad_request("invalid email address"));
    }
    if req.role == Role::Owner && my_role != Role::Owner {
        return Err(ApiError::forbidden("only owners can invite owners"));
    }
    let existing = sqlx::query(
        "SELECT 1 AS x FROM org_members m JOIN users u ON u.id = m.user_id WHERE m.org_id = $1 AND u.email = $2",
    )
    .bind(org.to_string())
    .bind(&email)
    .fetch_optional(&st.db.pool)
    .await?;
    if existing.is_some() {
        return Err(ApiError::conflict("that person is already a member"));
    }
    crate::billing::require_room(st.billing.as_ref(), &st.db, org, true).await?;
    let name = org_name(&st, org).await?;
    let (token, token_hash) = new_token("qbi_");
    let id = Uuid::new_v4();
    let now = now_ms();
    let expires = now + st.cfg.invite_ttl.as_millis() as i64;
    let sealed = st.keys.seal(Purpose::Invite, token.as_bytes(), id.as_bytes());
    let mut tx = st.db.begin_write().await?;
    sqlx::query(
        "INSERT INTO invites (id, org_id, email, role, token_hash, token_sealed, created_by, created_at, expires_at, revoked) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 0)",
    )
    .bind(id.to_string())
    .bind(org.to_string())
    .bind(&email)
    .bind(role_str(req.role))
    .bind(token_hash)
    .bind(sealed)
    .bind(user.id.to_string())
    .bind(now)
    .bind(expires)
    .execute(&mut *tx)
    .await?;
    let t = format!("{email} as {}", req.role.label());
    audit(&mut *tx, Some(org), Some(user.id), &user.email, "member.invited", &t, user.ip.as_deref()).await?;
    tx.commit().await?;

    let link = invite_link(&st, &token);
    let mut emailed = false;
    if let Some(mailer) = st.mailer() {
        match mailer.send_invite(&email, &name, &user.email, &token, link.as_deref()).await {
            Ok(()) => emailed = true,
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "invite email failed; share the token manually"),
        }
    }
    Ok(Json(InviteResponse {
        invite: Invite {
            id,
            org_id: org,
            org_name: name,
            email,
            role: req.role,
            token,
            expires_at: ms_to_dt(expires),
            accepted: false,
        },
        link,
        emailed,
    }))
}

pub async fn list_invites(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
) -> ApiResult<Json<Vec<Invite>>> {
    require_admin(&st, org, user.id).await?;
    let name = org_name(&st, org).await?;
    let rows = sqlx::query(
        "SELECT id, email, role, token_sealed, expires_at FROM invites \
         WHERE org_id = $1 AND revoked = 0 AND accepted_by IS NULL AND expires_at > $2 ORDER BY created_at",
    )
    .bind(org.to_string())
    .bind(now_ms())
    .fetch_all(&st.db.pool)
    .await?;
    let mut out = Vec::new();
    for r in &rows {
        let id = get_uuid(r, "id")?;
        let token = st
            .keys
            .open(Purpose::Invite, &r.try_get::<String, _>("token_sealed")?, id.as_bytes())
            .map(|(t, _)| String::from_utf8_lossy(&t).into_owned())
            .unwrap_or_default();
        out.push(Invite {
            id,
            org_id: org,
            org_name: name.clone(),
            email: r.try_get("email")?,
            role: parse_role(&r.try_get::<String, _>("role")?)?,
            token,
            expires_at: ms_to_dt(r.try_get("expires_at")?),
            accepted: false,
        });
    }
    Ok(Json(out))
}

pub async fn revoke_invite(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<OkBody>> {
    let row = sqlx::query("SELECT org_id, email FROM invites WHERE id = $1")
        .bind(id.to_string())
        .fetch_optional(&st.db.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("invite not found"))?;
    let org = get_uuid(&row, "org_id")?;
    require_admin(&st, org, user.id).await?;
    let email: String = row.try_get("email")?;
    sqlx::query("UPDATE invites SET revoked = 1 WHERE id = $1")
        .bind(id.to_string())
        .execute(&st.db.pool)
        .await?;
    audit(&st.db.pool, Some(org), Some(user.id), &user.email, "invite.revoked", &email, user.ip.as_deref()).await?;
    Ok(Json(OkBody { ok: true }))
}

pub async fn accept_invite(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<AcceptInviteRequest>,
) -> ApiResult<Json<Org>> {
    let h = hash_token(req.token.trim());
    let mut tx = st.db.begin_write().await?;
    let row = sqlx::query(
        "SELECT id, org_id, email, role, expires_at, revoked, accepted_by FROM invites WHERE token_hash = $1",
    )
    .bind(&h)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("invite not found; check the code"))?;
    let invite_id = get_uuid(&row, "id")?;
    let org = get_uuid(&row, "org_id")?;
    if row.try_get::<i64, _>("revoked")? != 0 {
        return Err(ApiError::forbidden("this invite was revoked"));
    }
    if row.try_get::<Option<String>, _>("accepted_by")?.is_some() {
        return Err(ApiError::conflict("this invite was already used"));
    }
    if row.try_get::<i64, _>("expires_at")? < now_ms() {
        return Err(ApiError::forbidden("this invite has expired; ask for a new one"));
    }
    let invited: String = row.try_get("email")?;
    if normalize_email(&invited) != normalize_email(&user.email) {
        return Err(ApiError::forbidden(format!(
            "this invite was sent to {invited}; sign in with that account to accept it"
        )));
    }
    if membership(&mut *tx, org, user.id).await?.is_some() {
        return Err(ApiError::conflict("you are already a member of this organization"));
    }
    // An invite sent while the org was on Business can't add a member after it lapsed.
    crate::billing::require_room(st.billing.as_ref(), &st.db, org, false).await?;
    let role = parse_role(&row.try_get::<String, _>("role")?)?;
    let now = now_ms();
    sqlx::query(
        "INSERT INTO org_members (org_id, user_id, role, status, joined_at) VALUES ($1, $2, $3, 'accepted', $4)",
    )
    .bind(org.to_string())
    .bind(user.id.to_string())
    .bind(role_str(role))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE invites SET accepted_by = $1, accepted_at = $2 WHERE id = $3")
        .bind(user.id.to_string())
        .bind(now)
        .bind(invite_id.to_string())
        .execute(&mut *tx)
        .await?;
    audit(&mut *tx, Some(org), Some(user.id), &user.email, "member.accepted", &user.email, user.ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(org_for(&st, org, user.id).await?))
}

/// `GET /invite/<token>`: a tiny page for people who clicked the emailed link.
pub async fn invite_landing(State(st): State<AppState>, Path(token): Path<String>) -> Html<String> {
    let token: String = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(100)
        .collect();
    let server = st.cfg.public_url.clone().unwrap_or_default();
    let deep = format!("qubit://invite/{token}?server={server}");
    Html(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>Qubit invite</title><style>body{{font:16px system-ui;max-width:36rem;margin:4rem auto;padding:0 1rem}}\
         code{{background:#8882;padding:.2rem .4rem;border-radius:4px;word-break:break-all}}</style></head><body>\
         <h1>You're invited to a Qubit organization</h1>\
         <p><a href=\"{deep}\">Open in Qubit</a></p>\
         <p>Or in Qubit choose <b>Organizations &rarr; Accept invite</b> and paste:</p><p><code>{token}</code></p>\
         <p>Server: <code>{server}</code></p></body></html>"
    ))
}

// ---------------------------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct AuditQuery {
    limit: Option<u32>,
}

pub async fn audit_log(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<AuditPage>> {
    require_admin(&st, org, user.id).await?;
    let limit = q.limit.unwrap_or(200).clamp(1, 1000) as i64;
    let rows = sqlx::query(
        "SELECT id, org_id, actor_email, action, target, ip, at FROM audit_events \
         WHERE org_id = $1 ORDER BY at DESC LIMIT $2",
    )
    .bind(org.to_string())
    .bind(limit)
    .fetch_all(&st.db.pool)
    .await?;
    let events = rows
        .iter()
        .map(|r| {
            Ok(AuditEvent {
                id: get_uuid(r, "id")?,
                org_id: Some(org),
                actor_email: r.try_get("actor_email")?,
                action: r.try_get("action")?,
                target: r.try_get("target")?,
                ip: r.try_get("ip")?,
                at: ms_to_dt(r.try_get("at")?),
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(Json(AuditPage { events }))
}

// ---------------------------------------------------------------------------------------------
// Access policies
// ---------------------------------------------------------------------------------------------

/// Longest certificate lifetime a policy may allow (7 days).
pub const MAX_POLICY_TTL: u32 = 7 * 24 * 3600;

pub fn valid_principal(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 32
        && p.chars().enumerate().all(|(i, c)| {
            c.is_ascii_alphanumeric() || c == '_' || (i > 0 && (c == '.' || c == '-'))
        })
}

fn validate_policy(p: &AccessPolicy) -> ApiResult<AccessPolicy> {
    let mut p = p.clone();
    p.name = clean_name(&p.name, "policy name")?;
    if p.roles.is_empty() {
        return Err(ApiError::bad_request("a policy needs at least one role"));
    }
    p.roles.sort();
    p.roles.dedup();
    p.principals = p.principals.iter().map(|s| s.trim().to_string()).collect();
    if p.principals.is_empty() || !p.principals.iter().all(|s| valid_principal(s)) {
        return Err(ApiError::bad_request(
            "principals must be Unix login names (letters, digits, _ . -)",
        ));
    }
    p.host_patterns = p
        .host_patterns
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if p.host_patterns.iter().any(|h| h.len() > 253 || h.chars().any(|c| c.is_whitespace() || c == ',')) {
        return Err(ApiError::bad_request("invalid host pattern"));
    }
    if p.max_ttl_secs < 60 || p.max_ttl_secs > MAX_POLICY_TTL {
        return Err(ApiError::bad_request(format!(
            "max TTL must be between 60 seconds and {MAX_POLICY_TTL} seconds"
        )));
    }
    Ok(p)
}

fn policy_from_row(r: &sqlx::any::AnyRow) -> anyhow::Result<AccessPolicy> {
    Ok(AccessPolicy {
        id: get_uuid(r, "id")?,
        org_id: get_uuid(r, "org_id")?,
        name: r.try_get("name")?,
        roles: serde_json::from_str(&r.try_get::<String, _>("roles")?)?,
        principals: serde_json::from_str(&r.try_get::<String, _>("principals")?)?,
        host_patterns: serde_json::from_str(&r.try_get::<String, _>("host_patterns")?)?,
        max_ttl_secs: r.try_get::<i64, _>("max_ttl_secs")? as u32,
    })
}

pub async fn policies_of(st: &AppState, org: Uuid) -> ApiResult<Vec<AccessPolicy>> {
    let rows = sqlx::query(
        "SELECT id, org_id, name, roles, principals, host_patterns, max_ttl_secs FROM access_policies \
         WHERE org_id = $1 ORDER BY created_at",
    )
    .bind(org.to_string())
    .fetch_all(&st.db.pool)
    .await?;
    rows.iter()
        .map(policy_from_row)
        .collect::<anyhow::Result<_>>()
        .map_err(Into::into)
}

pub async fn list_policies(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
) -> ApiResult<Json<Vec<AccessPolicy>>> {
    require_confirmed(&st, org, user.id).await?;
    Ok(Json(policies_of(&st, org).await?))
}

async fn save_policy(st: &AppState, user: &AuthUser, org: Uuid, p: AccessPolicy, create: bool) -> ApiResult<AccessPolicy> {
    require_admin(st, org, user.id).await?;
    let mut p = validate_policy(&p)?;
    p.org_id = org;
    let roles = serde_json::to_string(&p.roles).map_err(anyhow::Error::from)?;
    let principals = serde_json::to_string(&p.principals).map_err(anyhow::Error::from)?;
    let hosts = serde_json::to_string(&p.host_patterns).map_err(anyhow::Error::from)?;
    if create {
        p.id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO access_policies (id, org_id, name, roles, principals, host_patterns, max_ttl_secs, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(p.id.to_string())
        .bind(org.to_string())
        .bind(&p.name)
        .bind(roles)
        .bind(principals)
        .bind(hosts)
        .bind(i64::from(p.max_ttl_secs))
        .bind(now_ms())
        .execute(&st.db.pool)
        .await?;
    } else {
        let n = sqlx::query(
            "UPDATE access_policies SET name = $1, roles = $2, principals = $3, host_patterns = $4, max_ttl_secs = $5 \
             WHERE id = $6 AND org_id = $7",
        )
        .bind(&p.name)
        .bind(roles)
        .bind(principals)
        .bind(hosts)
        .bind(i64::from(p.max_ttl_secs))
        .bind(p.id.to_string())
        .bind(org.to_string())
        .execute(&st.db.pool)
        .await?
        .rows_affected();
        if n == 0 {
            return Err(ApiError::not_found("policy not found"));
        }
    }
    let t = format!(
        "{}: roles {:?}, principals {:?}, hosts {:?}, max ttl {}s",
        p.name, p.roles, p.principals, p.host_patterns, p.max_ttl_secs
    );
    audit(&st.db.pool, Some(org), Some(user.id), &user.email, "policy.saved", &t, user.ip.as_deref()).await?;
    Ok(p)
}

pub async fn create_policy(
    State(st): State<AppState>,
    user: AuthUser,
    Path(org): Path<Uuid>,
    Json(req): Json<SavePolicyRequest>,
) -> ApiResult<Json<AccessPolicy>> {
    user.require_full()?;
    Ok(Json(save_policy(&st, &user, org, req.policy, true).await?))
}

async fn policy_org(st: &AppState, id: Uuid) -> ApiResult<Uuid> {
    let row = sqlx::query("SELECT org_id FROM access_policies WHERE id = $1")
        .bind(id.to_string())
        .fetch_optional(&st.db.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("policy not found"))?;
    Ok(get_uuid(&row, "org_id")?)
}

pub async fn update_policy(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SavePolicyRequest>,
) -> ApiResult<Json<AccessPolicy>> {
    user.require_full()?;
    let org = policy_org(&st, id).await?;
    let mut p = req.policy;
    p.id = id;
    Ok(Json(save_policy(&st, &user, org, p, false).await?))
}

pub async fn delete_policy(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<IdResponse>> {
    user.require_full()?;
    let org = policy_org(&st, id).await?;
    require_admin(&st, org, user.id).await?;
    sqlx::query("DELETE FROM access_policies WHERE id = $1")
        .bind(id.to_string())
        .execute(&st.db.pool)
        .await?;
    audit(&st.db.pool, Some(org), Some(user.id), &user.email, "policy.deleted", &id.to_string(), user.ip.as_deref()).await?;
    Ok(Json(IdResponse { id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn principal_rules() {
        assert!(valid_principal("deploy"));
        assert!(valid_principal("ec2-user"));
        assert!(!valid_principal("-rf"));
        assert!(!valid_principal("a,b"));
        assert!(!valid_principal(""));
        assert!(!valid_principal("root user"));
    }
}
