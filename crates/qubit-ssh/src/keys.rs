//! Key generation, import, parsing for authentication, and fingerprints.

use anyhow::{Context, Result, anyhow, bail};
use qubit_model::{KeyAlgorithm, SshKey};
#[cfg(not(target_arch = "wasm32"))]
use russh::keys::{Algorithm, Certificate, EcdsaCurve, HashAlg, PrivateKey, PublicKey};
// The same types: russh re-exports this exact (pinned) ssh-key version.
use ssh_key::LineEnding;
use ssh_key::getrandom::SysRng;
use ssh_key::rand_core::UnwrapErr;
#[cfg(target_arch = "wasm32")]
use ssh_key::{Algorithm, Certificate, EcdsaCurve, HashAlg, PrivateKey, PublicKey};

/// `SHA256:<base64>` fingerprint of a public key, exactly as `ssh-keygen -l` prints it.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Base64 blob (the middle field of an `authorized_keys` / `known_hosts` line).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))] // only connections use it
pub fn public_key_base64(key: &PublicKey) -> String {
    let line = key.to_openssh().unwrap_or_default();
    line.split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string()
}

/// Parse a `key_type` + base64 blob pair (as stored in `KnownHost`).
pub fn parse_public_key(key_type: &str, base64: &str) -> Option<PublicKey> {
    PublicKey::from_openssh(&format!("{key_type} {base64}")).ok()
}

/// Fingerprint of a `key_type` + base64 blob pair, if it parses.
pub fn fingerprint_of(key_type: &str, base64: &str) -> Option<String> {
    parse_public_key(key_type, base64).map(|k| fingerprint(&k))
}

fn to_ssh_algorithm(algorithm: KeyAlgorithm) -> Algorithm {
    match algorithm {
        KeyAlgorithm::Ed25519 => Algorithm::Ed25519,
        KeyAlgorithm::EcdsaP256 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        KeyAlgorithm::EcdsaP384 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        },
        // ssh-key generates 4096-bit RSA keys by default.
        KeyAlgorithm::Rsa4096 => Algorithm::Rsa { hash: None },
    }
}

fn from_ssh_algorithm(algorithm: &Algorithm) -> Result<KeyAlgorithm> {
    Ok(match algorithm {
        Algorithm::Ed25519 => KeyAlgorithm::Ed25519,
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        } => KeyAlgorithm::EcdsaP256,
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        } => KeyAlgorithm::EcdsaP384,
        Algorithm::Rsa { .. } => KeyAlgorithm::Rsa4096,
        other => bail!(
            "unsupported key type {} (use Ed25519, ECDSA P-256/P-384 or RSA)",
            other.as_str()
        ),
    })
}

fn non_empty(passphrase: Option<&str>) -> Option<&str> {
    passphrase.filter(|p| !p.is_empty())
}

/// Build the vault record for an unencrypted key, encrypting it with `passphrase` if given.
fn to_vault_key(label: &str, mut key: PrivateKey, passphrase: Option<&str>) -> Result<SshKey> {
    let algorithm = from_ssh_algorithm(&key.algorithm())?;
    if !label.is_empty() {
        key.set_comment(label);
    }
    let public_key = key.public_key().to_openssh().context("encode public key")?;
    let fingerprint = fingerprint(key.public_key());
    let stored = match non_empty(passphrase) {
        Some(pass) => key
            .encrypt(&mut SysRng, pass)
            .map_err(|e| anyhow!("encrypt key: {e}"))?,
        None => key,
    };
    let private_key = stored
        .to_openssh(LineEnding::LF)
        .map_err(|e| anyhow!("encode private key: {e}"))?
        .to_string();
    Ok(SshKey {
        label: label.to_string(),
        algorithm,
        private_key,
        passphrase: non_empty(passphrase).map(str::to_string),
        public_key,
        certificate: None,
        fingerprint,
    })
}

pub fn generate_key(
    algorithm: KeyAlgorithm,
    label: &str,
    passphrase: Option<&str>,
) -> Result<SshKey> {
    let mut rng = UnwrapErr(SysRng);
    let key = PrivateKey::random(&mut rng, to_ssh_algorithm(algorithm))
        .map_err(|e| anyhow!("generate {} key: {e}", algorithm.label()))?;
    to_vault_key(label, key, passphrase)
}

pub fn import_private_key(label: &str, pem: &str, passphrase: Option<&str>) -> Result<SshKey> {
    let key = decode_private_key(pem, passphrase)?;
    to_vault_key(label, key, passphrase)
}

/// Decode an OpenSSH, PKCS#1/PKCS#8 PEM or PuTTY private key, decrypting it with `passphrase`.
#[cfg(not(target_arch = "wasm32"))]
pub fn decode_private_key(pem: &str, passphrase: Option<&str>) -> Result<PrivateKey> {
    let pem = pem.trim();
    if pem.is_empty() {
        bail!("the private key is empty");
    }
    match russh::keys::decode_secret_key(pem, non_empty(passphrase)) {
        Ok(key) => Ok(key),
        Err(russh::keys::Error::KeyIsEncrypted) => {
            bail!("this private key is encrypted: a passphrase is required")
        }
        Err(e) => {
            if non_empty(passphrase).is_some() && looks_encrypted(pem) {
                bail!("wrong passphrase for this private key ({e})")
            }
            bail!("could not read the private key: {e}")
        }
    }
}

/// The browser build has no russh, whose decoder reads the PEM and PuTTY formats: only OpenSSH
/// keys (encrypted or not) are read there.
#[cfg(target_arch = "wasm32")]
pub fn decode_private_key(pem: &str, passphrase: Option<&str>) -> Result<PrivateKey> {
    let pem = pem.trim();
    if pem.is_empty() {
        bail!("the private key is empty");
    }
    if !pem.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----") {
        bail!(
            "only OpenSSH private keys can be read here; import PEM, PKCS#8 and PuTTY keys in the Qubit desktop app"
        );
    }
    let key = PrivateKey::from_openssh(pem)
        .map_err(|e| anyhow!("could not read the private key: {e}"))?;
    if !key.is_encrypted() {
        return Ok(key);
    }
    let Some(pass) = non_empty(passphrase) else {
        bail!("this private key is encrypted: a passphrase is required")
    };
    key.decrypt(pass)
        .map_err(|e| anyhow!("wrong passphrase for this private key ({e})"))
}

#[cfg(not(target_arch = "wasm32"))]
fn looks_encrypted(pem: &str) -> bool {
    if pem.contains("ENCRYPTED") || pem.contains("Proc-Type: 4,ENCRYPTED") {
        return true;
    }
    PrivateKey::from_openssh(pem)
        .map(|k| k.is_encrypted())
        .unwrap_or(false)
}

/// Parse an OpenSSH certificate line (`*-cert-v01@openssh.com AAAA... comment`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))] // only connections use it
pub fn parse_certificate(text: &str) -> Result<Certificate> {
    Certificate::from_openssh(text.trim())
        .map_err(|e| anyhow!("could not read the certificate: {e}"))
}

/// Short human description of a key for error messages, e.g. `ED25519 SHA256:abc...`.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))] // only connections use it
pub fn describe(key: &PublicKey) -> String {
    format!("{} {}", key.algorithm().as_str(), fingerprint(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_roundtrip(alg: KeyAlgorithm, pass: Option<&str>) {
        let key = generate_key(alg, "test@qubit", pass).unwrap();
        assert_eq!(key.algorithm, alg);
        assert!(
            key.private_key
                .starts_with("-----BEGIN OPENSSH PRIVATE KEY-----")
        );
        assert!(
            key.public_key.ends_with(" test@qubit"),
            "{}",
            key.public_key
        );
        assert!(key.fingerprint.starts_with("SHA256:"));
        // 32-byte digest -> 43 base64 chars, no padding.
        assert_eq!(key.fingerprint.len(), "SHA256:".len() + 43);
        assert!(!key.fingerprint.ends_with('='));

        // Re-import and compare.
        let again = import_private_key("again", &key.private_key, pass).unwrap();
        assert_eq!(again.fingerprint, key.fingerprint);
        assert_eq!(again.algorithm, alg);
        let pub_again = PublicKey::from_openssh(&key.public_key).unwrap();
        assert_eq!(fingerprint(&pub_again), key.fingerprint);

        if let Some(pass) = pass {
            assert_eq!(key.passphrase.as_deref(), Some(pass));
            let parsed = PrivateKey::from_openssh(&key.private_key).unwrap();
            assert!(parsed.is_encrypted());
            let err = import_private_key("x", &key.private_key, Some("wrong")).unwrap_err();
            assert!(err.to_string().contains("passphrase"), "{err}");
            let err = import_private_key("x", &key.private_key, None).unwrap_err();
            assert!(err.to_string().contains("passphrase"), "{err}");
        } else {
            assert!(key.passphrase.is_none());
        }
    }

    #[test]
    fn ed25519_roundtrip() {
        check_roundtrip(KeyAlgorithm::Ed25519, None);
        check_roundtrip(KeyAlgorithm::Ed25519, Some("hunter42"));
    }

    #[test]
    fn ecdsa_roundtrip() {
        check_roundtrip(KeyAlgorithm::EcdsaP256, None);
        check_roundtrip(KeyAlgorithm::EcdsaP384, Some("pw"));
    }

    #[test]
    fn rsa_roundtrip() {
        let key = generate_key(KeyAlgorithm::Rsa4096, "rsa", None).unwrap();
        assert!(key.public_key.starts_with("ssh-rsa "));
        let parsed = PrivateKey::from_openssh(&key.private_key).unwrap();
        match parsed.key_data() {
            ssh_key::private::KeypairData::Rsa(rsa) => {
                assert_eq!(
                    rsa.public().n().as_positive_bytes().unwrap().len() * 8,
                    4096
                )
            }
            _ => panic!("not rsa"),
        }
        let again = import_private_key("rsa", &key.private_key, None).unwrap();
        assert_eq!(again.fingerprint, key.fingerprint);
    }

    #[test]
    fn known_fingerprint() {
        // Fixed vector checked against `ssh-keygen -lf`.
        let b64 = "AAAAC3NzaC1lZDI1NTE5AAAAIJqEFygCOshGVndcj8dVwTO8Li1wCU2VqtKjpHkKDlor";
        let key = PublicKey::from_openssh(&format!("ssh-ed25519 {b64} fixture")).unwrap();
        let expected = "SHA256:JLWYuba9vCb9E5BVgIl8qt2KkGTZmDJAjlmxsSMVrAQ";
        assert_eq!(fingerprint(&key), expected);
        assert_eq!(
            fingerprint_of("ssh-ed25519", b64).as_deref(),
            Some(expected)
        );
        assert_eq!(public_key_base64(&key), b64);
    }

    #[test]
    fn imports_ssh_keygen_keys() {
        // PKCS#1 PEM RSA key (`ssh-keygen -m PEM`), converted to OpenSSH format on import.
        let rsa =
            import_private_key("rsa", include_str!("testdata/rsa2048_pkcs1.pem"), None).unwrap();
        assert_eq!(rsa.algorithm, KeyAlgorithm::Rsa4096);
        assert_eq!(
            rsa.fingerprint,
            "SHA256:tAsTPZ6HTOKh54CTjkcuHZMLujAB4dDWYniwr/tmtfw"
        );
        assert!(
            rsa.private_key
                .starts_with("-----BEGIN OPENSSH PRIVATE KEY-----")
        );

        // Passphrase-protected OpenSSH ECDSA P-384 key.
        let enc = include_str!("testdata/ecdsa384_encrypted");
        let err = import_private_key("enc", enc, None).unwrap_err();
        assert!(err.to_string().contains("passphrase"), "{err}");
        let err = import_private_key("enc", enc, Some("nope")).unwrap_err();
        assert!(err.to_string().contains("passphrase"), "{err}");
        let key = import_private_key("enc", enc, Some("s3cret")).unwrap();
        assert_eq!(key.algorithm, KeyAlgorithm::EcdsaP384);
        assert_eq!(
            key.fingerprint,
            "SHA256:AeZ0c49Jn4hoM54W1b+IFU1t1SnK5Gg35jQlfIPSk28"
        );
        assert!(
            PrivateKey::from_openssh(&key.private_key)
                .unwrap()
                .is_encrypted()
        );
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(import_private_key("x", "", None).is_err());
        assert!(
            import_private_key(
                "x",
                "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----",
                None
            )
            .is_err()
        );
    }
}
