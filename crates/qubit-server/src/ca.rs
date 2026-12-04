//! Per-org SSH user certificate authority (Ed25519).
//!
//! This is the one secret the server holds in usable form: the CA private key is encrypted at rest
//! under `QUBIT_SECRET_KEY` (XChaCha20-Poly1305, AAD = org id) and decrypted only to sign a
//! certificate. Hosts trust the CA public key via `TrustedUserCAKeys`.

use anyhow::{Context as _, Result};
use qubit_vault::crypto;
use ssh_key::certificate::{Builder, CertType};
use ssh_key::private::{Ed25519Keypair, PrivateKey};
use ssh_key::{Certificate, PublicKey};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::state::{Keyring, Purpose};

fn ca_comment(org_name: &str) -> String {
    let slug: String = org_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    format!("qubit-ca-{}", slug.trim_matches('-'))
}

/// New CA key for `org`: (sealed seed, `ssh-ed25519 AAAA... qubit-ca-<org>` line).
pub fn generate(keys: &Keyring, org: Uuid, org_name: &str) -> Result<(String, String)> {
    let seed = Zeroizing::new(crypto::random_bytes::<32>());
    let sealed = keys.seal(Purpose::Ca, &seed[..], org.as_bytes());
    let kp = Ed25519Keypair::from_seed(&seed);
    let mut public = PublicKey::from(kp.public);
    public.set_comment(ca_comment(org_name));
    Ok((sealed, public.to_openssh()?))
}

/// Decrypt an org's CA key.
pub fn load(keys: &Keyring, org: Uuid, sealed: &str) -> Result<PrivateKey> {
    let (seed, _) = keys
        .open(Purpose::Ca, sealed, org.as_bytes())
        .context("cannot decrypt the org SSH CA key")?;
    let seed: [u8; 32] = seed
        .as_slice()
        .try_into()
        .context("corrupt CA key")?;
    let seed = Zeroizing::new(seed);
    Ok(PrivateKey::from(Ed25519Keypair::from_seed(&seed)))
}

pub struct CertParams<'a> {
    pub public_key: &'a PublicKey,
    pub key_id: &'a str,
    pub principal: &'a str,
    pub serial: u64,
    pub valid_after: u64,
    pub valid_before: u64,
}

/// Sign an OpenSSH user certificate.
pub fn sign(ca: &PrivateKey, p: &CertParams<'_>) -> Result<Certificate> {
    let nonce = crypto::random_bytes::<32>().to_vec();
    let mut b = Builder::new(nonce, p.public_key.key_data().clone(), p.valid_after, p.valid_before)?;
    b.serial(p.serial)?;
    b.cert_type(CertType::User)?;
    b.key_id(p.key_id)?;
    b.valid_principal(p.principal)?;
    for ext in [
        "permit-X11-forwarding",
        "permit-agent-forwarding",
        "permit-port-forwarding",
        "permit-pty",
        "permit-user-rc",
    ] {
        b.extension(ext, "")?;
    }
    b.comment(p.key_id)?;
    Ok(b.sign(ca)?)
}

/// Case-insensitive glob with `*` (any run) and `?` (one char).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob() {
        assert!(glob_match("*.prod.example.com", "db1.prod.example.com"));
        assert!(!glob_match("*.prod.example.com", "prod.example.com"));
        assert!(glob_match("10.0.*", "10.0.3.4"));
        assert!(!glob_match("10.0.*", "10.1.3.4"));
        assert!(glob_match("web-??", "WEB-01"));
        assert!(glob_match("*", "anything"));
        assert!(!glob_match("a*b", "acd"));
    }

    #[test]
    fn ca_roundtrip_and_signing() {
        let keys = Keyring::new(&[9u8; 32], &[]);
        let org = Uuid::new_v4();
        let (sealed, public) = generate(&keys, org, "Acme Ops").unwrap();
        assert!(public.starts_with("ssh-ed25519 ") && public.ends_with(" qubit-ca-acme-ops"));
        let ca = load(&keys, org, &sealed).unwrap();
        assert!(load(&keys, Uuid::new_v4(), &sealed).is_err(), "AAD binds the org");
        assert!(load(&Keyring::new(&[8u8; 32], &[]), org, &sealed).is_err());

        let user_key = PrivateKey::from(Ed25519Keypair::from_seed(&[5u8; 32]));
        let cert = sign(
            &ca,
            &CertParams {
                public_key: user_key.public_key(),
                key_id: "a@b.c",
                principal: "deploy",
                serial: 42,
                valid_after: 1_700_000_000,
                valid_before: 1_700_003_600,
            },
        )
        .unwrap();
        let ca_pub = PublicKey::from_openssh(&public).unwrap();
        let fp = ca_pub.fingerprint(ssh_key::HashAlg::Sha256);
        cert.validate_at(1_700_000_100, [&fp]).unwrap();
        assert!(cert.validate_at(1_700_004_000, [&fp]).is_err(), "expired");
        assert_eq!(cert.valid_principals(), ["deploy".to_string()]);
        assert_eq!(cert.key_id(), "a@b.c");
        assert_eq!(cert.serial(), 42);
    }
}
