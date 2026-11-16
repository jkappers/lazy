//! Outgoing email: today only invitations (D52).
//!
//! A [`Mailer`] is one of three things: [`Mailer::Disabled`] (no SMTP configured; sending fails
//! with [`MailError::NotConfigured`], so the admin is told to copy the link), [`Mailer::Smtp`]
//! (`LAZY_SMTP_URL`), or [`Mailer::Capture`] (tests: messages are kept in an [`Outbox`]).
//!
//! A message is built from fixed templates and a few fields. The invitee's address is the only
//! recipient and is parsed as a single address; no other user text reaches a header (the subject
//! holds the workspace name, which lettre encodes).

use std::sync::{Arc, Mutex};

use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{Address, AsyncTransport, Message, Tokio1Executor};

/// A message to one person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: Address,
    pub subject: String,
    pub text: String,
    pub html: String,
}

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error("email is not set up on this server")]
    NotConfigured,
    #[error("could not send the email: {0}")]
    Send(String),
}

/// Messages a [`Mailer::Capture`] has been asked to send.
#[derive(Debug, Clone, Default)]
pub struct Outbox(Arc<Mutex<Vec<Mail>>>);

impl Outbox {
    pub fn sent(&self) -> Vec<Mail> {
        self.0.lock().expect("outbox lock").clone()
    }
}

pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

#[derive(Clone, Default)]
pub enum Mailer {
    #[default]
    Disabled,
    Smtp(Arc<SmtpMailer>),
    /// Keeps what it is asked to send; with `fail`, every send fails (a test of the failure path).
    Capture {
        outbox: Outbox,
        fail: bool,
    },
}

impl std::fmt::Debug for Mailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The SMTP URL holds credentials, so nothing of it is shown.
        f.write_str(match self {
            Mailer::Disabled => "Mailer::Disabled",
            Mailer::Smtp(_) => "Mailer::Smtp",
            Mailer::Capture { .. } => "Mailer::Capture",
        })
    }
}

impl Mailer {
    /// An SMTP mailer from a URL such as `smtps://user:pass@host:465` or
    /// `smtp://localhost:1025` and the sender (`Lazy <invites@example.com>`).
    pub fn smtp(url: &str, from: &str) -> Result<Self, String> {
        let from: Mailbox = from
            .parse()
            .map_err(|e| format!("LAZY_MAIL_FROM is not an address: {e}"))?;
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(url)
            .map_err(|e| format!("LAZY_SMTP_URL is not valid: {e}"))?
            .build();
        Ok(Mailer::Smtp(Arc::new(SmtpMailer { transport, from })))
    }

    /// A mailer for tests, and the outbox to read what it was asked to send.
    pub fn capture() -> (Self, Outbox) {
        let outbox = Outbox::default();
        (
            Mailer::Capture {
                outbox: outbox.clone(),
                fail: false,
            },
            outbox,
        )
    }

    /// A mailer for tests whose every send fails.
    pub fn failing() -> Self {
        Mailer::Capture {
            outbox: Outbox::default(),
            fail: true,
        }
    }

    pub async fn send(&self, mail: Mail) -> Result<(), MailError> {
        match self {
            Mailer::Disabled => Err(MailError::NotConfigured),
            Mailer::Capture { fail: true, .. } => Err(MailError::Send("simulated failure".into())),
            Mailer::Capture { outbox, .. } => {
                outbox.0.lock().expect("outbox lock").push(mail);
                Ok(())
            }
            Mailer::Smtp(smtp) => {
                let message = Message::builder()
                    .from(smtp.from.clone())
                    .to(Mailbox::new(None, mail.to))
                    .subject(mail.subject)
                    .multipart(MultiPart::alternative_plain_html(mail.text, mail.html))
                    .map_err(|e| MailError::Send(e.to_string()))?;
                smtp.transport
                    .send(message)
                    .await
                    .map(|_| ())
                    .map_err(|e| MailError::Send(e.to_string()))
            }
        }
    }
}

/// The invitation email. `link` is the whole address; `inviter` and `workspace` are display names.
pub fn invitation_mail(
    to: Address,
    workspace: &str,
    inviter: &str,
    link: &str,
    expires_in_days: u64,
) -> Mail {
    let when = match expires_in_days {
        0 | 1 => "1 day".to_owned(),
        n => format!("{n} days"),
    };
    let text = format!(
        "{inviter} invited you to join {workspace}.\n\nOpen this link to create your account \
         and join:\n{link}\n\nThe link works once and expires in {when}. If you weren't \
         expecting this, ignore this email.\n"
    );
    let html = format!(
        "<p>{inviter} invited you to join <b>{workspace}</b>.</p>\
         <p><a href=\"{link}\">Join {workspace}</a></p>\
         <p>The link works once and expires in {when}. If you weren't expecting this, \
         ignore this email.</p>",
        inviter = escape(inviter),
        workspace = escape(workspace),
        link = escape(link),
    );
    Mail {
        to,
        subject: format!("{inviter} invited you to {workspace}"),
        text,
        html,
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escapes_names_and_the_link() {
        let mail = invitation_mail(
            "a@example.com".parse().unwrap(),
            "<b>Team</b>",
            "Al & Bo",
            "https://x.test/web/?invite=A&b=\"c",
            7,
        );
        assert!(!mail.html.contains("<b>Team</b>"));
        assert!(mail.html.contains("&lt;b&gt;Team&lt;/b&gt;"));
        assert!(mail.html.contains("Al &amp; Bo"));
        assert!(mail.html.contains("A&amp;b=&quot;c"));
        assert!(mail.text.contains("https://x.test/web/?invite=A&b=\"c"));
    }

    #[tokio::test]
    async fn disabled_fails_and_capture_keeps() {
        let mail = invitation_mail("a@example.com".parse().unwrap(), "W", "I", "l", 7);
        assert!(matches!(
            Mailer::Disabled.send(mail.clone()).await,
            Err(MailError::NotConfigured)
        ));
        let (mailer, outbox) = Mailer::capture();
        mailer.send(mail.clone()).await.unwrap();
        assert_eq!(outbox.sent(), vec![mail.clone()]);
        assert!(Mailer::failing().send(mail).await.is_err());
    }
}
