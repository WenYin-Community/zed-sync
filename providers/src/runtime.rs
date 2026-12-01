use std::sync::Arc;

use anyhow::{Context as _, bail};
use common::backend::SyncBackend;
use common::config::{BackendConfig, SyncConfig};
use common::credentials::load_credential;

use crate::gist::GistBackend;
use crate::webdav::{WebDavAuth, WebDavBackend};

/// Resolves the credential for a backend from the environment or OS keyring.
///
/// # Errors
///
/// Returns an error when no credential exists in either location.
pub fn resolve_secret(config: &SyncConfig) -> anyhow::Result<String> {
    let env_name = credential_env_name(config);
    if let Ok(secret) = std::env::var(env_name)
        && !secret.is_empty()
    {
        return Ok(secret);
    }
    let account = config.credential_account()?;
    match load_credential(&account) {
        Ok(Some(secret)) if !secret.is_empty() => Ok(secret),
        Ok(_) => {
            bail!("missing credential: save it in the graphical configuration or set {env_name}")
        }
        Err(error) => bail!(
            "cannot read credential from system keyring ({error}); set {env_name} for headless use"
        ),
    }
}

/// # Errors
///
/// Returns an error if the backend configuration is invalid or no credential
/// is available.
pub fn build_backend(config: &SyncConfig) -> anyhow::Result<Arc<dyn SyncBackend>> {
    match &config.backend {
        BackendConfig::Gist { gist_id } => {
            let token = resolve_secret(config)?;
            let backend =
                GistBackend::new(gist_id, token).map_err(|error| anyhow::anyhow!(error))?;
            Ok(Arc::new(backend))
        }
        BackendConfig::Webdav { .. } => Ok(Arc::new(webdav_backend(config)?)),
    }
}

fn webdav_backend(config: &SyncConfig) -> anyhow::Result<WebDavBackend> {
    let BackendConfig::Webdav { url, username } = &config.backend else {
        bail!("configured backend is not WebDAV");
    };
    let secret = resolve_secret(config).with_context(|| {
        format!(
            "WebDAV {} credential unavailable",
            if username.is_some() {
                "Basic"
            } else {
                "Bearer"
            }
        )
    })?;
    let auth = if let Some(username) = username {
        WebDavAuth::Basic {
            username: username.clone(),
            password: secret,
        }
    } else {
        WebDavAuth::Bearer { token: secret }
    };
    WebDavBackend::new(url, auth).map_err(|error| anyhow::anyhow!(error))
}

/// Creates the configured WebDAV collection if it does not already exist.
///
/// # Errors
///
/// Returns an error for non-WebDAV backends, credential failure, or server
/// rejection.
pub async fn ensure_webdav_collection(config: &SyncConfig) -> anyhow::Result<()> {
    webdav_backend(config)?.ensure_collection().await?;
    Ok(())
}

#[must_use]
pub fn credential_env_name(config: &SyncConfig) -> &'static str {
    match &config.backend {
        BackendConfig::Gist { .. } => "ZED_SETTINGS_SYNC_TOKEN",
        BackendConfig::Webdav { username, .. } if username.is_some() => {
            "ZED_SETTINGS_SYNC_PASSWORD"
        }
        BackendConfig::Webdav { .. } => "ZED_SETTINGS_SYNC_TOKEN",
    }
}
