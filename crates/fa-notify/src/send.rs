//! The outside channels, behind traits so tests use fakes (never a live
//! service). What reaches these traits is already the outbound form: for a
//! sensitive item, a generic title (see `outbound`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

/// A boxed future, as `fa-bus` uses.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How a failed send should be treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendErrorKind {
    /// Try again later.
    Retry,
    /// Do not try again.
    Permanent,
    /// The push subscription no longer exists; drop it.
    Gone,
}

/// A failed send. The message is a short reason and must not contain item text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SendError {
    /// What to do about it.
    pub kind: SendErrorKind,
    /// Short reason, logged and kept as delivery detail.
    pub message: String,
}

impl SendError {
    /// A failure worth retrying.
    #[must_use]
    pub fn retry(message: impl Into<String>) -> Self {
        Self {
            kind: SendErrorKind::Retry,
            message: message.into(),
        }
    }

    /// A failure that will not get better.
    #[must_use]
    pub fn permanent(message: impl Into<String>) -> Self {
        Self {
            kind: SendErrorKind::Permanent,
            message: message.into(),
        }
    }

    /// The subscription is gone.
    #[must_use]
    pub fn gone() -> Self {
        Self {
            kind: SendErrorKind::Gone,
            message: "subscription expired".into(),
        }
    }
}

/// One email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailMessage {
    /// Recipient address.
    pub to: String,
    /// Recipient display name.
    pub to_name: String,
    /// Subject line.
    pub subject: String,
    /// Plain-text body.
    pub text: String,
}

/// Sends email.
pub trait EmailSender: Send + Sync {
    /// Sends one message.
    fn send<'a>(&'a self, message: &'a EmailMessage) -> BoxFuture<'a, Result<(), SendError>>;
}

/// A browser's push subscription.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PushSubscription {
    /// The push service URL.
    pub endpoint: String,
    /// The browser's public key, base64url.
    pub p256dh: String,
    /// The authentication secret, base64url.
    pub auth: String,
}

/// One push message, before encryption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRequest {
    /// Where it goes.
    pub subscription: PushSubscription,
    /// JSON the service worker shows as given.
    pub payload: Vec<u8>,
    /// `Urgency` header value: `low`, `normal` or `high`.
    pub urgency: &'static str,
    /// How long the push service may hold it, in seconds.
    pub ttl_seconds: u32,
}

/// Sends web push messages.
pub trait PushSender: Send + Sync {
    /// Sends one message.
    fn send<'a>(&'a self, request: &'a PushRequest) -> BoxFuture<'a, Result<(), SendError>>;
}

/// An email sender that records what it is handed, for tests.
#[derive(Default)]
pub struct FakeEmail {
    sent: Mutex<Vec<EmailMessage>>,
    failures: Mutex<Vec<SendError>>,
}

impl FakeEmail {
    /// A sender that accepts everything.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes the next sends fail with these errors, in order.
    pub fn fail_with(&self, errors: Vec<SendError>) {
        *self.failures.lock().unwrap() = errors;
    }

    /// Everything accepted so far.
    #[must_use]
    pub fn sent(&self) -> Vec<EmailMessage> {
        self.sent.lock().unwrap().clone()
    }
}

impl EmailSender for FakeEmail {
    fn send<'a>(&'a self, message: &'a EmailMessage) -> BoxFuture<'a, Result<(), SendError>> {
        Box::pin(async move {
            let failure = {
                let mut f = self.failures.lock().unwrap();
                if f.is_empty() {
                    None
                } else {
                    Some(f.remove(0))
                }
            };
            if let Some(e) = failure {
                return Err(e);
            }
            self.sent.lock().unwrap().push(message.clone());
            Ok(())
        })
    }
}

/// A push sender that records what it is handed, for tests.
#[derive(Default)]
pub struct FakePush {
    sent: Mutex<Vec<PushRequest>>,
    failures: Mutex<Vec<SendError>>,
}

impl FakePush {
    /// A sender that accepts everything.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes the next sends fail with these errors, in order.
    pub fn fail_with(&self, errors: Vec<SendError>) {
        *self.failures.lock().unwrap() = errors;
    }

    /// Everything accepted so far.
    #[must_use]
    pub fn sent(&self) -> Vec<PushRequest> {
        self.sent.lock().unwrap().clone()
    }
}

impl PushSender for FakePush {
    fn send<'a>(&'a self, request: &'a PushRequest) -> BoxFuture<'a, Result<(), SendError>> {
        Box::pin(async move {
            let failure = {
                let mut f = self.failures.lock().unwrap();
                if f.is_empty() {
                    None
                } else {
                    Some(f.remove(0))
                }
            };
            if let Some(e) = failure {
                return Err(e);
            }
            self.sent.lock().unwrap().push(request.clone());
            Ok(())
        })
    }
}
