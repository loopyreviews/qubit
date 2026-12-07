//! Wire types shared by the vault client and `qubit-server` (JSON over HTTPS, under `/api/v1`).
//!
//! Binary values (keys, ciphertexts, signatures) travel as standard padded base64 strings. The
//! server never receives a plaintext item, a vault key, a user key, the master password or the
//! `enc_key`; everything secret in these types is either a public key, a hash input that is
//! already a derived key (`auth_key`), or ciphertext.

use std::collections::BTreeMap;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use qubit_model::{
    AccessPolicy, AuditEvent, Invite, ItemEnvelope, ItemId, ItemKind, Member, Org, OrgId, Role,
    UserId, VaultId, VaultInfo,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Path prefix of every JSON endpoint.
pub const API_PREFIX: &str = "/api/v1";

/// Encode bytes as standard padded base64 (the encoding used for every binary wire field).
pub fn b64e(bytes: impl AsRef<[u8]>) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decode a standard padded base64 wire field.
pub fn b64d(s: &str) -> anyhow::Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| anyhow::anyhow!("invalid base64: {e}"))
}

/// Normalize an email for lookups (trimmed, lowercase).
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// Body of every non-2xx response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// Stable machine-readable code (see [`codes`]).
    pub error: String,
    /// Human-readable message, safe to show in the UI.
    pub message: String,
}

/// Stable error codes returned in [`ErrorBody::error`].
pub mod codes {
    pub const BAD_REQUEST: &str = "bad_request";
    pub const UNAUTHORIZED: &str = "unauthorized";
    pub const INVALID_CREDENTIALS: &str = "invalid_credentials";
    pub const TOTP_REQUIRED: &str = "totp_required";
    pub const TOTP_INVALID: &str = "totp_invalid";
    pub const FORBIDDEN: &str = "forbidden";
    pub const NOT_FOUND: &str = "not_found";
    pub const CONFLICT: &str = "conflict";
    pub const SIGNUPS_DISABLED: &str = "signups_disabled";
    pub const RATE_LIMITED: &str = "rate_limited";
    pub const LAST_OWNER: &str = "last_owner";
    pub const POLICY_DENIED: &str = "policy_denied";
    /// The organization's plan doesn't cover this (HTTP 402); upgrade to add more members.
    pub const PLAN_REQUIRED: &str = "plan_required";
    /// The server already has accounts; first-run setup is over (HTTP 409).
    pub const SETUP_DONE: &str = "setup_done";
    pub const SETUP_TOKEN_INVALID: &str = "setup_token_invalid";
    pub const EMAIL_NOT_CONFIGURED: &str = "email_not_configured";
    pub const EMAIL_FROM_ENV: &str = "email_from_env";
    pub const EMAIL_FAILED: &str = "email_failed";
    pub const MAGIC_LINK_INVALID: &str = "magic_link_invalid";
    /// A web (email link) session tried something that needs a master-password sign-in (HTTP 403).
    pub const PASSWORD_REQUIRED: &str = "password_required";
    /// Another account already uses that email address (HTTP 409).
    pub const EMAIL_TAKEN: &str = "email_taken";
    /// An email-change link that expired, was used, or never existed.
    pub const EMAIL_LINK_INVALID: &str = "email_link_invalid";
    pub const INTERNAL: &str = "internal";
}

// ---------------------------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------------------------

/// Argon2id cost parameters, stored with each account so they can be raised later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// Always `"argon2id"` today.
    pub algorithm: String,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl KdfParams {
    /// Client default for new accounts: 64 MiB, 3 passes, 4 lanes (Bitwarden's Argon2id default).
    pub fn default_v1() -> Self {
        Self {
            algorithm: "argon2id".into(),
            memory_kib: 64 * 1024,
            iterations: 3,
            parallelism: 4,
        }
    }

    /// Weakest parameters a server or client accepts (OWASP minimum: 19 MiB, 2 passes).
    pub fn is_acceptable(&self) -> bool {
        self.algorithm == "argon2id"
            && self.memory_kib >= 19 * 1024
            && self.memory_kib <= 4 * 1024 * 1024
            && self.iterations >= 2
            && self.iterations <= 64
            && (1..=16).contains(&self.parallelism)
    }
}

/// An account's hybrid public keys (base64). The fingerprint users compare is a hash of all four.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicKeys {
    /// X25519 public key (32 bytes).
    pub kem_x25519: String,
    /// ML-KEM-768 encapsulation key (1184 bytes, FIPS 203).
    pub kem_mlkem768: String,
    /// Ed25519 verifying key (32 bytes).
    pub sig_ed25519: String,
    /// ML-DSA-65 verifying key (1952 bytes, FIPS 204).
    pub sig_mldsa65: String,
}

/// Hybrid signature: valid only if BOTH halves verify.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridSignature {
    pub ed25519: String,
    pub mldsa65: String,
}

/// A vault key for one `key_generation`, wrapped to one recipient's hybrid KEM public key and
/// signed by the granting member (the vault owner for a personal vault, an Owner/Admin for an org
/// vault).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyGrant {
    pub vault_id: VaultId,
    /// Recipient.
    pub user_id: UserId,
    pub key_generation: u32,
    pub granted_by: UserId,
    /// Ephemeral X25519 public key (the X25519 "ciphertext").
    pub kem_ct_x25519: String,
    /// ML-KEM-768 ciphertext.
    pub kem_ct_mlkem768: String,
    /// XChaCha20-Poly1305(nonce || ciphertext) of the 32-byte vault key.
    pub wrapped_key: String,
    pub signature: HybridSignature,
}

/// Public keys of another user, so a client can verify grant signatures and wrap keys to them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserKeys {
    pub user_id: UserId,
    pub email: String,
    pub public_keys: PublicKeys,
}

// ---------------------------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreloginRequest {
    pub email: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreloginResponse {
    pub kdf_salt: String,
    pub kdf: KdfParams,
}

/// A vault being created along with its initial key grants (generation 1).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewVault {
    pub id: VaultId,
    pub name: String,
    pub grants: Vec<KeyGrant>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub user_id: UserId,
    pub email: String,
    pub name: String,
    pub kdf_salt: String,
    pub kdf: KdfParams,
    /// HKDF-derived authentication key (base64). The server stores only an Argon2id hash of it.
    pub auth_key: String,
    /// User symmetric key wrapped by `enc_key`.
    pub wrapped_user_key: String,
    /// User symmetric key wrapped by the recovery key.
    pub recovery_wrapped_user_key: String,
    /// HKDF-derived from the recovery key; proves possession during recovery.
    pub recovery_auth: String,
    pub public_keys: PublicKeys,
    /// Hybrid private keys encrypted under the user symmetric key.
    pub encrypted_private_keys: String,
    pub personal_vault: NewVault,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub auth_key: String,
    #[serde(default)]
    pub totp: Option<String>,
    /// Free-form device label for the session (shown in future session lists).
    #[serde(default)]
    pub device: Option<String>,
}

/// Everything a new device needs to rebuild the account locally.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountBundle {
    pub user_id: UserId,
    pub email: String,
    pub name: String,
    pub kdf_salt: String,
    pub kdf: KdfParams,
    pub wrapped_user_key: String,
    pub recovery_wrapped_user_key: String,
    pub encrypted_private_keys: String,
    pub public_keys: PublicKeys,
    pub totp_enabled: bool,
    pub personal_vault_id: VaultId,
    /// Server administrator (set up the server, manages its email provider).
    #[serde(default)]
    pub is_admin: bool,
    /// The profile picture (`/api/v1/users/<id>/avatar?v=<version>`), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionResponse {
    /// Opaque bearer token (`Authorization: Bearer <token>`).
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub account: AccountBundle,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoverStartRequest {
    pub email: String,
    pub recovery_auth: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoverStartResponse {
    pub user_id: UserId,
    pub recovery_wrapped_user_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoverFinishRequest {
    pub email: String,
    pub recovery_auth: String,
    pub kdf_salt: String,
    pub kdf: KdfParams,
    pub auth_key: String,
    pub wrapped_user_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TotpBeginResponse {
    pub otpauth_url: String,
    pub secret: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TotpConfirmRequest {
    pub code: String,
}

/// `GET /api/v1/server`: what the client can show before signing in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerInfo {
    pub version: String,
    pub signups_allowed: bool,
    pub public_url: Option<String>,
    pub smtp_enabled: bool,
    /// Whether this server bills organizations (Qubit Cloud); self-hosted servers don't.
    #[serde(default)]
    pub billing: bool,
    /// No accounts yet: the first-run setup (web dashboard `/setup`) is waiting.
    #[serde(default)]
    pub setup_needed: bool,
    /// Email sign-in links are available (email configured and the dashboard URL known).
    #[serde(default)]
    pub magic_link: bool,
    /// Where the web dashboard lives.
    #[serde(default)]
    pub web_url: Option<String>,
}

/// `POST /api/v1/auth/magic/start`
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MagicStartRequest {
    pub email: String,
}

/// `POST /api/v1/auth/magic/finish`
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MagicFinishRequest {
    pub token: String,
    #[serde(default)]
    pub totp: Option<String>,
}

/// `POST /api/v1/setup/check`
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetupCheckRequest {
    pub token: String,
}

// ---------------------------------------------------------------------------------------------
// Sync
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountSummary {
    pub user_id: UserId,
    pub email: String,
    pub name: String,
    pub totp_enabled: bool,
}

/// `GET /api/v1/sync/state`: the account's view of orgs, vaults and keys.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncState {
    pub account: AccountSummary,
    pub orgs: Vec<Org>,
    /// Vaults the caller can read: the personal vault and every vault of each org where the caller
    /// is a confirmed member. `item_count` is the server's count of live items.
    pub vaults: Vec<VaultInfo>,
    /// Key grants addressed to the caller, for every generation still referenced.
    pub grants: Vec<KeyGrant>,
    /// Public keys of every user who signed one of `grants`.
    pub users: Vec<UserKeys>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PullRequest {
    /// Per-vault cursor: return only items whose `seq` is greater. Missing vault = from zero.
    pub cursors: BTreeMap<VaultId, u64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PulledItem {
    /// Server change sequence number (monotonic across the whole server).
    pub seq: u64,
    pub envelope: ItemEnvelope,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PullResponse {
    /// Ordered by `seq`.
    pub items: Vec<PulledItem>,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItemChange {
    pub id: ItemId,
    pub vault_id: VaultId,
    pub kind: ItemKind,
    /// Revision this edit was based on (0 for a new item). Stale = conflict.
    pub base_revision: u64,
    pub key_generation: u32,
    /// Empty for a deletion.
    pub ciphertext: String,
    pub deleted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PushRequest {
    pub changes: Vec<ItemChange>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PushConflict {
    pub id: ItemId,
    /// `stale_revision`, `stale_key_generation`, `forbidden` or `unknown_vault`.
    pub reason: String,
    /// The server's current version, when there is one.
    pub current: Option<ItemEnvelope>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PushResponse {
    pub accepted: Vec<PulledItem>,
    pub conflicts: Vec<PushConflict>,
}

// ---------------------------------------------------------------------------------------------
// Orgs
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateOrgRequest {
    pub id: OrgId,
    pub name: String,
    /// The default shared vault, with a grant to the creator.
    pub vault: NewVault,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateVaultRequest {
    /// Must carry a grant for every confirmed member.
    pub vault: NewVault,
}

/// A member plus the public keys the admin client wraps vault keys to. Clients recompute the
/// fingerprint from `public_keys` instead of trusting `member.key_fingerprint`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemberWithKeys {
    pub member: Member,
    pub public_keys: PublicKeys,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InviteRequest {
    pub email: String,
    pub role: Role,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InviteResponse {
    pub invite: Invite,
    /// `https://<QUBIT_PUBLIC_URL>/invite/<token>` when the server knows its public URL.
    pub link: Option<String>,
    /// Whether the server emailed the invite (SMTP configured).
    pub emailed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AcceptInviteRequest {
    pub token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConfirmMemberRequest {
    /// One grant per org vault, at the vault's current key generation.
    pub grants: Vec<KeyGrant>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetRoleRequest {
    pub role: Role,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RotatedItem {
    pub id: ItemId,
    /// Re-encrypted under the new generation's key.
    pub ciphertext: String,
}

/// Key rotation of one vault: generation `new_generation` = current + 1, grants to every
/// remaining confirmed member, and every live item re-encrypted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VaultRotation {
    pub vault_id: VaultId,
    pub new_generation: u32,
    pub grants: Vec<KeyGrant>,
    pub items: Vec<RotatedItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RemoveMemberRequest {
    /// Required (one per org vault) when the removed member was confirmed; empty otherwise.
    pub rotations: Vec<VaultRotation>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditPage {
    pub events: Vec<AuditEvent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavePolicyRequest {
    pub policy: AccessPolicy,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaPublicKey {
    /// One `TrustedUserCAKeys` line (`ssh-ed25519 AAAA... qubit-ca-<org>`).
    pub public_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CertificateRequest {
    /// `authorized_keys` line of the key to certify.
    pub public_key: String,
    pub principal: String,
    pub host: String,
    /// Requested lifetime; capped by the matching policy. `None` = the policy maximum.
    #[serde(default)]
    pub ttl_secs: Option<u32>,
}

/// Generic `{ "ok": true }` response.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OkResponse {
    pub ok: bool,
}

/// `{ "id": ... }` response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IdResponse {
    pub id: Uuid,
}
