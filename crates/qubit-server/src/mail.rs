//! Email: org invites, sign-in links and test messages. Configured either by the environment
//! (`QUBIT_SMTP_URL`, `QUBIT_SMTP_FROM`, `QUBIT_SMTP_HELO`) or from the dashboard
//! ([`EmailSettings`], with Amazon SES as a first-class provider).

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::extension::ClientId;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::{Deserialize, Serialize};

/// How long an SMTP connection, login or send may take.
const SMTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    /// EHLO name sent to the SMTP server (`None` = lettre's default, the local hostname).
    hello_name: Option<String>,
}

/// Where the email configuration came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EmailSource {
    /// `QUBIT_SMTP_URL`: read-only in the dashboard.
    Env,
    /// Saved from the dashboard.
    Settings,
}

/// SMTP transport security.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Implicit TLS (usually port 465).
    Tls,
    /// STARTTLS, required (usually port 587).
    Starttls,
    /// Plain text: only for a relay on a trusted network.
    None,
}

/// Email provider settings saved from the dashboard. Secrets are stored encrypted under
/// `QUBIT_SECRET_KEY` and never returned by the API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase")]
pub enum EmailSettings {
    /// Amazon SES through its SMTP interface, with the SMTP password derived from an IAM secret
    /// access key (the key needs `ses:SendRawEmail`).
    Ses {
        region: String,
        access_key_id: String,
        secret_access_key: String,
        from: String,
    },
    Smtp {
        host: String,
        port: u16,
        security: Security,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
        from: String,
    },
}

/// AWS regions with an SES SMTP endpoint.
pub const SES_REGIONS: &[&str] = &[
    "us-east-1", "us-east-2", "us-west-1", "us-west-2", "ca-central-1", "eu-west-1", "eu-west-2",
    "eu-west-3", "eu-central-1", "eu-north-1", "eu-south-1", "ap-south-1", "ap-northeast-1",
    "ap-northeast-2", "ap-northeast-3", "ap-southeast-1", "ap-southeast-2", "sa-east-1",
    "me-south-1", "af-south-1", "il-central-1", "us-gov-west-1",
];

/// The SES SMTP password for an IAM secret access key (AWS's documented SigV4-based
/// derivation: version byte 4, then HMAC chain over a fixed date, region, "ses",
/// "aws4_request" and "SendRawEmail").
pub fn ses_smtp_password(secret_access_key: &str, region: &str) -> String {
    use qubit_vault::crypto::hmac_sha256;
    let k = hmac_sha256(format!("AWS4{secret_access_key}").as_bytes(), b"11111111");
    let k = hmac_sha256(&k, region.as_bytes());
    let k = hmac_sha256(&k, b"ses");
    let k = hmac_sha256(&k, b"aws4_request");
    let k = hmac_sha256(&k, b"SendRawEmail");
    let mut v = Vec::with_capacity(33);
    v.push(0x04);
    v.extend_from_slice(&k);
    base64::engine::general_purpose::STANDARD.encode(v)
}

impl EmailSettings {
    pub fn from(&self) -> &str {
        match self {
            Self::Ses { from, .. } | Self::Smtp { from, .. } => from,
        }
    }

    /// Check the fields (not the connection).
    pub fn validate(&self) -> Result<()> {
        self.from().parse::<Mailbox>().context("the from address isn't a valid email address")?;
        match self {
            Self::Ses { region, access_key_id, secret_access_key, .. } => {
                if !SES_REGIONS.contains(&region.as_str()) {
                    bail!("unknown SES region {region:?}");
                }
                let id_ok = (16..=128).contains(&access_key_id.len())
                    && access_key_id.chars().all(|c| c.is_ascii_alphanumeric());
                if !id_ok {
                    bail!("the access key ID looks wrong (it starts with AKIA)");
                }
                if secret_access_key.trim().is_empty() || secret_access_key.len() > 128 {
                    bail!("enter the secret access key");
                }
            }
            Self::Smtp { host, port, username, password, .. } => {
                let host_ok = !host.is_empty()
                    && host.len() <= 253
                    && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
                if !host_ok {
                    bail!("enter the SMTP server's host name");
                }
                if *port == 0 {
                    bail!("enter the SMTP port");
                }
                if username.len() > 256 || password.len() > 512 {
                    bail!("the username or password is too long");
                }
                if username.is_empty() != password.is_empty() {
                    bail!("enter both the username and the password, or neither");
                }
            }
        }
        Ok(())
    }

    /// A mailer for these settings (no connection is made).
    pub fn mailer(&self, hello_name: Option<String>) -> Result<Mailer> {
        self.validate()?;
        let (host, port, security, creds) = match self {
            Self::Ses { region, access_key_id, secret_access_key, .. } => (
                format!("email-smtp.{region}.amazonaws.com"),
                465,
                Security::Tls,
                Some(Credentials::new(access_key_id.clone(), ses_smtp_password(secret_access_key, region))),
            ),
            Self::Smtp { host, port, security, username, password, .. } => (
                host.clone(),
                *port,
                *security,
                (!username.is_empty()).then(|| Credentials::new(username.clone(), password.clone())),
            ),
        };
        let mut b = match security {
            Security::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&host)?,
            Security::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host)?,
            Security::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host),
        }
        .port(port)
        .timeout(Some(SMTP_TIMEOUT));
        if let Some(c) = creds {
            b = b.credentials(c);
        }
        if let Some(h) = &hello_name {
            b = b.hello_name(ClientId::Domain(h.clone()));
        }
        Ok(Mailer {
            transport: b.build(),
            from: self.from().parse()?,
            hello_name,
        })
    }
}

/// The EHLO/HELO name: `QUBIT_SMTP_HELO` if set, else the host of `QUBIT_PUBLIC_URL`. Some
/// providers (Amazon SES) drop the connection when the EHLO name is a bare hostname such as a
/// pod name, so a fully qualified name matters.
pub fn hello_name(public_url: Option<&str>, helo_override: Option<&str>) -> Option<String> {
    if let Some(h) = helo_override.map(str::trim).filter(|h| !h.is_empty()) {
        return Some(h.to_string());
    }
    let url = public_url?;
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split_once(']').map(|(h, _)| h)?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

impl Mailer {
    /// `url` is e.g. `smtps://user:pass@smtp.example.com:465` (implicit TLS; percent-encode
    /// special characters in the credentials) or
    /// `smtp://user:pass@smtp.example.com:587?tls=required` (STARTTLS). `from` may carry a
    /// display name: `Qubit <noreply@example.com>`.
    pub fn new(url: &str, from: &str, hello_name: Option<String>) -> Result<Self> {
        let mut builder =
            AsyncSmtpTransport::<Tokio1Executor>::from_url(url).context("invalid QUBIT_SMTP_URL")?.timeout(Some(SMTP_TIMEOUT));
        if let Some(h) = &hello_name {
            builder = builder.hello_name(ClientId::Domain(h.clone()));
        }
        let transport = builder.build();
        let from = from.parse().context("invalid QUBIT_SMTP_FROM")?;
        Ok(Self {
            transport,
            from,
            hello_name,
        })
    }

    pub fn hello_name(&self) -> Option<&str> {
        self.hello_name.as_deref()
    }

    /// Connect and log in (no message is sent). The error is the SMTP server's answer.
    pub async fn verify(&self) -> Result<()> {
        match self.transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) => bail!("the SMTP server closed the connection"),
            Err(e) => Err(anyhow::anyhow!(smtp_error(&e))),
        }
    }

    async fn send(&self, to: &str, subject: &str, body: String) -> Result<()> {
        let msg = Message::builder()
            .from(self.from.clone())
            .to(to.parse().context("invalid recipient address")?)
            .subject(subject)
            .body(body)?;
        self.transport.send(msg).await.map_err(|e| anyhow::anyhow!(smtp_error(&e)))?;
        Ok(())
    }

    /// A one-time sign-in link for the web dashboard.
    pub async fn send_magic_link(&self, to: &str, link: &str, minutes: u64) -> Result<()> {
        let body = format!(
            "Open this link to sign in to Qubit:\n\n  {link}\n\n\
             It works once and expires in {minutes} minutes. If you didn't ask for it, ignore this \
             email: nobody can sign in without opening the link.\n\n\
             Email sign-in opens the web dashboard only. Your vault stays locked until you enter \
             your master password in the Qubit app.\n"
        );
        self.send(to, "Sign in to Qubit", body).await
    }

    /// The admin's "Send test email".
    pub async fn send_test(&self, to: &str, server: &str) -> Result<()> {
        let body = format!(
            "This is a test email from your Qubit server ({server}).\n\n\
             Email works: Qubit can now send sign-in links and organization invites.\n"
        );
        self.send(to, "Qubit test email", body).await
    }

    pub async fn send_invite(
        &self,
        to: &str,
        org_name: &str,
        inviter: &str,
        token: &str,
        link: Option<&str>,
    ) -> Result<()> {
        let open = match link {
            Some(l) => format!("Open this link on the computer where Qubit is installed:\n\n  {l}\n\n"),
            None => String::new(),
        };
        let body = format!(
            "{inviter} invited you to join \"{org_name}\" on Qubit.\n\n{open}\
             Or, in Qubit, choose Organizations > Accept invite and paste this code:\n\n  {token}\n\n\
             You need a Qubit account on this server with the address {to}. After you accept, an \
             admin confirms your key fingerprint before shared vaults unlock for you.\n"
        );
        let msg = Message::builder()
            .from(self.from.clone())
            .to(to.parse().context("invalid invitee email")?)
            .subject(format!("You're invited to {org_name} on Qubit"))
            .body(body)?;
        self.transport.send(msg).await.map_err(|e| anyhow::anyhow!(smtp_error(&e)))?;
        Ok(())
    }
}

/// A one-line description of an SMTP failure, including the server's reply when there is one.
fn smtp_error(e: &lettre::transport::smtp::Error) -> String {
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        let m = s.to_string();
        if !msg.contains(&m) {
            msg = format!("{msg}: {m}");
        }
        src = s.source();
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ses_smtp_password_matches_aws_derivation() {
        // Expected value from AWS's documented algorithm, computed separately in Python
        // (hmac/hashlib) for this made-up key.
        let p = ses_smtp_password("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "us-east-1");
        assert_eq!(p, "BLBM/9hSUELfq8Gw+rU1YcBjkOxGbhT2XG763xVLGWL9");
        assert_ne!(p, ses_smtp_password("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "eu-west-1"));
    }

    #[tokio::test]
    async fn settings_build_mailers_and_validate() {
        let ses = EmailSettings::Ses {
            region: "eu-west-1".into(),
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: "secret".into(),
            from: "Qubit <noreply@example.com>".into(),
        };
        assert!(ses.mailer(Some("q.example.com".into())).is_ok());
        let json = serde_json::to_value(&ses).unwrap();
        assert_eq!(json["provider"], "ses");
        let bad_region = EmailSettings::Ses {
            region: "mars-1".into(),
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: "secret".into(),
            from: "a@b.co".into(),
        };
        assert!(bad_region.validate().is_err());
        let smtp: EmailSettings = serde_json::from_value(serde_json::json!({
            "provider": "smtp", "host": "smtp.example.com", "port": 587, "security": "starttls",
            "username": "u", "password": "p", "from": "noreply@example.com"
        }))
        .unwrap();
        assert!(smtp.mailer(None).is_ok());
        let half = EmailSettings::Smtp {
            host: "smtp.example.com".into(),
            port: 25,
            security: Security::None,
            username: "u".into(),
            password: String::new(),
            from: "a@b.co".into(),
        };
        assert!(half.validate().is_err());
    }

    #[tokio::test]
    async fn accepts_ses_implicit_tls_and_starttls_urls() {
        // Amazon SES style: implicit TLS on 465, percent-encoded credentials (+ / =).
        let helo = hello_name(Some("https://cloud.usequbit.app"), None);
        let m = Mailer::new(
            "smtps://AKIAEXAMPLE%2Buser:BAbc%2Bdef%2Fghi%3D@email-smtp.us-east-1.amazonaws.com:465",
            "Qubit <noreply@usequbit.app>",
            helo,
        )
        .unwrap();
        assert_eq!(m.from.name.as_deref(), Some("Qubit"));
        assert_eq!(m.from.email.to_string(), "noreply@usequbit.app");
        assert_eq!(m.hello_name(), Some("cloud.usequbit.app"));
        // Self-hosters: STARTTLS on 587, explicit HELO override.
        let m = Mailer::new(
            "smtp://user:pass@smtp.example.com:587?tls=required",
            "noreply@example.com",
            hello_name(Some("https://qubit.example.com"), Some("mail.example.com")),
        )
        .unwrap();
        assert_eq!(m.hello_name(), Some("mail.example.com"));
        assert!(Mailer::new("smtps://h:465", "not an address", None).is_err());
    }

    #[test]
    fn hello_name_from_public_url() {
        let h = |u: Option<&str>, o: Option<&str>| hello_name(u, o);
        assert_eq!(h(Some("https://cloud.usequbit.app/"), None).as_deref(), Some("cloud.usequbit.app"));
        assert_eq!(h(Some("http://Qubit.Example.com:8787/x"), None).as_deref(), Some("qubit.example.com"));
        assert_eq!(h(Some("https://[::1]:8787"), None).as_deref(), Some("::1"));
        assert_eq!(h(None, Some(" relay.example.org ")).as_deref(), Some("relay.example.org"));
        assert_eq!(h(None, None), None);
    }
}
