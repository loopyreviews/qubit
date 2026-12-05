//! `qubit-server` binary.
//!
//! ```text
//! qubit-server                     serve (default)
//! qubit-server serve               serve
//! qubit-server migrate             apply database migrations and exit
//! qubit-server rotate-secret-key   re-encrypt server-sealed data under QUBIT_SECRET_KEY
//! qubit-server billing-plan ORG business|none
//!                                  give an organization the paid plan by hand, or take it back
//! qubit-server setup-link        print the first-run setup link (while the server has no accounts)
//! qubit-server make-admin EMAIL   make an account a server administrator
//! qubit-server gen-secret          print a fresh base64 QUBIT_SECRET_KEY
//! qubit-server healthcheck [URL]   exit 0 if URL (default http://127.0.0.1:8787/healthz) answers 200
//! ```

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use qubit_server::Config;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "qubit-server [serve|migrate|rotate-secret-key|billing-plan ORG business|none|setup-link|make-admin EMAIL|gen-secret|healthcheck [URL]|--version]

Environment: QUBIT_LISTEN, QUBIT_METRICS_LISTEN, DATABASE_URL, QUBIT_PUBLIC_URL, QUBIT_SECRET_KEY,
QUBIT_SECRET_KEY_PREVIOUS, QUBIT_ALLOW_SIGNUPS, QUBIT_SMTP_URL, QUBIT_SMTP_FROM, QUBIT_SMTP_HELO, QUBIT_TRUST_PROXY,
QUBIT_DB_MAX_CONNECTIONS, QUBIT_WEB_URL, QUBIT_WEB_DIR, RUST_LOG. Billing (Qubit Cloud only): QUBIT_STRIPE_SECRET_KEY,
QUBIT_STRIPE_WEBHOOK_SECRET, QUBIT_STRIPE_PRICE_LOOKUP_KEY, QUBIT_STRIPE_PORTAL_CONFIGURATION,
QUBIT_FREE_MEMBER_LIMIT. See docs/self-hosting.md.";

fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,hyper=warn"));
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_ansi(ansi).init();
}

/// Minimal HTTP/1.0 GET for container health checks (distroless images have no curl).
fn healthcheck(url: &str) -> Result<()> {
    use std::io::{Read as _, Write as _};
    let rest = url.strip_prefix("http://").context("only http:// URLs are supported")?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let mut s = std::net::TcpStream::connect(hostport)?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: {hostport}\r\n\r\n")?;
    let mut buf = String::new();
    s.read_to_string(&mut buf)?;
    if buf.starts_with("HTTP/1.1 200") || buf.starts_with("HTTP/1.0 200") {
        Ok(())
    } else {
        bail!("unhealthy: {}", buf.lines().next().unwrap_or(""))
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("serve");
    match cmd {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            return Ok(());
        }
        "-V" | "--version" | "version" => {
            println!("qubit-server {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "gen-secret" => {
            let k = qubit_vault::crypto::random_bytes::<32>();
            println!("{}", base64::engine::general_purpose::STANDARD.encode(k));
            return Ok(());
        }
        "healthcheck" => {
            let url = args.get(1).map(String::as_str).unwrap_or("http://127.0.0.1:8787/healthz");
            return healthcheck(url);
        }
        "serve" | "migrate" | "rotate-secret-key" | "billing-plan" | "setup-link" | "make-admin" => {}
        other => bail!("unknown command {other:?}\n\n{USAGE}"),
    }

    init_logging();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async {
        let cfg = Config::from_env()?;
        match cmd {
            "migrate" => qubit_server::migrate(&cfg).await,
            "rotate-secret-key" => {
                let r = qubit_server::rotate_secret_key(&cfg).await?;
                println!(
                    "re-encrypted {} CA key(s), {} invite token(s), {} TOTP secret(s), {} server setting(s) under the current \
                     QUBIT_SECRET_KEY; you can now remove QUBIT_SECRET_KEY_PREVIOUS",
                    r.ca_keys, r.invites, r.totp_secrets, r.settings
                );
                Ok(())
            }
            "billing-plan" => {
                let (Some(org), Some(plan)) = (args.get(1), args.get(2)) else {
                    bail!("usage: qubit-server billing-plan ORG business|none");
                };
                let org: uuid::Uuid = org.parse().context("ORG must be an organization id")?;
                let plan = (plan != "none").then_some(plan.as_str());
                qubit_server::set_billing_plan(&cfg, org, plan).await?;
                println!("{org}: plan {}", plan.unwrap_or("from Stripe"));
                Ok(())
            }
            "setup-link" => {
                match qubit_server::setup_link(&cfg).await? {
                    Some(link) => println!("{link}"),
                    None => println!("this server is already set up (it has accounts)"),
                }
                Ok(())
            }
            "make-admin" => {
                let Some(email) = args.get(1) else {
                    bail!("usage: qubit-server make-admin EMAIL");
                };
                qubit_server::make_admin(&cfg, email).await?;
                println!("{email} is now a server administrator");
                Ok(())
            }
            _ => qubit_server::run(cfg).await,
        }
    })
}
