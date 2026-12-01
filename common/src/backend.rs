use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use thiserror::Error;

use crate::model::Snapshot;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BackendCapabilities {
    pub conditional_write: bool,
    pub remote_history: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteVersion(pub String);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteSnapshot {
    pub snapshot: Snapshot,
    pub version: RemoteVersion,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum BackendError {
    #[error("backend is not configured")]
    NotConfigured,

    #[error("invalid backend configuration: {0}")]
    InvalidConfig(String),

    #[error("authentication failed")]
    Unauthorized,

    #[error("permission denied")]
    Forbidden,

    #[error("remote snapshot does not exist")]
    NotFound,

    #[error("remote version conflict: {0}")]
    Conflict(String),

    #[error("backend is offline: {0}")]
    Offline(String),

    #[error("backend request timed out: {0}")]
    Timeout(String),

    #[error("backend rate limit exceeded (retry after: {retry_after_seconds:?}s)")]
    RateLimited { retry_after_seconds: Option<u64> },

    #[error("remote storage is full")]
    StorageFull,

    #[error("remote payload is invalid: {0}")]
    InvalidPayload(String),

    #[error("backend operation is unsupported: {0}")]
    Unsupported(String),

    #[error("backend transport error: {0}")]
    Transport(String),
}

#[async_trait]
pub trait SyncBackend: Send + Sync {
    /// Checks connectivity, authentication, and provider capabilities.
    ///
    /// # Errors
    ///
    /// Returns a provider-specific backend error.
    async fn check(&self) -> std::result::Result<BackendCapabilities, BackendError>;

    /// Reads the current remote snapshot.
    ///
    /// # Errors
    ///
    /// Returns a provider-specific backend error or invalid-payload error.
    async fn read(&self) -> std::result::Result<Option<RemoteSnapshot>, BackendError>;

    /// Writes a snapshot only if the remote version still matches `expected`.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError::Conflict`] when another writer changed the
    /// remote version, and a provider-specific error for transport failures.
    async fn write(
        &self,
        expected: Option<&RemoteVersion>,
        snapshot: &Snapshot,
    ) -> std::result::Result<RemoteSnapshot, BackendError>;
}

/// Deterministic in-memory backend used by core contract tests.
#[derive(Debug, Clone)]
pub struct MemoryBackend {
    state: Arc<Mutex<Option<RemoteSnapshot>>>,
    capabilities: BackendCapabilities,
    write_calls: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for MemoryBackend {
    fn default() -> Self {
        Self::new(BackendCapabilities::default())
    }
}

impl MemoryBackend {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self {
            state: Arc::new(Mutex::new(None)),
            capabilities,
            write_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    #[must_use]
    pub fn with_snapshot(snapshot: Snapshot, capabilities: BackendCapabilities) -> Self {
        let backend = Self::new(capabilities);
        let version = RemoteVersion(snapshot.revision.clone());
        if let Ok(mut state) = backend.state.lock() {
            *state = Some(RemoteSnapshot { snapshot, version });
        }
        backend
    }

    /// # Errors
    ///
    /// Returns an error if the internal test mutex is poisoned.
    pub fn snapshot(&self) -> std::result::Result<Option<RemoteSnapshot>, BackendError> {
        self.state
            .lock()
            .map(|state| state.clone())
            .map_err(|_| BackendError::Transport("test backend mutex poisoned".to_owned()))
    }

    #[must_use]
    pub fn write_calls(&self) -> usize {
        self.write_calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl SyncBackend for MemoryBackend {
    async fn check(&self) -> std::result::Result<BackendCapabilities, BackendError> {
        Ok(self.capabilities.clone())
    }

    async fn read(&self) -> std::result::Result<Option<RemoteSnapshot>, BackendError> {
        self.snapshot()
    }

    async fn write(
        &self,
        expected: Option<&RemoteVersion>,
        snapshot: &Snapshot,
    ) -> std::result::Result<RemoteSnapshot, BackendError> {
        snapshot
            .validate()
            .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| BackendError::Transport("test backend mutex poisoned".to_owned()))?;

        match (&*state, expected) {
            (None, None) | (Some(_), Some(_)) => {}
            (None, Some(version)) => {
                return Err(BackendError::Conflict(format!(
                    "expected {}, but remote does not exist",
                    version.0
                )));
            }
            (Some(remote), None) => {
                return Err(BackendError::Conflict(format!(
                    "expected no remote, but found {}",
                    remote.version.0
                )));
            }
        }
        if let (Some(remote), Some(expected)) = (&*state, expected)
            && &remote.version != expected
        {
            return Err(BackendError::Conflict(format!(
                "expected {}, found {}",
                expected.0, remote.version.0
            )));
        }

        let remote = RemoteSnapshot {
            snapshot: snapshot.clone(),
            version: RemoteVersion(snapshot.revision.clone()),
        };
        *state = Some(remote.clone());
        self.write_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(remote)
    }
}

/// Validates a remote snapshot and wraps it with a provider version.
///
/// # Errors
///
/// Returns [`BackendError::InvalidPayload`] if the snapshot is invalid.
pub fn validate_remote(
    snapshot: Snapshot,
    version: impl Into<String>,
) -> Result<RemoteSnapshot, BackendError> {
    snapshot
        .validate()
        .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;
    Ok(RemoteSnapshot {
        snapshot,
        version: RemoteVersion(version.into()),
    })
}
