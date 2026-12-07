use thiserror::Error;

/// Errors from the store.
///
/// Messages never include stored values, secret names' contents or keys,
/// because errors end up in logs.
#[derive(Debug, Error)]
pub enum StoreError {
    /// The database reported an error.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    /// A migration failed to apply.
    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// A sealed value failed to decrypt: wrong key, moved or damaged.
    #[error("decryption failed")]
    Crypto,
    /// The operating system's random source failed.
    #[error("random source unavailable")]
    Random,
    /// A secret name is not of the allowed form.
    #[error("invalid secret name: {0}")]
    InvalidSecretName(&'static str),
    /// A stored value could not be read back as its type.
    #[error("corrupt stored value in {0}")]
    Corrupt(&'static str),
    /// A file path cannot be used.
    #[error("invalid path: {0}")]
    InvalidPath(&'static str),
    /// Two members cannot share an email or Google subject, or an id is taken.
    #[error("already exists: {0}")]
    Conflict(&'static str),
    /// Input that the store refuses, with a short reason.
    #[error("invalid: {0}")]
    Invalid(&'static str),
    /// The thing does not exist, or the caller may not see it.
    #[error("not found")]
    NotFound,
}
