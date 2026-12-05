//! A brand-new account: its keys, its recovery key and the `RegisterRequest` the server takes.
//!
//! Pure computation (randomness and Argon2id, no I/O), so it builds with only the `crypto`
//! feature. The app (`QubitVault::create_local_account` / `sign_up`) and the web dashboard's
//! WebAssembly build (`crates/qubit-wasm`, the self-hosted setup wizard) both create accounts
//! through [`build`], so the two can never drift.

use anyhow::{Result, bail};
use uuid::Uuid;

use crate::crypto::{self, AccountKeys, MasterKeys, RecoveryKey, SymKey};
use crate::proto::{KdfParams, KeyGrant, NewVault, RegisterRequest, b64e, normalize_email};

/// Shortest master password the client accepts (also for recovery).
pub const MIN_PASSWORD_LEN: usize = 8;

/// The personal vault every account starts with.
pub const PERSONAL_VAULT_NAME: &str = "Personal";

/// Everything a new account is made of. `request` is exactly the body of `POST /auth/register`
/// (and of the setup wizard's `POST /setup/account`); the rest is the secret material the app
/// keeps locally. Secrets are wiped on drop.
pub struct Registration {
    pub request: RegisterRequest,
    /// `QBT-XXXX-…`, the fingerprint of `request.public_keys`.
    pub fingerprint: String,
    pub master: MasterKeys,
    pub user_key: SymKey,
    pub keys: AccountKeys,
    pub recovery: RecoveryKey,
    /// Generation 1 key of the personal vault (`request.personal_vault.id`).
    pub vault_key: SymKey,
}

impl Registration {
    /// The recovery key as the app shows and saves it (`QBT1-XXXX-…`).
    pub fn recovery_key(&self) -> String {
        self.recovery.display()
    }

    pub fn personal_grant(&self) -> &KeyGrant {
        &self.request.personal_vault.grants[0]
    }
}

/// Create a new account's keys. Runs Argon2id with `kdf`, so it takes a moment.
///
/// The email is normalized (trimmed, lower-cased); an empty name falls back to the email's local
/// part.
pub fn build(name: &str, email: &str, password: &str, kdf: &KdfParams) -> Result<Registration> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        bail!("master password must be at least {MIN_PASSWORD_LEN} characters");
    }
    let email = normalize_email(email);
    if !email.contains('@') {
        bail!("enter a valid email address");
    }
    let kdf = kdf.clone();
    let user_id = Uuid::new_v4();
    let salt = crypto::random_bytes::<16>();
    let master = crypto::derive_password_keys(password, &salt, &kdf)?;
    let user_key = SymKey::random();
    let recovery = RecoveryKey::generate();
    let keys = AccountKeys::generate();
    let public_keys = keys.public_keys();
    let fingerprint = crypto::key_fingerprint(&public_keys)?;
    let personal_vault_id = Uuid::new_v4();
    let vault_key = SymKey::random();
    let personal_grant = crypto::create_grant(
        user_id,
        &keys,
        user_id,
        &public_keys,
        personal_vault_id,
        1,
        &vault_key,
    )?;
    let name = if name.trim().is_empty() {
        email.split('@').next().unwrap_or("").to_string()
    } else {
        name.trim().to_string()
    };
    let request = RegisterRequest {
        user_id,
        email,
        name,
        kdf_salt: b64e(salt),
        kdf,
        auth_key: master.auth_key.to_b64().to_string(),
        wrapped_user_key: b64e(crypto::wrap_user_key(&master.enc_key, user_id, &user_key)),
        recovery_wrapped_user_key: b64e(recovery.wrap_user_key(user_id, &user_key)),
        recovery_auth: recovery.auth_token().to_b64().to_string(),
        encrypted_private_keys: b64e(keys.encrypt(&user_key, user_id)),
        public_keys,
        personal_vault: NewVault {
            id: personal_vault_id,
            name: PERSONAL_VAULT_NAME.into(),
            grants: vec![personal_grant],
        },
    };
    Ok(Registration {
        request,
        fingerprint,
        master,
        user_key,
        keys,
        recovery,
        vault_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::b64d;

    fn fast() -> KdfParams {
        KdfParams {
            algorithm: "argon2id".into(),
            memory_kib: 19 * 1024,
            iterations: 2,
            parallelism: 1,
        }
    }

    /// The checks `qubit-server` runs on `POST /auth/register` (and `/setup/account`):
    /// crates/qubit-server/src/api/account.rs `register` with `api::validate_public_keys`,
    /// `b64_field`, `clean_name`, `valid_email` and `check_grant`, restated over
    /// `qubit_vault::crypto` so this crate can test against them without depending on the server.
    fn server_accepts(req: &RegisterRequest) -> Result<String> {
        fn b64_len(s: &str, field: &str, min: usize, max: usize) -> Result<Vec<u8>> {
            let v = b64d(s)?;
            if v.len() < min || v.len() > max {
                bail!("{field}: wrong length {}", v.len());
            }
            Ok(v)
        }
        let email = normalize_email(&req.email);
        let valid_email = email.len() <= 254
            && email
                .split_once('@')
                .is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.starts_with('.'))
            && !email.chars().any(|c| c.is_whitespace() || c.is_control());
        if !valid_email || email != req.email {
            bail!("invalid email");
        }
        for (s, field) in [
            (&req.name, "name"),
            (&req.personal_vault.name, "vault name"),
        ] {
            let t = s.trim();
            if t.is_empty() || t.chars().count() > 100 || t.chars().any(char::is_control) {
                bail!("{field} must be 1-100 printable characters");
            }
        }
        if !req.kdf.is_acceptable() {
            bail!("weak KDF");
        }
        b64_len(&req.kdf_salt, "kdf_salt", 16, 64)?;
        b64_len(&req.auth_key, "auth_key", 32, 32)?;
        b64_len(&req.recovery_auth, "recovery_auth", 32, 32)?;
        b64_len(&req.wrapped_user_key, "wrapped_user_key", 40, 256)?;
        b64_len(
            &req.recovery_wrapped_user_key,
            "recovery_wrapped_user_key",
            40,
            256,
        )?;
        b64_len(
            &req.encrypted_private_keys,
            "encrypted_private_keys",
            40,
            1024,
        )?;
        let fingerprint = crypto::key_fingerprint(&req.public_keys)?;
        let pv = &req.personal_vault;
        if pv.grants.len() != 1 {
            bail!("personal vault needs exactly one key grant");
        }
        let g = &pv.grants[0];
        if g.vault_id != pv.id
            || g.user_id != req.user_id
            || g.key_generation != 1
            || g.granted_by != req.user_id
        {
            bail!("key grant does not match its vault, recipient, generation or granter");
        }
        if g.wrapped_key.len() > 512
            || g.kem_ct_mlkem768.len() > 4096
            || g.kem_ct_x25519.len() > 128
        {
            bail!("key grant is too large");
        }
        crypto::verify_grant(g, &req.public_keys)?;
        Ok(fingerprint)
    }

    #[test]
    fn server_accepts_what_build_produces() {
        let reg = build(
            "  Ada Lovelace ",
            " Ada@Example.com ",
            "correct horse battery",
            &fast(),
        )
        .unwrap();
        let req = &reg.request;
        assert_eq!(server_accepts(req).unwrap(), reg.fingerprint);
        assert_eq!(req.email, "ada@example.com");
        assert_eq!(req.name, "Ada Lovelace");
        assert_eq!(req.personal_vault.name, PERSONAL_VAULT_NAME);

        // Round-trips through JSON (what the browser sends) and is still accepted.
        let wire: RegisterRequest =
            serde_json::from_str(&serde_json::to_string(req).unwrap()).unwrap();
        assert_eq!(server_accepts(&wire).unwrap(), reg.fingerprint);

        // The password, the recovery key and the private keys all open what was sent.
        let user_id = req.user_id;
        let master = crypto::derive_password_keys(
            "correct horse battery",
            &b64d(&req.kdf_salt).unwrap(),
            &req.kdf,
        )
        .unwrap();
        assert_eq!(master.auth_key.to_b64().as_str(), req.auth_key);
        let uk = crypto::unwrap_user_key(
            &master.enc_key,
            user_id,
            &b64d(&req.wrapped_user_key).unwrap(),
        )
        .unwrap();
        let rk = RecoveryKey::parse(&reg.recovery_key()).unwrap();
        assert_eq!(rk.auth_token().to_b64().as_str(), req.recovery_auth);
        let uk2 = rk
            .unwrap_user_key(user_id, &b64d(&req.recovery_wrapped_user_key).unwrap())
            .unwrap();
        assert_eq!(uk.as_bytes(), uk2.as_bytes());
        let keys = AccountKeys::decrypt(&uk, user_id, &b64d(&req.encrypted_private_keys).unwrap())
            .unwrap();
        assert!(keys.public_keys() == req.public_keys);
        let vk =
            crypto::open_grant(reg.personal_grant(), user_id, &keys, &req.public_keys).unwrap();
        assert_eq!(vk.as_bytes(), reg.vault_key.as_bytes());
        assert!(reg.recovery_key().starts_with("QBT1-"));
    }

    #[test]
    fn rejects_short_passwords_and_bad_emails() {
        assert!(build("A", "a@example.com", "short", &fast()).is_err());
        assert!(build("A", "not-an-email", "long enough pw", &fast()).is_err());
        let reg = build("", "sam@example.com", "long enough pw", &fast()).unwrap();
        assert_eq!(reg.request.name, "sam");
    }

    #[test]
    fn tampered_requests_are_refused() {
        let reg = build("Ada", "ada@example.com", "correct horse battery", &fast()).unwrap();
        let mut req = reg.request.clone();
        req.personal_vault.grants[0].key_generation = 2;
        assert!(server_accepts(&req).is_err());
        let other = build("Eve", "eve@example.com", "correct horse battery", &fast()).unwrap();
        let mut req = reg.request.clone();
        req.public_keys = other.request.public_keys.clone();
        assert!(server_accepts(&req).is_err());
    }
}
