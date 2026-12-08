use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("username already taken: {0}")]
    UsernameTaken(String),
    #[error("account disabled: {0}")]
    AccountDisabled(String),
    #[error("the change would leave no active administrator: {0}")]
    LastAdministrator(String),
    #[error("identity already linked to {0}")]
    IdentityTaken(String),
    #[error("conversation storage is full ({0} bytes)")]
    StorageFull(i64),
    #[error("unknown account: {0}")]
    UnknownUser(String),
    #[error("There is already a {kind} named {name}")]
    DuplicateToolItem { kind: String, name: String },
}

pub type Result<T> = std::result::Result<T, StoreError>;
