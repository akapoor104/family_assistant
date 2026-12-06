use thiserror::Error;

/// Errors from parsing or building core types.
///
/// Messages never echo the rejected input, because it may hold personal or
/// sensitive text and error messages end up in logs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    /// A string is not a valid id of the expected kind.
    #[error("invalid {kind}: {reason}")]
    InvalidId {
        /// What was expected, for example `member id`.
        kind: &'static str,
        /// Why it was rejected.
        reason: &'static str,
    },
    /// A string is not a valid event topic.
    #[error("invalid event topic: {0}")]
    InvalidTopic(&'static str),
    /// A string is not one of the known values of an enumeration.
    #[error("unknown {kind}")]
    UnknownValue {
        /// What was expected, for example `audience`.
        kind: &'static str,
    },
    /// An event was given the `sensitive` data class.
    #[error("events must not carry sensitive data; publish the fact and keep figures in records")]
    SensitiveEvent,
}
