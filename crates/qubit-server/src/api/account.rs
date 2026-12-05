//! Pre-login, registration, login/logout, recovery and TOTP.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use qubit_vault::crypto::{self, totp};
use qubit_vault::proto::{
    KdfParams, LoginRequest, OkResponse as OkBody, PreloginRequest, PreloginResponse, RecoverFinishRequest,
    RecoverStartRequest, RecoverStartResponse, RegisterRequest, ServerInfo, SessionResponse,
    TotpBeginResponse, TotpConfirmRequest, b64e, codes, normalize_email,
};

use super::{
    AccountBundle, audit, b64_field, bundle, check_grant, clean_name, user_by_email, user_by_id,
    valid_email, validate_public_keys,
};
use crate::auth::{AuthUser, ClientIp, Scope, create_session, hex};
use crate::db::now_ms;
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Metrics, Purpose};

pub async fn server_info(State(st): State<AppState>) -> ApiResult<Json<ServerInfo>> {
    let email = st.mailer().is_some();
    let web_url = crate::setup::web_url(&st.cfg);
    Ok(Json(ServerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        signups_allowed: st.cfg.allow_signups,
        public_url: st.cfg.public_url.clone(),
        smtp_enabled: email,
        billing: st.billing.is_some(),
        setup_needed: crate::setup::user_count(&st.db.pool).await? == 0,
        magic_link: email && web_url.is_some(),
        web_url,
    }))
}

/// KDF salt and parameters for `email`. Unknown emails get a deterministic fake salt
/// (HMAC(server secret, email)) and default parameters, so the response does not reveal whether
/// an account exists.
pub async fn prelogin(
    State(st): State<AppState>,
    Json(req): Json<PreloginRequest>,
) -> ApiResult<Json<PreloginResponse>> {
    let email = normalize_email(&req.email);
    if let Some(u) = user_by_email(&st, &email).await? {
        return Ok(Json(PreloginResponse {
            kdf_salt: u.kdf_salt,
            kdf: u.kdf,
        }));
    }
    let mut msg = b"prelogin-salt|".to_vec();
    msg.extend_from_slice(email.as_bytes());
    let fake = crypto::hmac_sha256(st.keys.current.prelogin.as_bytes(), &msg);
    Ok(Json(PreloginResponse {
        kdf_salt: b64e(&fake[..16]),
        kdf: KdfParams::default_v1(),
    }))
}

fn recovery_hash(recovery_auth: &[u8]) -> String {
    hex(&crypto::sha256(recovery_auth))
}

pub async fn register(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<RegisterRequest>,
) -> ApiResult<Json<SessionResponse>> {
    if !st.cfg.allow_signups {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            codes::SIGNUPS_DISABLED,
            "sign-ups are disabled on this server",
        ));
    }
    create_account(&st, ip.as_deref(), &req, NewAccount::SignUp).await.map(Json)
}

/// How an account is being created.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NewAccount {
    /// `POST /auth/register`.
    SignUp,
    /// First-run setup (the caller already checked the setup token): the account becomes a
    /// server administrator, and only if the server still has no accounts.
    Setup,
}

/// Validate and store a new account; answers with its first session. The server's first account
/// is always an administrator.
pub async fn create_account(
    st: &AppState,
    ip: Option<&str>,
    req: &RegisterRequest,
    how: NewAccount,
) -> ApiResult<SessionResponse> {
    let email = normalize_email(&req.email);
    if !valid_email(&email) {
        return Err(ApiError::bad_request("invalid email address"));
    }
    let name = clean_name(&req.name, "name")?;
    if !req.kdf.is_acceptable() {
        return Err(ApiError::bad_request("KDF parameters are too weak or invalid"));
    }
    b64_field(&req.kdf_salt, "kdf_salt", 16, 64)?;
    let auth_key = b64_field(&req.auth_key, "auth_key", 32, 32)?;
    let recovery_auth = b64_field(&req.recovery_auth, "recovery_auth", 32, 32)?;
    b64_field(&req.wrapped_user_key, "wrapped_user_key", 40, 256)?;
    b64_field(&req.recovery_wrapped_user_key, "recovery_wrapped_user_key", 40, 256)?;
    b64_field(&req.encrypted_private_keys, "encrypted_private_keys", 40, 1024)?;
    let fingerprint = validate_public_keys(&req.public_keys)?;
    let pv = &req.personal_vault;
    let pv_name = clean_name(&pv.name, "vault name")?;
    if pv.grants.len() != 1 {
        return Err(ApiError::bad_request("personal vault needs exactly one key grant"));
    }
    check_grant(&pv.grants[0], pv.id, req.user_id, 1, req.user_id, &req.public_keys)?;
    if user_by_email(st, &email).await?.is_some() {
        return Err(ApiError::conflict("an account with this email already exists"));
    }

    let auth_hash = crypto::hash_auth_key(&auth_key)?;
    let now = now_ms();
    let mut tx = st.db.begin_write().await?;
    let first = crate::setup::user_count(&mut *tx).await? == 0;
    match how {
        NewAccount::Setup => {
            // Deleting the token row is the lock: of two racing setups only one deletes it.
            let took = sqlx::query("DELETE FROM server_meta WHERE name = $1")
                .bind(crate::setup::SETUP_TOKEN_NAME)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                == 1;
            if !first || !took {
                return Err(setup_done());
            }
        }
        // With the dashboard served here, the first account comes from the setup link, so a
        // stranger can't sign up first and leave the operator without an administrator.
        NewAccount::SignUp if first && st.cfg.web_dir.is_some() => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                codes::SIGNUPS_DISABLED,
                "this server isn't set up yet: open the setup link from the server log",
            ));
        }
        NewAccount::SignUp => {
            if first {
                // Set up through the app instead: the setup link is spent.
                sqlx::query("DELETE FROM server_meta WHERE name = $1")
                    .bind(crate::setup::SETUP_TOKEN_NAME)
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }
    sqlx::query(
        "INSERT INTO users (id, email, name, kdf_salt, kdf_params, auth_hash, recovery_auth_hash, \
           wrapped_user_key, recovery_wrapped_user_key, public_keys, encrypted_private_keys, \
           key_fingerprint, totp_last_step, personal_vault_id, created_at, is_admin) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 0, $13, $14, $15)",
    )
    .bind(req.user_id.to_string())
    .bind(&email)
    .bind(&name)
    .bind(&req.kdf_salt)
    .bind(serde_json::to_string(&req.kdf).map_err(anyhow::Error::from)?)
    .bind(auth_hash)
    .bind(recovery_hash(&recovery_auth))
    .bind(&req.wrapped_user_key)
    .bind(&req.recovery_wrapped_user_key)
    .bind(serde_json::to_string(&req.public_keys).map_err(anyhow::Error::from)?)
    .bind(&req.encrypted_private_keys)
    .bind(&fingerprint)
    .bind(pv.id.to_string())
    .bind(now)
    .bind(i64::from(first))
    .execute(&mut *tx)
    .await
    .map_err(|e| match ApiError::from(e) {
        e if e.status == StatusCode::CONFLICT => {
            ApiError::conflict("an account with this email (or id) already exists")
        }
        e => e,
    })?;
    sqlx::query(
        "INSERT INTO vaults (id, org_id, owner_user_id, name, key_generation, created_at) \
         VALUES ($1, NULL, $2, $3, 1, $4)",
    )
    .bind(pv.id.to_string())
    .bind(req.user_id.to_string())
    .bind(&pv_name)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    insert_grant(&mut tx, &pv.grants[0]).await?;
    let (token, expires_at) = create_session(&mut tx, st, req.user_id, ip, None, Scope::Full).await?;
    audit(&mut *tx, None, Some(req.user_id), &email, "account.registered", &email, ip).await?;
    if first {
        audit(&mut *tx, None, Some(req.user_id), &email, "server.admin_created", &email, ip).await?;
    }
    tx.commit().await?;
    Metrics::inc(&st.metrics.registrations);

    let u = user_by_id(st, req.user_id).await?;
    Ok(SessionResponse {
        token,
        expires_at,
        account: bundle(&u),
    })
}

pub fn setup_done() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, codes::SETUP_DONE, "this server is already set up")
}

pub async fn insert_grant(
    tx: &mut crate::db::Tx,
    g: &qubit_vault::proto::KeyGrant,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO key_grants (vault_id, user_id, key_generation, granted_by, grant_json, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (vault_id, user_id, key_generation) DO UPDATE SET \
           granted_by = excluded.granted_by, grant_json = excluded.grant_json, created_at = excluded.created_at",
    )
    .bind(g.vault_id.to_string())
    .bind(g.user_id.to_string())
    .bind(i64::from(g.key_generation))
    .bind(g.granted_by.to_string())
    .bind(serde_json::to_string(g).expect("grant serializes"))
    .bind(now_ms())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        codes::INVALID_CREDENTIALS,
        "wrong email or master password",
    )
}

fn rate_limited() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        codes::RATE_LIMITED,
        "too many attempts; wait a few minutes and try again",
    )
}

pub async fn login(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Json<SessionResponse>> {
    let email = normalize_email(&req.email);
    let limit_key = format!("login|{}|{email}", ip.as_deref().unwrap_or("-"));
    if !st.limiter.check(&limit_key) {
        Metrics::inc(&st.metrics.logins_rate_limited);
        return Err(rate_limited());
    }
    let auth_key = crypto::SymKey::from_b64(&req.auth_key).ok();
    let user = user_by_email(&st, &email).await?;
    let Some(user) = user else {
        // Same Argon2id cost as a real check, so timing does not reveal unknown emails.
        let probe = auth_key.as_ref().map(|k| k.as_bytes().to_vec()).unwrap_or_default();
        let _ = crypto::verify_auth_key(&probe, &st.dummy_auth_hash);
        Metrics::inc(&st.metrics.logins_failed);
        return Err(invalid_credentials());
    };
    let ok = auth_key
        .as_ref()
        .is_some_and(|k| crypto::verify_auth_key(k.as_bytes(), &user.auth_hash));
    if !ok {
        Metrics::inc(&st.metrics.logins_failed);
        audit(&st.db.pool, None, Some(user.id), &email, "account.login_failed", &email, ip.as_deref()).await?;
        return Err(invalid_credentials());
    }
    check_totp(&st, &user, req.totp.as_deref(), ip.as_deref()).await?;
    let mut conn = st.db.pool.acquire().await?;
    let (token, expires_at) =
        create_session(&mut conn, &st, user.id, ip.as_deref(), req.device.as_deref(), Scope::Full).await?;
    audit(&mut *conn, None, Some(user.id), &email, "account.login", &email, ip.as_deref()).await?;
    st.limiter.reset(&limit_key);
    Metrics::inc(&st.metrics.logins_ok);
    Ok(Json(SessionResponse {
        token,
        expires_at,
        account: bundle(&user),
    }))
}

/// When the account has two-factor on, require a fresh code (each 30-second step works once).
pub async fn check_totp(st: &AppState, user: &super::UserRow, code: Option<&str>, ip: Option<&str>) -> ApiResult<()> {
    let email = &user.email;
    if let Some(sealed) = &user.totp_secret {
        let Some(code) = code.filter(|c| !c.trim().is_empty()) else {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                codes::TOTP_REQUIRED,
                "enter the 6-digit code from your authenticator app",
            ));
        };
        let (secret, _) = st.keys.open(Purpose::Totp, sealed, user.id.as_bytes())?;
        let now = chrono::Utc::now().timestamp() as u64;
        let step = totp::verify(&secret, code, now).map(|s| s as i64);
        // Single-use: the step must be newer than the last one accepted.
        let fresh = match step {
            Some(step) => {
                sqlx::query("UPDATE users SET totp_last_step = $1 WHERE id = $2 AND totp_last_step < $1")
                    .bind(step)
                    .bind(user.id.to_string())
                    .execute(&st.db.pool)
                    .await?
                    .rows_affected()
                    == 1
            }
            None => false,
        };
        if !fresh {
            Metrics::inc(&st.metrics.logins_failed);
            audit(&st.db.pool, None, Some(user.id), email, "account.totp_failed", email, ip).await?;
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                codes::TOTP_INVALID,
                "the two-factor code is wrong or was already used",
            ));
        }
    }
    Ok(())
}

pub async fn logout(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<OkBody>> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(&user.token_hash)
        .execute(&st.db.pool)
        .await?;
    Ok(Json(OkBody { ok: true }))
}

pub async fn get_account(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<AccountBundle>> {
    Ok(Json(bundle(&user_by_id(&st, user.id).await?)))
}

async fn check_recovery(
    st: &AppState,
    email: &str,
    recovery_auth: &str,
    ip: Option<&str>,
) -> ApiResult<super::UserRow> {
    let limit_key = format!("recover|{}|{email}", ip.unwrap_or("-"));
    if !st.limiter.check(&limit_key) {
        return Err(rate_limited());
    }
    let bad = || ApiError::new(StatusCode::UNAUTHORIZED, codes::INVALID_CREDENTIALS, "recovery key does not match this account");
    let ra = b64_field(recovery_auth, "recovery_auth", 32, 32)?;
    let user = user_by_email(st, email).await?.ok_or_else(bad)?;
    if !crypto::ct_eq(recovery_hash(&ra).as_bytes(), user.recovery_auth_hash.as_bytes()) {
        audit(&st.db.pool, None, Some(user.id), email, "account.recovery_failed", email, ip).await?;
        return Err(bad());
    }
    Ok(user)
}

pub async fn recover_start(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<RecoverStartRequest>,
) -> ApiResult<Json<RecoverStartResponse>> {
    let email = normalize_email(&req.email);
    let user = check_recovery(&st, &email, &req.recovery_auth, ip.as_deref()).await?;
    Ok(Json(RecoverStartResponse {
        user_id: user.id,
        recovery_wrapped_user_key: user.recovery_wrapped_user_key,
    }))
}

/// Set a new master password after proving possession of the recovery key. Every existing session
/// is revoked.
pub async fn recover_finish(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<RecoverFinishRequest>,
) -> ApiResult<Json<SessionResponse>> {
    let email = normalize_email(&req.email);
    let user = check_recovery(&st, &email, &req.recovery_auth, ip.as_deref()).await?;
    if !req.kdf.is_acceptable() {
        return Err(ApiError::bad_request("KDF parameters are too weak or invalid"));
    }
    b64_field(&req.kdf_salt, "kdf_salt", 16, 64)?;
    let auth_key = b64_field(&req.auth_key, "auth_key", 32, 32)?;
    b64_field(&req.wrapped_user_key, "wrapped_user_key", 40, 256)?;
    let auth_hash = crypto::hash_auth_key(&auth_key)?;
    let mut tx = st.db.begin_write().await?;
    sqlx::query(
        "UPDATE users SET kdf_salt = $1, kdf_params = $2, auth_hash = $3, wrapped_user_key = $4 WHERE id = $5",
    )
    .bind(&req.kdf_salt)
    .bind(serde_json::to_string(&req.kdf).map_err(anyhow::Error::from)?)
    .bind(auth_hash)
    .bind(&req.wrapped_user_key)
    .bind(user.id.to_string())
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user.id.to_string())
        .execute(&mut *tx)
        .await?;
    let (token, expires_at) = create_session(&mut tx, &st, user.id, ip.as_deref(), None, Scope::Full).await?;
    audit(&mut *tx, None, Some(user.id), &email, "account.recovered", &email, ip.as_deref()).await?;
    tx.commit().await?;
    let u = user_by_id(&st, user.id).await?;
    Ok(Json(SessionResponse {
        token,
        expires_at,
        account: bundle(&u),
    }))
}

pub async fn totp_begin(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<TotpBeginResponse>> {
    user.require_full()?;
    let secret = crypto::random_bytes::<20>();
    let sealed = st.keys.seal(Purpose::Totp, &secret, user.id.as_bytes());
    sqlx::query("UPDATE users SET totp_pending = $1 WHERE id = $2")
        .bind(sealed)
        .bind(user.id.to_string())
        .execute(&st.db.pool)
        .await?;
    Ok(Json(TotpBeginResponse {
        otpauth_url: totp::otpauth_url("Qubit", &user.email, &secret),
        secret: totp::secret_base32(&secret),
    }))
}

pub async fn totp_confirm(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<TotpConfirmRequest>,
) -> ApiResult<Json<OkBody>> {
    user.require_full()?;
    let u = user_by_id(&st, user.id).await?;
    let pending = u
        .totp_pending
        .ok_or_else(|| ApiError::bad_request("start two-factor enrolment first"))?;
    let (secret, _) = st.keys.open(Purpose::Totp, &pending, user.id.as_bytes())?;
    let now = chrono::Utc::now().timestamp() as u64;
    let step = totp::verify(&secret, &req.code, now).ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, codes::TOTP_INVALID, "the two-factor code is wrong")
    })?;
    // Re-seal under the current key and activate.
    let sealed = st.keys.seal(Purpose::Totp, &secret, user.id.as_bytes());
    sqlx::query(
        "UPDATE users SET totp_secret = $1, totp_pending = NULL, totp_last_step = $2 WHERE id = $3",
    )
    .bind(sealed)
    .bind(step as i64)
    .bind(user.id.to_string())
    .execute(&st.db.pool)
    .await?;
    audit(&st.db.pool, None, Some(user.id), &user.email, "account.totp_enabled", &user.email, user.ip.as_deref()).await?;
    Ok(Json(OkBody { ok: true }))
}
