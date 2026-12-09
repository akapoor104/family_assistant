//! Google grants and sync bookkeeping (WP-3.3).
//!
//! A member has at most one grant: Google issues one refresh token per member
//! and OAuth client, and incremental authorisation adds scopes to it. The
//! grant row says which features the member turned on and whether the token
//! still works; the refresh token itself is in `secrets` as
//! `google.refresh:<member>`, so it is encrypted like every other secret and
//! readable by anything that opens the store with the master key, including
//! `fa-cli` while the server is stopped (Drive backup, WP-3.4).

use std::collections::BTreeSet;

use fa_core::{MemberId, Timestamp};
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::secrets::Secrets;
use crate::{StoreError, time};

/// One Google feature a member can turn on. Each needs one OAuth scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GoogleScope {
    /// Mirror tasks into Google Calendar (`calendar.events`).
    Calendar,
    /// Mirror tasks into Google Tasks (`tasks`).
    Tasks,
    /// Back up to Drive, only to files the app created (`drive.file`).
    Drive,
}

impl GoogleScope {
    /// Every scope.
    pub const ALL: [Self; 3] = [Self::Calendar, Self::Tasks, Self::Drive];

    /// The short name stored and used in the API.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
            Self::Tasks => "tasks",
            Self::Drive => "drive",
        }
    }

    /// Parses a short name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The OAuth scope URL requested for this feature.
    #[must_use]
    pub fn url(self) -> &'static str {
        match self {
            Self::Calendar => "https://www.googleapis.com/auth/calendar.events",
            Self::Tasks => "https://www.googleapis.com/auth/tasks",
            Self::Drive => "https://www.googleapis.com/auth/drive.file",
        }
    }
}

/// Whether the token still works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantStatus {
    /// Working as far as is known.
    Ok,
    /// Google refused the token (revoked or expired); the member must connect again.
    Broken,
}

/// A member's Google grant (never the token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleGrant {
    /// Whose it is.
    pub member: MemberId,
    /// Features turned on.
    pub scopes: BTreeSet<GoogleScope>,
    /// Whether the token works.
    pub status: GrantStatus,
    /// When it was marked broken.
    pub broken_at: Option<Timestamp>,
    /// First connected.
    pub created_at: Timestamp,
    /// Last changed.
    pub updated_at: Timestamp,
}

/// Sync progress for one member.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncState {
    /// Consecutive failed passes.
    pub failures: u32,
    /// Do not try before this.
    pub next_attempt_at: Option<Timestamp>,
    /// Last pass that finished.
    pub last_synced_at: Option<Timestamp>,
    /// The member was already told the grant is broken.
    pub notified_broken: bool,
}

/// One mirrored item: a task in one Google service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncItem {
    /// `tsk_...` (the task may no longer exist).
    pub task_id: String,
    /// `Calendar` or `Tasks`.
    pub service: GoogleScope,
    /// Google's id for it.
    pub external_id: String,
    /// Hash of what was sent.
    pub fingerprint: String,
}

fn scopes_text(scopes: &BTreeSet<GoogleScope>) -> String {
    scopes
        .iter()
        .map(|s| s.name())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_scopes(text: &str) -> Result<BTreeSet<GoogleScope>, StoreError> {
    text.split(' ')
        .map(|n| GoogleScope::parse(n).ok_or(StoreError::Corrupt("google_grants.scopes")))
        .collect()
}

fn secret_name(member: &MemberId) -> String {
    format!("google.refresh:{}", member.as_str().to_ascii_lowercase())
}

#[derive(sqlx::FromRow)]
struct GrantRow {
    member: String,
    scopes: String,
    status: String,
    broken_at: Option<String>,
    created_at: String,
    updated_at: String,
}

impl GrantRow {
    fn decode(self) -> Result<GoogleGrant, StoreError> {
        Ok(GoogleGrant {
            member: MemberId::parse(self.member)
                .map_err(|_| StoreError::Corrupt("google_grants.member"))?,
            scopes: parse_scopes(&self.scopes)?,
            status: match self.status.as_str() {
                "ok" => GrantStatus::Ok,
                "broken" => GrantStatus::Broken,
                _ => return Err(StoreError::Corrupt("google_grants.status")),
            },
            broken_at: self
                .broken_at
                .map(|t| time::from_db(&t, "google_grants.broken_at"))
                .transpose()?,
            created_at: time::from_db(&self.created_at, "google_grants.created_at")?,
            updated_at: time::from_db(&self.updated_at, "google_grants.updated_at")?,
        })
    }
}

/// Access to the Google grant and sync tables.
pub struct GoogleGrants<'a> {
    pool: &'a SqlitePool,
    secrets: Secrets<'a>,
}

impl<'a> GoogleGrants<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, secrets: Secrets<'a>) -> Self {
        Self { pool, secrets }
    }

    /// The member's grant, if they connected.
    pub async fn get(&self, member: &MemberId) -> Result<Option<GoogleGrant>, StoreError> {
        sqlx::query_as::<_, GrantRow>(
            "SELECT member, scopes, status, broken_at, created_at, updated_at \
             FROM google_grants WHERE member = ?",
        )
        .bind(member.as_str())
        .fetch_optional(self.pool)
        .await?
        .map(GrantRow::decode)
        .transpose()
    }

    /// Every grant that includes `scope`, working or broken.
    pub async fn with_scope(&self, scope: GoogleScope) -> Result<Vec<GoogleGrant>, StoreError> {
        let rows = sqlx::query_as::<_, GrantRow>(
            "SELECT member, scopes, status, broken_at, created_at, updated_at \
             FROM google_grants ORDER BY member",
        )
        .fetch_all(self.pool)
        .await?;
        let mut out = Vec::new();
        for row in rows {
            let grant = row.decode()?;
            if grant.scopes.contains(&scope) {
                out.push(grant);
            }
        }
        Ok(out)
    }

    /// Records a completed consent: adds `scopes` to the member's grant and
    /// stores `refresh_token` (Google sends a new one on consent; if it did
    /// not, the earlier one is kept, and with none at all this is refused).
    /// The grant is marked working again.
    pub async fn connect(
        &self,
        member: &MemberId,
        scopes: &BTreeSet<GoogleScope>,
        refresh_token: Option<&str>,
        now: Timestamp,
    ) -> Result<GoogleGrant, StoreError> {
        if scopes.is_empty() {
            return Err(StoreError::Invalid("no scopes"));
        }
        let name = secret_name(member);
        match refresh_token.filter(|t| !t.is_empty()) {
            Some(token) => self.secrets.put(&name, token.as_bytes(), now).await?,
            None if self.secrets.get(&name).await?.is_none() => {
                return Err(StoreError::Invalid("no refresh token"));
            }
            None => {}
        }
        let mut all = self
            .get(member)
            .await?
            .map(|g| g.scopes)
            .unwrap_or_default();
        all.extend(scopes.iter().copied());
        let now_db = time::to_db(&now);
        sqlx::query(
            "INSERT INTO google_grants (member, scopes, status, broken_at, created_at, updated_at) \
             VALUES (?, ?, 'ok', NULL, ?, ?) \
             ON CONFLICT (member) DO UPDATE SET scopes = excluded.scopes, status = 'ok', \
             broken_at = NULL, updated_at = excluded.updated_at",
        )
        .bind(member.as_str())
        .bind(scopes_text(&all))
        .bind(&now_db)
        .bind(&now_db)
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        sqlx::query(
            "UPDATE google_sync_state SET failures = 0, next_attempt_at = NULL, \
             notified_broken = 0 WHERE member = ?",
        )
        .bind(member.as_str())
        .execute(self.pool)
        .await?;
        self.get(member).await?.ok_or(StoreError::NotFound)
    }

    /// The refresh token, decrypted. Zeroed on drop.
    pub async fn refresh_token(
        &self,
        member: &MemberId,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        self.secrets.get(&secret_name(member)).await
    }

    /// Takes `scopes` out of the grant. When none is left the grant and its
    /// token are deleted (the caller revokes the token at Google first).
    /// Returns the scopes that remain.
    pub async fn remove_scopes(
        &self,
        member: &MemberId,
        scopes: &BTreeSet<GoogleScope>,
        now: Timestamp,
    ) -> Result<BTreeSet<GoogleScope>, StoreError> {
        let Some(grant) = self.get(member).await? else {
            return Ok(BTreeSet::new());
        };
        let left: BTreeSet<_> = grant.scopes.difference(scopes).copied().collect();
        if left.is_empty() {
            self.delete(member).await?;
        } else {
            sqlx::query("UPDATE google_grants SET scopes = ?, updated_at = ? WHERE member = ?")
                .bind(scopes_text(&left))
                .bind(time::to_db(&now))
                .bind(member.as_str())
                .execute(self.pool)
                .await?;
        }
        Ok(left)
    }

    /// Deletes the grant, its token, its sync state and its mirrored items.
    pub async fn delete(&self, member: &MemberId) -> Result<(), StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        for table in ["google_sync_items", "google_sync_state", "google_grants"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE member = ?"
            )))
            .bind(member.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        // The trigger already removed it; this also covers an odd name.
        self.secrets.delete(&secret_name(member)).await?;
        Ok(())
    }

    /// Marks the grant broken: Google refused the token. Returns whether a
    /// working grant was changed.
    pub async fn mark_broken(&self, member: &MemberId, now: Timestamp) -> Result<bool, StoreError> {
        let now_db = time::to_db(&now);
        let done = sqlx::query(
            "UPDATE google_grants SET status = 'broken', broken_at = ?, updated_at = ? \
             WHERE member = ? AND status = 'ok'",
        )
        .bind(&now_db)
        .bind(&now_db)
        .bind(member.as_str())
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Sync state (defaults if none yet).
    pub async fn sync_state(&self, member: &MemberId) -> Result<SyncState, StoreError> {
        let row: Option<(i64, Option<String>, Option<String>, i64)> = sqlx::query_as(
            "SELECT failures, next_attempt_at, last_synced_at, notified_broken \
             FROM google_sync_state WHERE member = ?",
        )
        .bind(member.as_str())
        .fetch_optional(self.pool)
        .await?;
        let Some((failures, next, last, notified)) = row else {
            return Ok(SyncState::default());
        };
        Ok(SyncState {
            failures: u32::try_from(failures).unwrap_or(u32::MAX),
            next_attempt_at: next
                .map(|t| time::from_db(&t, "google_sync_state.next_attempt_at"))
                .transpose()?,
            last_synced_at: last
                .map(|t| time::from_db(&t, "google_sync_state.last_synced_at"))
                .transpose()?,
            notified_broken: notified != 0,
        })
    }

    /// Writes the sync state.
    pub async fn set_sync_state(
        &self,
        member: &MemberId,
        state: &SyncState,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO google_sync_state (member, failures, next_attempt_at, last_synced_at, notified_broken) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (member) DO UPDATE SET failures = excluded.failures, \
             next_attempt_at = excluded.next_attempt_at, last_synced_at = excluded.last_synced_at, \
             notified_broken = excluded.notified_broken",
        )
        .bind(member.as_str())
        .bind(i64::from(state.failures))
        .bind(state.next_attempt_at.as_ref().map(time::to_db))
        .bind(state.last_synced_at.as_ref().map(time::to_db))
        .bind(i64::from(state.notified_broken))
        .execute(self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
            _ => StoreError::Database(e),
        })?;
        Ok(())
    }

    /// What has been mirrored for the member in one service.
    pub async fn items(
        &self,
        member: &MemberId,
        service: GoogleScope,
    ) -> Result<Vec<SyncItem>, StoreError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT task_id, external_id, fingerprint FROM google_sync_items \
             WHERE member = ? AND service = ? ORDER BY task_id",
        )
        .bind(member.as_str())
        .bind(service.name())
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(task_id, external_id, fingerprint)| SyncItem {
                task_id,
                service,
                external_id,
                fingerprint,
            })
            .collect())
    }

    /// Records (or replaces) a mirrored item.
    pub async fn put_item(
        &self,
        member: &MemberId,
        item: &SyncItem,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO google_sync_items (member, task_id, service, external_id, fingerprint, synced_at) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (member, task_id, service) DO UPDATE SET external_id = excluded.external_id, \
             fingerprint = excluded.fingerprint, synced_at = excluded.synced_at",
        )
        .bind(member.as_str())
        .bind(&item.task_id)
        .bind(item.service.name())
        .bind(&item.external_id)
        .bind(&item.fingerprint)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Forgets a mirrored item.
    pub async fn delete_item(
        &self,
        member: &MemberId,
        task_id: &str,
        service: GoogleScope,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM google_sync_items WHERE member = ? AND task_id = ? AND service = ?",
        )
        .bind(member.as_str())
        .bind(task_id)
        .bind(service.name())
        .execute(self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::members::tests::{at, parent};
    use crate::{MasterKey, Store};

    async fn store() -> (Store, MemberId) {
        let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        let p = parent();
        let id = p.id.clone();
        store
            .members()
            .insert(p, at("2026-12-07T10:00:00Z"))
            .await
            .unwrap();
        (store, id)
    }

    fn set(s: &[GoogleScope]) -> BTreeSet<GoogleScope> {
        s.iter().copied().collect()
    }

    #[tokio::test]
    async fn scopes_add_up_and_the_token_is_encrypted() {
        let (store, m) = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let g = store.google();
        assert!(
            g.connect(&m, &set(&[GoogleScope::Calendar]), None, now)
                .await
                .is_err(),
            "no token at all"
        );
        g.connect(&m, &set(&[GoogleScope::Calendar]), Some("rt-1"), now)
            .await
            .unwrap();
        // A later consent for more scopes keeps the token if none is sent.
        let grant = g
            .connect(&m, &set(&[GoogleScope::Drive]), None, now)
            .await
            .unwrap();
        assert_eq!(
            grant.scopes,
            set(&[GoogleScope::Calendar, GoogleScope::Drive])
        );
        assert_eq!(
            g.refresh_token(&m).await.unwrap().unwrap().as_slice(),
            b"rt-1"
        );
        let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT ciphertext FROM secrets")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert!(!raw.windows(4).any(|w| w == b"rt-1"));

        let left = g
            .remove_scopes(&m, &set(&[GoogleScope::Calendar]), now)
            .await
            .unwrap();
        assert_eq!(left, set(&[GoogleScope::Drive]));
        assert!(g.refresh_token(&m).await.unwrap().is_some());
        let left = g
            .remove_scopes(&m, &set(&[GoogleScope::Drive]), now)
            .await
            .unwrap();
        assert!(left.is_empty());
        assert!(g.get(&m).await.unwrap().is_none());
        assert!(g.refresh_token(&m).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn broken_grants_and_deleting_a_member_remove_the_token() {
        let (store, m) = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let g = store.google();
        g.connect(&m, &set(&[GoogleScope::Tasks]), Some("rt"), now)
            .await
            .unwrap();
        assert!(g.mark_broken(&m, now).await.unwrap());
        assert!(!g.mark_broken(&m, now).await.unwrap());
        assert_eq!(
            g.get(&m).await.unwrap().unwrap().status,
            GrantStatus::Broken
        );
        assert_eq!(g.with_scope(GoogleScope::Tasks).await.unwrap().len(), 1);
        assert!(
            g.with_scope(GoogleScope::Calendar)
                .await
                .unwrap()
                .is_empty()
        );
        // Connecting again heals it.
        let healed = g
            .connect(&m, &set(&[GoogleScope::Tasks]), Some("rt2"), now)
            .await
            .unwrap();
        assert_eq!(healed.status, GrantStatus::Ok);

        sqlx::query("DELETE FROM members WHERE id = ?")
            .bind(m.as_str())
            .execute(store.pool())
            .await
            .unwrap();
        assert!(store.secrets().names().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn sync_state_and_items_round_trip() {
        let (store, m) = store().await;
        let now = at("2026-12-07T10:00:00Z");
        let g = store.google();
        assert_eq!(g.sync_state(&m).await.unwrap(), SyncState::default());
        let state = SyncState {
            failures: 2,
            next_attempt_at: Some(now),
            last_synced_at: None,
            notified_broken: true,
        };
        g.set_sync_state(&m, &state).await.unwrap();
        assert_eq!(g.sync_state(&m).await.unwrap(), state);
        let item = SyncItem {
            task_id: "tsk_1".into(),
            service: GoogleScope::Calendar,
            external_id: "e1".into(),
            fingerprint: "f".into(),
        };
        g.put_item(&m, &item, now).await.unwrap();
        assert_eq!(g.items(&m, GoogleScope::Calendar).await.unwrap(), [item]);
        assert!(g.items(&m, GoogleScope::Tasks).await.unwrap().is_empty());
        g.delete_item(&m, "tsk_1", GoogleScope::Calendar)
            .await
            .unwrap();
        assert!(g.items(&m, GoogleScope::Calendar).await.unwrap().is_empty());
    }
}
