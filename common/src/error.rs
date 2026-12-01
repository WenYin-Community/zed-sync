use std::path::PathBuf;

use thiserror::Error;

use crate::backend::BackendError;

/// Errors produced by the sync core.
#[derive(Debug, Error)]
pub enum Error {
    #[error("backend error: {0}")]
    Backend(#[from] BackendError),

    #[error("recovery is blocked and requires user action: {0}")]
    RecoveryBlocked(String),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid JSONC in {file}: {message}")]
    InvalidJsonc { file: String, message: String },

    #[error("invalid normalization policy: {0}")]
    InvalidPolicy(String),

    #[error("invalid settings-sync configuration: {0}")]
    Config(String),

    #[error("could not resolve a local directory: {0}")]
    PathResolution(String),

    #[error("credential store error: {0}")]
    CredentialStore(String),

    #[error("another synchronization process is active")]
    Busy,

    #[error("invalid snapshot: {0}")]
    InvalidSnapshot(String),

    #[error("unsupported snapshot schema version {0}")]
    UnsupportedSchema(u32),

    #[error("{kind} payload is too large: {actual} bytes exceeds {limit} bytes")]
    PayloadTooLarge {
        kind: &'static str,
        actual: usize,
        limit: usize,
    },

    #[error("invalid extension id: {0:?}")]
    InvalidExtensionId(String),

    #[error("invalid persisted state: {0}")]
    InvalidState(String),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Returns true when the Zed settings file is absent, empty, or does not
    /// contain the `lsp.settings-sync.initialization_options` block yet.
    #[must_use]
    pub fn is_missing_config(&self) -> bool {
        match self {
            Self::Io { source, .. } => source.kind() == std::io::ErrorKind::NotFound,
            Self::Config(message) => {
                message.contains("missing /lsp/settings-sync/initialization_options")
                    || message == "Zed settings are empty"
            }
            _ => false,
        }
    }
}
