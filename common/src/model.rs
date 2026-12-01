use std::collections::{BTreeMap, BTreeSet};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{Error, Result};

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_SNAPSHOT_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_EXTENSIONS: usize = 1000;
pub const SETTINGS_FILE: &str = "settings.json";
pub const OPTIONAL_FILES: [&str; 3] = ["debug.json", "keymap.json", "tasks.json"];
pub const SUPPORTED_FILES: [&str; 4] = ["debug.json", "keymap.json", "settings.json", "tasks.json"];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotFile {
    pub media_type: String,
    pub sha256: String,
    pub content: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema_version: u32,
    pub revision: String,
    pub base_revision: Option<String>,
    pub created_at: String,
    pub device_id: String,
    #[serde(default)]
    pub files: BTreeMap<String, SnapshotFile>,
    #[serde(default)]
    pub extensions: BTreeMap<String, bool>,
}

/// The normalized user data that participates in a three-way merge.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub extensions: BTreeMap<String, bool>,
}

impl Payload {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.extensions.is_empty()
    }
}

impl Snapshot {
    /// Builds a new revision from normalized payload.
    ///
    /// # Errors
    ///
    /// Returns an error if a logical file name, extension identifier, or
    /// payload size is invalid.
    pub fn from_payload(
        device_id: impl Into<String>,
        base_revision: Option<String>,
        payload: &Payload,
    ) -> Result<Self> {
        let device_id = device_id.into();
        validate_device_id(&device_id)?;
        if let Some(revision) = &base_revision {
            validate_revision(revision)?;
        }

        let mut files = BTreeMap::new();
        for (name, content) in &payload.files {
            validate_file_name(name)?;
            if content.len() > MAX_FILE_BYTES {
                return Err(Error::PayloadTooLarge {
                    kind: "file",
                    actual: content.len(),
                    limit: MAX_FILE_BYTES,
                });
            }
            files.insert(
                name.clone(),
                SnapshotFile {
                    media_type: "application/jsonc".to_owned(),
                    sha256: sha256_hex(content.as_bytes()),
                    content: content.clone(),
                },
            );
        }

        for extension_id in payload.extensions.keys() {
            validate_extension_id(extension_id)?;
        }
        if payload.extensions.len() > MAX_EXTENSIONS {
            return Err(Error::PayloadTooLarge {
                kind: "extension list",
                actual: payload.extensions.len(),
                limit: MAX_EXTENSIONS,
            });
        }

        let snapshot = Self {
            schema_version: SCHEMA_VERSION,
            revision: Uuid::new_v4().to_string(),
            base_revision,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            device_id,
            files,
            extensions: payload.extensions.clone(),
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    #[must_use]
    pub fn to_payload(&self) -> Payload {
        Payload {
            files: self
                .files
                .iter()
                .map(|(name, file)| (name.clone(), file.content.clone()))
                .collect(),
            extensions: self.extensions.clone(),
        }
    }

    /// Validates all invariants that must hold for a trusted local snapshot.
    ///
    /// # Errors
    ///
    /// Returns an error for an unsupported schema, malformed identifiers,
    /// unsupported file names, digest mismatch, or size overflow.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::UnsupportedSchema(self.schema_version));
        }
        validate_revision(&self.revision)?;
        if let Some(base_revision) = &self.base_revision {
            validate_revision(base_revision)?;
            if base_revision == &self.revision {
                return Err(Error::InvalidSnapshot(
                    "base_revision must differ from revision".to_owned(),
                ));
            }
        }
        validate_device_id(&self.device_id)?;
        if self.created_at.is_empty() || self.created_at.len() > 64 {
            return Err(Error::InvalidSnapshot(
                "created_at is empty or too long".to_owned(),
            ));
        }
        if self.files.len() > SUPPORTED_FILES.len() {
            return Err(Error::InvalidSnapshot(
                "snapshot contains too many logical files".to_owned(),
            ));
        }
        for (name, file) in &self.files {
            validate_file_name(name)?;
            if file.media_type != "application/jsonc" {
                return Err(Error::InvalidSnapshot(format!(
                    "unsupported media type for {name}: {}",
                    file.media_type
                )));
            }
            if file.content.len() > MAX_FILE_BYTES {
                return Err(Error::PayloadTooLarge {
                    kind: "file",
                    actual: file.content.len(),
                    limit: MAX_FILE_BYTES,
                });
            }
            let actual_digest = sha256_hex(file.content.as_bytes());
            if file.sha256 != actual_digest {
                return Err(Error::InvalidSnapshot(format!(
                    "sha256 mismatch for {name}"
                )));
            }
        }
        if self.extensions.len() > MAX_EXTENSIONS {
            return Err(Error::PayloadTooLarge {
                kind: "extension list",
                actual: self.extensions.len(),
                limit: MAX_EXTENSIONS,
            });
        }
        for extension_id in self.extensions.keys() {
            validate_extension_id(extension_id)?;
        }

        let serialized_len = serde_json::to_vec(self)?.len();
        if serialized_len > MAX_SNAPSHOT_BYTES {
            return Err(Error::PayloadTooLarge {
                kind: "snapshot",
                actual: serialized_len,
                limit: MAX_SNAPSHOT_BYTES,
            });
        }
        Ok(())
    }

    /// Serializes and validates a snapshot before it is uploaded.
    ///
    /// # Errors
    ///
    /// Returns an error if the snapshot is invalid or exceeds the remote limit.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>> {
        self.validate()?;
        Ok(serde_json::to_vec(self)?)
    }

    /// Parses and validates an untrusted remote snapshot.
    ///
    /// # Errors
    ///
    /// Returns an error if the remote payload exceeds the size limit, is not
    /// valid JSON, or violates snapshot invariants.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::PayloadTooLarge {
                kind: "snapshot",
                actual: bytes.len(),
                limit: MAX_SNAPSHOT_BYTES,
            });
        }
        let snapshot: Self = serde_json::from_slice(bytes)?;
        snapshot.validate()?;
        Ok(snapshot)
    }
}

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// # Errors
///
/// Returns an error when a logical file name is not in the allowlist.
pub fn validate_file_name(name: &str) -> Result<()> {
    if SUPPORTED_FILES.contains(&name) {
        Ok(())
    } else {
        Err(Error::InvalidSnapshot(format!(
            "unsupported logical file name: {name:?}"
        )))
    }
}

/// # Errors
///
/// Returns an error for empty, overly long, or non-ASCII extension IDs.
pub fn validate_extension_id(extension_id: &str) -> Result<()> {
    let valid = !extension_id.is_empty()
        && extension_id.len() <= 128
        && extension_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidExtensionId(extension_id.to_owned()))
    }
}

fn validate_revision(revision: &str) -> Result<()> {
    if revision.is_empty() || revision.len() > 128 || !revision.is_ascii() {
        return Err(Error::InvalidSnapshot("invalid revision".to_owned()));
    }
    Ok(())
}

fn validate_device_id(device_id: &str) -> Result<()> {
    if device_id.is_empty() || device_id.len() > 128 || !device_id.is_ascii() {
        return Err(Error::InvalidSnapshot("invalid device_id".to_owned()));
    }
    Ok(())
}

/// Returns all supported logical file names in stable order.
#[must_use]
pub fn supported_file_names() -> BTreeSet<&'static str> {
    SUPPORTED_FILES.into_iter().collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn payload() -> Payload {
        Payload {
            files: BTreeMap::from([(
                SETTINGS_FILE.to_owned(),
                "{\n  \"vim_mode\": false\n}\n".to_owned(),
            )]),
            extensions: BTreeMap::from([("csharp".to_owned(), true)]),
        }
    }

    #[test]
    fn snapshot_round_trip_validates_digest() {
        let snapshot = Snapshot::from_payload("device-a", None, &payload()).unwrap();
        let bytes = snapshot.to_json_bytes().unwrap();
        let decoded = Snapshot::from_json_bytes(&bytes).unwrap();
        assert_eq!(snapshot, decoded);
        assert_eq!(decoded.to_payload(), payload());
    }

    #[test]
    fn rejects_digest_mismatch() {
        let mut snapshot = Snapshot::from_payload("device-a", None, &payload()).unwrap();
        snapshot
            .files
            .get_mut(SETTINGS_FILE)
            .unwrap()
            .content
            .push('\n');
        assert!(matches!(
            snapshot.validate(),
            Err(Error::InvalidSnapshot(message)) if message.contains("sha256")
        ));
    }

    #[test]
    fn rejects_unknown_logical_file() {
        let mut invalid = payload();
        invalid
            .files
            .insert("../settings.json".to_owned(), "{}".to_owned());
        assert!(Snapshot::from_payload("device-a", None, &invalid).is_err());
    }

    #[test]
    fn rejects_unknown_schema() {
        let mut snapshot = Snapshot::from_payload("device-a", None, &payload()).unwrap();
        snapshot.schema_version = 99;
        assert!(matches!(
            snapshot.validate(),
            Err(Error::UnsupportedSchema(99))
        ));
    }

    #[test]
    fn rejects_invalid_base_revision() {
        assert!(Snapshot::from_payload("device-a", Some(String::new()), &payload()).is_err());
    }
}
