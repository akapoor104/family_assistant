//! `fa-cli key rotate`: replaces the master key and re-encrypts everything
//! sealed under it (ARCHITECTURE section 14, DECISIONS 805 to 812).
//!
//! The server must be stopped. A backup is taken first (the tool refuses
//! without the means to take one). The new key is written beside the old as
//! `<key file>.new` before any data is touched, so an interrupted run is
//! finished by running the command again; the old key stays as
//! `<key file>.old` afterwards.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fa_store::MasterKey;
use fa_store::rotate;

use crate::archive::DB_FILE;
use crate::owner::Owner;
use crate::{backup, fsutil, keyfile, restore, sheet};

/// What to rotate and how to back up first.
pub struct Request<'a> {
    pub data_dir: &'a Path,
    pub key_file: &'a Path,
    pub backup_dir: Option<&'a Path>,
    pub recipient: Option<&'a age::pq::Recipient>,
    pub config: &'a [PathBuf],
    pub owner: Option<Owner>,
    pub now: chrono::DateTime<chrono::Utc>,
}

/// What a rotation did.
#[derive(Debug)]
pub struct Report {
    /// Sealed values found.
    pub values: usize,
    /// Of those, re-sealed in this run.
    pub resealed: usize,
    /// The backup taken first, if this run took one.
    pub backup: Option<PathBuf>,
    /// Where the previous key now lives.
    pub old_key_file: PathBuf,
    /// Section 1 of the recovery sheet for the new key.
    pub sheet_section: zeroize::Zeroizing<String>,
    /// Attachments the database lists but whose file is missing.
    pub missing_files: usize,
    /// True when an earlier, interrupted run had already done everything but
    /// the cleanup.
    pub only_cleaned_up: bool,
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Rotates the master key.
pub async fn run(req: &Request<'_>) -> Result<Report> {
    let db = req.data_dir.join(DB_FILE);
    if !db.is_file() {
        bail!("no database at {}", db.display());
    }
    let new_file = sibling(req.key_file, ".new");
    let old_file = sibling(req.key_file, ".old");
    let resuming = rotate::marker_exists(&db);

    // Interrupted between the two renames that swap the key files.
    if resuming && !req.key_file.exists() && old_file.exists() && new_file.exists() {
        std::fs::rename(&new_file, req.key_file).context("putting the new key file in place")?;
    }
    // Everything was done but the marker: nothing left to re-encrypt.
    if resuming && old_file.exists() && !new_file.exists() {
        let key = keyfile::read(req.key_file)?;
        rotate::ensure_offline(&db).await?;
        rotate::verify(&db, &key)
            .await
            .context("the key in the key file does not open the database")?;
        rotate::clear_marker(&db)?;
        return Ok(Report {
            values: 0,
            resealed: 0,
            backup: None,
            old_key_file: old_file,
            sheet_section: sheet::master_key_section(&key),
            missing_files: 0,
            only_cleaned_up: true,
        });
    }

    if !resuming && old_file.exists() {
        bail!(
            "{} already exists from an earlier rotation. Move it somewhere safe (or delete it \
             once the recovery sheet is updated and no backup needs it) and run again",
            old_file.display()
        );
    }
    if !resuming && new_file.exists() {
        bail!(
            "{} exists but no rotation is in progress. Delete it and run again",
            new_file.display()
        );
    }
    let old = keyfile::read(req.key_file)?;
    rotate::ensure_offline(&db).await?;

    // A backup first, unless an earlier run of this rotation took one.
    let mut backed_up = None;
    if !resuming {
        let (Some(dir), Some(recipient)) = (req.backup_dir, req.recipient) else {
            bail!(
                "a backup is taken before the key changes: give --to (FA_BACKUP_DIR) and \
                 --recipient (FA_BACKUP_RECIPIENT)"
            );
        };
        // Refuse early if the current key does not open the data at all.
        rotate::verify(&db, &old)
            .await
            .context("the key file does not open this database; nothing was changed")?;
        let report = backup::run(&backup::Request {
            data_dir: req.data_dir,
            backup_dir: dir,
            recipient,
            config: req.config,
            prune: false,
            now: req.now,
        })
        .await
        .context("the backup before rotation failed; nothing was changed")?;
        backed_up = Some(report.path);
    }

    // The new key goes to disk before any data changes, so a re-run finds it.
    let created_new = !new_file.exists();
    let new = if created_new {
        let key = MasterKey::generate()?;
        keyfile::write_new(&new_file, &key, req.owner)?;
        key
    } else {
        keyfile::read(&new_file)?
    };

    let report = match rotate::rotate(&db, &old, &new).await {
        Ok(report) => report,
        Err(e) => {
            // Nothing was changed (no marker): do not leave the unused key.
            if created_new && !rotate::marker_exists(&db) {
                let _ = std::fs::remove_file(&new_file);
            }
            return Err(e.into());
        }
    };
    rotate::verify(&db, &new)
        .await
        .context("the data does not open with the new key; the old key file was not touched")?;

    // Swap the key files. A crash between the renames is repaired above.
    std::fs::rename(req.key_file, &old_file).context("keeping the old key file")?;
    std::fs::rename(&new_file, req.key_file).context("putting the new key file in place")?;
    if let Some(dir) = req.key_file.parent().filter(|p| !p.as_os_str().is_empty()) {
        fsutil::sync_dir(dir)?;
    }
    rotate::clear_marker(&db)?;
    if let Some(owner) = req.owner {
        restore::chown_tree(req.data_dir, owner)?;
    }
    Ok(Report {
        values: report.values,
        resealed: report.resealed,
        backup: backed_up,
        old_key_file: old_file,
        sheet_section: sheet::master_key_section(&new),
        missing_files: report.missing_files,
        only_cleaned_up: false,
    })
}
