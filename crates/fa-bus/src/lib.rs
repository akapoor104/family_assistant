//! Event bus and scheduler (WP-2.4), and the Tasks entity (WP-2.5, [`Tasks`]).
//!
//! - **Persisted queue.** [`Bus::publish`] stores the event and one pending
//!   delivery per subscribing plugin, in the one SQLite file (tables from
//!   migration 0006, accessed through `fa_store::Bus`). Nothing is lost on a
//!   restart: pending deliveries are picked up again.
//! - **At-least-once delivery.** A delivery is marked done only after the
//!   subscriber's `handle_event` returned. A failure is retried with growing
//!   delays ([`RetryPolicy`]); after the last attempt the delivery is a dead
//!   letter an admin can retry or discard. A crash between handling and
//!   marking repeats the call, so subscribers drop duplicates by event id.
//! - **Seams.** This crate does not depend on `fa-host` (the other way
//!   round, ARCHITECTURE section 2). `fa-server` implements
//!   [`PluginDirectory`], [`Deliver`], [`DeliveryFilter`] and
//!   [`ScheduleSubjects`] over the host, and decides consent there (CLAUDE.md
//!   rule 4). Nothing in here checks consent itself, except the data class
//!   ceiling in the subscriber's manifest.
//! - **Scheduler.** Live manifests' `[[schedules]]` become rows in
//!   `schedules`; [`Bus::fire_due_schedules`] turns each due one into a
//!   `schedule.<plugin>.<name>` event per subject, in the family's time zone.
//! - **Worker.** [`Bus::spawn`] runs all of it in one tokio task.

mod bus;
mod ids;
pub mod recurrence;
mod schedule;
mod tasks;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use fa_contract::Manifest;
use fa_core::{CoreError, Event, PluginId, Subject, Timestamp};
use fa_store::StoreError;
use thiserror::Error;

pub use bus::{Bus, Wiring};
pub use fa_store::{DeadLetter, DeliveryState, ScheduleRow};
pub use schedule::Cadence;
pub use tasks::{
    Bucket, CORE_TASK_SOURCE, GENERIC_TITLE, NoReminders, ReminderKind, Scope, Source, TaskError,
    TaskReminder, TaskReminders, Tasks, TodayList, outward_title, title_for,
};

/// Returns the current time. Injected so tests can move time.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// A boxed future, so the seam traits can be used as `dyn`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The source recorded on events the core publishes (`member.*`, `task.*`,
/// `core.*`, `schedule.*`).
pub const CORE_SOURCE: &str = "core";

/// Why a bus operation failed.
#[derive(Debug, Error)]
pub enum BusError {
    /// The database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// An id, topic or event was refused (for example a sensitive event).
    #[error(transparent)]
    Core(#[from] CoreError),
    /// The operating system's random source failed.
    #[error("random source unavailable")]
    Random,
}

/// The plugins that are live now and their manifests: where subscribers and
/// schedules come from.
pub trait PluginDirectory: Send + Sync {
    /// Manifests of every plugin with a live version.
    fn live(&self) -> BoxFuture<'_, Vec<Manifest>>;
}

/// Why a delivery attempt failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryError {
    /// What went wrong, for the log and the dead-letter list.
    pub message: String,
    /// Whether another attempt may succeed. `false` sends the delivery
    /// straight to the dead letters (the plugin said the event is invalid
    /// or denied; repeating cannot help).
    pub retryable: bool,
}

impl DeliveryError {
    /// A failure worth retrying (timeout, trap, plugin error).
    #[must_use]
    pub fn retry(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }

    /// A failure retrying cannot fix.
    #[must_use]
    pub fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

/// Hands an event to a plugin: calls its `handle_event` with viewer `system`
/// and the event's owner as subject. `now` is the family-time-zone time to
/// give as `ctx.now`.
pub trait Deliver: Send + Sync {
    /// Calls `plugin`'s `handle_event`.
    fn deliver<'a>(
        &'a self,
        plugin: &'a PluginId,
        event: &'a Event,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), DeliveryError>>;
}

/// The consent filter's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// Deliver.
    Allow,
    /// Do not deliver; the reason is recorded on the delivery.
    Refuse(String),
    /// Do not deliver yet and do not count an attempt: the delivery stays
    /// queued and is asked again after [`HOLD_FOR`]. For a suspended
    /// subscriber (WP-2.8): nothing is lost or dead-lettered while it is paused.
    Hold(String),
}

/// The consent filter hook (ARCHITECTURE section 6): may this plugin receive
/// this event? Asked at delivery time, so a change of enablement or consent
/// takes effect for events still queued. WP-2.2 (enablement) and WP-2.3
/// (consent) provide the real rule in `fa-server`.
pub trait DeliveryFilter: Send + Sync {
    /// Whether `subscriber` (its live manifest) may receive `event`.
    fn admit<'a>(&'a self, subscriber: &'a Manifest, event: &'a Event) -> BoxFuture<'a, Admission>;
}

/// The subjects a schedule fires for: one `schedule.<plugin>.<name>` event
/// is made per subject, so the plugin runs once for each member (or
/// household) it is enabled for. WP-2.2 supplies the enabled subjects.
pub trait ScheduleSubjects: Send + Sync {
    /// Subjects `plugin` should be woken for.
    fn subjects<'a>(&'a self, plugin: &'a Manifest) -> BoxFuture<'a, Vec<Subject>>;
}

/// How long a held delivery waits before the filter is asked again.
pub const HOLD_FOR: Duration = Duration::from_secs(60);

/// How failed deliveries are retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Attempts in all, the first included. The delivery is dead after this many failures.
    pub max_attempts: u32,
    /// Wait after the 1st failure, the 2nd, and so on; the last entry is
    /// reused if there are more failures than entries.
    pub delays: Vec<Duration>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            delays: vec![
                Duration::from_secs(30),
                Duration::from_secs(2 * 60),
                Duration::from_secs(10 * 60),
                Duration::from_secs(60 * 60),
            ],
        }
    }
}

impl RetryPolicy {
    /// The wait after the `failures`-th failure (1-based).
    #[must_use]
    pub fn delay(&self, failures: u32) -> Duration {
        let i = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX);
        self.delays
            .get(i)
            .or(self.delays.last())
            .copied()
            .unwrap_or(Duration::from_secs(60))
    }
}

/// Bus settings.
#[derive(Debug, Clone)]
pub struct Config {
    /// The family's time zone (`FA_TIMEZONE`): schedules fire in it and
    /// plugins see `ctx.now` in it.
    pub timezone: chrono_tz::Tz,
    /// Retries.
    pub retry: RetryPolicy,
    /// Most deliveries taken from the queue in one go.
    pub batch: u32,
    /// Finished events older than this are pruned (ARCHITECTURE section 14).
    pub retention: Duration,
}

impl Config {
    /// Defaults for `timezone`: 5 attempts, batches of 100, 90 days.
    #[must_use]
    pub fn new(timezone: chrono_tz::Tz) -> Self {
        Self {
            timezone,
            retry: RetryPolicy::default(),
            batch: 100,
            retention: Duration::from_secs(90 * 24 * 60 * 60),
        }
    }
}

/// What one pass of the worker did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Schedule events made (one per subject).
    pub fired: u32,
    /// Deliveries handled (delivered, skipped, retried or dead).
    pub processed: u32,
}
