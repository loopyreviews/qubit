//! The `QubitVault` facade: accounts, the encrypted local store, items, sync, orgs and the org
//! SSH certificate authority.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, anyhow, bail};
use chrono::Utc;
use qubit_model::*;
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroizing;

mod avatar;

use crate::api::{self, Client, is_unauthorized, normalize_server_url};
use crate::crypto::{self, AccountKeys, RecoveryKey, SymKey};
use crate::proto::*;
use crate::store::{self, Body, Header, LocalItem, Pending};

/// How often the app should call [`QubitVault::sync`] while unlocked and online.
pub const RECOMMENDED_SYNC_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

use crate::registration::{self, MIN_PASSWORD_LEN, PERSONAL_VAULT_NAME};

#[derive(Clone)]
pub struct QubitVault {
    inner: Arc<Mutex<Inner>>,
    changes: Arc<watch::Sender<u64>>,
    /// Serializes sync and multi-step org operations (key rotation).
    op_lock: Arc<tokio::sync::Mutex<()>>,
    http: reqwest::Client,
}

struct Inner {
    data_dir: PathBuf,
    header: Option<Header>,
    session: Option<Session>,
    kdf_for_new_accounts: KdfParams,
}

/// Keys and decrypted data held only while unlocked. Secrets are wiped on drop.
struct Session {
    user_key: SymKey,
    keys: AccountKeys,
    /// Kept to transparently renew an expired server session (no TOTP prompt possible then).
    auth_key: Option<SymKey>,
    body: Body,
}

/// (vault, current key generation, live items) of an org vault, for key rotation.
type VaultSnapshot = (VaultId, u32, Vec<(ItemId, VaultItem)>);

/// Everything a brand-new account needs, before it is stored or registered.
struct NewAccount {
    header: Header,
    session: Session,
    recovery: RecoveryKey,
    master: crypto::MasterKeys,
    /// The `POST /auth/register` body (unused for local accounts).
    request: RegisterRequest,
}

impl QubitVault {
    /// `~/Library/Application Support/Qubit` on macOS, `%APPDATA%\Qubit` on Windows
    /// (`$XDG_DATA_HOME/qubit` elsewhere), or `$QUBIT_DATA_DIR` when set (a throwaway vault for
    /// tests and scripted runs). `qubit_agent::proto::default_data_dir` must answer the same.
    pub fn default_data_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("QUBIT_DATA_DIR").filter(|d| !d.is_empty()) {
            return PathBuf::from(dir);
        }
        let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::env::var_os(home_var).map(PathBuf::from).unwrap_or_default();
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Qubit")
        } else if cfg!(windows) {
            std::env::var_os("APPDATA")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                .join("Qubit")
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"))
                .join("qubit")
        }
    }

    /// Open (or prepare) the vault stored under `data_dir`. Never prompts; check `state()`.
    pub fn open(data_dir: PathBuf) -> Result<Self> {
        let header = store::load(&data_dir)?.map(|(h, _)| h);
        let (tx, _) = watch::channel(0u64);
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                data_dir,
                header,
                session: None,
                kdf_for_new_accounts: KdfParams::default_v1(),
            })),
            changes: Arc::new(tx),
            op_lock: Arc::new(tokio::sync::Mutex::new(())),
            http: api::http_client(),
        })
    }

    pub fn state(&self) -> VaultState {
        let g = self.inner.lock().unwrap();
        match (&g.header, &g.session) {
            (None, _) => VaultState::NoAccount,
            (Some(h), None) => VaultState::Locked {
                email: h.email.clone(),
                server_url: h.server_url.clone(),
            },
            (Some(h), Some(_)) => VaultState::Unlocked(account_of(h)),
        }
    }

    /// Bumped on every change (unlock, lock, item saved, sync pulled something, org changes).
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn bump(&self) {
        self.changes.send_modify(|v| *v = v.wrapping_add(1));
    }

    /// Argon2id parameters for accounts created (or passwords reset) from now on. The default is
    /// 64 MiB / 3 passes / 4 lanes; values below the server minimum (19 MiB, 2 passes) are refused.
    pub fn set_kdf_params(&self, params: KdfParams) -> Result<()> {
        if !params.is_acceptable() {
            bail!("KDF parameters are below the minimum (argon2id, 19 MiB, 2 passes)");
        }
        self.inner.lock().unwrap().kdf_for_new_accounts = params;
        Ok(())
    }

    /// Local edits not yet accepted by the server.
    pub fn pending_changes(&self) -> usize {
        let g = self.inner.lock().unwrap();
        g.session.as_ref().map_or(0, |s| s.body.pending.len())
    }

    /// When the last successful `sync()` finished.
    pub fn last_sync(&self) -> Option<chrono::DateTime<Utc>> {
        let g = self.inner.lock().unwrap();
        g.session.as_ref().and_then(|s| s.body.last_sync)
    }

    /// What a server reports about itself (version, whether sign-ups are open). For a
    /// "test connection" button before signing up.
    pub async fn server_info(&self, server_url: &str) -> Result<ServerInfo> {
        self.anon(server_url)?.get("/server").await
    }

    // -- internal helpers --------------------------------------------------------------------

    fn anon(&self, server_url: &str) -> Result<Client> {
        Ok(Client {
            http: self.http.clone(),
            base: normalize_server_url(server_url)?,
            token: None,
        })
    }

    /// Authenticated client for the signed-in server account.
    fn client(&self) -> Result<Client> {
        let g = self.inner.lock().unwrap();
        let h = g.header.as_ref().ok_or_else(|| anyhow!("no account on this device"))?;
        let s = g.session.as_ref().ok_or_else(|| anyhow!("vault is locked"))?;
        let base = h
            .server_url
            .clone()
            .ok_or_else(|| anyhow!("this is a local-only account; organizations and sync need a Qubit server account"))?;
        Ok(Client {
            http: self.http.clone(),
            base,
            token: s.body.session_token.as_ref().map(|t| t.to_string()),
        })
    }

    fn is_server_account(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.header.as_ref().is_some_and(|h| h.server_url.is_some())
    }

    /// Run an authenticated request; on an expired session, log in again with the in-memory
    /// `auth_key` and retry once.
    async fn authed<T>(&self, f: impl AsyncFn(&Client) -> Result<T>) -> Result<T> {
        let c = self.client()?;
        match f(&c).await {
            Err(e) if is_unauthorized(&e) => {
                self.relogin().await?;
                f(&self.client()?).await
            }
            r => r,
        }
    }

    async fn relogin(&self) -> Result<()> {
        let (base, email, auth_key) = {
            let g = self.inner.lock().unwrap();
            let h = g.header.as_ref().ok_or_else(|| anyhow!("no account"))?;
            let s = g.session.as_ref().ok_or_else(|| anyhow!("vault is locked"))?;
            let k = s
                .auth_key
                .clone()
                .ok_or_else(|| anyhow!("your session expired; sign in again"))?;
            (h.server_url.clone().unwrap_or_default(), h.email.clone(), k)
        };
        let c = Client {
            http: self.http.clone(),
            base,
            token: None,
        };
        let resp: SessionResponse = c
            .post(
                "/auth/login",
                &LoginRequest {
                    email,
                    auth_key: auth_key.to_b64().to_string(),
                    totp: None,
                    device: Some(device_label()),
                },
            )
            .await
            .context("your session expired; sign in again")?;
        self.mutate(|_, s| {
            s.body.session_token = Some(Zeroizing::new(resp.token));
            Ok(())
        })
    }

    /// Mutate the unlocked state and persist it.
    fn mutate<T>(&self, f: impl FnOnce(&mut Header, &mut Session) -> Result<T>) -> Result<T> {
        let mut g = self.inner.lock().unwrap();
        let Inner {
            data_dir,
            header,
            session,
            ..
        } = &mut *g;
        let h = header.as_mut().ok_or_else(|| anyhow!("no account on this device"))?;
        let s = session.as_mut().ok_or_else(|| anyhow!("vault is locked"))?;
        let out = f(h, s)?;
        let sealed = store::seal_body(h, &s.user_key, &s.body)?;
        store::save(data_dir, h, sealed)?;
        Ok(out)
    }

    fn read<T>(&self, f: impl FnOnce(&Header, &Session) -> T) -> Result<T> {
        let g = self.inner.lock().unwrap();
        let h = g.header.as_ref().ok_or_else(|| anyhow!("no account on this device"))?;
        let s = g.session.as_ref().ok_or_else(|| anyhow!("vault is locked"))?;
        Ok(f(h, s))
    }

    fn install(&self, header: Header, session: Session) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        let sealed = store::seal_body(&header, &session.user_key, &session.body)?;
        store::save(&g.data_dir, &header, sealed)?;
        g.header = Some(header);
        g.session = Some(session);
        Ok(())
    }

    fn new_account(&self, server_url: Option<String>, name: &str, email: &str, password: &str) -> Result<NewAccount> {
        let kdf = self.inner.lock().unwrap().kdf_for_new_accounts.clone();
        let reg = registration::build(name, email, password, &kdf)?;
        let r = &reg.request;
        let user_id = r.user_id;
        let personal_vault_id = r.personal_vault.id;
        let header = Header {
            version: store::new_header_version(),
            user_id,
            email: r.email.clone(),
            name: r.name.clone(),
            avatar: None,
            server_url,
            kdf_salt: r.kdf_salt.clone(),
            kdf: r.kdf.clone(),
            wrapped_user_key: r.wrapped_user_key.clone(),
            recovery_wrapped_user_key: r.recovery_wrapped_user_key.clone(),
            encrypted_private_keys: r.encrypted_private_keys.clone(),
            public_keys: r.public_keys.clone(),
            key_fingerprint: reg.fingerprint.clone(),
            totp_enabled: false,
            personal_vault_id,
        };
        let mut body = Body::default();
        body.vaults.push(VaultInfo {
            id: personal_vault_id,
            name: PERSONAL_VAULT_NAME.into(),
            owner: VaultOwner::Personal,
            key_generation: 1,
            item_count: 0,
            my_role: Role::Owner,
        });
        body.put_vault_key(personal_vault_id, 1, &reg.vault_key);
        body.pinned_keys.insert(user_id, reg.fingerprint.clone());
        let registration::Registration {
            request,
            master,
            user_key,
            keys,
            recovery,
            ..
        } = reg;
        Ok(NewAccount {
            header,
            session: Session {
                user_key,
                keys,
                auth_key: None,
                body,
            },
            recovery,
            master,
            request,
        })
    }

    fn ensure_no_account(&self) -> Result<()> {
        if self.inner.lock().unwrap().header.is_some() {
            bail!("an account already exists on this device; sign out first");
        }
        Ok(())
    }

    // -- Account lifecycle ---------------------------------------------------------------------

    /// Create an account that lives only on this machine (no server). Can be linked later.
    pub async fn create_local_account(&self, name: &str, email: &str, password: &str) -> Result<RecoveryKit> {
        self.ensure_no_account()?;
        let (name, email, password) = (name.to_string(), email.to_string(), password.to_string());
        let this = self.clone();
        let acct = blocking(move || this.new_account(None, &name, &email, &password)).await??;
        let kit = RecoveryKit {
            email: acct.header.email.clone(),
            recovery_key: acct.recovery.display(),
        };
        self.install(acct.header, acct.session)?;
        self.bump();
        Ok(kit)
    }

    /// Register on a Qubit server (self-hosted or Qubit Cloud).
    pub async fn sign_up(&self, server_url: &str, name: &str, email: &str, password: &str) -> Result<RecoveryKit> {
        self.ensure_no_account()?;
        let anon = self.anon(server_url)?;
        let (name, email, password, base) = (name.to_string(), email.to_string(), password.to_string(), anon.base.clone());
        let this = self.clone();
        let mut acct = blocking(move || this.new_account(Some(base), &name, &email, &password)).await??;
        let resp: SessionResponse = anon.post("/auth/register", &acct.request).await?;
        acct.session.body.session_token = Some(Zeroizing::new(resp.token));
        acct.session.auth_key = Some(acct.master.auth_key.clone());
        let kit = RecoveryKit {
            email: acct.header.email.clone(),
            recovery_key: acct.recovery.display(),
        };
        self.install(acct.header, acct.session)?;
        self.bump();
        Ok(kit)
    }

    /// Build the local account from a server session bundle (sign-in, recovery).
    fn adopt_bundle(&self, base: String, resp: SessionResponse, user_key: SymKey, auth_key: SymKey) -> Result<()> {
        let b = resp.account;
        let keys = AccountKeys::decrypt(&user_key, b.user_id, &b64d(&b.encrypted_private_keys)?)
            .context("cannot decrypt your account keys")?;
        // Never trust server-supplied public keys: they must be the ones our private keys produce.
        if keys.public_keys() != b.public_keys {
            bail!("the server returned public keys that do not match your private keys; refusing to continue");
        }
        let fingerprint = crypto::key_fingerprint(&b.public_keys)?;
        let header = Header {
            version: store::new_header_version(),
            user_id: b.user_id,
            email: b.email,
            name: b.name,
            avatar: None,
            server_url: Some(base),
            kdf_salt: b.kdf_salt,
            kdf: b.kdf,
            wrapped_user_key: b.wrapped_user_key,
            recovery_wrapped_user_key: b.recovery_wrapped_user_key,
            encrypted_private_keys: b.encrypted_private_keys,
            public_keys: b.public_keys,
            key_fingerprint: fingerprint.clone(),
            totp_enabled: b.totp_enabled,
            personal_vault_id: b.personal_vault_id,
        };
        // Keep the existing local body (pending edits, cache) when it is the same account.
        let existing = {
            let g = self.inner.lock().unwrap();
            match (&g.header, store::load(&g.data_dir)?) {
                (Some(h), Some((_, sealed))) if h.user_id == header.user_id => store::open_body(h, &user_key, &sealed).ok(),
                (Some(h), _) if h.user_id != header.user_id => {
                    bail!("another account ({}) is set up on this device; sign out first", h.email)
                }
                _ => None,
            }
        };
        let mut body = existing.unwrap_or_default();
        body.session_token = Some(Zeroizing::new(resp.token));
        body.pinned_keys.insert(header.user_id, fingerprint);
        self.install(
            header,
            Session {
                user_key,
                keys,
                auth_key: Some(auth_key),
                body,
            },
        )
    }

    /// Sign in to an existing server account on a new device.
    pub async fn sign_in(&self, server_url: &str, email: &str, password: &str, totp: Option<&str>) -> Result<()> {
        let anon = self.anon(server_url)?;
        let email = normalize_email(email);
        let pre: PreloginResponse = anon.post("/auth/prelogin", &PreloginRequest { email: email.clone() }).await?;
        let salt = b64d(&pre.kdf_salt)?;
        let pw = password.to_string();
        let kdf = pre.kdf.clone();
        let master = blocking(move || crypto::derive_password_keys(&pw, &salt, &kdf)).await??;
        let resp: SessionResponse = anon
            .post(
                "/auth/login",
                &LoginRequest {
                    email,
                    auth_key: master.auth_key.to_b64().to_string(),
                    totp: totp.map(str::to_string),
                    device: Some(device_label()),
                },
            )
            .await?;
        let user_key = crypto::unwrap_user_key(&master.enc_key, resp.account.user_id, &b64d(&resp.account.wrapped_user_key)?)
            .context("cannot decrypt your account key")?;
        self.adopt_bundle(anon.base, resp, user_key, master.auth_key)?;
        self.bump();
        if let Err(e) = self.sync().await {
            tracing_warn(&format!("initial sync after sign-in failed: {e:#}"));
        }
        Ok(())
    }

    pub async fn unlock(&self, password: &str) -> Result<()> {
        let (header, sealed) = {
            let g = self.inner.lock().unwrap();
            match store::load(&g.data_dir)? {
                Some(x) => x,
                None => bail!("no account on this device"),
            }
        };
        let pw = password.to_string();
        let h2 = header.clone();
        let local = blocking(move || -> Result<(SymKey, SymKey)> {
            let master = crypto::derive_password_keys(&pw, &b64d(&h2.kdf_salt)?, &h2.kdf)?;
            let uk = crypto::unwrap_user_key(&master.enc_key, h2.user_id, &b64d(&h2.wrapped_user_key)?)?;
            Ok((uk, master.auth_key))
        })
        .await?;
        let (user_key, auth_key) = match local {
            Ok(x) => x,
            Err(_) => {
                // The password may have been reset on another device: ask the server, if any.
                if let Some(url) = header.server_url.clone()
                    && self.sign_in(&url, &header.email, password, None).await.is_ok()
                {
                    return Ok(());
                }
                bail!("wrong master password");
            }
        };
        let keys = AccountKeys::decrypt(&user_key, header.user_id, &b64d(&header.encrypted_private_keys)?)?;
        let body = store::open_body(&header, &user_key, &sealed)?;
        let server = header.server_url.is_some();
        {
            let mut g = self.inner.lock().unwrap();
            g.header = Some(header);
            g.session = Some(Session {
                user_key,
                keys,
                auth_key: server.then_some(auth_key),
                body,
            });
        }
        self.bump();
        Ok(())
    }

    /// Reset the master password with the recovery key from the `RecoveryKit`.
    ///
    /// `server_url: None` recovers the local-only account on this device. With a server, the
    /// recovery key proves possession to the server (which stores only a hash of a value derived
    /// from it), the user key is unwrapped client-side and re-wrapped under the new password, and
    /// every other session is signed out. Leaves the vault unlocked.
    pub async fn recover(&self, server_url: Option<&str>, email: &str, recovery_key: &str, new_password: &str) -> Result<()> {
        if new_password.chars().count() < MIN_PASSWORD_LEN {
            bail!("master password must be at least {MIN_PASSWORD_LEN} characters");
        }
        let rk = RecoveryKey::parse(recovery_key)?;
        let email = normalize_email(email);
        let kdf = self.inner.lock().unwrap().kdf_for_new_accounts.clone();
        let salt = crypto::random_bytes::<16>();
        let pw = new_password.to_string();
        let kdf2 = kdf.clone();
        let master = blocking(move || crypto::derive_password_keys(&pw, &salt, &kdf2)).await??;

        let Some(server_url) = server_url else {
            let (mut header, sealed) = {
                let g = self.inner.lock().unwrap();
                store::load(&g.data_dir)?.ok_or_else(|| anyhow!("no account on this device"))?
            };
            if header.server_url.is_some() {
                bail!("this account is on a server; recover it with the server URL");
            }
            if normalize_email(&header.email) != email {
                bail!("the account on this device belongs to {}", header.email);
            }
            let user_key = rk.unwrap_user_key(header.user_id, &b64d(&header.recovery_wrapped_user_key)?)?;
            header.kdf_salt = b64e(salt);
            header.kdf = kdf;
            header.wrapped_user_key = b64e(crypto::wrap_user_key(&master.enc_key, header.user_id, &user_key));
            let keys = AccountKeys::decrypt(&user_key, header.user_id, &b64d(&header.encrypted_private_keys)?)?;
            let body = store::open_body(&header, &user_key, &sealed)?;
            self.install(
                header,
                Session {
                    user_key,
                    keys,
                    auth_key: None,
                    body,
                },
            )?;
            self.bump();
            return Ok(());
        };

        let anon = self.anon(server_url)?;
        let recovery_auth = rk.auth_token().to_b64().to_string();
        let start: RecoverStartResponse = anon
            .post(
                "/auth/recover/start",
                &RecoverStartRequest {
                    email: email.clone(),
                    recovery_auth: recovery_auth.clone(),
                },
            )
            .await?;
        let user_key = rk.unwrap_user_key(start.user_id, &b64d(&start.recovery_wrapped_user_key)?)?;
        let resp: SessionResponse = anon
            .post(
                "/auth/recover/finish",
                &RecoverFinishRequest {
                    email,
                    recovery_auth,
                    kdf_salt: b64e(salt),
                    kdf,
                    auth_key: master.auth_key.to_b64().to_string(),
                    wrapped_user_key: b64e(crypto::wrap_user_key(&master.enc_key, start.user_id, &user_key)),
                },
            )
            .await?;
        self.adopt_bundle(anon.base, resp, user_key, master.auth_key)?;
        self.bump();
        if let Err(e) = self.sync().await {
            tracing_warn(&format!("sync after recovery failed: {e:#}"));
        }
        Ok(())
    }

    /// Drop decrypted keys and items from memory.
    pub fn lock(&self) {
        let mut g = self.inner.lock().unwrap();
        g.session = None;
        drop(g);
        self.bump();
    }

    /// Sign out and erase this device's copy of the account (server data is untouched).
    pub async fn sign_out(&self) -> Result<()> {
        if self.is_server_account()
            && let Ok(c) = self.client()
            && c.token.is_some()
        {
            #[cfg(not(target_arch = "wasm32"))]
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), c.post::<_, OkResponse>("/auth/logout", &())).await;
            // The browser has no tokio timer: send the logout in the background, don't wait on it.
            #[cfg(target_arch = "wasm32")]
            wasm_bindgen_futures::spawn_local(async move {
                let _ = c.post::<_, OkResponse>("/auth/logout", &()).await;
            });
        }
        let mut g = self.inner.lock().unwrap();
        store::remove(&g.data_dir)?;
        g.header = None;
        g.session = None;
        drop(g);
        self.bump();
        Ok(())
    }

    /// Start TOTP two-factor enrolment. Returns `(otpauth_url, base32_secret)`.
    pub async fn begin_totp(&self) -> Result<(String, String)> {
        let r: TotpBeginResponse = self.authed(async |c| c.post("/account/totp/begin", &()).await).await?;
        Ok((r.otpauth_url, r.secret))
    }

    pub async fn confirm_totp(&self, code: &str) -> Result<()> {
        let req = TotpConfirmRequest { code: code.to_string() };
        let _: OkResponse = self.authed(async |c| c.post("/account/totp/confirm", &req).await).await?;
        self.mutate(|h, _| {
            h.totp_enabled = true;
            Ok(())
        })?;
        self.bump();
        Ok(())
    }

    // -- Items -----------------------------------------------------------------------------------

    pub fn vaults(&self) -> Vec<VaultInfo> {
        self.read(|_, s| {
            s.body
                .vaults
                .iter()
                .cloned()
                .map(|mut v| {
                    v.item_count = s.body.items.values().filter(|i| i.vault_id == v.id).count() as u32;
                    v
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Every decrypted, non-deleted item across all vaults the user can open.
    pub fn items(&self) -> Vec<DecryptedItem> {
        self.read(|_, s| s.body.items.iter().map(|(id, i)| decrypted(*id, i)).collect())
            .unwrap_or_default()
    }

    pub fn item(&self, id: ItemId) -> Option<DecryptedItem> {
        self.read(|_, s| s.body.items.get(&id).map(|i| decrypted(id, i))).ok().flatten()
    }

    /// Create (`id: None`) or update an item. Saves locally first; syncs in the background.
    pub async fn save_item(&self, vault_id: VaultId, id: Option<ItemId>, item: VaultItem) -> Result<ItemId> {
        let id = self.mutate(|h, s| {
            let vault = s
                .body
                .vaults
                .iter()
                .find(|v| v.id == vault_id)
                .ok_or_else(|| anyhow!("unknown vault"))?;
            if !vault.my_role.can_write() {
                bail!("you have read-only access to this vault");
            }
            let id = id.unwrap_or_else(Uuid::new_v4);
            let existing = s.body.items.get(&id).cloned();
            if let Some(e) = &existing
                && e.vault_id != vault_id
            {
                bail!("items cannot move between vaults; copy it instead");
            }
            let kind = item.kind();
            let local_only = h.server_url.is_none();
            let revision = match (&existing, local_only) {
                (Some(e), true) => e.revision + 1,
                (None, true) => 1,
                (Some(e), false) => e.revision,
                (None, false) => 0,
            };
            if !local_only {
                s.body.edit_counter += 1;
                let edit = s.body.edit_counter;
                let base = s.body.pending.get(&id).map(|p| p.base_revision).unwrap_or(revision);
                s.body.pending.insert(
                    id,
                    Pending {
                        vault_id,
                        kind,
                        base_revision: base,
                        deleted: false,
                        edit,
                    },
                );
            }
            s.body.items.insert(
                id,
                LocalItem {
                    vault_id,
                    kind,
                    revision,
                    updated_at: Utc::now(),
                    item,
                },
            );
            Ok(id)
        })?;
        self.bump();
        Ok(id)
    }

    pub async fn delete_item(&self, id: ItemId) -> Result<()> {
        self.mutate(|h, s| {
            let Some(existing) = s.body.items.get(&id).cloned() else {
                return Ok(());
            };
            let vault = s.body.vaults.iter().find(|v| v.id == existing.vault_id);
            if !vault.is_some_and(|v| v.my_role.can_write()) {
                bail!("you have read-only access to this vault");
            }
            s.body.items.remove(&id);
            if h.server_url.is_some() {
                let base = s.body.pending.get(&id).map(|p| p.base_revision).unwrap_or(existing.revision);
                if base == 0 {
                    // Never reached the server: nothing to delete there.
                    s.body.pending.remove(&id);
                } else {
                    s.body.edit_counter += 1;
                    let edit = s.body.edit_counter;
                    s.body.pending.insert(
                        id,
                        Pending {
                            vault_id: existing.vault_id,
                            kind: existing.kind,
                            base_revision: base,
                            deleted: true,
                            edit,
                        },
                    );
                }
            }
            Ok(())
        })?;
        self.bump();
        Ok(())
    }

    /// Push local changes and pull remote ones. No-op for a local-only account.
    ///
    /// Conflicts (someone else changed the same item first) resolve in favour of the server
    /// version; `SyncReport::conflicts` counts the local edits that were discarded.
    pub async fn sync(&self) -> Result<SyncReport> {
        let _guard = self.op_lock.lock().await;
        self.sync_locked().await
    }

    async fn sync_locked(&self) -> Result<SyncReport> {
        if !self.is_server_account() {
            self.read(|_, _| ())?;
            return Ok(SyncReport {
                at: Some(Utc::now()),
                ..Default::default()
            });
        }
        let mut report = SyncReport::default();
        let mut changed = self.refresh_state().await?;
        // Push (twice at most: a stale key generation is retried after refreshing keys).
        for round in 0..2 {
            let (pushed, conflicts, retry, ch) = self.push_pending().await?;
            report.pushed += pushed;
            report.conflicts += conflicts;
            changed |= ch;
            if !retry || round == 1 {
                break;
            }
            changed |= self.refresh_state().await?;
        }
        let (pulled, ch) = self.pull_all().await?;
        report.pulled = pulled;
        changed |= ch;
        let now = Utc::now();
        self.mutate(|_, s| {
            s.body.last_sync = Some(now);
            Ok(())
        })?;
        report.at = Some(now);
        if changed {
            self.bump();
        }
        Ok(report)
    }

    /// Fetch orgs, vaults and key grants; open new grants; purge vaults we lost access to.
    async fn refresh_state(&self) -> Result<bool> {
        let st: SyncState = self.authed(async |c| c.get("/sync/state").await).await?;
        self.mutate(|h, s| {
            if st.account.user_id != h.user_id {
                bail!("the server session belongs to a different account");
            }
            let mut changed = false;
            if h.name != st.account.name || h.totp_enabled != st.account.totp_enabled {
                h.name = st.account.name.clone();
                h.totp_enabled = st.account.totp_enabled;
                changed = true;
            }
            if s.body.orgs != st.orgs {
                s.body.orgs = st.orgs.clone();
                changed = true;
            }
            let users: BTreeMap<UserId, &UserKeys> = st.users.iter().map(|u| (u.user_id, u)).collect();
            for g in &st.grants {
                if s.body.vault_key(g.vault_id, g.key_generation).is_some() {
                    continue;
                }
                let Some(granter) = users.get(&g.granted_by) else { continue };
                let Ok(fp) = crypto::key_fingerprint(&granter.public_keys) else { continue };
                match s.body.pinned_keys.get(&g.granted_by) {
                    Some(pinned) if *pinned != fp => {
                        tracing_warn(&format!(
                            "ignoring key grant for vault {}: {}'s keys changed (pinned {pinned}, now {fp})",
                            g.vault_id, granter.email
                        ));
                        continue;
                    }
                    _ => {}
                }
                match crypto::open_grant(g, h.user_id, &s.keys, &granter.public_keys) {
                    Ok(key) => {
                        s.body.put_vault_key(g.vault_id, g.key_generation, &key);
                        s.body.pinned_keys.insert(g.granted_by, fp);
                        changed = true;
                    }
                    Err(e) => tracing_warn(&format!("rejecting key grant for vault {}: {e:#}", g.vault_id)),
                }
            }
            let live: BTreeSet<VaultId> = st.vaults.iter().map(|v| v.id).collect();
            let gone: Vec<VaultId> = s.body.vaults.iter().map(|v| v.id).filter(|v| !live.contains(v)).collect();
            for v in gone {
                s.body.purge_vault(v);
                changed = true;
            }
            for v in &st.vaults {
                // A vault becomes visible once we hold the key of its current generation.
                if s.body.vault_key(v.id, v.key_generation).is_none() {
                    continue;
                }
                match s.body.vaults.iter_mut().find(|x| x.id == v.id) {
                    Some(x) => {
                        let mut nv = v.clone();
                        nv.item_count = x.item_count;
                        if *x != nv {
                            *x = nv;
                            changed = true;
                        }
                    }
                    None => {
                        s.body.vaults.push(v.clone());
                        changed = true;
                    }
                }
            }
            // Old key generations are no longer needed once nothing references them.
            Ok(changed)
        })
    }

    /// Returns (pushed, conflicts, retry_needed, changed).
    async fn push_pending(&self) -> Result<(u32, u32, bool, bool)> {
        let (changes, edits) = self.read(|_, s| {
            let mut changes = Vec::new();
            let mut edits = BTreeMap::new();
            for (id, p) in &s.body.pending {
                let Some(vault) = s.body.vaults.iter().find(|v| v.id == p.vault_id) else { continue };
                let generation = vault.key_generation;
                let ciphertext = if p.deleted {
                    String::new()
                } else {
                    let (Some(key), Some(item)) = (s.body.vault_key(vault.id, generation), s.body.items.get(id)) else {
                        continue;
                    };
                    match crypto::encrypt_item(&key, *id, vault.id, generation, &item.item) {
                        Ok(c) => c,
                        Err(_) => continue,
                    }
                };
                edits.insert(*id, p.edit);
                changes.push(ItemChange {
                    id: *id,
                    vault_id: p.vault_id,
                    kind: p.kind,
                    base_revision: p.base_revision,
                    key_generation: generation,
                    ciphertext,
                    deleted: p.deleted,
                });
            }
            (changes, edits)
        })?;
        if changes.is_empty() {
            return Ok((0, 0, false, false));
        }
        let req = PushRequest { changes };
        let resp: PushResponse = self.authed(async |c| c.post("/sync/push", &req).await).await?;
        self.mutate(|_, s| {
            let mut changed = false;
            let mut retry = false;
            let mut conflicts = 0;
            for a in &resp.accepted {
                let env = &a.envelope;
                let still_same = s.body.pending.get(&env.id).map(|p| p.edit) == edits.get(&env.id).copied();
                if still_same {
                    s.body.pending.remove(&env.id);
                } else if let Some(p) = s.body.pending.get_mut(&env.id) {
                    p.base_revision = env.revision;
                }
                if let Some(it) = s.body.items.get_mut(&env.id) {
                    it.revision = env.revision;
                    it.updated_at = env.updated_at;
                }
            }
            for c in &resp.conflicts {
                if c.reason == "stale_key_generation" {
                    retry = true;
                    continue;
                }
                conflicts += 1;
                s.body.pending.remove(&c.id);
                changed = true;
                // Adopt the server's version when we can read it; otherwise drop ours.
                let adopted = c.current.as_ref().and_then(|env| {
                    if env.deleted {
                        return None;
                    }
                    let key = s.body.vault_key(env.vault_id, env.key_generation)?;
                    let item = crypto::decrypt_item(&key, env).ok()?;
                    Some(LocalItem {
                        vault_id: env.vault_id,
                        kind: env.kind,
                        revision: env.revision,
                        updated_at: env.updated_at,
                        item,
                    })
                });
                match adopted {
                    Some(li) => {
                        s.body.items.insert(c.id, li);
                    }
                    None => {
                        s.body.items.remove(&c.id);
                    }
                }
            }
            Ok((resp.accepted.len() as u32, conflicts, retry, changed))
        })
    }

    /// Returns (pulled, changed).
    async fn pull_all(&self) -> Result<(u32, bool)> {
        let mut pulled = 0;
        let mut changed = false;
        for _ in 0..1000 {
            let cursors = self.read(|_, s| s.body.cursors.clone())?;
            let req = PullRequest { cursors, limit: Some(500) };
            let resp: PullResponse = self.authed(async |c| c.post("/sync/pull", &req).await).await?;
            let (n, ch, blocked) = self.mutate(|_, s| {
                let mut n = 0;
                let mut ch = false;
                let mut blocked = BTreeSet::new();
                for p in &resp.items {
                    let env = &p.envelope;
                    if blocked.contains(&env.vault_id) || !s.body.vaults.iter().any(|v| v.id == env.vault_id) {
                        continue;
                    }
                    if !s.body.pending.contains_key(&env.id) {
                        if env.deleted {
                            if s.body.items.remove(&env.id).is_some() {
                                n += 1;
                                ch = true;
                            }
                        } else {
                            let Some(key) = s.body.vault_key(env.vault_id, env.key_generation) else {
                                // Missing key (rotation in progress): retry this vault next sync.
                                blocked.insert(env.vault_id);
                                continue;
                            };
                            match crypto::decrypt_item(&key, env) {
                                Ok(item) => {
                                    let li = LocalItem {
                                        vault_id: env.vault_id,
                                        kind: env.kind,
                                        revision: env.revision,
                                        updated_at: env.updated_at,
                                        item,
                                    };
                                    let differs = s.body.items.get(&env.id).is_none_or(|old| {
                                        old.revision != li.revision || old.item != li.item
                                    });
                                    if differs {
                                        s.body.items.insert(env.id, li);
                                        n += 1;
                                        ch = true;
                                    }
                                }
                                Err(e) => tracing_warn(&format!("skipping item {} that fails to decrypt: {e:#}", env.id)),
                            }
                        }
                    }
                    s.body.cursors.insert(env.vault_id, p.seq);
                }
                Ok((n, ch, blocked))
            })?;
            pulled += n;
            changed |= ch;
            if !resp.has_more || !blocked.is_empty() {
                break;
            }
        }
        Ok((pulled, changed))
    }

    // -- Organizations ---------------------------------------------------------------------------

    pub async fn orgs(&self) -> Result<Vec<Org>> {
        if !self.is_server_account() {
            return Ok(Vec::new());
        }
        match self.authed(async |c| c.get::<Vec<Org>>("/orgs").await).await {
            Ok(orgs) => {
                let changed = self.mutate(|_, s| {
                    let ch = s.body.orgs != orgs;
                    s.body.orgs = orgs.clone();
                    Ok(ch)
                })?;
                if changed {
                    self.bump();
                }
                Ok(orgs)
            }
            Err(e) if api::is_offline(&e) => self.read(|_, s| s.body.orgs.clone()),
            Err(e) => Err(e),
        }
    }

    fn require_server(&self) -> Result<()> {
        if !self.is_server_account() {
            bail!("organizations need a Qubit server account (this account is local-only)");
        }
        Ok(())
    }

    /// Create an org (caller becomes Owner) with a default shared vault named "Shared".
    pub async fn create_org(&self, name: &str) -> Result<Org> {
        self.require_server()?;
        let (me, keys, pk) = self.read(|h, s| (h.user_id, s.keys.clone(), h.public_keys.clone()))?;
        let vault_id = Uuid::new_v4();
        let vault_key = SymKey::random();
        let grant = crypto::create_grant(me, &keys, me, &pk, vault_id, 1, &vault_key)?;
        let req = CreateOrgRequest {
            id: Uuid::new_v4(),
            name: name.to_string(),
            vault: NewVault {
                id: vault_id,
                name: "Shared".into(),
                grants: vec![grant],
            },
        };
        let org: Org = self.authed(async |c| c.post("/orgs", &req).await).await?;
        self.mutate(|_, s| {
            s.body.put_vault_key(vault_id, 1, &vault_key);
            Ok(())
        })?;
        self.sync_quietly().await;
        Ok(org)
    }

    async fn sync_quietly(&self) {
        if let Err(e) = self.sync().await {
            tracing_warn(&format!("background refresh failed: {e:#}"));
        }
        self.bump();
    }

    async fn members_with_keys(&self, org_id: OrgId) -> Result<Vec<MemberWithKeys>> {
        let path = format!("/orgs/{org_id}/members");
        self.authed(async |c| c.get(&path).await).await
    }

    /// Check a member's published keys against our pin (TOFU) and pin them. Returns the
    /// fingerprint computed locally from the keys.
    fn check_pin(&self, m: &MemberWithKeys) -> Result<String> {
        let fp = crypto::key_fingerprint(&m.public_keys)?;
        self.mutate(|_, s| {
            if let Some(p) = s.body.pinned_keys.get(&m.member.user_id)
                && *p != fp
            {
                bail!(
                    "{}'s keys changed on the server (expected {p}, got {fp}); refusing to share keys with them",
                    m.member.email
                );
            }
            s.body.pinned_keys.insert(m.member.user_id, fp.clone());
            Ok(())
        })?;
        Ok(fp)
    }

    pub async fn create_vault(&self, org_id: OrgId, name: &str) -> Result<VaultInfo> {
        self.require_server()?;
        let (me, keys) = self.read(|h, s| (h.user_id, s.keys.clone()))?;
        let members = self.members_with_keys(org_id).await?;
        let vault_id = Uuid::new_v4();
        let vault_key = SymKey::random();
        let mut grants = Vec::new();
        for m in members.iter().filter(|m| m.member.status == MemberStatus::Confirmed) {
            self.check_pin(m)?;
            grants.push(crypto::create_grant(me, &keys, m.member.user_id, &m.public_keys, vault_id, 1, &vault_key)?);
        }
        let req = CreateVaultRequest {
            vault: NewVault {
                id: vault_id,
                name: name.to_string(),
                grants,
            },
        };
        let path = format!("/orgs/{org_id}/vaults");
        let info: VaultInfo = self.authed(async |c| c.post(&path, &req).await).await?;
        self.mutate(|_, s| {
            s.body.put_vault_key(vault_id, 1, &vault_key);
            Ok(())
        })?;
        self.sync_quietly().await;
        Ok(info)
    }

    pub async fn members(&self, org_id: OrgId) -> Result<Vec<Member>> {
        if !self.is_server_account() {
            return Ok(Vec::new());
        }
        let ms = self.members_with_keys(org_id).await?;
        Ok(ms
            .into_iter()
            .map(|m| {
                let mut member = m.member;
                // Show the fingerprint computed from the actual keys, not the server's claim.
                member.key_fingerprint =
                    crypto::key_fingerprint(&m.public_keys).unwrap_or_else(|_| "invalid keys".into());
                member
            })
            .collect())
    }

    pub async fn invite(&self, org_id: OrgId, email: &str, role: Role) -> Result<Invite> {
        self.require_server()?;
        let req = InviteRequest {
            email: email.to_string(),
            role,
        };
        let path = format!("/orgs/{org_id}/invites");
        let r: InviteResponse = self.authed(async |c| c.post(&path, &req).await).await?;
        self.bump();
        Ok(r.invite)
    }

    pub async fn pending_invites(&self, org_id: OrgId) -> Result<Vec<Invite>> {
        if !self.is_server_account() {
            return Ok(Vec::new());
        }
        let path = format!("/orgs/{org_id}/invites");
        self.authed(async |c| c.get(&path).await).await
    }

    pub async fn revoke_invite(&self, invite_id: Uuid) -> Result<()> {
        self.require_server()?;
        let path = format!("/invites/{invite_id}");
        let _: OkResponse = self.authed(async |c| c.delete(&path).await).await?;
        self.bump();
        Ok(())
    }

    /// Accepts the raw token (`qbi_...`), a `qubit://invite/<token>` link or an
    /// `https://<server>/invite/<token>` link.
    pub async fn accept_invite(&self, token: &str) -> Result<Org> {
        self.require_server()?;
        let req = AcceptInviteRequest {
            token: parse_invite_token(token),
        };
        let org: Org = self.authed(async |c| c.post("/invites/accept", &req).await).await?;
        self.sync_quietly().await;
        Ok(org)
    }

    /// `qubit://invite/<token>?server=<url>` for an invite (what the app can show or share).
    pub fn invite_link(&self, invite: &Invite) -> String {
        let server = self
            .inner
            .lock()
            .unwrap()
            .header
            .as_ref()
            .and_then(|h| h.server_url.clone())
            .unwrap_or_default();
        format!("qubit://invite/{}?server={server}", invite.token)
    }

    /// Admin step after the member accepted: verify `expected_fingerprint` matches the member's
    /// published keys, then wrap the org vault keys to them.
    pub async fn confirm_member(&self, org_id: OrgId, user_id: UserId, expected_fingerprint: &str) -> Result<()> {
        self.require_server()?;
        // Current keys for every org vault.
        self.sync().await?;
        let members = self.members_with_keys(org_id).await?;
        let m = members
            .iter()
            .find(|m| m.member.user_id == user_id)
            .ok_or_else(|| anyhow!("that person is not a member of this organization"))?;
        if m.member.status == MemberStatus::Confirmed {
            bail!("{} is already confirmed", m.member.email);
        }
        let actual = crypto::key_fingerprint(&m.public_keys)?;
        let want = crypto::normalize_fingerprint(expected_fingerprint);
        if !crypto::ct_eq(crypto::normalize_fingerprint(&actual).as_bytes(), want.as_bytes()) {
            bail!(
                "fingerprint mismatch: the server has {actual} for {}, not {expected_fingerprint}. Do not confirm; \
                 ask them to read their fingerprint to you again.",
                m.member.email
            );
        }
        self.check_pin(m)?;
        let (me, keys, vaults) = self.read(|h, s| {
            let vaults: Vec<(VaultId, u32, Option<SymKey>)> = s
                .body
                .vaults
                .iter()
                .filter(|v| v.owner == VaultOwner::Org(org_id))
                .map(|v| (v.id, v.key_generation, s.body.vault_key(v.id, v.key_generation)))
                .collect();
            (h.user_id, s.keys.clone(), vaults)
        })?;
        let mut grants = Vec::new();
        for (vault, generation, key) in vaults {
            let key = key.ok_or_else(|| anyhow!("missing the key of vault {vault}; sync and retry"))?;
            grants.push(crypto::create_grant(me, &keys, user_id, &m.public_keys, vault, generation, &key)?);
        }
        let path = format!("/orgs/{org_id}/members/{user_id}/confirm");
        let req = ConfirmMemberRequest { grants };
        let _: OkResponse = self.authed(async |c| c.post(&path, &req).await).await?;
        self.bump();
        Ok(())
    }

    pub async fn set_role(&self, org_id: OrgId, user_id: UserId, role: Role) -> Result<()> {
        self.require_server()?;
        let path = format!("/orgs/{org_id}/members/{user_id}/role");
        let req = SetRoleRequest { role };
        let _: OkResponse = self.authed(async |c| c.put(&path, &req).await).await?;
        self.sync_quietly().await;
        Ok(())
    }

    /// Remove a member and rotate every org vault key they could read.
    pub async fn remove_member(&self, org_id: OrgId, user_id: UserId) -> Result<()> {
        self.require_server()?;
        let mut last_err = None;
        for _attempt in 0..3 {
            let _guard = self.op_lock.lock().await;
            self.sync_locked().await?;
            match self.try_remove_member(org_id, user_id).await {
                Ok(()) => {
                    let _ = self.sync_locked().await;
                    self.bump();
                    return Ok(());
                }
                Err(e) if api::server_error(&e).is_some_and(|s| s.status == 409 && s.code == codes::CONFLICT) => {
                    last_err = Some(e);
                }
                Err(e) => return Err(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("could not remove member")))
    }

    async fn try_remove_member(&self, org_id: OrgId, user_id: UserId) -> Result<()> {
        let members = self.members_with_keys(org_id).await?;
        let target = members
            .iter()
            .find(|m| m.member.user_id == user_id)
            .ok_or_else(|| anyhow!("that person is not a member of this organization"))?;
        let mut req = RemoveMemberRequest::default();
        let mut new_keys = Vec::new();
        if target.member.status == MemberStatus::Confirmed {
            let remaining: Vec<&MemberWithKeys> = members
                .iter()
                .filter(|m| m.member.user_id != user_id && m.member.status == MemberStatus::Confirmed)
                .collect();
            for m in &remaining {
                self.check_pin(m)?;
            }
            let (me, keys, vaults) = self.read(|h, s| {
                let vaults: Vec<VaultSnapshot> = s
                    .body
                    .vaults
                    .iter()
                    .filter(|v| v.owner == VaultOwner::Org(org_id))
                    .map(|v| {
                        let items = s
                            .body
                            .items
                            .iter()
                            .filter(|(_, i)| i.vault_id == v.id && i.revision > 0)
                            .map(|(id, i)| (*id, i.item.clone()))
                            .collect();
                        (v.id, v.key_generation, items)
                    })
                    .collect();
                (h.user_id, s.keys.clone(), vaults)
            })?;
            for (vault, generation, items) in vaults {
                let new_gen = generation + 1;
                let key = SymKey::random();
                let mut grants = Vec::new();
                for m in &remaining {
                    grants.push(crypto::create_grant(me, &keys, m.member.user_id, &m.public_keys, vault, new_gen, &key)?);
                }
                let mut rotated = Vec::new();
                for (id, item) in &items {
                    rotated.push(RotatedItem {
                        id: *id,
                        ciphertext: crypto::encrypt_item(&key, *id, vault, new_gen, item)?,
                    });
                }
                req.rotations.push(VaultRotation {
                    vault_id: vault,
                    new_generation: new_gen,
                    grants,
                    items: rotated,
                });
                new_keys.push((vault, new_gen, key));
            }
        }
        let path = format!("/orgs/{org_id}/members/{user_id}/remove");
        let _: OkResponse = self.authed(async |c| c.post(&path, &req).await).await?;
        self.mutate(|_, s| {
            for (vault, generation, key) in &new_keys {
                s.body.put_vault_key(*vault, *generation, key);
            }
            Ok(())
        })?;
        Ok(())
    }

    pub async fn audit_log(&self, org_id: OrgId) -> Result<Vec<AuditEvent>> {
        if !self.is_server_account() {
            return Ok(Vec::new());
        }
        let path = format!("/orgs/{org_id}/audit?limit=500");
        let page: AuditPage = self.authed(async |c| c.get(&path).await).await?;
        Ok(page.events)
    }

    // -- Org SSH certificate authority -----------------------------------------------------------

    pub async fn access_policies(&self, org_id: OrgId) -> Result<Vec<AccessPolicy>> {
        if !self.is_server_account() {
            return Ok(Vec::new());
        }
        let path = format!("/orgs/{org_id}/policies");
        self.authed(async |c| c.get(&path).await).await
    }

    /// Create (nil `id`) or update a policy. Owner/Admin only.
    pub async fn save_access_policy(&self, policy: AccessPolicy) -> Result<AccessPolicy> {
        self.require_server()?;
        let req = SavePolicyRequest { policy: policy.clone() };
        let saved: AccessPolicy = if policy.id.is_nil() {
            let path = format!("/orgs/{}/policies", policy.org_id);
            self.authed(async |c| c.post(&path, &req).await).await?
        } else {
            let path = format!("/policies/{}", policy.id);
            self.authed(async |c| c.put(&path, &req).await).await?
        };
        self.bump();
        Ok(saved)
    }

    pub async fn delete_access_policy(&self, policy_id: Uuid) -> Result<()> {
        self.require_server()?;
        let path = format!("/policies/{policy_id}");
        let _: IdResponse = self.authed(async |c| c.delete(&path).await).await?;
        self.bump();
        Ok(())
    }

    /// The org CA public key, as one `TrustedUserCAKeys` line for target hosts.
    pub async fn org_ca_public_key(&self, org_id: OrgId) -> Result<String> {
        self.require_server()?;
        let path = format!("/orgs/{org_id}/ca");
        let r: CaPublicKey = self.authed(async |c| c.get(&path).await).await?;
        Ok(r.public_key)
    }

    /// Ask the server to sign `public_key` (an `authorized_keys` line) for `principal` on `host`.
    pub async fn request_certificate(&self, org_id: OrgId, public_key: &str, principal: &str, host: &str) -> Result<IssuedCertificate> {
        self.require_server()?;
        let path = format!("/orgs/{org_id}/certificates");
        let req = CertificateRequest {
            public_key: public_key.to_string(),
            principal: principal.to_string(),
            host: host.to_string(),
            ttl_secs: None,
        };
        self.authed(async |c| c.post(&path, &req).await).await
    }

    // -- Test-only accessors ---------------------------------------------------------------------

    /// The raw vault key this client holds for `(vault, generation)`.
    #[cfg(feature = "test-util")]
    pub fn debug_vault_key(&self, vault: VaultId, generation: u32) -> Option<SymKey> {
        self.read(|_, s| s.body.vault_key(vault, generation)).ok().flatten()
    }

    /// The current server session token.
    #[cfg(feature = "test-util")]
    pub fn debug_session_token(&self) -> Option<String> {
        self.read(|_, s| s.body.session_token.as_ref().map(|t| t.to_string())).ok().flatten()
    }
}

fn account_of(h: &Header) -> Account {
    Account {
        user_id: h.user_id,
        email: h.email.clone(),
        name: h.name.clone(),
        server_url: h.server_url.clone(),
        key_fingerprint: h.key_fingerprint.clone(),
        totp_enabled: h.totp_enabled,
    }
}

fn decrypted(id: ItemId, i: &LocalItem) -> DecryptedItem {
    DecryptedItem {
        id,
        vault_id: i.vault_id,
        revision: i.revision,
        updated_at: i.updated_at,
        item: i.item.clone(),
    }
}

/// CPU-heavy work (Argon2id) on tokio's blocking pool, off the async workers. The browser has no
/// blocking pool or threads, so there it runs inline.
#[cfg(not(target_arch = "wasm32"))]
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    Ok(tokio::task::spawn_blocking(f).await?)
}

#[cfg(target_arch = "wasm32")]
async fn blocking<T>(f: impl FnOnce() -> T) -> Result<T> {
    Ok(f())
}

fn device_label() -> String {
    format!("Qubit on {}", std::env::consts::OS)
}

/// Extract the invite token from a raw token or a `qubit://invite/...` / `https://.../invite/...`
/// link.
pub fn parse_invite_token(s: &str) -> String {
    let s = s.trim();
    let tail = s.rsplit_once("/invite/").map(|(_, t)| t).unwrap_or(s);
    tail.split(['?', '#', '/']).next().unwrap_or(tail).trim().to_string()
}

fn tracing_warn(msg: &str) {
    eprintln!("qubit-vault: {msg}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast(v: &QubitVault) {
        v.set_kdf_params(KdfParams {
            algorithm: "argon2id".into(),
            memory_kib: 19 * 1024,
            iterations: 2,
            parallelism: 1,
        })
        .unwrap();
    }

    fn host(label: &str) -> VaultItem {
        VaultItem::Host(Host {
            label: label.into(),
            address: "10.0.0.5".into(),
            password: Some("s3cret-password".into()),
            ..Default::default()
        })
    }

    #[test]
    fn invite_token_parsing() {
        assert_eq!(parse_invite_token(" qbi_abc "), "qbi_abc");
        assert_eq!(parse_invite_token("qubit://invite/qbi_abc?server=https://x"), "qbi_abc");
        assert_eq!(parse_invite_token("https://cloud.usequbit.app/invite/qbi_abc"), "qbi_abc");
    }

    #[tokio::test]
    async fn local_account_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let v = QubitVault::open(dir.path().to_path_buf()).unwrap();
        fast(&v);
        assert_eq!(v.state(), VaultState::NoAccount);
        assert!(v.create_local_account("A", "a@example.com", "short").await.is_err());
        let rx = v.changes();
        let kit = v.create_local_account("Alice", "Alice@Example.com", "correct horse battery").await.unwrap();
        assert!(rx.has_changed().unwrap());
        assert!(kit.recovery_key.starts_with("QBT1-"));
        let VaultState::Unlocked(acct) = v.state() else { panic!("not unlocked") };
        assert_eq!(acct.email, "alice@example.com");
        assert!(acct.server_url.is_none());
        assert!(acct.key_fingerprint.starts_with("QBT-"));
        assert!(v.create_local_account("B", "b@example.com", "another password").await.is_err());

        let vault = v.vaults()[0].id;
        let id = v.save_item(vault, None, host("prod")).await.unwrap();
        v.save_item(vault, Some(id), host("prod-2")).await.unwrap();
        assert_eq!(v.item(id).unwrap().revision, 2);
        assert_eq!(v.vaults()[0].item_count, 1);
        assert_eq!(v.sync().await.unwrap().pushed, 0);

        // Nothing readable at rest.
        let raw = std::fs::read_to_string(dir.path().join("vault.json")).unwrap();
        assert!(!raw.contains("s3cret-password") && !raw.contains("prod-2"));

        // Lock / wrong password / unlock.
        v.lock();
        assert!(matches!(v.state(), VaultState::Locked { .. }));
        assert!(v.items().is_empty());
        assert!(v.save_item(vault, None, host("x")).await.is_err());
        assert!(v.unlock("wrong password!").await.unwrap_err().to_string().contains("wrong master password"));
        v.unlock("correct horse battery").await.unwrap();
        assert_eq!(v.items().len(), 1);

        // A fresh process sees the same account, locked.
        let v2 = QubitVault::open(dir.path().to_path_buf()).unwrap();
        fast(&v2);
        assert!(matches!(v2.state(), VaultState::Locked { .. }));
        v2.unlock("correct horse battery").await.unwrap();
        assert_eq!(v2.item(id).unwrap().item.label(), "prod-2");

        // Recover with the recovery key, set a new password.
        v2.lock();
        assert!(v2.recover(None, "alice@example.com", "QBT1-AAAA-BBBB", "new password 123").await.is_err());
        v2.recover(None, "alice@example.com", &kit.recovery_key.to_lowercase(), "new password 123").await.unwrap();
        assert_eq!(v2.items().len(), 1);
        v2.lock();
        assert!(v2.unlock("correct horse battery").await.is_err());
        v2.unlock("new password 123").await.unwrap();

        v2.delete_item(id).await.unwrap();
        assert!(v2.items().is_empty());
        assert!(v2.create_org("Acme").await.is_err(), "orgs need a server");
        assert!(v2.orgs().await.unwrap().is_empty());

        v2.sign_out().await.unwrap();
        assert_eq!(v2.state(), VaultState::NoAccount);
        assert!(!dir.path().join("vault.json").exists());
    }
}
