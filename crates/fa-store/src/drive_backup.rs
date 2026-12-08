//! Status of the copy of each backup to Google Drive (WP-3.4).
//!
//! `fa-cli backup --drive` records the outcome here, also while the server is
//! stopped. The server's hourly sweep turns a failure into one "action
//! needed" notification per 24 hours (`notified_at` is stored, so a restart
//! does not repeat it). Only a failure code is kept, never Google's error
//! text.

use fa_core::Timestamp;
use sqlx::SqlitePool;

use crate::{StoreError, time};

/// Why the last copy to Drive failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveFailure {
    /// Drive backup is switched on but no admin has connected Drive.
    NotConnected,
    /// Google no longer honours the connection: the admin must connect again.
    GrantBroken,
    /// Network trouble or Google was busy.
    Unreachable,
    /// Google refused or the upload did not complete.
    UploadFailed,
}

impl DriveFailure {
    /// The stored and API name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NotConnected => "not_connected",
            Self::GrantBroken => "grant_broken",
            Self::Unreachable => "unreachable",
            Self::UploadFailed => "upload_failed",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [
            Self::NotConnected,
            Self::GrantBroken,
            Self::Unreachable,
            Self::UploadFailed,
        ]
        .into_iter()
        .find(|f| f.name() == name)
    }

    /// True when only the admin connecting Drive again fixes it.
    #[must_use]
    pub fn needs_reconnect(self) -> bool {
        matches!(self, Self::NotConnected | Self::GrantBroken)
    }
}

/// What is known about Drive backup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriveBackupState {
    /// When a backup last reached Drive.
    pub last_ok_at: Option<Timestamp>,
    /// When a copy last failed.
    pub last_failure_at: Option<Timestamp>,
    /// Why it failed.
    pub failure: Option<DriveFailure>,
    /// When admins were last told about a failure.
    pub notified_at: Option<Timestamp>,
}

impl DriveBackupState {
    /// True while the latest attempt failed (a later success clears it).
    #[must_use]
    pub fn failing(&self) -> bool {
        match (self.last_failure_at, self.last_ok_at) {
            (Some(f), Some(ok)) => f > ok,
            (Some(_), None) => true,
            _ => false,
        }
    }
}

/// Access to the Drive backup status.
pub struct DriveBackup<'a> {
    pool: &'a SqlitePool,
}

type Row = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

impl<'a> DriveBackup<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// The status (all empty before the first attempt).
    pub async fn state(&self) -> Result<DriveBackupState, StoreError> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT last_ok_at, last_failure_at, failure, notified_at \
             FROM drive_backup_state WHERE id = 1",
        )
        .fetch_optional(self.pool)
        .await?;
        let Some((ok, failed, failure, notified)) = row else {
            return Ok(DriveBackupState::default());
        };
        let t =
            |v: Option<String>, col: &'static str| v.map(|s| time::from_db(&s, col)).transpose();
        Ok(DriveBackupState {
            last_ok_at: t(ok, "drive_backup_state.last_ok_at")?,
            last_failure_at: t(failed, "drive_backup_state.last_failure_at")?,
            failure: failure.as_deref().and_then(DriveFailure::parse),
            notified_at: t(notified, "drive_backup_state.notified_at")?,
        })
    }

    /// A backup reached Drive.
    pub async fn record_success(&self, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO drive_backup_state (id, last_ok_at) VALUES (1, ?) \
             ON CONFLICT (id) DO UPDATE SET last_ok_at = excluded.last_ok_at, \
             failure = NULL, notified_at = NULL",
        )
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// A copy to Drive failed.
    pub async fn record_failure(
        &self,
        now: Timestamp,
        failure: DriveFailure,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO drive_backup_state (id, last_failure_at, failure) VALUES (1, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET last_failure_at = excluded.last_failure_at, \
             failure = excluded.failure",
        )
        .bind(time::to_db(&now))
        .bind(failure.name())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Admins were told about the current failure.
    pub async fn mark_notified(&self, now: Timestamp) -> Result<(), StoreError> {
        sqlx::query("UPDATE drive_backup_state SET notified_at = ? WHERE id = 1")
            .bind(time::to_db(&now))
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Forgets the status (Drive was disconnected).
    pub async fn clear(&self) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM drive_backup_state")
            .execute(self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;

    use super::*;
    use crate::{MasterKey, Store};

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[tokio::test]
    async fn failure_then_success_clears_and_notice_is_remembered() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
            .await
            .unwrap();
        let d = store.drive_backup();
        assert_eq!(d.state().await.unwrap(), DriveBackupState::default());
        assert!(!d.state().await.unwrap().failing());

        d.record_failure(at("2026-12-07T02:00:00Z"), DriveFailure::Unreachable)
            .await
            .unwrap();
        let s = d.state().await.unwrap();
        assert!(s.failing());
        assert_eq!(s.failure, Some(DriveFailure::Unreachable));
        d.mark_notified(at("2026-12-07T03:00:00Z")).await.unwrap();
        assert_eq!(
            d.state().await.unwrap().notified_at,
            Some(at("2026-12-07T03:00:00Z"))
        );

        d.record_success(at("2026-12-08T02:00:00Z")).await.unwrap();
        let s = d.state().await.unwrap();
        assert!(!s.failing());
        assert_eq!(s.failure, None);
        assert_eq!(s.notified_at, None);
        assert_eq!(s.last_ok_at, Some(at("2026-12-08T02:00:00Z")));

        d.record_failure(at("2026-12-09T02:00:00Z"), DriveFailure::GrantBroken)
            .await
            .unwrap();
        assert!(d.state().await.unwrap().failing());
        d.clear().await.unwrap();
        assert_eq!(d.state().await.unwrap(), DriveBackupState::default());
    }
}
