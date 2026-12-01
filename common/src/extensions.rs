use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use jsonc_parser::cst::{CstInputValue, CstRootNode};
use jsonc_parser::{ParseOptions, parse_to_serde_value};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::model::validate_extension_id;

const AUTO_INSTALL_KEY: &str = "auto_install_extensions";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledExtension {
    pub id: String,
    pub version: String,
    pub dev: bool,
}

#[derive(Debug, Deserialize)]
struct ExtensionIndex {
    #[serde(default)]
    extensions: BTreeMap<String, ExtensionIndexEntry>,
}

#[derive(Debug, Deserialize)]
struct ExtensionIndexEntry {
    manifest: ExtensionManifest,
    #[serde(default)]
    dev: bool,
}

#[derive(Debug, Deserialize)]
struct ExtensionManifest {
    #[serde(default)]
    version: String,
}

/// Reads installed extensions from Zed's local extension index.
///
/// # Errors
///
/// Returns an error if the index exists but cannot be read or parsed.
pub fn read_installed_extensions(zed_data_dir: &Path) -> Result<Vec<InstalledExtension>> {
    let path = zed_data_dir.join("extensions/index.json");
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::io(path, error)),
    };
    let index: ExtensionIndex = serde_json::from_str(&content)
        .map_err(|error| Error::Config(format!("invalid extension index: {error}")))?;
    let mut extensions: Vec<InstalledExtension> = index
        .extensions
        .into_iter()
        .map(|(id, entry)| InstalledExtension {
            id,
            version: entry.manifest.version,
            dev: entry.dev,
        })
        .collect();
    extensions.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(extensions)
}

/// Reads the desired `auto_install_extensions` map from Zed settings.
///
/// # Errors
///
/// Returns an error for invalid JSONC, a non-object map, or invalid IDs.
pub fn read_desired_extensions(settings_path: &Path) -> Result<BTreeMap<String, bool>> {
    let content = match fs::read_to_string(settings_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(Error::io(settings_path, error)),
    };
    desired_from_settings(&content)
}

fn desired_from_settings(content: &str) -> Result<BTreeMap<String, bool>> {
    let value = parse_to_serde_value(content, &ParseOptions::default())
        .map_err(|error| Error::Config(format!("invalid Zed settings JSONC: {error}")))?;
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let Some(desired) = value.get(AUTO_INSTALL_KEY) else {
        return Ok(BTreeMap::new());
    };
    let desired: BTreeMap<String, bool> = serde_json::from_value(desired.clone())
        .map_err(|error| Error::Config(format!("invalid {AUTO_INSTALL_KEY}: {error}")))?;
    for id in desired.keys() {
        validate_extension_id(id)?;
    }
    Ok(desired)
}

/// Writes the desired extension map into Zed settings while preserving other
/// JSONC content.
///
/// # Errors
///
/// Returns an error for invalid IDs, invalid existing JSONC, or write failure.
pub fn write_desired_extensions(
    settings_path: &Path,
    desired: &BTreeMap<String, bool>,
) -> Result<()> {
    for id in desired.keys() {
        validate_extension_id(id)?;
    }
    let content = match fs::read_to_string(settings_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "{\n}\n".to_owned(),
        Err(error) => return Err(Error::io(settings_path, error)),
    };
    let root = CstRootNode::parse(&content, &ParseOptions::default())
        .map_err(|error| Error::Config(format!("invalid Zed settings JSONC: {error}")))?;
    let object = root.object_value_or_set();
    if desired.is_empty() {
        if let Some(property) = object.get(AUTO_INSTALL_KEY) {
            property.remove();
        }
    } else {
        let value = CstInputValue::Object(
            desired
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
    crate::state::atomic_write(settings_path, root.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn reads_installed_and_desired_extensions() {
        let temp = tempdir().unwrap();
        let extension_dir = temp.path().join("extensions");
        fs::create_dir_all(&extension_dir).unwrap();
        fs::write(
            extension_dir.join("index.json"),
            r#"{"extensions":{"csharp":{"manifest":{"version":"1.2.3"},"dev":false},"local":{"manifest":{"version":"0.1.0"},"dev":true}}}"#,
        )
        .unwrap();
        let installed = read_installed_extensions(temp.path()).unwrap();
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[0].id, "csharp");
        assert!(installed[1].dev);

        let settings = temp.path().join("settings.json");
        fs::write(
            &settings,
            r#"{
              // keep
              "auto_install_extensions": {"csharp": true},
              "theme": "One Dark"
            }"#,
        )
        .unwrap();
        let desired = read_desired_extensions(&settings).unwrap();
        assert_eq!(desired, BTreeMap::from([("csharp".to_owned(), true)]));

        write_desired_extensions(
            &settings,
            &BTreeMap::from([("csharp".to_owned(), true), ("vue".to_owned(), true)]),
        )
        .unwrap();
        let content = fs::read_to_string(&settings).unwrap();
        assert!(content.contains("// keep"));
        assert_eq!(read_desired_extensions(&settings).unwrap().len(), 2);
    }

    #[test]
    fn missing_index_and_settings_are_empty() {
        let temp = tempdir().unwrap();
        assert!(read_installed_extensions(temp.path()).unwrap().is_empty());
        assert!(
            read_desired_extensions(&temp.path().join("settings.json"))
                .unwrap()
                .is_empty()
        );
    }
}
