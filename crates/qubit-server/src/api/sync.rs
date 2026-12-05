//! Account state, incremental pull and optimistic-concurrency push of item envelopes.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::Json;
use axum::extract::State;
use qubit_model::{ItemEnvelope, ItemKind, Org, VaultInfo, VaultOwner};
use qubit_vault::proto::{
    AccountSummary, KeyGrant, PullRequest, PullResponse, PulledItem, PushConflict, PushRequest,
    PushResponse, SyncState, UserKeys, b64d,
};
use sqlx::Row as _;
use uuid::Uuid;

use super::{AccessibleVault, accessible_vaults, audit, public_keys_of, user_by_id};
use crate::auth::AuthUser;
use crate::db::{get_uuid, ms_to_dt, next_seq, now_ms, parse_role};
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Metrics};

/// Max size of one item ciphertext (base64).
const MAX_ITEM_CIPHERTEXT: usize = 2 * 1024 * 1024;

pub async fn list_orgs(st: &AppState, user: Uuid) -> ApiResult<Vec<Org>> {
    let rows = sqlx::query(
        "SELECT o.id, o.name, o.created_at, m.role, \
           (SELECT COUNT(*) FROM org_members mm WHERE mm.org_id = o.id) AS member_count \
         FROM orgs o JOIN org_members m ON m.org_id = o.id \
         WHERE m.user_id = $1 ORDER BY o.created_at",
    )
    .bind(user.to_string())
    .fetch_all(&st.db.pool)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(Org {
                id: get_uuid(r, "id")?,
                name: r.try_get("name")?,
                my_role: parse_role(&r.try_get::<String, _>("role")?)?,
                member_count: r.try_get::<i64, _>("member_count")? as u32,
                created_at: ms_to_dt(r.try_get("created_at")?),
            })
        })
        .collect::<anyhow::Result<_>>()
        .map_err(Into::into)
}

pub fn vault_info(v: &AccessibleVault, item_count: u32) -> VaultInfo {
    VaultInfo {
        id: v.id,
        name: v.name.clone(),
        owner: match v.org_id {
            Some(o) => VaultOwner::Org(o),
            None => VaultOwner::Personal,
        },
        key_generation: v.key_generation,
        item_count,
        my_role: v.role,
    }
}

pub async fn item_count(st: &AppState, vault: Uuid) -> ApiResult<u32> {
    let row = sqlx::query("SELECT COUNT(*) AS n FROM items WHERE vault_id = $1 AND deleted = 0")
        .bind(vault.to_string())
        .fetch_one(&st.db.pool)
        .await?;
    Ok(row.try_get::<i64, _>("n")? as u32)
}

pub async fn state(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<SyncState>> {
    let me = user_by_id(&st, user.id).await?;
    let orgs = list_orgs(&st, user.id).await?;
    let vaults = accessible_vaults(&st.db.pool, user.id).await?;
    let mut infos = Vec::with_capacity(vaults.len());
    for v in &vaults {
        infos.push(vault_info(v, item_count(&st, v.id).await?));
    }
    let ids: BTreeSet<Uuid> = vaults.iter().map(|v| v.id).collect();
    let rows = sqlx::query("SELECT vault_id, grant_json FROM key_grants WHERE user_id = $1")
        .bind(user.id.to_string())
        .fetch_all(&st.db.pool)
        .await?;
    let mut grants = Vec::new();
    for r in &rows {
        if ids.contains(&get_uuid(r, "vault_id")?) {
            let g: KeyGrant = serde_json::from_str(&r.try_get::<String, _>("grant_json")?)
                .map_err(anyhow::Error::from)?;
            grants.push(g);
        }
    }
    let granters: BTreeSet<Uuid> = grants.iter().map(|g| g.granted_by).collect();
    let mut users = Vec::new();
    for id in granters {
        let (email, public_keys) = public_keys_of(&st.db.pool, id).await?;
        users.push(UserKeys {
            user_id: id,
            email,
            public_keys,
        });
    }
    Ok(Json(SyncState {
        account: AccountSummary {
            user_id: me.id,
            email: me.email,
            name: me.name,
            totp_enabled: me.totp_secret.is_some(),
        },
        orgs,
        vaults: infos,
        grants,
        users,
    }))
}

fn envelope_from_row(r: &sqlx::any::AnyRow) -> anyhow::Result<(u64, ItemEnvelope)> {
    let kind: String = r.try_get("kind")?;
    Ok((
        r.try_get::<i64, _>("seq")? as u64,
        ItemEnvelope {
            id: get_uuid(r, "id")?,
            vault_id: get_uuid(r, "vault_id")?,
            kind: ItemKind::parse(&kind).ok_or_else(|| anyhow::anyhow!("bad kind {kind}"))?,
            revision: r.try_get::<i64, _>("revision")? as u64,
            key_generation: r.try_get::<i64, _>("key_generation")? as u32,
            ciphertext: r.try_get("ciphertext")?,
            deleted: r.try_get::<i64, _>("deleted")? != 0,
            updated_at: ms_to_dt(r.try_get("updated_at")?),
            updated_by: get_uuid(r, "updated_by")?,
        },
    ))
}

const ITEM_COLS: &str =
    "id, vault_id, kind, revision, key_generation, ciphertext, deleted, updated_at, updated_by, seq";

pub async fn pull(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<PullRequest>,
) -> ApiResult<Json<PullResponse>> {
    user.require_full()?;
    let limit = req.limit.unwrap_or(500).clamp(1, 2000) as i64;
    let vaults = accessible_vaults(&st.db.pool, user.id).await?;
    if vaults.is_empty() {
        return Ok(Json(PullResponse {
            items: vec![],
            has_more: false,
        }));
    }
    // (vault_id = $1 AND seq > $2) OR (vault_id = $3 AND seq > $4) ... ORDER BY seq.
    let mut clauses = Vec::new();
    for i in 0..vaults.len() {
        clauses.push(format!("(vault_id = ${} AND seq > ${})", i * 2 + 1, i * 2 + 2));
    }
    let sql = format!(
        "SELECT {ITEM_COLS} FROM items WHERE {} ORDER BY seq LIMIT ${}",
        clauses.join(" OR "),
        vaults.len() * 2 + 1
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for v in &vaults {
        q = q
            .bind(v.id.to_string())
            .bind(req.cursors.get(&v.id).copied().unwrap_or(0) as i64);
    }
    let rows = q.bind(limit + 1).fetch_all(&st.db.pool).await?;
    let has_more = rows.len() as i64 > limit;
    let items = rows
        .iter()
        .take(limit as usize)
        .map(|r| envelope_from_row(r).map(|(seq, envelope)| PulledItem { seq, envelope }))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(Json(PullResponse { items, has_more }))
}

pub async fn push(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<PushRequest>,
) -> ApiResult<Json<PushResponse>> {
    user.require_full()?;
    if req.changes.len() > 5000 {
        return Err(ApiError::bad_request("too many changes in one push (max 5000)"));
    }
    let mut tx = st.db.begin_write().await?;
    let vaults: HashMap<Uuid, AccessibleVault> = accessible_vaults(&mut *tx, user.id)
        .await?
        .into_iter()
        .map(|v| (v.id, v))
        .collect();
    let mut out = PushResponse::default();
    let mut per_vault: BTreeMap<Uuid, (u32, u32)> = BTreeMap::new();
    let mut accepted = Vec::new();
    let mut seen = BTreeSet::new();

    for ch in &req.changes {
        if !seen.insert(ch.id) {
            return Err(ApiError::bad_request("duplicate item id in one push"));
        }
        let conflict = |reason: &str, current: Option<ItemEnvelope>| PushConflict {
            id: ch.id,
            reason: reason.into(),
            current,
        };
        let Some(vault) = vaults.get(&ch.vault_id) else {
            out.conflicts.push(conflict("unknown_vault", None));
            continue;
        };
        if !vault.role.can_write() {
            out.conflicts.push(conflict("forbidden", None));
            continue;
        }
        if ch.deleted {
            if !ch.ciphertext.is_empty() {
                return Err(ApiError::bad_request("a deletion carries no ciphertext"));
            }
        } else if ch.ciphertext.len() > MAX_ITEM_CIPHERTEXT || b64d(&ch.ciphertext).map(|c| c.len() < 40).unwrap_or(true) {
            return Err(ApiError::bad_request("item ciphertext is missing, malformed or too large"));
        }
        let sql = format!("SELECT {ITEM_COLS} FROM items WHERE id = $1");
        let current = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(ch.id.to_string())
            .fetch_optional(&mut *tx)
            .await?
            .as_ref()
            .map(envelope_from_row)
            .transpose()?
            .map(|(_, e)| e);
        let current_rev = match &current {
            Some(cur) if cur.vault_id != ch.vault_id => {
                // Items never move between vaults (the AAD binds the vault id).
                out.conflicts.push(conflict("forbidden", None));
                continue;
            }
            Some(cur) => cur.revision,
            None => 0,
        };
        if ch.base_revision != current_rev {
            let visible = current.filter(|c| vaults.contains_key(&c.vault_id));
            out.conflicts.push(conflict("stale_revision", visible));
            continue;
        }
        if !ch.deleted && ch.key_generation != vault.key_generation {
            out.conflicts.push(conflict("stale_key_generation", current));
            continue;
        }
        accepted.push((ch, current_rev + 1, vault.key_generation));
    }

    if !accepted.is_empty() {
        let first = next_seq(&mut tx, accepted.len() as u64).await?;
        let now = now_ms();
        for (i, (ch, revision, generation)) in accepted.iter().enumerate() {
            let seq = first + i as u64;
            let key_generation = if ch.deleted { *generation } else { ch.key_generation };
            sqlx::query(
                "INSERT INTO items (id, vault_id, kind, revision, key_generation, ciphertext, deleted, updated_at, updated_by, seq) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
                 ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, revision = excluded.revision, \
                   key_generation = excluded.key_generation, ciphertext = excluded.ciphertext, \
                   deleted = excluded.deleted, updated_at = excluded.updated_at, \
                   updated_by = excluded.updated_by, seq = excluded.seq",
            )
            .bind(ch.id.to_string())
            .bind(ch.vault_id.to_string())
            .bind(ch.kind.as_str())
            .bind(*revision as i64)
            .bind(i64::from(key_generation))
            .bind(&ch.ciphertext)
            .bind(i64::from(ch.deleted))
            .bind(now)
            .bind(user.id.to_string())
            .bind(seq as i64)
            .execute(&mut *tx)
            .await?;
            let e = per_vault.entry(ch.vault_id).or_default();
            if ch.deleted {
                e.1 += 1;
            } else {
                e.0 += 1;
            }
            out.accepted.push(PulledItem {
                seq,
                envelope: ItemEnvelope {
                    id: ch.id,
                    vault_id: ch.vault_id,
                    kind: ch.kind,
                    revision: *revision,
                    key_generation,
                    ciphertext: ch.ciphertext.clone(),
                    deleted: ch.deleted,
                    updated_at: ms_to_dt(now),
                    updated_by: user.id,
                },
            });
        }
        // Org vault writes are audited (one event per vault and action, not per item).
        for (vault_id, (updated, deleted)) in &per_vault {
            let v = &vaults[vault_id];
            if let Some(org) = v.org_id {
                for (n, action) in [(*updated, "item.updated"), (*deleted, "item.deleted")] {
                    if n > 0 {
                        let target = format!("vault {} ({}): {n} item(s)", v.name, v.id);
                        audit(&mut *tx, Some(org), Some(user.id), &user.email, action, &target, user.ip.as_deref()).await?;
                    }
                }
            }
        }
    }
    tx.commit().await?;
    Metrics::add(&st.metrics.items_pushed, out.accepted.len() as u64);
    Metrics::add(&st.metrics.push_conflicts, out.conflicts.len() as u64);
    Ok(Json(out))
}
