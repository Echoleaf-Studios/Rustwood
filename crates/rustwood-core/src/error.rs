use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("validation failed: {0}")]
    Validation(String),

    #[error("authentication failed")]
    Authentication,

    #[error("not found: {0}")]
    NotFound(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("initial setup has already been completed")]
    SetupCompleted,

    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("database migration error: {0}")]
    Migration(String),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("storage integrity error: {0}")]
    Storage(String),

    #[error("mailbox quota exceeded")]
    QuotaExceeded,

    #[error("password hashing error")]
    PasswordHash,

    #[error("cryptographic operation failed: {0}")]
    Crypto(String),
}
