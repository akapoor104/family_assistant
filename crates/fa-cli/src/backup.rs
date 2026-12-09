//! `fa-cli backup`: one encrypted backup into the backup folder, then
//! pruning to the retention policy (ARCHITECTURE section 11).

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDateTime, Utc};

use crate::archive::{self, Contents, DB_FILE, FORMAT, Manifest, TEMP_PREFIX};
use crate::fsutil;
use crate::retention::{self, Policy};

const NAME_PREFIX: &str = "fa-backup-";
const NAME_SUFFIX: &str = ".tar.gz.age";
const NAME_TIME: &str = "%Y%m%dT%H%M%SZ";

/// What to back up and where.
pub struct Request<'a> {
    pub data_dir: &'a Path,
    pub backup_dir: &'a Path,
    pub recipient: &'a age::pq::Recipient,
    /// Configuration files; each is stored under its file name.
    pub config: &'a [PathBuf],
    pub prune: bool,
    pub now: DateTime<Utc>,
}

/// What a backup did.
#[derive(Debug)]
pub struct Report {
    pub path: PathBuf,
    pub bytes: u64,
    pub warnings: Vec<String>,
    pub pruned: Vec<PathBuf>,
}

/// File name of a backup taken at `time`.
#[must_use]
pub fn file_name(time: DateTime<Utc>) -> String {
    format!("{NAME_PREFIX}{}{NAME_SUFFIX}", time.format(NAME_TIME))
}

/// The time in a backup file name, or `None` if it is not one.
#[must_use]
pub fn parse_file_name(name: &str) -> Option<DateTime<Utc>> {
    let stamp = name.strip_prefix(NAME_PREFIX)?.strip_suffix(NAME_SUFFIX)?;
    NaiveDateTime::parse_from_str(stamp, NAME_TIME)
        .ok()
        .map(|t| t.and_utc())
}

/// Takes one backup.
pub async fn run(req: &Request<'_>) -> Result<Report> {
    let db = req.data_dir.join(DB_FILE);
    if !db.is_file() {
        bail!("no database at {}", db.display());
    }
    if fa_store::rotate::marker_exists(&db) {
        bail!(
            "a master key rotation was interrupted, so the data is in a mixed state: run \
             `fa-cli key rotate` again to finish it before taking a backup"
        );
    }
    let config = req
        .config
        .iter()
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .with_context(|| format!("no file name in {}", path.display()))?;
            archive::check_config_name(name)?;
            Ok((name.to_owned(), path.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut names: Vec<_> = config.iter().map(|(n, _)| n.clone()).collect();
    names.sort();
    names.dedup();
    if names.len() != config.len() {
        bail!("two configuration files have the same name");
    }

    fsutil::create_private_dirs(req.backup_dir, None)?;
    let name = file_name(req.now);
    let path = req.backup_dir.join(&name);
    if path.exists() {
        bail!("{} already exists", path.display());
    }

    // The snapshot sits beside the live database, so it never leaves the
    // folder that already holds the same data in plain form.
    let temp = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempdir_in(req.data_dir)
        .with_context(|| format!("making a temporary folder in {}", req.data_dir.display()))?;
    let snapshot = temp.path().join(DB_FILE);
    fa_store::snapshot_database(&db, &snapshot)
        .await
        .context("snapshot of the database")?;
    let db_migrations = fa_store::check_database(&snapshot)
        .await
        .context("checking the snapshot")?;

    let manifest = Manifest {
        format: FORMAT,
        created_at: req.now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        fa_version: env!("CARGO_PKG_VERSION").to_owned(),
        db_migrations,
        config: config.iter().map(|(n, _)| n.clone()).collect(),
    };
    let contents = Contents {
        data_dir: req.data_dir,
        db_snapshot: &snapshot,
        config: &config,
    };

    let partial = req.backup_dir.join(format!(".{name}.partial"));
    let written = write_partial(&partial, req.recipient, &manifest, &contents);
    drop(temp);
    let (bytes, warnings) = match written {
        Ok(done) => done,
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            return Err(e);
        }
    };
    std::fs::rename(&partial, &path)
        .with_context(|| format!("renaming into {}", path.display()))?;
    fsutil::sync_dir(req.backup_dir)?;

    let pruned = if req.prune {
        prune(req.backup_dir, Policy::DEFAULT)?
    } else {
        Vec::new()
    };
    Ok(Report {
        path,
        bytes,
        warnings,
        pruned,
    })
}

fn write_partial(
    partial: &Path,
    recipient: &age::pq::Recipient,
    manifest: &Manifest,
    contents: &Contents<'_>,
) -> Result<(u64, Vec<String>)> {
    let file = fsutil::create_private_file(partial)?;
    let (out, warnings) = archive::write(BufWriter::new(file), recipient, manifest, contents)?;
    let mut file = out.into_inner().map_err(|e| e.into_error())?;
    file.flush()?;
    file.sync_all()?;
    Ok((file.metadata()?.len(), warnings))
}

/// Deletes backups in `dir` that the policy does not keep. Only files named
/// like backups are considered. Returns what was deleted.
pub fn prune(dir: &Path, policy: Policy) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        if let Some(time) = entry.file_name().to_str().and_then(parse_file_name) {
            found.push((time, entry.path()));
        }
    }
    let times: Vec<_> = found.iter().map(|(t, _)| *t).collect();
    let keep = retention::keep(&times, policy);
    let mut deleted = Vec::new();
    for (i, (_, path)) in found.into_iter().enumerate() {
        if !keep.contains(&i) {
            std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
            deleted.push(path);
        }
    }
    deleted.sort();
    if !deleted.is_empty() {
        fsutil::sync_dir(dir)?;
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn file_names_round_trip() {
        let t = Utc.with_ymd_and_hms(2026, 12, 6, 2, 0, 5).unwrap();
        assert_eq!(file_name(t), "fa-backup-20261206T020005Z.tar.gz.age");
        assert_eq!(parse_file_name(&file_name(t)), Some(t));
        for other in [
            "fa-backup-20261206T020005Z.tar.gz",
            ".fa-backup-20261206T020005Z.tar.gz.age.partial",
            "fa-backup-latest.tar.gz.age",
            "notes.txt",
        ] {
            assert_eq!(parse_file_name(other), None, "{other}");
        }
    }

    #[test]
    fn prune_removes_only_old_backups() {
        let dir = tempfile::tempdir().unwrap();
        let first = Utc.with_ymd_and_hms(2026, 10, 1, 2, 0, 0).unwrap();
        for d in 0..60 {
            std::fs::write(dir.path().join(file_name(first + Duration::days(d))), b"x").unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), b"keep me").unwrap();
        std::fs::write(dir.path().join(".fa-backup-x.partial"), b"in progress").unwrap();

        let deleted = prune(dir.path(), Policy::DEFAULT).unwrap();
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(deleted.len() + left.len(), 62);
        assert!(left.contains(&"notes.txt".to_owned()));
        assert!(left.contains(&".fa-backup-x.partial".to_owned()));
        assert!(left.contains(&file_name(first + Duration::days(59))));
        // Last backup Sunday 29 Nov: 7 daily (23-29 Nov), 3 earlier Sundays
        // (22, 15, 8 Nov) and the October month end.
        assert_eq!(left.len() - 2, 7 + 3 + 1);
        // Running again changes nothing.
        assert!(prune(dir.path(), Policy::DEFAULT).unwrap().is_empty());
    }
}
