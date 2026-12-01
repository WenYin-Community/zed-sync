use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use jsonc_parser::{ParseOptions, parse_to_serde_value};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{OPTIONAL_FILES, SETTINGS_FILE};
use crate::normalize::NormalizationPolicy;

const INITIALIZATION_POINTER: &str = "/lsp/settings-sync/initialization_options";

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SyncConfig {
    pub backend: BackendConfig,
    pub local_only_paths: Vec<String>,
    pub credential_id: String,
    pub sync: SyncToggles,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct SyncToggles {
    #[serde(default = "default_true")]
    pub auto: bool,
    #[serde(default = "default_interval_seconds")]
    pub interval_seconds: u64,
    #[serde(default = "default_true")]
    pub settings: bool,
    #[serde(default = "default_true")]
    pub extensions: bool,
    #[serde(default)]
    pub keymap: bool,
    #[serde(default)]
    pub tasks: bool,
    #[serde(default)]
    pub debug: bool,
}

impl Default for SyncToggles {
    fn default() -> Self {
        Self {
            auto: true,
            interval_seconds: default_interval_seconds(),
            settings: true,
            extensions: true,
            keymap: false,
            tasks: false,
            debug: false,
        }
    }
}

const fn default_true() -> bool {
    true
}

const fn default_interval_seconds() -> u64 {
    300
}

impl SyncToggles {
    /// # Errors
    ///
    /// Settings and extensions are mandatory components of the synchronization
    /// contract and cannot be disabled.
    pub fn validate(&self) -> Result<()> {
        if !self.settings || !self.extensions {
            return Err(Error::Config(
                "settings and extensions synchronization cannot be disabled".to_owned(),
            ));
        }
        if !(30..=86_400).contains(&self.interval_seconds) {
            return Err(Error::Config(
                "sync.interval_seconds must be between 30 and 86400".to_owned(),
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn enabled_files(&self) -> BTreeSet<String> {
        let mut files = BTreeSet::from([SETTINGS_FILE.to_owned()]);
        for (name, enabled) in [
            ("keymap.json", self.keymap),
            ("tasks.json", self.tasks),
            ("debug.json", self.debug),
        ] {
            if enabled && OPTIONAL_FILES.contains(&name) {
                files.insert(name.to_owned());
            }
        }
        files
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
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
    #[serde(default = "default_credential_id")]
    credential_id: String,
    #[serde(default)]
    sync: SyncToggles,
}

fn default_credential_id() -> String {
    "default".to_owned()
}

impl SyncConfig {
    #[must_use]
    pub fn new(
        backend: BackendConfig,
        local_only_paths: Vec<String>,
        credential_id: impl Into<String>,
    ) -> Self {
        Self {
            backend,
            local_only_paths,
            credential_id: credential_id.into(),
            sync: SyncToggles::default(),
        }
    }

    #[must_use]
    pub fn with_sync(mut self, sync: SyncToggles) -> Self {
        self.sync = sync;
        self
    }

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
        initialization.sync.validate()?;
        Ok(Self {
            backend: initialization.backend,
            local_only_paths: initialization.local_only_paths,
            credential_id: initialization.credential_id,
            sync: initialization.sync,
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

    /// Keyring account identifier scoped to both backend and credential slot.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid backend or credential identifier.
    pub fn credential_account(&self) -> Result<String> {
        validate_credential_id(&self.credential_id)?;
        Ok(format!("{}#{}", self.backend_id()?, self.credential_id))
    }

    /// Writes non-secret synchronization settings back to a Zed settings file
    /// while preserving unrelated JSONC content.
    ///
    /// # Errors
    ///
    /// Returns an error if the existing file is invalid JSONC, a settings
    /// section is not an object, or the file cannot be written atomically.
    pub fn write_to_zed_settings(&self, path: &Path) -> Result<()> {
        validate_credential_id(&self.credential_id)?;
        self.backend.id()?;
        self.sync.validate()?;
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "{\n}\n".to_owned(),
            Err(error) => return Err(Error::io(path, error)),
        };
        let root = CstRootNode::parse(&content, &ParseOptions::default())
            .map_err(|error| Error::Config(format!("invalid Zed settings JSONC: {error}")))?;
        let root_object = root.object_value_or_set();
        let lsp = object_child(&root_object, "lsp")?;
        let settings_sync = object_child(&lsp, "settings-sync")?;
        let options = object_child(&settings_sync, "initialization_options")?;

        let backend_value = serde_json::to_value(&self.backend)
            .map_err(|error| Error::Config(format!("cannot serialize backend: {error}")))?;
        set_property(&options, "backend", json_to_cst(backend_value));
        set_property(
            &options,
            "credential_id",
            CstInputValue::String(self.credential_id.clone()),
        );
        set_property(
            &options,
            "local_only_paths",
            CstInputValue::Array(
                self.local_only_paths
                    .iter()
                    .cloned()
                    .map(CstInputValue::String)
                    .collect(),
            ),
        );
        let sync_value = serde_json::to_value(&self.sync)
            .map_err(|error| Error::Config(format!("cannot serialize sync options: {error}")))?;
        set_property(&options, "sync", json_to_cst(sync_value));

        crate::state::atomic_write(path, root.to_string().as_bytes())
    }
}

fn validate_credential_id(credential_id: &str) -> Result<()> {
    let valid = !credential_id.is_empty()
        && credential_id.len() <= 128
        && credential_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(Error::Config("invalid credential_id".to_owned()))
    }
}

fn object_child(parent: &CstObject, name: &str) -> Result<CstObject> {
    if parent.get(name).is_some() {
        parent
            .object_value(name)
            .ok_or_else(|| Error::Config(format!("{name} must be an object")))
    } else {
        Ok(parent.object_value_or_set(name))
    }
}

fn set_property(object: &CstObject, name: &str, value: CstInputValue) {
    if let Some(property) = object.get(name) {
        property.set_value(value);
    } else {
        object.append(name, value);
    }
}

fn json_to_cst(value: serde_json::Value) -> CstInputValue {
    match value {
        serde_json::Value::Null => CstInputValue::Null,
        serde_json::Value::Bool(value) => CstInputValue::Bool(value),
        serde_json::Value::Number(value) => CstInputValue::Number(value.to_string()),
        serde_json::Value::String(value) => CstInputValue::String(value),
        serde_json::Value::Array(values) => {
            CstInputValue::Array(values.into_iter().map(json_to_cst).collect())
        }
        serde_json::Value::Object(values) => CstInputValue::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, json_to_cst(value)))
                .collect(),
        ),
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

/// Returns the Zed user data directory containing `extensions/index.json`.
///
/// `ZED_DATA_DIR` takes precedence for testing and non-standard installs.
///
/// # Errors
///
/// Returns an error if no data directory can be determined.
pub fn zed_data_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("ZED_DATA_DIR") {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("XDG_DATA_HOME") {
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
        if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local_app_data).join("Zed"));
        }
    }
    home_dir()
        .map(|home| home.join(".local/share/zed"))
        .ok_or_else(|| Error::PathResolution("cannot determine Zed data directory".to_owned()))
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

    #[test]
    fn sync_toggles_control_optional_scope() {
        let config = SyncConfig::parse(
            r#"{"lsp":{"settings-sync":{"initialization_options":{"backend":{"kind":"gist","gist_id":"abc"},"sync":{"keymap":true,"debug":true}}}}}"#,
        )
        .unwrap();
        assert_eq!(
            config.sync.enabled_files(),
            ["debug.json", "keymap.json", "settings.json"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
        assert!(matches!(
            SyncConfig::parse(
                r#"{"lsp":{"settings-sync":{"initialization_options":{"backend":{"kind":"gist","gist_id":"abc"},"sync":{"settings":false}}}}}"#
            ),
            Err(Error::Config(_))
        ));
    }

    #[test]
    fn writes_config_and_preserves_unrelated_jsonc() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(
            &path,
            r#"{
  // keep me
  "theme": "One Dark",
  "lsp": {
    "settings-sync": {
      "initialization_options": {
        "future_option": true
      }
    }
  }
}
"#,
        )
        .unwrap();
        let config = SyncConfig::new(
            BackendConfig::Webdav {
                url: "https://example.com/dav/".to_owned(),
                username: Some("user".to_owned()),
            },
            vec!["/proxy".to_owned()],
            "profile-a",
        );
        config.write_to_zed_settings(&path).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("// keep me"));
        assert!(content.contains("\"theme\": \"One Dark\""));
        assert!(content.contains("\"future_option\": true"));
        assert!(content.contains("\"credential_id\": \"profile-a\""));
        let parsed = SyncConfig::parse(&content).unwrap();
        assert_eq!(parsed, config);
        assert_eq!(
            parsed.credential_account().unwrap(),
            "webdav:https://example.com/dav/#profile-a"
        );
    }
}
