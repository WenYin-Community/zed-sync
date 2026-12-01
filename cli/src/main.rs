use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use common::backend::SyncBackend;
use common::config::{BackendConfig, SyncConfig, default_state_dir, zed_config_dir};
use common::engine::{SyncEngine, SyncReport, SyncStatus};
use common::plan::Approvals;
use common::state::StateStore;
use providers::gist::GistBackend;
use providers::webdav::{WebDavAuth, WebDavBackend};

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
    },
    /// Create a secret Gist for a new backend.
    CreateGist {
        /// Gist description.
        #[arg(long, default_value = "Zed Settings Sync snapshot")]
        description: String,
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
    let config = SyncConfig::load_from_zed_settings(&config_dir.join("settings.json"))
        .map_err(|error| error.to_string())?;

    match cli.command {
        Command::Status => {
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
            let backend = build_backend(&config)?;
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
        } => {
            let backend = build_backend(&config)?;
            let backend_id = config.backend_id().map_err(|error| error.to_string())?;
            let policy = config
                .normalization_policy()
                .map_err(|error| error.to_string())?;
            let engine = SyncEngine::new(backend, &config_dir, &state_dir, backend_id, policy);
            let approvals = Approvals {
                local_deletions: approve_local_delete.into_iter().collect(),
                remote_deletions: approve_remote_delete.into_iter().collect(),
                remote_extensions: approve_extensions.into_iter().collect(),
            };
            let report = engine
                .sync(&approvals)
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
        Command::CreateGist { description } => {
            let token = secret_from_env("ZED_SETTINGS_SYNC_TOKEN")?;
            let id = GistBackend::create_secret_gist(token, description)
                .await
                .map_err(|error| error.to_string())?;
            println!("{id}");
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn build_backend(config: &SyncConfig) -> Result<Arc<dyn SyncBackend>, String> {
    match &config.backend {
        BackendConfig::Gist { gist_id } => {
            let token = secret_from_env("ZED_SETTINGS_SYNC_TOKEN")?;
            let backend = GistBackend::new(gist_id, token).map_err(|error| error.to_string())?;
            Ok(Arc::new(backend))
        }
        BackendConfig::Webdav { url, username } => {
            let auth = if let Some(username) = username {
                WebDavAuth::Basic {
                    username: username.clone(),
                    password: secret_from_env("ZED_SETTINGS_SYNC_PASSWORD")?,
                }
            } else {
                WebDavAuth::Bearer {
                    token: secret_from_env("ZED_SETTINGS_SYNC_TOKEN")?,
                }
            };
            let backend = WebDavBackend::new(url, auth).map_err(|error| error.to_string())?;
            Ok(Arc::new(backend))
        }
    }
}

fn secret_from_env(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| {
        format!("missing credential: set {name}; credentials are never read from Zed settings")
    })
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
