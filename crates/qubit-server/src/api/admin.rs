//! First-run setup, the server administrator's settings (email provider) and email sign-in links.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use qubit_vault::proto::{
    MagicFinishRequest, MagicStartRequest, OkResponse as OkBody, RegisterRequest, SessionResponse,
    SetupCheckRequest, codes, normalize_email,
};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;

use super::account::{NewAccount, check_totp, create_account, setup_done};
use super::{audit, bundle, user_by_email, user_by_id, valid_email};
use crate::auth::{AuthUser, ClientIp, Scope, create_session, hash_token, new_token};
use crate::db::{get_uuid, now_ms};
use crate::error::{ApiError, ApiResult};
use crate::mail::{EmailSettings, EmailSource, Security};
use crate::setup;
use crate::state::{AppState, EmailState};

/// How long an email sign-in link works.
pub const MAGIC_LINK_TTL_MINUTES: u64 = 15;

fn rate_limited() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        codes::RATE_LIMITED,
        "too many attempts; wait a few minutes and try again",
    )
}

fn bad_setup_token() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        codes::SETUP_TOKEN_INVALID,
        "that setup token isn't right; copy the link from the server log again",
    )
}

// ---------------------------------------------------------------------------------------------
// First-run setup
// ---------------------------------------------------------------------------------------------

async fn check_setup_token(st: &AppState, ip: Option<&str>, token: &str) -> ApiResult<()> {
    if !st.limiter.check(&format!("setup|{}", ip.unwrap_or("-"))) {
        return Err(rate_limited());
    }
    if setup::user_count(&st.db.pool).await? > 0 {
        return Err(setup_done());
    }
    if !setup::setup_token_matches(&st.db, &st.keys, token).await? {
        return Err(bad_setup_token());
    }
    Ok(())
}

/// `POST /setup/check`: is this the setup token?
pub async fn setup_check(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<SetupCheckRequest>,
) -> ApiResult<Json<OkBody>> {
    check_setup_token(&st, ip.as_deref(), &req.token).await?;
    Ok(Json(OkBody { ok: true }))
}

/// `POST /setup/account` (header `X-Qubit-Setup`): create the administrator account. The body is
/// a normal registration, built in the browser by the vault's own code compiled to WebAssembly.
pub async fn setup_account(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> ApiResult<Json<SessionResponse>> {
    let token = headers
        .get("x-qubit-setup")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(bad_setup_token)?;
    check_setup_token(&st, ip.as_deref(), token).await?;
    let session = create_account(&st, ip.as_deref(), &req, NewAccount::Setup).await?;
    tracing::info!(email = %session.account.email, "first-run setup finished: administrator account created");
    Ok(Json(session))
}

// ---------------------------------------------------------------------------------------------
// Server administration
// ---------------------------------------------------------------------------------------------

#[derive(Serialize)]
pub struct SesView {
    region: String,
    access_key_id: String,
}

#[derive(Serialize)]
pub struct SmtpView {
    host: String,
    port: u16,
    security: Security,
    username: String,
}

/// The email provider as the dashboard shows it. Never contains a secret.
#[derive(Serialize)]
pub struct EmailView {
    configured: bool,
    source: Option<EmailSource>,
    provider: Option<&'static str>,
    from: Option<String>,
    ses: Option<SesView>,
    smtp: Option<SmtpView>,
    editable: bool,
    password_required: bool,
}

fn email_view(st: &AppState, user: &AuthUser) -> EmailView {
    let e = st.email_state();
    let mut v = EmailView {
        configured: e.mailer.is_some(),
        source: e.source,
        provider: None,
        from: None,
        ses: None,
        smtp: None,
        editable: e.source != Some(EmailSource::Env),
        password_required: user.scope != Scope::Full,
    };
    match (&e.source, &e.settings) {
        (Some(EmailSource::Env), _) => {
            v.provider = Some("smtp");
            v.from = st.cfg.smtp_from.clone();
        }
        (_, Some(EmailSettings::Ses { region, access_key_id, from, .. })) => {
            v.provider = Some("ses");
            v.from = Some(from.clone());
            v.ses = Some(SesView {
                region: region.clone(),
                access_key_id: access_key_id.clone(),
            });
        }
        (_, Some(EmailSettings::Smtp { host, port, security, username, from, .. })) => {
            v.provider = Some("smtp");
            v.from = Some(from.clone());
            v.smtp = Some(SmtpView {
                host: host.clone(),
                port: *port,
                security: *security,
                username: username.clone(),
            });
        }
        _ => {}
    }
    v
}

#[derive(Serialize)]
pub struct Overview {
    version: &'static str,
    users: i64,
    orgs: i64,
    signups_allowed: bool,
    public_url: Option<String>,
    web_url: Option<String>,
    email: EmailView,
}

/// `GET /admin/overview`
pub async fn overview(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Overview>> {
    user.require_server_admin()?;
    let orgs: i64 = sqlx::query("SELECT COUNT(*) AS n FROM orgs")
        .fetch_one(&st.db.pool)
        .await?
        .try_get("n")?;
    Ok(Json(Overview {
        version: env!("CARGO_PKG_VERSION"),
        users: setup::user_count(&st.db.pool).await?,
        orgs,
        signups_allowed: st.cfg.allow_signups,
        public_url: st.cfg.public_url.clone(),
        web_url: setup::web_url(&st.cfg),
        email: email_view(&st, &user),
    }))
}

/// `GET /admin/email`
pub async fn get_email(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<EmailView>> {
    user.require_server_admin()?;
    Ok(Json(email_view(&st, &user)))
}

/// `PUT /admin/email` body: [`EmailSettings`], except that the secret may be left out to keep the
/// saved one.
#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase")]
pub enum EmailInput {
    Ses {
        region: String,
        access_key_id: String,
        #[serde(default)]
        secret_access_key: Option<String>,
        from: String,
    },
    Smtp {
        host: String,
        port: u16,
        security: Security,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: Option<String>,
        from: String,
    },
}

/// Fill a missing secret from the saved settings when they're for the same account.
fn complete(input: EmailInput, saved: Option<&EmailSettings>) -> ApiResult<EmailSettings> {
    let nonempty = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(match input {
        EmailInput::Ses { region, access_key_id, secret_access_key, from } => {
            let access_key_id = access_key_id.trim().to_string();
            let secret = match (nonempty(secret_access_key), saved) {
                (Some(s), _) => s,
                (None, Some(EmailSettings::Ses { access_key_id: k, secret_access_key: s, .. })) if *k == access_key_id => {
                    s.clone()
                }
                (None, _) => return Err(ApiError::bad_request("enter the secret access key")),
            };
            EmailSettings::Ses {
                region: region.trim().to_string(),
                access_key_id,
                secret_access_key: secret,
                from: from.trim().to_string(),
            }
        }
        EmailInput::Smtp { host, port, security, username, password, from } => {
            let host = host.trim().to_ascii_lowercase();
            let username = username.trim().to_string();
            let password = match (password.filter(|p| !p.is_empty()), saved) {
                (Some(p), _) => p,
                (None, _) if username.is_empty() => String::new(),
                (None, Some(EmailSettings::Smtp { host: h, username: u, password: p, .. }))
                    if *h == host && *u == username =>
                {
                    p.clone()
                }
                (None, _) => return Err(ApiError::bad_request("enter the SMTP password")),
            };
            EmailSettings::Smtp {
                host,
                port,
                security,
                username,
                password,
                from: from.trim().to_string(),
            }
        }
    })
}

fn require_editable(st: &AppState, user: &AuthUser) -> ApiResult<()> {
    user.require_server_admin()?;
    if st.email_state().source == Some(EmailSource::Env) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            codes::EMAIL_FROM_ENV,
            "email is set by QUBIT_SMTP_URL on the server; change it there",
        ));
    }
    user.require_full()
}

fn email_failed(status: StatusCode, e: &anyhow::Error) -> ApiError {
    ApiError::new(status, codes::EMAIL_FAILED, format!("{e:#}"))
}

/// `PUT /admin/email`: log in to the provider, then save and switch to it.
pub async fn put_email(
    State(st): State<AppState>,
    user: AuthUser,
    Json(input): Json<EmailInput>,
) -> ApiResult<Json<EmailView>> {
    require_editable(&st, &user)?;
    if !st.limiter.check(&format!("emailcfg|{}", user.id)) {
        return Err(rate_limited());
    }
    let saved = st.email_state().settings;
    let settings = complete(input, saved.as_ref())?;
    settings.validate().map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let mailer = settings
        .mailer(setup::hello_name(&st.cfg))
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    mailer
        .verify()
        .await
        .map_err(|e| email_failed(StatusCode::UNPROCESSABLE_ENTITY, &e))?;
    setup::save_email_settings(&st.db, &st.keys, Some(&settings)).await?;
    let provider = match &settings {
        EmailSettings::Ses { region, .. } => format!("Amazon SES ({region})"),
        EmailSettings::Smtp { host, .. } => format!("SMTP ({host})"),
    };
    st.set_email(EmailState {
        mailer: Some(mailer),
        source: Some(EmailSource::Settings),
        settings: Some(settings),
    });
    audit(&st.db.pool, None, Some(user.id), &user.email, "server.email_configured", &provider, user.ip.as_deref()).await?;
    Ok(Json(email_view(&st, &user)))
}

/// `DELETE /admin/email`
pub async fn delete_email(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<EmailView>> {
    require_editable(&st, &user)?;
    setup::save_email_settings(&st.db, &st.keys, None).await?;
    st.set_email(EmailState::default());
    audit(&st.db.pool, None, Some(user.id), &user.email, "server.email_removed", "email", user.ip.as_deref()).await?;
    Ok(Json(email_view(&st, &user)))
}

#[derive(Deserialize, Default)]
pub struct TestEmailRequest {
    #[serde(default)]
    to: Option<String>,
}

/// `POST /admin/email/test`
pub async fn test_email(
    State(st): State<AppState>,
    user: AuthUser,
    body: Option<Json<TestEmailRequest>>,
) -> ApiResult<Json<OkBody>> {
    user.require_server_admin()?;
    let to = body
        .and_then(|Json(b)| b.to)
        .map(|t| normalize_email(&t))
        .unwrap_or_else(|| user.email.clone());
    if !valid_email(&to) {
        return Err(ApiError::bad_request("invalid email address"));
    }
    let Some(mailer) = st.mailer() else {
        return Err(email_not_configured());
    };
    if !st.limiter.check(&format!("emailtest|{}", user.id)) {
        return Err(rate_limited());
    }
    mailer
        .send_test(&to, &setup::base_url(&st.cfg))
        .await
        .map_err(|e| email_failed(StatusCode::BAD_GATEWAY, &e))?;
    Ok(Json(OkBody { ok: true }))
}

pub(super) fn email_not_configured() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        codes::EMAIL_NOT_CONFIGURED,
        "this server can't send email yet",
    )
}

// ---------------------------------------------------------------------------------------------
// Email sign-in links
// ---------------------------------------------------------------------------------------------

/// `POST /auth/magic/start`: email a one-time sign-in link. Always `ok` for a well-formed request,
/// so the answer doesn't reveal whether an account exists; the email is sent in the background.
pub async fn magic_start(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<MagicStartRequest>,
) -> ApiResult<Json<OkBody>> {
    let email = normalize_email(&req.email);
    if !valid_email(&email) {
        return Err(ApiError::bad_request("invalid email address"));
    }
    let (Some(mailer), Some(web)) = (st.mailer(), setup::web_url(&st.cfg)) else {
        return Err(email_not_configured());
    };
    let ip_key = format!("magic|{}", ip.as_deref().unwrap_or("-"));
    if !st.limiter.check(&format!("{ip_key}|{email}")) || !st.limiter.check(&ip_key) {
        return Err(rate_limited());
    }
    let Some(user) = user_by_email(&st, &email).await? else {
        return Ok(Json(OkBody { ok: true }));
    };
    let (token, token_hash) = new_token("qbm_");
    let now = now_ms();
    let ttl_ms = (MAGIC_LINK_TTL_MINUTES * 60 * 1000) as i64;
    sqlx::query("DELETE FROM magic_links WHERE expires_at < $1")
        .bind(now)
        .execute(&st.db.pool)
        .await?;
    sqlx::query(
        "INSERT INTO magic_links (token_hash, user_id, created_at, expires_at, ip) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(token_hash)
    .bind(user.id.to_string())
    .bind(now)
    .bind(now + ttl_ms)
    .bind(ip.clone())
    .execute(&st.db.pool)
    .await?;
    audit(&st.db.pool, None, Some(user.id), &email, "account.email_link_sent", &email, ip.as_deref()).await?;
    let link = format!("{web}/signin/magic#token={token}");
    tokio::spawn(async move {
        if let Err(e) = mailer.send_magic_link(&email, &link, MAGIC_LINK_TTL_MINUTES).await {
            tracing::warn!(error = %format!("{e:#}"), "sign-in link email failed");
        }
    });
    Ok(Json(OkBody { ok: true }))
}

fn magic_invalid() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        codes::MAGIC_LINK_INVALID,
        "this sign-in link has expired or was already used",
    )
}

/// `POST /auth/magic/finish`: trade a sign-in link for a web session. With two-factor on, the
/// code is required too; the link is only used up once everything checks out.
pub async fn magic_finish(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<MagicFinishRequest>,
) -> ApiResult<Json<SessionResponse>> {
    if !st.limiter.check(&format!("magicfinish|{}", ip.as_deref().unwrap_or("-"))) {
        return Err(rate_limited());
    }
    let token_hash = hash_token(req.token.trim());
    let row = sqlx::query("SELECT user_id, expires_at FROM magic_links WHERE token_hash = $1")
        .bind(&token_hash)
        .fetch_optional(&st.db.pool)
        .await?
        .ok_or_else(magic_invalid)?;
    if row.try_get::<i64, _>("expires_at")? < now_ms() {
        return Err(magic_invalid());
    }
    let user = user_by_id(&st, get_uuid(&row, "user_id")?).await?;
    check_totp(&st, &user, req.totp.as_deref(), ip.as_deref()).await?;
    let mut tx = st.db.begin_write().await?;
    let used = sqlx::query("DELETE FROM magic_links WHERE token_hash = $1")
        .bind(&token_hash)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if used != 1 {
        return Err(magic_invalid());
    }
    let (token, expires_at) = create_session(&mut tx, &st, user.id, ip.as_deref(), Some("Email link"), Scope::Web).await?;
    audit(&mut *tx, None, Some(user.id), &user.email, "account.email_signin", &user.email, ip.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(SessionResponse {
        token,
        expires_at,
        account: bundle(&user),
    }))
}
