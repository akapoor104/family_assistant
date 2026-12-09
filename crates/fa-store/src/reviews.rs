//! Which "your review is ready" notices were sent (WP-6.1). Reviews are
//! assembled on demand; only the fact that a notice went out is stored.

use fa_core::{MemberId, Timestamp};
use sqlx::SqlitePool;

use crate::{StoreError, time};

/// Review-ready notices already sent.
pub struct ReviewNotices<'a> {
    pool: &'a SqlitePool,
}

impl<'a> ReviewNotices<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Records that the notice for `period` is being sent to `member`. True
    /// the first time only.
    pub async fn claim(
        &self,
        member: &MemberId,
        period: &str,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO review_notices (member_id, period, at) VALUES (?, ?, ?)",
        )
        .bind(member.as_str())
        .bind(period)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Gives the claim back after a failed send, so the next sweep retries.
    pub async fn release(&self, member: &MemberId, period: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM review_notices WHERE member_id = ? AND period = ?")
            .bind(member.as_str())
            .bind(period)
            .execute(self.pool)
            .await?;
        Ok(())
    }
}
