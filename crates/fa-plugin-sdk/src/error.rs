//! Errors crossing the boundary in either direction.

use std::fmt;

use crate::bindings;

/// What a host service or a plugin function can fail with. Messages go to
/// the log: never put stored values or sensitive data in them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The input was malformed.
    Invalid(String),
    /// Not allowed by the manifest or the rules.
    Denied(String),
    /// Not possible now (budget, privacy, a service is down). Fall back.
    Unavailable(String),
    /// Anything else.
    Failed(String),
}

/// `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Shorthand for [`Error::Invalid`].
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    /// Shorthand for [`Error::Failed`].
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }

    /// Whether this is [`Error::Unavailable`], the case every `decide` caller
    /// must handle.
    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) => write!(f, "invalid: {m}"),
            Self::Denied(m) => write!(f, "denied: {m}"),
            Self::Unavailable(m) => write!(f, "unavailable: {m}"),
            Self::Failed(m) => write!(f, "failed: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Invalid(format!("JSON: {e}"))
    }
}

impl From<bindings::Error> for Error {
    fn from(e: bindings::Error) -> Self {
        match e {
            bindings::Error::Invalid(m) => Self::Invalid(m),
            bindings::Error::Denied(m) => Self::Denied(m),
            bindings::Error::Unavailable(m) => Self::Unavailable(m),
            bindings::Error::Failed(m) => Self::Failed(m),
        }
    }
}

impl From<Error> for bindings::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::Invalid(m) => Self::Invalid(m),
            Error::Denied(m) => Self::Denied(m),
            Error::Unavailable(m) => Self::Unavailable(m),
            Error::Failed(m) => Self::Failed(m),
        }
    }
}
