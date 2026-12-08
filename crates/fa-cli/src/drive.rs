//! A small client for the parts of the Google Drive v3 REST API that backup
//! needs: find or create the app's folder, list, upload (resumable, in
//! chunks), download and delete. It sees only files the app created, because
//! the grant is `drive.file` (ARCHITECTURE section 9).
//!
//! Only the `.tar.gz.age` files `fa-cli backup` wrote are ever uploaded
//! (the caller passes the finished, already encrypted file). The access token
//! is passed in per call and never appears in an error or log line.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;
use url::Url;

/// Name of the folder the app creates in the admin's Drive.
pub const FOLDER_NAME: &str = "Family Assistant backups";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const TIMEOUT: Duration = Duration::from_secs(60);
/// Drive wants upload chunks in multiples of 256 KiB.
const CHUNK_UNIT: usize = 256 * 1024;
const DEFAULT_CHUNK: usize = 32 * CHUNK_UNIT;
const CHUNK_TRIES: u32 = 4;

/// Why a Drive call failed. Never carries a token or Google's message text.
#[derive(Debug, Error)]
pub enum DriveError {
    /// `401`: the access token is not accepted.
    #[error("google did not accept the access token")]
    Unauthorized,
    /// Network trouble, a timeout, `429` or a `5xx`.
    #[error("google drive is unreachable or busy: {0}")]
    Transient(String),
    /// Google refused for another reason.
    #[error("google drive refused the request (status {0})")]
    Refused(u16),
    /// The answer could not be understood.
    #[error("unexpected answer from google drive")]
    Malformed,
    /// A local file problem while uploading or downloading.
    #[error("local file error: {0}")]
    Local(String),
}

/// One backup file in the Drive folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
}

#[derive(Deserialize)]
struct FileList {
    #[serde(default)]
    files: Vec<FileItem>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct FileItem {
    id: String,
    #[serde(default)]
    name: String,
    size: Option<String>,
}

#[derive(Deserialize)]
struct Created {
    id: String,
}

/// The Drive REST API at `base` (Google's `https://www.googleapis.com`, or a
/// fake in tests).
#[derive(Clone)]
pub struct Drive {
    http: reqwest::Client,
    base: Url,
    chunk: usize,
    retry_delay: Duration,
}

impl std::fmt::Debug for Drive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drive")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

fn net(e: reqwest::Error) -> DriveError {
    DriveError::Transient(e.without_url().to_string())
}

fn check(status: reqwest::StatusCode) -> Result<(), DriveError> {
    let code = status.as_u16();
    if status.is_success() {
        Ok(())
    } else if code == 401 {
        Err(DriveError::Unauthorized)
    } else if code == 429 || status.is_server_error() {
        Err(DriveError::Transient(format!("status {code}")))
    } else {
        Err(DriveError::Refused(code))
    }
}

impl Drive {
    /// A client for the API at `base`.
    pub fn new(base: Url) -> Result<Self, DriveError> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(net)?;
        Ok(Self {
            http,
            base,
            chunk: DEFAULT_CHUNK,
            retry_delay: Duration::from_secs(1),
        })
    }

    fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.base.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }

    fn files_url(&self, id: Option<&str>) -> Url {
        match id {
            Some(id) => self.url(&["drive", "v3", "files", id]),
            None => self.url(&["drive", "v3", "files"]),
        }
    }

    async fn list_page(
        &self,
        token: &str,
        query: &str,
        page: Option<&str>,
    ) -> Result<FileList, DriveError> {
        let mut url = self.files_url(None);
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("q", query)
                .append_pair("fields", "nextPageToken,files(id,name,size)")
                .append_pair("pageSize", "100")
                .append_pair("orderBy", "createdTime");
            if let Some(page) = page {
                q.append_pair("pageToken", page);
            }
        }
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(net)?;
        check(response.status())?;
        response.json().await.map_err(|_| DriveError::Malformed)
    }

    /// The id of the app's backup folder, if it exists.
    pub async fn find_folder(&self, token: &str) -> Result<Option<String>, DriveError> {
        let query =
            format!("name = '{FOLDER_NAME}' and mimeType = '{FOLDER_MIME}' and trashed = false");
        let list = self.list_page(token, &query, None).await?;
        Ok(list.files.into_iter().next().map(|f| f.id))
    }

    /// Creates the folder (in the root of the admin's Drive).
    pub async fn create_folder(&self, token: &str) -> Result<String, DriveError> {
        let response = self
            .http
            .post(self.files_url(None))
            .bearer_auth(token)
            .json(&serde_json::json!({ "name": FOLDER_NAME, "mimeType": FOLDER_MIME }))
            .send()
            .await
            .map_err(net)?;
        check(response.status())?;
        let created: Created = response.json().await.map_err(|_| DriveError::Malformed)?;
        Ok(created.id)
    }

    /// The files in `folder` (every page), oldest first.
    pub async fn list(&self, token: &str, folder: &str) -> Result<Vec<RemoteFile>, DriveError> {
        let query =
            format!("'{folder}' in parents and trashed = false and mimeType != '{FOLDER_MIME}'");
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let list = self.list_page(token, &query, page.as_deref()).await?;
            out.extend(list.files.into_iter().map(|f| RemoteFile {
                id: f.id,
                name: f.name,
                size: f.size.and_then(|s| s.parse().ok()),
            }));
            match list.next_page_token {
                Some(next) if !next.is_empty() => page = Some(next),
                _ => return Ok(out),
            }
        }
    }

    /// Uploads `path` into `folder` as `name`, in resumable chunks, and
    /// returns the new file's id.
    pub async fn upload(
        &self,
        token: &str,
        folder: &str,
        name: &str,
        path: &Path,
    ) -> Result<String, DriveError> {
        let local = |e: std::io::Error| DriveError::Local(e.kind().to_string());
        let mut file = std::fs::File::open(path).map_err(local)?;
        let total = file.metadata().map_err(local)?.len();
        if total == 0 {
            return Err(DriveError::Local("empty file".into()));
        }

        let mut start_url = self.url(&["upload", "drive", "v3", "files"]);
        start_url
            .query_pairs_mut()
            .append_pair("uploadType", "resumable")
            .append_pair("fields", "id");
        let response = self
            .http
            .post(start_url)
            .bearer_auth(token)
            .header("X-Upload-Content-Type", "application/octet-stream")
            .header("X-Upload-Content-Length", total.to_string())
            .json(&serde_json::json!({ "name": name, "parents": [folder] }))
            .send()
            .await
            .map_err(net)?;
        check(response.status())?;
        let session = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| Url::parse(v).ok())
            .ok_or(DriveError::Malformed)?;

        let mut offset = 0u64;
        let mut buf = vec![0u8; self.chunk];
        loop {
            let want = usize::try_from(total - offset).map_or(self.chunk, |n| n.min(self.chunk));
            file.seek(SeekFrom::Start(offset)).map_err(local)?;
            file.read_exact(&mut buf[..want]).map_err(local)?;
            let end = offset + want as u64 - 1;
            match self
                .put_chunk(&session, &buf[..want], offset, end, total)
                .await?
            {
                Chunk::Done(id) => return Ok(id),
                Chunk::Next(next) => {
                    if next <= offset || next >= total {
                        return Err(DriveError::Malformed);
                    }
                    offset = next;
                }
            }
        }
    }

    async fn put_chunk(
        &self,
        session: &Url,
        data: &[u8],
        start: u64,
        end: u64,
        total: u64,
    ) -> Result<Chunk, DriveError> {
        let mut last = DriveError::Malformed;
        for attempt in 0..CHUNK_TRIES {
            if attempt > 0 {
                tokio::time::sleep(self.retry_delay * attempt).await;
            }
            // The session URL carries its own authority: no bearer token.
            let sent = self
                .http
                .put(session.clone())
                .header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .body(data.to_vec())
                .send()
                .await;
            let response = match sent {
                Ok(r) => r,
                Err(e) => {
                    last = net(e);
                    continue;
                }
            };
            let status = response.status();
            if status.as_u16() == 308 {
                let next = response
                    .headers()
                    .get(reqwest::header::RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.rsplit('-').next())
                    .and_then(|n| n.parse::<u64>().ok())
                    .map_or(0, |last_byte| last_byte + 1);
                return Ok(Chunk::Next(next));
            }
            match check(status) {
                Ok(()) => {
                    let created: Created =
                        response.json().await.map_err(|_| DriveError::Malformed)?;
                    return Ok(Chunk::Done(created.id));
                }
                Err(e @ DriveError::Transient(_)) => last = e,
                // The session itself is bad (expired, wrong): do not hammer.
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    /// Downloads a file's content into `dest` (created, mode as the caller
    /// set it by creating the file first is not needed: it is written new).
    pub async fn download(
        &self,
        token: &str,
        id: &str,
        dest: &mut std::fs::File,
    ) -> Result<u64, DriveError> {
        let mut url = self.files_url(Some(id));
        url.query_pairs_mut().append_pair("alt", "media");
        let mut response = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(net)?;
        check(response.status())?;
        let mut written = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(net)? {
            dest.write_all(&chunk)
                .map_err(|e| DriveError::Local(e.kind().to_string()))?;
            written += chunk.len() as u64;
        }
        Ok(written)
    }

    /// Deletes a file the app created. One that is already gone counts as
    /// deleted.
    pub async fn delete(&self, token: &str, id: &str) -> Result<(), DriveError> {
        let response = self
            .http
            .delete(self.files_url(Some(id)))
            .bearer_auth(token)
            .send()
            .await
            .map_err(net)?;
        if response.status().as_u16() == 404 {
            return Ok(());
        }
        check(response.status())
    }
}

enum Chunk {
    Done(String),
    Next(u64),
}
