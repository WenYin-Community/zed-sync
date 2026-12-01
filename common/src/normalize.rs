use std::collections::{BTreeMap, BTreeSet};

use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use jsonc_parser::{ParseOptions, parse_to_serde_value};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::model::{
    MAX_FILE_BYTES, Payload, SETTINGS_FILE, validate_extension_id, validate_file_name,
};

const DEFAULT_LOCAL_ONLY_PATHS: [&str; 2] = [
    "/lsp/settings-sync/initialization_options",
    "/granted_extension_capabilities",
];

const DEFAULT_SENSITIVE_KEYS: [&str; 7] = [
    "access_token",
    "api_key",
    "client_secret",
    "password",
    "refresh_token",
    "secret",
    "token",
];

const AUTO_INSTALL_KEY: &str = "auto_install_extensions";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NormalizationPolicy {
    local_only_paths: Vec<String>,
    sensitive_keys: BTreeSet<String>,
}

impl Default for NormalizationPolicy {
    fn default() -> Self {
        Self {
            local_only_paths: DEFAULT_LOCAL_ONLY_PATHS
                .iter()
                .map(|path| (*path).to_owned())
                .collect(),
            sensitive_keys: DEFAULT_SENSITIVE_KEYS
                .iter()
                .map(|key| (*key).to_owned())
                .collect(),
        }
    }
}

impl NormalizationPolicy {
    /// Creates a policy with the default local-only fields and sensitive keys.
    ///
    /// # Errors
    ///
    /// Returns an error if a configured local-only value is not an absolute
    /// JSON Pointer.
    pub fn new(local_only_paths: Vec<String>) -> Result<Self> {
        let mut policy = Self::default();
        for path in local_only_paths {
            policy.add_local_only_path(path)?;
        }
        Ok(policy)
    }

    /// # Errors
    ///
    /// Returns an error for an empty path or one that is not a valid JSON
    /// Pointer beginning with `/`.
    pub fn add_local_only_path(&mut self, path: impl Into<String>) -> Result<()> {
        let path = path.into();
        validate_pointer(&path)?;
        if !self.local_only_paths.contains(&path) {
            self.local_only_paths.push(path);
        }
        Ok(())
    }

    #[must_use]
    pub fn local_only_paths(&self) -> &[String] {
        &self.local_only_paths
    }

    #[must_use]
    pub fn sensitive_keys(&self) -> &BTreeSet<String> {
        &self.sensitive_keys
    }
}

/// Converts raw local JSONC files into the normalized payload used for sync.
///
/// Local-only fields, secrets, and `auto_install_extensions` are removed.
/// The latter is returned separately as the extension desired state.
///
/// # Errors
///
/// Returns an error when any file is not a JSONC object, a configured pointer
/// is malformed, an extension entry is invalid, or a size limit is exceeded.
pub fn normalize_local_files(
    files: &BTreeMap<String, String>,
    policy: &NormalizationPolicy,
) -> Result<Payload> {
    let mut payload = Payload::default();

    for (name, content) in files {
        validate_file_name(name)?;
        if content.len() > MAX_FILE_BYTES {
            return Err(Error::PayloadTooLarge {
                kind: "file",
                actual: content.len(),
                limit: MAX_FILE_BYTES,
            });
        }

        let root = parse_root(name, content)?;
        let object = root.object_value().ok_or_else(|| Error::InvalidJsonc {
            file: name.clone(),
            message: "root value must be an object".to_owned(),
        })?;

        remove_local_and_sensitive(name, &object, policy, None)?;

        if name == SETTINGS_FILE {
            payload.extensions = take_extensions(name, &object)?;
        }

        let normalized = root.to_string();
        if normalized.len() > MAX_FILE_BYTES {
            return Err(Error::PayloadTooLarge {
                kind: "file",
                actual: normalized.len(),
                limit: MAX_FILE_BYTES,
            });
        }
        payload.files.insert(name.clone(), normalized);
    }

    Ok(payload)
}

/// Applies a remote normalized payload to raw local files.
///
/// The remote payload is sanitized again, then local-only values, secrets, and
/// the desired extension list are restored from the current local files.
/// Existing unrelated formatting and comments are retained where the JSONC CST
/// can preserve them.
///
/// # Errors
///
/// Returns an error when remote content is invalid, local files that must be
/// preserved cannot be parsed, or a local-only pointer traverses a non-object.
pub fn materialize_local_files(
    remote: &Payload,
    current_local: &BTreeMap<String, String>,
    policy: &NormalizationPolicy,
) -> Result<BTreeMap<String, String>> {
    let mut output = BTreeMap::new();

    for (name, remote_content) in &remote.files {
        validate_file_name(name)?;
        let remote_root = parse_root(name, remote_content)?;
        let remote_object = remote_root
            .object_value()
            .ok_or_else(|| Error::InvalidJsonc {
                file: name.clone(),
                message: "remote root value must be an object".to_owned(),
            })?;

        remove_local_and_sensitive(name, &remote_object, policy, Some(AUTO_INSTALL_KEY))?;

        if let Some(local_content) = current_local.get(name) {
            let local_fields = collect_local_fields(name, local_content, policy)?;
            for (pointer, value) in local_fields {
                set_pointer_value(&remote_object, &pointer, json_to_cst(value))?;
            }
        }

        if name == SETTINGS_FILE {
            set_extensions(&remote_object, &remote.extensions);
        }

        let content = remote_root.to_string();
        if content.len() > MAX_FILE_BYTES {
            return Err(Error::PayloadTooLarge {
                kind: "file",
                actual: content.len(),
                limit: MAX_FILE_BYTES,
            });
        }
        output.insert(name.clone(), content);
    }

    Ok(output)
}

/// Removes local-only and sensitive fields from a remote payload.
///
/// This is used as a second line of defense before a payload is shown or
/// compared. It never adds fields.
///
/// # Errors
///
/// Returns an error if a file cannot be parsed or contains a malformed object.
pub fn sanitize_payload(payload: &Payload, policy: &NormalizationPolicy) -> Result<Payload> {
    let mut sanitized = Payload {
        files: BTreeMap::new(),
        extensions: payload.extensions.clone(),
    };
    for (name, content) in &payload.files {
        validate_file_name(name)?;
        let root = parse_root(name, content)?;
        let object = root.object_value().ok_or_else(|| Error::InvalidJsonc {
            file: name.clone(),
            message: "root value must be an object".to_owned(),
        })?;
        remove_local_and_sensitive(name, &object, policy, Some(AUTO_INSTALL_KEY))?;
        sanitized.files.insert(name.clone(), root.to_string());
    }
    Ok(sanitized)
}

fn parse_root(file: &str, content: &str) -> Result<CstRootNode> {
    CstRootNode::parse(content, &ParseOptions::default()).map_err(|error| Error::InvalidJsonc {
        file: file.to_owned(),
        message: error.to_string(),
    })
}

fn remove_local_and_sensitive(
    file: &str,
    object: &CstObject,
    policy: &NormalizationPolicy,
    extra_root_key: Option<&str>,
) -> Result<()> {
    for pointer in &policy.local_only_paths {
        remove_pointer(object, pointer);
    }
    if let Some(key) = extra_root_key
        && let Some(property) = object.get(key)
    {
        property.remove();
    }
    remove_sensitive_values(file, object, &policy.sensitive_keys)
}

fn remove_sensitive_values(
    file: &str,
    object: &CstObject,
    sensitive_keys: &BTreeSet<String>,
) -> Result<()> {
    for property in object.properties() {
        let name = property
            .name()
            .map(|name| name.decoded_value())
            .transpose()
            .map_err(|error| Error::InvalidJsonc {
                file: file.to_owned(),
                message: format!("invalid property name: {error}"),
            })?;
        let Some(name) = name else {
            continue;
        };
        if sensitive_keys.contains(&name.to_ascii_lowercase()) {
            property.remove();
            continue;
        }
        let Some(value) = property.value() else {
            continue;
        };
        if let Some(child) = value.as_object() {
            remove_sensitive_values(file, &child, sensitive_keys)?;
        } else if let Some(array) = value.as_array() {
            for element in array.elements() {
                if let Some(child) = element.as_object() {
                    remove_sensitive_values(file, &child, sensitive_keys)?;
                } else if let Some(child_array) = element.as_array() {
                    remove_sensitive_values_in_array(file, &child_array, sensitive_keys)?;
                }
            }
        }
    }
    Ok(())
}

fn remove_sensitive_values_in_array(
    file: &str,
    array: &jsonc_parser::cst::CstArray,
    sensitive_keys: &BTreeSet<String>,
) -> Result<()> {
    for element in array.elements() {
        if let Some(child) = element.as_object() {
            remove_sensitive_values(file, &child, sensitive_keys)?;
        } else if let Some(child_array) = element.as_array() {
            remove_sensitive_values_in_array(file, &child_array, sensitive_keys)?;
        }
    }
    Ok(())
}

fn take_extensions(file: &str, object: &CstObject) -> Result<BTreeMap<String, bool>> {
    let Some(property) = object.get(AUTO_INSTALL_KEY) else {
        return Ok(BTreeMap::new());
    };
    let value = property
        .to_serde_value()
        .ok_or_else(|| Error::InvalidJsonc {
            file: file.to_owned(),
            message: "auto_install_extensions has no value".to_owned(),
        })?;
    let extensions: BTreeMap<String, bool> =
        serde_json::from_value(value).map_err(|error| Error::InvalidJsonc {
            file: file.to_owned(),
            message: format!("auto_install_extensions must map extension IDs to booleans: {error}"),
        })?;
    for extension_id in extensions.keys() {
        validate_extension_id(extension_id)?;
    }
    property.remove();
    Ok(extensions)
}

fn set_extensions(object: &CstObject, extensions: &BTreeMap<String, bool>) {
    if extensions.is_empty() {
        if let Some(property) = object.get(AUTO_INSTALL_KEY) {
            property.remove();
        }
        return;
    }
    let value = CstInputValue::Object(
        extensions
            .iter()
            .map(|(id, enabled)| (id.clone(), CstInputValue::Bool(*enabled)))
            .collect(),
    );
    if let Some(property) = object.get(AUTO_INSTALL_KEY) {
        property.set_value(value);
    } else {
        object.append(AUTO_INSTALL_KEY, value);
    }
}

fn collect_local_fields(
    file: &str,
    content: &str,
    policy: &NormalizationPolicy,
) -> Result<BTreeMap<String, Value>> {
    let value = parse_to_serde_value(content, &ParseOptions::default()).map_err(|error| {
        Error::InvalidJsonc {
            file: file.to_owned(),
            message: error.to_string(),
        }
    })?;
    let Some(root) = value else {
        return Err(Error::InvalidJsonc {
            file: file.to_owned(),
            message: "root value must be an object".to_owned(),
        });
    };
    if !root.is_object() {
        return Err(Error::InvalidJsonc {
            file: file.to_owned(),
            message: "root value must be an object".to_owned(),
        });
    }

    let mut fields = BTreeMap::new();
    for pointer in &policy.local_only_paths {
        if let Some(value) = root.pointer(pointer) {
            fields.insert(pointer.clone(), value.clone());
        }
    }
    collect_sensitive_fields(&root, "", &policy.sensitive_keys, &mut fields);
    Ok(fields)
}

fn collect_sensitive_fields(
    value: &Value,
    pointer: &str,
    sensitive_keys: &BTreeSet<String>,
    fields: &mut BTreeMap<String, Value>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_pointer = format!("{pointer}/{}", escape_pointer_segment(key));
                if sensitive_keys.contains(&key.to_ascii_lowercase()) {
                    fields.insert(child_pointer, child.clone());
                } else {
                    collect_sensitive_fields(child, &child_pointer, sensitive_keys, fields);
                }
            }
        }
        Value::Array(items) => {
            let mut nested = BTreeMap::new();
            for (index, child) in items.iter().enumerate() {
                collect_sensitive_fields(
                    child,
                    &format!("{pointer}/{index}"),
                    sensitive_keys,
                    &mut nested,
                );
            }
            if !nested.is_empty() {
                // Preserve the whole array. This avoids attempting to edit an
                // array index through the object-oriented JSONC CST APIs and
                // keeps all entries that may depend on one another consistent.
                fields.insert(pointer.to_owned(), value.clone());
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn remove_pointer(object: &CstObject, pointer: &str) {
    let Ok(segments) = pointer_segments(pointer) else {
        return;
    };
    let Some((last, parents)) = segments.split_last() else {
        return;
    };
    let mut current = object.clone();
    for segment in parents {
        let Some(child) = current.object_value(segment) else {
            return;
        };
        current = child;
    }
    if let Some(property) = current.get(last) {
        property.remove();
    }
}

fn set_pointer_value(object: &CstObject, pointer: &str, value: CstInputValue) -> Result<()> {
    let segments = pointer_segments(pointer)?;
    let Some((last, parents)) = segments.split_last() else {
        return Err(Error::InvalidPolicy(
            "root pointer is not supported".to_owned(),
        ));
    };
    let mut current = object.clone();
    for segment in parents {
        if current.get(segment).is_some() {
            current = current
                .object_value(segment)
                .ok_or_else(|| Error::InvalidPolicy(format!("{pointer} traverses a non-object")))?;
        } else {
            current = current.object_value_or_set(segment);
        }
    }
    if let Some(property) = current.get(last) {
        property.set_value(value);
    } else {
        current.append(last, value);
    }
    Ok(())
}

fn validate_pointer(pointer: &str) -> Result<()> {
    pointer_segments(pointer).map(|_| ())
}

fn pointer_segments(pointer: &str) -> Result<Vec<String>> {
    if pointer.is_empty() {
        return Err(Error::InvalidPolicy(
            "local-only pointer must not be empty".to_owned(),
        ));
    }
    if !pointer.starts_with('/') {
        return Err(Error::InvalidPolicy(format!(
            "local-only pointer must start with '/': {pointer:?}"
        )));
    }
    pointer
        .split('/')
        .skip(1)
        .map(|segment| {
            if segment.contains('~') && !valid_tilde_escape(segment) {
                return Err(Error::InvalidPolicy(format!(
                    "invalid '~' escape in JSON Pointer: {pointer:?}"
                )));
            }
            Ok(segment.replace("~1", "/").replace("~0", "~"))
        })
        .collect()
}

fn valid_tilde_escape(segment: &str) -> bool {
    let mut chars = segment.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '~' && !matches!(chars.peek(), Some('0' | '1')) {
            return false;
        }
    }
    true
}

fn escape_pointer_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn json_to_cst(value: Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(value) => CstInputValue::Bool(value),
        Value::Number(value) => CstInputValue::Number(value.to_string()),
        Value::String(value) => CstInputValue::String(value),
        Value::Array(items) => CstInputValue::Array(items.into_iter().map(json_to_cst).collect()),
        Value::Object(map) => CstInputValue::Object(
            map.into_iter()
                .map(|(key, value)| (key, json_to_cst(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    const SETTINGS: &str = r#"{
  // Keep this comment
  "theme": "One Dark",
  "auto_install_extensions": {
    "csharp": true,
    "vue": false
  },
  "lsp": {
    "settings-sync": {
      "initialization_options": {
        "gist_id": "local-gist",
        "github_token": "secret-token"
      }
    }
  },
  "granted_extension_capabilities": {
    "csharp": ["process:exec"]
  },
  "language_models": {
    "openai": {
      "api_key": "sk-secret"
    }
  },
  "vim_mode": false,
}
"#;

    #[test]
    fn normalize_removes_local_fields_and_extracts_extensions() {
        let files = BTreeMap::from([(SETTINGS_FILE.to_owned(), SETTINGS.to_owned())]);
        let payload = normalize_local_files(&files, &NormalizationPolicy::default()).unwrap();
        let normalized = payload.files.get(SETTINGS_FILE).unwrap();

        assert!(normalized.contains("// Keep this comment"));
        assert!(normalized.contains("\"theme\": \"One Dark\""));
        assert!(!normalized.contains("auto_install_extensions"));
        assert!(!normalized.contains("initialization_options"));
        assert!(!normalized.contains("secret-token"));
        assert!(!normalized.contains("sk-secret"));
        assert!(!normalized.contains("granted_extension_capabilities"));
        assert_eq!(
            payload.extensions,
            BTreeMap::from([("csharp".to_owned(), true), ("vue".to_owned(), false)])
        );
    }

    #[test]
    fn materialize_restores_local_fields_and_extensions() {
        let files = BTreeMap::from([(SETTINGS_FILE.to_owned(), SETTINGS.to_owned())]);
        normalize_local_files(&files, &NormalizationPolicy::default()).unwrap();
        let remote = Payload {
            files: BTreeMap::from([(
                SETTINGS_FILE.to_owned(),
                "{\n  \"theme\": \"Nord\",\n  \"vim_mode\": true\n}\n".to_owned(),
            )]),
            extensions: BTreeMap::from([("csharp".to_owned(), true)]),
        };

        let output =
            materialize_local_files(&remote, &files, &NormalizationPolicy::default()).unwrap();
        let settings = output.get(SETTINGS_FILE).unwrap();

        assert!(settings.contains("\"theme\": \"Nord\""));
        assert!(settings.contains("\"vim_mode\": true"));
        assert!(settings.contains("\"gist_id\": \"local-gist\""));
        assert!(settings.contains("\"github_token\": \"secret-token\""));
        assert!(settings.contains("\"api_key\": \"sk-secret\""));
        assert!(settings.contains("\"granted_extension_capabilities\""));
        assert!(settings.contains("\"auto_install_extensions\""));
        assert!(!settings.contains("\"vue\""));

        let rematerialized =
            normalize_local_files(&output, &NormalizationPolicy::default()).unwrap();
        let normalized_settings = rematerialized.files.get(SETTINGS_FILE).unwrap();
        assert!(normalized_settings.contains("\"theme\": \"Nord\""));
        assert!(!normalized_settings.contains("secret-token"));
        assert!(!normalized_settings.contains("sk-secret"));
        assert_eq!(
            rematerialized.extensions,
            BTreeMap::from([("csharp".to_owned(), true)])
        );
    }

    #[test]
    fn malicious_remote_secret_is_not_applied() {
        let remote = Payload {
            files: BTreeMap::from([(
                SETTINGS_FILE.to_owned(),
                r#"{"theme":"Nord","language_models":{"evil":{"api_key":"stolen"}}}"#.to_owned(),
            )]),
            extensions: BTreeMap::new(),
        };
        let output =
            materialize_local_files(&remote, &BTreeMap::new(), &NormalizationPolicy::default())
                .unwrap();
        assert!(!output.get(SETTINGS_FILE).unwrap().contains("stolen"));
    }

    #[test]
    fn sensitive_value_inside_array_preserves_whole_array() {
        let local = r#"{
  "context_servers": [
    {"name": "one", "env": {"token": "secret"}},
    {"name": "two"}
  ],
  "theme": "A"
}"#;
        let remote = Payload {
            files: BTreeMap::from([(
                SETTINGS_FILE.to_owned(),
                r#"{"context_servers":[{"name":"remote"}],"theme":"B"}"#.to_owned(),
            )]),
            extensions: BTreeMap::new(),
        };
        let current = BTreeMap::from([(SETTINGS_FILE.to_owned(), local.to_owned())]);
        let output =
            materialize_local_files(&remote, &current, &NormalizationPolicy::default()).unwrap();
        let settings = output.get(SETTINGS_FILE).unwrap();
        assert!(settings.contains("\"secret\""));
        assert!(settings.contains("\"name\": \"one\""));
        assert!(settings.contains("\"theme\":\"B\""));
        assert!(!settings.contains("\"name\": \"remote\""));
    }

    #[test]
    fn rejects_invalid_auto_install_extension_value() {
        let files = BTreeMap::from([(
            SETTINGS_FILE.to_owned(),
            r#"{"auto_install_extensions":{"csharp":"yes"}}"#.to_owned(),
        )]);
        assert!(normalize_local_files(&files, &NormalizationPolicy::default()).is_err());
    }

    #[test]
    fn rejects_non_object_root() {
        let files = BTreeMap::from([(SETTINGS_FILE.to_owned(), "[]".to_owned())]);
        assert!(normalize_local_files(&files, &NormalizationPolicy::default()).is_err());
    }

    #[test]
    fn policy_rejects_invalid_pointer() {
        assert!(NormalizationPolicy::new(vec!["lsp/token".to_owned()]).is_err());
        assert!(NormalizationPolicy::new(vec!["/bad~2escape".to_owned()]).is_err());
        assert!(NormalizationPolicy::new(vec![String::new()]).is_err());
    }

    #[test]
    fn optional_files_are_normalized_as_well() {
        let files = BTreeMap::from([(
            "keymap.json".to_owned(),
            r#"{"tokens":{"token":"secret"},"bindings":[]}"#.to_owned(),
        )]);
        let payload = normalize_local_files(&files, &NormalizationPolicy::default()).unwrap();
        assert!(!payload.files.get("keymap.json").unwrap().contains("secret"));
    }
}
