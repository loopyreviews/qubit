//! Qubit sync server: zero-knowledge storage of end-to-end encrypted vault items, organizations
//! and members, signed vault key grants, an audit log, and a per-org SSH certificate authority.
//!
//! The server never sees plaintext items, vault keys, user keys or master passwords. The one
//! secret it holds in usable form is each org's SSH CA private key (encrypted at rest under
//! `QUBIT_SECRET_KEY`).

pub mod api;
pub mod auth;
pub mod billing;
pub mod ca;
pub mod config;
pub mod db;
pub mod error;
pub mod mail;
pub mod setup;
pub mod state;
pub mod web;

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use qubit_vault::proto::API_PREFIX;
use sqlx::Row as _;
use tokio::net::TcpListener;

pub use config::Config;
use db::Db;
use state::{AppState, Inner, Keyring, Metrics, Purpose, RateLimiter};

/// How long in-flight requests get to finish after SIGTERM.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(25);

const KEY_CHECK_NAME: &str = "secret_key_check";
const KEY_CHECK_VALUE: &[u8] = b"qubit-server secret key check v1";
const KEY_CHECK_AAD: &[u8] = b"server_meta/secret_key_check";

/// Verify `QUBIT_SECRET_KEY` against the sealed test value in the database (writing it on first
/// start). Returns false, loudly, when no configured key can decrypt it.
pub async fn check_secret_key(db: &Db, keys: &Keyring) -> Result<bool> {
    let read = || async {
        sqlx::query("SELECT value FROM server_meta WHERE name = $1")
            .bind(KEY_CHECK_NAME)
            .fetch_optional(&db.pool)
            .await
    };
    let sealed = match read().await? {
        Some(r) => r.try_get::<String, _>("value")?,
        None => {
            let v = keys.seal(Purpose::KeyCheck, KEY_CHECK_VALUE, KEY_CHECK_AAD);
            // Another replica may race us; whoever wins, everyone re-reads the stored value.
            sqlx::query("INSERT INTO server_meta (name, value) VALUES ($1, $2) ON CONFLICT (name) DO NOTHING")
                .bind(KEY_CHECK_NAME)
                .bind(v)
                .execute(&db.pool)
                .await?;
            read().await?.context("key check value vanished")?.try_get("value")?
        }
    };
    match keys.open(Purpose::KeyCheck, &sealed, KEY_CHECK_AAD) {
        Ok((pt, via_previous)) if &pt[..] == KEY_CHECK_VALUE => {
            if via_previous {
                tracing::warn!(
                    "QUBIT_SECRET_KEY is new but data is still encrypted under a previous key; \
                     run `qubit-server rotate-secret-key` to re-encrypt it"
                );
            }
            Ok(true)
        }
        _ => {
            tracing::error!(
                "!!! QUBIT_SECRET_KEY DOES NOT MATCH THIS DATABASE !!! The stored key-check value \
                 cannot be decrypted with QUBIT_SECRET_KEY or QUBIT_SECRET_KEY_PREVIOUS. Org SSH CA \
                 keys, invite tokens and TOTP secrets are unreadable. /readyz will fail until the \
                 correct key is configured."
            );
            Ok(false)
        }
    }
}

/// A ready-to-serve server: state plus routes.
pub struct App {
    pub state: AppState,
}

impl App {
    /// Connect to the database, run migrations, check the secret key and build the state.
    pub async fn new(cfg: Config) -> Result<Self> {
        let db = Db::connect(&cfg.database_url, cfg.db_max_connections).await?;
        db.migrate().await?;
        let keys = Keyring::new(&cfg.secret_key, &cfg.previous_secret_keys);
        let key_ok = check_secret_key(&db, &keys).await?;
        let email = setup::initial_email(&cfg, &db, &keys, key_ok).await?;
        if key_ok {
            setup::announce_setup(&cfg, &db, &keys).await?;
        }
        let dummy_auth_hash = qubit_vault::crypto::hash_auth_key(&qubit_vault::crypto::random_bytes::<32>())?;
        let billing = cfg.billing.clone().map(billing::Stripe::new).transpose()?;
        let limiter = RateLimiter::new(cfg.login_attempts_per_window, Duration::from_secs(15 * 60));
        Ok(Self {
            state: AppState(Arc::new(Inner {
                cfg,
                db,
                keys,
                key_ok: AtomicBool::new(key_ok),
                limiter,
                metrics: Metrics::default(),
                email: std::sync::RwLock::new(email),
                billing,
                dummy_auth_hash,
            })),
        })
    }

    /// Public routes: `/healthz`, `/readyz`, `/invite/<token>` and the JSON API.
    pub fn router(&self) -> Router {
        let mut r = Router::new()
            .route("/healthz", get(healthz))
            .route("/readyz", get(readyz))
            .route("/invite/{token}", get(api::invite_landing))
            .route("/webhooks/stripe", axum::routing::post(api::billing::webhook))
            .nest(API_PREFIX, api::router());
        // Self-hosted: the server also serves the dashboard, with cookie sessions (see `web`).
        if self.state.cfg.web_dir.is_some() {
            r = r
                .fallback(web::serve)
                .layer(middleware::from_fn_with_state(self.state.clone(), web::cookie_sessions));
        }
        r.layer(middleware::from_fn_with_state(self.state.clone(), count_responses))
            .with_state(self.state.clone())
    }

    /// Prometheus `/metrics`, served on its own listener (never on the public port).
    pub fn metrics_router(&self) -> Router {
        Router::new()
            .route("/metrics", get(metrics))
            .with_state(self.state.clone())
    }

    /// Serve until `shutdown` resolves, then give in-flight requests up to [`SHUTDOWN_GRACE`].
    /// Idle keep-alive connections are not timed out by the server (clients and proxies decide),
    /// so pooled connections from a load balancer stay usable.
    pub async fn serve(
        self,
        listener: TcpListener,
        metrics_listener: Option<TcpListener>,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<()> {
        let started = Arc::new(tokio::sync::Notify::new());
        let notify = started.clone();
        let graceful = async move {
            shutdown.await;
            tracing::info!("shutdown requested; finishing in-flight requests");
            notify.notify_waiters();
            notify.notify_one();
        };
        if let Some(ml) = metrics_listener {
            let mr = self.metrics_router();
            tokio::spawn(async move {
                if let Err(e) = axum::serve(ml, mr).await {
                    tracing::error!(error = %e, "metrics listener failed");
                }
            });
        }
        let server = axum::serve(
            listener,
            self.router().into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(graceful);
        let deadline = async move {
            started.notified().await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        };
        tokio::select! {
            r = server => r.context("server error")?,
            () = deadline => tracing::warn!("grace period over; closing remaining connections"),
        }
        self.state.db.pool.close().await;
        Ok(())
    }
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz(State(st): State<AppState>) -> Response {
    if !st.key_ok.load(Ordering::Relaxed) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "QUBIT_SECRET_KEY does not match the database (see logs)\n",
        )
            .into_response();
    }
    match tokio::time::timeout(Duration::from_secs(3), st.db.ping()).await {
        Ok(Ok(())) => (StatusCode::OK, "ready\n").into_response(),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "readiness: database ping failed");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable\n").into_response()
        }
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "database ping timed out\n").into_response(),
    }
}

async fn metrics(State(st): State<AppState>) -> impl IntoResponse {
    let up = st.db.ping().await.is_ok();
    let backend = match st.db.backend {
        db::Backend::Sqlite => "sqlite",
        db::Backend::Postgres => "postgres",
    };
    (
        [(axum::http::header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        st.metrics.render(up, backend),
    )
}

async fn count_responses(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    let m = &st.metrics;
    let c = match res.status().as_u16() {
        200..=299 => &m.http_2xx,
        300..=399 => &m.http_3xx,
        400..=499 => &m.http_4xx,
        _ => &m.http_5xx,
    };
    Metrics::inc(c);
    res
}

/// Resolves on SIGTERM or Ctrl-C.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}

/// `qubit-server` (serve): bind the public and metrics listeners and run until SIGTERM.
pub async fn run(cfg: Config) -> Result<()> {
    tracing::info!(config = ?cfg, "starting qubit-server {}", env!("CARGO_PKG_VERSION"));
    let listen = cfg.listen;
    let metrics_listen = cfg.metrics_listen;
    let app = App::new(cfg).await?;
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    let metrics_listener = match metrics_listen {
        Some(a) => Some(
            TcpListener::bind(a)
                .await
                .with_context(|| format!("cannot listen on {a} (QUBIT_METRICS_LISTEN)"))?,
        ),
        None => None,
    };
    tracing::info!(%listen, metrics = ?metrics_listen, "listening");
    app.serve(listener, metrics_listener, shutdown_signal()).await
}

/// `qubit-server migrate`: apply migrations and exit. Uses sqlx's migrator, which takes a
/// PostgreSQL advisory lock, so replicas starting together do not race.
/// `qubit-server billing-plan`: give an organization the paid plan by hand (`Some("business")`),
/// or hand it back to Stripe (`None`).
pub async fn set_billing_plan(cfg: &Config, org: uuid::Uuid, plan: Option<&str>) -> Result<()> {
    let db = db::Db::connect(&cfg.database_url, 2).await?;
    db.migrate().await?;
    billing::set_override(&db, org, plan).await
}

/// `qubit-server setup-link`: the first-run setup link, or `None` once the server has accounts.
pub async fn setup_link(cfg: &Config) -> Result<Option<String>> {
    let db = Db::connect(&cfg.database_url, 2).await?;
    db.migrate().await?;
    let keys = Keyring::new(&cfg.secret_key, &cfg.previous_secret_keys);
    if !check_secret_key(&db, &keys).await? {
        bail!("QUBIT_SECRET_KEY does not match this database");
    }
    Ok(setup::setup_token(&db, &keys).await?.map(|t| setup::setup_link(cfg, &t)))
}

/// `qubit-server make-admin EMAIL`: make an existing account a server administrator.
pub async fn make_admin(cfg: &Config, email: &str) -> Result<()> {
    let db = Db::connect(&cfg.database_url, 2).await?;
    db.migrate().await?;
    let email = qubit_vault::proto::normalize_email(email);
    let n = sqlx::query("UPDATE users SET is_admin = 1 WHERE email = $1")
        .bind(&email)
        .execute(&db.pool)
        .await?
        .rows_affected();
    if n == 0 {
        bail!("no account with the email {email}");
    }
    api::audit(&db.pool, None, None, "qubit-server", "server.admin_granted", &email, None).await?;
    Ok(())
}

pub async fn migrate(cfg: &Config) -> Result<()> {
    let db = Db::connect(&cfg.database_url, 2).await?;
    db.migrate().await?;
    tracing::info!("migrations applied");
    Ok(())
}

/// Counts of values re-encrypted by [`rotate_secret_key`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RotationReport {
    pub ca_keys: u64,
    pub invites: u64,
    pub totp_secrets: u64,
    pub settings: u64,
}

/// `qubit-server rotate-secret-key`: re-encrypt every server-sealed value (org CA keys, invite
/// tokens, TOTP secrets, the key-check value) under the current `QUBIT_SECRET_KEY`, reading with
/// the keyring (`QUBIT_SECRET_KEY_PREVIOUS`). All or nothing: one transaction.
pub async fn rotate_secret_key(cfg: &Config) -> Result<RotationReport> {
    let db = Db::connect(&cfg.database_url, 2).await?;
    db.migrate().await?;
    let keys = Keyring::new(&cfg.secret_key, &cfg.previous_secret_keys);
    let mut report = RotationReport::default();
    let mut tx = db.begin_write().await?;

    let reseal = |p: Purpose, sealed: &str, aad: &[u8]| -> Result<String> {
        let (pt, _) = keys.open(p, sealed, aad)?;
        Ok(keys.seal(p, &pt, aad))
    };

    for r in sqlx::query("SELECT id, ca_private_key FROM orgs").fetch_all(&mut *tx).await? {
        let id = db::get_uuid(&r, "id")?;
        let v = reseal(Purpose::Ca, &r.try_get::<String, _>("ca_private_key")?, id.as_bytes())
            .with_context(|| format!("org {id} CA key"))?;
        sqlx::query("UPDATE orgs SET ca_private_key = $1 WHERE id = $2")
            .bind(v)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        report.ca_keys += 1;
    }
    for r in sqlx::query("SELECT id, token_sealed FROM invites").fetch_all(&mut *tx).await? {
        let id = db::get_uuid(&r, "id")?;
        let v = reseal(Purpose::Invite, &r.try_get::<String, _>("token_sealed")?, id.as_bytes())
            .with_context(|| format!("invite {id}"))?;
        sqlx::query("UPDATE invites SET token_sealed = $1 WHERE id = $2")
            .bind(v)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        report.invites += 1;
    }
    for r in sqlx::query("SELECT id, totp_secret, totp_pending FROM users").fetch_all(&mut *tx).await? {
        let id = db::get_uuid(&r, "id")?;
        for col in ["totp_secret", "totp_pending"] {
            if let Some(s) = r.try_get::<Option<String>, _>(col)? {
                let v = reseal(Purpose::Totp, &s, id.as_bytes()).with_context(|| format!("user {id} {col}"))?;
                let sql = format!("UPDATE users SET {col} = $1 WHERE id = $2");
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(v)
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await?;
                if col == "totp_secret" {
                    report.totp_secrets += 1;
                }
            }
        }
    }
    for (name, aad) in [
        (setup::EMAIL_SETTINGS_NAME, setup::EMAIL_SETTINGS_AAD),
        (setup::SETUP_TOKEN_NAME, setup::SETUP_TOKEN_AAD),
    ] {
        if let Some(r) = sqlx::query("SELECT value FROM server_meta WHERE name = $1")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?
        {
            let v = reseal(Purpose::Settings, &r.try_get::<String, _>("value")?, aad).with_context(|| format!("server setting {name}"))?;
            sqlx::query("UPDATE server_meta SET value = $1 WHERE name = $2")
                .bind(v)
                .bind(name)
                .execute(&mut *tx)
                .await?;
            report.settings += 1;
        }
    }
    let check = keys.seal(Purpose::KeyCheck, KEY_CHECK_VALUE, KEY_CHECK_AAD);
    if let Some(r) = sqlx::query("SELECT value FROM server_meta WHERE name = $1")
        .bind(KEY_CHECK_NAME)
        .fetch_optional(&mut *tx)
        .await?
    {
        let (pt, _) = keys
            .open(Purpose::KeyCheck, &r.try_get::<String, _>("value")?, KEY_CHECK_AAD)
            .context("the key-check value cannot be decrypted with any configured key")?;
        if &pt[..] != KEY_CHECK_VALUE {
            bail!("key-check value is corrupt");
        }
    }
    sqlx::query(
        "INSERT INTO server_meta (name, value) VALUES ($1, $2) \
         ON CONFLICT (name) DO UPDATE SET value = excluded.value",
    )
    .bind(KEY_CHECK_NAME)
    .bind(check)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(report)
}
