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

use lettre::message::header::ContentType;
use lettre::message::{Attachment, MultiPart, SinglePart};

mod template;

use template::{Block, Email};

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

    /// Send `text` as the plain-text part and `html` (with the inline header images) as the
    /// HTML part, so every client shows one or the other.
    async fn send(&self, to: &str, subject: &str, text: String, html: &Email<'_>) -> Result<()> {
        let msg = message(self.from.clone(), to, subject, text, html)?;
        self.transport.send(msg).await.map_err(|e| anyhow::anyhow!(smtp_error(&e)))?;
        Ok(())
    }

    /// A one-time sign-in link for the web dashboard.
    pub async fn send_magic_link(&self, to: &str, link: &str, minutes: u64) -> Result<()> {
        let text = format!(
            "Open this link to sign in to Qubit:\n\n  {link}\n\n\
             It works once and expires in {minutes} minutes. If you didn't ask for it, ignore this \
             email: nobody can sign in without opening the link.\n\n\
             Email sign-in opens the web dashboard only. Your vault stays locked until you enter \
             your master password in the Qubit app.\n"
        );
        let expiry = format!("It works once and expires in {minutes} minutes.");
        let blocks = magic_link_blocks(link, &expiry);
        let html = Email { preheader: &expiry, title: "Sign in to Qubit", heading: None, blocks: &blocks };
        self.send(to, "Sign in to Qubit", text, &html).await
    }

    /// The link that confirms a new email address, sent to that address.
    pub async fn send_email_change_confirm(&self, to: &str, link: &str, minutes: u64) -> Result<()> {
        let text = format!(
            "Confirm {to} for your Qubit account:\n\n  {link}\n\n\
             The link works once and expires in {minutes} minutes. Didn't ask for this? Ignore this \
             email: nothing changes until the link is opened.\n"
        );
        let lead = format!("Confirm {to} for your Qubit account.");
        let expiry = format!("The link works once and expires in {minutes} minutes.");
        let blocks = email_confirm_blocks(&lead, &expiry, link);
        let html = Email { preheader: &lead, title: "Confirm your new email", heading: None, blocks: &blocks };
        self.send(to, "Confirm your new email for Qubit", text, &html).await
    }

    /// Tells the old address that the account's email changed.
    pub async fn send_email_changed_notice(&self, to_old: &str, new_email: &str) -> Result<()> {
        let text = format!(
            "Your Qubit account now uses {new_email}. Sign-in links go there from now on.\n\n\
             Didn't change it? Contact your server's administrator.\n"
        );
        let lead = format!("Your Qubit account now uses {new_email}.");
        let blocks = email_changed_blocks(&lead);
        let html = Email { preheader: &lead, title: "Your email changed", heading: None, blocks: &blocks };
        self.send(to_old, "Your Qubit email changed", text, &html).await
    }

    /// The admin's "Send test email".
    pub async fn send_test(&self, to: &str, server: &str) -> Result<()> {
        let text = format!(
            "This is a test email from your Qubit server ({server}).\n\n\
             Email works: Qubit can now send sign-in links and organization invites.\n"
        );
        let rows = [("Server", server), ("Sent to", to)];
        let blocks = test_blocks(&rows);
        let html = Email {
            preheader: "Qubit can now send sign-in links and organization invites.",
            title: "Email works",
            heading: None,
            blocks: &blocks,
        };
        self.send(to, "Qubit test email", text, &html).await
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
        let text = format!(
            "{inviter} invited you to join \"{org_name}\" on Qubit.\n\n{open}\
             Or, in Qubit, choose Organizations > Accept invite and paste this code:\n\n  {token}\n\n\
             You need a Qubit account on this server with the address {to}. After you accept, an \
             admin confirms your key fingerprint before shared vaults unlock for you.\n"
        );
        let lead = format!("{inviter} invited you to {org_name}.");
        let blocks = invite_blocks(inviter, &lead, token, link);
        let title = format!("Join {org_name} on Qubit");
        let html = Email { preheader: &lead, title: &title, heading: Some(("Join", org_name)), blocks: &blocks };
        self.send(to, &format!("You're invited to {org_name} on Qubit"), text, &html).await
    }
}

/// `text` as the plain-text part and `html` (with its inline header images) as the HTML part,
/// so every client shows one or the other.
fn message(from: Mailbox, to: &str, subject: &str, text: String, html: &Email<'_>) -> Result<Message> {
    let jpeg = ContentType::parse("image/jpeg")?;
    let body = MultiPart::alternative().singlepart(SinglePart::plain(text)).multipart(
        MultiPart::related()
            .singlepart(SinglePart::html(template::render(html)))
            .singlepart(Attachment::new_inline("header-light".into()).body(template::HEADER_LIGHT.to_vec(), jpeg.clone()))
            .singlepart(Attachment::new_inline("header-dark".into()).body(template::HEADER_DARK.to_vec(), jpeg.clone()))
            .singlepart(Attachment::new_inline("footer-grid".into()).body(template::FOOTER_GRID.to_vec(), jpeg))
            .singlepart(
                Attachment::new_inline("footer-lockup".into())
                    .body(template::FOOTER_LOCKUP.to_vec(), ContentType::parse("image/png")?),
            ),
    );
    Ok(Message::builder()
        .from(from)
        .to(to.parse().context("invalid recipient address")?)
        .subject(subject)
        .multipart(body)?)
}

fn magic_link_blocks<'a>(link: &'a str, expiry: &'a str) -> [Block<'a>; 3] {
    [
        Block::Lede { avatar: None, lead: "Here's your sign-in link.", rest: expiry },
        Block::Button { label: "Sign in to Qubit", url: link },
        Block::Note("Didn't ask for this? Ignore this email: nobody can sign in without opening the link."),
    ]
}

fn email_confirm_blocks<'a>(lead: &'a str, expiry: &'a str, link: &'a str) -> [Block<'a>; 3] {
    [
        Block::Lede { avatar: None, lead, rest: expiry },
        Block::Button { label: "Confirm email", url: link },
        Block::Note("Didn't ask for this? Ignore this email: nothing changes until the link is opened."),
    ]
}

fn email_changed_blocks(lead: &str) -> [Block<'_>; 2] {
    [
        Block::Lede { avatar: None, lead, rest: "Sign-in links go there from now on." },
        Block::Note("Didn't change it? Contact your server's administrator."),
    ]
}

fn test_blocks<'a>(rows: &'a [(&'a str, &'a str)]) -> [Block<'a>; 3] {
    [
        Block::Lede {
            avatar: None,
            lead: "Your Qubit server can send email.",
            rest: "Sign-in links and organization invites will arrive from this address.",
        },
        Block::Status { ok: "Delivered", rows },
        Block::Note("You're getting this because an admin pressed Send test email in the Qubit dashboard."),
    ]
}

fn invite_blocks<'a>(inviter: &'a str, lead: &'a str, token: &'a str, link: Option<&'a str>) -> Vec<Block<'a>> {
    let mut b = vec![Block::Lede {
        avatar: Some(inviter),
        lead,
        rest: "Accept on the Mac where Qubit is installed.",
    }];
    match link {
        Some(url) => b.push(Block::Button { label: "Accept invite", url }),
        // No public URL to link to: the code is the only way in.
        None => b.push(Block::Code {
            caption: "In Qubit, choose Organizations \u{203a} Accept invite and paste this code:",
            value: token,
        }),
    }
    b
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
    fn message_has_text_html_and_inline_headers() {
        let rows = [("Server", "https://q.example.com")];
        let blocks = test_blocks(&rows);
        let e = Email { preheader: "p", title: "Email works", heading: None, blocks: &blocks };
        let m = message("Qubit <noreply@example.com>".parse().unwrap(), "a@example.com", "Hi", "plain".into(), &e)
            .unwrap();
        let raw = String::from_utf8(m.formatted()).unwrap();
        for part in ["multipart/alternative", "multipart/related", "text/plain", "text/html", "image/jpeg"] {
            assert!(raw.contains(part), "missing {part}");
        }
        for id in ["header-light", "header-dark", "footer-grid", "footer-lockup"] {
            assert!(raw.contains(&format!("Content-ID: <{id}>")), "missing {id}");
        }
        assert!(message("a@b.co".parse().unwrap(), "not an address", "Hi", "x".into(), &e).is_err());
    }

    /// `cargo test -p qubit-server write_email_previews -- --ignored` writes each email as a
    /// standalone HTML file (header images inlined) to look at in a browser.
    #[test]
    #[ignore]
    fn write_email_previews() {
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/email-previews");
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, e: &Email| {
            let html = template::render(e)
                .replace("cid:header-light", &format!("data:image/jpeg;base64,{}", b64(template::HEADER_LIGHT)))
                .replace("cid:header-dark", &format!("data:image/jpeg;base64,{}", b64(template::HEADER_DARK)))
                .replace("cid:footer-grid", &format!("data:image/jpeg;base64,{}", b64(template::FOOTER_GRID)))
                .replace("cid:footer-lockup", &format!("data:image/png;base64,{}", b64(template::FOOTER_LOCKUP)));
            std::fs::write(dir.join(name), html).unwrap();
        };
        let link = "https://qubit.example.com/magic?token=3f9c2a7e5b1d4c8a";
        let expiry = "It works once and expires in 15 minutes.";
        let blocks = magic_link_blocks(link, expiry);
        write("magic-link.html", &Email { preheader: expiry, title: "Sign in to Qubit", heading: None, blocks: &blocks });
        let rows = [("Server", "https://qubit.example.com"), ("Sent to", "ada@example.com")];
        let blocks = test_blocks(&rows);
        write("test.html", &Email { preheader: "", title: "Email works", heading: None, blocks: &blocks });
        let lead = "grace@example.com invited you to Platform Team.";
        let blocks = invite_blocks(
            "grace@example.com",
            lead,
            "qbi_7KX2-M9PQ-4RTV-8WZD",
            Some("https://qubit.example.com/invite/qbi_7KX2-M9PQ-4RTV-8WZD"),
        );
        let heading = Some(("Join", "Platform Team"));
        write("invite.html", &Email { preheader: lead, title: "Join Platform Team on Qubit", heading, blocks: &blocks });
        let lead = "Confirm ada@newmail.example for your Qubit account.";
        let expiry = "The link works once and expires in 30 minutes.";
        let blocks = email_confirm_blocks(lead, expiry, "https://qubit.example.com/account?confirm_email=qbe_3f9c2a7e");
        write("email-confirm.html", &Email { preheader: lead, title: "Confirm your new email", heading: None, blocks: &blocks });
        let lead = "Your Qubit account now uses ada@newmail.example.";
        let blocks = email_changed_blocks(lead);
        write("email-changed.html", &Email { preheader: lead, title: "Your email changed", heading: None, blocks: &blocks });
        println!("{}", dir.display());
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
