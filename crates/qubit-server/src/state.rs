//! Shared server state: config, database, derived server keys, rate limiter, metrics, mailer.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use std::sync::atomic::AtomicBool;

use qubit_vault::crypto::{self, SymKey};
use qubit_vault::proto::{b64d, b64e};
use zeroize::Zeroizing;

use crate::config::Config;
use crate::db::Db;
use crate::mail::Mailer;

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

pub struct Inner {
    pub cfg: Config,
    pub db: Db,
    pub keys: Keyring,
    /// Result of the startup key check; `/readyz` fails while this is false.
    pub key_ok: AtomicBool,
    pub limiter: RateLimiter,
    pub metrics: Metrics,
    /// The email provider: from the environment, or saved from the dashboard (swappable).
    pub email: std::sync::RwLock<EmailState>,
    /// Stripe billing; `None` unless `QUBIT_STRIPE_SECRET_KEY` is set.
    pub billing: Option<crate::billing::Stripe>,
    /// A valid stored hash of a random auth key, verified on logins for unknown emails so both
    /// paths cost one Argon2id evaluation.
    pub dummy_auth_hash: String,
}

/// What sends email right now, and where its configuration came from.
#[derive(Clone, Default)]
pub struct EmailState {
    pub mailer: Option<Mailer>,
    pub source: Option<crate::mail::EmailSource>,
    /// The saved settings (with secrets) when `source` is `Settings`.
    pub settings: Option<crate::mail::EmailSettings>,
}

impl Inner {
    /// The current mailer, if email is configured.
    pub fn mailer(&self) -> Option<Mailer> {
        self.email.read().unwrap().mailer.clone()
    }

    pub fn email_state(&self) -> EmailState {
        self.email.read().unwrap().clone()
    }

    pub fn set_email(&self, e: EmailState) {
        *self.email.write().unwrap() = e;
    }
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// What a server-sealed value protects; each purpose has its own subkey.
#[derive(Clone, Copy, Debug)]
pub enum Purpose {
    /// Org SSH CA private keys.
    Ca,
    /// Invite tokens (so admins can re-copy pending invites).
    Invite,
    /// TOTP secrets.
    Totp,
    /// The known test value that proves the configured key is the right one.
    KeyCheck,
    /// Server settings saved from the dashboard (email provider credentials, the setup token).
    Settings,
}

/// Independent subkeys derived from one `QUBIT_SECRET_KEY` (HMAC-SHA-256 as a PRF).
pub struct ServerKeys {
    pub ca: SymKey,
    pub prelogin: SymKey,
    pub invite: SymKey,
    pub totp: SymKey,
    pub key_check: SymKey,
    pub settings: SymKey,
}

impl ServerKeys {
    pub fn derive(secret: &[u8; 32]) -> Self {
        let d = |label: &[u8]| SymKey::from_bytes(crypto::hmac_sha256(secret, label));
        Self {
            ca: d(b"qubit-server/v1/ssh-ca-at-rest"),
            prelogin: d(b"qubit-server/v1/prelogin-fake-salt"),
            invite: d(b"qubit-server/v1/invite-token"),
            totp: d(b"qubit-server/v1/totp-at-rest"),
            key_check: d(b"qubit-server/v1/key-check"),
            settings: d(b"qubit-server/v1/settings-at-rest"),
        }
    }

    fn for_purpose(&self, p: Purpose) -> &SymKey {
        match p {
            Purpose::Ca => &self.ca,
            Purpose::Invite => &self.invite,
            Purpose::Totp => &self.totp,
            Purpose::KeyCheck => &self.key_check,
            Purpose::Settings => &self.settings,
        }
    }
}

/// `QUBIT_SECRET_KEY` (current: encrypts and decrypts) plus `QUBIT_SECRET_KEY_PREVIOUS`
/// (decrypt only, during a rotation).
pub struct Keyring {
    pub current: ServerKeys,
    pub previous: Vec<ServerKeys>,
}

impl Keyring {
    pub fn new(current: &[u8; 32], previous: &[[u8; 32]]) -> Self {
        Self {
            current: ServerKeys::derive(current),
            previous: previous.iter().map(ServerKeys::derive).collect(),
        }
    }

    /// Encrypt under the current key; base64 output.
    pub fn seal(&self, p: Purpose, plaintext: &[u8], aad: &[u8]) -> String {
        b64e(crypto::seal(self.current.for_purpose(p), plaintext, aad))
    }

    /// Decrypt with the current key, then each previous key. The flag is `true` when only a
    /// previous key worked (the value should be re-encrypted by `rotate-secret-key`).
    pub fn open(&self, p: Purpose, sealed_b64: &str, aad: &[u8]) -> anyhow::Result<(Zeroizing<Vec<u8>>, bool)> {
        let sealed = b64d(sealed_b64)?;
        if let Ok(pt) = crypto::open(self.current.for_purpose(p), &sealed, aad) {
            return Ok((pt, false));
        }
        for k in &self.previous {
            if let Ok(pt) = crypto::open(k.for_purpose(p), &sealed, aad) {
                return Ok((pt, true));
            }
        }
        anyhow::bail!(
            "cannot decrypt server-sealed {p:?} value: QUBIT_SECRET_KEY (and QUBIT_SECRET_KEY_PREVIOUS) do not match the key it was written with"
        )
    }

    pub fn open_current_only(&self, p: Purpose, sealed_b64: &str, aad: &[u8]) -> bool {
        b64d(sealed_b64)
            .ok()
            .is_some_and(|s| crypto::open(self.current.for_purpose(p), &s, aad).is_ok())
    }
}

/// Sliding-window limiter keyed by an arbitrary string (we use `ip|email`).
pub struct RateLimiter {
    window: Duration,
    max: u32,
    hits: std::sync::Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn new(max: u32, window: Duration) -> Self {
        Self {
            window,
            max: max.max(1),
            hits: Default::default(),
        }
    }

    /// Record an attempt; `false` when the key is over its budget.
    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self.hits.lock().unwrap();
        if map.len() > 50_000 {
            map.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < self.window));
        }
        let q = map.entry(key.to_string()).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= self.window) {
            q.pop_front();
        }
        if q.len() as u32 >= self.max {
            return false;
        }
        q.push_back(now);
        true
    }

    pub fn reset(&self, key: &str) {
        self.hits.lock().unwrap().remove(key);
    }
}

/// Prometheus counters, rendered by hand in text exposition format.
#[derive(Default)]
pub struct Metrics {
    pub http_2xx: AtomicU64,
    pub http_3xx: AtomicU64,
    pub http_4xx: AtomicU64,
    pub http_5xx: AtomicU64,
    pub logins_ok: AtomicU64,
    pub logins_failed: AtomicU64,
    pub logins_rate_limited: AtomicU64,
    pub registrations: AtomicU64,
    pub items_pushed: AtomicU64,
    pub push_conflicts: AtomicU64,
    pub key_rotations: AtomicU64,
    pub certs_issued: AtomicU64,
    pub certs_denied: AtomicU64,
}

impl Metrics {
    pub fn inc(c: &AtomicU64) {
        c.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add(c: &AtomicU64, n: u64) {
        c.fetch_add(n, Ordering::Relaxed);
    }

    pub fn render(&self, db_up: bool, backend: &str) -> String {
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let mut s = String::new();
        let mut counter = |name: &str, help: &str, rows: &[(&str, u64)]| {
            s.push_str(&format!("# HELP {name} {help}\n# TYPE {name} counter\n"));
            for (labels, v) in rows {
                if labels.is_empty() {
                    s.push_str(&format!("{name} {v}\n"));
                } else {
                    s.push_str(&format!("{name}{{{labels}}} {v}\n"));
                }
            }
        };
        counter(
            "qubit_http_requests_total",
            "HTTP responses by status class.",
            &[
                ("class=\"2xx\"", g(&self.http_2xx)),
                ("class=\"3xx\"", g(&self.http_3xx)),
                ("class=\"4xx\"", g(&self.http_4xx)),
                ("class=\"5xx\"", g(&self.http_5xx)),
            ],
        );
        counter(
            "qubit_logins_total",
            "Login attempts by result.",
            &[
                ("result=\"ok\"", g(&self.logins_ok)),
                ("result=\"failed\"", g(&self.logins_failed)),
                ("result=\"rate_limited\"", g(&self.logins_rate_limited)),
            ],
        );
        counter("qubit_registrations_total", "Accounts registered.", &[("", g(&self.registrations))]);
        counter("qubit_items_pushed_total", "Item writes accepted.", &[("", g(&self.items_pushed))]);
        counter("qubit_push_conflicts_total", "Item writes rejected as conflicts.", &[("", g(&self.push_conflicts))]);
        counter("qubit_key_rotations_total", "Vault key rotations.", &[("", g(&self.key_rotations))]);
        counter(
            "qubit_ssh_certificates_total",
            "SSH certificate requests by result.",
            &[
                ("result=\"issued\"", g(&self.certs_issued)),
                ("result=\"denied\"", g(&self.certs_denied)),
            ],
        );
        s.push_str("# HELP qubit_db_up Whether the last database ping succeeded.\n# TYPE qubit_db_up gauge\n");
        s.push_str(&format!("qubit_db_up {}\n", u8::from(db_up)));
        s.push_str("# HELP qubit_build_info Build information.\n# TYPE qubit_build_info gauge\n");
        s.push_str(&format!(
            "qubit_build_info{{version=\"{}\",database=\"{backend}\"}} 1\n",
            env!("CARGO_PKG_VERSION")
        ));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_blocks_after_budget() {
        let l = RateLimiter::new(3, Duration::from_secs(60));
        assert!(l.check("a"));
        assert!(l.check("a"));
        assert!(l.check("a"));
        assert!(!l.check("a"));
        assert!(l.check("b"));
        l.reset("a");
        assert!(l.check("a"));
    }

    #[test]
    fn server_keys_are_independent() {
        let k = ServerKeys::derive(&[1u8; 32]);
        assert_ne!(k.ca, k.prelogin);
        assert_ne!(k.invite, k.totp);
        assert_ne!(ServerKeys::derive(&[2u8; 32]).ca, k.ca);
    }

    #[test]
    fn keyring_rotation() {
        let old = Keyring::new(&[1u8; 32], &[]);
        let sealed = old.seal(Purpose::Ca, b"ca-seed", b"org");
        let rotated = Keyring::new(&[2u8; 32], &[[1u8; 32]]);
        let (pt, via_previous) = rotated.open(Purpose::Ca, &sealed, b"org").unwrap();
        assert_eq!(&**pt, b"ca-seed");
        assert!(via_previous);
        assert!(!rotated.open_current_only(Purpose::Ca, &sealed, b"org"));
        assert!(Keyring::new(&[3u8; 32], &[]).open(Purpose::Ca, &sealed, b"org").is_err());
        assert!(old.open(Purpose::Invite, &sealed, b"org").is_err(), "purposes are separated");
        assert!(old.open(Purpose::Ca, &sealed, b"other").is_err());
    }
}
