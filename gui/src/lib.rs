use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_SECURITY_POLICY, HOST, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::config::{
    BackendConfig, SyncConfig, SyncToggles, default_state_dir, zed_config_dir, zed_data_dir,
};
use common::credentials::save_credential;
use common::engine::{SyncEngine, SyncReport, SyncStatus};
use common::extensions::{
    read_desired_extensions, read_installed_extensions, write_desired_extensions,
};
use common::normalize::NormalizationPolicy;
use common::plan::{Approvals, ConfirmationKind, LogicalItem, MergeAction, Resolutions, SyncPlan};
use common::state::StateStore;
use providers::gist::GistBackend;
use providers::runtime::{build_backend, ensure_webdav_collection, resolve_secret};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use uuid::Uuid;

const INDEX_HTML: &str = include_str!("../static/index.html");
const APP_JS: &str = include_str!("../static/app.js");
const STYLE_CSS: &str = include_str!("../static/style.css");
const LOCALE_EN: &str = include_str!("../static/i18n/en.json");
const LOCALE_ZH_CN: &str = include_str!("../static/i18n/zh-CN.json");
const LOCALE_ZH_TW: &str = include_str!("../static/i18n/zh-TW.json");
const LOCALE_JA: &str = include_str!("../static/i18n/ja.json");
const LOCALE_KO: &str = include_str!("../static/i18n/ko.json");
const SESSION_HEADER: &str = "x-session-token";
pub const SETTINGS_WINDOW_BINARY: &str = "zed-settings-sync-window";
const WINDOW_BINARY_ENV: &str = "ZED_SETTINGS_SYNC_WINDOW_BIN";

#[derive(Clone)]
struct AppState {
    config_dir: PathBuf,
    state_dir: PathBuf,
    zed_data_dir: PathBuf,
    token: Arc<str>,
    host: Arc<str>,
    origin: Arc<str>,
    sync_lock: Arc<tokio::sync::Mutex<()>>,
}

pub struct GuiServer {
    pub url: String,
    handle: JoinHandle<()>,
}

impl GuiServer {
    pub fn abort(self) {
        self.handle.abort();
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        !self.handle.is_finished()
    }
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl std::fmt::Display) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.to_string(),
        }
    }

    fn unauthorized() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: "unauthorized".to_owned(),
        }
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn internal(error: impl std::fmt::Display) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: error.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": self.message}))).into_response()
    }
}

#[derive(Debug, Deserialize)]
struct SaveConfigRequest {
    backend: BackendConfig,
    #[serde(default)]
    credential_id: String,
    #[serde(default)]
    local_only_paths: Vec<String>,
    #[serde(default)]
    sync: SyncToggles,
    #[serde(default)]
    secret: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SyncRequest {
    #[serde(default)]
    local_deletions: BTreeSet<String>,
    #[serde(default)]
    remote_deletions: BTreeSet<String>,
    #[serde(default)]
    remote_extensions: BTreeSet<String>,
    #[serde(default)]
    keep_local: BTreeSet<String>,
    #[serde(default)]
    keep_remote: BTreeSet<String>,
}

#[derive(Debug, Deserialize)]
struct ExtensionsRequest {
    desired: BTreeMap<String, bool>,
}

#[derive(Debug, Default, Deserialize)]
struct CreateGistRequest {
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RestoreBackupRequest {
    id: String,
    #[serde(default)]
    files: Vec<String>,
}

/// Starts the loopback-only graphical configuration server.
///
/// # Errors
///
/// Returns an error if a loopback listener cannot be created.
pub async fn spawn(
    config_dir: impl Into<PathBuf>,
    state_dir: impl Into<PathBuf>,
    zed_data_dir: impl Into<PathBuf>,
) -> anyhow::Result<GuiServer> {
    let listener =
        tokio::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await?;
    let address = listener.local_addr()?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let host = format!("127.0.0.1:{}", address.port());
    let origin = format!("http://{host}");
    let state = AppState {
        config_dir: config_dir.into(),
        state_dir: state_dir.into(),
        zed_data_dir: zed_data_dir.into(),
        token: Arc::from(token.as_str()),
        host: Arc::from(host.as_str()),
        origin: Arc::from(origin.as_str()),
        sync_lock: Arc::new(tokio::sync::Mutex::new(())),
    };
    let app = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/i18n/en.json", get(locale_en))
        .route("/i18n/zh-CN.json", get(locale_zh_cn))
        .route("/i18n/zh-TW.json", get(locale_zh_tw))
        .route("/i18n/ja.json", get(locale_ja))
        .route("/i18n/ko.json", get(locale_ko))
        .route("/api/status", get(api_status))
        .route("/api/config", get(api_get_config).post(api_save_config))
        .route("/api/check", post(api_check))
        .route("/api/webdav/ensure-collection", post(api_ensure_collection))
        .route("/api/gist/create", post(api_create_gist))
        .route("/api/sync", post(api_sync))
        .route(
            "/api/extensions",
            get(api_extensions).post(api_save_extensions),
        )
        .route("/api/extensions/adopt", post(api_adopt_extensions))
        .route("/api/backups", get(api_backups))
        .route("/api/backups/restore", post(api_restore_backup))
        .with_state(state);
    let handle = tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            eprintln!("settings-sync GUI server stopped: {error}");
        }
    });
    Ok(GuiServer {
        url: format!("{origin}/#token={token}"),
        handle,
    })
}

fn window_binary_name() -> &'static str {
    if cfg!(windows) {
        "zed-settings-sync-window.exe"
    } else {
        SETTINGS_WINDOW_BINARY
    }
}

/// Locates the native Tauri settings-window executable.
///
/// Search order:
/// 1. `ZED_SETTINGS_SYNC_WINDOW_BIN`
/// 2. sibling of the current executable
/// 3. `PATH`
#[must_use]
pub fn find_settings_window_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(WINDOW_BINARY_ENV) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let name = window_binary_name();
    if let Ok(current) = std::env::current_exe()
        && let Some(parent) = current.parent()
    {
        let candidate = parent.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|directory| directory.join(name))
            .find(|candidate| candidate.is_file())
    })
}

/// Launches the native Tauri settings window as a detached child process.
///
/// # Errors
///
/// Returns an error if the window executable cannot be found or started.
pub fn launch_settings_window() -> std::io::Result<std::process::Child> {
    launch_settings_window_with_directories(None, None)
}

/// Launches the native window, overriding its configuration and state paths.
///
/// # Errors
///
/// Returns an error if the window executable cannot be found or started.
pub fn launch_settings_window_with_directories(
    config_dir: Option<&Path>,
    state_dir: Option<&Path>,
) -> std::io::Result<std::process::Child> {
    let binary = find_settings_window_binary().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "{WINDOW_BINARY_ENV} is not set and {SETTINGS_WINDOW_BINARY} was not found next to the current executable or in PATH; install or build the settings-window package"
            ),
        )
    })?;
    let mut command = std::process::Command::new(binary);
    if let Some(config_dir) = config_dir {
        command.env("ZED_CONFIG_DIR", config_dir);
    }
    if let Some(state_dir) = state_dir {
        command.env("ZED_SETTINGS_SYNC_STATE_DIR", state_dir);
    }
    command.spawn()
}

async fn index() -> impl IntoResponse {
    (
        [
            (
                CONTENT_SECURITY_POLICY,
                "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
            ),
            (CACHE_CONTROL, "no-store"),
        ],
        Html(INDEX_HTML),
    )
}

async fn app_js() -> impl IntoResponse {
    (
        [
            ("content-type", "application/javascript; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        APP_JS,
    )
}

async fn style_css() -> impl IntoResponse {
    (
        [
            ("content-type", "text/css; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        STYLE_CSS,
    )
}

fn locale_response(body: &'static str) -> Response {
    (
        [
            ("content-type", "application/json; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        body,
    )
        .into_response()
}

async fn locale_en() -> Response {
    locale_response(LOCALE_EN)
}

async fn locale_zh_cn() -> Response {
    locale_response(LOCALE_ZH_CN)
}

async fn locale_zh_tw() -> Response {
    locale_response(LOCALE_ZH_TW)
}

async fn locale_ja() -> Response {
    locale_response(LOCALE_JA)
}

async fn locale_ko() -> Response {
    locale_response(LOCALE_KO)
}

async fn api_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let settings_path = settings_path(&state);
    let config = SyncConfig::load_from_zed_settings(&settings_path);
    let local_state = StateStore::new(&state.state_dir).load();
    let persisted = match &local_state {
        Ok(Some(local)) => json!({
            "backend_id": local.backend_id,
            "device_id": local.device_id,
            "base_revision": local.base.as_ref().map(|base| base.revision.clone()),
            "remote_version": local.remote_version,
            "last_sync_at": local.last_sync_at,
            "pending_transaction": local.journal.is_some(),
        }),
        Ok(None) => json!({"initialized": false}),
        Err(error) => json!({"error": error.to_string()}),
    };
    let config_json = match &config {
        Ok(config) => json!({
            "configured": true,
            "backend_id": config.backend_id().map_err(ApiError::internal)?,
            "credential_id": config.credential_id,
        }),
        Err(error) => json!({
            "configured": false,
            "error": error.to_string(),
        }),
    };
    Ok(Json(json!({
        "config": config_json,
        "state": persisted,
    })))
}

async fn api_get_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let path = settings_path(&state);
    match SyncConfig::load_from_zed_settings(&path) {
        Ok(config) => Ok(Json(json!({
            "configured": true,
            "config": config,
        }))),
        Err(error) => Ok(Json(json!({
            "configured": false,
            "needs_setup": error.is_missing_config(),
            "error": error.to_string(),
        }))),
    }
}

async fn api_save_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SaveConfigRequest>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let credential_id = if request.credential_id.trim().is_empty() {
        "default".to_owned()
    } else {
        request.credential_id
    };
    let config = SyncConfig::new(request.backend, request.local_only_paths, credential_id)
        .with_sync(request.sync);
    config.sync.validate().map_err(ApiError::bad_request)?;
    config
        .normalization_policy()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let account = config
        .credential_account()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let credential_saved = request
        .secret
        .as_ref()
        .is_some_and(|secret| !secret.is_empty());
    if credential_saved && let Some(secret) = request.secret.as_deref() {
        save_credential(&account, secret).map_err(ApiError::internal)?;
    }
    config
        .write_to_zed_settings(&settings_path(&state))
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "saved": true,
        "credential_saved": credential_saved,
        "backend_id": config.backend_id().map_err(ApiError::internal)?,
    })))
}

async fn api_check(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let config = load_config(&state)?;
    let backend = build_backend(&config).map_err(ApiError::bad_request)?;
    let capabilities = backend.check().await.map_err(ApiError::bad_request)?;
    Ok(Json(json!({
        "ok": true,
        "conditional_write": capabilities.conditional_write,
        "remote_history": capabilities.remote_history,
    })))
}

async fn api_ensure_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let config = load_config(&state)?;
    ensure_webdav_collection(&config)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"created": true})))
}

async fn api_create_gist(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateGistRequest>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let token = match request.secret.filter(|secret| !secret.is_empty()) {
        Some(secret) => secret,
        None => {
            let config = load_config(&state)?;
            resolve_secret(&config).map_err(ApiError::bad_request)?
        }
    };
    let gist_id = GistBackend::create_secret_gist(
        token,
        request
            .description
            .unwrap_or_else(|| "Zed Settings Sync snapshot".to_owned()),
    )
    .await
    .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"gist_id": gist_id})))
}

async fn api_sync(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SyncRequest>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let _guard = state.sync_lock.lock().await;
    let config = load_config(&state)?;
    let backend = build_backend(&config).map_err(ApiError::bad_request)?;
    let backend_id = config.backend_id().map_err(ApiError::bad_request)?;
    let policy = config
        .normalization_policy()
        .map_err(ApiError::bad_request)?;
    let engine = SyncEngine::new(
        backend,
        &state.config_dir,
        &state.state_dir,
        backend_id,
        policy,
    )
    .with_enabled_files(config.sync.enabled_files());
    let report = engine
        .sync_with_resolutions(
            &Approvals {
                local_deletions: request.local_deletions,
                remote_deletions: request.remote_deletions,
                remote_extensions: request.remote_extensions,
            },
            &Resolutions {
                local: request.keep_local,
                remote: request.keep_remote,
            },
        )
        .await
        .map_err(|error| match error {
            common::Error::Busy => ApiError::conflict("another synchronization process is active"),
            other => ApiError::internal(other),
        })?;
    Ok(Json(report_json(&report)))
}

async fn api_extensions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    extensions_json(&state).map(Json)
}

fn extensions_json(state: &AppState) -> Result<Value, ApiError> {
    let installed = read_installed_extensions(&state.zed_data_dir).map_err(ApiError::internal)?;
    let desired = read_desired_extensions(&settings_path(state)).map_err(ApiError::internal)?;
    Ok(json!({
        "installed": installed.iter().map(|extension| json!({
            "id": extension.id,
            "version": extension.version,
            "dev": extension.dev,
        })).collect::<Vec<_>>(),
        "desired": desired,
    }))
}

async fn api_save_extensions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ExtensionsRequest>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    write_desired_extensions(&settings_path(&state), &request.desired)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    extensions_json(&state).map(Json)
}

async fn api_backups(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let backups = StateStore::new(&state.state_dir)
        .list_backups()
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "backups": backups })))
}

async fn api_restore_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RestoreBackupRequest>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let restored = StateStore::new(&state.state_dir)
        .restore_backup(&state.config_dir, &request.id, &request.files)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    Ok(Json(json!({
        "restored": restored,
        "sync_required": true,
    })))
}

async fn api_adopt_extensions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let installed = read_installed_extensions(&state.zed_data_dir).map_err(ApiError::internal)?;
    let mut desired =
        read_desired_extensions(&settings_path(&state)).map_err(ApiError::internal)?;
    for extension in installed.into_iter().filter(|extension| !extension.dev) {
        desired.entry(extension.id).or_insert(true);
    }
    write_desired_extensions(&settings_path(&state), &desired).map_err(ApiError::internal)?;
    extensions_json(&state).map(Json)
}

fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let host = headers
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(ApiError::unauthorized)?;
    if host != state.host.as_ref() {
        return Err(ApiError::forbidden("invalid Host header"));
    }
    if let Some(origin) = headers.get(ORIGIN).and_then(|value| value.to_str().ok())
        && origin != state.origin.as_ref()
    {
        return Err(ApiError::forbidden("invalid Origin header"));
    }
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .or_else(|| {
            headers
                .get(SESSION_HEADER)
                .and_then(|value| value.to_str().ok())
        })
        .ok_or_else(ApiError::unauthorized)?;
    if !constant_time_eq(token.as_bytes(), state.token.as_bytes()) {
        return Err(ApiError::unauthorized());
    }
    Ok(())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (left, right) in left.iter().zip(right) {
        difference |= left ^ right;
    }
    difference == 0
}

fn load_config(state: &AppState) -> Result<SyncConfig, ApiError> {
    SyncConfig::load_from_zed_settings(&settings_path(state))
        .map_err(|error| ApiError::bad_request(error.to_string()))
}

fn settings_path(state: &AppState) -> PathBuf {
    state.config_dir.join("settings.json")
}

fn report_json(report: &SyncReport) -> Value {
    let status = match &report.status {
        SyncStatus::UpToDate { revision } => json!({
            "kind": "up_to_date",
            "revision": revision,
        }),
        SyncStatus::Updated {
            revision,
            wrote_remote,
            wrote_local,
        } => json!({
            "kind": "updated",
            "revision": revision,
            "wrote_remote": wrote_remote,
            "wrote_local": wrote_local,
        }),
        SyncStatus::Conflicts { plan } => json!({
            "kind": "conflicts",
            "plan": plan_json(plan),
        }),
        SyncStatus::ConfirmationsRequired { plan } => json!({
            "kind": "confirmations_required",
            "plan": plan_json(plan),
        }),
        SyncStatus::RemoteMissing { expected_revision } => json!({
            "kind": "remote_missing",
            "expected_revision": expected_revision,
        }),
    };
    json!({
        "status": status,
        "recovered_from_journal": report.recovered_from_journal,
    })
}

fn plan_json(plan: &SyncPlan) -> Value {
    json!({
        "decisions": plan.decisions.iter().map(|decision| json!({
            "item": item_name(&decision.item),
            "action": action_name(decision.action),
        })).collect::<Vec<_>>(),
        "conflicts": plan.conflicts.iter().map(|conflict| json!({
            "item": item_name(&conflict.item),
            "kind": format!("{:?}", conflict.kind),
            "resolvable": matches!(conflict.kind, common::plan::ConflictKind::Diverged),
        })).collect::<Vec<_>>(),
        "confirmations": plan.pending_confirmations.iter().map(|confirmation| {
            match &confirmation.kind {
                ConfirmationKind::ApplyLocalDeletion => json!({
                    "item": item_name(&confirmation.item),
                    "kind": "local_deletion",
                }),
                ConfirmationKind::ApplyRemoteDeletion => json!({
                    "item": item_name(&confirmation.item),
                    "kind": "remote_deletion",
                }),
                ConfirmationKind::InstallRemoteExtensions(ids) => json!({
                    "item": item_name(&confirmation.item),
                    "kind": "remote_extensions",
                    "extensions": ids,
                }),
            }
        }).collect::<Vec<_>>(),
    })
}

fn item_name(item: &LogicalItem) -> &str {
    item.display_name()
}

fn action_name(action: MergeAction) -> &'static str {
    match action {
        MergeAction::Unchanged => "unchanged",
        MergeAction::UseLocal => "use_local",
        MergeAction::UseRemote => "use_remote",
        MergeAction::Conflict => "conflict",
    }
}

/// Returns the default directories used by the CLI and LSP.
///
/// # Errors
///
/// Returns an error if a platform directory cannot be resolved.
pub fn default_directories() -> anyhow::Result<(PathBuf, PathBuf, PathBuf)> {
    Ok((zed_config_dir()?, default_state_dir()?, zed_data_dir()?))
}

/// Convenience for tests and callers that need the settings path.
#[must_use]
pub fn settings_file(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

/// Normalization policy helper shared with future LSP configuration reloads.
///
/// # Errors
///
/// Returns an error for an invalid local-only pointer.
pub fn policy_for(config: &SyncConfig) -> anyhow::Result<NormalizationPolicy> {
    Ok(config.normalization_policy()?)
}

/// Runs a backend connectivity check for a given configuration.
///
/// # Errors
///
/// Returns an error if the backend cannot be built or checked.
pub async fn check_backend(
    config: &SyncConfig,
) -> anyhow::Result<common::backend::BackendCapabilities> {
    let backend = build_backend(config)?;
    Ok(backend.check().await?)
}

/// Lists extension state for a configuration/data directory pair.
///
/// # Errors
///
/// Returns an error if the local index or settings cannot be read.
pub fn extension_state(
    config_dir: &Path,
    zed_data_dir: &Path,
) -> anyhow::Result<(
    Vec<common::extensions::InstalledExtension>,
    BTreeMap<String, bool>,
)> {
    Ok((
        read_installed_extensions(zed_data_dir)?,
        read_desired_extensions(&settings_file(config_dir))?,
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::BTreeSet;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn all_locale_catalogs_have_the_english_key_set() {
        let english: BTreeMap<String, String> = serde_json::from_str(LOCALE_EN).unwrap();
        let expected: BTreeSet<&str> = english.keys().map(String::as_str).collect();
        for (name, content) in [
            ("zh-CN", LOCALE_ZH_CN),
            ("zh-TW", LOCALE_ZH_TW),
            ("ja", LOCALE_JA),
            ("ko", LOCALE_KO),
        ] {
            let catalog: BTreeMap<String, String> = serde_json::from_str(content)
                .unwrap_or_else(|error| panic!("{name} is invalid JSON: {error}"));
            let actual: BTreeSet<&str> = catalog.keys().map(String::as_str).collect();
            assert_eq!(actual, expected, "locale {name} has a different key set");
        }
    }

    #[tokio::test]
    async fn gui_serves_localized_catalogs_publicly() {
        let temp = tempdir().unwrap();
        let server = spawn(
            temp.path(),
            temp.path().join("state"),
            temp.path().join("data"),
        )
        .await
        .unwrap();
        let (base, _) = server.url.split_once("#token=").unwrap();
        let client = reqwest::Client::new();
        let english = client
            .get(format!("{base}i18n/en.json"))
            .send()
            .await
            .unwrap();
        assert_eq!(english.status(), StatusCode::OK);
        let chinese = client
            .get(format!("{base}i18n/zh-CN.json"))
            .send()
            .await
            .unwrap();
        assert_eq!(chinese.status(), StatusCode::OK);
        assert!(chinese.text().await.unwrap().contains("本地设置与扩展同步"));
        let missing = client
            .get(format!("{base}i18n/fr.json"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        server.abort();
    }

    #[tokio::test]
    async fn gui_serves_config_and_rejects_missing_token() {
        let temp = tempdir().unwrap();
        let server = spawn(
            temp.path(),
            temp.path().join("state"),
            temp.path().join("data"),
        )
        .await
        .unwrap();
        let (base, token) = server.url.split_once("#token=").unwrap();
        let client = reqwest::Client::new();
        let unauthenticated = client
            .get(format!("{base}api/status"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

        let authenticated = client
            .get(format!("{base}api/status"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(authenticated.status(), StatusCode::OK);

        let config = client
            .get(format!("{base}api/config"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(config.status(), StatusCode::OK);
        let config: serde_json::Value = config.json().await.unwrap();
        assert_eq!(config["configured"], false);
        assert_eq!(config["needs_setup"], true);
        server.abort();
    }
}
