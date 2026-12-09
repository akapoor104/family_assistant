//! Master key rotation: re-encrypts everything sealed under the old key
//! (ARCHITECTURE section 14, DECISIONS 805 to 812).
//!
//! The tool is offline-only and re-runnable. Every sealed value is handled
//! the same way: if it opens with the old key it is re-sealed with the new
//! one; if it already opens with the new key it is left alone; anything else
//! is an error (and the database transaction rolls back).
//!
//! Order, so that an interruption leaves one key fully working or a state
//! that a re-run finishes:
//! 1. a marker file `rotate.pending` is written beside the database; while it
//!    exists [`crate::Store::open`] refuses, so a server never runs on a
//!    half-rotated store;
//! 2. new ciphertext of every attachment is written to `files/<id>.rot`
//!    (the old files are untouched);
//! 3. one SQLite transaction re-seals every database value (the commit point);
//! 4. each `.rot` file is renamed over its attachment.
//!
//! The caller removes the marker with [`clear_marker`] once the key files are
//! swapped.

use std::path::{Path, PathBuf};

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, SqliteConnection};

use crate::crypto::FieldCipher;
use crate::{MasterKey, StoreError};

/// Name of the marker file, in the database's folder.
pub const MARKER: &str = "rotate.pending";
const STAGED_SUFFIX: &str = ".rot";

/// How many sealed values were looked at, and how many needed re-sealing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RotateReport {
    /// Sealed values found (database values and attachments).
    pub values: usize,
    /// Of those, how many were re-sealed in this run (the rest already
    /// opened with the new key).
    pub resealed: usize,
    /// Attachments in the database whose file is missing on disk.
    pub missing_files: usize,
}

fn dir_of(db: &Path) -> PathBuf {
    db.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_owned()
}

/// Is a rotation unfinished in the folder of this database?
#[must_use]
pub fn marker_exists(db: &Path) -> bool {
    dir_of(db).join(MARKER).exists()
}

/// Removes the marker, once the new key file is in place.
pub fn clear_marker(db: &Path) -> Result<(), StoreError> {
    match std::fs::remove_file(dir_of(db).join(MARKER)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(StoreError::InvalidPath("rotation marker cannot be removed")),
    }
}

fn io(_: std::io::Error) -> StoreError {
    StoreError::InvalidPath("files folder is not usable")
}

struct Ciphers {
    secrets: FieldCipher,
    records: FieldCipher,
    notify: FieldCipher,
    tasks: FieldCipher,
    gateway: FieldCipher,
    files: FieldCipher,
}

impl Ciphers {
    fn new(key: &MasterKey) -> Self {
        Self {
            secrets: key.cipher("secrets"),
            records: key.cipher("records"),
            notify: key.cipher("notifications"),
            tasks: key.cipher("tasks"),
            gateway: key.cipher("gateway"),
            files: key.cipher("files"),
        }
    }
}

/// Counts, and re-seals when `new` is given.
struct Pass<'a> {
    old: &'a FieldCipher,
    new: Option<&'a FieldCipher>,
    report: &'a mut RotateReport,
}

impl<'a> Pass<'a> {
    fn set(&mut self, old: &'a FieldCipher, new: Option<&'a FieldCipher>) {
        self.old = old;
        self.new = new;
    }

    /// The value to store: `Some(sealed)` when it changed.
    fn value(&mut self, sealed: &[u8], aad: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.report.values += 1;
        match (self.old.open(sealed, aad), self.new) {
            (Ok(plain), Some(new)) => {
                self.report.resealed += 1;
                Ok(Some(new.seal(&plain, aad)?))
            }
            (Ok(_), None) => Ok(None),
            (Err(e), None) => Err(e),
            (Err(e), Some(new)) => new.open(sealed, aad).map(|_| None).map_err(|_| e),
        }
    }
}

/// Opens a connection that no other process can be using: SQLite refuses
/// exclusive locking while another connection (the server) has the database
/// open in WAL mode.
async fn connect_exclusive(db: &Path) -> Result<SqliteConnection, StoreError> {
    use sqlx::{ConnectOptions, Connection};
    let mut conn = SqliteConnectOptions::new()
        .filename(db)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_millis(0))
        .connect()
        .await?;
    let locked = async {
        sqlx::query("PRAGMA locking_mode = EXCLUSIVE")
            .execute(&mut conn)
            .await?;
        // Taking a write lock now makes SQLite take the exclusive lock.
        sqlx::query("BEGIN IMMEDIATE").execute(&mut conn).await?;
        sqlx::query("ROLLBACK").execute(&mut conn).await?;
        Ok::<(), sqlx::Error>(())
    }
    .await;
    if locked.is_err() {
        let _ = conn.close().await;
        return Err(StoreError::Conflict(
            "the database is in use: stop the server first",
        ));
    }
    Ok(conn)
}

/// Fails with [`StoreError::Conflict`] when another process has the database
/// open (the server is running).
pub async fn ensure_offline(db: &Path) -> Result<(), StoreError> {
    use sqlx::Connection;
    connect_exclusive(db).await?.close().await?;
    Ok(())
}

/// Checks that every sealed value opens with `key`. Returns how many there
/// are. Changes nothing.
pub async fn verify(db: &Path, key: &MasterKey) -> Result<RotateReport, StoreError> {
    let ciphers = Ciphers::new(key);
    let mut report = RotateReport::default();
    let pool = read_pool(db).await?;
    let mut conn = pool.acquire().await?;
    let mut pass = Pass {
        old: &ciphers.secrets,
        new: None,
        report: &mut report,
    };
    walk(&mut conn, &ciphers, None, &mut pass, db, &mut Vec::new()).await?;
    drop(conn);
    pool.close().await;
    Ok(report)
}

async fn read_pool(db: &Path) -> Result<sqlx::SqlitePool, StoreError> {
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(db)
                .read_only(true)
                .busy_timeout(std::time::Duration::from_secs(5)),
        )
        .await?)
}

/// Re-encrypts everything under `new` (a re-run after an interruption
/// finishes the job). The server must be stopped.
pub async fn rotate(
    db: &Path,
    old: &MasterKey,
    new: &MasterKey,
) -> Result<RotateReport, StoreError> {
    use sqlx::Connection;
    let mut conn = connect_exclusive(db).await?;
    let result = rotate_locked(&mut conn, db, old, new).await;
    let _ = conn.close().await;
    result
}

async fn rotate_locked(
    conn: &mut SqliteConnection,
    db: &Path,
    old: &MasterKey,
    new: &MasterKey,
) -> Result<RotateReport, StoreError> {
    let dir = dir_of(db);
    let marker = dir.join(MARKER);
    let had_marker = marker.exists();
    std::fs::write(
        &marker,
        b"master key rotation in progress; run fa-cli key rotate again\n",
    )
    .map_err(io)?;
    let (o, n) = (Ciphers::new(old), Ciphers::new(new));
    let mut report = RotateReport::default();

    // 2. Stage the attachments (inside `walk`, with the database values).
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    // 3. The database, in one transaction.
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let outcome = async {
        let mut pass = Pass {
            old: &o.secrets,
            new: Some(&n.secrets),
            report: &mut report,
        };
        walk(conn, &o, Some(&n), &mut pass, db, &mut staged).await
    }
    .await;
    match outcome {
        Ok(()) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
        }
        Err(e) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            for (temp, _) in &staged {
                let _ = std::fs::remove_file(temp);
            }
            // Nothing changed. A marker from an earlier run stays: that run
            // may have committed the database already.
            if !had_marker {
                let _ = std::fs::remove_file(&marker);
            }
            return Err(e);
        }
    }
    // 4. Swap the files in.
    for (temp, target) in &staged {
        std::fs::rename(temp, target).map_err(io)?;
    }
    if !staged.is_empty()
        && let Ok(d) = std::fs::File::open(dir.join("files"))
    {
        let _ = d.sync_all();
    }
    Ok(report)
}

/// Visits every sealed value. With `new` set it writes the re-sealed value
/// back (inside the caller's transaction) and stages attachments as `.rot`
/// files.
async fn walk<'a>(
    conn: &mut SqliteConnection,
    o: &'a Ciphers,
    n: Option<&'a Ciphers>,
    pass: &mut Pass<'a>,
    db: &Path,
    staged: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), StoreError> {
    // secrets
    pass.set(&o.secrets, n.map(|n| &n.secrets));
    let rows = sqlx::query("SELECT name, ciphertext FROM secrets")
        .fetch_all(&mut *conn)
        .await?;
    for row in rows {
        let name: String = row.try_get("name")?;
        let sealed: Vec<u8> = row.try_get("ciphertext")?;
        if let Some(fresh) = pass.value(&sealed, &crate::secrets::aad(&name))? {
            sqlx::query("UPDATE secrets SET ciphertext = ? WHERE name = ?")
                .bind(fresh)
                .bind(name)
                .execute(&mut *conn)
                .await?;
        }
    }

    // sensitive record bodies, and the copies kept for plugin rollback
    pass.set(&o.records, n.map(|n| &n.records));
    // sensitive feedback comments (sealed with the records key, DECISIONS 883)
    let rows = sqlx::query("SELECT id, text_sealed FROM feedback WHERE text_sealed IS NOT NULL")
        .fetch_all(&mut *conn)
        .await?;
    for row in rows {
        let id: String = row.try_get("id")?;
        let sealed: Vec<u8> = row.try_get("text_sealed")?;
        if let Some(fresh) = pass.value(&sealed, &crate::feedback::aad(&id))? {
            sqlx::query("UPDATE feedback SET text_sealed = ? WHERE id = ?")
                .bind(fresh)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }
    let rows = sqlx::query(
        "SELECT plugin, subject, collection, id, body FROM records WHERE data_class = 'sensitive'",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let (plugin, subject, collection, id): (String, String, String, String) = (
            row.try_get("plugin")?,
            row.try_get("subject")?,
            row.try_get("collection")?,
            row.try_get("id")?,
        );
        let body: Vec<u8> = row.try_get("body")?;
        if let Some(fresh) = pass.value(
            &body,
            &crate::records::aad(&plugin, &subject, &collection, &id),
        )? {
            sqlx::query(
                "UPDATE records SET body = ? \
                 WHERE plugin = ? AND subject = ? AND collection = ? AND id = ?",
            )
            .bind(fresh)
            .bind(plugin)
            .bind(subject)
            .bind(collection)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        }
    }
    let rows = sqlx::query(
        "SELECT plugin, snapshot_version, subject, collection, id, body \
         FROM plugin_snapshot_records WHERE data_class = 'sensitive'",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let (plugin, version, subject, collection, id): (String, String, String, String, String) = (
            row.try_get("plugin")?,
            row.try_get("snapshot_version")?,
            row.try_get("subject")?,
            row.try_get("collection")?,
            row.try_get("id")?,
        );
        let body: Vec<u8> = row.try_get("body")?;
        if let Some(fresh) = pass.value(
            &body,
            &crate::records::aad(&plugin, &subject, &collection, &id),
        )? {
            sqlx::query(
                "UPDATE plugin_snapshot_records SET body = ? WHERE plugin = ? \
                 AND snapshot_version = ? AND subject = ? AND collection = ? AND id = ?",
            )
            .bind(fresh)
            .bind(plugin)
            .bind(version)
            .bind(subject)
            .bind(collection)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        }
    }

    // tasks
    pass.set(&o.tasks, n.map(|n| &n.tasks));
    let rows =
        sqlx::query("SELECT id, owner, title_sealed FROM tasks WHERE title_sealed IS NOT NULL")
            .fetch_all(&mut *conn)
            .await?;
    for row in rows {
        let (id, owner): (String, String) = (row.try_get("id")?, row.try_get("owner")?);
        let sealed: Vec<u8> = row.try_get("title_sealed")?;
        if let Some(fresh) = pass.value(&sealed, &crate::tasks::aad(&id, &owner))? {
            sqlx::query("UPDATE tasks SET title_sealed = ? WHERE id = ?")
                .bind(fresh)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }

    // decision gateway jobs and the answer cache
    pass.set(&o.gateway, n.map(|n| &n.gateway));
    let rows = sqlx::query(
        "SELECT id, subject, prompt_sealed, result_sealed FROM decide_jobs \
         WHERE prompt_sealed IS NOT NULL OR result_sealed IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let (id, subject): (String, String) = (row.try_get("id")?, row.try_get("subject")?);
        let aad = crate::gateway::aad(&id, &subject);
        for column in ["prompt_sealed", "result_sealed"] {
            let sealed: Option<Vec<u8>> = row.try_get(column)?;
            let Some(sealed) = sealed else { continue };
            if let Some(fresh) = pass.value(&sealed, &aad)? {
                let sql = if column == "prompt_sealed" {
                    "UPDATE decide_jobs SET prompt_sealed = ? WHERE id = ?"
                } else {
                    "UPDATE decide_jobs SET result_sealed = ? WHERE id = ?"
                };
                sqlx::query(sql)
                    .bind(fresh)
                    .bind(&id)
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    let rows = sqlx::query("SELECT key, value FROM ai_cache")
        .fetch_all(&mut *conn)
        .await?;
    for row in rows {
        let key: String = row.try_get("key")?;
        let sealed: Vec<u8> = row.try_get("value")?;
        if let Some(fresh) = pass.value(&sealed, &crate::ai_budget::aad(&key))? {
            sqlx::query("UPDATE ai_cache SET value = ? WHERE key = ?")
                .bind(fresh)
                .bind(key)
                .execute(&mut *conn)
                .await?;
        }
    }

    // inbox items and push subscriptions
    pass.set(&o.notify, n.map(|n| &n.notify));
    let rows = sqlx::query("SELECT id, content FROM notifications")
        .fetch_all(&mut *conn)
        .await?;
    for row in rows {
        let id: String = row.try_get("id")?;
        let sealed: Vec<u8> = row.try_get("content")?;
        if let Some(fresh) = pass.value(&sealed, &crate::notify::aad("item", &id))? {
            sqlx::query("UPDATE notifications SET content = ? WHERE id = ?")
                .bind(fresh)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }
    let rows = sqlx::query("SELECT id, sealed FROM push_subscriptions")
        .fetch_all(&mut *conn)
        .await?;
    for row in rows {
        let id: String = row.try_get("id")?;
        let sealed: Vec<u8> = row.try_get("sealed")?;
        if let Some(fresh) = pass.value(&sealed, &crate::notify::aad("sub", &id))? {
            sqlx::query("UPDATE push_subscriptions SET sealed = ? WHERE id = ?")
                .bind(fresh)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }

    // attachments on disk
    pass.set(&o.files, n.map(|n| &n.files));
    let files_dir = dir_of(db).join("files");
    let rows = sqlx::query("SELECT id, plugin, subject FROM files")
        .fetch_all(&mut *conn)
        .await?;
    for row in rows {
        let (id, plugin, subject): (String, String, String) = (
            row.try_get("id")?,
            row.try_get("plugin")?,
            row.try_get("subject")?,
        );
        let path = files_dir.join(&id);
        let sealed = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                pass.report.missing_files += 1;
                continue;
            }
            Err(e) => return Err(io(e)),
        };
        if let Some(fresh) =
            pass.value(&sealed, &crate::files::aad_parts(&id, &plugin, &subject))?
        {
            let temp = files_dir.join(format!("{id}{STAGED_SUFFIX}"));
            std::fs::write(&temp, &fresh).map_err(io)?;
            std::fs::File::open(&temp)
                .and_then(|f| f.sync_all())
                .map_err(io)?;
            staged.push((temp, path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every BLOB column in the schema is sealed data that rotation must
    /// handle. A new one needs a case in `walk` and a line here.
    #[tokio::test]
    async fn every_blob_column_is_covered() {
        let store = crate::Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
            .await
            .unwrap();
        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite%'",
        )
        .fetch_all(store.pool())
        .await
        .unwrap();
        let mut found = Vec::new();
        for (table,) in tables {
            let cols: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT name, type FROM pragma_table_info('{table}')"
            )))
            .fetch_all(store.pool())
            .await
            .unwrap();
            for (name, kind) in cols {
                if kind.eq_ignore_ascii_case("BLOB") {
                    found.push(format!("{table}.{name}"));
                }
            }
        }
        found.sort();
        assert_eq!(
            found,
            [
                "ai_cache.value",
                "decide_jobs.prompt_sealed",
                "decide_jobs.result_sealed",
                "feedback.text_sealed",
                "notifications.content",
                "plugin_snapshot_records.body",
                "push_subscriptions.sealed",
                "records.body",
                "secrets.ciphertext",
                "tasks.title_sealed",
            ]
        );
    }
}
