//! Errors returned by `r3akt-rdo-adapter`.

use thiserror::Error;

/// Errors produced by ontology encoding, key persistence, or RDO node operations.
#[derive(Debug, Error)]
pub enum AdapterError {
    /// An RDO protocol or verification error.
    #[error("rdo error: {0}")]
    Rdo(#[from] rdo_core::RdoError),

    /// An RDO store error.
    #[error("rdo store error: {0}")]
    Store(#[from] rdo_core::StoreError),

    /// A local key/metadata `SQLite` error.
    #[error("key store error: {0}")]
    KeyDb(#[from] rusqlite::Error),

    /// An ontology validation or identifier parsing error.
    #[error("validation error: {0}")]
    Validation(String),

    /// An operation was rejected by the remote or local owner.
    #[error("operation rejected with status {0:?}")]
    OpStatus(rdo_core::Status),

    /// The requested local object does not exist on this node.
    #[error("unknown local object: {0}")]
    UnknownObject(String),

    /// The object is already withdrawn and cannot be modified further.
    #[error("object is already withdrawn: {0}")]
    Withdrawn(String),

    /// A blocking task panicked or was cancelled.
    #[error("task join error: {0}")]
    Join(#[from] tokio::task::JoinError),

    /// JSON serialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Convenience result alias for this crate.
pub type Result<T> = std::result::Result<T, AdapterError>;
