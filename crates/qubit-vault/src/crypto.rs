//! Cryptographic primitives of the Qubit vault.
//!
//! * Password KDF: Argon2id (RFC 9106) with a random per-account salt and stored cost parameters.
//! * Key split: HKDF-SHA-256 turns the Argon2id output into an `auth_key` (sent to the server,
//!   which stores only an Argon2id hash of it) and an `enc_key` (never leaves the device).
//! * Symmetric encryption: XChaCha20-Poly1305 with a random 192-bit nonce and context-binding AAD.
//! * Hybrid KEM: X25519 + ML-KEM-768 (FIPS 203), combined X-Wing style:
//!   `SHA3-256(label || ss_mlkem || ss_x25519 || ct_x25519 || pk_x25519)`.
//! * Hybrid signatures: Ed25519 + ML-DSA-65 (FIPS 204); a signature is valid only if both verify.
//!
//! "Hybrid" means an attacker must break BOTH the classical and the post-quantum half: the
//! construction stays secure if either one holds. Every secret lives in a zeroize-on-drop type.

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use ml_dsa::{ExpandedSigningKey, MlDsa65};
use ml_kem::{Decapsulate, KeyExport, MlKem768};
use qubit_model::{ItemEnvelope, ItemId, ItemKind, UserId, VaultId, VaultItem};
use sha2::{Digest as _, Sha256};
use sha3::Sha3_256;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::proto::{HybridSignature, KdfParams, KeyGrant, PublicKeys, b64d, b64e};

/// Length of every symmetric key (256 bits).
pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

const HKDF_SPLIT_SALT: &[u8] = b"qubit/v1/master-key-split";
const INFO_AUTH: &[u8] = b"qubit/v1/auth-key";
const INFO_ENC: &[u8] = b"qubit/v1/enc-key";
const INFO_RECOVERY_WRAP: &[u8] = b"qubit/v1/recovery-wrap";
const INFO_RECOVERY_AUTH: &[u8] = b"qubit/v1/recovery-auth";
const INFO_GRANT_WRAP: &[u8] = b"qubit/v1/grant-wrap";
const KEM_LABEL: &[u8] = b"qubit/v1/hybrid-kem/x25519+mlkem768";
const SIG_CONTEXT_GRANT: &[u8] = b"qubit/v1/key-grant";
const FINGERPRINT_LABEL: &[u8] = b"qubit/v1/fingerprint";

// ---------------------------------------------------------------------------------------------
// Randomness and helpers
// ---------------------------------------------------------------------------------------------

/// Fill `buf` from the thread-local CSPRNG (ChaCha12, seeded and periodically reseeded from the OS).
pub fn fill_random(buf: &mut [u8]) {
    rand::fill(buf);
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    fill_random(&mut b);
    b
}

pub fn random_u64() -> u64 {
    u64::from_le_bytes(random_bytes::<8>())
}

/// Constant-time byte comparison (length is not secret).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key).expect("HMAC takes any key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn hkdf_expand(ikm: &[u8], salt: Option<&[u8]>, info: &[u8]) -> SymKey {
    let hk = Hkdf::<Sha256>::new(salt, ikm);
    let mut out = [0u8; KEY_LEN];
    hk.expand(info, &mut out).expect("32 bytes is a valid HKDF length");
    let k = SymKey(out);
    out.zeroize();
    k
}

// ---------------------------------------------------------------------------------------------
// Symmetric keys and AEAD
// ---------------------------------------------------------------------------------------------

/// A 256-bit symmetric key, wiped from memory on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
pub struct SymKey([u8; KEY_LEN]);

impl std::fmt::Debug for SymKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SymKey(<redacted>)")
    }
}

impl SymKey {
    pub fn random() -> Self {
        let mut k = [0u8; KEY_LEN];
        fill_random(&mut k);
        Self(k)
    }

    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() == KEY_LEN, "key must be {KEY_LEN} bytes");
        let mut k = [0u8; KEY_LEN];
        k.copy_from_slice(bytes);
        Ok(Self(k))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Base64 of the key (only for encrypted-at-rest containers and test tooling).
    pub fn to_b64(&self) -> Zeroizing<String> {
        Zeroizing::new(b64e(self.0))
    }

    pub fn from_b64(s: &str) -> Result<Self> {
        let bytes = Zeroizing::new(b64d(s)?);
        Self::from_slice(&bytes)
    }
}

/// XChaCha20-Poly1305 encrypt. Output: `nonce (24) || ciphertext || tag (16)`.
pub fn seal(key: &SymKey, plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let nonce_bytes = random_bytes::<NONCE_LEN>();
    let nonce = XNonce::from(nonce_bytes);
    let ct = cipher
        .encrypt(&nonce, Payload { msg: plaintext, aad })
        .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    out
}

/// XChaCha20-Poly1305 decrypt of `nonce || ciphertext || tag`. Fails on any tampering, a wrong
/// key or a wrong AAD.
pub fn open(key: &SymKey, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(sealed.len() >= NONCE_LEN + TAG_LEN, "ciphertext too short");
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let nonce = XNonce::try_from(nonce).map_err(|_| anyhow!("bad nonce"))?;
    cipher
        .decrypt(&nonce, Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("decryption failed (wrong key or tampered data)"))
}

// ---------------------------------------------------------------------------------------------
// Master password -> keys
// ---------------------------------------------------------------------------------------------

/// Argon2id(password, salt, params) -> 32-byte master key.
pub fn derive_master_key(password: &str, salt: &[u8], params: &KdfParams) -> Result<SymKey> {
    ensure!(params.algorithm == "argon2id", "unsupported KDF {}", params.algorithm);
    ensure!(salt.len() >= 16, "KDF salt too short");
    let p = argon2::Params::new(
        params.memory_kib,
        params.iterations,
        params.parallelism,
        Some(KEY_LEN),
    )
    .map_err(|e| anyhow!("invalid Argon2 parameters: {e}"))?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p);
    let mut out = [0u8; KEY_LEN];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| anyhow!("Argon2id failed: {e}"))?;
    let k = SymKey(out);
    out.zeroize();
    Ok(k)
}

/// The two keys derived from the master key.
pub struct MasterKeys {
    /// Proves knowledge of the password to the server. The server stores an Argon2id hash of it.
    pub auth_key: SymKey,
    /// Wraps the user symmetric key. Never leaves the device.
    pub enc_key: SymKey,
}

pub fn split_master_key(master: &SymKey) -> MasterKeys {
    MasterKeys {
        auth_key: hkdf_expand(master.as_bytes(), Some(HKDF_SPLIT_SALT), INFO_AUTH),
        enc_key: hkdf_expand(master.as_bytes(), Some(HKDF_SPLIT_SALT), INFO_ENC),
    }
}

/// Password -> (auth_key, enc_key) in one step.
pub fn derive_password_keys(password: &str, salt: &[u8], params: &KdfParams) -> Result<MasterKeys> {
    Ok(split_master_key(&derive_master_key(password, salt, params)?))
}

fn user_key_aad(user_id: UserId, recovery: bool) -> Vec<u8> {
    let mut aad = if recovery {
        b"qubit/v1/user-key/recovery|".to_vec()
    } else {
        b"qubit/v1/user-key/password|".to_vec()
    };
    aad.extend_from_slice(user_id.as_bytes());
    aad
}

pub fn wrap_user_key(enc_key: &SymKey, user_id: UserId, user_key: &SymKey) -> Vec<u8> {
    seal(enc_key, user_key.as_bytes(), &user_key_aad(user_id, false))
}

pub fn unwrap_user_key(enc_key: &SymKey, user_id: UserId, wrapped: &[u8]) -> Result<SymKey> {
    let raw = open(enc_key, wrapped, &user_key_aad(user_id, false))?;
    SymKey::from_slice(&raw)
}

// ---------------------------------------------------------------------------------------------
// Recovery key
// ---------------------------------------------------------------------------------------------

const RECOVERY_PREFIX: &str = "QBT1";
const RECOVERY_CHECKSUM_LEN: usize = 3;

/// The 256-bit recovery key shown once in the `RecoveryKit`.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct RecoveryKey(SymKey);

impl RecoveryKey {
    pub fn generate() -> Self {
        Self(SymKey::random())
    }

    /// `QBT1-XXXX-XXXX-...`: base32 (RFC 4648, no padding) of the key plus a 3-byte SHA-256
    /// checksum, in 14 groups of 4 characters.
    pub fn display(&self) -> String {
        let mut raw = Zeroizing::new(Vec::with_capacity(KEY_LEN + RECOVERY_CHECKSUM_LEN));
        raw.extend_from_slice(self.0.as_bytes());
        raw.extend_from_slice(&sha256(self.0.as_bytes())[..RECOVERY_CHECKSUM_LEN]);
        let encoded = Zeroizing::new(data_encoding::BASE32_NOPAD.encode(&raw));
        let mut out = String::from(RECOVERY_PREFIX);
        for chunk in encoded.as_bytes().chunks(4) {
            out.push('-');
            out.push_str(std::str::from_utf8(chunk).expect("base32 is ASCII"));
        }
        out
    }

    /// Parse a recovery key, tolerating case, spaces and missing dashes. Rejects typos via the
    /// checksum.
    pub fn parse(s: &str) -> Result<Self> {
        let cleaned: Zeroizing<String> = Zeroizing::new(
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_uppercase())
                .collect(),
        );
        let body = cleaned
            .strip_prefix(RECOVERY_PREFIX)
            .ok_or_else(|| anyhow!("recovery key must start with {RECOVERY_PREFIX}-"))?;
        let raw = Zeroizing::new(
            data_encoding::BASE32_NOPAD
                .decode(body.as_bytes())
                .map_err(|_| anyhow!("recovery key is not valid base32"))?,
        );
        ensure!(
            raw.len() == KEY_LEN + RECOVERY_CHECKSUM_LEN,
            "recovery key has the wrong length"
        );
        let (key, check) = raw.split_at(KEY_LEN);
        ensure!(
            ct_eq(&sha256(key)[..RECOVERY_CHECKSUM_LEN], check),
            "recovery key checksum mismatch (typo?)"
        );
        Ok(Self(SymKey::from_slice(key)?))
    }

    fn wrap_key(&self) -> SymKey {
        hkdf_expand(self.0.as_bytes(), None, INFO_RECOVERY_WRAP)
    }

    /// Sent to the server (which stores only a hash) to prove possession during recovery.
    pub fn auth_token(&self) -> SymKey {
        hkdf_expand(self.0.as_bytes(), None, INFO_RECOVERY_AUTH)
    }

    pub fn wrap_user_key(&self, user_id: UserId, user_key: &SymKey) -> Vec<u8> {
        seal(&self.wrap_key(), user_key.as_bytes(), &user_key_aad(user_id, true))
    }

    pub fn unwrap_user_key(&self, user_id: UserId, wrapped: &[u8]) -> Result<SymKey> {
        let raw = open(&self.wrap_key(), wrapped, &user_key_aad(user_id, true))
            .context("recovery key does not match this account")?;
        SymKey::from_slice(&raw)
    }
}

// ---------------------------------------------------------------------------------------------
// Account key pairs (hybrid KEM + hybrid signatures)
// ---------------------------------------------------------------------------------------------

const X25519_LEN: usize = 32;
const MLKEM_SEED_LEN: usize = 64;
const ED25519_LEN: usize = 32;
const MLDSA_SEED_LEN: usize = 32;
const SECRET_BUNDLE_LEN: usize = X25519_LEN + MLKEM_SEED_LEN + ED25519_LEN + MLDSA_SEED_LEN;

/// An account's private keys, kept as seeds (wiped on drop) and expanded on use.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct AccountKeys {
    x25519: [u8; X25519_LEN],
    mlkem_seed: [u8; MLKEM_SEED_LEN],
    ed25519: [u8; ED25519_LEN],
    mldsa_seed: [u8; MLDSA_SEED_LEN],
}

impl std::fmt::Debug for AccountKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountKeys(<redacted>)")
    }
}

impl AccountKeys {
    pub fn generate() -> Self {
        Self {
            x25519: random_bytes(),
            mlkem_seed: random_bytes(),
            ed25519: random_bytes(),
            mldsa_seed: random_bytes(),
        }
    }

    fn mlkem_dk(&self) -> ml_kem::DecapsulationKey<MlKem768> {
        ml_kem::DecapsulationKey::<MlKem768>::from_seed(ml_kem::Seed::from(self.mlkem_seed))
    }

    fn mldsa_sk(&self) -> ExpandedSigningKey<MlDsa65> {
        ExpandedSigningKey::<MlDsa65>::from_seed(&ml_dsa::Seed::from(self.mldsa_seed))
    }

    fn ed25519_sk(&self) -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&self.ed25519)
    }

    fn x25519_sk(&self) -> x25519_dalek::StaticSecret {
        x25519_dalek::StaticSecret::from(self.x25519)
    }

    pub fn public_keys(&self) -> PublicKeys {
        let x_pk = x25519_dalek::PublicKey::from(&self.x25519_sk());
        let ek = self.mlkem_dk().encapsulation_key().to_bytes();
        let ed_pk = self.ed25519_sk().verifying_key();
        let dsa_pk = self.mldsa_sk().verifying_key().encode();
        PublicKeys {
            kem_x25519: b64e(x_pk.as_bytes()),
            kem_mlkem768: b64e(ek.as_slice()),
            sig_ed25519: b64e(ed_pk.as_bytes()),
            sig_mldsa65: b64e(dsa_pk.as_slice()),
        }
    }

    pub fn to_secret_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut v = Zeroizing::new(Vec::with_capacity(SECRET_BUNDLE_LEN));
        v.extend_from_slice(&self.x25519);
        v.extend_from_slice(&self.mlkem_seed);
        v.extend_from_slice(&self.ed25519);
        v.extend_from_slice(&self.mldsa_seed);
        v
    }

    pub fn from_secret_bytes(b: &[u8]) -> Result<Self> {
        ensure!(b.len() == SECRET_BUNDLE_LEN, "bad private key bundle length");
        let mut k = Self {
            x25519: [0; X25519_LEN],
            mlkem_seed: [0; MLKEM_SEED_LEN],
            ed25519: [0; ED25519_LEN],
            mldsa_seed: [0; MLDSA_SEED_LEN],
        };
        let (a, rest) = b.split_at(X25519_LEN);
        let (m, rest) = rest.split_at(MLKEM_SEED_LEN);
        let (e, d) = rest.split_at(ED25519_LEN);
        k.x25519.copy_from_slice(a);
        k.mlkem_seed.copy_from_slice(m);
        k.ed25519.copy_from_slice(e);
        k.mldsa_seed.copy_from_slice(d);
        Ok(k)
    }

    /// Encrypt the private keys under the user symmetric key (bound to the user id).
    pub fn encrypt(&self, user_key: &SymKey, user_id: UserId) -> Vec<u8> {
        seal(user_key, &self.to_secret_bytes(), &private_keys_aad(user_id))
    }

    pub fn decrypt(user_key: &SymKey, user_id: UserId, sealed: &[u8]) -> Result<Self> {
        let raw = open(user_key, sealed, &private_keys_aad(user_id))?;
        Self::from_secret_bytes(&raw)
    }
}

fn private_keys_aad(user_id: UserId) -> Vec<u8> {
    let mut aad = b"qubit/v1/private-keys|".to_vec();
    aad.extend_from_slice(user_id.as_bytes());
    aad
}

/// Decoded, validated public keys.
pub struct DecodedPublicKeys {
    x25519: x25519_dalek::PublicKey,
    mlkem: ml_kem::EncapsulationKey<MlKem768>,
    ed25519: ed25519_dalek::VerifyingKey,
    mldsa: ml_dsa::VerifyingKey<MlDsa65>,
    raw: [Vec<u8>; 4],
}

pub fn decode_public_keys(pk: &PublicKeys) -> Result<DecodedPublicKeys> {
    let x = b64d(&pk.kem_x25519)?;
    let m = b64d(&pk.kem_mlkem768)?;
    let e = b64d(&pk.sig_ed25519)?;
    let d = b64d(&pk.sig_mldsa65)?;
    let x_arr: [u8; 32] = x.as_slice().try_into().map_err(|_| anyhow!("bad X25519 key"))?;
    let ek_arr = ml_kem::Key::<ml_kem::EncapsulationKey<MlKem768>>::try_from(m.as_slice())
        .map_err(|_| anyhow!("bad ML-KEM-768 key length"))?;
    let mlkem = ml_kem::EncapsulationKey::<MlKem768>::new(&ek_arr)
        .map_err(|_| anyhow!("invalid ML-KEM-768 key"))?;
    let e_arr: [u8; 32] = e.as_slice().try_into().map_err(|_| anyhow!("bad Ed25519 key"))?;
    let ed25519 =
        ed25519_dalek::VerifyingKey::from_bytes(&e_arr).map_err(|_| anyhow!("invalid Ed25519 key"))?;
    ensure!(!ed25519.is_weak(), "weak Ed25519 key");
    let d_arr = ml_dsa::EncodedVerifyingKey::<MlDsa65>::try_from(d.as_slice())
        .map_err(|_| anyhow!("bad ML-DSA-65 key length"))?;
    let mldsa = ml_dsa::VerifyingKey::<MlDsa65>::decode(&d_arr);
    Ok(DecodedPublicKeys {
        x25519: x25519_dalek::PublicKey::from(x_arr),
        mlkem,
        ed25519,
        mldsa,
        raw: [x, m, e, d],
    })
}

/// Short, human-comparable fingerprint of all four public keys: `QBT-XXXX-XXXX-XXXX-XXXX-XXXX`
/// (80 bits of SHA-256, uppercase hex).
pub fn key_fingerprint(pk: &PublicKeys) -> Result<String> {
    let d = decode_public_keys(pk)?;
    let mut h = Sha256::new();
    h.update(FINGERPRINT_LABEL);
    for part in &d.raw {
        h.update((part.len() as u32).to_be_bytes());
        h.update(part);
    }
    let digest = h.finalize();
    let hex: String = digest[..10].iter().map(|b| format!("{b:02X}")).collect();
    let groups: Vec<&str> = (0..5).map(|i| &hex[i * 4..i * 4 + 4]).collect();
    Ok(format!("QBT-{}", groups.join("-")))
}

/// Normalize a fingerprint someone typed or pasted (case, spaces) for comparison.
pub fn normalize_fingerprint(fp: &str) -> String {
    fp.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Hybrid KEM
// ---------------------------------------------------------------------------------------------

/// Hybrid KEM ciphertext: the ephemeral X25519 public key plus the ML-KEM-768 ciphertext.
pub struct HybridCiphertext {
    pub x25519: [u8; 32],
    pub mlkem: Vec<u8>,
}

fn kem_combine(ss_m: &[u8], ss_x: &[u8], ct_x: &[u8; 32], pk_x: &[u8; 32]) -> SymKey {
    let mut h = Sha3_256::new();
    h.update(KEM_LABEL);
    h.update(ss_m);
    h.update(ss_x);
    h.update(ct_x);
    h.update(pk_x);
    let mut out: [u8; 32] = h.finalize().into();
    let k = SymKey(out);
    out.zeroize();
    k
}

/// Encapsulate a fresh shared secret to `recipient`.
pub fn kem_encapsulate(recipient: &DecodedPublicKeys) -> Result<(HybridCiphertext, SymKey)> {
    let eph = x25519_dalek::StaticSecret::from(random_bytes::<32>());
    let eph_pk = x25519_dalek::PublicKey::from(&eph);
    let ss_x = eph.diffie_hellman(&recipient.x25519);
    ensure!(ss_x.was_contributory(), "X25519 shared secret is not contributory");
    let m = ml_kem::B32::from(random_bytes::<32>());
    let (ct_m, ss_m) = recipient.mlkem.encapsulate_deterministic(&m);
    let key = kem_combine(
        ss_m.as_slice(),
        ss_x.as_bytes(),
        eph_pk.as_bytes(),
        recipient.x25519.as_bytes(),
    );
    Ok((
        HybridCiphertext {
            x25519: eph_pk.to_bytes(),
            mlkem: ct_m.to_vec(),
        },
        key,
    ))
}

pub fn kem_decapsulate(keys: &AccountKeys, ct: &HybridCiphertext) -> Result<SymKey> {
    let sk = keys.x25519_sk();
    let pk = x25519_dalek::PublicKey::from(&sk);
    let ss_x = sk.diffie_hellman(&x25519_dalek::PublicKey::from(ct.x25519));
    ensure!(ss_x.was_contributory(), "X25519 shared secret is not contributory");
    let ct_m = ml_kem::Ciphertext::<MlKem768>::try_from(ct.mlkem.as_slice())
        .map_err(|_| anyhow!("bad ML-KEM-768 ciphertext length"))?;
    let ss_m = keys.mlkem_dk().decapsulate(&ct_m);
    Ok(kem_combine(ss_m.as_slice(), ss_x.as_bytes(), &ct.x25519, pk.as_bytes()))
}

// ---------------------------------------------------------------------------------------------
// Hybrid signatures
// ---------------------------------------------------------------------------------------------

fn ed25519_message(context: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(context.len() + msg.len() + 2);
    m.push(context.len() as u8);
    m.extend_from_slice(context);
    m.extend_from_slice(msg);
    m
}

/// Sign `msg` under `context` (<= 255 bytes) with both Ed25519 and ML-DSA-65 (hedged).
pub fn hybrid_sign(keys: &AccountKeys, context: &[u8], msg: &[u8]) -> Result<HybridSignature> {
    ensure!(context.len() <= 255, "signature context too long");
    use ed25519_dalek::Signer as _;
    let ed = keys.ed25519_sk().sign(&ed25519_message(context, msg));
    // FIPS 204 ML-DSA.Sign (pure, hedged): M' = 0x00 || len(ctx) || ctx || M.
    let rnd = ml_dsa::B32::from(random_bytes::<32>());
    let header = [0u8, context.len() as u8];
    let dsa = keys.mldsa_sk().sign_internal(&[&header, context, msg], &rnd);
    Ok(HybridSignature {
        ed25519: b64e(ed.to_bytes()),
        mldsa65: b64e(dsa.encode().as_slice()),
    })
}

/// Verify a hybrid signature. Both halves must verify.
pub fn hybrid_verify(
    signer: &DecodedPublicKeys,
    context: &[u8],
    msg: &[u8],
    sig: &HybridSignature,
) -> Result<()> {
    let ed_bytes = b64d(&sig.ed25519)?;
    let ed = ed25519_dalek::Signature::from_slice(&ed_bytes)
        .map_err(|_| anyhow!("malformed Ed25519 signature"))?;
    let ed_ok = signer
        .ed25519
        .verify_strict(&ed25519_message(context, msg), &ed)
        .is_ok();
    let dsa_bytes = b64d(&sig.mldsa65)?;
    let dsa_ok = match ml_dsa::Signature::<MlDsa65>::try_from(dsa_bytes.as_slice()) {
        Ok(dsa) => signer.mldsa.verify_with_context(msg, context, &dsa),
        Err(_) => false,
    };
    if !(ed_ok && dsa_ok) {
        bail!("invalid signature (ed25519 ok: {ed_ok}, ml-dsa-65 ok: {dsa_ok})");
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Vault key grants
// ---------------------------------------------------------------------------------------------

fn grant_aad(vault_id: VaultId, recipient: UserId, generation: u32) -> Vec<u8> {
    let mut aad = b"qubit/v1/grant|".to_vec();
    aad.extend_from_slice(vault_id.as_bytes());
    aad.extend_from_slice(recipient.as_bytes());
    aad.extend_from_slice(&generation.to_be_bytes());
    aad
}

/// The exact bytes a grant signature covers (every field except the signature).
pub fn grant_signing_bytes(g: &KeyGrant) -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(g.vault_id.as_bytes());
    m.extend_from_slice(g.user_id.as_bytes());
    m.extend_from_slice(&g.key_generation.to_be_bytes());
    m.extend_from_slice(g.granted_by.as_bytes());
    for field in [&g.kem_ct_x25519, &g.kem_ct_mlkem768, &g.wrapped_key] {
        m.extend_from_slice(&(field.len() as u32).to_be_bytes());
        m.extend_from_slice(field.as_bytes());
    }
    m
}

/// Wrap `vault_key` (generation `generation`) to `recipient` and sign the grant as `granter`.
pub fn create_grant(
    granter_id: UserId,
    granter_keys: &AccountKeys,
    recipient_id: UserId,
    recipient_pk: &PublicKeys,
    vault_id: VaultId,
    generation: u32,
    vault_key: &SymKey,
) -> Result<KeyGrant> {
    let recipient = decode_public_keys(recipient_pk)?;
    let (ct, ss) = kem_encapsulate(&recipient)?;
    let wrap = hkdf_expand(ss.as_bytes(), None, INFO_GRANT_WRAP);
    let wrapped = seal(
        &wrap,
        vault_key.as_bytes(),
        &grant_aad(vault_id, recipient_id, generation),
    );
    let mut grant = KeyGrant {
        vault_id,
        user_id: recipient_id,
        key_generation: generation,
        granted_by: granter_id,
        kem_ct_x25519: b64e(ct.x25519),
        kem_ct_mlkem768: b64e(&ct.mlkem),
        wrapped_key: b64e(&wrapped),
        signature: HybridSignature {
            ed25519: String::new(),
            mldsa65: String::new(),
        },
    };
    grant.signature = hybrid_sign(granter_keys, SIG_CONTEXT_GRANT, &grant_signing_bytes(&grant))?;
    Ok(grant)
}

/// Check the granter's hybrid signature on a grant.
pub fn verify_grant(grant: &KeyGrant, granter_pk: &PublicKeys) -> Result<()> {
    let pk = decode_public_keys(granter_pk)?;
    hybrid_verify(&pk, SIG_CONTEXT_GRANT, &grant_signing_bytes(grant), &grant.signature)
        .context("key grant signature is invalid")
}

/// Verify and unwrap a grant addressed to `my_id`.
pub fn open_grant(
    grant: &KeyGrant,
    my_id: UserId,
    my_keys: &AccountKeys,
    granter_pk: &PublicKeys,
) -> Result<SymKey> {
    ensure!(grant.user_id == my_id, "key grant is addressed to someone else");
    verify_grant(grant, granter_pk)?;
    let x: [u8; 32] = b64d(&grant.kem_ct_x25519)?
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("bad X25519 ciphertext"))?;
    let ct = HybridCiphertext {
        x25519: x,
        mlkem: b64d(&grant.kem_ct_mlkem768)?,
    };
    let ss = kem_decapsulate(my_keys, &ct)?;
    let wrap = hkdf_expand(ss.as_bytes(), None, INFO_GRANT_WRAP);
    let raw = open(
        &wrap,
        &b64d(&grant.wrapped_key)?,
        &grant_aad(grant.vault_id, my_id, grant.key_generation),
    )
    .context("cannot unwrap vault key")?;
    SymKey::from_slice(&raw)
}

// ---------------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------------

/// AAD binding an item ciphertext to its id, vault, kind and key generation, so the server cannot
/// move ciphertext between items or vaults, relabel its kind, or replay it under another key.
pub fn item_aad(id: ItemId, vault_id: VaultId, kind: ItemKind, generation: u32) -> Vec<u8> {
    let mut aad = b"qubit/v1/item|".to_vec();
    aad.extend_from_slice(id.as_bytes());
    aad.extend_from_slice(vault_id.as_bytes());
    aad.extend_from_slice(kind.as_str().as_bytes());
    aad.push(b'|');
    aad.extend_from_slice(&generation.to_be_bytes());
    aad
}

/// Encrypt an item (JSON) under the vault key; returns the base64 envelope ciphertext.
pub fn encrypt_item(
    key: &SymKey,
    id: ItemId,
    vault_id: VaultId,
    generation: u32,
    item: &VaultItem,
) -> Result<String> {
    let json = Zeroizing::new(serde_json::to_vec(item)?);
    Ok(b64e(seal(key, &json, &item_aad(id, vault_id, item.kind(), generation))))
}

/// Decrypt an envelope with the key of its `key_generation`.
pub fn decrypt_item(key: &SymKey, env: &ItemEnvelope) -> Result<VaultItem> {
    ensure!(!env.deleted, "item is deleted");
    let sealed = b64d(&env.ciphertext)?;
    let json = open(
        key,
        &sealed,
        &item_aad(env.id, env.vault_id, env.kind, env.key_generation),
    )?;
    let item: VaultItem = serde_json::from_slice(&json).context("item JSON is malformed")?;
    ensure!(item.kind() == env.kind, "item kind does not match its envelope");
    Ok(item)
}

// ---------------------------------------------------------------------------------------------
// Server-side helpers
// ---------------------------------------------------------------------------------------------

/// Argon2id cost the server uses to hash `auth_key`s (OWASP: 19 MiB, 2 passes, 1 lane).
pub const SERVER_HASH_PARAMS: (u32, u32, u32) = (19 * 1024, 2, 1);

/// Hash a client `auth_key` for storage: `argon2id$<m>$<t>$<p>$<salt b64>$<hash b64>`.
pub fn hash_auth_key(auth_key: &[u8]) -> Result<String> {
    let (m, t, p) = SERVER_HASH_PARAMS;
    let salt = random_bytes::<16>();
    let params = KdfParams {
        algorithm: "argon2id".into(),
        memory_kib: m,
        iterations: t,
        parallelism: p,
    };
    let h = argon2_raw(auth_key, &salt, &params)?;
    Ok(format!("argon2id${m}${t}${p}${}${}", b64e(salt), b64e(h.as_bytes())))
}

fn argon2_raw(input: &[u8], salt: &[u8], params: &KdfParams) -> Result<SymKey> {
    let p = argon2::Params::new(
        params.memory_kib,
        params.iterations,
        params.parallelism,
        Some(KEY_LEN),
    )
    .map_err(|e| anyhow!("invalid Argon2 parameters: {e}"))?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p);
    let mut out = [0u8; KEY_LEN];
    argon
        .hash_password_into(input, salt, &mut out)
        .map_err(|e| anyhow!("Argon2id failed: {e}"))?;
    let k = SymKey(out);
    out.zeroize();
    Ok(k)
}

/// Constant-time check of an `auth_key` against a stored [`hash_auth_key`] string.
pub fn verify_auth_key(auth_key: &[u8], stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 6 || parts[0] != "argon2id" {
        return false;
    }
    let (Ok(m), Ok(t), Ok(p)) = (parts[1].parse(), parts[2].parse(), parts[3].parse()) else {
        return false;
    };
    let (Ok(salt), Ok(expected)) = (b64d(parts[4]), b64d(parts[5])) else {
        return false;
    };
    let params = KdfParams {
        algorithm: "argon2id".into(),
        memory_kib: m,
        iterations: t,
        parallelism: p,
    };
    match argon2_raw(auth_key, &salt, &params) {
        Ok(h) => ct_eq(h.as_bytes(), &expected),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------------------------
// TOTP (RFC 6238, HMAC-SHA1, 6 digits, 30 s)
// ---------------------------------------------------------------------------------------------

pub mod totp {
    use super::*;

    pub const STEP_SECS: u64 = 30;
    pub const DIGITS: u32 = 6;

    /// RFC 4226 HOTP value for `counter`.
    pub fn hotp(secret: &[u8], counter: u64, digits: u32) -> u32 {
        let mut mac = <Hmac<sha1::Sha1> as hmac::KeyInit>::new_from_slice(secret)
            .expect("HMAC takes any key");
        mac.update(&counter.to_be_bytes());
        let h = mac.finalize().into_bytes();
        let off = (h[h.len() - 1] & 0x0f) as usize;
        let bin = ((u32::from(h[off]) & 0x7f) << 24)
            | (u32::from(h[off + 1]) << 16)
            | (u32::from(h[off + 2]) << 8)
            | u32::from(h[off + 3]);
        bin % 10u32.pow(digits)
    }

    pub fn code_at(secret: &[u8], unix_secs: u64) -> String {
        format!(
            "{:0width$}",
            hotp(secret, unix_secs / STEP_SECS, DIGITS),
            width = DIGITS as usize
        )
    }

    /// Check `code` within +-1 step of `unix_secs`. Returns the matching step (for replay
    /// protection) or `None`.
    pub fn verify(secret: &[u8], code: &str, unix_secs: u64) -> Option<u64> {
        let code = code.trim().replace(' ', "");
        if code.len() != DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let step = unix_secs / STEP_SECS;
        let mut found = None;
        for s in [step.saturating_sub(1), step, step + 1] {
            let want = format!("{:0width$}", hotp(secret, s, DIGITS), width = DIGITS as usize);
            if ct_eq(want.as_bytes(), code.as_bytes()) && found.is_none() {
                found = Some(s);
            }
        }
        found
    }

    pub fn secret_base32(secret: &[u8]) -> String {
        data_encoding::BASE32_NOPAD.encode(secret)
    }

    pub fn otpauth_url(issuer: &str, account: &str, secret: &[u8]) -> String {
        fn enc(s: &str) -> String {
            s.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect()
        }
        format!(
            "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
            enc(issuer),
            enc(account),
            secret_base32(secret),
            enc(issuer),
            DIGITS,
            STEP_SECS
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qubit_model::{Host, Snippet};
    use uuid::Uuid;

    fn fast_kdf() -> KdfParams {
        KdfParams {
            algorithm: "argon2id".into(),
            memory_kib: 19 * 1024,
            iterations: 2,
            parallelism: 1,
        }
    }

    fn flip(v: &mut [u8], i: usize) {
        v[i] ^= 0x01;
    }

    #[test]
    fn aead_roundtrip_and_tamper() {
        let k = SymKey::random();
        let sealed = seal(&k, b"hello", b"aad");
        assert_eq!(&**open(&k, &sealed, b"aad").unwrap(), b"hello");
        // Wrong AAD.
        assert!(open(&k, &sealed, b"aad2").is_err());
        // Wrong key.
        assert!(open(&SymKey::random(), &sealed, b"aad").is_err());
        // Any flipped bit (nonce, body, tag).
        for i in [0, NONCE_LEN, sealed.len() - 1] {
            let mut t = sealed.clone();
            flip(&mut t, i);
            assert!(open(&k, &t, b"aad").is_err(), "flip at {i} must fail");
        }
        // Truncated.
        assert!(open(&k, &sealed[..10], b"aad").is_err());
        // Nonces are random: same plaintext encrypts differently.
        assert_ne!(seal(&k, b"hello", b"aad"), sealed);
    }

    #[test]
    fn kdf_is_deterministic_and_salted() {
        let salt = [7u8; 16];
        let a = derive_master_key("correct horse", &salt, &fast_kdf()).unwrap();
        let b = derive_master_key("correct horse", &salt, &fast_kdf()).unwrap();
        let c = derive_master_key("correct horse", &[8u8; 16], &fast_kdf()).unwrap();
        let d = derive_master_key("wrong horse", &salt, &fast_kdf()).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
        let keys = split_master_key(&a);
        assert_ne!(keys.auth_key, keys.enc_key);
        assert_ne!(keys.auth_key, a);
        assert!(derive_master_key("x", &[1u8; 4], &fast_kdf()).is_err(), "short salt");
        let mut bad = fast_kdf();
        bad.algorithm = "pbkdf2".into();
        assert!(derive_master_key("x", &salt, &bad).is_err());
    }

    #[test]
    fn user_key_wrap() {
        let uid = Uuid::new_v4();
        let keys = derive_password_keys("pw-123456", &[1u8; 16], &fast_kdf()).unwrap();
        let uk = SymKey::random();
        let w = wrap_user_key(&keys.enc_key, uid, &uk);
        assert_eq!(unwrap_user_key(&keys.enc_key, uid, &w).unwrap(), uk);
        assert!(unwrap_user_key(&keys.auth_key, uid, &w).is_err());
        assert!(unwrap_user_key(&keys.enc_key, Uuid::new_v4(), &w).is_err());
    }

    #[test]
    fn recovery_key_format_roundtrip_and_typos() {
        let rk = RecoveryKey::generate();
        let s = rk.display();
        assert!(s.starts_with("QBT1-"));
        let groups: Vec<&str> = s.split('-').collect();
        assert_eq!(groups.len(), 15);
        assert!(groups[1..].iter().all(|g| g.len() == 4));
        let parsed = RecoveryKey::parse(&s.to_lowercase().replace('-', " ")).unwrap();
        assert_eq!(parsed.0, rk.0);
        // A single typo is caught by the checksum.
        let mut chars: Vec<char> = s.chars().collect();
        chars[6] = if chars[6] == 'A' { 'B' } else { 'A' };
        let typo: String = chars.into_iter().collect();
        assert!(RecoveryKey::parse(&typo).is_err());
        assert!(RecoveryKey::parse("QBT1-ABCD").is_err());

        let uid = Uuid::new_v4();
        let uk = SymKey::random();
        let w = rk.wrap_user_key(uid, &uk);
        assert_eq!(parsed.unwrap_user_key(uid, &w).unwrap(), uk);
        assert!(RecoveryKey::generate().unwrap_user_key(uid, &w).is_err());
        assert_ne!(rk.auth_token(), rk.wrap_key());
    }

    #[test]
    fn account_keys_roundtrip_and_fingerprint() {
        let k = AccountKeys::generate();
        let pk = k.public_keys();
        assert_eq!(b64d(&pk.kem_mlkem768).unwrap().len(), 1184);
        assert_eq!(b64d(&pk.sig_mldsa65).unwrap().len(), 1952);
        let uk = SymKey::random();
        let uid = Uuid::new_v4();
        let sealed = k.encrypt(&uk, uid);
        let k2 = AccountKeys::decrypt(&uk, uid, &sealed).unwrap();
        assert_eq!(k2.public_keys(), pk);
        assert!(AccountKeys::decrypt(&SymKey::random(), uid, &sealed).is_err());

        let fp = key_fingerprint(&pk).unwrap();
        assert!(fp.starts_with("QBT-"));
        assert_eq!(fp.len(), "QBT-XXXX-XXXX-XXXX-XXXX-XXXX".len());
        assert_eq!(fp, key_fingerprint(&k2.public_keys()).unwrap());
        assert_ne!(fp, key_fingerprint(&AccountKeys::generate().public_keys()).unwrap());
        assert_eq!(normalize_fingerprint(&fp.to_lowercase()), normalize_fingerprint(&fp));
    }

    #[test]
    fn hybrid_kem_roundtrip() {
        let alice = AccountKeys::generate();
        let pk = decode_public_keys(&alice.public_keys()).unwrap();
        let (ct, ss) = kem_encapsulate(&pk).unwrap();
        assert_eq!(ct.mlkem.len(), 1088);
        assert_eq!(kem_decapsulate(&alice, &ct).unwrap(), ss);
        // Another recipient derives a different secret.
        assert_ne!(kem_decapsulate(&AccountKeys::generate(), &ct).unwrap(), ss);
        // Tampering with either half changes the secret (ML-KEM rejects implicitly).
        let mut t = HybridCiphertext { x25519: ct.x25519, mlkem: ct.mlkem.clone() };
        flip(&mut t.mlkem, 5);
        assert_ne!(kem_decapsulate(&alice, &t).unwrap(), ss);
        let mut t = HybridCiphertext { x25519: ct.x25519, mlkem: ct.mlkem.clone() };
        flip(&mut t.x25519, 3);
        assert_ne!(kem_decapsulate(&alice, &t).ok(), Some(ss));
    }

    #[test]
    fn hybrid_signatures_require_both_halves() {
        let k = AccountKeys::generate();
        let pk = decode_public_keys(&k.public_keys()).unwrap();
        let sig = hybrid_sign(&k, b"ctx", b"message").unwrap();
        hybrid_verify(&pk, b"ctx", b"message", &sig).unwrap();
        assert!(hybrid_verify(&pk, b"ctx", b"messagE", &sig).is_err());
        assert!(hybrid_verify(&pk, b"other", b"message", &sig).is_err());

        // A signature over a different message: swap in one half from it.
        let other = hybrid_sign(&k, b"ctx", b"different").unwrap();
        let mixed1 = HybridSignature { ed25519: other.ed25519.clone(), mldsa65: sig.mldsa65.clone() };
        let mixed2 = HybridSignature { ed25519: sig.ed25519.clone(), mldsa65: other.mldsa65.clone() };
        assert!(hybrid_verify(&pk, b"ctx", b"message", &mixed1).is_err());
        assert!(hybrid_verify(&pk, b"ctx", b"message", &mixed2).is_err());
        // Swapped halves (fields exchanged) fail to parse/verify.
        let swapped = HybridSignature { ed25519: sig.mldsa65.clone(), mldsa65: sig.ed25519.clone() };
        assert!(hybrid_verify(&pk, b"ctx", b"message", &swapped).is_err());
        // A signer with other keys.
        let pk2 = decode_public_keys(&AccountKeys::generate().public_keys()).unwrap();
        assert!(hybrid_verify(&pk2, b"ctx", b"message", &sig).is_err());
        // Flipped bit in either half.
        let mut ed = b64d(&sig.ed25519).unwrap();
        flip(&mut ed, 0);
        let bad = HybridSignature { ed25519: b64e(&ed), mldsa65: sig.mldsa65.clone() };
        assert!(hybrid_verify(&pk, b"ctx", b"message", &bad).is_err());
        let mut d = b64d(&sig.mldsa65).unwrap();
        flip(&mut d, 100);
        let bad = HybridSignature { ed25519: sig.ed25519.clone(), mldsa65: b64e(&d) };
        assert!(hybrid_verify(&pk, b"ctx", b"message", &bad).is_err());
    }

    #[test]
    fn grants_roundtrip_and_tamper() {
        let admin_id = Uuid::new_v4();
        let admin = AccountKeys::generate();
        let bob_id = Uuid::new_v4();
        let bob = AccountKeys::generate();
        let vault = Uuid::new_v4();
        let vk = SymKey::random();
        let g = create_grant(admin_id, &admin, bob_id, &bob.public_keys(), vault, 3, &vk).unwrap();
        assert_eq!(open_grant(&g, bob_id, &bob, &admin.public_keys()).unwrap(), vk);

        // Someone else cannot open it.
        let eve = AccountKeys::generate();
        assert!(open_grant(&g, bob_id, &eve, &admin.public_keys()).is_err());
        // Signature by a different "admin" key is rejected.
        assert!(open_grant(&g, bob_id, &bob, &eve.public_keys()).is_err());
        // Server relabels the generation / vault / recipient.
        let mut t = g.clone();
        t.key_generation = 4;
        assert!(open_grant(&t, bob_id, &bob, &admin.public_keys()).is_err());
        let mut t = g.clone();
        t.vault_id = Uuid::new_v4();
        assert!(open_grant(&t, bob_id, &bob, &admin.public_keys()).is_err());
        assert!(open_grant(&g, Uuid::new_v4(), &bob, &admin.public_keys()).is_err());
        // Swapped signature halves.
        let mut t = g.clone();
        std::mem::swap(&mut t.signature.ed25519, &mut t.signature.mldsa65);
        assert!(open_grant(&t, bob_id, &bob, &admin.public_keys()).is_err());
        // Flipped wrapped-key bit.
        let mut t = g.clone();
        let mut w = b64d(&t.wrapped_key).unwrap();
        flip(&mut w, 30);
        t.wrapped_key = b64e(&w);
        assert!(open_grant(&t, bob_id, &bob, &admin.public_keys()).is_err());
    }

    #[test]
    fn item_encryption_binds_context() {
        let key = SymKey::random();
        let id = Uuid::new_v4();
        let vault = Uuid::new_v4();
        let item = VaultItem::Host(Host {
            label: "prod".into(),
            address: "10.0.0.1".into(),
            password: Some("hunter2".into()),
            ..Default::default()
        });
        let ct = encrypt_item(&key, id, vault, 1, &item).unwrap();
        let env = ItemEnvelope {
            id,
            vault_id: vault,
            kind: ItemKind::Host,
            revision: 1,
            key_generation: 1,
            ciphertext: ct.clone(),
            deleted: false,
            updated_at: chrono::Utc::now(),
            updated_by: Uuid::new_v4(),
        };
        assert_eq!(decrypt_item(&key, &env).unwrap(), item);
        assert!(!String::from_utf8_lossy(&b64d(&ct).unwrap()).contains("hunter2"));

        let mut t = env.clone();
        t.key_generation = 2;
        assert!(decrypt_item(&key, &t).is_err(), "wrong key generation");
        let mut t = env.clone();
        t.id = Uuid::new_v4();
        assert!(decrypt_item(&key, &t).is_err(), "moved to another item id");
        let mut t = env.clone();
        t.vault_id = Uuid::new_v4();
        assert!(decrypt_item(&key, &t).is_err(), "moved to another vault");
        let mut t = env.clone();
        t.kind = ItemKind::Snippet;
        assert!(decrypt_item(&key, &t).is_err(), "relabelled kind");
        let mut t = env.clone();
        let mut raw = b64d(&t.ciphertext).unwrap();
        flip(&mut raw, 40);
        t.ciphertext = b64e(&raw);
        assert!(decrypt_item(&key, &t).is_err(), "flipped ciphertext bit");
        assert!(decrypt_item(&SymKey::random(), &env).is_err(), "wrong key");

        let snip = VaultItem::Snippet(Snippet { label: "s".into(), ..Default::default() });
        let ct2 = encrypt_item(&key, id, vault, 1, &snip).unwrap();
        let mut t = env.clone();
        t.ciphertext = ct2;
        assert!(decrypt_item(&key, &t).is_err(), "kind in AAD differs");
    }

    #[test]
    fn server_auth_hash() {
        let h = hash_auth_key(b"0123456789abcdef0123456789abcdef").unwrap();
        assert!(verify_auth_key(b"0123456789abcdef0123456789abcdef", &h));
        assert!(!verify_auth_key(b"0123456789abcdef0123456789abcdeF", &h));
        assert!(!verify_auth_key(b"x", "garbage"));
        assert_ne!(h, hash_auth_key(b"0123456789abcdef0123456789abcdef").unwrap());
    }

    #[test]
    fn totp_rfc6238_vectors() {
        // RFC 6238 Appendix B, SHA-1, 8 digits.
        let secret = b"12345678901234567890";
        assert_eq!(totp::hotp(secret, 59 / 30, 8), 94287082);
        assert_eq!(totp::hotp(secret, 1111111109 / 30, 8), 7081804);
        assert_eq!(totp::hotp(secret, 1234567890 / 30, 8), 89005924);
        assert_eq!(totp::hotp(secret, 20000000000 / 30, 8), 65353130);
        let now = 1_700_000_000;
        let code = totp::code_at(secret, now);
        assert_eq!(totp::verify(secret, &code, now), Some(now / 30));
        assert!(totp::verify(secret, &code, now + 30).is_some(), "one step of drift");
        assert!(totp::verify(secret, &code, now + 120).is_none());
        assert!(totp::verify(secret, "abcdef", now).is_none());
        assert!(totp::otpauth_url("Qubit", "a@b.c", secret).starts_with("otpauth://totp/Qubit:a%40b.c?secret="));
    }

    #[test]
    fn hmac_known_answer() {
        // RFC 4231 test case 2.
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }
}
