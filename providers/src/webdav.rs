use async_trait::async_trait;
use common::backend::{
    BackendCapabilities, BackendError, RemoteSnapshot, RemoteVersion, SyncBackend, validate_remote,
};
use common::model::Snapshot;
use reqwest::header::{CONTENT_TYPE, ETAG, IF_MATCH, IF_NONE_MATCH, RETRY_AFTER};
use reqwest::{Method, Response, StatusCode, Url};

use crate::gist::{map_reqwest_error, map_status};

pub const SNAPSHOT_FILE: &str = "snapshot.json";
const CONTENT_TYPE_JSON: &str = "application/json";

#[derive(Clone)]
pub enum WebDavAuth {
    Basic { username: String, password: String },
    Bearer { token: String },
}

impl std::fmt::Debug for WebDavAuth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Basic { username, .. } => formatter
                .debug_struct("Basic")
                .field("username", username)
                .field("password", &"<redacted>")
                .finish(),
            Self::Bearer { .. } => formatter
                .debug_struct("Bearer")
                .field("token", &"<redacted>")
                .finish(),
        }
    }
}

pub struct WebDavBackend {
    client: reqwest::Client,
    collection_url: Url,
    snapshot_url: Url,
    auth: WebDavAuth,
}

impl WebDavBackend {
    /// Creates a WebDAV backend from a collection URL.
    ///
    /// HTTPS is required except for loopback development servers. Credentials
    /// embedded in the URL are rejected.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed, insecure, or credential-bearing URLs, or
    /// if the HTTP client cannot be configured.
    pub fn new(collection_url: &str, auth: WebDavAuth) -> Result<Self, BackendError> {
        let mut collection_url =
            Url::parse(collection_url).map_err(|_| BackendError::NotConfigured)?;
        if !collection_url.username().is_empty() || collection_url.password().is_some() {
            return Err(BackendError::InvalidConfig(
                "WebDAV URL must not contain credentials".to_owned(),
            ));
        }
        if collection_url.query().is_some() || collection_url.fragment().is_some() {
            return Err(BackendError::InvalidConfig(
                "WebDAV URL must not contain a query or fragment".to_owned(),
            ));
        }
        validate_transport(&collection_url)?;
        if !collection_url.path().ends_with('/') {
            let path = format!("{}/", collection_url.path());
            collection_url.set_path(&path);
        }
        let snapshot_url = collection_url
            .join(SNAPSHOT_FILE)
            .map_err(|_| BackendError::NotConfigured)?;
        let client = reqwest::Client::builder()
            .user_agent("zed-settings-sync/0.1")
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(map_reqwest_error)?;
        Ok(Self {
            client,
            collection_url,
            snapshot_url,
            auth,
        })
    }

    #[must_use]
    pub fn snapshot_url(&self) -> &Url {
        &self.snapshot_url
    }

    #[must_use]
    pub fn collection_url(&self) -> &Url {
        &self.collection_url
    }

    fn request(&self, method: Method, url: &Url) -> reqwest::RequestBuilder {
        let request = self.client.request(method, url.clone());
        match &self.auth {
            WebDavAuth::Basic { username, password } => {
                request.basic_auth(username.clone(), Some(password.clone()))
            }
            WebDavAuth::Bearer { token } => request.bearer_auth(token.clone()),
        }
    }

    /// Creates the configured collection. Existing collections are accepted.
    ///
    /// # Errors
    ///
    /// Returns an error for authentication, permissions, missing parent
    /// collections, or transport failures.
    pub async fn ensure_collection(&self) -> Result<(), BackendError> {
        let method = Method::from_bytes(b"MKCOL")
            .map_err(|error| BackendError::Transport(error.to_string()))?;
        let response = self
            .request(method, &self.collection_url)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::METHOD_NOT_ALLOWED => Ok(()),
            status => Err(map_status(status, retry_after_seconds(&response))),
        }
    }

    async fn read_remote(&self) -> Result<Option<RemoteSnapshot>, BackendError> {
        let response = self
            .request(Method::GET, &self.snapshot_url)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(map_status(
                response.status(),
                retry_after_seconds(&response),
            ));
        }
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        let bytes = response.bytes().await.map_err(map_reqwest_error)?;
        let snapshot = Snapshot::from_json_bytes(&bytes)
            .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;
        let version = etag.map_or_else(
            || format!("rev:{}", snapshot.revision),
            |etag| format!("etag:{etag}"),
        );
        validate_remote(snapshot, version).map(Some)
    }
}

#[async_trait]
impl SyncBackend for WebDavBackend {
    async fn check(&self) -> Result<BackendCapabilities, BackendError> {
        self.read_remote().await?;
        Ok(BackendCapabilities {
            conditional_write: true,
            remote_history: false,
        })
    }

    async fn read(&self) -> Result<Option<RemoteSnapshot>, BackendError> {
        self.read_remote().await
    }

    async fn write(
        &self,
        expected: Option<&RemoteVersion>,
        snapshot: &Snapshot,
    ) -> Result<RemoteSnapshot, BackendError> {
        let bytes = snapshot
            .to_json_bytes()
            .map_err(|error| BackendError::InvalidPayload(error.to_string()))?;
        let mut request = self
            .request(Method::PUT, &self.snapshot_url)
            .header(CONTENT_TYPE, CONTENT_TYPE_JSON)
            .body(bytes);

        match expected {
            None => {
                request = request.header(IF_NONE_MATCH, "*");
            }
            Some(version) => {
                if let Some(etag) = version.0.strip_prefix("etag:") {
                    request = request.header(IF_MATCH, etag);
                } else {
                    let current = self.read_remote().await?;
                    let Some(current) = current else {
                        return Err(BackendError::Conflict(format!(
                            "expected {}, but remote snapshot does not exist",
                            version.0
                        )));
                    };
                    if current.version != *version {
                        return Err(BackendError::Conflict(format!(
                            "expected {}, found {}",
                            version.0, current.version.0
                        )));
                    }
                }
            }
        }

        let response = request.send().await.map_err(map_reqwest_error)?;
        if !response.status().is_success() {
            return Err(map_status(
                response.status(),
                retry_after_seconds(&response),
            ));
        }

        let written = self.read_remote().await?.ok_or_else(|| {
            BackendError::InvalidPayload("snapshot disappeared after write".to_owned())
        })?;
        if written.snapshot.revision != snapshot.revision {
            return Err(BackendError::Conflict(format!(
                "snapshot revision changed after write: expected {}, found {}",
                snapshot.revision, written.snapshot.revision
            )));
        }
        if written.snapshot.to_payload() != snapshot.to_payload() {
            return Err(BackendError::InvalidPayload(
                "WebDAV persisted a different snapshot payload".to_owned(),
            ));
        }
        Ok(written)
    }
}

fn validate_transport(url: &Url) -> Result<(), BackendError> {
    match url.scheme() {
        "https" => Ok(()),
        "http" if is_loopback(url) => Ok(()),
        "http" => Err(BackendError::InvalidConfig(
            "WebDAV requires HTTPS except for loopback hosts".to_owned(),
        )),
        scheme => Err(BackendError::InvalidConfig(format!(
            "unsupported WebDAV URL scheme: {scheme}"
        ))),
    }
}

fn is_loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "::1"
        || host == "[::1]"
}

fn retry_after_seconds(response: &Response) -> Option<u64> {
    response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use common::engine::SyncEngine;
    use common::model::{Payload, SETTINGS_FILE};
    use common::normalize::NormalizationPolicy;
    use common::plan::Approvals;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    #[derive(Default)]
    struct ServerState {
        body: Option<Vec<u8>>,
        etag: Option<String>,
        requests: Vec<(String, String, Option<String>, Option<String>)>,
        require_auth: bool,
        supports_etag: bool,
    }

    struct TestServer {
        url: String,
    }

    impl TestServer {
        async fn start(require_auth: bool, supports_etag: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let state = Arc::new(Mutex::new(ServerState {
                require_auth,
                supports_etag,
                etag: supports_etag.then(|| "\"v1\"".to_owned()),
                ..ServerState::default()
            }));
            let server_state = Arc::clone(&state);
            tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let state = Arc::clone(&server_state);
                    tokio::spawn(async move {
                        let mut buffer = vec![0_u8; 64 * 1024];
                        let Ok(read) = stream.read(&mut buffer).await else {
                            return;
                        };
                        let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                        let mut lines = request.lines();
                        let request_line = lines.next().unwrap_or_default();
                        let mut parts = request_line.split_whitespace();
                        let method = parts.next().unwrap_or_default().to_owned();
                        let mut headers = BTreeMap::new();
                        for line in lines {
                            if line.is_empty() {
                                break;
                            }
                            if let Some((name, value)) = line.split_once(':') {
                                headers.insert(
                                    name.trim().to_ascii_lowercase(),
                                    value.trim().to_owned(),
                                );
                            }
                        }
                        let content_length = headers
                            .get("content-length")
                            .and_then(|value| value.parse::<usize>().ok())
                            .unwrap_or(0);
                        let body_start = request
                            .find("\r\n\r\n")
                            .map(|index| index + 4)
                            .unwrap_or(request.len());
                        let mut body = buffer[body_start..read].to_vec();
                        while body.len() < content_length {
                            let mut more = vec![0_u8; content_length - body.len()];
                            let Ok(count) = stream.read(&mut more).await else {
                                return;
                            };
                            if count == 0 {
                                break;
                            }
                            body.extend_from_slice(&more[..count]);
                        }

                        let (response, response_body) = {
                            let mut state = state.lock().unwrap();
                            state.requests.push((
                                method.clone(),
                                request_line.to_owned(),
                                headers.get("if-match").cloned(),
                                headers.get("if-none-match").cloned(),
                            ));
                            if state.require_auth
                                && headers.get("authorization").map(String::as_str)
                                    != Some("Bearer test-token")
                            {
                                (
                                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                        .to_owned(),
                                    Vec::new(),
                                )
                            } else {
                                match method.as_str() {
                                    "GET" => match &state.body {
                                        Some(body) => {
                                            let etag_header = state.etag.as_ref().map_or_else(
                                                String::new,
                                                |etag| format!("ETag: {etag}\r\n"),
                                            );
                                            (
                                                format!(
                                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{etag_header}Connection: close\r\n\r\n",
                                                    body.len()
                                                ),
                                                body.clone(),
                                            )
                                        }
                                        None => (
                                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                                            Vec::new(),
                                        ),
                                    },
                                    "PUT" => {
                                        if headers.get("if-none-match").map(String::as_str) == Some("*")
                                            && state.body.is_some()
                                        {
                                            (
                                                "HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                                                Vec::new(),
                                            )
                                        } else if let Some(expected) = headers.get("if-match")
                                            && state.etag.as_ref() != Some(expected)
                                        {
                                            (
                                                "HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                                                Vec::new(),
                                            )
                                        } else {
                                            state.body = Some(body);
                                            if state.supports_etag {
                                                state.etag = Some("\"v2\"".to_owned());
                                            }
                                            (
                                                "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                                                Vec::new(),
                                            )
                                        }
                                    }
                                    "MKCOL" => (
                                        "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                                        Vec::new(),
                                    ),
                                    _ => (
                                        "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                                        Vec::new(),
                                    ),
                                }
                            }
                        };
                        let _ = stream.write_all(response.as_bytes()).await;
                        let _ = stream.write_all(&response_body).await;
                    });
                }
            });
            Self {
                url: format!("http://{address}/zed/"),
            }
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot::from_payload(
            "device",
            None,
            &Payload {
                files: BTreeMap::from([("settings.json".to_owned(), "{}".to_owned())]),
                extensions: BTreeMap::new(),
            },
        )
        .unwrap()
    }

    #[tokio::test]
    async fn create_conditional_write_and_read() {
        let server = TestServer::start(false, true).await;
        let backend = WebDavBackend::new(
            &server.url,
            WebDavAuth::Basic {
                username: "user".to_owned(),
                password: "secret".to_owned(),
            },
        )
        .unwrap();
        assert!(backend.read().await.unwrap().is_none());
        let target = snapshot();
        let written = backend.write(None, &target).await.unwrap();
        assert_eq!(written.snapshot.revision, target.revision);
        assert!(written.version.0.starts_with("etag:"));
        assert_eq!(backend.read().await.unwrap().unwrap().snapshot, target);

        let mut stale = snapshot();
        stale.revision = "stale".to_owned();
        let stale_version = RemoteVersion("\"v1\"".to_owned());
        let error = backend
            .write(
                Some(&RemoteVersion(format!("etag:{}", stale_version.0))),
                &stale,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, BackendError::Conflict(_)));
    }

    #[tokio::test]
    async fn deferred_conditional_write_without_etag() {
        let server = TestServer::start(false, false).await;
        let backend = WebDavBackend::new(
            &server.url,
            WebDavAuth::Bearer {
                token: "secret".to_owned(),
            },
        )
        .unwrap();
        let first = snapshot();
        backend.write(None, &first).await.unwrap();
        let current = backend.read().await.unwrap().unwrap();
        let mut second = snapshot();
        second.revision = "second".to_owned();
        let written = backend
            .write(Some(&current.version), &second)
            .await
            .unwrap();
        assert_eq!(written.version.0, "rev:second");
    }

    #[tokio::test]
    async fn maps_unauthorized() {
        let server = TestServer::start(true, true).await;
        let backend = WebDavBackend::new(
            &server.url,
            WebDavAuth::Bearer {
                token: "wrong".to_owned(),
            },
        )
        .unwrap();
        assert!(matches!(
            backend.read().await.unwrap_err(),
            BackendError::Unauthorized
        ));
    }

    #[tokio::test]
    async fn full_engine_sync_between_two_devices_over_webdav() {
        let server = TestServer::start(false, true).await;
        let backend = Arc::new(
            WebDavBackend::new(
                &server.url,
                WebDavAuth::Basic {
                    username: "user".to_owned(),
                    password: "secret".to_owned(),
                },
            )
            .unwrap(),
        );
        let temp = tempfile::tempdir().unwrap();
        let device_a = temp.path().join("device-a");
        let device_b = temp.path().join("device-b");
        std::fs::create_dir_all(&device_a).unwrap();
        std::fs::create_dir_all(&device_b).unwrap();
        std::fs::write(
            device_a.join(SETTINGS_FILE),
            "{\n  // preserved\n  \"theme\": \"One Dark\",\n  \"auto_install_extensions\": {\"csharp\": true}\n}\n",
        )
        .unwrap();

        let engine_a = SyncEngine::new(
            backend.clone(),
            &device_a,
            temp.path().join("state-a"),
            "webdav:test",
            NormalizationPolicy::default(),
        );
        let report = engine_a.sync(&Approvals::default()).await.unwrap();
        assert!(matches!(
            report.status,
            common::engine::SyncStatus::Updated {
                wrote_remote: true,
                ..
            }
        ));

        let engine_b = SyncEngine::new(
            backend,
            &device_b,
            temp.path().join("state-b"),
            "webdav:test",
            NormalizationPolicy::default(),
        );
        let approvals = Approvals {
            remote_extensions: ["csharp".to_owned()].into(),
            ..Approvals::default()
        };
        engine_b.sync(&approvals).await.unwrap();
        let pulled = std::fs::read_to_string(device_b.join(SETTINGS_FILE)).unwrap();
        assert!(pulled.contains("One Dark"));
        assert!(pulled.contains("// preserved"));
        assert!(pulled.contains("\"csharp\": true"));
    }

    #[tokio::test]
    async fn rejects_insecure_remote_and_embedded_credentials() {
        assert!(
            WebDavBackend::new(
                "http://example.com/dav/",
                WebDavAuth::Bearer {
                    token: "x".to_owned()
                }
            )
            .is_err()
        );
        assert!(
            WebDavBackend::new(
                "https://user:secret@example.com/dav/",
                WebDavAuth::Bearer {
                    token: "x".to_owned()
                }
            )
            .is_err()
        );
        assert!(
            WebDavBackend::new(
                "https://example.com/dav?token=secret",
                WebDavAuth::Bearer {
                    token: "x".to_owned()
                }
            )
            .is_err()
        );
    }
}
