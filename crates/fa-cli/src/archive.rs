//! The backup file format.
//!
//! A backup is a tar archive, gzip-compressed, then encrypted with age to the
//! backup recipient (a hybrid post-quantum key whose secret half is only on
//! the recovery sheet). age authenticates the whole file, so a damaged or
//! altered backup fails to open rather than restoring wrong data.
//!
//! Inside, in this order:
//!
//! | Path | What |
//! |---|---|
//! | `manifest.json` | [`Manifest`]: format version, time, versions, config names |
//! | `data/...` | The data folder: everything except the live database files |
//! | `data/fa.db` | A consistent snapshot of the database |
//! | `config/<name>` | Configuration files named at backup time, e.g. `.env` |
//!
//! Only regular files and folders are stored. Unpacking accepts nothing else
//! and refuses any path that is absolute, empty or climbs with `..`.

use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use tar::{EntryType, Header};

use crate::fsutil;
use crate::owner::Owner;

/// Version of this layout; restore refuses anything else.
pub const FORMAT: u32 = 1;
/// Name of the database file in the data folder (`fa-server` uses it).
pub const DB_FILE: &str = "fa.db";
/// Prefix of the temporary folder a backup makes inside the data folder.
pub const TEMP_PREFIX: &str = ".fa-backup-";

const MANIFEST: &str = "manifest.json";
const MANIFEST_MAX: u64 = 64 * 1024;

/// What a backup says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// [`FORMAT`].
    pub format: u32,
    /// When the snapshot was taken, RFC 3339 UTC.
    pub created_at: String,
    /// Version of the `fa-cli` that wrote it.
    pub fa_version: String,
    /// Migrations applied to the database snapshot.
    pub db_migrations: i64,
    /// Names of the configuration files under `config/`.
    pub config: Vec<String>,
}

/// Files to put in a backup.
pub struct Contents<'a> {
    /// The live data folder.
    pub data_dir: &'a Path,
    /// The database snapshot, stored as `data/fa.db`.
    pub db_snapshot: &'a Path,
    /// Configuration files, stored as `config/<name>`.
    pub config: &'a [(String, PathBuf)],
}

/// Whether a top-level name in the data folder belongs to the live database
/// or a backup in progress, and so is not copied.
fn skipped_at_top(name: &str) -> bool {
    name == DB_FILE
        || ["-wal", "-shm", "-journal"]
            .iter()
            .any(|s| name.strip_prefix(DB_FILE) == Some(s))
        || name.starts_with(TEMP_PREFIX)
}

/// A configuration file name: one plain path component.
pub fn check_config_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0']),
        "invalid configuration file name {name:?}"
    );
    Ok(())
}

/// Writes an encrypted backup to `out` and returns it, with warnings about
/// anything that was left out.
pub fn write<W: Write>(
    out: W,
    recipient: &age::pq::Recipient,
    manifest: &Manifest,
    contents: &Contents<'_>,
) -> Result<(W, Vec<String>)> {
    let encryptor =
        age::Encryptor::with_recipients(std::iter::once(recipient as &dyn age::Recipient))
            .context("setting up encryption")?;
    let encrypted = encryptor.wrap_output(out)?;
    let mut tar = tar::Builder::new(GzEncoder::new(encrypted, Compression::default()));
    let mut warnings = Vec::new();

    let json = serde_json::to_vec_pretty(manifest)?;
    tar.append_data(
        &mut file_header(json.len() as u64, 0),
        MANIFEST,
        json.as_slice(),
    )?;

    append_dir(&mut tar, contents.data_dir, "data", true, &mut warnings)?;
    append_file(&mut tar, contents.db_snapshot, &format!("data/{DB_FILE}"))?;
    for (name, path) in contents.config {
        check_config_name(name)?;
        append_file(&mut tar, path, &format!("config/{name}"))?;
    }

    let gz = tar.into_inner()?;
    let encrypted = gz.finish()?;
    let out = encrypted.finish()?;
    Ok((out, warnings))
}

fn file_header(size: u64, mtime: u64) -> Header {
    let mut h = Header::new_gnu();
    h.set_entry_type(EntryType::Regular);
    h.set_size(size);
    h.set_mode(0o600);
    h.set_mtime(mtime);
    h
}

fn mtime(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn append_file<W: Write>(tar: &mut tar::Builder<W>, path: &Path, name: &str) -> Result<()> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let meta = file.metadata()?;
    tar.append_data(&mut file_header(meta.len(), mtime(&meta)), name, file)
        .with_context(|| format!("adding {}", path.display()))
}

fn append_dir<W: Write>(
    tar: &mut tar::Builder<W>,
    dir: &Path,
    name: &str,
    top: bool,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let mut h = Header::new_gnu();
    h.set_entry_type(EntryType::Directory);
    h.set_size(0);
    h.set_mode(0o700);
    tar.append_data(&mut h, format!("{name}/"), io::empty())?;

    let mut entries = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
            warnings.push(format!("skipped {}: name is not UTF-8", path.display()));
            continue;
        };
        if top && skipped_at_top(&file_name) {
            continue;
        }
        let kind = entry.file_type()?;
        let inner = format!("{name}/{file_name}");
        if kind.is_dir() {
            append_dir(tar, &path, &inner, false, warnings)?;
        } else if kind.is_file() {
            append_file(tar, &path, &inner)?;
        } else {
            warnings.push(format!(
                "skipped {}: not a regular file or folder",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Where unpacked files go.
pub struct Destination<'a> {
    /// Receives `data/...`. Must be empty.
    pub data_dir: &'a Path,
    /// Receives `config/...`; when `None`, configuration is skipped. Must
    /// exist already.
    pub config_dir: Option<&'a Path>,
    /// Owner for every file and folder created under the data folder.
    pub owner: Option<Owner>,
}

/// What came out of a backup.
#[derive(Debug)]
pub struct Unpacked {
    pub manifest: Manifest,
    /// Regular files written under the data folder.
    pub data_files: usize,
    /// Configuration files written.
    pub config_written: Vec<PathBuf>,
    /// Configuration files left out because no folder was given.
    pub config_skipped: Vec<String>,
    /// Configuration files left out because one already exists there; it is
    /// never replaced.
    pub config_kept: Vec<PathBuf>,
}

/// Decrypts and unpacks a backup. Every path created is pushed to `created`
/// as it is made, so the caller can remove them if this fails part way.
pub fn read<R: Read>(
    input: R,
    identity: &age::pq::Identity,
    dest: &Destination<'_>,
    created: &mut Vec<PathBuf>,
) -> Result<Unpacked> {
    let decryptor = age::Decryptor::new(BufReader::new(input)).context("not a backup file")?;
    let plain = decryptor
        .decrypt(std::iter::once(identity as &dyn age::Identity))
        .context("cannot open the backup with this backup secret key")?;
    let mut tar = tar::Archive::new(GzDecoder::new(plain));
    let mut entries = tar.entries()?;

    let manifest = {
        let mut first = entries.next().context("the backup is empty")??;
        ensure!(
            entry_path(&first)? == [MANIFEST] && first.header().entry_type() == EntryType::Regular,
            "the backup does not start with its manifest"
        );
        ensure!(first.size() <= MANIFEST_MAX, "the manifest is too large");
        let mut json = Vec::new();
        first.read_to_end(&mut json)?;
        let manifest: Manifest = serde_json::from_slice(&json).context("reading the manifest")?;
        ensure!(
            manifest.format == FORMAT,
            "backup format {} is not supported by this fa-cli (format {FORMAT})",
            manifest.format
        );
        manifest
    };
    for name in &manifest.config {
        check_config_name(name)?;
    }

    let mut out = Unpacked {
        manifest,
        data_files: 0,
        config_written: Vec::new(),
        config_skipped: Vec::new(),
        config_kept: Vec::new(),
    };
    let mut have_db = false;
    for entry in entries {
        let mut entry = entry?;
        let owned = entry_path(&entry)?;
        let parts: Vec<&str> = owned.iter().map(String::as_str).collect();
        let kind = entry.header().entry_type();
        let (target, is_config) = match parts.as_slice() {
            ["data"] if kind == EntryType::Directory => continue,
            ["data", rest @ ..] => (join(dest.data_dir, rest), false),
            ["config", name] if kind == EntryType::Regular => {
                ensure!(
                    out.manifest.config.iter().any(|n| n == name),
                    "configuration file {name:?} is not in the manifest"
                );
                match dest.config_dir {
                    // An existing file is the admin's current settings.
                    Some(dir) if dir.join(name).symlink_metadata().is_ok() => {
                        out.config_kept.push(dir.join(name));
                        continue;
                    }
                    Some(dir) => (dir.join(name), true),
                    None => {
                        out.config_skipped.push((*name).to_owned());
                        continue;
                    }
                }
            }
            _ => bail!("unexpected entry {:?} in the backup", parts.join("/")),
        };
        if let Some(parent) = target.parent().filter(|_| !is_config) {
            create_dirs(parent, dest, created)?;
        }
        match kind {
            EntryType::Directory if !is_config => create_dirs(&target, dest, created)?,
            EntryType::Regular => {
                let mut file = fsutil::create_private_file(&target)?;
                created.push(target.clone());
                io::copy(&mut entry, &mut file)
                    .and_then(|_| file.sync_all())
                    .with_context(|| format!("writing {}", target.display()))?;
                if let Some(owner) = dest.owner.filter(|_| !is_config) {
                    owner.apply(&target)?;
                }
                if is_config {
                    out.config_written.push(target);
                } else {
                    out.data_files += 1;
                    have_db |= parts == ["data", DB_FILE];
                }
            }
            _ => bail!(
                "entry {:?} is not a regular file or folder",
                parts.join("/")
            ),
        }
    }
    ensure!(have_db, "the backup holds no database");
    Ok(out)
}

fn create_dirs(dir: &Path, dest: &Destination<'_>, created: &mut Vec<PathBuf>) -> Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        create_dirs(parent, dest, created)?;
    }
    fsutil::create_private_dirs(dir, dest.owner)?;
    created.push(dir.to_owned());
    Ok(())
}

fn join(base: &Path, parts: &[&str]) -> PathBuf {
    parts.iter().fold(base.to_owned(), |p, c| p.join(c))
}

/// The entry's path as plain components. Refuses absolute paths, `.`, `..`
/// and empty components, so nothing lands outside the destination.
fn entry_path<R: Read>(entry: &tar::Entry<'_, R>) -> Result<Vec<String>> {
    let bytes = entry.path_bytes();
    let raw = std::str::from_utf8(&bytes).context("entry name is not UTF-8")?;
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    let parts: Vec<String> = trimmed.split('/').map(str::to_owned).collect();
    ensure!(
        !trimmed.is_empty()
            && parts
                .iter()
                .all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', '\0'])),
        "unsafe entry name {raw:?} in the backup"
    );
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        identity: age::pq::Identity,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let data = root.join("data");
        std::fs::create_dir_all(data.join("files/ab")).unwrap();
        std::fs::write(data.join("files/ab/receipt.bin"), b"receipt bytes").unwrap();
        std::fs::write(data.join("fa.db"), b"live db").unwrap();
        std::fs::write(data.join("fa.db-wal"), b"wal").unwrap();
        std::fs::write(data.join("fa.db-shm"), b"shm").unwrap();
        std::fs::create_dir(data.join(".fa-backup-x")).unwrap();
        std::fs::write(data.join(".fa-backup-x/fa.db"), b"temp").unwrap();
        std::fs::create_dir(data.join("empty")).unwrap();
        std::fs::write(root.join("snapshot.db"), b"snapshot db").unwrap();
        std::fs::write(root.join("env"), b"FA_PUBLIC_URL=https://x\n").unwrap();
        Fixture {
            _dir: dir,
            root,
            identity: age::pq::Identity::generate(),
        }
    }

    fn manifest() -> Manifest {
        Manifest {
            format: FORMAT,
            created_at: "2026-12-06T02:00:00Z".into(),
            fa_version: "0.1.0".into(),
            db_migrations: 1,
            config: vec![".env".into()],
        }
    }

    fn backup(f: &Fixture) -> Vec<u8> {
        let config = [(".env".to_owned(), f.root.join("env"))];
        let contents = Contents {
            data_dir: &f.root.join("data"),
            db_snapshot: &f.root.join("snapshot.db"),
            config: &config,
        };
        let (bytes, warnings) =
            write(Vec::new(), &f.identity.to_public(), &manifest(), &contents).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        bytes
    }

    fn restore(
        bytes: &[u8],
        identity: &age::pq::Identity,
        data: &Path,
        config: Option<&Path>,
    ) -> (Result<Unpacked>, Vec<PathBuf>) {
        let mut created = Vec::new();
        let dest = Destination {
            data_dir: data,
            config_dir: config,
            owner: None,
        };
        (read(bytes, identity, &dest, &mut created), created)
    }

    #[test]
    fn round_trip_restores_data_snapshot_and_config() {
        let f = fixture();
        let bytes = backup(&f);
        let out = f.root.join("out");
        let (result, _) = restore(&bytes, &f.identity, &out.join("data"), Some(&out));
        let unpacked = result.unwrap();
        assert_eq!(unpacked.manifest, manifest());
        assert_eq!(unpacked.data_files, 2);
        assert_eq!(unpacked.config_written, [out.join(".env")]);

        let data = out.join("data");
        assert_eq!(std::fs::read(data.join("fa.db")).unwrap(), b"snapshot db");
        assert_eq!(
            std::fs::read(data.join("files/ab/receipt.bin")).unwrap(),
            b"receipt bytes"
        );
        assert!(data.join("empty").is_dir());
        for skipped in ["fa.db-wal", "fa.db-shm", ".fa-backup-x"] {
            assert!(!data.join(skipped).exists(), "{skipped}");
        }
        assert_eq!(
            std::fs::read(out.join(".env")).unwrap(),
            b"FA_PUBLIC_URL=https://x\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&data.join("fa.db")), 0o600);
            assert_eq!(mode(&data.join("files")), 0o700);
            assert_eq!(mode(&out.join(".env")), 0o600);
        }
    }

    #[test]
    fn backup_is_encrypted() {
        let f = fixture();
        let bytes = backup(&f);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("age-encryption.org/v1"));
        for plain in ["receipt", "snapshot", "FA_PUBLIC_URL", "manifest"] {
            assert!(!text.contains(plain), "{plain}");
        }
    }

    #[test]
    fn config_is_skipped_without_a_folder_and_never_overwritten() {
        let f = fixture();
        let bytes = backup(&f);
        let (result, _) = restore(&bytes, &f.identity, &f.root.join("a"), None);
        assert_eq!(result.unwrap().config_skipped, [".env"]);

        std::fs::write(f.root.join(".env"), b"x").unwrap();
        let (result, created) = restore(&bytes, &f.identity, &f.root.join("c"), Some(&f.root));
        let unpacked = result.unwrap();
        assert_eq!(unpacked.config_kept, [f.root.join(".env")]);
        assert!(unpacked.config_written.is_empty());
        assert!(!created.contains(&f.root.join(".env")));
        assert_eq!(std::fs::read(f.root.join(".env")).unwrap(), b"x");
    }

    #[test]
    fn wrong_key_or_damaged_file_is_refused() {
        let f = fixture();
        let bytes = backup(&f);
        let other = age::pq::Identity::generate();
        let (result, created) = restore(&bytes, &other, &f.root.join("x"), None);
        assert!(
            format!("{:#}", result.unwrap_err()).contains("backup secret key"),
            "wrong error"
        );
        assert!(created.is_empty());

        let mut damaged = bytes.clone();
        let mid = damaged.len() / 2;
        damaged[mid] ^= 1;
        let (result, _) = restore(&damaged, &f.identity, &f.root.join("y"), None);
        assert!(result.is_err());

        let (result, _) = restore(b"not a backup", &f.identity, &f.root.join("z"), None);
        assert!(result.is_err());
    }

    /// Encrypts a hand-made tar, for archives `write` would never produce.
    fn encrypt_raw(identity: &age::pq::Identity, entries: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, kind, body) in entries {
            let mut h = Header::new_old();
            // Written into the raw field: `set_path` refuses `..` itself.
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_entry_type(*kind);
            h.set_size(body.len() as u64);
            h.set_mode(0o600);
            h.set_cksum();
            tar.append(&h, *body).unwrap();
        }
        let raw = tar.into_inner().unwrap();
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&raw).unwrap();
        let gz = gz.finish().unwrap();
        let recipient = identity.to_public();
        let enc =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                .unwrap();
        let mut w = enc.wrap_output(Vec::new()).unwrap();
        w.write_all(&gz).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn hostile_archives_are_refused() {
        let f = fixture();
        let json = serde_json::to_vec(&manifest()).unwrap();
        let m = ("manifest.json", EntryType::Regular, json.as_slice());
        let db = ("data/fa.db", EntryType::Regular, &b"db"[..]);
        let cases: Vec<Vec<(&str, EntryType, &[u8])>> = vec![
            vec![m, ("data/../escape", EntryType::Regular, b"x")],
            vec![m, ("/etc/escape", EntryType::Regular, b"x")],
            vec![m, ("data//x", EntryType::Regular, b"x")],
            vec![m, ("data/link", EntryType::Symlink, b"")],
            vec![m, ("other/x", EntryType::Regular, b"x")],
            vec![m, ("config/unlisted", EntryType::Regular, b"x")],
            vec![db, m],
            vec![m],
        ];
        for (i, entries) in cases.iter().enumerate() {
            let bytes = encrypt_raw(&f.identity, entries);
            let target = f.root.join(format!("h{i}"));
            let (result, _) = restore(&bytes, &f.identity, &target.join("data"), Some(&target));
            assert!(result.is_err(), "case {i} was accepted");
        }
        assert!(!f.root.join("escape").exists());

        let ok = encrypt_raw(&f.identity, &[m, db]);
        let (result, _) = restore(&ok, &f.identity, &f.root.join("ok/data"), None);
        assert_eq!(result.unwrap().data_files, 1);
    }

    #[test]
    fn config_names_are_single_components() {
        for good in [".env", "settings.toml"] {
            assert!(check_config_name(good).is_ok());
        }
        for bad in ["", ".", "..", "a/b", "a\\b"] {
            assert!(check_config_name(bad).is_err(), "{bad}");
        }
    }
}
