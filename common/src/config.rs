use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use jsonc_parser::{ParseOptions, parse_to_serde_value};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::normalize::NormalizationPolicy;

const INITIALIZATION_POINTER: &str = "/lsp/settings-sync/initialization_options";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyncConfig {
    pub backend: BackendConfig,
    pub local_only_paths: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum BackendConfig {
    Gist {
        gist_id: String,
    },
    Webdav {
        url: String,
        #[serde(default)]
        username: Option<String>,
    },
}

impl BackendConfig {
    /// Stable identity used to prevent one backend from consuming another
    /// backend's persisted base state.
    ///
    /// # Errors
    ///
    /// Returns an error when the configured identifier is empty.
    pub fn id(&self) -> Result<String> {
        match self {
            Self::Gist { gist_id } if !gist_id.trim().is_empty() => Ok(format!("gist:{gist_id}")),
            Self::Gist { .. } => Err(Error::Config("gist_id must not be empty".to_owned())),
            Self::Webdav { url, .. } if !url.trim().is_empty() => Ok(format!("webdav:{url}")),
            Self::Webdav { .. } => Err(Error::Config("WebDAV url must not be empty".to_owned())),
        }
    }
}

#[derive(Debug, Deserialize)]
struct InitializationOptions {
    backend: BackendConfig,
    #[serde(default)]
    local_only_paths: Vec<String>,
}

impl SyncConfig {
    /// Parses the native Zed settings file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file is unreadable, invalid JSONC, missing the
    /// expected `lsp.settings-sync.initialization_options` object, or contains
    /// an invalid backend configuration.
    pub fn load_from_zed_settings(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path).map_err(|error| Error::io(path, error))?;
        Self::parse(&content)
    }

    /// Parses JSONC settings text.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSONC or invalid initialization options.
    pub fn parse(content: &str) -> Result<Self> {
        let value = parse_to_serde_value(content, &ParseOptions::default())
            .map_err(|error| Error::Config(format!("invalid Zed settings JSONC: {error}")))?;
        let Some(value) = value else {
            return Err(Error::Config("Zed settings are empty".to_owned()));
        };
        let options = value.pointer(INITIALIZATION_POINTER).ok_or_else(|| {
            Error::Config(format!("missing {INITIALIZATION_POINTER} in Zed settings"))
        })?;
        let initialization: InitializationOptions = serde_json::from_value(options.clone())
            .map_err(|error| {
                Error::Config(format!(
                    "invalid settings-sync initialization_options: {error}"
                ))
            })?;
        initialization.backend.id()?;
        Ok(Self {
            backend: initialization.backend,
            local_only_paths: initialization.local_only_paths,
        })
    }

    /// # Errors
    ///
    /// Returns an error if a local-only value is not a valid JSON Pointer.
    pub fn normalization_policy(&self) -> Result<NormalizationPolicy> {
        NormalizationPolicy::new(self.local_only_paths.clone())
    }

    /// # Errors
    ///
    /// Returns an error if the backend identifier is invalid.
    pub fn backend_id(&self) -> Result<String> {
        self.backend.id()
    }
}

/// Returns the Zed user configuration directory.
///
/// `ZED_CONFIG_DIR` takes precedence for testing and non-standard installs.
///
/// # Errors
///
/// Returns an error if no home/config directory can be determined.
pub fn zed_config_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("ZED_CONFIG_DIR") {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(path).join("zed"));
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            return Ok(home.join("Library/Application Support/Zed"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = env::var_os("APPDATA") {
            return Ok(PathBuf::from(appdata).join("Zed"));
        }
    }
    home_dir()
        .map(|home| home.join(".config/zed"))
        .ok_or_else(|| Error::PathResolution("cannot determine Zed config directory".to_owned()))
}

/// Returns the private state directory for this synchronization client.
///
/// `ZED_SETTINGS_SYNC_STATE_DIR` takes precedence for testing and portable
/// installations.
///
/// # Errors
///
/// Returns an error if no data directory can be determined.
pub fn default_state_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("ZED_SETTINGS_SYNC_STATE_DIR") {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("XDG_DATA_HOME") {
        return Ok(PathBuf::from(path).join("zed-settings-sync"));
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            return Ok(home.join("Library/Application Support/zed-settings-sync"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local_app_data).join("zed-settings-sync"));
        }
    }
    home_dir()
        .map(|home| home.join(".local/share/zed-settings-sync"))
        .ok_or_else(|| Error::PathResolution("cannot determine state directory".to_owned()))
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn parses_gist_config_from_jsonc() {
        let config = SyncConfig::parse(
            r#"{
              // comment
              "lsp": {
                "settings-sync": {
                  "initialization_options": {
                    "backend": {"kind": "gist", "gist_id": "abc"},
                    "local_only_paths": ["/proxy"],
                  },
                },
              },
            }"#,
        )
        .unwrap();
        assert_eq!(
            config.backend,
            BackendConfig::Gist {
                gist_id: "abc".to_owned()
            }
        );
        assert_eq!(config.backend_id().unwrap(), "gist:abc");
        assert_eq!(
            config.normalization_policy().unwrap().local_only_paths(),
            &[
                "/lsp/settings-sync/initialization_options".to_owned(),
                "/granted_extension_capabilities".to_owned(),
                "/proxy".to_owned()
            ]
        );
    }

    #[test]
    fn parses_webdav_config() {
        let config = SyncConfig::parse(
            r#"{"lsp":{"settings-sync":{"initialization_options":{"backend":{"kind":"webdav","url":"https://example.com/dav/","username":"user"}}}}}"#,
        )
        .unwrap();
        assert_eq!(
            config.backend,
            BackendConfig::Webdav {
                url: "https://example.com/dav/".to_owned(),
                username: Some("user".to_owned())
            }
        );
    }

    #[test]
    fn rejects_missing_initialization_options() {
        assert!(matches!(
            SyncConfig::parse(r#"{"lsp":{}}"#),
            Err(Error::Config(_))
        ));
    }

    #[test]
    fn rejects_empty_gist_id() {
        assert!(matches!(
            SyncConfig::parse(
                r#"{"lsp":{"settings-sync":{"initialization_options":{"backend":{"kind":"gist","gist_id":""}}}}}"#,
            ),
            Err(Error::Config(_))
        ));
    }

    #[test]
    fn rejects_invalid_feature_policy_pointer() {
        let config = SyncConfig::parse(
            r#"{"lsp":{"settings-sync":{"initialization_options":{"backend":{"kind":"gist","gist_id":"abc"},"local_only_paths":["proxy"]}}}}"#,
        )
        .unwrap();
        assert!(config.normalization_policy().is_err());
    }
}
