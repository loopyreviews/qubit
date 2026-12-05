//! Environment configuration.
//!
//! Contract (the Kubernetes deployment is written against exactly these names):
//!
//! | Variable | Default | Meaning |
//! |---|---|---|
//! | `QUBIT_LISTEN` | `0.0.0.0:8787` | Listen address |
//! | `DATABASE_URL` | `sqlite:///data/qubit.db` | `sqlite://...` or `postgres://...` |
//! | `QUBIT_PUBLIC_URL` | unset | External base URL, used in invite links |
//! | `QUBIT_SECRET_KEY` | required | base64 of 32 random bytes |
//! | `QUBIT_ALLOW_SIGNUPS` | `true` | Allow new account registration |
//! | `QUBIT_SMTP_URL` / `QUBIT_SMTP_FROM` | unset | Send invite emails |
//! | `RUST_LOG` | `info` | Log filter |
//!
//! Optional extras: `QUBIT_METRICS_LISTEN` (`0.0.0.0:9787`, Prometheus `/metrics`, kept off
//! the public port), `QUBIT_SECRET_KEY_PREVIOUS` (comma-separated older secret keys, accepted
//! for decryption during a key rotation), `QUBIT_SESSION_TTL_HOURS` (720),
//! `QUBIT_INVITE_TTL_HOURS` (168), `QUBIT_TRUST_PROXY` (`false`; when `true` the client IP is the
//! LAST `X-Forwarded-For` entry), `QUBIT_DB_MAX_CONNECTIONS` (10),
//! `QUBIT_LOGIN_ATTEMPTS_PER_15MIN` (10), `QUBIT_SMTP_HELO` (EHLO name; defaults to the host of
//! `QUBIT_PUBLIC_URL`), `QUBIT_WEB_URL` (where the web dashboard lives, for email sign-in links
//! and Stripe return links; defaults to `QUBIT_PUBLIC_URL`) and `QUBIT_WEB_DIR` (a built
//! dashboard, `app.html` + `app-assets/`, that the server then serves itself; the image sets
//! `/usr/share/qubit/web`).
//!
//! Email can also be configured from the dashboard (Server → Email); `QUBIT_SMTP_URL` wins over
//! those settings and makes them read-only.
//!
//! Billing is off unless `QUBIT_STRIPE_SECRET_KEY` is set, so a self-hosted server has no plans and
//! no member limits. With it on: `QUBIT_STRIPE_WEBHOOK_SECRET` (required),
//! `QUBIT_STRIPE_PRICE_LOOKUP_KEY` (`qubit_business_monthly`), `QUBIT_STRIPE_PORTAL_CONFIGURATION`
//! (optional `bpc_…`), `QUBIT_STRIPE_API_URL` (`https://api.stripe.com`), `QUBIT_FREE_MEMBER_LIMIT`
//! (1, members an organization may have without the paid plan).

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;

pub const DEFAULT_LISTEN: &str = "0.0.0.0:8787";
pub const DEFAULT_DATABASE_URL: &str = "sqlite:///data/qubit.db";
pub const DEFAULT_METRICS_LISTEN: &str = "0.0.0.0:9787";

#[derive(Clone)]
pub struct Config {
    pub listen: SocketAddr,
    /// Prometheus `/metrics` listener (`None` disables it).
    pub metrics_listen: Option<SocketAddr>,
    pub database_url: String,
    pub public_url: Option<String>,
    pub secret_key: [u8; 32],
    /// Older secret keys, tried for decryption only (`QUBIT_SECRET_KEY_PREVIOUS`).
    pub previous_secret_keys: Vec<[u8; 32]>,
    pub allow_signups: bool,
    pub smtp_url: Option<String>,
    pub smtp_from: Option<String>,
    /// EHLO name for SMTP (`QUBIT_SMTP_HELO`); defaults to the host of `QUBIT_PUBLIC_URL`.
    pub smtp_helo: Option<String>,
    pub session_ttl: Duration,
    pub invite_ttl: Duration,
    pub trust_proxy: bool,
    pub db_max_connections: u32,
    pub login_attempts_per_window: u32,
    /// Base URL of the web dashboard (`QUBIT_WEB_URL`, else `QUBIT_PUBLIC_URL`).
    pub web_url: Option<String>,
    /// A built dashboard to serve (`QUBIT_WEB_DIR`).
    pub web_dir: Option<std::path::PathBuf>,
    /// Stripe billing; `None` (the default, and every self-hosted server) means no plans or limits.
    pub billing: Option<BillingConfig>,
}

/// Stripe settings, present only when `QUBIT_STRIPE_SECRET_KEY` is set.
#[derive(Clone)]
pub struct BillingConfig {
    pub secret_key: String,
    pub webhook_secret: String,
    /// Lookup key of the paid plan's monthly price.
    pub price_lookup_key: String,
    pub portal_configuration: Option<String>,
    pub api_url: String,
    /// Members an organization may have on the free plan.
    pub free_member_limit: u32,
    /// Base URL of the web dashboard, for Checkout and portal return links.
    pub web_url: String,
}

/// `QUBIT_WEB_URL`, else `QUBIT_PUBLIC_URL`, without a trailing slash.
fn web_url_from_env(public_url: Option<&str>) -> Option<String> {
    env("QUBIT_WEB_URL")
        .or_else(|| public_url.map(str::to_string))
        .map(|u| u.trim_end_matches('/').to_string())
}

impl BillingConfig {
    fn from_env(web_url: Option<&str>) -> Result<Option<Self>> {
        let Some(secret_key) = env("QUBIT_STRIPE_SECRET_KEY") else {
            return Ok(None);
        };
        let webhook_secret = env("QUBIT_STRIPE_WEBHOOK_SECRET")
            .ok_or_else(|| anyhow!("QUBIT_STRIPE_WEBHOOK_SECRET is required when QUBIT_STRIPE_SECRET_KEY is set"))?;
        let web_url = web_url
            .ok_or_else(|| anyhow!("QUBIT_WEB_URL (or QUBIT_PUBLIC_URL) is required when billing is on"))?;
        Ok(Some(Self {
            secret_key,
            webhook_secret,
            price_lookup_key: env("QUBIT_STRIPE_PRICE_LOOKUP_KEY").unwrap_or_else(|| "qubit_business_monthly".into()),
            portal_configuration: env("QUBIT_STRIPE_PORTAL_CONFIGURATION"),
            api_url: env("QUBIT_STRIPE_API_URL")
                .unwrap_or_else(|| "https://api.stripe.com".into())
                .trim_end_matches('/')
                .to_string(),
            free_member_limit: env_u64("QUBIT_FREE_MEMBER_LIMIT", 1)?.max(1) as u32,
            web_url: web_url.to_string(),
        }))
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("listen", &self.listen)
            .field("metrics_listen", &self.metrics_listen)
            .field("previous_secret_keys", &self.previous_secret_keys.len())
            .field("database", &redact_url(&self.database_url))
            .field("public_url", &self.public_url)
            .field("allow_signups", &self.allow_signups)
            .field("smtp", &self.smtp_url.as_deref().map(redact_url))
            .field("session_ttl", &self.session_ttl)
            .field("trust_proxy", &self.trust_proxy)
            .field("web_url", &self.web_url)
            .field("web_dir", &self.web_dir)
            .field("billing", &self.billing.is_some())
            .finish_non_exhaustive()
    }
}

/// Hide the password part of a URL for logging.
pub fn redact_url(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => {
            let creds = &url[s + 3..at];
            let user = creds.split(':').next().unwrap_or("");
            format!("{}://{}:***@{}", &url[..s], user, &url[at + 1..])
        }
        _ => url.to_string(),
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn env_bool(name: &str, default: bool) -> Result<bool> {
    match env(name).map(|v| v.to_ascii_lowercase()) {
        None => Ok(default),
        Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on") => Ok(true),
        Some(v) if matches!(v.as_str(), "0" | "false" | "no" | "off") => Ok(false),
        Some(v) => bail!("{name}: expected true/false, got {v:?}"),
    }
}

fn env_u64(name: &str, default: u64) -> Result<u64> {
    env(name)
        .map(|v| v.parse::<u64>().with_context(|| format!("{name}: not a number")))
        .unwrap_or(Ok(default))
}

/// Decode `QUBIT_SECRET_KEY` (standard or URL-safe base64 of exactly 32 bytes).
pub fn parse_secret_key(s: &str) -> Result<[u8; 32]> {
    let s = s.trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(s)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(s))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(s))
        .map_err(|_| anyhow!("QUBIT_SECRET_KEY is not valid base64"))?;
    bytes.as_slice().try_into().map_err(|_| {
        anyhow!(
            "QUBIT_SECRET_KEY must decode to exactly 32 bytes (got {}); generate one with \
             `openssl rand -base64 32` or `qubit-server gen-secret`",
            bytes.len()
        )
    })
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let listen = env("QUBIT_LISTEN").unwrap_or_else(|| DEFAULT_LISTEN.into());
        let listen: SocketAddr = listen
            .parse()
            .with_context(|| format!("QUBIT_LISTEN: invalid socket address {listen:?}"))?;
        let secret = env("QUBIT_SECRET_KEY").ok_or_else(|| {
            anyhow!(
                "QUBIT_SECRET_KEY is required (base64 of 32 random bytes). It encrypts org SSH CA \
                 keys at rest; back it up. Generate one with `openssl rand -base64 32`."
            )
        })?;
        let smtp_url = env("QUBIT_SMTP_URL");
        let smtp_from = env("QUBIT_SMTP_FROM");
        if smtp_url.is_some() && smtp_from.is_none() {
            bail!("QUBIT_SMTP_FROM is required when QUBIT_SMTP_URL is set");
        }
        let metrics_listen = match env("QUBIT_METRICS_LISTEN").as_deref() {
            Some("off" | "none" | "disabled") => None,
            other => {
                let v = other.unwrap_or(DEFAULT_METRICS_LISTEN);
                Some(v.parse().with_context(|| {
                    format!("QUBIT_METRICS_LISTEN: invalid socket address {v:?}")
                })?)
            }
        };
        let previous_secret_keys = env("QUBIT_SECRET_KEY_PREVIOUS")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|k| !k.is_empty())
                    .map(|k| parse_secret_key(k).context("QUBIT_SECRET_KEY_PREVIOUS"))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        let public_url = env("QUBIT_PUBLIC_URL").map(|u| u.trim_end_matches('/').to_string());
        let web_url = web_url_from_env(public_url.as_deref());
        let billing = BillingConfig::from_env(web_url.as_deref())?;
        let web_dir = env("QUBIT_WEB_DIR").map(std::path::PathBuf::from);
        if let Some(d) = &web_dir
            && !d.join("app.html").is_file()
        {
            bail!("QUBIT_WEB_DIR: {} has no app.html", d.display());
        }
        Ok(Self {
            web_url,
            web_dir,
            listen,
            metrics_listen,
            previous_secret_keys,
            billing,
            database_url: env("DATABASE_URL").unwrap_or_else(|| DEFAULT_DATABASE_URL.into()),
            public_url,
            secret_key: parse_secret_key(&secret)?,
            allow_signups: env_bool("QUBIT_ALLOW_SIGNUPS", true)?,
            smtp_url,
            smtp_from,
            smtp_helo: env("QUBIT_SMTP_HELO"),
            session_ttl: Duration::from_secs(env_u64("QUBIT_SESSION_TTL_HOURS", 720)? * 3600),
            invite_ttl: Duration::from_secs(env_u64("QUBIT_INVITE_TTL_HOURS", 168)? * 3600),
            trust_proxy: env_bool("QUBIT_TRUST_PROXY", false)?,
            db_max_connections: env_u64("QUBIT_DB_MAX_CONNECTIONS", 10)? as u32,
            login_attempts_per_window: env_u64("QUBIT_LOGIN_ATTEMPTS_PER_15MIN", 10)? as u32,
        })
    }

    /// A config for tests and embedding: random secret, signups on, no SMTP.
    pub fn for_database(database_url: impl Into<String>) -> Self {
        Self {
            listen: "127.0.0.1:0".parse().expect("valid addr"),
            metrics_listen: None,
            previous_secret_keys: Vec::new(),
            database_url: database_url.into(),
            public_url: None,
            secret_key: qubit_vault::crypto::random_bytes(),
            allow_signups: true,
            smtp_url: None,
            smtp_from: None,
            smtp_helo: None,
            session_ttl: Duration::from_secs(720 * 3600),
            invite_ttl: Duration::from_secs(168 * 3600),
            trust_proxy: false,
            db_max_connections: 10,
            login_attempts_per_window: 10,
            web_url: None,
            web_dir: None,
            billing: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_key_parsing() {
        let k = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
        assert_eq!(parse_secret_key(&k).unwrap(), [7u8; 32]);
        assert!(parse_secret_key("c2hvcnQ=").is_err());
        assert!(parse_secret_key("!!!").is_err());
    }

    #[test]
    fn url_redaction() {
        assert_eq!(
            redact_url("postgres://qubit:s3cret@db:5432/qubit"),
            "postgres://qubit:***@db:5432/qubit"
        );
        assert_eq!(redact_url("sqlite:///data/qubit.db"), "sqlite:///data/qubit.db");
    }
}
