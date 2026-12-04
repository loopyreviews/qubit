//! Qubit vault client: the one API the app uses for accounts, organizations, vault items, sync,
//! and the org SSH certificate authority.
//!
//! CONTRACT: the public signatures of `QubitVault` are frozen; the app is written against them.
//! The implementation below is an IN-MEMORY STAND-IN (no crypto, no persistence, no server) so
//! the UI can be built in parallel. The backend workstream replaces the internals with the real
//! post-quantum hybrid end-to-end encryption, the encrypted local store, and the HTTP sync client.
//!
//! Threading: `QubitVault` is `Clone + Send + Sync`. Synchronous getters read cached decrypted
//! state and never block on the network. `async` methods must run on a tokio runtime (the app
//! uses `workspace::tokio_rt()`). Every state change bumps the `changes()` counter so the UI can
//! re-render.

pub mod proto;
#[cfg(feature = "crypto")]
pub mod crypto;

use anyhow::{Result, anyhow, bail};
use chrono::Utc;
use qubit_model::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use uuid::Uuid;

#[derive(Clone)]
pub struct QubitVault {
    inner: Arc<Mutex<Inner>>,
    changes: Arc<watch::Sender<u64>>,
}

struct Inner {
    #[allow(dead_code)]
    data_dir: PathBuf,
    account: Option<Account>,
    password: String,
    unlocked: bool,
    vaults: Vec<VaultInfo>,
    items: HashMap<ItemId, DecryptedItem>,
    orgs: Vec<Org>,
    members: HashMap<OrgId, Vec<Member>>,
    invites: Vec<Invite>,
    audit: Vec<AuditEvent>,
    policies: Vec<AccessPolicy>,
}

impl QubitVault {
    /// `~/Library/Application Support/Qubit` on macOS (`$XDG_DATA_HOME/qubit` elsewhere).
    pub fn default_data_dir() -> PathBuf {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Qubit")
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"))
                .join("qubit")
        }
    }

    /// Open (or prepare) the vault stored under `data_dir`. Never prompts; check `state()`.
    pub fn open(data_dir: PathBuf) -> Result<Self> {
        let (tx, _) = watch::channel(0u64);
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                data_dir,
                account: None,
                password: String::new(),
                unlocked: false,
                vaults: Vec::new(),
                items: HashMap::new(),
                orgs: Vec::new(),
                members: HashMap::new(),
                invites: Vec::new(),
                audit: Vec::new(),
                policies: Vec::new(),
            })),
            changes: Arc::new(tx),
        })
    }

    pub fn state(&self) -> VaultState {
        let g = self.inner.lock().unwrap();
        match (&g.account, g.unlocked) {
            (None, _) => VaultState::NoAccount,
            (Some(a), false) => VaultState::Locked {
                email: a.email.clone(),
                server_url: a.server_url.clone(),
            },
            (Some(a), true) => VaultState::Unlocked(a.clone()),
        }
    }

    /// Bumped on every change (unlock, lock, item saved, sync pulled something, org changes).
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn bump(&self) {
        self.changes.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn with_unlocked<T>(&self, f: impl FnOnce(&mut Inner) -> Result<T>) -> Result<T> {
        let mut g = self.inner.lock().unwrap();
        if !g.unlocked {
            bail!("vault is locked");
        }
        let out = f(&mut g);
        drop(g);
        self.bump();
        out
    }

    // -- Account lifecycle ---------------------------------------------------------------------

    /// Create an account that lives only on this machine (no server). Can be linked later.
    pub async fn create_local_account(
        &self,
        name: &str,
        email: &str,
        password: &str,
    ) -> Result<RecoveryKit> {
        self.create_account(None, name, email, password)
    }

    /// Register on a Qubit server (self-hosted or Qubit Cloud).
    pub async fn sign_up(
        &self,
        server_url: &str,
        name: &str,
        email: &str,
        password: &str,
    ) -> Result<RecoveryKit> {
        self.create_account(Some(server_url.to_string()), name, email, password)
    }

    fn create_account(
        &self,
        server_url: Option<String>,
        name: &str,
        email: &str,
        password: &str,
    ) -> Result<RecoveryKit> {
        if password.len() < 8 {
            bail!("master password must be at least 8 characters");
        }
        let mut g = self.inner.lock().unwrap();
        let user_id = Uuid::new_v4();
        g.account = Some(Account {
            user_id,
            email: email.to_string(),
            name: name.to_string(),
            server_url,
            key_fingerprint: "QBT-7F3A-19C2-E04B-8D51".into(),
            totp_enabled: false,
        });
        g.password = password.to_string();
        g.unlocked = true;
        g.vaults = vec![VaultInfo {
            id: Uuid::new_v4(),
            name: "Personal".into(),
            owner: VaultOwner::Personal,
            key_generation: 1,
            item_count: 0,
            my_role: Role::Owner,
        }];
        drop(g);
        self.bump();
        Ok(RecoveryKit {
            email: email.to_string(),
            recovery_key: "QBT1-STUB-STUB-STUB-STUB-STUB-STUB-STUB".into(),
        })
    }

    /// Sign in to an existing server account on a new device.
    pub async fn sign_in(
        &self,
        server_url: &str,
        email: &str,
        password: &str,
        _totp: Option<&str>,
    ) -> Result<()> {
        self.create_account(Some(server_url.to_string()), email, email, password)
            .map(|_| ())
    }

    pub async fn unlock(&self, password: &str) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        if g.account.is_none() {
            bail!("no account on this device");
        }
        if g.password != password {
            bail!("wrong master password");
        }
        g.unlocked = true;
        drop(g);
        self.bump();
        Ok(())
    }

    /// Reset the master password with the recovery key from the `RecoveryKit`.
    pub async fn recover(
        &self,
        _server_url: Option<&str>,
        _email: &str,
        _recovery_key: &str,
        _new_password: &str,
    ) -> Result<()> {
        bail!("recovery is not available in the in-memory stand-in")
    }

    /// Drop decrypted keys and items from memory.
    pub fn lock(&self) {
        let mut g = self.inner.lock().unwrap();
        g.unlocked = false;
        drop(g);
        self.bump();
    }

    /// Sign out and erase this device's copy of the account (server data is untouched).
    pub async fn sign_out(&self) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.account = None;
        g.unlocked = false;
        g.items.clear();
        g.vaults.clear();
        g.orgs.clear();
        drop(g);
        self.bump();
        Ok(())
    }

    /// Start TOTP two-factor enrolment. Returns `(otpauth_url, base32_secret)`.
    pub async fn begin_totp(&self) -> Result<(String, String)> {
        Ok((
            "otpauth://totp/Qubit:stub?secret=JBSWY3DPEHPK3PXP&issuer=Qubit".into(),
            "JBSWY3DPEHPK3PXP".into(),
        ))
    }

    pub async fn confirm_totp(&self, _code: &str) -> Result<()> {
        self.with_unlocked(|g| {
            if let Some(a) = g.account.as_mut() {
                a.totp_enabled = true;
            }
            Ok(())
        })
    }

    // -- Items -----------------------------------------------------------------------------------

    pub fn vaults(&self) -> Vec<VaultInfo> {
        let g = self.inner.lock().unwrap();
        if !g.unlocked {
            return Vec::new();
        }
        g.vaults
            .iter()
            .cloned()
            .map(|mut v| {
                v.item_count = g.items.values().filter(|i| i.vault_id == v.id).count() as u32;
                v
            })
            .collect()
    }

    /// Every decrypted, non-deleted item across all vaults the user can open.
    pub fn items(&self) -> Vec<DecryptedItem> {
        let g = self.inner.lock().unwrap();
        if !g.unlocked {
            return Vec::new();
        }
        g.items.values().cloned().collect()
    }

    pub fn item(&self, id: ItemId) -> Option<DecryptedItem> {
        let g = self.inner.lock().unwrap();
        if !g.unlocked {
            return None;
        }
        g.items.get(&id).cloned()
    }

    /// Create (`id: None`) or update an item. Saves locally first; syncs in the background.
    pub async fn save_item(
        &self,
        vault_id: VaultId,
        id: Option<ItemId>,
        item: VaultItem,
    ) -> Result<ItemId> {
        self.with_unlocked(|g| {
            if !g.vaults.iter().any(|v| v.id == vault_id) {
                bail!("unknown vault");
            }
            let id = id.unwrap_or_else(Uuid::new_v4);
            let revision = g.items.get(&id).map(|i| i.revision + 1).unwrap_or(1);
            g.items.insert(
                id,
                DecryptedItem {
                    id,
                    vault_id,
                    revision,
                    updated_at: Utc::now(),
                    item,
                },
            );
            Ok(id)
        })
    }

    pub async fn delete_item(&self, id: ItemId) -> Result<()> {
        self.with_unlocked(|g| {
            g.items.remove(&id);
            Ok(())
        })
    }

    /// Push local changes and pull remote ones. No-op for a local-only account.
    pub async fn sync(&self) -> Result<SyncReport> {
        Ok(SyncReport {
            at: Some(Utc::now()),
            ..Default::default()
        })
    }

    // -- Organizations ---------------------------------------------------------------------------

    pub async fn orgs(&self) -> Result<Vec<Org>> {
        let g = self.inner.lock().unwrap();
        Ok(g.orgs.clone())
    }

    /// Create an org (caller becomes Owner) with a default shared vault named "Shared".
    pub async fn create_org(&self, name: &str) -> Result<Org> {
        self.with_unlocked(|g| {
            let acct = g.account.clone().ok_or_else(|| anyhow!("no account"))?;
            let org = Org {
                id: Uuid::new_v4(),
                name: name.to_string(),
                my_role: Role::Owner,
                member_count: 1,
                created_at: Utc::now(),
            };
            g.orgs.push(org.clone());
            g.members.insert(
                org.id,
                vec![Member {
                    user_id: acct.user_id,
                    email: acct.email.clone(),
                    name: acct.name.clone(),
                    role: Role::Owner,
                    status: MemberStatus::Confirmed,
                    key_fingerprint: acct.key_fingerprint.clone(),
                    joined_at: Utc::now(),
                }],
            );
            g.vaults.push(VaultInfo {
                id: Uuid::new_v4(),
                name: "Shared".into(),
                owner: VaultOwner::Org(org.id),
                key_generation: 1,
                item_count: 0,
                my_role: Role::Owner,
            });
            Ok(org)
        })
    }

    pub async fn create_vault(&self, org_id: OrgId, name: &str) -> Result<VaultInfo> {
        self.with_unlocked(|g| {
            let v = VaultInfo {
                id: Uuid::new_v4(),
                name: name.to_string(),
                owner: VaultOwner::Org(org_id),
                key_generation: 1,
                item_count: 0,
                my_role: Role::Owner,
            };
            g.vaults.push(v.clone());
            Ok(v)
        })
    }

    pub async fn members(&self, org_id: OrgId) -> Result<Vec<Member>> {
        let g = self.inner.lock().unwrap();
        Ok(g.members.get(&org_id).cloned().unwrap_or_default())
    }

    pub async fn invite(&self, org_id: OrgId, email: &str, role: Role) -> Result<Invite> {
        self.with_unlocked(|g| {
            let org_name = g
                .orgs
                .iter()
                .find(|o| o.id == org_id)
                .map(|o| o.name.clone())
                .unwrap_or_default();
            let inv = Invite {
                id: Uuid::new_v4(),
                org_id,
                org_name,
                email: email.to_string(),
                role,
                token: format!("qbi_{}", Uuid::new_v4().simple()),
                expires_at: Utc::now() + chrono::Duration::days(7),
                accepted: false,
            };
            g.invites.push(inv.clone());
            Ok(inv)
        })
    }

    pub async fn pending_invites(&self, org_id: OrgId) -> Result<Vec<Invite>> {
        let g = self.inner.lock().unwrap();
        Ok(g.invites
            .iter()
            .filter(|i| i.org_id == org_id && !i.accepted)
            .cloned()
            .collect())
    }

    pub async fn revoke_invite(&self, invite_id: Uuid) -> Result<()> {
        self.with_unlocked(|g| {
            g.invites.retain(|i| i.id != invite_id);
            Ok(())
        })
    }

    pub async fn accept_invite(&self, _token: &str) -> Result<Org> {
        bail!("invites need a server")
    }

    /// Admin step after the member accepted: verify `expected_fingerprint` matches the member's
    /// published keys, then wrap the org vault keys to them.
    pub async fn confirm_member(
        &self,
        _org_id: OrgId,
        _user_id: UserId,
        _expected_fingerprint: &str,
    ) -> Result<()> {
        Ok(())
    }

    pub async fn set_role(&self, org_id: OrgId, user_id: UserId, role: Role) -> Result<()> {
        self.with_unlocked(|g| {
            if let Some(m) = g
                .members
                .get_mut(&org_id)
                .and_then(|ms| ms.iter_mut().find(|m| m.user_id == user_id))
            {
                m.role = role;
            }
            Ok(())
        })
    }

    /// Remove a member and rotate every org vault key they could read.
    pub async fn remove_member(&self, org_id: OrgId, user_id: UserId) -> Result<()> {
        self.with_unlocked(|g| {
            if let Some(ms) = g.members.get_mut(&org_id) {
                ms.retain(|m| m.user_id != user_id);
            }
            Ok(())
        })
    }

    pub async fn audit_log(&self, org_id: OrgId) -> Result<Vec<AuditEvent>> {
        let g = self.inner.lock().unwrap();
        Ok(g.audit
            .iter()
            .filter(|e| e.org_id == Some(org_id))
            .cloned()
            .collect())
    }

    // -- Org SSH certificate authority -----------------------------------------------------------

    pub async fn access_policies(&self, org_id: OrgId) -> Result<Vec<AccessPolicy>> {
        let g = self.inner.lock().unwrap();
        Ok(g.policies
            .iter()
            .filter(|p| p.org_id == org_id)
            .cloned()
            .collect())
    }

    /// Create (nil `id`) or update a policy. Owner/Admin only.
    pub async fn save_access_policy(&self, mut policy: AccessPolicy) -> Result<AccessPolicy> {
        self.with_unlocked(|g| {
            if policy.id.is_nil() {
                policy.id = Uuid::new_v4();
            }
            g.policies.retain(|p| p.id != policy.id);
            g.policies.push(policy.clone());
            Ok(policy)
        })
    }

    pub async fn delete_access_policy(&self, policy_id: Uuid) -> Result<()> {
        self.with_unlocked(|g| {
            g.policies.retain(|p| p.id != policy_id);
            Ok(())
        })
    }

    /// The org CA public key, as one `TrustedUserCAKeys` line for target hosts.
    pub async fn org_ca_public_key(&self, _org_id: OrgId) -> Result<String> {
        bail!("the SSH certificate authority needs a server")
    }

    /// Ask the server to sign `public_key` (an `authorized_keys` line) for `principal` on `host`.
    pub async fn request_certificate(
        &self,
        _org_id: OrgId,
        _public_key: &str,
        _principal: &str,
        _host: &str,
    ) -> Result<IssuedCertificate> {
        bail!("the SSH certificate authority needs a server")
    }
}
