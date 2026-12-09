//! Attachments (DATA_FORMATS section 8).
//!
//! Metadata lives in the `files` table. The bytes are sealed with the
//! `files` key (AAD: id, plugin and subject) and kept in
//! `<database folder>/files/<id>`, so a backup of the data folder carries
//! them. At most [`MAX_FILE_BYTES`]; only the types [`sniff`] recognises.
//!
//! A file belongs to one plugin and subject. Saving a record whose body
//! names a file's id links the file to that record; a file is removed when
//! the last record linking it is deleted or stops naming it, and a file
//! never linked is removed [`PENDING_HOURS`] after upload by [`Files::sweep`].

use std::path::{Path, PathBuf};

use fa_core::{DataClass, FileId, MemberId, PluginId, Subject, Timestamp};
use serde_json::{Value, json};
use sqlx::{Sqlite, SqlitePool, Transaction};
use zeroize::Zeroizing;

use crate::crypto::FieldCipher;
use crate::error::StoreError;
use crate::time;

/// Largest file accepted: 20 MiB.
pub const MAX_FILE_BYTES: usize = 20 * 1024 * 1024;
/// Longest file name kept, in characters.
pub const MAX_NAME_CHARS: usize = 255;
/// Hours an upload may wait to be linked to a record.
pub const PENDING_HOURS: i64 = 24;
/// Seconds before bytes on disk with no row are treated as left over.
const STRAY_SECS: u64 = 3600;
const TEMP_PREFIX: &str = ".tmp-";

/// The media type of `bytes`, judged by content: JPEG, PNG, GIF, WebP,
/// HEIC, PDF, or UTF-8 text without NUL characters. `None` for anything else.
#[must_use]
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(b"\xFF\xD8\xFF") {
        return Some("image/jpeg");
    }
    if starts(b"\x89PNG\r\n\x1A\n") {
        return Some("image/png");
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if [b"heic", b"heix", b"heim", b"heis", b"mif1", b"msf1"]
            .iter()
            .any(|b| brand == *b)
        {
            return Some("image/heic");
        }
    }
    if starts(b"%PDF-") {
        return Some("application/pdf");
    }
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if !text.contains(&0) && std::str::from_utf8(text).is_ok() {
        return Some("text/plain");
    }
    None
}

/// A file name safe to store and show: the last path component, without
/// control characters, at most [`MAX_NAME_CHARS`] characters.
#[must_use]
pub fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "file".to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// An upload to store.
#[derive(Debug, Clone)]
pub struct NewFile {
    /// The plugin it is for.
    pub plugin: PluginId,
    /// Whose it is.
    pub subject: Subject,
    /// The name it was uploaded with.
    pub name: String,
    /// How it is labelled.
    pub data_class: DataClass,
    /// Who uploaded it.
    pub uploaded_by: MemberId,
}

/// A stored file's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    /// `fil_` id.
    pub id: FileId,
    /// The plugin it belongs to.
    pub plugin: PluginId,
    /// Whose it is.
    pub subject: Subject,
    /// Display name.
    pub name: String,
    /// Media type, judged by content.
    pub media_type: String,
    /// Size in bytes.
    pub size: u64,
    /// Its label.
    pub data_class: DataClass,
    /// Who uploaded it.
    pub uploaded_by: MemberId,
    /// When.
    pub at: Timestamp,
    /// Whether a record has ever named it.
    pub linked: bool,
}

impl StoredFile {
    /// The file reference (`file-ref.schema.json`).
    #[must_use]
    pub fn to_ref(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "type": self.media_type,
            "size": self.size,
            "data_class": class_str(self.data_class),
            "uploaded_by": self.uploaded_by,
            "at": self.at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        })
    }
}

pub(crate) fn class_str(class: DataClass) -> &'static str {
    match class {
        DataClass::Public => "public",
        DataClass::Personal => "personal",
        DataClass::Sensitive => "sensitive",
    }
}

/// Where the sealed bytes live.
pub(crate) struct Vault {
    dir: PathBuf,
    cipher: FieldCipher,
    /// Keeps an in-memory store's folder alive.
    _temp: Option<tempfile::TempDir>,
}

impl Vault {
    /// `dir` is created (mode 700 on Unix) if missing.
    pub(crate) fn open(dir: PathBuf, cipher: FieldCipher) -> Result<Self, StoreError> {
        create_private_dir(&dir)?;
        Ok(Self {
            dir,
            cipher,
            _temp: None,
        })
    }

    /// A vault in a fresh temporary folder, removed with the store.
    pub(crate) fn temporary(cipher: FieldCipher) -> Result<Self, StoreError> {
        let temp = tempfile::Builder::new()
            .prefix("fa-files-")
            .tempdir()
            .map_err(|_| StoreError::InvalidPath("temporary files folder"))?;
        Ok(Self {
            dir: temp.path().to_owned(),
            cipher,
            _temp: Some(temp),
        })
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    async fn write(&self, f: &StoredFile, bytes: &[u8]) -> Result<(), StoreError> {
        let sealed = self.cipher.seal(bytes, &aad(f))?;
        let temp = self.dir.join(format!("{TEMP_PREFIX}{}", f.id));
        tokio::fs::write(&temp, sealed).await.map_err(io_error)?;
        let file = tokio::fs::File::open(&temp).await.map_err(io_error)?;
        file.sync_all().await.map_err(io_error)?;
        tokio::fs::rename(&temp, self.path(f.id.as_str()))
            .await
            .map_err(io_error)
    }

    async fn read(&self, f: &StoredFile) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        match tokio::fs::read(self.path(f.id.as_str())).await {
            Ok(sealed) => Ok(Some(self.cipher.open(&sealed, &aad(f))?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(e)),
        }
    }

    pub(crate) async fn remove(&self, id: &str) {
        match tokio::fs::remove_file(self.path(id)).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // Left for the sweep.
            Err(_) => {}
        }
    }
}

fn create_private_dir(dir: &Path) -> Result<(), StoreError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .map_err(|_| StoreError::InvalidPath("files folder cannot be created"))
}

fn io_error(_: std::io::Error) -> StoreError {
    StoreError::InvalidPath("files folder is not usable")
}

fn aad(f: &StoredFile) -> Vec<u8> {
    aad_parts(f.id.as_str(), f.plugin.as_str(), f.subject.as_str())
}

pub(crate) fn aad_parts(id: &str, plugin: &str, subject: &str) -> Vec<u8> {
    let mut aad = b"file\0".to_vec();
    for part in [id, plugin, subject] {
        aad.extend_from_slice(part.as_bytes());
        aad.push(0);
    }
    aad
}

fn new_id() -> Result<FileId, StoreError> {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| StoreError::Random)?;
    let body: String = random
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(b & 0x1f)]))
        .collect();
    FileId::parse(format!("fil_{body}")).map_err(|_| StoreError::Corrupt("files.id"))
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    plugin: String,
    subject: String,
    name: String,
    r#type: String,
    size: i64,
    data_class: String,
    uploaded_by: String,
    created_at: String,
    linked: i64,
}

impl Row {
    fn decode(self) -> Result<StoredFile, StoreError> {
        let corrupt = || StoreError::Corrupt("files");
        Ok(StoredFile {
            id: FileId::parse(self.id).map_err(|_| corrupt())?,
            plugin: PluginId::parse(self.plugin).map_err(|_| corrupt())?,
            subject: Subject::parse(self.subject).map_err(|_| corrupt())?,
            name: self.name,
            media_type: self.r#type,
            size: u64::try_from(self.size).map_err(|_| corrupt())?,
            data_class: match self.data_class.as_str() {
                "public" => DataClass::Public,
                "personal" => DataClass::Personal,
                "sensitive" => DataClass::Sensitive,
                _ => return Err(corrupt()),
            },
            uploaded_by: MemberId::parse(self.uploaded_by).map_err(|_| corrupt())?,
            at: time::from_db(&self.created_at, "files.created_at")?,
            linked: self.linked != 0,
        })
    }
}

macro_rules! columns {
    () => {
        "id, plugin, subject, name, type, size, data_class, uploaded_by, created_at, linked"
    };
}

/// Removes the file if it is dead: linked once, and no link left to an
/// existing record. Returns whether it was removed.
const DELETE_IF_DEAD: &str = "DELETE FROM files WHERE id = ? AND linked = 1 AND NOT EXISTS (
    SELECT 1 FROM file_links l JOIN records r
      ON r.plugin = l.plugin AND r.subject = l.subject AND r.collection = l.collection AND r.id = l.record_id
    WHERE l.file_id = files.id)";

/// Attachments.
pub struct Files<'a> {
    pool: &'a SqlitePool,
    vault: &'a Vault,
}

impl<'a> Files<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, vault: &'a Vault) -> Self {
        Self { pool, vault }
    }

    /// Stores an upload. The type is judged from the bytes; the caller
    /// compares it with the declared one.
    pub async fn put(
        &self,
        new: NewFile,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<StoredFile, StoreError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(StoreError::Invalid("file is larger than 20 MiB"));
        }
        let media_type = sniff(bytes).ok_or(StoreError::Invalid("file type is not accepted"))?;
        let file = StoredFile {
            id: new_id()?,
            plugin: new.plugin,
            subject: new.subject,
            name: clean_name(&new.name),
            media_type: media_type.to_owned(),
            size: bytes.len() as u64,
            data_class: new.data_class,
            uploaded_by: new.uploaded_by,
            at: time::from_db(&time::to_db(&now), "files.created_at")?,
            linked: false,
        };
        // Bytes first: a crash leaves bytes without a row, which the sweep
        // removes, never a row without bytes.
        self.vault.write(&file, bytes).await?;
        let inserted = sqlx::query(
            "INSERT INTO files (id, plugin, subject, name, type, size, data_class, uploaded_by, created_at, linked)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0)",
        )
        .bind(file.id.as_str())
        .bind(file.plugin.as_str())
        .bind(file.subject.as_str())
        .bind(&file.name)
        .bind(&file.media_type)
        .bind(i64::try_from(file.size).map_err(|_| StoreError::Invalid("size"))?)
        .bind(class_str(file.data_class))
        .bind(file.uploaded_by.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await;
        if let Err(e) = inserted {
            self.vault.remove(file.id.as_str()).await;
            return Err(e.into());
        }
        Ok(file)
    }

    /// A file's metadata.
    pub async fn get(&self, id: &FileId) -> Result<Option<StoredFile>, StoreError> {
        let row: Option<Row> =
            sqlx::query_as(concat!("SELECT ", columns!(), " FROM files WHERE id = ?"))
                .bind(id.as_str())
                .fetch_optional(self.pool)
                .await?;
        row.map(Row::decode).transpose()
    }

    /// A file's metadata if it belongs to `plugin` and `subject`.
    pub async fn get_in(
        &self,
        plugin: &PluginId,
        subject: &Subject,
        id: &FileId,
    ) -> Result<Option<StoredFile>, StoreError> {
        Ok(self
            .get(id)
            .await?
            .filter(|f| &f.plugin == plugin && &f.subject == subject))
    }

    /// Whether someone other than the owner may see the file at all
    /// ([`crate::Visibility::OthersView`], DECISIONS 78): it is linked from
    /// at least one existing record that is not marked private. A file only
    /// private records name, or one not linked yet, is the owner's alone.
    pub async fn visible_to_others(&self, id: &FileId) -> Result<bool, StoreError> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM file_links l JOIN records r
               ON r.plugin = l.plugin AND r.subject = l.subject AND r.collection = l.collection AND r.id = l.record_id
             WHERE l.file_id = ? AND r.private = 0 LIMIT 1",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool)
        .await?;
        Ok(row.is_some())
    }

    /// The file's bytes. `None` if the file or its bytes are gone.
    pub async fn read(&self, file: &StoredFile) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        self.vault.read(file).await
    }

    /// Deletes a file and its links. Returns false if there was none.
    pub async fn delete(&self, id: &FileId) -> Result<bool, StoreError> {
        let result = sqlx::query("DELETE FROM files WHERE id = ?")
            .bind(id.as_str())
            .execute(self.pool)
            .await?;
        self.vault.remove(id.as_str()).await;
        Ok(result.rows_affected() > 0)
    }

    /// Removes dead files, uploads never linked within [`PENDING_HOURS`],
    /// and left-over bytes with no row. Returns how many files were removed.
    pub async fn sweep(&self, now: Timestamp) -> Result<usize, StoreError> {
        let mut removed = 0;
        let dead: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM files WHERE linked = 1 AND NOT EXISTS (
               SELECT 1 FROM file_links l JOIN records r
                 ON r.plugin = l.plugin AND r.subject = l.subject AND r.collection = l.collection AND r.id = l.record_id
               WHERE l.file_id = files.id)",
        )
        .fetch_all(self.pool)
        .await?;
        for (id,) in dead {
            removed += usize::from(remove_if_dead(self.pool, self.vault, &id).await?);
        }

        let cutoff = time::to_db(&(now - chrono::Duration::hours(PENDING_HOURS)));
        let stale: Vec<(String,)> =
            sqlx::query_as("DELETE FROM files WHERE linked = 0 AND created_at < ? RETURNING id")
                .bind(&cutoff)
                .fetch_all(self.pool)
                .await?;
        for (id,) in &stale {
            self.vault.remove(id).await;
        }
        removed += stale.len();

        let known: std::collections::HashSet<String> =
            sqlx::query_as::<_, (String,)>("SELECT id FROM files")
                .fetch_all(self.pool)
                .await?
                .into_iter()
                .map(|(id,)| id)
                .collect();
        let mut entries = tokio::fs::read_dir(&self.vault.dir)
            .await
            .map_err(io_error)?;
        while let Some(entry) = entries.next_entry().await.map_err(io_error)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = name.starts_with("fil_") || name.starts_with(TEMP_PREFIX);
            if !ours || known.contains(&name) {
                continue;
            }
            let old = entry
                .metadata()
                .await
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > STRAY_SECS);
            if old {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
        Ok(removed)
    }
}

/// File ids named anywhere in `body`.
fn named_files(body: &Value, out: &mut Vec<String>) {
    match body {
        Value::String(s) if FileId::parse(s.as_str()).is_ok() => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| named_files(v, out)),
        Value::Object(m) => m.values().for_each(|v| named_files(v, out)),
        _ => {}
    }
}

/// The record's current links.
pub(crate) async fn links_of(
    tx: &mut Transaction<'_, Sqlite>,
    plugin: &str,
    subject: &str,
    collection: &str,
    id: &str,
) -> Result<Vec<String>, StoreError> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT file_id FROM file_links WHERE plugin = ? AND subject = ? AND collection = ? AND record_id = ?",
    )
    .bind(plugin)
    .bind(subject)
    .bind(collection)
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(|(f,)| f).collect())
}

/// Replaces the record's links with the files of the same plugin and
/// subject that `body` names (`None`: the record is gone). Returns the
/// files that lost their link to this record.
pub(crate) async fn relink(
    tx: &mut Transaction<'_, Sqlite>,
    plugin: &str,
    subject: &str,
    collection: &str,
    id: &str,
    body: Option<&Value>,
) -> Result<Vec<String>, StoreError> {
    let old = links_of(tx, plugin, subject, collection, id).await?;
    sqlx::query(
        "DELETE FROM file_links WHERE plugin = ? AND subject = ? AND collection = ? AND record_id = ?",
    )
    .bind(plugin)
    .bind(subject)
    .bind(collection)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    let mut named = Vec::new();
    if let Some(body) = body {
        named_files(body, &mut named);
    }
    named.sort();
    named.dedup();
    for file in &named {
        sqlx::query(
            "INSERT OR IGNORE INTO file_links (file_id, plugin, subject, collection, record_id)
             SELECT id, plugin, subject, ?, ? FROM files WHERE id = ? AND plugin = ? AND subject = ?",
        )
        .bind(collection)
        .bind(id)
        .bind(file)
        .bind(plugin)
        .bind(subject)
        .execute(&mut **tx)
        .await?;
        sqlx::query("UPDATE files SET linked = 1 WHERE id = ? AND plugin = ? AND subject = ?")
            .bind(file)
            .bind(plugin)
            .bind(subject)
            .execute(&mut **tx)
            .await?;
    }
    Ok(old.into_iter().filter(|f| !named.contains(f)).collect())
}

/// Removes the file if it is dead (see [`DELETE_IF_DEAD`]).
pub(crate) async fn remove_if_dead(
    pool: &SqlitePool,
    vault: &Vault,
    id: &str,
) -> Result<bool, StoreError> {
    let result = sqlx::query(DELETE_IF_DEAD).bind(id).execute(pool).await?;
    let removed = result.rows_affected() > 0;
    if removed {
        vault.remove(id).await;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing_by_content() {
        assert_eq!(sniff(b"\xFF\xD8\xFF\xE0rest"), Some("image/jpeg"));
        assert_eq!(sniff(b"\x89PNG\r\n\x1A\nrest"), Some("image/png"));
        assert_eq!(sniff(b"GIF89a..."), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"\0\0\0\x18ftypheic\0\0\0\0"), Some("image/heic"));
        assert_eq!(sniff(b"%PDF-1.7\n"), Some("application/pdf"));
        assert_eq!(
            sniff("Warranty until 2029 ✓".as_bytes()),
            Some("text/plain")
        );
        assert_eq!(sniff(b""), Some("text/plain"));
        assert_eq!(sniff(b"MZ\x90\0\x03\0"), None, "executables are refused");
        assert_eq!(sniff(b"PK\x03\x04\x14\0\0\0"), None, "archives are refused");
        assert_eq!(sniff(b"\xFF\xFE\0h\0i"), None, "not UTF-8");
        assert_eq!(sniff(b"<svg\0>"), None);
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("C:\\Users\\a\\receipt.pdf"), "receipt.pdf");
        assert_eq!(clean_name("a\u{0}b\nc.txt"), "abc.txt");
        assert_eq!(clean_name(" .. "), "file");
        assert_eq!(clean_name(&"x".repeat(400)).chars().count(), MAX_NAME_CHARS);
    }

    #[tokio::test]
    async fn only_files_named_by_a_record_that_is_not_private_are_for_others() {
        use crate::{MasterKey, PutOptions, RecordScope, Store, Visibility};

        let store = Store::open_in_memory(&MasterKey::from_bytes([6; 32]))
            .await
            .unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap();
        let plugin = PluginId::parse("notes").unwrap();
        let subject = Subject::parse("m_mom").unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let f = store
                .files()
                .put(
                    NewFile {
                        plugin: plugin.clone(),
                        subject: subject.clone(),
                        name: "a.txt".into(),
                        data_class: DataClass::Personal,
                        uploaded_by: MemberId::parse("m_mom").unwrap(),
                    },
                    b"hello",
                    now,
                )
                .await
                .unwrap();
            ids.push(f.id);
        }
        let scope = RecordScope {
            plugin: plugin.clone(),
            subject: subject.clone(),
            visibility: Visibility::Owner,
        };
        for (id, file, private) in [("a", &ids[0], false), ("b", &ids[1], true)] {
            store
                .records()
                .put(
                    &scope,
                    "notes",
                    id,
                    &json!({ "file": file }),
                    PutOptions {
                        data_class: DataClass::Personal,
                        private,
                        schema: 1,
                    },
                    now,
                )
                .await
                .unwrap();
        }
        let files = store.files();
        assert!(files.visible_to_others(&ids[0]).await.unwrap());
        assert!(!files.visible_to_others(&ids[1]).await.unwrap());
        assert!(!files.visible_to_others(&ids[2]).await.unwrap());
    }
}
