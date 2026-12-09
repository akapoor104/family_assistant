//! Notification rows (WP-2.6): the inbox, per-channel delivery state, member
//! preferences and web push subscriptions. `fa-notify` owns the logic.
//!
//! The text of an item (title, body, link) and a subscription's endpoint and
//! keys are sealed at rest. Everything else is plain so the queries can work.

use fa_core::{DataClass, MemberId, Timestamp};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

use crate::crypto::FieldCipher;
use crate::{StoreError, time};

/// Longest page the list query returns.
pub const MAX_PAGE: u32 = 100;

/// An inbox item as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredNotification {
    /// `ntf_` id.
    pub id: String,
    /// Recipient.
    pub member: MemberId,
    /// `info`, `action_needed` or `urgent`.
    pub severity: String,
    /// Data class label.
    pub data_class: DataClass,
    /// Plugin id or `core`.
    pub source: String,
    /// Plugin family, for a generic title.
    pub category: Option<String>,
    /// The sealed text, opened: JSON `{title, body, link, public_title}`.
    pub content: String,
    /// When it was read.
    pub read_at: Option<Timestamp>,
    /// When it was archived.
    pub archived_at: Option<Timestamp>,
    /// When it arrived.
    pub created_at: Timestamp,
}

/// Fields for [`Notifications::insert`].
#[derive(Debug, Clone)]
pub struct NewNotification {
    /// `ntf_` id.
    pub id: String,
    /// Recipient.
    pub member: MemberId,
    /// `info`, `action_needed` or `urgent`.
    pub severity: String,
    /// Data class label.
    pub data_class: DataClass,
    /// Plugin id or `core`.
    pub source: String,
    /// Plugin family.
    pub category: Option<String>,
    /// JSON text sealed at rest.
    pub content: String,
}

/// One outside delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRow {
    /// The inbox item.
    pub notification_id: String,
    /// `email` or `push`.
    pub channel: String,
    /// `email`, or the subscription id.
    pub target: String,
    /// `pending`, `digest`, `sent`, `failed` or `skipped`.
    pub state: String,
    /// Attempts made.
    pub attempts: u32,
    /// When the next attempt is due.
    pub next_attempt_at: Timestamp,
    /// Short reason (never item text).
    pub detail: Option<String>,
}

/// Where to put a delivery row.
#[derive(Debug, Clone, Copy)]
pub struct DeliverySlot<'a> {
    /// The inbox item.
    pub notification_id: &'a str,
    /// `email` or `push`.
    pub channel: &'a str,
    /// `email`, or the subscription id.
    pub target: &'a str,
}

/// A delivery state to record.
#[derive(Debug, Clone, Copy)]
pub struct DeliveryState<'a> {
    /// `pending`, `digest`, `sent`, `failed` or `skipped`.
    pub state: &'a str,
    /// Attempts made so far.
    pub attempts: u32,
    /// When the next attempt is due.
    pub next_attempt_at: Timestamp,
    /// Short reason, never item text.
    pub detail: Option<&'a str>,
}

/// A stored web push subscription, opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSubscription {
    /// `psub_` id.
    pub id: String,
    /// Owner.
    pub member: MemberId,
    /// JSON `{endpoint, p256dh, auth}`.
    pub sealed: String,
    /// Device label chosen by the member.
    pub label: String,
    /// When it was registered.
    pub created_at: Timestamp,
}

/// Access to the notification tables.
pub struct Notifications<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
}

pub(crate) fn aad(kind: &str, id: &str) -> Vec<u8> {
    format!("fa-store/notify/{kind}/{id}").into_bytes()
}

fn endpoint_hash(endpoint: &str) -> String {
    Sha256::digest(endpoint.as_bytes())
        .iter()
        .fold(String::new(), |mut s, b| {
            use std::fmt::Write;
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn class_to_db(c: DataClass) -> &'static str {
    match c {
        DataClass::Public => "public",
        DataClass::Personal => "personal",
        DataClass::Sensitive => "sensitive",
    }
}

fn class_from_db(s: &str) -> Result<DataClass, StoreError> {
    match s {
        "public" => Ok(DataClass::Public),
        "personal" => Ok(DataClass::Personal),
        "sensitive" => Ok(DataClass::Sensitive),
        _ => Err(StoreError::Corrupt("notifications.data_class")),
    }
}

fn opt_time(row: &SqliteRow, col: &'static str) -> Result<Option<Timestamp>, StoreError> {
    let text: Option<String> = row.try_get(col)?;
    text.map(|t| time::from_db(&t, col)).transpose()
}

impl<'a> Notifications<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, cipher: &'a FieldCipher) -> Self {
        Self { pool, cipher }
    }

    fn open_text(&self, kind: &str, id: &str, sealed: &[u8]) -> Result<String, StoreError> {
        let bytes = self.cipher.open(sealed, &aad(kind, id))?;
        String::from_utf8(bytes.to_vec()).map_err(|_| StoreError::Corrupt("notify content"))
    }

    fn notification(&self, row: &SqliteRow) -> Result<StoredNotification, StoreError> {
        let id: String = row.try_get("id")?;
        let sealed: Vec<u8> = row.try_get("content")?;
        let member: String = row.try_get("member")?;
        let class: String = row.try_get("data_class")?;
        let created: String = row.try_get("created_at")?;
        Ok(StoredNotification {
            content: self.open_text("item", &id, &sealed)?,
            member: MemberId::parse(member).map_err(|_| StoreError::Corrupt("member id"))?,
            severity: row.try_get("severity")?,
            data_class: class_from_db(&class)?,
            source: row.try_get("source")?,
            category: row.try_get("category")?,
            read_at: opt_time(row, "read_at")?,
            archived_at: opt_time(row, "archived_at")?,
            created_at: time::from_db(&created, "notifications.created_at")?,
            id,
        })
    }

    /// Adds an inbox item.
    pub async fn insert(&self, new: &NewNotification, now: Timestamp) -> Result<(), StoreError> {
        let sealed = self
            .cipher
            .seal(new.content.as_bytes(), &aad("item", &new.id))?;
        sqlx::query(
            "INSERT INTO notifications (id, member, severity, data_class, source, category, content, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&new.id)
        .bind(new.member.as_str())
        .bind(&new.severity)
        .bind(class_to_db(new.data_class))
        .bind(&new.source)
        .bind(&new.category)
        .bind(sealed)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// One item by id, whoever owns it (core use; routes check the owner).
    pub async fn get(&self, id: &str) -> Result<Option<StoredNotification>, StoreError> {
        let row = sqlx::query("SELECT * FROM notifications WHERE id = ?")
            .bind(id)
            .fetch_optional(self.pool)
            .await?;
        row.as_ref().map(|r| self.notification(r)).transpose()
    }

    /// A member's items, newest first. `archived` picks the archive or the
    /// inbox. `before` is the `(created_at, id)` of the last item of the
    /// previous page.
    pub async fn list(
        &self,
        member: &MemberId,
        archived: bool,
        before: Option<(&Timestamp, &str)>,
        limit: u32,
    ) -> Result<Vec<StoredNotification>, StoreError> {
        let limit = limit.clamp(1, MAX_PAGE);
        let sql = "SELECT * FROM notifications WHERE member = ?
             AND ((? = 1 AND archived_at IS NOT NULL) OR (? = 0 AND archived_at IS NULL))
             AND (? IS NULL OR created_at < ? OR (created_at = ? AND id < ?))
             ORDER BY created_at DESC, id DESC LIMIT ?";
        let (ts, id) = match before {
            Some((t, id)) => (Some(time::to_db(t)), id.to_owned()),
            None => (None, String::new()),
        };
        let flag = i64::from(archived);
        let rows = sqlx::query(sql)
            .bind(member.as_str())
            .bind(flag)
            .bind(flag)
            .bind(&ts)
            .bind(&ts)
            .bind(&ts)
            .bind(&id)
            .bind(i64::from(limit))
            .fetch_all(self.pool)
            .await?;
        rows.iter().map(|r| self.notification(r)).collect()
    }

    /// Unread items in the inbox (not archived).
    pub async fn unread_count(&self, member: &MemberId) -> Result<u32, StoreError> {
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM notifications WHERE member = ? AND read_at IS NULL AND archived_at IS NULL",
        )
        .bind(member.as_str())
        .fetch_one(self.pool)
        .await?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Marks one of the member's items read or unread. False if not theirs.
    pub async fn set_read(
        &self,
        member: &MemberId,
        id: &str,
        read: bool,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let at = read.then(|| time::to_db(&now));
        let r = sqlx::query("UPDATE notifications SET read_at = ? WHERE id = ? AND member = ?")
            .bind(at)
            .bind(id)
            .bind(member.as_str())
            .execute(self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Marks every unread item of the member read. Returns how many.
    pub async fn mark_all_read(
        &self,
        member: &MemberId,
        now: Timestamp,
    ) -> Result<u64, StoreError> {
        let r = sqlx::query(
            "UPDATE notifications SET read_at = ? WHERE member = ? AND read_at IS NULL AND archived_at IS NULL",
        )
        .bind(time::to_db(&now))
        .bind(member.as_str())
        .execute(self.pool)
        .await?;
        Ok(r.rows_affected())
    }

    /// Archives or restores one of the member's items. Archiving also marks
    /// it read. False if not theirs.
    pub async fn set_archived(
        &self,
        member: &MemberId,
        id: &str,
        archived: bool,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let now_db = time::to_db(&now);
        let r = if archived {
            sqlx::query(
                "UPDATE notifications SET archived_at = ?, read_at = COALESCE(read_at, ?) WHERE id = ? AND member = ?",
            )
            .bind(&now_db)
            .bind(&now_db)
            .bind(id)
            .bind(member.as_str())
            .execute(self.pool)
            .await?
        } else {
            sqlx::query("UPDATE notifications SET archived_at = NULL WHERE id = ? AND member = ?")
                .bind(id)
                .bind(member.as_str())
                .execute(self.pool)
                .await?
        };
        Ok(r.rows_affected() > 0)
    }

    /// Deletes items created before `cutoff` that are read or archived.
    pub async fn prune(&self, cutoff: Timestamp) -> Result<u64, StoreError> {
        let r = sqlx::query(
            "DELETE FROM notifications WHERE created_at < ? AND (read_at IS NOT NULL OR archived_at IS NOT NULL)",
        )
        .bind(time::to_db(&cutoff))
        .execute(self.pool)
        .await?;
        Ok(r.rows_affected())
    }

    /// Queues an outside delivery. A repeated call for the same target is
    /// ignored.
    pub async fn add_delivery(
        &self,
        slot: DeliverySlot<'_>,
        state: DeliveryState<'_>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR IGNORE INTO notification_deliveries
             (notification_id, channel, target, state, attempts, next_attempt_at, detail, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(slot.notification_id)
        .bind(slot.channel)
        .bind(slot.target)
        .bind(state.state)
        .bind(i64::from(state.attempts))
        .bind(time::to_db(&state.next_attempt_at))
        .bind(state.detail)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    fn delivery(row: &SqliteRow) -> Result<DeliveryRow, StoreError> {
        let next: String = row.try_get("next_attempt_at")?;
        let attempts: i64 = row.try_get("attempts")?;
        Ok(DeliveryRow {
            notification_id: row.try_get("notification_id")?,
            channel: row.try_get("channel")?,
            target: row.try_get("target")?,
            state: row.try_get("state")?,
            attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
            next_attempt_at: time::from_db(&next, "notification_deliveries.next_attempt_at")?,
            detail: row.try_get("detail")?,
        })
    }

    /// Pending deliveries due at `now`, oldest first.
    pub async fn due_deliveries(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> Result<Vec<DeliveryRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM notification_deliveries WHERE state = 'pending' AND next_attempt_at <= ?
             ORDER BY next_attempt_at, notification_id LIMIT ?",
        )
        .bind(time::to_db(&now))
        .bind(i64::from(limit))
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(Self::delivery).collect()
    }

    /// The earliest time a pending delivery is due.
    pub async fn next_due(&self) -> Result<Option<Timestamp>, StoreError> {
        let row: Option<(Option<String>,)> = sqlx::query_as(
            "SELECT MIN(next_attempt_at) FROM notification_deliveries WHERE state = 'pending'",
        )
        .fetch_optional(self.pool)
        .await?;
        row.and_then(|(t,)| t)
            .map(|t| time::from_db(&t, "notification_deliveries.next_attempt_at"))
            .transpose()
    }

    /// Deliveries of one item.
    pub async fn deliveries_of(&self, id: &str) -> Result<Vec<DeliveryRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM notification_deliveries WHERE notification_id = ? ORDER BY channel, target",
        )
        .bind(id)
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(Self::delivery).collect()
    }

    /// Records the outcome of an attempt.
    pub async fn update_delivery(
        &self,
        slot: DeliverySlot<'_>,
        state: DeliveryState<'_>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE notification_deliveries SET state = ?, attempts = ?, next_attempt_at = ?, detail = ?, updated_at = ?
             WHERE notification_id = ? AND channel = ? AND target = ?",
        )
        .bind(state.state)
        .bind(i64::from(state.attempts))
        .bind(time::to_db(&state.next_attempt_at))
        .bind(state.detail)
        .bind(time::to_db(&now))
        .bind(slot.notification_id)
        .bind(slot.channel)
        .bind(slot.target)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Items of the member waiting for the digest, oldest first.
    pub async fn digest_items(
        &self,
        member: &MemberId,
        now: Timestamp,
    ) -> Result<Vec<StoredNotification>, StoreError> {
        let rows = sqlx::query(
            "SELECT n.* FROM notifications n JOIN notification_deliveries d ON d.notification_id = n.id
             WHERE n.member = ? AND d.channel = 'email' AND d.state = 'digest' AND d.next_attempt_at <= ?
             ORDER BY n.created_at, n.id",
        )
        .bind(member.as_str())
        .bind(time::to_db(&now))
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(|r| self.notification(r)).collect()
    }

    /// Members with at least one item waiting for a digest.
    pub async fn members_with_digest(&self, now: Timestamp) -> Result<Vec<MemberId>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT DISTINCT n.member FROM notifications n JOIN notification_deliveries d ON d.notification_id = n.id
             WHERE d.channel = 'email' AND d.state = 'digest' AND d.next_attempt_at <= ?",
        )
        .bind(time::to_db(&now))
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|(m,)| MemberId::parse(m).map_err(|_| StoreError::Corrupt("member id")))
            .collect()
    }

    /// Sets the state of a member's digest rows that are due.
    pub async fn finish_digest(
        &self,
        member: &MemberId,
        state: &str,
        detail: Option<&str>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE notification_deliveries SET state = ?, detail = ?, updated_at = ?
             WHERE channel = 'email' AND state = 'digest' AND next_attempt_at <= ?
             AND notification_id IN (SELECT id FROM notifications WHERE member = ?)",
        )
        .bind(state)
        .bind(detail)
        .bind(time::to_db(&now))
        .bind(time::to_db(&now))
        .bind(member.as_str())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// The member's preferences JSON, if ever saved.
    pub async fn prefs(&self, member: &MemberId) -> Result<Option<String>, StoreError> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT body FROM notification_prefs WHERE member = ?")
                .bind(member.as_str())
                .fetch_optional(self.pool)
                .await?;
        Ok(row.map(|(b,)| b))
    }

    /// Saves the member's preferences JSON.
    pub async fn put_prefs(
        &self,
        member: &MemberId,
        body: &str,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO notification_prefs (member, body, updated_at) VALUES (?, ?, ?)
             ON CONFLICT (member) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
        )
        .bind(member.as_str())
        .bind(body)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Registers a push subscription. An endpoint already registered (by
    /// anyone) is taken over by the new owner and its keys replaced, since a
    /// browser profile signing in as someone else is the same device.
    /// Returns the subscription's id.
    pub async fn put_subscription(
        &self,
        id: &str,
        member: &MemberId,
        endpoint: &str,
        sealed_json: &str,
        label: &str,
        now: Timestamp,
    ) -> Result<String, StoreError> {
        let hash = endpoint_hash(endpoint);
        let existing: Option<(String,)> =
            sqlx::query_as("SELECT id FROM push_subscriptions WHERE endpoint_hash = ?")
                .bind(&hash)
                .fetch_optional(self.pool)
                .await?;
        let id = existing.map_or_else(|| id.to_owned(), |(i,)| i);
        let sealed = self.cipher.seal(sealed_json.as_bytes(), &aad("sub", &id))?;
        sqlx::query(
            "INSERT INTO push_subscriptions (id, member, endpoint_hash, sealed, label, created_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (endpoint_hash) DO UPDATE SET member = excluded.member, sealed = excluded.sealed, label = excluded.label",
        )
        .bind(&id)
        .bind(member.as_str())
        .bind(&hash)
        .bind(sealed)
        .bind(label)
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(id)
    }

    fn subscription(&self, row: &SqliteRow) -> Result<StoredSubscription, StoreError> {
        let id: String = row.try_get("id")?;
        let sealed: Vec<u8> = row.try_get("sealed")?;
        let member: String = row.try_get("member")?;
        let created: String = row.try_get("created_at")?;
        Ok(StoredSubscription {
            sealed: self.open_text("sub", &id, &sealed)?,
            member: MemberId::parse(member).map_err(|_| StoreError::Corrupt("member id"))?,
            label: row.try_get("label")?,
            created_at: time::from_db(&created, "push_subscriptions.created_at")?,
            id,
        })
    }

    /// The member's subscriptions.
    pub async fn subscriptions(
        &self,
        member: &MemberId,
    ) -> Result<Vec<StoredSubscription>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM push_subscriptions WHERE member = ? ORDER BY created_at, id",
        )
        .bind(member.as_str())
        .fetch_all(self.pool)
        .await?;
        rows.iter().map(|r| self.subscription(r)).collect()
    }

    /// One subscription by id.
    pub async fn subscription_by_id(
        &self,
        id: &str,
    ) -> Result<Option<StoredSubscription>, StoreError> {
        let row = sqlx::query("SELECT * FROM push_subscriptions WHERE id = ?")
            .bind(id)
            .fetch_optional(self.pool)
            .await?;
        row.as_ref().map(|r| self.subscription(r)).transpose()
    }

    /// Removes a subscription. With `member`, only if it is theirs.
    pub async fn delete_subscription(
        &self,
        id: &str,
        member: Option<&MemberId>,
    ) -> Result<bool, StoreError> {
        let owner = member.map(MemberId::as_str);
        let r = sqlx::query(
            "DELETE FROM push_subscriptions WHERE id = ? AND (? IS NULL OR member = ?)",
        )
        .bind(id)
        .bind(owner)
        .bind(owner)
        .execute(self.pool)
        .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Removes the member's subscription for `endpoint`.
    pub async fn delete_subscription_by_endpoint(
        &self,
        member: &MemberId,
        endpoint: &str,
    ) -> Result<bool, StoreError> {
        let r =
            sqlx::query("DELETE FROM push_subscriptions WHERE endpoint_hash = ? AND member = ?")
                .bind(endpoint_hash(endpoint))
                .bind(member.as_str())
                .execute(self.pool)
                .await?;
        Ok(r.rows_affected() > 0)
    }
}
