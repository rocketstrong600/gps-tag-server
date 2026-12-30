//! The Gemini API: its Decisions endpoint, and the Files API for recordings too
//! big to send inline.
use std::time::Duration;

use serde_json::json;

use crate::decision::{DecisionRequest, DecisionResponse};

/// Deleting a Files API upload, which happens after the ruling.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a Files API upload may take to become usable.
const FILE_READY_TIMEOUT: Duration = Duration::from_secs(90);

/// Why a call failed, and whether it's worth trying again.
pub(crate) enum Failure {
    Transient(String),
    Permanent(String),
}

impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Self {
        // Timeouts and dropped connections are worth another go; a request
        // that couldn't be built won't be any better next time.
        if e.is_builder() {
            Self::Permanent(e.to_string())
        } else {
            Self::Transient(e.without_url().to_string())
        }
    }
}

/// The Gemini API, for one ruling.
pub(crate) struct Api<'a> {
    pub client: &'a reqwest::Client,
    pub base: &'a str,
    pub key: &'a str,
}

/// A Files API upload.
#[derive(serde::Deserialize)]
struct GeminiFile {
    name: String,
    uri: String,
    #[serde(default)]
    state: Option<String>,
}

#[derive(serde::Deserialize)]
struct Uploaded {
    file: GeminiFile,
}

impl Api<'_> {
    pub async fn decide(&self, request: &DecisionRequest<'_>) -> Result<DecisionResponse, Failure> {
        let response = self
            .client
            .post(format!("{}/v1beta/decisions", self.base))
            .header("x-goog-api-key", self.key)
            .json(request)
            .send()
            .await?;
        let response = checked(response).await?;
        response
            .json()
            .await
            .map_err(|e| Failure::Permanent(format!("Unreadable response: {e}")))
    }

    /// Upload through the Files API's resumable protocol and wait until the
    /// file can be used.
    pub async fn upload(&self, bytes: Vec<u8>, mime: &str) -> Result<RemoteFile, Failure> {
        let start = self
            .client
            .post(format!("{}/upload/v1beta/files", self.base))
            .header("x-goog-api-key", self.key)
            .header("X-Goog-Upload-Protocol", "resumable")
            .header("X-Goog-Upload-Command", "start")
            .header("X-Goog-Upload-Header-Content-Length", bytes.len())
            .header("X-Goog-Upload-Header-Content-Type", mime)
            .json(&json!({ "file": { "display_name": "evidence" } }))
            .send()
            .await?;
        let start = checked(start).await?;
        let url = start
            .headers()
            .get("x-goog-upload-url")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Failure::Permanent("The Files API gave no upload URL".into()))?
            .to_owned();
        let done = self
            .client
            .post(url)
            .header("X-Goog-Upload-Offset", "0")
            .header("X-Goog-Upload-Command", "upload, finalize")
            .body(bytes)
            .send()
            .await?;
        let file = checked(done)
            .await?
            .json::<Uploaded>()
            .await
            .map_err(|e| Failure::Permanent(format!("Unreadable upload response: {e}")))?
            .file;
        let mut remote = RemoteFile {
            client: self.client.clone(),
            url: format!("{}/v1beta/{}", self.base, file.name),
            key: self.key.to_owned(),
            uri: String::new(),
        };
        remote.uri = self.ready(file).await?.uri;
        Ok(remote)
    }

    /// Wait until an uploaded file can be used.
    async fn ready(&self, mut file: GeminiFile) -> Result<GeminiFile, Failure> {
        let deadline = tokio::time::Instant::now() + FILE_READY_TIMEOUT;
        loop {
            match file.state.as_deref() {
                Some("ACTIVE") | None => return Ok(file),
                Some("FAILED") => {
                    return Err(Failure::Permanent(
                        "The Files API couldn't process it".into(),
                    ));
                }
                _ if tokio::time::Instant::now() >= deadline => {
                    return Err(Failure::Transient("The Files API took too long".into()));
                }
                _ => tokio::time::sleep(Duration::from_secs(2)).await,
            }
            let polled = self
                .client
                .get(format!("{}/v1beta/{}", self.base, file.name))
                .header("x-goog-api-key", self.key)
                .send()
                .await?;
            file = checked(polled)
                .await?
                .json()
                .await
                .map_err(|e| Failure::Permanent(format!("Unreadable file status: {e}")))?;
        }
    }
}

/// A Files API upload, deleted when dropped: after the ruling, when it fails,
/// or when its deadline cuts it short. The delete runs on its own so it
/// doesn't hold up the ruling, and is best effort: uploads expire on their
/// own after two days.
pub(crate) struct RemoteFile {
    client: reqwest::Client,
    url: String,
    key: String,
    pub uri: String,
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let request = self
            .client
            .delete(std::mem::take(&mut self.url))
            .header("x-goog-api-key", std::mem::take(&mut self.key))
            .timeout(CLEANUP_TIMEOUT);
        runtime.spawn(async move {
            let _ = request.send().await;
        });
    }
}

/// A response that succeeded, or why it didn't. Rate limits and server
/// errors are worth retrying; any other refusal won't change.
async fn checked(response: reqwest::Response) -> Result<reqwest::Response, Failure> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
        .unwrap_or(body);
    let detail: String = detail.chars().take(300).collect();
    let error = format!("HTTP {}: {detail}", status.as_u16());
    if status.as_u16() == 429 || status.is_server_error() {
        Err(Failure::Transient(error))
    } else {
        Err(Failure::Permanent(error))
    }
}
