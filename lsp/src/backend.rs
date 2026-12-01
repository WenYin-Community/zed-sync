use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::config::SyncConfig;
use common::engine::{SyncEngine, SyncReport, SyncStatus};
use common::plan::{Approvals, ConfirmationKind, SyncPlan};
use common::state::StateStore;
use notify::{RecursiveMode, Watcher as _};
use providers::runtime::build_backend;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOptions, CodeActionOrCommand, CodeActionParams,
    CodeActionProviderCapability, CodeActionResponse, Command, DidSaveTextDocumentParams,
    ExecuteCommandOptions, ExecuteCommandParams, InitializeParams, InitializeResult,
    InitializedParams, MessageActionItem, MessageType, SaveOptions, ServerCapabilities,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, Url,
};
use tower_lsp::{Client, LanguageServer, jsonrpc};

use crate::COMMANDS;

#[derive(Clone)]
pub struct Runtime {
    client: Client,
    config_dir: PathBuf,
    state_dir: PathBuf,
    sync_lock: Arc<AsyncMutex<()>>,
    window_running: Arc<AtomicBool>,
    consecutive_failures: Arc<AtomicU32>,
    last_blocking: Arc<Mutex<Option<String>>>,
    last_error: Arc<Mutex<Option<String>>>,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
}

pub struct Backend {
    runtime: Runtime,
}

impl Backend {
    #[must_use]
    pub fn new(client: Client, config_dir: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            runtime: Runtime {
                client,
                config_dir,
                state_dir,
                sync_lock: Arc::new(AsyncMutex::new(())),
                window_running: Arc::new(AtomicBool::new(false)),
                consecutive_failures: Arc::new(AtomicU32::new(0)),
                last_blocking: Arc::new(Mutex::new(None)),
                last_error: Arc::new(Mutex::new(None)),
                shutdown: Arc::new(AtomicBool::new(false)),
                shutdown_notify: Arc::new(Notify::new()),
            },
        }
    }
}

impl Runtime {
    fn settings_path(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    async fn startup(&self) {
        let config = SyncConfig::load_from_zed_settings(&self.settings_path());
        match config {
            Ok(config) => {
                if config.sync.auto {
                    self.synchronize(false).await;
                }
            }
            Err(_) => self.prompt_not_configured().await,
        }
    }

    async fn prompt_not_configured(&self) {
        let actions = vec![
            MessageActionItem {
                title: "Configure".to_owned(),
                properties: Default::default(),
            },
            MessageActionItem {
                title: "Later".to_owned(),
                properties: Default::default(),
            },
        ];
        if let Ok(Some(action)) = self
            .client
            .show_message_request(
                MessageType::INFO,
                "Settings Sync is not configured yet.",
                Some(actions),
            )
            .await
            && action.title == "Configure"
        {
            self.open_config().await;
        }
    }

    async fn synchronize(&self, manual: bool) {
        let _guard = self.sync_lock.lock().await;
        let result = self.run_sync().await;
        match result {
            Ok(report) => {
                self.consecutive_failures.store(0, Ordering::Relaxed);
                self.clear_error();
                self.handle_report(&report, manual).await;
            }
            Err(error) => {
                self.consecutive_failures.fetch_add(1, Ordering::Relaxed);
                if error
                    .downcast_ref::<common::Error>()
                    .is_some_and(common::Error::is_missing_config)
                {
                    self.prompt_not_configured().await;
                    return;
                }
                self.handle_error(&error.to_string(), manual).await;
            }
        }
    }

    async fn run_sync(&self) -> anyhow::Result<SyncReport> {
        let config = SyncConfig::load_from_zed_settings(&self.settings_path())?;
        let backend = build_backend(&config)?;
        let backend_id = config.backend_id()?;
        let policy = config.normalization_policy()?;
        let engine = SyncEngine::new(
            backend,
            &self.config_dir,
            &self.state_dir,
            backend_id,
            policy,
        )
        .with_enabled_files(config.sync.enabled_files());
        Ok(engine.sync(&Approvals::default()).await?)
    }

    async fn handle_report(&self, report: &SyncReport, manual: bool) {
        let blocking = blocking_key(report);
        match blocking {
            Some(message) => {
                let changed = {
                    let mut last = self
                        .last_blocking
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let changed = last.as_deref() != Some(message.as_str());
                    *last = Some(message.clone());
                    changed
                };
                if !manual && !changed {
                    return;
                }
                if manual {
                    let actions = vec![MessageActionItem {
                        title: "Open Configuration".to_owned(),
                        properties: Default::default(),
                    }];
                    if let Ok(Some(action)) = self
                        .client
                        .show_message_request(MessageType::WARNING, message, Some(actions))
                        .await
                        && action.title == "Open Configuration"
                    {
                        self.open_config().await;
                    }
                } else {
                    self.client
                        .show_message(MessageType::WARNING, message)
                        .await;
                }
            }
            None => {
                self.clear_blocking();
                if manual {
                    let message = match &report.status {
                        SyncStatus::UpToDate { revision } => format!(
                            "Settings Sync is up to date: {}",
                            revision.as_deref().unwrap_or("empty remote")
                        ),
                        SyncStatus::Updated {
                            revision,
                            wrote_remote,
                            wrote_local,
                        } => format!(
                            "Settings Sync updated {revision} (remote={wrote_remote}, local={wrote_local})"
                        ),
                        SyncStatus::Conflicts { .. }
                        | SyncStatus::ConfirmationsRequired { .. }
                        | SyncStatus::RemoteMissing { .. } => unreachable!(),
                    };
                    self.client.show_message(MessageType::INFO, message).await;
                }
            }
        }
    }

    async fn handle_error(&self, message: &str, manual: bool) {
        if message.contains("missing /lsp/settings-sync/initialization_options") {
            if manual {
                self.client
                    .show_message(
                        MessageType::INFO,
                        "Settings Sync is not configured yet. Open the configuration window to set up a backend.",
                    )
                    .await;
            }
            return;
        }
        let changed = {
            let mut last = self
                .last_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let changed = last.as_deref() != Some(message);
            *last = Some(message.to_owned());
            changed
        };
        if manual || changed {
            self.client
                .show_message(MessageType::ERROR, format!("Settings Sync: {message}"))
                .await;
        }
    }

    fn clear_error(&self) {
        if let Ok(mut last) = self.last_error.lock() {
            *last = None;
        }
    }

    fn clear_blocking(&self) {
        if let Ok(mut last) = self.last_blocking.lock() {
            *last = None;
        }
    }

    async fn open_config(&self) {
        if self
            .window_running
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_err()
        {
            return;
        }
        match gui::launch_settings_window() {
            Ok(mut child) => {
                let running = Arc::clone(&self.window_running);
                tokio::task::spawn_blocking(move || {
                    let _ = child.wait();
                    running.store(false, std::sync::atomic::Ordering::SeqCst);
                });
            }
            Err(error) => {
                self.window_running
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                self.client
                    .show_message(
                        MessageType::ERROR,
                        format!("cannot open native settings window: {error}"),
                    )
                    .await;
            }
        }
    }

    async fn show_status(&self) {
        match StateStore::new(&self.state_dir).load() {
            Ok(Some(state)) => {
                self.client
                    .show_message(
                        MessageType::INFO,
                        format!(
                            "Settings Sync: device={} base={} remote={} pending_transaction={}",
                            state.device_id,
                            state
                                .base
                                .as_ref()
                                .map_or("<none>", |base| base.revision.as_str()),
                            state.remote_version.as_deref().unwrap_or("<none>"),
                            state.journal.is_some()
                        ),
                    )
                    .await;
            }
            Ok(None) => {
                self.client
                    .show_message(MessageType::INFO, "Settings Sync: not initialized")
                    .await;
            }
            Err(error) => {
                self.client
                    .show_message(
                        MessageType::ERROR,
                        format!("Settings Sync status error: {error}"),
                    )
                    .await;
            }
        }
    }

    async fn start_background_tasks(&self) {
        let runtime = self.clone();
        tokio::spawn(async move {
            runtime.startup().await;
        });
        let runtime = self.clone();
        tokio::spawn(async move {
            if let Err(error) = runtime.watch_loop().await {
                runtime
                    .client
                    .show_message(
                        MessageType::ERROR,
                        format!("Settings Sync watcher failed: {error}"),
                    )
                    .await;
            }
        });
    }

    async fn watch_loop(&self) -> anyhow::Result<()> {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            if let Ok(event) = event {
                let _ = sender.send(event);
            }
        })?;
        watcher.watch(&self.config_dir, RecursiveMode::Recursive)?;

        loop {
            let interval = self.poll_interval();
            tokio::select! {
                event = receiver.recv() => {
                    if event.is_none() {
                        break;
                    }
                    while tokio::time::timeout(Duration::from_secs(2), receiver.recv())
                        .await
                        .is_ok()
                    {}
                    if self.shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    if self.auto_sync_enabled() {
                        self.synchronize(false).await;
                    }
                }
                () = tokio::time::sleep(interval) => {
                    if self.shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    if self.auto_sync_enabled() {
                        self.synchronize(false).await;
                    }
                }
                _ = self.shutdown_notify.notified() => {
                    break;
                }
            }
        }
        Ok(())
    }

    fn load_config(&self) -> anyhow::Result<SyncConfig> {
        Ok(SyncConfig::load_from_zed_settings(&self.settings_path())?)
    }

    fn auto_sync_enabled(&self) -> bool {
        self.load_config().is_ok_and(|config| config.sync.auto)
    }

    fn poll_interval(&self) -> Duration {
        let base = self
            .load_config()
            .map_or(300, |config| config.sync.interval_seconds);
        let failures = self.consecutive_failures.load(Ordering::Relaxed).min(6);
        let seconds = base.saturating_mul(1_u64 << failures).min(3600);
        Duration::from_secs(seconds)
    }

    fn is_settings_uri(&self, uri: &Url) -> bool {
        is_settings_uri_for(uri, &self.settings_path())
    }

    async fn code_actions(&self, params: CodeActionParams) -> Option<CodeActionResponse> {
        if !self.is_settings_uri(&params.text_document.uri) {
            return None;
        }
        let commands = COMMANDS
            .iter()
            .map(|(id, title)| {
                CodeActionOrCommand::CodeAction(CodeAction {
                    title: (*title).to_owned(),
                    kind: Some(CodeActionKind::SOURCE),
                    command: Some(Command {
                        title: (*title).to_owned(),
                        command: (*id).to_owned(),
                        arguments: None,
                    }),
                    ..CodeAction::default()
                })
            })
            .collect();
        Some(commands)
    }

    async fn execute(&self, params: ExecuteCommandParams) -> Option<serde_json::Value> {
        match params.command.as_str() {
            "settings-sync.syncNow" => {
                self.synchronize(true).await;
            }
            "settings-sync.openConfig" => {
                self.open_config().await;
            }
            "settings-sync.showStatus" => {
                self.show_status().await;
            }
            _ => {}
        }
        None
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, _: InitializeParams) -> jsonrpc::Result<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::NONE),
                        save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                            include_text: Some(false),
                        })),
                        ..TextDocumentSyncOptions::default()
                    },
                )),
                code_action_provider: Some(CodeActionProviderCapability::Options(
                    CodeActionOptions {
                        code_action_kinds: Some(vec![CodeActionKind::SOURCE]),
                        resolve_provider: Some(false),
                        ..CodeActionOptions::default()
                    },
                )),
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands: COMMANDS.iter().map(|(id, _)| (*id).to_owned()).collect(),
                    ..ExecuteCommandOptions::default()
                }),
                ..ServerCapabilities::default()
            },
            server_info: Some(tower_lsp::lsp_types::ServerInfo {
                name: "zed-settings-sync".to_owned(),
                version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.runtime.start_background_tasks().await;
    }

    async fn shutdown(&self) -> jsonrpc::Result<()> {
        self.runtime.shutdown.store(true, Ordering::SeqCst);
        self.runtime.shutdown_notify.notify_waiters();
        Ok(())
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        if self.runtime.is_settings_uri(&params.text_document.uri)
            && self.runtime.auto_sync_enabled()
        {
            self.runtime.synchronize(false).await;
        }
    }

    async fn code_action(
        &self,
        params: CodeActionParams,
    ) -> jsonrpc::Result<Option<CodeActionResponse>> {
        Ok(self.runtime.code_actions(params).await)
    }

    async fn execute_command(
        &self,
        params: ExecuteCommandParams,
    ) -> jsonrpc::Result<Option<serde_json::Value>> {
        Ok(self.runtime.execute(params).await)
    }
}

fn is_settings_uri_for(uri: &Url, settings_path: &std::path::Path) -> bool {
    uri.to_file_path()
        .ok()
        .is_some_and(|path| path == settings_path)
}

fn blocking_key(report: &SyncReport) -> Option<String> {
    match &report.status {
        SyncStatus::Conflicts { plan } => Some(plan_summary("Settings Sync conflict", plan, false)),
        SyncStatus::ConfirmationsRequired { plan } => {
            Some(plan_summary("Settings Sync needs confirmation", plan, true))
        }
        SyncStatus::RemoteMissing { expected_revision } => Some(format!(
            "Settings Sync remote snapshot is missing; expected {expected_revision}. Open the configuration to recover."
        )),
        SyncStatus::UpToDate { .. } | SyncStatus::Updated { .. } => None,
    }
}

fn plan_summary(prefix: &str, plan: &SyncPlan, confirmations: bool) -> String {
    let mut message = format!("{prefix}. No files changed.");
    if !plan.conflicts.is_empty() {
        message.push_str(" Conflicts:");
        for conflict in &plan.conflicts {
            message.push_str(&format!(
                " {} ({:?});",
                conflict.item.display_name(),
                conflict.kind
            ));
        }
    }
    if confirmations {
        for confirmation in &plan.pending_confirmations {
            match &confirmation.kind {
                ConfirmationKind::ApplyLocalDeletion => {
                    message.push_str(&format!(
                        " approve local deletion {};",
                        confirmation.item.display_name()
                    ));
                }
                ConfirmationKind::ApplyRemoteDeletion => {
                    message.push_str(&format!(
                        " approve remote deletion {};",
                        confirmation.item.display_name()
                    ));
                }
                ConfirmationKind::InstallRemoteExtensions(ids) => {
                    message.push_str(&format!(" approve extensions {};", ids.join(",")));
                }
            }
        }
    }
    message.push_str(" Use Settings Sync: Open Configuration.");
    message
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use common::model::SETTINGS_FILE;
    use common::plan::{Confirmation, Conflict, ConflictKind, ItemDecision, LogicalItem};

    use super::*;

    #[test]
    fn blocking_summary_mentions_conflicts() {
        let plan = SyncPlan {
            decisions: vec![ItemDecision {
                item: LogicalItem::File(SETTINGS_FILE.to_owned()),
                action: common::plan::MergeAction::Conflict,
            }],
            conflicts: vec![Conflict {
                item: LogicalItem::File(SETTINGS_FILE.to_owned()),
                kind: ConflictKind::Diverged,
            }],
            confirmations: Vec::new(),
            pending_confirmations: vec![Confirmation {
                item: LogicalItem::Extensions,
                kind: ConfirmationKind::InstallRemoteExtensions(vec!["vue".to_owned()]),
            }],
            merged: None,
        };
        let report = SyncReport {
            status: SyncStatus::Conflicts { plan },
            plan: None,
            recovered_from_journal: false,
        };
        let summary = blocking_key(&report).unwrap();
        assert!(summary.contains("settings.json"));
        assert!(summary.contains("Open Configuration"));
    }

    #[test]
    fn settings_uri_matching_is_exact() {
        let settings_path = std::path::Path::new("/tmp/zed/settings.json");
        assert!(is_settings_uri_for(
            &Url::parse("file:///tmp/zed/settings.json").unwrap(),
            settings_path
        ));
        assert!(!is_settings_uri_for(
            &Url::parse("file:///tmp/zed/keymap.json").unwrap(),
            settings_path
        ));
    }
}
