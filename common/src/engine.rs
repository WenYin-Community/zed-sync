use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use uuid::Uuid;

use crate::backend::{BackendError, RemoteSnapshot, SyncBackend};
use crate::error::{Error, Result};
use crate::model::Snapshot;
use crate::normalize::{NormalizationPolicy, materialize_local_files, normalize_local_files};
use crate::plan::{Approvals, SyncPlan, plan_sync};
use crate::state::{
    LocalChanges, PersistedState, StateStore, TransactionJournal, compute_local_changes,
    now_rfc3339, read_config_files,
};

#[derive(Clone, Debug)]
pub enum SyncStatus {
    UpToDate {
        revision: Option<String>,
    },
    Updated {
        revision: String,
        wrote_remote: bool,
        wrote_local: bool,
    },
    Conflicts {
        plan: SyncPlan,
    },
    ConfirmationsRequired {
        plan: SyncPlan,
    },
    RemoteMissing {
        expected_revision: String,
    },
}

#[derive(Clone, Debug)]
pub struct SyncReport {
    pub status: SyncStatus,
    pub plan: Option<SyncPlan>,
    pub recovered_from_journal: bool,
}

pub struct SyncEngine {
    backend: Arc<dyn SyncBackend>,
    config_dir: PathBuf,
    state_store: StateStore,
    backend_id: String,
    policy: NormalizationPolicy,
}

impl SyncEngine {
    #[must_use]
    pub fn new(
        backend: Arc<dyn SyncBackend>,
        config_dir: impl Into<PathBuf>,
        state_dir: impl Into<PathBuf>,
        backend_id: impl Into<String>,
        policy: NormalizationPolicy,
    ) -> Self {
        Self {
            backend,
            config_dir: config_dir.into(),
            state_store: StateStore::new(state_dir),
            backend_id: backend_id.into(),
            policy,
        }
    }

    #[must_use]
    pub fn state_store(&self) -> &StateStore {
        &self.state_store
    }

    /// Performs a complete sync transaction.
    ///
    /// # Errors
    ///
    /// Returns an error for local I/O, invalid configuration, backend
    /// failures, or a blocked recovery. Conflicts and confirmation requests
    /// are represented as successful reports with no writes applied.
    pub async fn sync(&self, approvals: &Approvals) -> Result<SyncReport> {
        let mut state = self.load_state()?;
        let mut recovered_from_journal = false;

        if state.journal.is_some() {
            match self.recover_journal(&mut state).await? {
                RecoveryOutcome::Recovered | RecoveryOutcome::SafeToRetry => {
                    recovered_from_journal = true;
                }
                RecoveryOutcome::Blocked(message) => {
                    return Err(Error::RecoveryBlocked(message));
                }
                RecoveryOutcome::Nothing => {}
            }
        }

        let remote = self.backend.read().await?;
        if state.base.is_some() && remote.is_none() {
            let revision = state
                .base
                .as_ref()
                .map(|base| base.revision.clone())
                .unwrap_or_default();
            return Ok(SyncReport {
                status: SyncStatus::RemoteMissing {
                    expected_revision: revision,
                },
                plan: None,
                recovered_from_journal,
            });
        }

        let base = state
            .base
            .as_ref()
            .map(Snapshot::to_payload)
            .unwrap_or_default();
        let remote_payload = remote
            .as_ref()
            .map(|remote| remote.snapshot.to_payload())
            .unwrap_or_default();
        let current = read_config_files(&self.config_dir)?;
        let local = normalize_local_files(&current, &self.policy)?;
        let plan = plan_sync(&base, &local, &remote_payload, approvals);

        if !plan.conflicts.is_empty() {
            return Ok(SyncReport {
                status: SyncStatus::Conflicts { plan: plan.clone() },
                plan: Some(plan),
                recovered_from_journal,
            });
        }
        if !plan.pending_confirmations.is_empty() {
            return Ok(SyncReport {
                status: SyncStatus::ConfirmationsRequired { plan: plan.clone() },
                plan: Some(plan),
                recovered_from_journal,
            });
        }

        let Some(merged) = plan.merged.clone() else {
            return Err(Error::InvalidState(
                "plan produced no conflicts but no merged payload".to_owned(),
            ));
        };

        let remote_write_required = match (&remote, state.base.is_none()) {
            (Some(remote), _) => remote.snapshot.to_payload() != merged,
            (None, _) => !merged.is_empty(),
        };

        if remote.is_none() && merged.is_empty() {
            self.state_store.save(&state)?;
            return Ok(SyncReport {
                status: SyncStatus::UpToDate { revision: None },
                plan: Some(plan),
                recovered_from_journal,
            });
        }

        let target_snapshot = if remote_write_required {
            Snapshot::from_payload(
                state.device_id.clone(),
                remote
                    .as_ref()
                    .map(|remote| remote.snapshot.revision.clone()),
                &merged,
            )?
        } else {
            remote
                .as_ref()
                .map(|remote| remote.snapshot.clone())
                .ok_or_else(|| {
                    Error::InvalidState("missing remote snapshot for existing base".to_owned())
                })?
        };

        let changes = if merged == local {
            LocalChanges::default()
        } else {
            let target_files =
                materialize_local_files(&target_snapshot.to_payload(), &current, &self.policy)?;
            compute_local_changes(&current, &target_files)
        };

        if !remote_write_required && changes.is_empty() {
            state.base = Some(target_snapshot.clone());
            state.remote_version = remote.as_ref().map(|remote| remote.version.0.clone());
            state.journal = None;
            self.state_store.save(&state)?;
            return Ok(SyncReport {
                status: SyncStatus::UpToDate {
                    revision: Some(target_snapshot.revision),
                },
                plan: Some(plan),
                recovered_from_journal,
            });
        }

        let backup_dir = self.backup_changed_files(&current, &changes)?;
        let journal = TransactionJournal {
            target: target_snapshot.clone(),
            expected_remote_version: remote.as_ref().map(|remote| remote.version.0.clone()),
            write_files: changes.writes.keys().cloned().collect(),
            delete_files: changes.deletes.clone(),
            backup_dir,
            created_at: now_rfc3339(),
        };
        state.journal = Some(journal);
        self.state_store.save(&state)?;

        let (final_snapshot, final_version, wrote_remote) = if remote_write_required {
            match self
                .backend
                .write(
                    remote.as_ref().map(|remote| &remote.version),
                    &target_snapshot,
                )
                .await
            {
                Ok(written) => {
                    verify_written_snapshot(&target_snapshot, &written)?;
                    (written.snapshot, written.version, true)
                }
                Err(error @ BackendError::Conflict(_)) => {
                    state.journal = None;
                    self.state_store.save(&state)?;
                    return Err(Error::Backend(error));
                }
                Err(error) => return Err(Error::Backend(error)),
            }
        } else {
            let remote = remote.as_ref().ok_or_else(|| {
                Error::InvalidState("remote disappeared during local-only update".to_owned())
            })?;
            (target_snapshot.clone(), remote.version.clone(), false)
        };

        changes.apply(&self.config_dir)?;

        state.base = Some(final_snapshot.clone());
        state.remote_version = Some(final_version.0);
        state.journal = None;
        self.state_store.save(&state)?;

        Ok(SyncReport {
            status: SyncStatus::Updated {
                revision: final_snapshot.revision,
                wrote_remote,
                wrote_local: !changes.is_empty(),
            },
            plan: Some(plan),
            recovered_from_journal,
        })
    }

    fn load_state(&self) -> Result<PersistedState> {
        match self.state_store.load()? {
            Some(state) => {
                if state.backend_id != self.backend_id {
                    return Err(Error::InvalidState(format!(
                        "state belongs to backend {}, not {}",
                        state.backend_id, self.backend_id
                    )));
                }
                Ok(state)
            }
            None => Ok(PersistedState::new(
                Uuid::new_v4().to_string(),
                self.backend_id.clone(),
            )),
        }
    }

    fn backup_changed_files(
        &self,
        current: &BTreeMap<String, String>,
        changes: &LocalChanges,
    ) -> Result<Option<String>> {
        let names = changes.changed_file_names();
        let files: BTreeMap<String, String> = current
            .iter()
            .filter(|(name, _)| names.contains(name))
            .map(|(name, content)| (name.clone(), content.clone()))
            .collect();
        self.state_store.backup_files(&self.config_dir, &files)
    }

    async fn recover_journal(&self, state: &mut PersistedState) -> Result<RecoveryOutcome> {
        let Some(journal) = state.journal.clone() else {
            return Ok(RecoveryOutcome::Nothing);
        };
        let remote = self.backend.read().await?;
        let remote_version = remote.as_ref().map(|remote| remote.version.0.as_str());

        if let Some(remote) = &remote
            && remote.snapshot.revision == journal.target.revision
        {
            let current = read_config_files(&self.config_dir)?;
            let target_files =
                materialize_local_files(&journal.target.to_payload(), &current, &self.policy)?;
            let changes = compute_local_changes(&current, &target_files);
            changes.apply(&self.config_dir)?;
            state.base = Some(remote.snapshot.clone());
            state.remote_version = Some(remote.version.0.clone());
            state.journal = None;
            self.state_store.save(state)?;
            return Ok(RecoveryOutcome::Recovered);
        }

        if remote_version == journal.expected_remote_version.as_deref() {
            state.journal = None;
            self.state_store.save(state)?;
            return Ok(RecoveryOutcome::SafeToRetry);
        }

        Ok(RecoveryOutcome::Blocked(format!(
            "remote changed during an unfinished transaction: expected target {} or base {:?}, found {:?}",
            journal.target.revision, journal.expected_remote_version, remote_version
        )))
    }

    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum RecoveryOutcome {
    Nothing,
    Recovered,
    SafeToRetry,
    Blocked(String),
}

fn verify_written_snapshot(expected: &Snapshot, written: &RemoteSnapshot) -> Result<()> {
    if written.snapshot.revision != expected.revision {
        return Err(Error::InvalidState(format!(
            "backend changed revision from {} to {}",
            expected.revision, written.snapshot.revision
        )));
    }
    if written.snapshot.to_payload() != expected.to_payload() {
        return Err(Error::InvalidState(
            "backend persisted a different payload than requested".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::fs;

    use tempfile::tempdir;

    use super::*;
    use crate::backend::{BackendCapabilities, MemoryBackend, RemoteVersion};
    use crate::model::SETTINGS_FILE;
    use crate::plan::ConfirmationKind;

    struct Fixture {
        _temp: tempfile::TempDir,
        config_dir: PathBuf,
        state_dir: PathBuf,
        backend: Arc<MemoryBackend>,
        engine: SyncEngine,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempdir().unwrap();
            let config_dir = temp.path().join("zed");
            let state_dir = temp.path().join("state");
            fs::create_dir_all(&config_dir).unwrap();
            let backend = Arc::new(MemoryBackend::new(BackendCapabilities {
                conditional_write: true,
                remote_history: false,
            }));
            let engine = SyncEngine::new(
                backend.clone(),
                &config_dir,
                &state_dir,
                "memory:test",
                NormalizationPolicy::default(),
            );
            Self {
                _temp: temp,
                config_dir,
                state_dir,
                backend,
                engine,
            }
        }

        fn write_local(&self, name: &str, content: &str) {
            fs::write(self.config_dir.join(name), content).unwrap();
        }

        fn read_local(&self, name: &str) -> String {
            fs::read_to_string(self.config_dir.join(name)).unwrap()
        }
    }

    fn settings(theme: &str) -> String {
        format!(
            "{{\n  // user comment\n  \"theme\": \"{theme}\",\n  \"lsp\": {{\n    \"settings-sync\": {{\n      \"initialization_options\": {{\n        \"github_token\": \"secret\"\n      }}\n    }}\n  }},\n  \"auto_install_extensions\": {{\"csharp\": true}}\n}}\n"
        )
    }

    #[tokio::test]
    async fn initial_push_then_noop() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));

        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(
            report.status,
            SyncStatus::Updated {
                wrote_remote: true,
                wrote_local: false,
                ..
            }
        ));
        let remote = fixture.backend.snapshot().unwrap().unwrap();
        assert!(
            !remote.snapshot.files[SETTINGS_FILE]
                .content
                .contains("secret")
        );
        assert!(remote.snapshot.extensions["csharp"]);
        assert_eq!(fixture.backend.write_calls(), 1);

        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(report.status, SyncStatus::UpToDate { .. }));
        assert_eq!(fixture.backend.write_calls(), 1);
    }

    #[tokio::test]
    async fn pulls_remote_change_and_restores_local_secret() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));
        fixture.engine.sync(&Approvals::default()).await.unwrap();

        let mut remote = fixture.backend.snapshot().unwrap().unwrap();
        let mut payload = remote.snapshot.to_payload();
        payload.files.insert(
            SETTINGS_FILE.to_owned(),
            "{\n  \"theme\": \"B\"\n}\n".to_owned(),
        );
        remote.snapshot = Snapshot::from_payload(
            "other-device",
            Some(remote.snapshot.revision.clone()),
            &payload,
        )
        .unwrap();
        fixture
            .backend
            .write(Some(&RemoteVersion(remote.version.0)), &remote.snapshot)
            .await
            .unwrap();

        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(
            report.status,
            SyncStatus::Updated {
                wrote_remote: false,
                wrote_local: true,
                ..
            }
        ));
        let local = fixture.read_local(SETTINGS_FILE);
        assert!(local.contains("\"theme\": \"B\""));
        assert!(local.contains("\"github_token\": \"secret\""));
    }

    #[tokio::test]
    async fn divergent_settings_are_not_written() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));
        fixture.engine.sync(&Approvals::default()).await.unwrap();
        let write_calls = fixture.backend.write_calls();

        fixture.write_local(SETTINGS_FILE, &settings("LOCAL"));
        let mut remote = fixture.backend.snapshot().unwrap().unwrap();
        let mut payload = remote.snapshot.to_payload();
        payload.files.insert(
            SETTINGS_FILE.to_owned(),
            "{\n  \"theme\": \"REMOTE\"\n}\n".to_owned(),
        );
        remote.snapshot = Snapshot::from_payload(
            "other-device",
            Some(remote.snapshot.revision.clone()),
            &payload,
        )
        .unwrap();
        fixture
            .backend
            .write(Some(&RemoteVersion(remote.version.0)), &remote.snapshot)
            .await
            .unwrap();

        let before = fixture.read_local(SETTINGS_FILE);
        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(report.status, SyncStatus::Conflicts { .. }));
        assert_eq!(fixture.read_local(SETTINGS_FILE), before);
        assert_eq!(fixture.backend.write_calls(), write_calls + 1);
    }

    #[tokio::test]
    async fn new_remote_extension_requires_confirmation() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));
        fixture.engine.sync(&Approvals::default()).await.unwrap();

        let remote = fixture.backend.snapshot().unwrap().unwrap();
        let mut payload = remote.snapshot.to_payload();
        payload.extensions.insert("vue".to_owned(), true);
        let updated = Snapshot::from_payload(
            "other-device",
            Some(remote.snapshot.revision.clone()),
            &payload,
        )
        .unwrap();
        fixture
            .backend
            .write(Some(&RemoteVersion(remote.version.0)), &updated)
            .await
            .unwrap();

        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        let SyncStatus::ConfirmationsRequired { plan } = report.status else {
            panic!("expected confirmation request");
        };
        assert!(matches!(
            plan.pending_confirmations[0].kind,
            ConfirmationKind::InstallRemoteExtensions(_)
        ));

        let approvals = Approvals {
            remote_extensions: ["vue".to_owned()].into(),
            ..Approvals::default()
        };
        fixture.engine.sync(&approvals).await.unwrap();
        assert!(fixture.read_local(SETTINGS_FILE).contains("\"vue\""));
    }

    #[tokio::test]
    async fn local_settings_deletion_is_blocked() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));
        fixture.engine.sync(&Approvals::default()).await.unwrap();
        fs::remove_file(fixture.config_dir.join(SETTINGS_FILE)).unwrap();

        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(report.status, SyncStatus::Conflicts { .. }));
        assert!(!fixture.config_dir.join(SETTINGS_FILE).exists());
    }

    #[tokio::test]
    async fn remote_missing_after_base_is_reported() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));
        fixture.engine.sync(&Approvals::default()).await.unwrap();

        let backend = Arc::new(MemoryBackend::new(BackendCapabilities::default()));
        let engine = SyncEngine::new(
            backend,
            &fixture.config_dir,
            &fixture.state_dir,
            "memory:test",
            NormalizationPolicy::default(),
        );
        let report = engine.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(report.status, SyncStatus::RemoteMissing { .. }));
    }

    #[tokio::test]
    async fn recovers_unfinished_local_apply() {
        let fixture = Fixture::new();
        fixture.write_local(SETTINGS_FILE, &settings("A"));
        fixture.engine.sync(&Approvals::default()).await.unwrap();

        let mut remote = fixture.backend.snapshot().unwrap().unwrap();
        let mut payload = remote.snapshot.to_payload();
        payload.files.insert(
            SETTINGS_FILE.to_owned(),
            "{\n  \"theme\": \"TARGET\"\n}\n".to_owned(),
        );
        let target = Snapshot::from_payload(
            "other-device",
            Some(remote.snapshot.revision.clone()),
            &payload,
        )
        .unwrap();
        remote.snapshot = target.clone();
        remote.version = RemoteVersion(target.revision.clone());
        fixture
            .backend
            .write(
                Some(&RemoteVersion(
                    fixture.backend.snapshot().unwrap().unwrap().version.0,
                )),
                &target,
            )
            .await
            .unwrap();

        let mut state = fixture.engine.state_store().load().unwrap().unwrap();
        state.journal = Some(TransactionJournal {
            target: target.clone(),
            expected_remote_version: Some("previous".to_owned()),
            write_files: vec![SETTINGS_FILE.to_owned()],
            delete_files: Vec::new(),
            backup_dir: None,
            created_at: now_rfc3339(),
        });
        fixture.engine.state_store().save(&state).unwrap();

        let report = fixture.engine.sync(&Approvals::default()).await.unwrap();
        assert!(report.recovered_from_journal);
        assert!(
            fixture
                .read_local(SETTINGS_FILE)
                .contains("\"theme\": \"TARGET\"")
        );
        assert!(
            fixture
                .read_local(SETTINGS_FILE)
                .contains("\"github_token\": \"secret\"")
        );
    }
}
