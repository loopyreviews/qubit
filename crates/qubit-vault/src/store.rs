//! Encrypted local store: one JSON file, `vault.json`, written atomically (temp file + fsync +
//! rename, mode 0600).
//!
//! * `header` is readable while locked: account identity, KDF salt/params, the user key wrapped
//!   by the password-derived `enc_key` and by the recovery key, the encrypted private keys and the
//!   public keys. Everything secret in it is ciphertext.
//! * `body` is XChaCha20-Poly1305 under the user symmetric key (AAD binds the user id): the
//!   session token, vault keys, decrypted items, pending local edits, sync cursors, org cache and
//!   pinned key fingerprints. It is only ever decrypted in memory after unlock.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Utc};
use qubit_model::{ItemId, ItemKind, Org, UserId, VaultId, VaultInfo, VaultItem};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{self, SymKey};
use crate::proto::{KdfParams, PublicKeys, b64d, b64e};

pub const STORE_FILE: &str = "vault.json";
const STORE_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Header {
    pub version: u32,
    pub user_id: UserId,
    pub email: String,
    pub name: String,
    /// Like the email, the small account thumbnail is visible on the locked device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Avatar>,
    pub server_url: Option<String>,
    pub kdf_salt: String,
    pub kdf: KdfParams,
    pub wrapped_user_key: String,
    pub recovery_wrapped_user_key: String,
    pub encrypted_private_keys: String,
    pub public_keys: PublicKeys,
    pub key_fingerprint: String,
    pub totp_enabled: bool,
    pub personal_vault_id: VaultId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Avatar {
    pub version: u64,
    pub png: String,
}

#[derive(Serialize, Deserialize)]
struct StoreFile {
    header: Header,
    body: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredKey {
    pub vault_id: VaultId,
    pub generation: u32,
    pub key: Zeroizing<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalItem {
    pub vault_id: VaultId,
    pub kind: ItemKind,
    /// Last revision known to the server (0 = never pushed). Local-only accounts count locally.
    pub revision: u64,
    pub updated_at: DateTime<Utc>,
    pub item: VaultItem,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub vault_id: VaultId,
    pub kind: ItemKind,
    pub base_revision: u64,
    pub deleted: bool,
    /// Local edit counter value of the latest edit, to detect edits made while a push was in flight.
    pub edit: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Body {
    pub session_token: Option<Zeroizing<String>>,
    pub vaults: Vec<VaultInfo>,
    pub vault_keys: Vec<StoredKey>,
    pub items: BTreeMap<ItemId, LocalItem>,
    pub pending: BTreeMap<ItemId, Pending>,
    pub cursors: BTreeMap<VaultId, u64>,
    pub orgs: Vec<Org>,
    /// TOFU-pinned key fingerprints of users whose keys signed grants to us or we wrapped keys to.
    pub pinned_keys: BTreeMap<UserId, String>,
    pub last_sync: Option<DateTime<Utc>>,
    pub edit_counter: u64,
}

impl Body {
    pub fn vault_key(&self, vault: VaultId, generation: u32) -> Option<SymKey> {
        self.vault_keys
            .iter()
            .find(|k| k.vault_id == vault && k.generation == generation)
            .and_then(|k| SymKey::from_b64(&k.key).ok())
    }

    pub fn put_vault_key(&mut self, vault: VaultId, generation: u32, key: &SymKey) {
        self.vault_keys
            .retain(|k| !(k.vault_id == vault && k.generation == generation));
        self.vault_keys.push(StoredKey {
            vault_id: vault,
            generation,
            key: key.to_b64(),
        });
    }

    /// Forget a vault and everything belonging to it (access revoked).
    pub fn purge_vault(&mut self, vault: VaultId) {
        self.vaults.retain(|v| v.id != vault);
        self.vault_keys.retain(|k| k.vault_id != vault);
        self.items.retain(|_, i| i.vault_id != vault);
        self.pending.retain(|_, p| p.vault_id != vault);
        self.cursors.remove(&vault);
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        if let Some(t) = self.session_token.as_mut() {
            t.zeroize();
        }
    }
}

fn body_aad(user_id: UserId) -> Vec<u8> {
    let mut aad = b"qubit/v1/local-store|".to_vec();
    aad.extend_from_slice(user_id.as_bytes());
    aad
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(STORE_FILE)
}

/// Read the header (and the still-encrypted body) if an account exists.
pub fn load(data_dir: &Path) -> Result<Option<(Header, String)>> {
    let p = path(data_dir);
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", p.display())),
    };
    let f: StoreFile = serde_json::from_slice(&bytes)
        .with_context(|| format!("{} is corrupt", p.display()))?;
    if f.header.version != STORE_VERSION {
        bail!("unsupported vault file version {}", f.header.version);
    }
    Ok(Some((f.header, f.body)))
}

pub fn open_body(header: &Header, user_key: &SymKey, sealed: &str) -> Result<Body> {
    let raw = crypto::open(user_key, &b64d(sealed)?, &body_aad(header.user_id))
        .context("local vault data cannot be decrypted")?;
    serde_json::from_slice(&raw).context("local vault data is corrupt")
}

pub fn seal_body(header: &Header, user_key: &SymKey, body: &Body) -> Result<String> {
    let json = Zeroizing::new(serde_json::to_vec(body)?);
    Ok(b64e(crypto::seal(user_key, &json, &body_aad(header.user_id))))
}

/// Atomically write header + sealed body.
pub fn save(data_dir: &Path, header: &Header, sealed_body: String) -> Result<()> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("cannot create {}", data_dir.display()))?;
    let file = StoreFile {
        header: header.clone(),
        body: sealed_body,
    };
    let json = serde_json::to_vec(&file)?;
    let final_path = path(data_dir);
    let tmp = data_dir.join(format!(".{STORE_FILE}.{}.tmp", std::process::id()));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        f.write_all(&json)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &final_path)
        .with_context(|| format!("cannot replace {}", final_path.display()))?;
    if let Ok(dir) = std::fs::File::open(data_dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub fn new_header_version() -> u32 {
    STORE_VERSION
}

pub fn remove(data_dir: &Path) -> Result<()> {
    match std::fs::remove_file(path(data_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
