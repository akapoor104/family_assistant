//! Email over SMTP (`lettre`). Optional: without `FA_SMTP_*` settings the
//! server runs without an email channel and reports it as off.

use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::send::{BoxFuture, EmailMessage, EmailSender, SendError};

/// How the connection is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmtpTls {
    /// Plain connection upgraded with STARTTLS (usual for port 587).
    #[default]
    StartTls,
    /// TLS from the first byte (usual for port 465).
    Tls,
    /// No encryption. Only for a relay on the same machine.
    None,
}

/// SMTP settings.
#[derive(Clone)]
pub struct SmtpConfig {
    /// Server name.
    pub host: String,
    /// Port.
    pub port: u16,
    /// Login, if the server needs one.
    pub username: Option<String>,
    /// Password for the login.
    pub password: Option<String>,
    /// The sender: `name <address>` or a bare address.
    pub from: String,
    /// Connection protection.
    pub tls: SmtpTls,
}

impl std::fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("from", &self.from)
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

/// Sends through an SMTP relay.
pub struct SmtpSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpSender {
    /// Builds the sender. No connection is made until the first message.
    pub fn new(config: &SmtpConfig) -> Result<Self, String> {
        let from: Mailbox = config
            .from
            .parse()
            .map_err(|_| "FA_SMTP_FROM is not an email address".to_owned())?;
        let builder = match config.tls {
            SmtpTls::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host)
                .map_err(|e| e.to_string())?,
            SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
                .map_err(|e| e.to_string())?,
            SmtpTls::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host),
        };
        let mut builder = builder.port(config.port);
        if let (Some(user), Some(pass)) = (&config.username, &config.password) {
            builder = builder.credentials(Credentials::new(user.clone(), pass.clone()));
        }
        Ok(Self {
            transport: builder.build(),
            from,
        })
    }

    /// Builds the message to send. Public for tests.
    pub fn build(&self, message: &EmailMessage) -> Result<Message, SendError> {
        let address = message
            .to
            .parse()
            .map_err(|_| SendError::permanent("recipient address is not valid"))?;
        let to = Mailbox::new(Some(message.to_name.clone()), address);
        Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(message.subject.clone())
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .body(message.text.clone())
            .map_err(|_| SendError::permanent("message could not be built"))
    }
}

impl EmailSender for SmtpSender {
    fn send<'a>(&'a self, message: &'a EmailMessage) -> BoxFuture<'a, Result<(), SendError>> {
        Box::pin(async move {
            let built = self.build(message)?;
            match self.transport.send(built).await {
                Ok(_) => Ok(()),
                Err(e) if e.is_permanent() => Err(SendError::permanent(format!(
                    "smtp refused: {}",
                    reason(&e)
                ))),
                Err(e) => Err(SendError::retry(format!("smtp failed: {}", reason(&e)))),
            }
        })
    }
}

/// The error's own text can echo parts of the message, so keep only its kind.
fn reason(e: &lettre::transport::smtp::Error) -> &'static str {
    if e.is_permanent() {
        "permanent error"
    } else if e.is_transient() {
        "temporary error"
    } else if e.is_timeout() {
        "timeout"
    } else if e.is_tls() {
        "tls error"
    } else {
        "connection error"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sender() -> SmtpSender {
        SmtpSender::new(&SmtpConfig {
            host: "smtp.example.org".into(),
            port: 587,
            username: Some("u".into()),
            password: Some("p".into()),
            from: "Family Assistant <fa@example.org>".into(),
            tls: SmtpTls::StartTls,
        })
        .unwrap()
    }

    #[test]
    fn builds_a_plain_text_message() {
        let s = sender();
        let m = s
            .build(&EmailMessage {
                to: "mum@example.org".into(),
                to_name: "Mum".into(),
                subject: "Reminder".into(),
                text: "Open the app".into(),
            })
            .unwrap();
        let text = String::from_utf8(m.formatted()).unwrap();
        assert!(text.contains("Subject: Reminder"));
        assert!(text.contains("mum@example.org"));
        assert!(text.contains("fa@example.org"));
    }

    #[test]
    fn bad_addresses_are_refused() {
        assert!(
            SmtpSender::new(&SmtpConfig {
                host: "h".into(),
                port: 25,
                username: None,
                password: None,
                from: "nope".into(),
                tls: SmtpTls::None,
            })
            .is_err()
        );
        let err = sender()
            .build(&EmailMessage {
                to: "not an address".into(),
                to_name: String::new(),
                subject: "x".into(),
                text: "y".into(),
            })
            .unwrap_err();
        assert_eq!(err.kind, crate::send::SendErrorKind::Permanent);
    }
}
