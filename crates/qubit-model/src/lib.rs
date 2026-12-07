//! Plain data types shared by every part of Qubit's SSH and vault stack.
//!
//! This crate is the contract between the GPUI app (`qubit-app`), the end-to-end encrypted
//! vault client (`qubit-vault`), the SSH engine (`qubit-ssh`) and the self-hostable sync server
//! (`qubit-server`). It holds no crypto, no I/O and no async code, so every other crate can depend
//! on it without pulling anything heavy in.
//!
//! Plaintext item types (`VaultItem` and friends) only ever exist on a client after decryption.
//! The server sees them as opaque ciphertext; it only sees the metadata in `ItemEnvelope`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type ItemId = Uuid;
pub type VaultId = Uuid;
pub type OrgId = Uuid;
pub type UserId = Uuid;

// ---------------------------------------------------------------------------------------------
// Vault items (plaintext, client side only)
// ---------------------------------------------------------------------------------------------

/// One decrypted vault entry. Serialized to JSON, then encrypted as a whole before it leaves the
/// device, so adding fields here never needs a server change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VaultItem {
    Host(Host),
    Group(HostGroup),
    Identity(Identity),
    SshKey(SshKey),
    Snippet(Snippet),
    PortForward(PortForward),
    KnownHost(KnownHost),
}

impl VaultItem {
    pub fn kind(&self) -> ItemKind {
        match self {
            VaultItem::Host(_) => ItemKind::Host,
            VaultItem::Group(_) => ItemKind::Group,
            VaultItem::Identity(_) => ItemKind::Identity,
            VaultItem::SshKey(_) => ItemKind::SshKey,
            VaultItem::Snippet(_) => ItemKind::Snippet,
            VaultItem::PortForward(_) => ItemKind::PortForward,
            VaultItem::KnownHost(_) => ItemKind::KnownHost,
        }
    }

    /// Human label used in lists and search.
    pub fn label(&self) -> &str {
        match self {
            VaultItem::Host(h) => &h.label,
            VaultItem::Group(g) => &g.name,
            VaultItem::Identity(i) => &i.label,
            VaultItem::SshKey(k) => &k.label,
            VaultItem::Snippet(s) => &s.label,
            VaultItem::PortForward(p) => &p.label,
            VaultItem::KnownHost(k) => &k.host,
        }
    }
}

/// Item kind. Stored unencrypted in `ItemEnvelope` so a client can filter before decrypting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Host,
    Group,
    Identity,
    SshKey,
    Snippet,
    PortForward,
    KnownHost,
}

impl ItemKind {
    pub const ALL: [ItemKind; 7] = [
        ItemKind::Host,
        ItemKind::Group,
        ItemKind::Identity,
        ItemKind::SshKey,
        ItemKind::Snippet,
        ItemKind::PortForward,
        ItemKind::KnownHost,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Host => "host",
            ItemKind::Group => "group",
            ItemKind::Identity => "identity",
            ItemKind::SshKey => "ssh_key",
            ItemKind::Snippet => "snippet",
            ItemKind::PortForward => "port_forward",
            ItemKind::KnownHost => "known_host",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// An SSH host entry, the equivalent of a Termius host or an `~/.ssh/config` `Host` block.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub label: String,
    pub address: String,
    pub port: u16,
    /// Username used when `identity` is `None` or the identity has no username.
    pub username: String,
    /// Password stored directly on the host (Termius allows this). Prefer an `Identity`.
    pub password: Option<String>,
    /// `Identity` item that supplies username / password / key.
    pub identity: Option<ItemId>,
    /// `SshKey` item to authenticate with, when no identity is set.
    pub key: Option<ItemId>,
    /// `HostGroup` this host belongs to (inherits its defaults).
    pub group: Option<ItemId>,
    /// Another `Host` to tunnel through (ProxyJump).
    pub jump_host: Option<ItemId>,
    pub tags: Vec<String>,
    /// `Snippet` run right after the shell opens.
    pub startup_snippet: Option<ItemId>,
    pub env: Vec<(String, String)>,
    pub agent_forwarding: bool,
    /// Seconds between keepalives; 0 disables them.
    pub keepalive_secs: u32,
    /// Accent color (hex, e.g. `#7c5cff`): the fill of the host's squircle icon.
    pub color: Option<String>,
    /// Icon drawn in the host's squircle (an icon name such as `database`); `None` uses the OS glyph.
    pub icon: Option<String>,
    /// Detected or chosen OS, used for the host icon (`ubuntu`, `debian`, `macos`, `linux`, ...).
    pub os: Option<String>,
    pub notes: String,
    /// When set, connections ask the org server for a short-lived SSH certificate (see
    /// `CertRequest`) instead of using a stored key.
    pub use_org_certificate: bool,
}

impl Host {
    pub fn effective_port(&self) -> u16 {
        if self.port == 0 { 22 } else { self.port }
    }
}

/// A folder of hosts. Hosts inherit unset fields (username, identity, jump host) from it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostGroup {
    pub name: String,
    pub parent: Option<ItemId>,
    pub username: Option<String>,
    pub identity: Option<ItemId>,
    pub jump_host: Option<ItemId>,
    pub color: Option<String>,
}

/// Reusable credentials: a username plus a password and/or key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub label: String,
    pub username: String,
    pub password: Option<String>,
    pub key: Option<ItemId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAlgorithm {
    #[default]
    Ed25519,
    EcdsaP256,
    EcdsaP384,
    Rsa4096,
}

impl KeyAlgorithm {
    pub fn label(self) -> &'static str {
        match self {
            KeyAlgorithm::Ed25519 => "ED25519",
            KeyAlgorithm::EcdsaP256 => "ECDSA P-256",
            KeyAlgorithm::EcdsaP384 => "ECDSA P-384",
            KeyAlgorithm::Rsa4096 => "RSA 4096",
        }
    }
}

/// An SSH key pair kept in the vault.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshKey {
    pub label: String,
    pub algorithm: KeyAlgorithm,
    /// OpenSSH private key (`-----BEGIN OPENSSH PRIVATE KEY-----`).
    pub private_key: String,
    /// Passphrase protecting `private_key`, if any.
    pub passphrase: Option<String>,
    /// `authorized_keys` line.
    pub public_key: String,
    /// Optional OpenSSH certificate (`*-cert.pub` contents) issued for this key.
    pub certificate: Option<String>,
    /// `SHA256:...` fingerprint.
    pub fingerprint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub label: String,
    pub script: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardKind {
    /// `-L`: listen locally, forward through the host to `remote_host:remote_port`.
    #[default]
    Local,
    /// `-R`: listen on the host, forward back to `remote_host:remote_port` from this machine.
    Remote,
    /// `-D`: local SOCKS5 proxy through the host.
    Dynamic,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortForward {
    pub label: String,
    pub kind: ForwardKind,
    /// The SSH `Host` item the tunnel goes through.
    pub host: Option<ItemId>,
    pub bind_address: String,
    pub bind_port: u16,
    /// Destination (ignored for `Dynamic`).
    pub remote_host: String,
    pub remote_port: u16,
    pub auto_start: bool,
}

/// A trusted server host key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownHost {
    /// `host` or `[host]:port`, as in `known_hosts`.
    pub host: String,
    /// e.g. `ssh-ed25519`.
    pub key_type: String,
    /// Base64 public key blob.
    pub public_key: String,
    /// `SHA256:...`.
    pub fingerprint: String,
    pub added_at: Option<DateTime<Utc>>,
}

/// A decrypted item together with its envelope metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecryptedItem {
    pub id: ItemId,
    pub vault_id: VaultId,
    pub revision: u64,
    pub updated_at: DateTime<Utc>,
    pub item: VaultItem,
}

// ---------------------------------------------------------------------------------------------
// Encrypted envelopes (what the server stores)
// ---------------------------------------------------------------------------------------------

/// Server-visible metadata plus ciphertext for one item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemEnvelope {
    pub id: ItemId,
    pub vault_id: VaultId,
    pub kind: ItemKind,
    /// Monotonic per item; the server rejects writes whose `base_revision` is stale.
    pub revision: u64,
    /// Which generation of the vault key encrypted this item (bumps on key rotation).
    pub key_generation: u32,
    /// Base64 (standard, padded) of the AEAD ciphertext, nonce included.
    pub ciphertext: String,
    pub deleted: bool,
    pub updated_at: DateTime<Utc>,
    pub updated_by: UserId,
}

// ---------------------------------------------------------------------------------------------
// Accounts, organizations and vaults
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Admin,
    Member,
    ReadOnly,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Owner => "Owner",
            Role::Admin => "Admin",
            Role::Member => "Member",
            Role::ReadOnly => "Read only",
        }
    }
    pub fn can_manage_members(self) -> bool {
        matches!(self, Role::Owner | Role::Admin)
    }
    pub fn can_write(self) -> bool {
        !matches!(self, Role::ReadOnly)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub user_id: UserId,
    pub email: String,
    pub name: String,
    /// `None` for a local-only account that never talks to a server.
    pub server_url: Option<String>,
    /// Short, human-comparable fingerprint of the account's hybrid public keys.
    pub key_fingerprint: String,
    pub totp_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Org {
    pub id: OrgId,
    pub name: String,
    pub my_role: Role,
    pub member_count: u32,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub user_id: UserId,
    pub email: String,
    pub name: String,
    pub role: Role,
    pub status: MemberStatus,
    pub key_fingerprint: String,
    pub joined_at: DateTime<Utc>,
    /// The profile picture (`/api/v1/users/<id>/avatar?v=<version>`), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

/// Joining is two-step, as in Bitwarden: the invitee accepts (uploading nothing new; the server
/// already has their public keys), then an Owner/Admin client wraps the org vault keys to the
/// invitee's public keys after the admin has compared the key fingerprint. Until then the member
/// can see the org but decrypt nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberStatus {
    /// Accepted the invite; waiting for an admin to confirm and share the vault keys.
    Accepted,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultOwner {
    /// The signed-in user's private vault.
    Personal,
    Org(OrgId),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VaultInfo {
    pub id: VaultId,
    pub name: String,
    pub owner: VaultOwner,
    pub key_generation: u32,
    pub item_count: u32,
    /// Role of the signed-in user on this vault (Owner for a personal vault).
    pub my_role: Role,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub id: Uuid,
    pub org_id: OrgId,
    pub org_name: String,
    pub email: String,
    pub role: Role,
    /// Shareable token the invitee pastes (or opens as a `qubit://invite/<token>` link).
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub accepted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: Uuid,
    pub org_id: Option<OrgId>,
    pub actor_email: String,
    /// e.g. `member.invited`, `vault.key_rotated`, `ssh_cert.issued`, `item.updated`.
    pub action: String,
    pub target: String,
    pub ip: Option<String>,
    pub at: DateTime<Utc>,
}

/// Material shown once after creating an account: the only way back in if the master password
/// is lost. Never stored or sent anywhere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecoveryKit {
    pub email: String,
    /// Grouped base32, e.g. `QBT1-ABCD-EFGH-...`.
    pub recovery_key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub pulled: u32,
    pub pushed: u32,
    pub conflicts: u32,
    pub at: Option<DateTime<Utc>>,
}

/// Where the vault service currently stands.
#[derive(Clone, Debug, PartialEq)]
pub enum VaultState {
    /// No account on this machine yet: show onboarding (local-only, sign up, sign in).
    NoAccount,
    /// An account exists but its keys are not in memory: show the unlock screen.
    Locked { email: String, server_url: Option<String> },
    Unlocked(Account),
}

// ---------------------------------------------------------------------------------------------
// Org SSH certificate authority
// ---------------------------------------------------------------------------------------------

/// Who may get a certificate for which login names, set by org admins.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccessPolicy {
    pub id: Uuid,
    pub org_id: OrgId,
    pub name: String,
    /// Roles this policy applies to.
    pub roles: Vec<Role>,
    /// Unix login names the certificate is valid for (OpenSSH principals).
    pub principals: Vec<String>,
    /// Host patterns (`*.prod.example.com`, `10.0.*`) the certificate is scoped to; empty = any.
    pub host_patterns: Vec<String>,
    pub max_ttl_secs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IssuedCertificate {
    /// OpenSSH certificate line (`ssh-ed25519-cert-v01@openssh.com AAAA...`).
    pub certificate: String,
    pub principals: Vec<String>,
    pub valid_after: DateTime<Utc>,
    pub valid_before: DateTime<Utc>,
    pub serial: u64,
}

// ---------------------------------------------------------------------------------------------
// SSH sessions
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshStatus {
    Resolving,
    Connecting,
    /// Waiting for the user to trust (or reject) a host key.
    VerifyingHostKey,
    Authenticating,
    Connected,
    Disconnected(String),
}

impl SshStatus {
    pub fn label(&self) -> &str {
        match self {
            SshStatus::Resolving => "Resolving",
            SshStatus::Connecting => "Connecting",
            SshStatus::VerifyingHostKey => "Verifying host key",
            SshStatus::Authenticating => "Authenticating",
            SshStatus::Connected => "Connected",
            SshStatus::Disconnected(_) => "Disconnected",
        }
    }
}

/// A host key presented by a server that is not yet trusted (or does not match).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyInfo {
    /// `host` or `[host]:port`.
    pub host: String,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint: String,
    /// The previously trusted fingerprint when the key CHANGED (possible MITM).
    pub previous_fingerprint: Option<String>,
}

/// One entry of a remote directory listing (SFTP).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<DateTime<Utc>>,
    /// e.g. `drwxr-xr-x`.
    pub permissions: String,
}
