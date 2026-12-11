//! Plugin failure records and suspensions (WP-2.8). The rule (five failures
//! in ten minutes) lives in `fa-server`; this module keeps the rows.

use fa_core::{PluginId, Timestamp};
use sqlx::SqlitePool;

use crate::StoreError;
use crate::time::{from_db, to_db};

/// A paused plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspension {
    /// The plugin.
    pub plugin: String,
    /// When it was paused.
    pub suspended_at: Timestamp,
    /// Failures in the window that triggered it.
    pub failures: u32,
    /// The last failure's text (admins only).
    pub last_error: String,
}

/// Access to the failure tables.
#[derive(Debug, Clone, Copy)]
pub struct Health<'a> {
    pool: &'a SqlitePool,
}

impl<'a> Health<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Records a failure at `at` and returns how many the plugin has at or
    /// after `window_start` (this one included). Rows older than a day are
    /// dropped on the way.
    pub async fn record_failure(
        &self,
        plugin: &PluginId,
        at: Timestamp,
        kind: &str,
        error: &str,
        window_start: Timestamp,
    ) -> Result<u32, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query("INSERT INTO plugin_failures (plugin, at, kind, error) VALUES (?, ?, ?, ?)")
            .bind(plugin.as_str())
            .bind(to_db(&at))
            .bind(kind)
            .bind(error)
            .execute(&mut *tx)
            .await?;
        let day_ago = at - chrono::Duration::days(1);
        sqlx::query("DELETE FROM plugin_failures WHERE at < ?")
            .bind(to_db(&day_ago))
            .execute(&mut *tx)
            .await?;
        let (n,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM plugin_failures WHERE plugin = ? AND at >= ?")
                .bind(plugin.as_str())
                .bind(to_db(&window_start))
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Failures per plugin at or after `since`.
    pub async fn failure_counts(&self, since: Timestamp) -> Result<Vec<(String, u32)>, StoreError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT plugin, COUNT(*) FROM plugin_failures WHERE at >= ? GROUP BY plugin ORDER BY plugin",
        )
        .bind(to_db(&since))
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(p, n)| (p, u32::try_from(n).unwrap_or(u32::MAX)))
            .collect())
    }

    /// Marks the plugin suspended. Returns `false` if it already was.
    pub async fn suspend(
        &self,
        plugin: &PluginId,
        at: Timestamp,
        failures: u32,
        last_error: &str,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO plugin_suspensions (plugin, suspended_at, failures, last_error) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(plugin.as_str())
        .bind(to_db(&at))
        .bind(i64::from(failures))
        .bind(last_error)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Lifts a suspension and clears the plugin's failure window. Returns
    /// whether it was suspended.
    pub async fn resume(&self, plugin: &PluginId) -> Result<bool, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let done = sqlx::query("DELETE FROM plugin_suspensions WHERE plugin = ?")
            .bind(plugin.as_str())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM plugin_failures WHERE plugin = ?")
            .bind(plugin.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(done.rows_affected() > 0)
    }

    /// Every suspended plugin.
    pub async fn suspended(&self) -> Result<Vec<Suspension>, StoreError> {
        let rows: Vec<(String, String, i64, String)> = sqlx::query_as(
            "SELECT plugin, suspended_at, failures, last_error FROM plugin_suspensions ORDER BY plugin",
        )
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Suspension {
                    plugin: r.0,
                    suspended_at: from_db(&r.1, "plugin_suspensions.suspended_at")?,
                    failures: u32::try_from(r.2).unwrap_or(u32::MAX),
                    last_error: r.3,
                })
            })
            .collect()
    }
}
