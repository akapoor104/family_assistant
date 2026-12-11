//! The family feed's rows (WP-6.6; DESIGN_SPEC section 7).
//!
//! Storage only: who may see an item is decided in `fa-server` at read time
//! (CLAUDE.md rule 4), never here. Milestones are read from the bus's
//! `events` table, once each ([`Feed::unseen_milestone_events`]).

use std::collections::HashMap;

use fa_core::{DataClass, MemberId, PluginId, Subject, Timestamp};
use sqlx::{Row, SqlitePool};

use crate::{StoreError, time};

/// Longest note, in characters (the feed item schema's `text`).
pub const MAX_TEXT: usize = 1000;

/// Most rows one [`Feed::page`] call returns.
pub const MAX_PAGE: u32 = 100;

/// What a feed item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedKind {
    /// A plugin reported a milestone.
    Milestone,
    /// A short note between members.
    Note,
    /// A request to see more of a plugin.
    AskToSee,
}

impl FeedKind {
    /// The stored and API text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Milestone => "milestone",
            Self::Note => "note",
            Self::AskToSee => "ask_to_see",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "milestone" => Some(Self::Milestone),
            "note" => Some(Self::Note),
            "ask_to_see" => Some(Self::AskToSee),
            _ => None,
        }
    }
}

/// The state of an ask-to-see request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskState {
    /// Waiting for the owner.
    Pending,
    /// The owner agreed and the level was set.
    Approved,
    /// The owner said no.
    Declined,
}

impl AskState {
    /// The stored and API text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Declined => "declined",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }
}

/// A feed item as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedRow {
    /// Position, for paging (newer is larger).
    pub seq: i64,
    /// `fd_` id.
    pub id: String,
    /// What it is.
    pub kind: FeedKind,
    /// The member it is from (the owner, for a milestone).
    pub from: MemberId,
    /// A member id, a household id or `family`.
    pub to: String,
    /// The plugin, for a milestone or a request.
    pub plugin: Option<PluginId>,
    /// The text; empty for a sensitive milestone (worded when shown).
    pub text: String,
    /// The level asked for (`summary` or `full`), for a request.
    pub level: Option<String>,
    /// The state, for a request.
    pub state: Option<AskState>,
    /// `personal` or `sensitive`.
    pub data_class: DataClass,
    /// When it was made.
    pub created_at: Timestamp,
}

/// Fields for [`Feed::insert`].
#[derive(Debug, Clone)]
pub struct NewFeedItem {
    /// `fd_` id.
    pub id: String,
    /// What it is.
    pub kind: FeedKind,
    /// From.
    pub from: MemberId,
    /// To (`family`, a member or a household id).
    pub to: String,
    /// The plugin, for a milestone or a request.
    pub plugin: Option<PluginId>,
    /// The text.
    pub text: String,
    /// The level asked for, for a request.
    pub level: Option<String>,
    /// `pending` for a request.
    pub state: Option<AskState>,
    /// `personal` or `sensitive`.
    pub data_class: DataClass,
    /// The bus event it came from, for a milestone.
    pub source_event: Option<String>,
    /// When.
    pub at: Timestamp,
}

/// A stored `goal.milestone.reached` event not yet looked at.
#[derive(Debug, Clone)]
pub struct MilestoneEvent {
    /// `evt_` id.
    pub id: String,
    /// The subject the event is about.
    pub owner: Subject,
    /// The plugin that published it.
    pub source: String,
    /// When it happened.
    pub at: Timestamp,
    /// The payload.
    pub payload: serde_json::Value,
}

/// The feed's tables.
pub struct Feed<'a> {
    pool: &'a SqlitePool,
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT seq, id, kind, from_member, to_target, plugin, text, level, state, \
             data_class, created_at FROM feed_items ",
            $rest
        )
    };
}

fn row_of(row: &sqlx::sqlite::SqliteRow) -> Result<FeedRow, StoreError> {
    let corrupt = StoreError::Corrupt;
    let plugin: Option<String> = row.try_get("plugin")?;
    let state: Option<String> = row.try_get("state")?;
    let class: String = row.try_get("data_class")?;
    Ok(FeedRow {
        seq: row.try_get("seq")?,
        id: row.try_get("id")?,
        kind: FeedKind::parse(&row.try_get::<String, _>("kind")?)
            .ok_or(corrupt("feed_items.kind"))?,
        from: MemberId::parse(row.try_get::<String, _>("from_member")?)
            .map_err(|_| corrupt("feed_items.from_member"))?,
        to: row.try_get("to_target")?,
        plugin: plugin
            .map(PluginId::parse)
            .transpose()
            .map_err(|_| corrupt("feed_items.plugin"))?,
        text: row.try_get("text")?,
        level: row.try_get("level")?,
        state: state
            .map(|s| AskState::parse(&s).ok_or(corrupt("feed_items.state")))
            .transpose()?,
        data_class: if class == "sensitive" {
            DataClass::Sensitive
        } else {
            DataClass::Personal
        },
        created_at: time::from_db(&row.try_get::<String, _>("created_at")?, "feed_items.at")?,
    })
}

fn class_str(class: DataClass) -> &'static str {
    if class.is_sensitive() {
        "sensitive"
    } else {
        "personal"
    }
}

async fn insert_item(
    conn: &mut sqlx::SqliteConnection,
    item: &NewFeedItem,
) -> Result<bool, StoreError> {
    let done = sqlx::query(
        "INSERT OR IGNORE INTO feed_items
         (id, kind, from_member, to_target, plugin, text, level, state, data_class, source_event, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&item.id)
    .bind(item.kind.as_str())
    .bind(item.from.as_str())
    .bind(&item.to)
    .bind(item.plugin.as_ref().map(PluginId::as_str))
    .bind(&item.text)
    .bind(&item.level)
    .bind(item.state.map(AskState::as_str))
    .bind(class_str(item.data_class))
    .bind(&item.source_event)
    .bind(time::to_db(&item.at))
    .execute(conn)
    .await
    .map_err(|e| match e.as_database_error() {
        Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
        _ => StoreError::Database(e),
    })?;
    Ok(done.rows_affected() == 1)
}

impl<'a> Feed<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Stores an item. `false` (nothing changed) when its `source_event` or
    /// id is already stored. [`StoreError::NotFound`] if `from` is gone.
    pub async fn insert(&self, item: &NewFeedItem) -> Result<bool, StoreError> {
        let mut conn = self.pool.acquire().await?;
        insert_item(&mut conn, item).await
    }

    /// One item.
    pub async fn get(&self, id: &str) -> Result<Option<FeedRow>, StoreError> {
        let row = sqlx::query(select!("WHERE id = ?"))
            .bind(id)
            .fetch_optional(self.pool)
            .await?;
        row.as_ref().map(row_of).transpose()
    }

    /// Items newest first, older than `before` (a `seq`).
    pub async fn page(&self, before: Option<i64>, limit: u32) -> Result<Vec<FeedRow>, StoreError> {
        let rows = sqlx::query(select!("WHERE seq < ? ORDER BY seq DESC LIMIT ?"))
            .bind(before.unwrap_or(i64::MAX))
            .bind(i64::from(limit.clamp(1, MAX_PAGE)))
            .fetch_all(self.pool)
            .await?;
        rows.iter().map(row_of).collect()
    }

    /// The pending request `from` made to `to` about `plugin`, if any.
    pub async fn pending_ask(
        &self,
        from: &MemberId,
        to: &str,
        plugin: &PluginId,
    ) -> Result<Option<FeedRow>, StoreError> {
        let row = sqlx::query(select!(
            "WHERE kind = 'ask_to_see' AND state = 'pending'
               AND from_member = ? AND to_target = ? AND plugin = ?"
        ))
        .bind(from.as_str())
        .bind(to)
        .bind(plugin.as_str())
        .fetch_optional(self.pool)
        .await?;
        row.as_ref().map(row_of).transpose()
    }

    /// Moves a pending request to `state`. `false` if it was not pending.
    pub async fn decide(
        &self,
        id: &str,
        state: AskState,
        by: &MemberId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE feed_items SET state = ?, decided_by = ?, decided_at = ?
             WHERE id = ? AND kind = 'ask_to_see' AND state = 'pending'",
        )
        .bind(state.as_str())
        .bind(by.as_str())
        .bind(time::to_db(&now))
        .bind(id)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// The cheerers of each item, oldest cheer first.
    pub async fn cheers(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, Vec<MemberId>>, StoreError> {
        let mut out: HashMap<String, Vec<MemberId>> = HashMap::new();
        for id in ids {
            let rows = sqlx::query(
                "SELECT member FROM feed_reactions WHERE item_id = ? ORDER BY at, member",
            )
            .bind(id)
            .fetch_all(self.pool)
            .await?;
            let mut by = Vec::new();
            for r in rows {
                by.push(
                    MemberId::parse(r.try_get::<String, _>("member")?)
                        .map_err(|_| StoreError::Corrupt("feed_reactions.member"))?,
                );
            }
            if !by.is_empty() {
                out.insert(id.clone(), by);
            }
        }
        Ok(out)
    }

    /// Adds `member`'s cheer. `false` if they had already cheered.
    pub async fn cheer(
        &self,
        id: &str,
        member: &MemberId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "INSERT OR IGNORE INTO feed_reactions (item_id, member, kind, at) VALUES (?, ?, 'cheer', ?)",
        )
        .bind(id)
        .bind(member.as_str())
        .bind(time::to_db(&now))
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Withdraws `member`'s cheer. `false` if there was none.
    pub async fn uncheer(&self, id: &str, member: &MemberId) -> Result<bool, StoreError> {
        let done = sqlx::query("DELETE FROM feed_reactions WHERE item_id = ? AND member = ?")
            .bind(id)
            .bind(member.as_str())
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Stored `goal.milestone.reached` events no one has looked at yet,
    /// oldest first.
    pub async fn unseen_milestone_events(
        &self,
        limit: u32,
    ) -> Result<Vec<MilestoneEvent>, StoreError> {
        self.unseen_events("goal.milestone.reached", limit).await
    }

    /// Events of `topic` the core has not yet looked at, oldest first. The
    /// core marks each with [`Feed::record_event`] (event ids are unique, so
    /// one table serves every topic the core reads).
    pub async fn unseen_events(
        &self,
        topic: &str,
        limit: u32,
    ) -> Result<Vec<MilestoneEvent>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, owner, source, at, payload FROM events
             WHERE topic = ?
               AND id NOT IN (SELECT event_id FROM feed_seen_events)
             ORDER BY created_at, id LIMIT ?",
        )
        .bind(topic)
        .bind(i64::from(limit))
        .fetch_all(self.pool)
        .await?;
        let mut out = Vec::new();
        for r in rows {
            out.push(MilestoneEvent {
                id: r.try_get("id")?,
                owner: Subject::parse(r.try_get::<String, _>("owner")?)
                    .map_err(|_| StoreError::Corrupt("events.owner"))?,
                source: r.try_get("source")?,
                at: time::from_db(&r.try_get::<String, _>("at")?, "events.at")?,
                payload: serde_json::from_str(&r.try_get::<String, _>("payload")?)
                    .map_err(|_| StoreError::Corrupt("events.payload"))?,
            });
        }
        Ok(out)
    }

    /// Marks an event as looked at and, in the same transaction, stores the
    /// item made from it (none when the event does not make one).
    pub async fn record_event(
        &self,
        event_id: &str,
        item: Option<&NewFeedItem>,
    ) -> Result<(), StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query("INSERT OR IGNORE INTO feed_seen_events (event_id) VALUES (?)")
            .bind(event_id)
            .execute(&mut *tx)
            .await?;
        if let Some(item) = item {
            insert_item(&mut tx, item).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Lets the family see that `member` uses `plugin` (or stops it).
    pub async fn set_discoverable(
        &self,
        member: &MemberId,
        plugin: &PluginId,
        on: bool,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        if on {
            sqlx::query(
                "INSERT OR IGNORE INTO feed_discoverable (member, plugin, at) VALUES (?, ?, ?)",
            )
            .bind(member.as_str())
            .bind(plugin.as_str())
            .bind(time::to_db(&now))
            .execute(self.pool)
            .await
            .map_err(|e| match e.as_database_error() {
                Some(db) if db.is_foreign_key_violation() => StoreError::NotFound,
                _ => StoreError::Database(e),
            })?;
        } else {
            sqlx::query("DELETE FROM feed_discoverable WHERE member = ? AND plugin = ?")
                .bind(member.as_str())
                .bind(plugin.as_str())
                .execute(self.pool)
                .await?;
        }
        Ok(())
    }

    /// Every (member, plugin) pair marked discoverable.
    pub async fn discoverable(&self) -> Result<Vec<(MemberId, PluginId)>, StoreError> {
        let rows =
            sqlx::query("SELECT member, plugin FROM feed_discoverable ORDER BY plugin, member")
                .fetch_all(self.pool)
                .await?;
        let mut out = Vec::new();
        for r in rows {
            out.push((
                MemberId::parse(r.try_get::<String, _>("member")?)
                    .map_err(|_| StoreError::Corrupt("feed_discoverable.member"))?,
                PluginId::parse(r.try_get::<String, _>("plugin")?)
                    .map_err(|_| StoreError::Corrupt("feed_discoverable.plugin"))?,
            ));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use fa_core::Role;

    use super::*;
    use crate::{MasterKey, NewMember, Store};

    fn now() -> Timestamp {
        chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap()
    }

    async fn store() -> Store {
        let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap();
        for id in ["m_a", "m_b"] {
            store
                .members()
                .insert(
                    NewMember {
                        id: MemberId::parse(id).unwrap(),
                        name: id.into(),
                        role: Role::Adult,
                        mode: fa_core::Mode::Standard,
                        birth_year: None,
                        email: None,
                    },
                    now(),
                )
                .await
                .unwrap();
        }
        store
    }

    fn note(id: &str, event: Option<&str>) -> NewFeedItem {
        NewFeedItem {
            id: id.into(),
            kind: FeedKind::Note,
            from: MemberId::parse("m_a").unwrap(),
            to: "family".into(),
            plugin: None,
            text: "hello".into(),
            level: None,
            state: None,
            data_class: DataClass::Personal,
            source_event: event.map(str::to_owned),
            at: now(),
        }
    }

    #[tokio::test]
    async fn items_page_newest_first_and_dedupe_by_event() {
        let store = store().await;
        let feed = store.feed();
        assert!(feed.insert(&note("fd_1", Some("evt_1"))).await.unwrap());
        assert!(!feed.insert(&note("fd_2", Some("evt_1"))).await.unwrap());
        assert!(feed.insert(&note("fd_3", None)).await.unwrap());
        let all = feed.page(None, 10).await.unwrap();
        assert_eq!(
            all.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["fd_3", "fd_1"]
        );
        let older = feed.page(Some(all[0].seq), 10).await.unwrap();
        assert_eq!(older.len(), 1);
    }

    #[tokio::test]
    async fn one_cheer_per_member_and_undo() {
        let store = store().await;
        let feed = store.feed();
        feed.insert(&note("fd_1", None)).await.unwrap();
        let b = MemberId::parse("m_b").unwrap();
        assert!(feed.cheer("fd_1", &b, now()).await.unwrap());
        assert!(!feed.cheer("fd_1", &b, now()).await.unwrap());
        let got = feed.cheers(&["fd_1".into()]).await.unwrap();
        assert_eq!(got["fd_1"], vec![b.clone()]);
        assert!(feed.uncheer("fd_1", &b).await.unwrap());
        assert!(!feed.uncheer("fd_1", &b).await.unwrap());
    }

    #[tokio::test]
    async fn requests_are_decided_once() {
        let store = store().await;
        let feed = store.feed();
        let mut ask = note("fd_1", None);
        ask.kind = FeedKind::AskToSee;
        ask.to = "m_b".into();
        ask.plugin = Some(PluginId::parse("budget").unwrap());
        ask.level = Some("full".into());
        ask.state = Some(AskState::Pending);
        feed.insert(&ask).await.unwrap();
        let b = MemberId::parse("m_b").unwrap();
        assert!(
            feed.pending_ask(&ask.from, "m_b", ask.plugin.as_ref().unwrap())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            feed.decide("fd_1", AskState::Approved, &b, now())
                .await
                .unwrap()
        );
        assert!(
            !feed
                .decide("fd_1", AskState::Declined, &b, now())
                .await
                .unwrap()
        );
        let row = feed.get("fd_1").await.unwrap().unwrap();
        assert_eq!(row.state, Some(AskState::Approved));
    }

    #[tokio::test]
    async fn discoverable_is_off_until_set() {
        let store = store().await;
        let feed = store.feed();
        let a = MemberId::parse("m_a").unwrap();
        let p = PluginId::parse("budget").unwrap();
        assert!(feed.discoverable().await.unwrap().is_empty());
        feed.set_discoverable(&a, &p, true, now()).await.unwrap();
        assert_eq!(feed.discoverable().await.unwrap().len(), 1);
        feed.set_discoverable(&a, &p, false, now()).await.unwrap();
        assert!(feed.discoverable().await.unwrap().is_empty());
    }
}
