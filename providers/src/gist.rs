use async_trait::async_trait;
use common::backend::{
    BackendCapabilities, BackendError, RemoteSnapshot, RemoteVersion, SyncBackend, validate_remote,
};
use common::model::{MAX_FILE_BYTES, SUPPORTED_FILES, Snapshot};
use octocrab::models::gists::{Gist, GistFile};
use octocrab::{Error as OctocrabError, GitHubError};

pub const GIST_SNAPSHOT_FILE: &str = "zed-settings-sync.json";
const README_FILE: &str = "README.md";

pub struct GistBackend {
    client: octocrab::Octocrab,
    gist_id: String,
    token: String,
    http: reqwest::Client,
}

impl GistBackend {
    /// Creates a Gist backend for an existing Gist.
    ///
    /// # Errors
    ///
    /// Returns an error if the GitHub client cannot be configured.
    pub fn new(gist_id: impl Into<String>, token: impl Into<String>) -> Result<Self, BackendError> {
        let token = token.into();
        let gist_id = gist_id.into();
        if gist_id.trim().is_empty() {
            return Err(BackendError::NotConfigured);
        }
        if token.trim().is_empty() {
            return Err(BackendError::NotConfigured);
        }
        let client = octocrab::Octocrab::builder()
            .personal_token(token.clone())
            .build()
            .map_err(map_octocrab_error)?;
        let http = reqwest::Client::builder()
            .user_agent("zed-settings-sync/0.1")
            .build()
            .map_err(map_reqwest_error)?;
        Ok(Self {
            client,
            gist_id,
            token,
            http,
        })
    }

    async fn get_gist(&self) -> Result<Gist, BackendError> {
        self.client
            .gists()
            .get(&self.gist_id)
            .await
            .map_err(map_octocrab_error)
    }

    async fn read_snapshot(&self) -> Result<Option<RemoteSnapshot>, BackendError> {
        let gist = match self.get_gist().await {
            Ok(gist) => gist,
            Err(BackendError::NotFound) => return Err(BackendError::NotFound),
            Err(error) => return Err(error),
        };
        let Some(file) = gist.files.get(GIST_SNAPSHOT_FILE) else {
            return Ok(None);
        };
        let content = self.file_content(file).await?;
        let bytes = content.as_bytes();
        let snapshot = Snapshot::from_json_bytes(bytes)
            .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;
        validate_remote(snapshot, file_version(&content, file.size)).map(Some)
    }

    /// Reads supported JSONC files from the legacy per-file Gist layout.
    ///
    /// The `zed-settings-sync.json` snapshot and unrelated files are ignored.
    ///
    /// # Errors
    ///
    /// Returns an error if the Gist cannot be read, a truncated file cannot be
    /// fetched through its raw URL, or a file exceeds the supported limit.
    pub async fn fetch_legacy_files(
        &self,
    ) -> Result<std::collections::BTreeMap<String, String>, BackendError> {
        let gist = self.get_gist().await?;
        let mut files = std::collections::BTreeMap::new();
        for (name, file) in &gist.files {
            if !SUPPORTED_FILES.contains(&name.as_str()) {
                continue;
            }
            let content = self.file_content(file).await?;
            if content.len() > MAX_FILE_BYTES {
                return Err(BackendError::InvalidPayload(format!(
                    "legacy file {name} exceeds the size limit"
                )));
            }
            files.insert(name.clone(), content);
        }
        Ok(files)
    }

    async fn file_content(&self, file: &GistFile) -> Result<String, BackendError> {
        if file.truncated == Some(true) {
            let response = self
                .http
                .get(file.raw_url.as_str())
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(map_reqwest_error)?;
            let response = ensure_success(response, false).await?;
            return response.text().await.map_err(map_reqwest_error);
        }
        file.content
            .clone()
            .ok_or_else(|| BackendError::InvalidPayload("Gist snapshot file is empty".to_owned()))
    }

    /// Creates a new secret Gist with a placeholder README.
    ///
    /// The snapshot file is intentionally absent so that the first sync can
    /// validate and upload the local initial state.
    ///
    /// # Errors
    ///
    /// Returns an error if the Gist cannot be created.
    pub async fn create_secret_gist(
        token: impl Into<String>,
        description: impl Into<String>,
    ) -> Result<String, BackendError> {
        let token = token.into();
        if token.trim().is_empty() {
            return Err(BackendError::NotConfigured);
        }
        let client = octocrab::Octocrab::builder()
            .personal_token(token)
            .build()
            .map_err(map_octocrab_error)?;
        let gist = client
            .gists()
            .create()
            .description(description.into())
            .public(false)
            .file(
                README_FILE,
                "Managed by zed-settings-sync. The snapshot file is created after the first sync.\n",
            )
            .send()
            .await
            .map_err(map_octocrab_error)?;
        Ok(gist.id)
    }
}

#[async_trait]
impl SyncBackend for GistBackend {
    async fn check(&self) -> Result<BackendCapabilities, BackendError> {
        self.get_gist().await?;
        Ok(BackendCapabilities {
            conditional_write: false,
            remote_history: true,
        })
    }

    async fn read(&self) -> Result<Option<RemoteSnapshot>, BackendError> {
        self.read_snapshot().await
    }

    async fn write(
        &self,
        expected: Option<&RemoteVersion>,
        snapshot: &Snapshot,
    ) -> Result<RemoteSnapshot, BackendError> {
        let bytes = snapshot
            .to_json_bytes()
            .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;
        let content = String::from_utf8(bytes)
            .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;

        let current = self.read_snapshot().await?;
        match (&current, expected) {
            (None, None) | (Some(_), Some(_)) => {}
            (None, Some(version)) => {
                return Err(BackendError::Conflict(format!(
                    "expected {}, but the snapshot file does not exist",
                    version.0
                )));
            }
            (Some(current), None) => {
                return Err(BackendError::Conflict(format!(
                    "expected no snapshot, but found {}",
                    current.version.0
                )));
            }
        }
        if let (Some(current), Some(expected)) = (&current, expected)
            && &current.version != expected
        {
            return Err(BackendError::Conflict(format!(
                "expected {}, found {}",
                expected.0, current.version.0
            )));
        }

        self.client
            .gists()
            .update(&self.gist_id)
            .file(GIST_SNAPSHOT_FILE)
            .with_content(content)
            .send()
            .await
            .map_err(map_octocrab_error)?;

        // Gist has no conditional update primitive. A read-after-write at least
        // detects an overwrite that happened before our verification request.
        let written = self.read_snapshot().await?.ok_or_else(|| {
            BackendError::InvalidPayload("Gist snapshot disappeared after write".to_owned())
        })?;
        if written.snapshot.revision != snapshot.revision {
            return Err(BackendError::Conflict(format!(
                "snapshot revision changed after write: expected {}, found {}",
                snapshot.revision, written.snapshot.revision
            )));
        }
        if written.snapshot.to_payload() != snapshot.to_payload() {
            return Err(BackendError::InvalidPayload(
                "Gist persisted a different snapshot payload".to_owned(),
            ));
        }
        Ok(written)
    }
}

fn file_version(content: &str, size: u64) -> String {
    format!("gist:{size}:{}", common::sha256_hex(content.as_bytes()))
}

async fn ensure_success(
    response: reqwest::Response,
    not_found_is_empty: bool,
) -> Result<reqwest::Response, BackendError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if not_found_is_empty && status == reqwest::StatusCode::NOT_FOUND {
        return Err(BackendError::NotFound);
    }
    Err(map_status(status, None))
}

fn map_octocrab_error(error: OctocrabError) -> BackendError {
    match error {
        OctocrabError::GitHub { source, .. } => map_github_error(&source),
        OctocrabError::UriParse { .. } | OctocrabError::Uri { .. } => BackendError::NotConfigured,
        OctocrabError::Installation { .. } => {
            BackendError::Unsupported("GitHub App installation is not supported".to_owned())
        }
        OctocrabError::Http { source, .. } => BackendError::Transport(source.to_string()),
        OctocrabError::Hyper { source, .. } => BackendError::Transport(source.to_string()),
        OctocrabError::Service { source, .. } | OctocrabError::Other { source, .. } => {
            BackendError::Transport(source.to_string())
        }
        OctocrabError::Encoder { source, .. } => BackendError::Transport(source.to_string()),
        OctocrabError::InvalidUtf8 { source, .. } => {
            BackendError::InvalidPayload(source.to_string())
        }
        OctocrabError::Serde { source, .. } => BackendError::InvalidPayload(source.to_string()),
        OctocrabError::Json { source, .. } => BackendError::InvalidPayload(source.to_string()),
        OctocrabError::SerdeUrlEncoded { source, .. } => {
            BackendError::InvalidPayload(source.to_string())
        }
        OctocrabError::InvalidHeaderValue { .. } | OctocrabError::JWT { .. } => {
            BackendError::Unauthorized
        }
        _ => BackendError::Transport("unrecognized GitHub client error".to_owned()),
    }
}

fn map_github_error(error: &GitHubError) -> BackendError {
    match error.status_code.as_u16() {
        401 => BackendError::Unauthorized,
        403 => BackendError::Forbidden,
        404 => BackendError::NotFound,
        409 => BackendError::Conflict(error.message.clone()),
        412 => BackendError::Conflict(error.message.clone()),
        429 | 503 => BackendError::RateLimited {
            retry_after_seconds: None,
        },
        _ => BackendError::Transport(format!(
            "GitHub API returned {}: {}",
            error.status_code, error.message
        )),
    }
}

pub(crate) fn map_reqwest_error(error: reqwest::Error) -> BackendError {
    if error.is_timeout() {
        BackendError::Timeout("request timed out".to_owned())
    } else if error.is_connect() {
        BackendError::Offline("connection failed".to_owned())
    } else if error.is_status() {
        error.status().map_or_else(
            || BackendError::Transport(error.to_string()),
            |status| map_status(status, None),
        )
    } else {
        BackendError::Transport(error.to_string())
    }
}

pub(crate) fn map_status(
    status: reqwest::StatusCode,
    retry_after_seconds: Option<u64>,
) -> BackendError {
    match status.as_u16() {
        401 => BackendError::Unauthorized,
        403 => BackendError::Forbidden,
        404 => BackendError::NotFound,
        409 | 412 | 423 => BackendError::Conflict(format!("remote returned {status}")),
        429 => BackendError::RateLimited {
            retry_after_seconds,
        },
        507 => BackendError::StorageFull,
        _ => BackendError::Transport(format!("remote returned {status}")),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use common::model::Payload;
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn constructor_rejects_missing_credentials() {
        assert!(matches!(
            GistBackend::new("", "token"),
            Err(BackendError::NotConfigured)
        ));
        assert!(matches!(
            GistBackend::new("gist", ""),
            Err(BackendError::NotConfigured)
        ));
    }

    #[test]
    fn file_version_changes_with_content() {
        let payload = Payload {
            files: BTreeMap::from([("settings.json".to_owned(), "{}".to_owned())]),
            extensions: BTreeMap::new(),
        };
        let snapshot = Snapshot::from_payload("device", None, &payload).unwrap();
        let bytes = snapshot.to_json_bytes().unwrap();
        let content = String::from_utf8(bytes.clone()).unwrap();
        let size = u64::try_from(bytes.len()).unwrap();
        let first = file_version(&content, size);
        let second = file_version(&format!("{content} "), size);
        assert!(first.starts_with("gist:"));
        assert_ne!(first, second);
    }
}
