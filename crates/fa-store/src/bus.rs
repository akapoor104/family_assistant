//! The event queue and schedule state (WP-2.4). `fa-bus` owns the logic (who
//! receives what, retries, when schedules fire); this module keeps the rows
//! and makes each step one transaction.
//!
//! Sensitive events never reach this table: [`Event`] cannot hold one and the
//! column is checked.

use fa_core::{Event, PluginId, Timestamp};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::StoreError;
use crate::time::{from_db, to_db};

/// Where a delivery is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryState {
    /// Waiting for its next attempt.
    Pending,
    /// The subscriber handled it.
    Delivered,
    /// Not delivered because the filter or the data class refused it.
    Skipped,
    /// Failed every retry; in the dead-letter list.
    Dead,
    /// Dead, and an admin discarded it.
    Discarded,
}

impl DeliveryState {
    /// The stored name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Delivered => "delivered",
            Self::Skipped => "skipped",
            Self::Dead => "dead",
            Self::Discarded => "discarded",
        }
    }

    fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "pending" => Self::Pending,
            "delivered" => Self::Delivered,
            "skipped" => Self::Skipped,
            "dead" => Self::Dead,
            "discarded" => Self::Discarded,
            _ => return Err(StoreError::Corrupt("event_deliveries.state")),
        })
    }
}

/// A delivery that is due.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    /// The event.
    pub event: Event,
    /// The plugin to hand it to.
    pub subscriber: PluginId,
    /// Attempts made so far.
    pub attempts: u32,
}

/// A delivery that failed all its retries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadLetter {
    /// The event id.
    pub event_id: String,
    /// Its topic.
    pub topic: String,
    /// The plugin that could not take it.
    pub subscriber: String,
    /// Attempts made.
    pub attempts: u32,
    /// The last error, shortened.
    pub error: String,
    /// When it was given up on.
    pub died_at: Timestamp,
}

/// A registered schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRow {
    /// The plugin.
    pub plugin: String,
    /// Name within the plugin.
    pub name: String,
    /// Interval text as in the manifest.
    pub every: String,
    /// Local time of day as in the manifest.
    pub at: Option<String>,
    /// When it next fires.
    pub next_fire_at: Timestamp,
    /// When it last fired.
    pub last_fired_at: Option<Timestamp>,
}

/// Access to the bus tables.
#[derive(Debug, Clone, Copy)]
pub struct Bus<'a> {
    pool: &'a SqlitePool,
}

type EventRow = (String, String, String, String, String, String, String);
type DueRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
);
type ScheduleSqlRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
);

fn count(n: i64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn event_from(r: EventRow) -> Result<Event, StoreError> {
    let corrupt = |_| StoreError::Corrupt("events");
    Event::new(
        fa_core::EventId::parse(r.0).map_err(corrupt)?,
        fa_core::Topic::parse(r.1).map_err(corrupt)?,
        fa_core::Subject::parse(r.2).map_err(corrupt)?,
        PluginId::parse(r.3).map_err(corrupt)?,
        serde_json::from_value(serde_json::Value::String(r.4))
            .map_err(|_| StoreError::Corrupt("events.data_class"))?,
        from_db(&r.5, "events.at")?,
        serde_json::from_str(&r.6).map_err(|_| StoreError::Corrupt("events.payload"))?,
    )
    .map_err(corrupt)
}

async fn insert_event(
    tx: &mut Transaction<'_, Sqlite>,
    event: &Event,
    subscribers: &[PluginId],
    now: Timestamp,
) -> Result<bool, StoreError> {
    let class = serde_json::to_value(event.data_class())
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let done = sqlx::query(
        "INSERT OR IGNORE INTO events (id, topic, owner, source, data_class, at, payload, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(event.id().as_str())
    .bind(event.topic().as_str())
    .bind(event.owner().as_str())
    .bind(event.source().as_str())
    .bind(class)
    .bind(to_db(&event.at()))
    .bind(event.payload().to_string())
    .bind(to_db(&now))
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    for s in subscribers {
        sqlx::query(
            "INSERT OR IGNORE INTO event_deliveries (event_id, subscriber, state, next_attempt_at) \
             VALUES (?, ?, 'pending', ?)",
        )
        .bind(event.id().as_str())
        .bind(s.as_str())
        .bind(to_db(&now))
        .execute(&mut **tx)
        .await?;
    }
    Ok(true)
}

impl<'a> Bus<'a> {
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Stores `event` with one pending delivery per subscriber, all due at
    /// `now`. Returns `false` (and changes nothing) when an event with that
    /// id is already stored.
    pub async fn enqueue(
        &self,
        event: &Event,
        subscribers: &[PluginId],
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let stored = insert_event(&mut tx, event, subscribers, now).await?;
        tx.commit().await?;
        Ok(stored)
    }

    /// The stored event with this id.
    pub async fn event(&self, id: &str) -> Result<Option<Event>, StoreError> {
        let row: Option<EventRow> = sqlx::query_as(
            "SELECT id, topic, owner, source, data_class, at, payload FROM events WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool)
        .await?;
        row.map(event_from).transpose()
    }

    /// Pending deliveries due at `now`, oldest first.
    pub async fn due(&self, now: Timestamp, limit: u32) -> Result<Vec<Delivery>, StoreError> {
        let rows: Vec<DueRow> = sqlx::query_as(
            "SELECT e.id, e.topic, e.owner, e.source, e.data_class, e.at, e.payload, d.subscriber, d.attempts \
             FROM event_deliveries d JOIN events e ON e.id = d.event_id \
             WHERE d.state = 'pending' AND d.next_attempt_at <= ? \
             ORDER BY d.next_attempt_at, e.id LIMIT ?",
        )
        .bind(to_db(&now))
        .bind(i64::from(limit))
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Delivery {
                    event: event_from((r.0, r.1, r.2, r.3, r.4, r.5, r.6))?,
                    subscriber: PluginId::parse(r.7)
                        .map_err(|_| StoreError::Corrupt("event_deliveries.subscriber"))?,
                    attempts: count(r.8),
                })
            })
            .collect()
    }

    /// When the next pending delivery is due.
    pub async fn next_due(&self) -> Result<Option<Timestamp>, StoreError> {
        let row: (Option<String>,) = sqlx::query_as(
            "SELECT MIN(next_attempt_at) FROM event_deliveries WHERE state = 'pending'",
        )
        .fetch_one(self.pool)
        .await?;
        row.0
            .map(|t| from_db(&t, "event_deliveries.next_attempt_at"))
            .transpose()
    }

    /// Marks a pending delivery handled. `attempts` includes this one.
    pub async fn mark_delivered(
        &self,
        event_id: &str,
        subscriber: &PluginId,
        attempts: u32,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.finish(
            event_id,
            subscriber,
            DeliveryState::Delivered,
            attempts,
            None,
            now,
        )
        .await
    }

    /// Marks a pending delivery as deliberately not made, with the reason.
    pub async fn mark_skipped(
        &self,
        event_id: &str,
        subscriber: &PluginId,
        reason: &str,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.finish(
            event_id,
            subscriber,
            DeliveryState::Skipped,
            0,
            Some(reason),
            now,
        )
        .await
    }

    async fn finish(
        &self,
        event_id: &str,
        subscriber: &PluginId,
        state: DeliveryState,
        attempts: u32,
        note: Option<&str>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE event_deliveries SET state = ?, attempts = MAX(attempts, ?), \
             last_error = ?, finished_at = ? \
             WHERE event_id = ? AND subscriber = ? AND state = 'pending'",
        )
        .bind(state.as_str())
        .bind(i64::from(attempts))
        .bind(note)
        .bind(to_db(&now))
        .bind(event_id)
        .bind(subscriber.as_str())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Holds a pending delivery until `until` without counting an attempt
    /// (the subscriber is suspended, DECISIONS 186).
    pub async fn defer(
        &self,
        event_id: &str,
        subscriber: &PluginId,
        until: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE event_deliveries SET next_attempt_at = ? \
             WHERE event_id = ? AND subscriber = ? AND state = 'pending'",
        )
        .bind(to_db(&until))
        .bind(event_id)
        .bind(subscriber.as_str())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Records a failed attempt. With `retry_at` the delivery stays pending
    /// until then; without it the delivery is dead and listed in
    /// `dead_letters`. `attempts` is the number made including this one.
    pub async fn record_failure(
        &self,
        event_id: &str,
        subscriber: &PluginId,
        attempts: u32,
        error: &str,
        retry_at: Option<Timestamp>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query(
            "INSERT INTO delivery_failures (subscriber, event_id, at, error) VALUES (?, ?, ?, ?)",
        )
        .bind(subscriber.as_str())
        .bind(event_id)
        .bind(to_db(&now))
        .bind(error)
        .execute(&mut *tx)
        .await?;
        let attempts = i64::from(attempts);
        if let Some(at) = retry_at {
            sqlx::query(
                "UPDATE event_deliveries SET attempts = ?, next_attempt_at = ?, last_error = ? \
                 WHERE event_id = ? AND subscriber = ? AND state = 'pending'",
            )
            .bind(attempts)
            .bind(to_db(&at))
            .bind(error)
            .bind(event_id)
            .bind(subscriber.as_str())
            .execute(&mut *tx)
            .await?;
        } else {
            let done = sqlx::query(
                "UPDATE event_deliveries SET state = 'dead', attempts = ?, last_error = ?, finished_at = ? \
                 WHERE event_id = ? AND subscriber = ? AND state = 'pending'",
            )
            .bind(attempts)
            .bind(error)
            .bind(to_db(&now))
            .bind(event_id)
            .bind(subscriber.as_str())
            .execute(&mut *tx)
            .await?;
            if done.rows_affected() > 0 {
                sqlx::query(
                    "INSERT OR REPLACE INTO dead_letters (event_id, subscriber, attempts, error, died_at) \
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(event_id)
                .bind(subscriber.as_str())
                .bind(attempts)
                .bind(error)
                .bind(to_db(&now))
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// The dead-letter list, newest first.
    pub async fn dead_letters(&self) -> Result<Vec<DeadLetter>, StoreError> {
        let rows: Vec<(String, String, String, i64, String, String)> = sqlx::query_as(
            "SELECT d.event_id, e.topic, d.subscriber, d.attempts, d.error, d.died_at \
             FROM dead_letters d JOIN events e ON e.id = d.event_id \
             ORDER BY d.died_at DESC, d.event_id",
        )
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(DeadLetter {
                    event_id: r.0,
                    topic: r.1,
                    subscriber: r.2,
                    attempts: count(r.3),
                    error: r.4,
                    died_at: from_db(&r.5, "dead_letters.died_at")?,
                })
            })
            .collect()
    }

    /// Puts a dead delivery back in the queue with no attempts, due `now`.
    /// Returns whether there was one.
    pub async fn retry_dead(
        &self,
        event_id: &str,
        subscriber: &PluginId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let done = sqlx::query(
            "UPDATE event_deliveries SET state = 'pending', attempts = 0, next_attempt_at = ?, finished_at = NULL \
             WHERE event_id = ? AND subscriber = ? AND state = 'dead'",
        )
        .bind(to_db(&now))
        .bind(event_id)
        .bind(subscriber.as_str())
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM dead_letters WHERE event_id = ? AND subscriber = ?")
            .bind(event_id)
            .bind(subscriber.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(done.rows_affected() > 0)
    }

    /// Gives up on a dead delivery for good. Returns whether there was one.
    pub async fn discard_dead(
        &self,
        event_id: &str,
        subscriber: &PluginId,
    ) -> Result<bool, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let done = sqlx::query(
            "UPDATE event_deliveries SET state = 'discarded' \
             WHERE event_id = ? AND subscriber = ? AND state = 'dead'",
        )
        .bind(event_id)
        .bind(subscriber.as_str())
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM dead_letters WHERE event_id = ? AND subscriber = ?")
            .bind(event_id)
            .bind(subscriber.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(done.rows_affected() > 0)
    }

    /// Failed delivery attempts per plugin since `since`, most failures first.
    pub async fn failure_counts(&self, since: Timestamp) -> Result<Vec<(String, u32)>, StoreError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT subscriber, COUNT(*) AS n FROM delivery_failures WHERE at >= ? \
             GROUP BY subscriber ORDER BY n DESC, subscriber",
        )
        .bind(to_db(&since))
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(|(p, n)| (p, count(n))).collect())
    }

    /// The state, attempts and last error of one delivery.
    pub async fn delivery_state(
        &self,
        event_id: &str,
        subscriber: &PluginId,
    ) -> Result<Option<(DeliveryState, u32, Option<String>)>, StoreError> {
        let row: Option<(String, i64, Option<String>)> = sqlx::query_as(
            "SELECT state, attempts, last_error FROM event_deliveries \
             WHERE event_id = ? AND subscriber = ?",
        )
        .bind(event_id)
        .bind(subscriber.as_str())
        .fetch_optional(self.pool)
        .await?;
        row.map(|(s, a, e)| Ok((DeliveryState::parse(&s)?, count(a), e)))
            .transpose()
    }

    /// Number of deliveries per state, for the System screen.
    pub async fn counts(&self) -> Result<Vec<(DeliveryState, u64)>, StoreError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT state, COUNT(*) FROM event_deliveries GROUP BY state ORDER BY state",
        )
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|(s, n)| Ok((DeliveryState::parse(&s)?, u64::try_from(n).unwrap_or(0))))
            .collect()
    }

    /// Removes events accepted before `before` whose deliveries are all
    /// finished (delivered, skipped or discarded), and failure records older
    /// than `before`. Events with a pending or dead delivery stay. Returns
    /// the number of events removed.
    pub async fn prune(&self, before: Timestamp) -> Result<u64, StoreError> {
        let cutoff = to_db(&before);
        let mut tx = crate::begin_write(self.pool).await?;
        let done = sqlx::query(
            "DELETE FROM events WHERE created_at < ? AND NOT EXISTS \
             (SELECT 1 FROM event_deliveries d WHERE d.event_id = events.id \
              AND d.state IN ('pending', 'dead'))",
        )
        .bind(&cutoff)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM delivery_failures WHERE at < ?")
            .bind(&cutoff)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(done.rows_affected())
    }

    /// Every registered schedule.
    pub async fn schedules(&self) -> Result<Vec<ScheduleRow>, StoreError> {
        let rows: Vec<ScheduleSqlRow> = sqlx::query_as(
            "SELECT plugin, name, every, at, next_fire_at, last_fired_at \
             FROM schedules ORDER BY plugin, name",
        )
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(ScheduleRow {
                    plugin: r.0,
                    name: r.1,
                    every: r.2,
                    at: r.3,
                    next_fire_at: from_db(&r.4, "schedules.next_fire_at")?,
                    last_fired_at: r
                        .5
                        .map(|t| from_db(&t, "schedules.last_fired_at"))
                        .transpose()?,
                })
            })
            .collect()
    }

    /// Registers a schedule, replacing one with the same plugin and name.
    pub async fn put_schedule(
        &self,
        plugin: &str,
        name: &str,
        every: &str,
        at: Option<&str>,
        next_fire_at: Timestamp,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO schedules (plugin, name, every, at, next_fire_at) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (plugin, name) DO UPDATE SET every = excluded.every, at = excluded.at, \
             next_fire_at = excluded.next_fire_at, last_fired_at = NULL",
        )
        .bind(plugin)
        .bind(name)
        .bind(every)
        .bind(at)
        .bind(to_db(&next_fire_at))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Forgets a schedule.
    pub async fn delete_schedule(&self, plugin: &str, name: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM schedules WHERE plugin = ? AND name = ?")
            .bind(plugin)
            .bind(name)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Fires a schedule in one transaction: moves `next_fire_at` from
    /// `expected` to `next` and enqueues the events, so a crash cannot fire
    /// twice or advance without firing. Returns `false` and does nothing if
    /// the schedule's `next_fire_at` is no longer `expected`.
    pub async fn fire_schedule(
        &self,
        plugin: &str,
        name: &str,
        expected: Timestamp,
        next: Timestamp,
        events: &[(Event, Vec<PluginId>)],
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let mut tx = crate::begin_write(self.pool).await?;
        let done = sqlx::query(
            "UPDATE schedules SET next_fire_at = ?, last_fired_at = ? \
             WHERE plugin = ? AND name = ? AND next_fire_at = ?",
        )
        .bind(to_db(&next))
        .bind(to_db(&now))
        .bind(plugin)
        .bind(name)
        .bind(to_db(&expected))
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        for (event, subscribers) in events {
            insert_event(&mut tx, event, subscribers, now).await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}
