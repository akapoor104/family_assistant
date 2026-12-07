//! SQLite storage: migrations, record store, encryption and audit log.
//!
//! One SQLite file in WAL mode. Migrations are embedded in the binary and run
//! when the store opens. Times are passed in by callers (the store does not
//! read the clock) and kept as UTC RFC 3339 text with millisecond precision.
//!
//! WP-0.3 provided the base: members, sessions and encrypted secrets. WP-0.7
//! added consistent snapshots for backups. WP-1.2 adds the record store
//! plugins use ([`Records`]), WP-1.6 the plugin registry state
//! ([`Plugins`]). Files and the audit log arrive in later packages.

mod crypto;
mod error;
mod filter;
mod members;
mod plugins;
mod records;
mod secrets;
mod sessions;
mod snapshot;
mod time;

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub use crypto::{MASTER_KEY_LEN, MasterKey};
pub use error::StoreError;
pub use filter::{Condition, DEFAULT_LIMIT, Dir, Filter, MAX_LIMIT, Op, OrderBy};
pub use members::{Member, Members, NewMember};
pub use plugins::{InstalledPlugin, PluginVersion, Plugins, Switch, VersionState};
pub use records::{
    MAX_BODY_BYTES, MAX_RECORDS_PER_COLLECTION, PutOptions, RawRecord, Record, RecordScope,
    Records, Visibility,
};
pub use secrets::Secrets;
pub use sessions::{NewSession, Session, SessionToken, Sessions};
pub use snapshot::{check_database, snapshot_database};

use crypto::FieldCipher;

static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Handle to the database. Cheap to clone; clones share one pool.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
    secrets: std::sync::Arc<FieldCipher>,
    records: std::sync::Arc<FieldCipher>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Opens (creating if needed) the database file at `path` and runs
    /// pending migrations.
    pub async fn open(path: &Path, master_key: &MasterKey) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(options)
            .await?;
        Self::init(pool, master_key).await
    }

    /// Opens a private in-memory database, for tests.
    pub async fn open_in_memory(master_key: &MasterKey) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        // One connection that is never closed: the database lives as long as it.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await?;
        Self::init(pool, master_key).await
    }

    async fn init(pool: SqlitePool, master_key: &MasterKey) -> Result<Self, StoreError> {
        MIGRATIONS.run(&pool).await?;
        Ok(Self {
            pool,
            secrets: std::sync::Arc::new(master_key.cipher("secrets")),
            records: std::sync::Arc::new(master_key.cipher("records")),
        })
    }

    /// The connection pool, for crates that own tables in this database.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Family members.
    #[must_use]
    pub fn members(&self) -> Members<'_> {
        Members::new(&self.pool)
    }

    /// Server-side sessions.
    #[must_use]
    pub fn sessions(&self) -> Sessions<'_> {
        Sessions::new(&self.pool)
    }

    /// Encrypted API keys and tokens.
    #[must_use]
    pub fn secrets(&self) -> Secrets<'_> {
        Secrets::new(&self.pool, &self.secrets)
    }

    /// Plugin records.
    #[must_use]
    pub fn records(&self) -> Records<'_> {
        Records::new(&self.pool, &self.records)
    }

    /// Installed plugin versions and hot-swap state.
    #[must_use]
    pub fn plugins(&self) -> Plugins<'_> {
        Plugins::new(&self.pool)
    }

    /// Closes all connections.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_database_uses_wal_and_foreign_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fa.db"), &MasterKey::from_bytes([1; 32]))
            .await
            .unwrap();
        let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(mode, "wal");
        let (fk,): (i64,) = sqlx::query_as("PRAGMA foreign_keys")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[tokio::test]
    async fn migrations_create_base_tables_and_rerun_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fa.db");
        let key = MasterKey::from_bytes([1; 32]);
        Store::open(&path, &key).await.unwrap().close().await;
        let store = Store::open(&path, &key).await.unwrap();
        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' ORDER BY name",
        )
        .fetch_all(store.pool())
        .await
        .unwrap();
        let names: Vec<_> = tables.into_iter().map(|(n,)| n).collect();
        assert_eq!(
            names,
            [
                "members",
                "plugin_snapshot_records",
                "plugin_snapshots",
                "plugin_versions",
                "plugins",
                "records",
                "secrets",
                "sessions"
            ]
        );
    }
}
