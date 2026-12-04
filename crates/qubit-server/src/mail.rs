//! Optional SMTP delivery of invite emails (`QUBIT_SMTP_URL`, `QUBIT_SMTP_FROM`).

use anyhow::{Context as _, Result};
use lettre::message::Mailbox;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

#[derive(Clone)]
pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl Mailer {
    /// `url` is e.g. `smtps://user:pass@smtp.example.com:465` or
    /// `smtp://user:pass@smtp.example.com:587?tls=required`.
    pub fn new(url: &str, from: &str) -> Result<Self> {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(url)
            .context("invalid QUBIT_SMTP_URL")?
            .build();
        let from = from.parse().context("invalid QUBIT_SMTP_FROM")?;
        Ok(Self { transport, from })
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
