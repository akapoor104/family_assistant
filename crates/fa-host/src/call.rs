//! Who a call is for, and how it can fail.

use fa_core::{MemberId, Mode, Role, Subject, Timestamp};
use fa_store::Visibility;
use thiserror::Error;

/// Who is acting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Viewer {
    /// A signed-in member.
    Member {
        /// The member.
        id: MemberId,
        /// Their role.
        role: Role,
        /// Their interface mode.
        mode: Mode,
    },
    /// The core itself: events, schedules, migrations.
    System,
}

/// The context of one plugin call, decided by the server (who may see what)
/// and passed to the plugin as `ctx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallContext {
    /// Who is acting.
    pub viewer: Viewer,
    /// Whose data.
    pub subject: Subject,
    /// Whether the viewer sees the subject's private records. The server
    /// sets [`Visibility::Owner`] only for the subject itself, a guardian or
    /// the system.
    pub visibility: Visibility,
    /// The current time.
    pub now: Timestamp,
    /// The family's IANA time zone.
    pub timezone: String,
}

impl CallContext {
    /// A system call (events, schedules, migrations) for `subject`.
    #[must_use]
    pub fn system(subject: Subject, now: Timestamp, timezone: impl Into<String>) -> Self {
        Self {
            viewer: Viewer::System,
            subject,
            visibility: Visibility::Owner,
            now,
            timezone: timezone.into(),
        }
    }
}

/// The kind of error a plugin returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginErrorKind {
    /// Bad input.
    Invalid,
    /// Not allowed.
    Denied,
    /// Not possible now.
    Unavailable,
    /// Anything else.
    Failed,
}

impl PluginErrorKind {
    /// Lowercase name, as in scenario files.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Denied => "denied",
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
        }
    }
}

/// Why a plugin call did not produce a usable result.
///
/// Messages come from the plugin or the runtime and go to the log; the
/// server shows members only a generic error card.
#[derive(Debug, Error)]
pub enum CallError {
    /// The plugin returned an error.
    #[error("plugin returned {}: {message}", kind.as_str())]
    Plugin {
        /// Which kind.
        kind: PluginErrorKind,
        /// The plugin's message.
        message: String,
    },
    /// The call ran past its time limit.
    #[error("plugin call timed out")]
    Timeout,
    /// The plugin trapped (panicked, ran out of memory, or misbehaved).
    #[error("plugin trapped: {0}")]
    Trap(String),
    /// The plugin returned something that is not what the contract asks for.
    #[error("plugin returned an invalid result: {0}")]
    BadOutput(String),
    /// The request names something the manifest does not declare (a view).
    #[error("not declared by the plugin: {0}")]
    Undeclared(String),
    /// The host could not run the call.
    #[error("host error: {0}")]
    Host(String),
}
