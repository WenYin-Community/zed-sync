use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use common::config::{BackendConfig, SyncConfig, default_state_dir, zed_config_dir};
use common::engine::{SyncEngine, SyncReport, SyncStatus};
use common::plan::Approvals;
use common::state::{LocalChanges, StateStore, read_config_files};
use providers::gist::GistBackend;
use providers::runtime::{build_backend, resolve_secret};

#[derive(Debug, Parser)]
#[command(
    name = "zed-settings-sync",
    about = "Diagnostics and automation client for Zed Settings Sync"
)]
struct Cli {
    /// Override the Zed configuration directory.
    #[arg(long)]
    config_dir: Option<PathBuf>,

    /// Override the private synchronization state directory.
    #[arg(long)]
    state_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Open the native Tauri settings window.
    Ui,
    /// Show local synchronization state.
    Status,
    /// Check backend connectivity and permissions.
    Check,
    /// Synchronize local and remote settings.
    Sync {
        /// Approve propagation of a local optional-file deletion.
        #[arg(long = "approve-local-delete")]
        approve_local_delete: Vec<String>,
        /// Approve application of a remote optional-file deletion.
        #[arg(long = "approve-remote-delete")]
        approve_remote_delete: Vec<String>,
        /// Approve installation of a newly added remote extension.
        #[arg(long = "approve-extension")]
        approve_extensions: Vec<String>,
        /// Resolve a divergent item by keeping the local version.
        #[arg(long = "keep-local")]
        keep_local: Vec<String>,
        /// Resolve a divergent item by using the remote version.
        #[arg(long = "keep-remote")]
        keep_remote: Vec<String>,
    },
    /// Create a secret Gist for a new backend.
    CreateGist {
        /// Gist description.
        #[arg(long, default_value = "Zed Settings Sync snapshot")]
        description: String,
    },
    /// List local transaction backups.
    Backups,
    /// Restore a local transaction backup.
    Restore {
        /// Backup ID shown by the `backups` command.
        #[arg(long)]
        id: String,
        /// Restore only these logical files (default: all files in the backup).
        #[arg(long = "file")]
        files: Vec<String>,
    },
    /// Import files from the legacy per-file Gist layout.
    ImportLegacyGist {
        /// Gist ID containing the legacy files.
        #[arg(long)]
        gist_id: String,
        /// Overwrite files that already exist locally.
        #[arg(long)]
        overwrite: bool,
        /// Also import settings.json. This can replace the local sync configuration.
        #[arg(long)]
        include_settings: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "The CLI dispatcher keeps command-side effects explicit"
)]
async fn run(cli: Cli) -> Result<ExitCode, String> {
    let config_dir = cli
        .config_dir
        .map_or_else(zed_config_dir, Ok)
        .map_err(|error| error.to_string())?;
    let state_dir = cli
        .state_dir
        .map_or_else(default_state_dir, Ok)
        .map_err(|error| error.to_string())?;

    match cli.command {
        Command::Ui => {
            let mut child =
                gui::launch_settings_window_with_directories(Some(&config_dir), Some(&state_dir))
                    .map_err(|error| error.to_string())?;
            println!("Opened native settings window.");
            let status = tokio::task::spawn_blocking(move || child.wait())
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            if status.success() {
                Ok(ExitCode::SUCCESS)
            } else {
                Err(format!("settings window exited with {status}"))
            }
        }
        Command::Status => {
            let config = SyncConfig::load_from_zed_settings(&config_dir.join("settings.json"))
                .map_err(|error| error.to_string())?;
            let store = StateStore::new(&state_dir);
            match store.load().map_err(|error| error.to_string())? {
                Some(state) => {
                    println!("backend: {}", state.backend_id);
                    println!("device_id: {}", state.device_id);
                    println!(
                        "base_revision: {}",
                        state
                            .base
                            .as_ref()
                            .map_or("<none>", |base| base.revision.as_str())
                    );
                    println!(
                        "remote_version: {}",
                        state.remote_version.as_deref().unwrap_or("<none>")
                    );
                    println!(
                        "last_sync_at: {}",
                        state.last_sync_at.as_deref().unwrap_or("<never>")
                    );
                    println!(
                        "pending_transaction: {}",
                        if state.journal.is_some() { "yes" } else { "no" }
                    );
                }
                None => {
                    println!(
                        "backend: {}",
                        config.backend_id().map_err(|e| e.to_string())?
                    );
                    println!("state: not initialized");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Check => {
            let config = SyncConfig::load_from_zed_settings(&config_dir.join("settings.json"))
                .map_err(|error| error.to_string())?;
            let backend = build_backend(&config).map_err(|error| error.to_string())?;
            let capabilities = backend.check().await.map_err(|error| error.to_string())?;
            println!(
                "backend: ok (conditional_write={}, remote_history={})",
                capabilities.conditional_write, capabilities.remote_history
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Sync {
            approve_local_delete,
            approve_remote_delete,
            approve_extensions,
            keep_local,
            keep_remote,
        } => {
            let config = SyncConfig::load_from_zed_settings(&config_dir.join("settings.json"))
                .map_err(|error| error.to_string())?;
            let backend = build_backend(&config).map_err(|error| error.to_string())?;
            let backend_id = config.backend_id().map_err(|error| error.to_string())?;
            let policy = config
                .normalization_policy()
                .map_err(|error| error.to_string())?;
            let engine = SyncEngine::new(backend, &config_dir, &state_dir, backend_id, policy)
                .with_enabled_files(config.sync.enabled_files());
            let approvals = Approvals {
                local_deletions: approve_local_delete.into_iter().collect(),
                remote_deletions: approve_remote_delete.into_iter().collect(),
                remote_extensions: approve_extensions.into_iter().collect(),
            };
            let resolutions = common::plan::Resolutions {
                local: keep_local.into_iter().collect(),
                remote: keep_remote.into_iter().collect(),
            };
            let report = engine
                .sync_with_resolutions(&approvals, &resolutions)
                .await
                .map_err(|error| error.to_string())?;
            print_report(&report);
            Ok(match report.status {
                SyncStatus::Conflicts { .. } | SyncStatus::ConfirmationsRequired { .. } => {
                    ExitCode::from(2)
                }
                SyncStatus::RemoteMissing { .. } => ExitCode::from(3),
                SyncStatus::UpToDate { .. } | SyncStatus::Updated { .. } => ExitCode::SUCCESS,
            })
        }
        Command::Backups => {
            let store = StateStore::new(&state_dir);
            let backups = store.list_backups().map_err(|error| error.to_string())?;
            if backups.is_empty() {
                println!("no backups");
            }
            for backup in backups {
                println!("{}: {}", backup.id, backup.files.join(", "));
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Restore { id, files } => {
            let store = StateStore::new(&state_dir);
            let restored = store
                .restore_backup(&config_dir, &id, &files)
                .map_err(|error| error.to_string())?;
            println!("restored: {}", restored.join(", "));
            println!("run sync to reconcile the restored files with the remote snapshot");
            Ok(ExitCode::SUCCESS)
        }
        Command::CreateGist { description } => {
            let token = gist_token(&config_dir)?;
            let id = GistBackend::create_secret_gist(token, description)
                .await
                .map_err(|error| error.to_string())?;
            println!("{id}");
            Ok(ExitCode::SUCCESS)
        }
        Command::ImportLegacyGist {
            gist_id,
            overwrite,
            include_settings,
        } => {
            let store = StateStore::new(&state_dir);
            if store
                .load()
                .map_err(|error| error.to_string())?
                .is_some_and(|state| state.journal.is_some())
            {
                return Err(
                    "an unfinished synchronization transaction exists; run sync first".to_owned(),
                );
            }
            let token = gist_token(&config_dir)?;
            let backend = GistBackend::new(&gist_id, token).map_err(|error| error.to_string())?;
            let mut remote = backend
                .fetch_legacy_files()
                .await
                .map_err(|error| error.to_string())?;
            if !include_settings {
                remote.remove(common::SETTINGS_FILE);
                if !remote.is_empty() {
                    println!(
                        "settings.json was skipped; pass --include-settings to import it explicitly"
                    );
                }
            }
            if remote.is_empty() {
                return Err("legacy Gist contains no importable settings files".to_owned());
            }

            let current = read_config_files(&config_dir).map_err(|error| error.to_string())?;
            let mut writes = BTreeMap::new();
            for (name, content) in remote {
                if current.contains_key(&name) && !overwrite {
                    println!("skip {name}: local file exists (use --overwrite)");
                    continue;
                }
                writes.insert(name, content);
            }
            if writes.is_empty() {
                println!("no files imported");
                return Ok(ExitCode::SUCCESS);
            }
            let backup: BTreeMap<String, String> = current
                .iter()
                .filter(|(name, _)| writes.contains_key(*name))
                .map(|(name, content)| (name.clone(), content.clone()))
                .collect();
            if let Some(path) = store
                .backup_files(&config_dir, &backup)
                .map_err(|error| error.to_string())?
            {
                println!("backup: {path}");
            }
            LocalChanges {
                writes,
                deletes: Vec::new(),
            }
            .apply(&config_dir)
            .map_err(|error| error.to_string())?;
            println!("legacy import complete; run sync to create the new snapshot");
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn gist_token(config_dir: &std::path::Path) -> Result<String, String> {
    if let Ok(token) = std::env::var("ZED_SETTINGS_SYNC_TOKEN")
        && !token.is_empty()
    {
        return Ok(token);
    }
    let config = SyncConfig::load_from_zed_settings(&config_dir.join("settings.json"))
        .map_err(|error| error.to_string())?;
    if !matches!(config.backend, BackendConfig::Gist { .. }) {
        return Err(
            "the configured backend is not Gist; set ZED_SETTINGS_SYNC_TOKEN for legacy import"
                .to_owned(),
        );
    }
    resolve_secret(&config).map_err(|error| error.to_string())
}

fn print_report(report: &SyncReport) {
    if report.recovered_from_journal {
        println!("recovered: unfinished transaction was completed");
    }
    match &report.status {
        SyncStatus::UpToDate { revision } => {
            println!(
                "up-to-date: {}",
                revision.as_deref().unwrap_or("<empty remote>")
            );
        }
        SyncStatus::Updated {
            revision,
            wrote_remote,
            wrote_local,
        } => {
            println!("updated: revision={revision} remote={wrote_remote} local={wrote_local}");
        }
        SyncStatus::Conflicts { plan } => {
            println!("conflict: no files were changed");
            for conflict in &plan.conflicts {
                println!("  {}: {:?}", conflict.item.display_name(), conflict.kind);
            }
        }
        SyncStatus::ConfirmationsRequired { plan } => {
            println!("confirmation required: no files were changed");
            for confirmation in &plan.pending_confirmations {
                println!(
                    "  {}: {:?}",
                    confirmation.item.display_name(),
                    confirmation.kind
                );
            }
        }
        SyncStatus::RemoteMissing { expected_revision } => {
            println!(
                "remote snapshot is missing; expected revision {expected_revision}. Refusing to replace it automatically."
            );
        }
    }
}
