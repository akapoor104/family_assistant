//! Consistent copies of the database file, for backups (ARCHITECTURE section 11).
//!
//! `VACUUM INTO` reads the database inside one read transaction and writes a
//! compact, self-contained copy with no WAL file beside it. It works while
//! the server is running: in WAL mode readers do not block the writer.

use std::path::Path;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
use sqlx::{ConnectOptions, Connection};

use crate::StoreError;

/// Writes a consistent copy of the database at `db` to `dest`.
///
/// The source is opened read-only and no migrations run, so a snapshot can
/// be taken by a tool of a different version than the server. `dest` must
/// not exist yet.
pub async fn snapshot_database(db: &Path, dest: &Path) -> Result<(), StoreError> {
    // SQLite overwrites some existing files, so check here.
    if dest.symlink_metadata().is_ok() {
        return Err(StoreError::Conflict("snapshot destination"));
    }
    let dest = dest
        .to_str()
        .ok_or(StoreError::InvalidPath("snapshot destination is not UTF-8"))?;
    let mut conn = SqliteConnectOptions::new()
        .filename(db)
        .read_only(true)
        .busy_timeout(Duration::from_secs(30))
        .connect()
        .await?;
    sqlx::query("VACUUM INTO ?")
        .bind(dest)
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    Ok(())
}

/// Checks a database file the way a restore needs: SQLite's integrity check
/// passes and the file is in WAL mode afterwards, as [`crate::Store::open`]
/// expects. Returns the number of applied migrations.
pub async fn check_database(db: &Path) -> Result<i64, StoreError> {
    let mut conn = SqliteConnectOptions::new()
        .filename(db)
        .journal_mode(SqliteJournalMode::Wal)
        .connect()
        .await?;
    let (result,): (String,) = sqlx::query_as("PRAGMA integrity_check")
        .fetch_one(&mut conn)
        .await?;
    if result != "ok" {
        return Err(StoreError::Corrupt("database integrity check"));
    }
    let (migrations,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(&mut conn)
            .await?;
    conn.close().await?;
    Ok(migrations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MasterKey, NewMember, Store};
    use fa_core::{MemberId, Mode, Role};

    fn member(id: &str) -> NewMember {
        NewMember {
            id: MemberId::parse(id).unwrap(),
            name: "Pat".into(),
            role: Role::Admin,
            mode: Mode::Standard,
            birth_year: None,
            email: Some(format!("{id}@example.org")),
        }
    }

    #[tokio::test]
    async fn snapshot_of_a_live_database_holds_committed_data() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("fa.db");
        let key = MasterKey::from_bytes([3; 32]);
        let store = Store::open(&db, &key).await.unwrap();
        let now = crate::members::tests::at("2026-12-06T10:00:00Z");
        store.members().insert(member("m_one"), now).await.unwrap();
        store
            .secrets()
            .put("api.test", b"value", now)
            .await
            .unwrap();

        // Taken while the store is still open, with data possibly in the WAL.
        let copy = dir.path().join("copy.db");
        snapshot_database(&db, &copy).await.unwrap();
        store.members().insert(member("m_two"), now).await.unwrap();
        store.close().await;

        let expected = i64::try_from(crate::MIGRATIONS.iter().count()).unwrap();
        assert_eq!(check_database(&copy).await.unwrap(), expected);
        let restored = Store::open(&copy, &key).await.unwrap();
        let ids: Vec<_> = restored
            .members()
            .list()
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.id.to_string())
            .collect();
        assert_eq!(ids, ["m_one"]);
        assert_eq!(
            restored
                .secrets()
                .get("api.test")
                .await
                .unwrap()
                .unwrap()
                .as_slice(),
            b"value"
        );
    }

    #[tokio::test]
    async fn snapshot_refuses_an_existing_destination_and_a_missing_source() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("fa.db");
        Store::open(&db, &MasterKey::from_bytes([3; 32]))
            .await
            .unwrap()
            .close()
            .await;
        let copy = dir.path().join("copy.db");
        std::fs::write(&copy, b"x").unwrap();
        assert!(snapshot_database(&db, &copy).await.is_err());
        assert!(
            snapshot_database(&dir.path().join("absent.db"), &dir.path().join("c2.db"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn check_refuses_a_damaged_file() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.db");
        std::fs::write(&bad, vec![0x55; 8192]).unwrap();
        assert!(check_database(&bad).await.is_err());
    }
}
