//! Notifications: the in-app inbox, email and web push (WP-2.6).
//!
//! One [`Notifier`] serves the host `notify` service, core code (for example
//! "action needed" to admins) and, later, task reminders. The inbox always
//! gets the full item. Outside channels get what [`outbound`] allows: for a
//! `sensitive` item only a generic title and a link back into the app
//! (CLAUDE.md rule 6). Channels sit behind the [`EmailSender`] and
//! [`PushSender`] traits so tests use fakes.
//!
//! Google Calendar and Tasks sync (also listed in ARCHITECTURE section 2) is
//! a later package; it must build its text with [`outbound::outbound`] too.

mod model;
mod notifier;
pub mod outbound;
mod send;
pub mod smtp;
pub mod webpush;

use std::sync::Arc;

pub use model::{
    Channel, DigestPrefs, InboxItem, InboxPage, LiveNotice, MAX_BODY_CHARS, MAX_TITLE_CHARS,
    Notification, Prefs, QuietHours, Severity, SeverityChannels,
};
pub use notifier::{
    AdminAlerts, ChannelStatus, Config, Households, Notifier, NotifyError, PassReport, RetryPolicy,
};
pub use send::{
    BoxFuture, EmailMessage, EmailSender, FakeEmail, FakePush, PushRequest, PushSender,
    PushSubscription, SendError, SendErrorKind,
};

/// Source of the current time, as `fa-bus` uses.
pub type Clock = Arc<dyn Fn() -> fa_core::Timestamp + Send + Sync>;

/// Devices a member may register for web push.
pub const MAX_SUBSCRIPTIONS_PER_MEMBER: usize = 10;

#[cfg(test)]
mod tests;
