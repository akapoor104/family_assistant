//! PIN state: the per-member "PIN allowed" flag for adults and the lockout
//! counter (DESIGN_SPEC section 3). The PIN hash itself is
//! `members.pin_hash`; the store never sees a PIN.

use fa_core::MemberId;
use sqlx::SqlitePool;

use crate::StoreError;

/// PIN state of one member. A member with no row has the defaults: not
/// allowed, no failures, not locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PinState {
    /// An admin allowed PIN login for this adult. Children never need it.
    pub allowed: bool,
    /// Wrong attempts since the last success or unlock.
    pub failed_count: u32,
    /// Locked until a guardian (or an admin, for adults) unlocks the profile.
    pub locked: bool,
}

/// Access to the `pin_state` table.
pub struct Pins<'a> {
    pool: &'a SqlitePool,
}

type Row = (i64, i64, i64);

fn state(row: Row) -> PinState {
    PinState {
        allowed: row.0 != 0,
        failed_count: u32::try_from(row.1).unwrap_or(u32::MAX),
        locked: row.2 != 0,
    }
}

impl<'a> Pins<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// The member's PIN state.
    pub async fn get(&self, member: &MemberId) -> Result<PinState, StoreError> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT allowed, failed_count, locked FROM pin_state WHERE member_id = ?",
        )
        .bind(member.as_str())
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(state).unwrap_or_default())
    }

    /// Sets the "PIN allowed" flag. [`StoreError::NotFound`] if no such member.
    pub async fn set_allowed(&self, member: &MemberId, allowed: bool) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO pin_state (member_id, allowed) VALUES (?, ?)
             ON CONFLICT (member_id) DO UPDATE SET allowed = excluded.allowed",
        )
        .bind(member.as_str())
        .bind(i64::from(allowed))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        Ok(())
    }

    /// Counts one wrong attempt in a single statement (so parallel guesses
    /// cannot slip past the limit) and locks the profile once the count
    /// reaches `max`. Returns the state after the attempt.
    pub async fn record_failure(
        &self,
        member: &MemberId,
        max: u32,
    ) -> Result<PinState, StoreError> {
        let max = i64::from(max);
        let row: Row = sqlx::query_as(
            "INSERT INTO pin_state (member_id, failed_count, locked) VALUES (?, 1, ?)
             ON CONFLICT (member_id) DO UPDATE SET
               failed_count = failed_count + 1,
               locked = CASE WHEN failed_count + 1 >= ? THEN 1 ELSE locked END
             RETURNING allowed, failed_count, locked",
        )
        .bind(member.as_str())
        .bind(i64::from(max <= 1))
        .bind(max)
        .fetch_one(self.pool)
        .await?;
        Ok(state(row))
    }

    /// A correct PIN: clears the failure count (a locked profile stays locked).
    pub async fn record_success(&self, member: &MemberId) -> Result<(), StoreError> {
        sqlx::query("UPDATE pin_state SET failed_count = 0 WHERE member_id = ? AND locked = 0")
            .bind(member.as_str())
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Unlocks the profile and clears the count. Returns whether it was locked.
    pub async fn unlock(&self, member: &MemberId) -> Result<bool, StoreError> {
        let was: Option<i64> =
            sqlx::query_scalar("SELECT locked FROM pin_state WHERE member_id = ?")
                .bind(member.as_str())
                .fetch_optional(self.pool)
                .await?;
        sqlx::query("UPDATE pin_state SET failed_count = 0, locked = 0 WHERE member_id = ?")
            .bind(member.as_str())
            .execute(self.pool)
            .await?;
        Ok(was == Some(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::members::tests::{at, parent, store};

    #[tokio::test]
    async fn defaults_flag_and_lockout() {
        let store = store().await;
        let m = store
            .members()
            .insert(parent(), at("2026-12-07T10:00:00Z"))
            .await
            .unwrap();
        let pins = store.pins();
        assert_eq!(pins.get(&m.id).await.unwrap(), PinState::default());
        pins.set_allowed(&m.id, true).await.unwrap();
        assert!(pins.get(&m.id).await.unwrap().allowed);

        for n in 1..5 {
            let s = pins.record_failure(&m.id, 5).await.unwrap();
            assert_eq!((s.failed_count, s.locked), (n, false));
        }
        let s = pins.record_failure(&m.id, 5).await.unwrap();
        assert_eq!((s.failed_count, s.locked, s.allowed), (5, true, true));
        // A correct PIN does not unlock.
        pins.record_success(&m.id).await.unwrap();
        assert!(pins.get(&m.id).await.unwrap().locked);
        assert!(pins.unlock(&m.id).await.unwrap());
        assert_eq!(
            pins.get(&m.id).await.unwrap(),
            PinState {
                allowed: true,
                failed_count: 0,
                locked: false
            }
        );
        assert!(!pins.unlock(&m.id).await.unwrap());
    }

    #[tokio::test]
    async fn success_clears_the_count() {
        let store = store().await;
        let m = store
            .members()
            .insert(parent(), at("2026-12-07T10:00:00Z"))
            .await
            .unwrap();
        store.pins().record_failure(&m.id, 5).await.unwrap();
        store.pins().record_failure(&m.id, 5).await.unwrap();
        store.pins().record_success(&m.id).await.unwrap();
        assert_eq!(store.pins().get(&m.id).await.unwrap().failed_count, 0);
    }

    #[tokio::test]
    async fn unknown_member_is_not_found() {
        let store = store().await;
        let ghost = MemberId::parse("m_ghost").unwrap();
        assert!(matches!(
            store.pins().set_allowed(&ghost, true).await,
            Err(StoreError::NotFound)
        ));
    }
}
