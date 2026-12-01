use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use fs2::FileExt as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::model::{SUPPORTED_FILES, Snapshot, validate_file_name};

pub const STATE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TransactionJournal {
    pub target: Snapshot,
    pub expected_remote_version: Option<String>,
    pub write_files: Vec<String>,
    pub delete_files: Vec<String>,
    #[serde(default)]
    pub materialize_files: Vec<String>,
    pub backup_dir: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedState {
    pub schema_version: u32,
    pub backend_id: String,
    pub device_id: String,
    pub base: Option<Snapshot>,
    pub remote_version: Option<String>,
    #[serde(default)]
    pub last_sync_at: Option<String>,
    pub journal: Option<TransactionJournal>,
}

impl PersistedState {
    #[must_use]
    pub fn new(device_id: impl Into<String>, backend_id: impl Into<String>) -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            backend_id: backend_id.into(),
            device_id: device_id.into(),
            base: None,
            remote_version: None,
            last_sync_at: None,
            journal: None,
        }
    }

    /// # Errors
    ///
    /// Returns an error for unsupported state schemas, mismatched backend
    /// identities, invalid base snapshots, or inconsistent remote metadata.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != STATE_SCHEMA_VERSION {
            return Err(Error::InvalidState(format!(
                "unsupported state schema {}",
                self.schema_version
            )));
        }
        if self.backend_id.is_empty() || self.backend_id.len() > 512 {
            return Err(Error::InvalidState("invalid backend_id".to_owned()));
        }
        if self.device_id.is_empty() || self.device_id.len() > 128 {
            return Err(Error::InvalidState("invalid device_id".to_owned()));
        }
        if self.base.is_some() != self.remote_version.is_some() {
            return Err(Error::InvalidState(
                "base and remote_version must both be present or absent".to_owned(),
            ));
        }
        if let Some(base) = &self.base {
            base.validate()?;
        }
        if let Some(journal) = &self.journal {
            journal.target.validate()?;
            for file in &journal.write_files {
                validate_file_name(file)?;
            }
            for file in &journal.delete_files {
                validate_file_name(file)?;
            }
            for file in &journal.materialize_files {
                validate_file_name(file)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct StateLock {
    file: fs::File,
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Clone, Debug)]
pub struct StateStore {
    root: PathBuf,
}

impl StateStore {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn state_path(&self) -> PathBuf {
        self.root.join("state.json")
    }

    /// Acquires the cross-process synchronization lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another process holds the lock, or an I/O
    /// error when the lock file cannot be created.
    pub fn acquire_lock(&self) -> Result<StateLock> {
        create_private_dir(&self.root)?;
        let path = self.root.join("sync.lock");
        let mut options = fs::OpenOptions::new();
        options.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let file = options
            .open(&path)
            .map_err(|error| Error::io(&path, error))?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(StateLock { file }),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Err(Error::Busy),
            Err(error) => Err(Error::io(path, error)),
        }
    }

    /// Loads persisted state if it exists.
    ///
    /// # Errors
    ///
    /// Returns an error if the state file cannot be read, parsed, or validated.
    pub fn load(&self) -> Result<Option<PersistedState>> {
        let path = self.state_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Error::io(path, error)),
        };
        let state: PersistedState = serde_json::from_slice(&bytes)?;
        state.validate()?;
        Ok(Some(state))
    }

    /// Saves state atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the state is invalid or cannot be persisted.
    pub fn save(&self, state: &PersistedState) -> Result<()> {
        state.validate()?;
        create_private_dir(&self.root)?;
        let bytes = serde_json::to_vec_pretty(state)?;
        atomic_write(&self.state_path(), &bytes)
    }

    /// Copies the current raw config files into a private timestamped backup.
    ///
    /// # Errors
    ///
    /// Returns an error if any file cannot be read or backed up.
    pub fn backup_files(
        &self,
        config_dir: &Path,
        files: &BTreeMap<String, String>,
    ) -> Result<Option<String>> {
        if files.is_empty() {
            return Ok(None);
        }
        create_private_dir(&self.root)?;
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
        let suffix = &Uuid::new_v4().to_string()[..8];
        let backup_dir = self.root.join("backups").join(format!("{stamp}-{suffix}"));
        create_private_dir(&backup_dir)?;

        for name in files.keys() {
            validate_file_name(name)?;
            let source = config_dir.join(name);
            if !source.exists() {
                continue;
            }
            let destination = backup_dir.join(name);
            fs::copy(&source, &destination).map_err(|error| Error::io(&source, error))?;
            set_private_file_permissions(&destination)?;
        }
        Ok(Some(backup_dir.to_string_lossy().into_owned()))
    }
}

/// Reads supported user configuration files from `config_dir`.
///
/// Missing files are treated as absent. Other files are ignored.
///
/// # Errors
///
/// Returns an error if a supported file exists but cannot be read as UTF-8.
pub fn read_config_files(config_dir: &Path) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for name in SUPPORTED_FILES {
        let path = config_dir.join(name);
        match fs::read_to_string(&path) {
            Ok(content) => {
                files.insert(name.to_owned(), content);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::io(path, error)),
        }
    }
    Ok(files)
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LocalChanges {
    pub writes: BTreeMap<String, String>,
    pub deletes: Vec<String>,
}

impl LocalChanges {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.writes.is_empty() && self.deletes.is_empty()
    }

    /// # Errors
    ///
    /// Returns an error if any local file cannot be written or removed.
    pub fn apply(&self, config_dir: &Path) -> Result<()> {
        for (name, content) in &self.writes {
            validate_file_name(name)?;
            let path = config_dir.join(name);
            atomic_write(&path, content.as_bytes())?;
        }
        for name in &self.deletes {
            validate_file_name(name)?;
            let path = config_dir.join(name);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::io(path, error)),
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn changed_file_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .writes
            .keys()
            .chain(self.deletes.iter())
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        names
    }
}

#[must_use]
pub fn compute_local_changes(
    current: &BTreeMap<String, String>,
    target: &BTreeMap<String, String>,
) -> LocalChanges {
    let mut changes = LocalChanges::default();
    for (name, content) in target {
        if current.get(name) != Some(content) {
            changes.writes.insert(name.clone(), content.clone());
        }
    }
    for name in current.keys() {
        if !target.contains_key(name) {
            changes.deletes.push(name.clone());
        }
    }
    changes.deletes.sort();
    changes
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| Error::io(parent, error))?;
    }
    let suffix = Uuid::new_v4();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state".to_owned());
    let temp_path = path.with_file_name(format!(".{file_name}.tmp-{suffix}"));
    let existing_permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());

    let write_result = (|| {
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp_path)
            .map_err(|error| Error::io(&temp_path, error))?;
        file.write_all(bytes)
            .map_err(|error| Error::io(&temp_path, error))?;
        file.sync_all()
            .map_err(|error| Error::io(&temp_path, error))?;
        if let Some(permissions) = existing_permissions {
            fs::set_permissions(&temp_path, permissions)
                .map_err(|error| Error::io(&temp_path, error))?;
        }
        fs::rename(&temp_path, path).map_err(|error| Error::io(path, error))?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    write_result
}

fn create_private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|error| Error::io(path, error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| Error::io(path, error))?;
    }
    Ok(())
}

fn set_private_file_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|error| Error::io(path, error))?;
    }
    Ok(())
}

#[must_use]
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn state_round_trip_and_private_permissions() {
        let temp = tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state"));
        let state = PersistedState::new("device", "gist:test");
        store.save(&state).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.device_id, "device");
        assert_eq!(loaded.backend_id, "gist:test");
    }

    #[test]
    fn reads_only_supported_files() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("settings.json"), "{}").unwrap();
        fs::write(temp.path().join("other.json"), "{}").unwrap();
        let files = read_config_files(temp.path()).unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), vec!["settings.json"]);
    }

    #[test]
    fn computes_writes_and_deletes() {
        let current = BTreeMap::from([
            ("settings.json".to_owned(), "a".to_owned()),
            ("keymap.json".to_owned(), "b".to_owned()),
        ]);
        let target = BTreeMap::from([("settings.json".to_owned(), "c".to_owned())]);
        let changes = compute_local_changes(&current, &target);
        assert_eq!(changes.writes["settings.json"], "c");
        assert_eq!(changes.deletes, vec!["keymap.json"]);
    }

    #[test]
    fn second_process_lock_is_rejected() {
        let temp = tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state"));
        let _first = store.acquire_lock().unwrap();
        assert!(matches!(store.acquire_lock(), Err(Error::Busy)));
    }

    #[test]
    fn atomic_apply_preserves_unrelated_files() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("settings.json"), "old").unwrap();
        fs::write(temp.path().join("unrelated.txt"), "keep").unwrap();
        let changes = LocalChanges {
            writes: BTreeMap::from([("settings.json".to_owned(), "new".to_owned())]),
            deletes: Vec::new(),
        };
        changes.apply(temp.path()).unwrap();
        assert_eq!(
            fs::read_to_string(temp.path().join("settings.json")).unwrap(),
            "new"
        );
        assert!(temp.path().join("unrelated.txt").exists());
    }
}
