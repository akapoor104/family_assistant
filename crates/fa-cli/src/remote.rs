//! Backups on Google Drive (WP-3.4): upload after a local backup, keep the
//! same retention as the local folder, list, and fetch one for `restore`.
//!
//! The admin's Drive grant is read from the database with the master key, so
//! this works while the server is stopped. Only the finished, already
//! encrypted `fa-backup-*.tar.gz.age` file is ever uploaded. Outcomes are
//! recorded in `drive_backup_state`; the server's hourly sweep turns a failure
//! into one admin notification (DECISIONS 232, 290-300).

use std::future::Future;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use fa_core::{MemberId, Timestamp};
use fa_google::{AccessError, GoogleAccess, GoogleEndpoints, OAuthClient, Scope};
use fa_store::{DriveFailure, GrantStatus, Store};
use url::Url;

use crate::archive::DB_FILE;
use crate::backup::parse_file_name;
use crate::drive::{Drive, DriveError, RemoteFile};
use crate::fsutil;
use crate::keyfile;
use crate::retention::{self, Policy};

/// Where Google is and who we are to it, from `FA_GOOGLE_*` settings (the
/// same names the server reads).
#[derive(Clone, Default)]
pub struct Settings {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub token_url: Option<String>,
    pub api_url: Option<String>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").finish_non_exhaustive()
    }
}

fn endpoint(name: &str, value: Option<&str>, slot: &mut Url) -> Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    let url = Url::parse(value.trim()).with_context(|| format!("{name} is not a URL"))?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        bail!("{name} must be https (plain http only for localhost)");
    }
    *slot = url;
    Ok(())
}

impl Settings {
    fn endpoints(&self) -> Result<GoogleEndpoints> {
        let mut e = GoogleEndpoints::default();
        endpoint(
            "FA_GOOGLE_TOKEN_URL",
            self.token_url.as_deref(),
            &mut e.token_url,
        )?;
        endpoint(
            "FA_GOOGLE_API_URL",
            self.api_url.as_deref(),
            &mut e.api_base,
        )?;
        Ok(e)
    }
}

/// A failed Drive step: a short code for the status row and a message for
/// the admin's terminal. The message never holds a token.
#[derive(Debug)]
pub struct Fail {
    pub kind: DriveFailure,
    pub detail: String,
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for Fail {}

impl Fail {
    fn new(kind: DriveFailure, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    fn from_access(e: &AccessError) -> Self {
        match e {
            AccessError::NotConnected => Self::new(
                DriveFailure::NotConnected,
                "Google Drive is not connected: an admin connects it in Settings, System",
            ),
            AccessError::Broken | AccessError::Revoked => Self::new(
                DriveFailure::GrantBroken,
                "Google no longer accepts the Drive connection: connect it again in Settings, System",
            ),
            AccessError::Transient(_) => {
                Self::new(DriveFailure::Unreachable, "Google could not be reached")
            }
            AccessError::Refused(s) => Self::new(
                DriveFailure::UploadFailed,
                format!("Google refused the sign-in token (status {s})"),
            ),
            AccessError::Store(_) => {
                Self::new(DriveFailure::UploadFailed, "the database could not be read")
            }
        }
    }

    fn from_drive(e: &DriveError) -> Self {
        match e {
            DriveError::Transient(_) => Self::new(
                DriveFailure::Unreachable,
                "Google Drive could not be reached or was busy",
            ),
            other => Self::new(DriveFailure::UploadFailed, other.to_string()),
        }
    }
}

fn now() -> Timestamp {
    Utc::now().fixed_offset()
}

/// A backup found on Drive.
#[derive(Debug, Clone)]
pub struct RemoteBackup {
    pub file: RemoteFile,
    pub time: DateTime<Utc>,
}

/// The admin's Drive, through their stored grant.
pub struct Remote {
    access: GoogleAccess,
    store: Store,
    member: MemberId,
    drive: Drive,
}

impl Remote {
    /// Builds the client for the admin who connected Drive.
    pub async fn open(store: &Store, settings: &Settings) -> Result<Self, Fail> {
        let misconfigured =
            |e: anyhow::Error| Fail::new(DriveFailure::UploadFailed, format!("{e:#}"));
        let (Some(id), Some(secret)) = (&settings.client_id, &settings.client_secret) else {
            return Err(Fail::new(
                DriveFailure::UploadFailed,
                "FA_GOOGLE_CLIENT_ID and FA_GOOGLE_CLIENT_SECRET are not set",
            ));
        };
        let endpoints = settings.endpoints().map_err(misconfigured)?;
        let drive = Drive::new(endpoints.api_base.clone())
            .map_err(|e| Fail::new(DriveFailure::UploadFailed, e.to_string()))?;
        let oauth = OAuthClient::new(id.clone(), secret.clone(), endpoints)
            .map_err(|e| Fail::new(DriveFailure::UploadFailed, e.to_string()))?;
        let grants =
            store.google().with_scope(Scope::Drive).await.map_err(|_| {
                Fail::from_access(&AccessError::Store(fa_store::StoreError::NotFound))
            })?;
        let grant = grants
            .iter()
            .find(|g| g.status == GrantStatus::Ok)
            .or(grants.first())
            .ok_or_else(|| Fail::from_access(&AccessError::NotConnected))?;
        Ok(Self {
            member: grant.member.clone(),
            access: GoogleAccess::new(oauth, store.clone()),
            store: store.clone(),
            drive,
        })
    }

    /// Runs `op` with an access token. A `401` gets one retry with a fresh
    /// token; a second one means Google dropped the grant.
    async fn authed<T, F, Fut>(&self, op: F) -> Result<T, Fail>
    where
        F: Fn(Drive, String) -> Fut,
        Fut: Future<Output = Result<T, DriveError>>,
    {
        for attempt in 0..2 {
            let token = self
                .access
                .access_token(&self.member, Scope::Drive, now())
                .await
                .map_err(|e| Fail::from_access(&e))?;
            match op(self.drive.clone(), token).await {
                Err(DriveError::Unauthorized) if attempt == 0 => self.access.forget(&self.member),
                Err(DriveError::Unauthorized) => {
                    let _ = self.store.google().mark_broken(&self.member, now()).await;
                    return Err(Fail::from_access(&AccessError::Broken));
                }
                other => return other.map_err(|e| Fail::from_drive(&e)),
            }
        }
        Err(Fail::from_access(&AccessError::Broken))
    }

    async fn find_folder(&self) -> Result<Option<String>, Fail> {
        self.authed(|d, t| async move { d.find_folder(&t).await })
            .await
    }

    async fn folder_or_create(&self) -> Result<String, Fail> {
        if let Some(id) = self.find_folder().await? {
            return Ok(id);
        }
        self.authed(|d, t| async move { d.create_folder(&t).await })
            .await
    }

    /// The backups in the app's folder, oldest first. No folder yet is an
    /// empty list. Files not named like backups are ignored.
    pub async fn list(&self) -> Result<Vec<RemoteBackup>, Fail> {
        let Some(folder) = self.find_folder().await? else {
            return Ok(Vec::new());
        };
        self.list_in(&folder).await
    }

    async fn list_in(&self, folder: &str) -> Result<Vec<RemoteBackup>, Fail> {
        let files = self
            .authed(|d, t| {
                let folder = folder.to_owned();
                async move { d.list(&t, &folder).await }
            })
            .await?;
        let mut backups: Vec<_> = files
            .into_iter()
            .filter_map(|file| {
                let time = parse_file_name(&file.name)?;
                Some(RemoteBackup { file, time })
            })
            .collect();
        backups.sort_by_key(|b| b.time);
        Ok(backups)
    }

    /// Uploads a finished backup file into the app's folder.
    pub async fn upload(&self, path: &Path) -> Result<(), Fail> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| parse_file_name(n).is_some())
            .ok_or_else(|| {
                Fail::new(
                    DriveFailure::UploadFailed,
                    "only files named like backups are uploaded",
                )
            })?
            .to_owned();
        let folder = self.folder_or_create().await?;
        self.authed(|d, t| {
            let (folder, name, path) = (folder.clone(), name.clone(), path.to_owned());
            async move { d.upload(&t, &folder, &name, &path).await.map(|_| ()) }
        })
        .await
    }

    /// Deletes backups in the folder that the policy does not keep (the same
    /// rule as the local folder). Returns the names deleted.
    pub async fn prune(&self, policy: Policy) -> Result<Vec<String>, Fail> {
        let Some(folder) = self.find_folder().await? else {
            return Ok(Vec::new());
        };
        let backups = self.list_in(&folder).await?;
        let times: Vec<_> = backups.iter().map(|b| b.time).collect();
        let keep = retention::keep(&times, policy);
        let mut deleted = Vec::new();
        for (i, backup) in backups.iter().enumerate() {
            if keep.contains(&i) {
                continue;
            }
            let id = backup.file.id.clone();
            self.authed(|d, t| {
                let id = id.clone();
                async move { d.delete(&t, &id).await }
            })
            .await?;
            deleted.push(backup.file.name.clone());
        }
        Ok(deleted)
    }

    /// Downloads one backup into `dir` under its own name: the one called
    /// `name`, or the newest. Never replaces a file already there.
    pub async fn fetch(&self, name: Option<&str>, dir: &Path) -> Result<PathBuf> {
        let backups = self.list().await?;
        let chosen = match name {
            Some(name) => backups
                .iter()
                .find(|b| b.file.name == name)
                .ok_or_else(|| {
                    anyhow!("{name} is not in the Drive folder; run `fa-cli drive list`")
                })?,
            None => backups
                .last()
                .ok_or_else(|| anyhow!("there are no backups in the Drive folder"))?,
        };
        fsutil::create_private_dirs(dir, None)?;
        let target = dir.join(&chosen.file.name);
        if target.exists() {
            bail!(
                "{} already exists; restore from it with --from instead",
                target.display()
            );
        }
        let partial = dir.join(format!(".{}.partial", chosen.file.name));
        let result = self.download_to(&chosen.file, &partial).await;
        if let Err(e) = result {
            let _ = std::fs::remove_file(&partial);
            return Err(e);
        }
        std::fs::rename(&partial, &target)
            .with_context(|| format!("renaming into {}", target.display()))?;
        fsutil::sync_dir(dir)?;
        Ok(target)
    }

    async fn download_to(&self, file: &RemoteFile, partial: &Path) -> Result<()> {
        let _ = std::fs::remove_file(partial);
        let written = self
            .authed(|d, t| {
                let (id, partial) = (file.id.clone(), partial.to_owned());
                async move {
                    let _ = std::fs::remove_file(&partial);
                    let mut out = fsutil::create_private_file(&partial)
                        .map_err(|e| DriveError::Local(format!("{e:#}")))?;
                    let n = d.download(&t, &id, &mut out).await?;
                    out.sync_all()
                        .map_err(|e| DriveError::Local(e.kind().to_string()))?;
                    Ok(n)
                }
            })
            .await?;
        if file.size.is_some_and(|size| size != written) {
            bail!("the download is incomplete ({written} bytes); try again");
        }
        Ok(())
    }
}

/// Opens the database in `data_dir` with the master key.
pub async fn open_store(data_dir: &Path, key_file: &Path) -> Result<Store> {
    let db = data_dir.join(DB_FILE);
    if !db.exists() {
        bail!("no database at {}: check the data folder", db.display());
    }
    let key = keyfile::read(key_file)?;
    let store = Store::open(&db, &key)
        .await
        .context("opening the database with the master key")?;
    drop(key);
    Ok(store)
}

/// What a Drive push did.
#[derive(Debug, Default)]
pub struct PushReport {
    pub uploaded: String,
    pub pruned: Vec<String>,
    /// Retention could not finish; the upload itself is safe.
    pub warning: Option<String>,
}

/// Uploads `file` to Drive, prunes Drive to the retention policy when
/// `prune`, and records the outcome in the database for the server to see.
pub async fn push(
    data_dir: &Path,
    key_file: &Path,
    settings: &Settings,
    file: &Path,
    prune: bool,
) -> Result<PushReport, Fail> {
    let store = open_store(data_dir, key_file)
        .await
        .map_err(|e| Fail::new(DriveFailure::UploadFailed, format!("{e:#}")))?;
    let outcome = push_with(&store, settings, file, prune).await;
    let status = store.drive_backup();
    let recorded = match &outcome {
        Ok(_) => status.record_success(now()).await,
        Err(fail) => status.record_failure(now(), fail.kind).await,
    };
    if let Err(e) = recorded {
        eprintln!("warning: could not record the Drive backup status: {e}");
    }
    store.close().await;
    outcome
}

/// [`push`] on an open store, without recording.
pub async fn push_with(
    store: &Store,
    settings: &Settings,
    file: &Path,
    prune: bool,
) -> Result<PushReport, Fail> {
    let remote = Remote::open(store, settings).await?;
    remote.upload(file).await?;
    let mut report = PushReport {
        uploaded: file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        ..PushReport::default()
    };
    if prune {
        match remote.prune(Policy::DEFAULT).await {
            Ok(pruned) => report.pruned = pruned,
            Err(e) => report.warning = Some(format!("old backups on Drive were not pruned: {e}")),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_must_be_https_or_local() {
        let mut s = Settings::default();
        assert_eq!(s.endpoints().unwrap(), GoogleEndpoints::default());
        s.api_url = Some("http://127.0.0.1:9000".into());
        assert_eq!(
            s.endpoints().unwrap().api_base.as_str(),
            "http://127.0.0.1:9000/"
        );
        s.api_url = Some("http://example.org".into());
        assert!(s.endpoints().is_err());
        s.api_url = Some("not a url".into());
        assert!(s.endpoints().is_err());
    }

    #[test]
    fn failures_name_no_secrets() {
        let f = Fail::from_drive(&DriveError::Refused(403));
        assert_eq!(f.kind, DriveFailure::UploadFailed);
        assert!(!f.detail.contains("Bearer"));
        assert_eq!(
            Fail::from_access(&AccessError::Revoked).kind,
            DriveFailure::GrantBroken
        );
        assert_eq!(
            Fail::from_access(&AccessError::NotConnected).kind,
            DriveFailure::NotConnected
        );
    }
}
