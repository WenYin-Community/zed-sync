pub mod backend;
pub mod config;
pub mod engine;
pub mod error;
pub mod model;
pub mod normalize;
pub mod plan;
pub mod state;

pub use backend::{
    BackendCapabilities, BackendError, MemoryBackend, RemoteSnapshot, RemoteVersion, SyncBackend,
    validate_remote,
};
pub use config::{BackendConfig, SyncConfig, default_state_dir, zed_config_dir};
pub use engine::{SyncEngine, SyncReport, SyncStatus};
pub use error::{Error, Result};
pub use model::{
    MAX_EXTENSIONS, MAX_FILE_BYTES, MAX_SNAPSHOT_BYTES, OPTIONAL_FILES, Payload, SCHEMA_VERSION,
    SETTINGS_FILE, SUPPORTED_FILES, Snapshot, SnapshotFile, sha256_hex,
};
pub use normalize::{
    NormalizationPolicy, materialize_local_files, normalize_local_files, sanitize_payload,
};
pub use plan::{
    Approvals, ChangeSource, Confirmation, ConfirmationKind, Conflict, ConflictKind, ItemDecision,
    LogicalItem, MergeAction, SyncPlan, plan_sync,
};
pub use state::{
    LocalChanges, PersistedState, StateStore, TransactionJournal, compute_local_changes,
    read_config_files,
};
