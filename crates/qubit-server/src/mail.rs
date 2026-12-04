//! Optional SMTP delivery of invite emails (`QUBIT_SMTP_URL`, `QUBIT_SMTP_FROM`,
//! `QUBIT_SMTP_HELO`).

use anyhow::{Context as _, Result};
use lettre::message::Mailbox;
use lettre::transport::smtp::extension::ClientId;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

#[derive(Clone)]
pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    /// EHLO name sent to the SMTP server (`None` = lettre's default, the local hostname).
    hello_name: Option<String>,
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
            AsyncSmtpTransport::<Tokio1Executor>::from_url(url).context("invalid QUBIT_SMTP_URL")?;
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
        self.transport.send(msg).await.context("SMTP send failed")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
