//! SQLite storage: migrations, record store, encryption and audit log.
//!
//! One SQLite file in WAL mode. Migrations are embedded in the binary and run
//! when the store opens. Times are passed in by callers (the store does not
//! read the clock) and kept as UTC RFC 3339 text with millisecond precision.
//!
//! WP-0.3 provided the base: members, sessions and encrypted secrets. WP-0.7
//! added consistent snapshots for backups. WP-1.2 adds the record store
//! plugins use ([`Records`]), WP-1.6 the plugin registry state
//! ([`Plugins`]), WP-1.9 attachments ([`Files`]). WP-2.1 adds households,
//! guardian links, delegate grants, enrolled devices and PIN state
//! ([`Households`], [`Relations`], [`Delegations`], [`Devices`], [`Pins`]).
//! WP-2.3 adds explicit consent levels and the audit log ([`Consent`],
//! [`Audit`]). WP-4.1 adds the decision gateway's job queue ([`Jobs`]).

mod ai_budget;
mod bus;
mod consent;
mod crypto;
mod delegations;
mod devices;
mod drive_backup;
mod enablement;
mod error;
mod feed;
mod feedback;
mod files;
mod filter;
mod gateway;
mod google;
mod health;
mod households;
pub mod housekeeping;
mod hub;
mod member_data;
mod members;
mod notify;
mod pins;
mod plugins;
mod records;
mod relations;
mod reviews;
pub mod rotate;
mod secrets;
mod sessions;
mod snapshot;
mod tasks;
mod time;

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub use ai_budget::{AiBudget, BudgetSettings, LedgerEntry, PluginSpend, Sums};
pub use bus::{Bus, DeadLetter, Delivery, DeliveryState, ScheduleRow};
pub use consent::{
    AUDIT_KEEP_DAYS, Audit, AuditAction, AuditEntry, AuditVia, Consent, Grant, MAX_AUDIT_DETAIL,
    MAX_AUDIT_PAGE, NewAuditEntry, level_str, parse_level,
};
pub use crypto::{MASTER_KEY_LEN, MasterKey};
pub use delegations::{Delegation, Delegations, NewDelegation};
pub use devices::{Device, DeviceKind, DeviceToken, Devices, NewDevice};
pub use drive_backup::{DriveBackup, DriveBackupState, DriveFailure};
pub use enablement::{Enablement, Erased};
pub use error::StoreError;
pub use feed::{
    AskState, Feed, FeedKind, FeedRow, MAX_PAGE as MAX_FEED_PAGE, MAX_TEXT as MAX_FEED_TEXT,
    MilestoneEvent, NewFeedItem,
};
pub use feedback::{
    Feedback, FeedbackKind, FeedbackRow, MAX_PAGE as MAX_FEEDBACK_PAGE,
    MAX_TEXT as MAX_FEEDBACK_TEXT,
};
pub use files::{
    Files, MAX_FILE_BYTES, MAX_NAME_CHARS, NewFile, PENDING_HOURS, StoredFile, clean_name, sniff,
};
pub use filter::{Condition, DEFAULT_LIMIT, Dir, Filter, MAX_LIMIT, Op, OrderBy};
pub use gateway::{DecideJob, JobKind, JobResult, JobSource, JobState, Jobs, NewJob};
pub use google::{GoogleGrant, GoogleGrants, GoogleScope, GrantStatus, SyncItem, SyncState};
pub use health::{Health, Suspension};
pub use households::{Household, Households};
pub use hub::{HubDisplay, HubToken, Hubs, NewHubDisplay};
pub use member_data::{DeleteSummary, ExportSummary, LAST_ADMIN};
pub use members::{Generation, Member, Members, NewMember};
pub use notify::{
    DeliveryRow, DeliverySlot, DeliveryState as NotifyDeliveryState, NewNotification,
    Notifications, StoredNotification, StoredSubscription,
};
pub use pins::{PinState, Pins};
pub use plugins::{InstalledPlugin, PluginVersion, Plugins, Switch, VersionState};
pub use records::{
    MAX_BODY_BYTES, MAX_RECORDS_PER_COLLECTION, PutOptions, RawRecord, Record, RecordScope,
    Records, Visibility,
};
pub use relations::Relations;
pub use reviews::ReviewNotices;
pub use secrets::Secrets;
pub use sessions::{NewSession, Session, SessionToken, Sessions};
pub use snapshot::{check_database, snapshot_database};
pub use tasks::{Task, TaskState, Tasks};

use crypto::FieldCipher;

static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Starts a transaction that will write. Every transaction in this crate
/// writes, so every one starts here, never with `pool.begin()`.
///
/// `BEGIN IMMEDIATE` takes the write lock at once, so a second writer waits
/// up to the busy timeout. A deferred `BEGIN` (sqlx's default) starts as a
/// read: when another connection commits a write before its first write,
/// SQLite fails that write with `SQLITE_BUSY_SNAPSHOT` (517) at once, and
/// the busy timeout cannot help. Seen in the E2E suite (scenario 11); the
/// tests below reproduce it.
pub(crate) async fn begin_write(
    pool: &SqlitePool,
) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// Handle to the database. Cheap to clone; clones share one pool.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
    secrets: std::sync::Arc<FieldCipher>,
    records: std::sync::Arc<FieldCipher>,
    notify: std::sync::Arc<FieldCipher>,
    tasks: std::sync::Arc<FieldCipher>,
    gateway: std::sync::Arc<FieldCipher>,
    files: std::sync::Arc<files::Vault>,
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
        // A key rotation that was interrupted must be finished first.
        if rotate::marker_exists(path) {
            return Err(StoreError::Conflict(
                "a master key rotation was interrupted: run `fa-cli key rotate` again",
            ));
        }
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
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .join("files");
        let vault = files::Vault::open(dir, master_key.cipher("files"))?;
        Self::init(pool, master_key, vault).await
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
        let vault = files::Vault::temporary(master_key.cipher("files"))?;
        Self::init(pool, master_key, vault).await
    }

    async fn init(
        pool: SqlitePool,
        master_key: &MasterKey,
        vault: files::Vault,
    ) -> Result<Self, StoreError> {
        MIGRATIONS.run(&pool).await?;
        Ok(Self {
            pool,
            secrets: std::sync::Arc::new(master_key.cipher("secrets")),
            records: std::sync::Arc::new(master_key.cipher("records")),
            notify: std::sync::Arc::new(master_key.cipher("notifications")),
            tasks: std::sync::Arc::new(master_key.cipher("tasks")),
            gateway: std::sync::Arc::new(master_key.cipher("gateway")),
            files: std::sync::Arc::new(vault),
        })
    }

    /// The connection pool, for crates that own tables in this database.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Review-ready notices already sent (WP-6.1).
    #[must_use]
    pub fn review_notices(&self) -> ReviewNotices<'_> {
        ReviewNotices::new(&self.pool)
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

    /// The decision gateway's job queue (`fa-gateway` owns the logic).
    #[must_use]
    pub fn decide_jobs(&self) -> Jobs<'_> {
        Jobs::new(&self.pool, &self.gateway)
    }

    /// The AI budget's ledger, caps, notices and cache (`fa-gateway` owns the logic).
    #[must_use]
    pub fn ai_budget(&self) -> AiBudget<'_> {
        AiBudget::new(&self.pool, &self.gateway)
    }

    /// Google grants (Calendar, Tasks, Drive) and their sync state.
    #[must_use]
    pub fn google(&self) -> GoogleGrants<'_> {
        GoogleGrants::new(&self.pool, self.secrets())
    }

    /// Status of the copy of backups to Google Drive.
    #[must_use]
    pub fn drive_backup(&self) -> DriveBackup<'_> {
        DriveBackup::new(&self.pool)
    }

    /// The family feed's items, cheers and discovery choices.
    #[must_use]
    pub fn feed(&self) -> Feed<'_> {
        Feed::new(&self.pool)
    }

    /// Comments and cheers left under shared screens.
    #[must_use]
    pub fn feedback(&self) -> Feedback<'_> {
        Feedback::new(&self.pool, &self.records)
    }

    /// Plugin records.
    #[must_use]
    pub fn records(&self) -> Records<'_> {
        Records::new(&self.pool, &self.records, &self.files)
    }

    /// Attachments, sealed on disk in `files/` beside the database.
    #[must_use]
    pub fn files(&self) -> Files<'_> {
        Files::new(&self.pool, &self.files)
    }

    /// Installed plugin versions and hot-swap state.
    #[must_use]
    pub fn plugins(&self) -> Plugins<'_> {
        Plugins::new(&self.pool)
    }

    /// Plugin failure records and suspensions (WP-2.8).
    #[must_use]
    pub fn health(&self) -> Health<'_> {
        Health::new(&self.pool)
    }

    /// The event queue and schedule state (`fa-bus` owns the logic).
    #[must_use]
    pub fn bus(&self) -> Bus<'_> {
        Bus::new(&self.pool)
    }

    /// Inbox items, delivery state, preferences and push subscriptions
    /// (`fa-notify` owns the logic).
    #[must_use]
    pub fn notifications(&self) -> Notifications<'_> {
        Notifications::new(&self.pool, &self.notify)
    }

    /// Households and their members.
    #[must_use]
    pub fn households(&self) -> Households<'_> {
        Households::new(&self.pool)
    }

    /// Guardian links and the relationship questions other packages ask.
    #[must_use]
    pub fn relations(&self) -> Relations<'_> {
        Relations::new(&self.pool)
    }

    /// Delegate grants.
    #[must_use]
    pub fn delegations(&self) -> Delegations<'_> {
        Delegations::new(&self.pool)
    }

    /// Plugin availability and per-subject switches.
    #[must_use]
    pub fn enablement(&self) -> Enablement<'_> {
        Enablement::new(&self.pool, &self.files)
    }

    /// Enrolled devices.
    #[must_use]
    pub fn devices(&self) -> Devices<'_> {
        Devices::new(&self.pool)
    }

    /// Hub displays.
    #[must_use]
    pub fn hubs(&self) -> Hubs<'_> {
        Hubs::new(&self.pool)
    }

    /// PIN lockout state and the "PIN allowed" flag.
    #[must_use]
    pub fn pins(&self) -> Pins<'_> {
        Pins::new(&self.pool)
    }

    /// Tasks (`fa-bus` owns the rules).
    #[must_use]
    pub fn tasks(&self) -> Tasks<'_> {
        Tasks::new(&self.pool, &self.tasks)
    }

    /// Explicit consent levels (WP-2.3; `fa-server` decides what they mean).
    #[must_use]
    pub fn consent(&self) -> Consent<'_> {
        Consent::new(&self.pool)
    }

    /// The audit log: who viewed or changed what.
    #[must_use]
    pub fn audit(&self) -> Audit<'_> {
        Audit::new(&self.pool)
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
                "ai_budget_notices",
                "ai_budget_settings",
                "ai_cache",
                "ai_ledger",
                "ai_plugin_caps",
                "audit",
                "consent",
                "dead_letters",
                "decide_jobs",
                "delegations",
                "delivery_failures",
                "devices",
                "drive_backup_state",
                "event_deliveries",
                "events",
                "feed_discoverable",
                "feed_items",
                "feed_reactions",
                "feed_seen_events",
                "feedback",
                "file_links",
                "files",
                "google_grants",
                "google_sync_items",
                "google_sync_state",
                "guardianships",
                "household_members",
                "households",
                "hub_displays",
                "members",
                "notification_deliveries",
                "notification_prefs",
                "notifications",
                "pin_state",
                "plugin_availability",
                "plugin_enablement",
                "plugin_failures",
                "plugin_snapshot_records",
                "plugin_snapshots",
                "plugin_suspensions",
                "plugin_versions",
                "plugins",
                "push_subscriptions",
                "records",
                "review_notices",
                "schedules",
                "secrets",
                "sessions",
                "tasks"
            ]
        );
    }

    /// Two connections to a WAL file, as the server has.
    async fn wal_pool(dir: &Path) -> SqlitePool {
        let options = SqliteConnectOptions::new()
            .filename(dir.join("busy.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (n INTEGER)")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    /// The failure seen in the E2E suite: a deferred transaction reads, another
    /// connection commits a write, and the first one's write fails at once with
    /// SQLITE_BUSY_SNAPSHOT (517) although the busy timeout is 5 s.
    #[tokio::test]
    async fn deferred_begin_fails_with_busy_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let pool = wal_pool(dir.path()).await;
        let mut slow = pool.begin().await.unwrap();
        sqlx::query("SELECT count(*) FROM t")
            .execute(&mut *slow)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&pool)
            .await
            .unwrap();
        let err = sqlx::query("INSERT INTO t VALUES (2)")
            .execute(&mut *slow)
            .await
            .unwrap_err();
        let code = err.as_database_error().and_then(|e| e.code()).unwrap();
        assert_eq!(code, "517", "{err}");
    }

    /// With begin_write the second writer waits for the first, then succeeds
    /// and sees its row.
    #[tokio::test]
    async fn begin_write_makes_the_second_writer_wait() {
        let dir = tempfile::tempdir().unwrap();
        let pool = wal_pool(dir.path()).await;
        let mut first = begin_write(&pool).await.unwrap();
        sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&mut *first)
            .await
            .unwrap();
        let other = pool.clone();
        let second = tokio::spawn(async move {
            let mut tx = begin_write(&other).await?;
            let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM t")
                .fetch_one(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO t VALUES (2)")
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok::<i64, sqlx::Error>(n)
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!second.is_finished(), "the second writer should be waiting");
        first.commit().await.unwrap();
        assert_eq!(second.await.unwrap().unwrap(), 1);
        let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM t")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 2);
    }
}
