//! `fa-cli restore`: rebuilds a data folder from a backup (ARCHITECTURE
//! section 11). The target must be empty; on any failure everything this
//! run created is removed again, so it can simply be retried.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::archive::{self, DB_FILE, Destination, Manifest};
use crate::keyfile;
use crate::owner::Owner;

/// What to restore and where.
pub struct Request<'a> {
    pub from: &'a Path,
    pub data_dir: &'a Path,
    pub config_dir: Option<&'a Path>,
    /// When given, the restored database is opened with this key and every
    /// encrypted value is checked.
    pub key_file: Option<&'a Path>,
    pub owner: Option<Owner>,
}

/// What a restore did.
#[derive(Debug)]
pub struct Report {
    pub manifest: Manifest,
    pub data_files: usize,
    pub config_written: Vec<PathBuf>,
    pub config_skipped: Vec<String>,
    pub config_kept: Vec<PathBuf>,
    /// Members in the restored database, when it was opened with the key.
    pub members: Option<usize>,
    /// Encrypted values that opened with the key.
    pub secrets_checked: Option<usize>,
}

/// Restores one backup.
pub async fn run(req: &Request<'_>, identity: &age::pq::Identity) -> Result<Report> {
    if req.data_dir.exists() {
        let mut entries = std::fs::read_dir(req.data_dir)
            .with_context(|| format!("reading {}", req.data_dir.display()))?;
        if entries.next().is_some() {
            bail!(
                "{} is not empty. Stop the server and move the old data aside first",
                req.data_dir.display()
            );
        }
    } else {
        crate::fsutil::create_private_dirs(req.data_dir, req.owner)?;
    }
    if let Some(dir) = req.config_dir.filter(|d| !d.is_dir()) {
        bail!("configuration folder {} does not exist", dir.display());
    }
    let file =
        std::fs::File::open(req.from).with_context(|| format!("opening {}", req.from.display()))?;

    let mut created = Vec::new();
    let result = unpack_and_check(req, identity, file, &mut created).await;
    if result.is_err() {
        clean_up(req.data_dir, &created);
    }
    result
}

async fn unpack_and_check(
    req: &Request<'_>,
    identity: &age::pq::Identity,
    file: std::fs::File,
    created: &mut Vec<PathBuf>,
) -> Result<Report> {
    let dest = Destination {
        data_dir: req.data_dir,
        config_dir: req.config_dir,
        owner: req.owner,
    };
    let unpacked = archive::read(file, identity, &dest, created)?;
    if let Some(dir) = req.config_dir {
        give_to_folder_owner(dir, &unpacked.config_written)?;
    }

    let db = req.data_dir.join(DB_FILE);
    fa_store::check_database(&db)
        .await
        .context("the restored database failed its check")?;

    let (mut members, mut secrets_checked) = (None, None);
    if let Some(key_file) = req.key_file {
        let key = keyfile::read(key_file)?;
        let store = fa_store::Store::open(&db, &key)
            .await
            .context("opening the restored database")?;
        drop(key);
        let checked = async {
            let names = store.secrets().names().await?;
            for name in &names {
                store.secrets().get(name).await.with_context(|| {
                    format!(
                        "the master key in {} does not open this backup's encrypted values",
                        key_file.display()
                    )
                })?;
            }
            anyhow::Ok((store.members().list().await?.len(), names.len()))
        }
        .await;
        store.close().await;
        let (m, s) = checked?;
        members = Some(m);
        secrets_checked = Some(s);
    }
    // Opening the database can leave new files beside it.
    if let Some(owner) = req.owner {
        chown_tree(req.data_dir, owner)?;
    }

    Ok(Report {
        manifest: unpacked.manifest,
        data_files: unpacked.data_files,
        config_written: unpacked.config_written,
        config_skipped: unpacked.config_skipped,
        config_kept: unpacked.config_kept,
        members,
        secrets_checked,
    })
}

/// Restored configuration belongs to whoever owns its folder (the admin),
/// not to whoever ran the restore.
fn give_to_folder_owner(dir: &Path, files: &[PathBuf]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(dir)?;
        let owner = Owner {
            uid: meta.uid(),
            gid: meta.gid(),
        };
        for file in files {
            let current = std::fs::symlink_metadata(file)?;
            if (current.uid(), current.gid()) != (owner.uid, owner.gid) {
                owner.apply(file)?;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (dir, files);
    Ok(())
}

pub(crate) fn chown_tree(dir: &Path, owner: Owner) -> Result<()> {
    owner.apply(dir)?;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            chown_tree(&entry.path(), owner)?;
        } else {
            owner.apply(&entry.path())?;
        }
    }
    Ok(())
}

/// Removes what a failed restore created: everything inside the data folder
/// (it was empty before) and any configuration files written.
fn clean_up(data_dir: &Path, created: &[PathBuf]) {
    if let Ok(entries) = std::fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = if entry.file_type().is_ok_and(|t| t.is_dir()) {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
        }
    }
    for path in created.iter().filter(|p| !p.starts_with(data_dir)) {
        let _ = std::fs::remove_file(path);
    }
}
