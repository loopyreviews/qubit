//! First-run setup and settings saved from the dashboard.
//!
//! - **Setup token.** While the server has no accounts it keeps a one-time token (sealed in
//!   `server_meta`) and logs a `/setup#token=…` link. Whoever opens it creates the first account,
//!   which becomes a server administrator; the token is deleted in the same transaction, so two
//!   racing setups cannot both win. `qubit-server setup-link` prints the link again.
//! - **Email settings.** The provider configured in the dashboard, sealed under
//!   `QUBIT_SECRET_KEY` (purpose `Settings`). `QUBIT_SMTP_URL` overrides them.

use anyhow::{Context as _, Result};
use sqlx::Row as _;

use crate::auth::{hash_token, new_token};
use crate::config::Config;
use crate::db::Db;
use crate::mail::{self, EmailSettings, EmailSource, Mailer};
use crate::state::{EmailState, Keyring, Purpose};

pub const SETUP_TOKEN_NAME: &str = "setup_token";
pub const SETUP_TOKEN_AAD: &[u8] = b"server_meta/setup_token";
pub const EMAIL_SETTINGS_NAME: &str = "email_settings";
pub const EMAIL_SETTINGS_AAD: &[u8] = b"server_meta/email_settings";

pub async fn user_count<'c, E>(e: E) -> Result<i64, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Any>,
{
    sqlx::query("SELECT COUNT(*) AS n FROM users")
        .fetch_one(e)
        .await?
        .try_get::<i64, _>("n")
}

/// The setup token, creating it if the server has no accounts yet; `None` once set up.
pub async fn setup_token(db: &Db, keys: &Keyring) -> Result<Option<String>> {
    if user_count(&db.pool).await? > 0 {
        sqlx::query("DELETE FROM server_meta WHERE name = $1")
            .bind(SETUP_TOKEN_NAME)
            .execute(&db.pool)
            .await?;
        return Ok(None);
    }
    let read = || async {
        sqlx::query("SELECT value FROM server_meta WHERE name = $1")
            .bind(SETUP_TOKEN_NAME)
            .fetch_optional(&db.pool)
            .await
    };
    if read().await?.is_none() {
        let (token, _) = new_token("qbsetup_");
        sqlx::query("INSERT INTO server_meta (name, value) VALUES ($1, $2) ON CONFLICT (name) DO NOTHING")
            .bind(SETUP_TOKEN_NAME)
            .bind(keys.seal(Purpose::Settings, token.as_bytes(), SETUP_TOKEN_AAD))
            .execute(&db.pool)
            .await?;
    }
    let sealed: String = read().await?.context("setup token vanished")?.try_get("value")?;
    let (pt, _) = keys.open(Purpose::Settings, &sealed, SETUP_TOKEN_AAD)?;
    Ok(Some(String::from_utf8(pt.to_vec()).context("setup token is not text")?))
}

/// Whether `candidate` is the current setup token (compared by hash, in constant time).
pub async fn setup_token_matches(db: &Db, keys: &Keyring, candidate: &str) -> Result<bool> {
    let Some(token) = setup_token(db, keys).await? else {
        return Ok(false);
    };
    Ok(qubit_vault::crypto::ct_eq(hash_token(&token).as_bytes(), hash_token(candidate.trim()).as_bytes()))
}

/// Where the dashboard lives, for links in logs and emails.
pub fn base_url(cfg: &Config) -> String {
    if let Some(u) = cfg.web_url.as_ref().or(cfg.public_url.as_ref()) {
        return u.clone();
    }
    let port = cfg.listen.port();
    format!("http://localhost:{port}")
}

/// Where the web dashboard lives, if anywhere: `QUBIT_WEB_URL` / `QUBIT_PUBLIC_URL`, or this
/// server when it serves the dashboard itself.
pub fn web_url(cfg: &Config) -> Option<String> {
    cfg.web_url.clone().or_else(|| cfg.web_dir.as_ref().map(|_| base_url(cfg)))
}

pub fn setup_link(cfg: &Config, token: &str) -> String {
    format!("{}/setup#token={token}", base_url(cfg))
}

/// The saved email settings, if any.
pub async fn load_email_settings(db: &Db, keys: &Keyring) -> Result<Option<EmailSettings>> {
    let Some(row) = sqlx::query("SELECT value FROM server_meta WHERE name = $1")
        .bind(EMAIL_SETTINGS_NAME)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };
    let (pt, _) = keys.open(Purpose::Settings, &row.try_get::<String, _>("value")?, EMAIL_SETTINGS_AAD)?;
    Ok(Some(serde_json::from_slice(&pt).context("stored email settings are unreadable")?))
}

pub async fn save_email_settings(db: &Db, keys: &Keyring, s: Option<&EmailSettings>) -> Result<()> {
    match s {
        Some(s) => {
            let json = zeroize::Zeroizing::new(serde_json::to_vec(s)?);
            sqlx::query(
                "INSERT INTO server_meta (name, value) VALUES ($1, $2) \
                 ON CONFLICT (name) DO UPDATE SET value = excluded.value",
            )
            .bind(EMAIL_SETTINGS_NAME)
            .bind(keys.seal(Purpose::Settings, &json, EMAIL_SETTINGS_AAD))
            .execute(&db.pool)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM server_meta WHERE name = $1")
                .bind(EMAIL_SETTINGS_NAME)
                .execute(&db.pool)
                .await?;
        }
    }
    Ok(())
}

pub fn hello_name(cfg: &Config) -> Option<String> {
    mail::hello_name(cfg.public_url.as_deref(), cfg.smtp_helo.as_deref())
}

/// The email provider at startup: the environment wins, then saved settings.
pub async fn initial_email(cfg: &Config, db: &Db, keys: &Keyring, key_ok: bool) -> Result<EmailState> {
    if let (Some(url), Some(from)) = (&cfg.smtp_url, &cfg.smtp_from) {
        return Ok(EmailState {
            mailer: Some(Mailer::new(url, from, hello_name(cfg))?),
            source: Some(EmailSource::Env),
            settings: None,
        });
    }
    if !key_ok {
        return Ok(EmailState::default());
    }
    match load_email_settings(db, keys).await {
        Ok(Some(s)) => match s.mailer(hello_name(cfg)) {
            Ok(m) => Ok(EmailState {
                mailer: Some(m),
                source: Some(EmailSource::Settings),
                settings: Some(s),
            }),
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "saved email settings are invalid; email is off");
                Ok(EmailState::default())
            }
        },
        Ok(None) => Ok(EmailState::default()),
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "cannot read saved email settings; email is off");
            Ok(EmailState::default())
        }
    }
}

/// Log the first-run setup link when the server has no accounts.
pub async fn announce_setup(cfg: &Config, db: &Db, keys: &Keyring) -> Result<()> {
    if let Some(token) = setup_token(db, keys).await? {
        let link = setup_link(cfg, &token);
        tracing::warn!("First-run setup: open {link} to create the administrator account");
        if cfg.web_dir.is_none() && cfg.web_url.is_none() {
            tracing::warn!(
                "this server doesn't serve the dashboard (QUBIT_WEB_DIR is unset); use the official \
                 image, which includes it, or set QUBIT_WEB_URL to where it's served"
            );
        }
    }
    Ok(())
}
