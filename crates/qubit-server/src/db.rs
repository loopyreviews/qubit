//! Database access: one `sqlx::AnyPool` over SQLite or PostgreSQL. Queries use `$n` placeholders
//! (understood by both drivers) and only portable types: TEXT, BIGINT/INTEGER.

use std::str::FromStr as _;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use chrono::{DateTime, TimeZone as _, Utc};
use qubit_model::{MemberStatus, Role};
use sqlx::any::{AnyConnectOptions, AnyPoolOptions};
use sqlx::migrate::Migrator;
use sqlx::{Any, AnyPool, Executor as _, Row as _, Transaction};
use uuid::Uuid;

static SQLITE_MIGRATIONS: Migrator = sqlx::migrate!("./migrations/sqlite");
static POSTGRES_MIGRATIONS: Migrator = sqlx::migrate!("./migrations/postgres");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

#[derive(Clone)]
pub struct Db {
    pub pool: AnyPool,
    pub backend: Backend,
}

pub type Tx = Transaction<'static, Any>;

/// Make a SQLite URL create the file if missing (`mode=rwc`).
fn sqlite_url(url: &str) -> String {
    if url.contains("mode=") || url.contains(":memory:") {
        return url.to_string();
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}mode=rwc")
}

impl Db {
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self> {
        sqlx::any::install_default_drivers();
        let backend = if url.starts_with("sqlite:") {
            Backend::Sqlite
        } else if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            Backend::Postgres
        } else {
            return Err(anyhow!(
                "DATABASE_URL must start with sqlite: or postgres:// (got {})",
                crate::config::redact_url(url)
            ));
        };
        let url = match backend {
            Backend::Sqlite => {
                let u = sqlite_url(url);
                if let Some(path) = u
                    .strip_prefix("sqlite://")
                    .or_else(|| u.strip_prefix("sqlite:"))
                    .map(|p| p.split('?').next().unwrap_or(p))
                    && let Some(parent) = std::path::Path::new(path).parent()
                    && !parent.as_os_str().is_empty()
                    && !parent.exists()
                {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("cannot create SQLite directory {}", parent.display())
                    })?;
                }
                u
            }
            Backend::Postgres => url.to_string(),
        };
        let opts = AnyConnectOptions::from_str(&url).context("invalid DATABASE_URL")?;
        let mut pool = AnyPoolOptions::new()
            .max_connections(max_connections.max(1))
            .acquire_timeout(Duration::from_secs(10));
        if backend == Backend::Sqlite {
            pool = pool.after_connect(|conn, _meta| {
                Box::pin(async move {
                    conn.execute("PRAGMA journal_mode = WAL").await?;
                    conn.execute("PRAGMA busy_timeout = 10000").await?;
                    conn.execute("PRAGMA foreign_keys = ON").await?;
                    conn.execute("PRAGMA synchronous = NORMAL").await?;
                    Ok(())
                })
            });
        }
        let pool = pool
            .connect_with(opts)
            .await
            .with_context(|| format!("cannot connect to {}", crate::config::redact_url(&url)))?;
        Ok(Self { pool, backend })
    }

    pub async fn migrate(&self) -> Result<()> {
        let m = match self.backend {
            Backend::Sqlite => &SQLITE_MIGRATIONS,
            Backend::Postgres => &POSTGRES_MIGRATIONS,
        };
        m.run(&self.pool).await.context("database migration failed")?;
        Ok(())
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Begin a write transaction. On SQLite this takes the write lock up front
    /// (`BEGIN IMMEDIATE`) so concurrent writers wait on `busy_timeout` instead of failing with
    /// a lock-upgrade deadlock.
    pub async fn begin_write(&self) -> Result<Tx, sqlx::Error> {
        match self.backend {
            Backend::Sqlite => self.pool.begin_with("BEGIN IMMEDIATE").await,
            Backend::Postgres => self.pool.begin().await,
        }
    }
}

/// Allocate `n` consecutive change sequence numbers inside `tx`; returns the first.
pub async fn next_seq(tx: &mut Tx, n: u64) -> Result<u64, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE counters SET value = value + $1 WHERE name = 'item_seq' RETURNING value",
    )
    .bind(n as i64)
    .fetch_one(&mut **tx)
    .await?;
    let last: i64 = row.try_get(0)?;
    Ok(last as u64 - n + 1)
}

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn ms_to_dt(ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms).single().unwrap_or_default()
}

pub fn parse_uuid(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s).with_context(|| format!("bad uuid in database: {s}"))
}

pub fn get_uuid(row: &sqlx::any::AnyRow, col: &str) -> Result<Uuid> {
    let s: String = row.try_get(col)?;
    parse_uuid(&s)
}

pub fn role_str(r: Role) -> &'static str {
    match r {
        Role::Owner => "owner",
        Role::Admin => "admin",
        Role::Member => "member",
        Role::ReadOnly => "read_only",
    }
}

pub fn parse_role(s: &str) -> Result<Role> {
    Ok(match s {
        "owner" => Role::Owner,
        "admin" => Role::Admin,
        "member" => Role::Member,
        "read_only" => Role::ReadOnly,
        _ => return Err(anyhow!("bad role {s}")),
    })
}

pub fn status_str(s: MemberStatus) -> &'static str {
    match s {
        MemberStatus::Accepted => "accepted",
        MemberStatus::Confirmed => "confirmed",
    }
}

pub fn parse_status(s: &str) -> Result<MemberStatus> {
    Ok(match s {
        "accepted" => MemberStatus::Accepted,
        "confirmed" => MemberStatus::Confirmed,
        _ => return Err(anyhow!("bad member status {s}")),
    })
}
