//! Daily housekeeping: deletes finished work older than the retention period
//! (ARCHITECTURE section 14, DECISIONS 800 to 804).
//!
//! One transaction runs every delete, so `dry_run` can count exactly what a
//! real run would remove by rolling back. The caller passes `now`, so tests
//! (and the server's clock) decide what "90 days ago" means.
//!
//! Never removed: events with a pending or dead delivery, decide jobs not yet
//! handed to the bus, unread inbox items, open tasks, records, files, plugin
//! snapshots.

use fa_core::Timestamp;

use crate::consent::AUDIT_KEEP_DAYS;
use crate::{Store, StoreError, time};

/// Finished work (events, jobs, read inbox items, old failure rows) is kept
/// this many days.
pub const KEEP_DAYS: i64 = 90;

/// How many rows each delete removed (or would remove, in a dry run).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Events whose deliveries are all finished, with those deliveries and
    /// their dead-letter rows.
    pub events: u64,
    /// Failed delivery attempt records.
    pub delivery_failures: u64,
    /// Decision jobs already handed to the bus.
    pub decide_jobs: u64,
    /// Inbox items that are read or archived.
    pub notifications: u64,
    /// Expired sessions.
    pub sessions: u64,
    /// Expired, never used hub enrol codes.
    pub hub_codes: u64,
    /// Expired cached AI answers.
    pub ai_cache: u64,
    /// Plugin failure records.
    pub plugin_failures: u64,
    /// Audit entries older than two years.
    pub audit: u64,
}

impl PruneReport {
    /// Total rows.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.events
            + self.delivery_failures
            + self.decide_jobs
            + self.notifications
            + self.sessions
            + self.hub_codes
            + self.ai_cache
            + self.plugin_failures
            + self.audit
    }
}

/// Deletes (or, with `dry_run`, only counts) everything past its retention.
pub async fn prune_all(
    store: &Store,
    now: Timestamp,
    dry_run: bool,
) -> Result<PruneReport, StoreError> {
    let cutoff = time::to_db(&(now - chrono::Duration::days(KEEP_DAYS)));
    let audit_cutoff = time::to_db(&(now - chrono::Duration::days(AUDIT_KEEP_DAYS)));
    let now_db = time::to_db(&now);
    let mut tx = crate::begin_write(store.pool()).await?;
    let report = PruneReport {
        events: run(
            &mut tx,
            "DELETE FROM events WHERE created_at < ? AND NOT EXISTS \
             (SELECT 1 FROM event_deliveries d WHERE d.event_id = events.id \
              AND d.state IN ('pending', 'dead'))",
            &cutoff,
        )
        .await?,
        delivery_failures: run(
            &mut tx,
            "DELETE FROM delivery_failures WHERE at < ?",
            &cutoff,
        )
        .await?,
        decide_jobs: run(
            &mut tx,
            "DELETE FROM decide_jobs WHERE state = 'done' AND delivered_at IS NOT NULL \
             AND delivered_at < ?",
            &cutoff,
        )
        .await?,
        notifications: run(
            &mut tx,
            "DELETE FROM notifications WHERE created_at < ? \
             AND (read_at IS NOT NULL OR archived_at IS NOT NULL)",
            &cutoff,
        )
        .await?,
        sessions: run(
            &mut tx,
            "DELETE FROM sessions WHERE expires_at <= ?",
            &now_db,
        )
        .await?,
        hub_codes: run(
            &mut tx,
            "UPDATE hub_displays SET code_hash = NULL, code_expires_at = NULL \
             WHERE token_hash IS NULL AND code_hash IS NOT NULL AND code_expires_at < ?",
            &cutoff,
        )
        .await?,
        ai_cache: run(
            &mut tx,
            "DELETE FROM ai_cache WHERE expires_at <= ?",
            &now_db,
        )
        .await?,
        plugin_failures: run(&mut tx, "DELETE FROM plugin_failures WHERE at < ?", &cutoff).await?,
        audit: run(&mut tx, "DELETE FROM audit WHERE at < ?", &audit_cutoff).await?,
    };
    if dry_run {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    Ok(report)
}

async fn run(
    tx: &mut sqlx::SqliteConnection,
    sql: &'static str,
    bound: &str,
) -> Result<u64, StoreError> {
    Ok(sqlx::query(sql)
        .bind(bound)
        .execute(tx)
        .await?
        .rows_affected())
}
