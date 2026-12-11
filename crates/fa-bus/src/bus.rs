//! The bus: publish, deliver, retry, schedule.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use fa_contract::Manifest;
use fa_core::{DataClass, Event, PluginId, Subject, Timestamp, Topic};
use fa_store::{DeadLetter, Delivery, DeliveryState, ScheduleRow, Store};
use serde_json::json;
use tokio::sync::Notify;

use crate::ids::new_event_id;
use crate::schedule::Cadence;
use crate::{
    Admission, BusError, CORE_SOURCE, Clock, Config, Deliver, DeliveryError, DeliveryFilter,
    PluginDirectory, ScheduleSubjects, TickReport,
};

/// Longest error text kept on a delivery.
const MAX_ERROR_CHARS: usize = 300;

/// A schedule that fires this long after its slot is reported as `late`.
const LATE_AFTER: chrono::Duration = chrono::Duration::minutes(5);

/// Longest the worker sleeps before looking again.
const MAX_IDLE: Duration = Duration::from_secs(30);

/// Shortest worker sleep, so a burst of failures cannot spin.
const MIN_IDLE: Duration = Duration::from_millis(200);

/// How often the worker prunes old events.
const SWEEP_EVERY: chrono::Duration = chrono::Duration::hours(1);

/// What the bus needs from the rest of the server.
#[derive(Clone)]
pub struct Wiring {
    /// Live plugins and their manifests.
    pub directory: Arc<dyn PluginDirectory>,
    /// Calls `handle_event`.
    pub deliver: Arc<dyn Deliver>,
    /// The consent filter.
    pub filter: Arc<dyn DeliveryFilter>,
    /// Who schedules fire for.
    pub subjects: Arc<dyn ScheduleSubjects>,
}

struct Inner {
    store: Store,
    config: Config,
    clock: Clock,
    wiring: Wiring,
    wake: Notify,
}

/// The event bus. Cheap to clone; clones share one queue.
#[derive(Clone)]
pub struct Bus {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus").finish_non_exhaustive()
    }
}

fn short_error(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_ERROR_CHARS)
        .collect();
    clean
}

fn find<'a>(manifests: &'a [Manifest], plugin: &PluginId) -> Option<&'a Manifest> {
    manifests.iter().find(|m| &m.id == plugin)
}

impl Bus {
    /// Builds a bus over `store`. Nothing runs until [`Bus::spawn`] (or the
    /// step functions) is called.
    #[must_use]
    pub fn new(store: Store, config: Config, clock: Clock, wiring: Wiring) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                config,
                clock,
                wiring,
                wake: Notify::new(),
            }),
        }
    }

    /// The current time in the family's time zone.
    fn now(&self) -> Timestamp {
        (self.inner.clock)()
            .with_timezone(&self.inner.config.timezone)
            .fixed_offset()
    }

    /// Stores `event` for every live plugin whose manifest subscribes to its
    /// topic, and wakes the worker. Returns `false` if an event with that id
    /// was already stored (a repeated publish is ignored). Sensitive events
    /// cannot exist as [`Event`] values (DECISIONS 81).
    ///
    /// Who may actually receive it is decided when it is delivered.
    pub async fn publish(&self, event: &Event) -> Result<bool, BusError> {
        let manifests = self.inner.wiring.directory.live().await;
        let topic = event.topic().as_str();
        let subscribers: Vec<PluginId> = manifests
            .iter()
            .filter(|m| m.events.subscribes.iter().any(|t| t == topic))
            .map(|m| m.id.clone())
            .collect();
        self.publish_to(event, &subscribers).await
    }

    /// Stores `event` for exactly these plugins. The seam for events that go
    /// to one plugin, such as `decide.result` (M4). The subscriber's manifest
    /// must still list the topic, and the filter still applies, when the
    /// event is delivered.
    pub async fn publish_to(
        &self,
        event: &Event,
        subscribers: &[PluginId],
    ) -> Result<bool, BusError> {
        let stored = self
            .inner
            .store
            .bus()
            .enqueue(event, subscribers, self.now())
            .await?;
        if stored && !subscribers.is_empty() {
            self.inner.wake.notify_one();
        }
        Ok(stored)
    }

    /// Publishes an event from the core (source `core`), for `member.*`,
    /// `task.*`, `core.*` and the like. Returns its id.
    pub async fn publish_core(
        &self,
        topic: &str,
        owner: Subject,
        data_class: DataClass,
        payload: serde_json::Value,
    ) -> Result<fa_core::EventId, BusError> {
        let event = self.core_event(topic, owner, data_class, payload)?;
        self.publish(&event).await?;
        Ok(event.id().clone())
    }

    /// Publishes a core event for exactly these plugins, such as a task's
    /// event for the plugin that made the task. Each still receives it only
    /// if its manifest subscribes to the topic and the filter allows it.
    pub async fn publish_core_to(
        &self,
        topic: &str,
        owner: Subject,
        data_class: DataClass,
        payload: serde_json::Value,
        subscribers: &[PluginId],
    ) -> Result<fa_core::EventId, BusError> {
        let event = self.core_event(topic, owner, data_class, payload)?;
        self.publish_to(&event, subscribers).await?;
        Ok(event.id().clone())
    }

    fn core_event(
        &self,
        topic: &str,
        owner: Subject,
        data_class: DataClass,
        payload: serde_json::Value,
    ) -> Result<Event, BusError> {
        let now = self.now();
        Ok(Event::new(
            new_event_id(now)?,
            Topic::parse(topic)?,
            owner,
            PluginId::parse(CORE_SOURCE)?,
            data_class,
            now,
            payload,
        )?)
    }

    // ----- delivery -------------------------------------------------------

    /// Handles every delivery that is due now, oldest first, in batches.
    /// Returns how many were handled.
    pub async fn process_due(&self) -> Result<u32, BusError> {
        let mut total = 0;
        loop {
            let due = self
                .inner
                .store
                .bus()
                .due(self.now(), self.inner.config.batch)
                .await?;
            if due.is_empty() {
                return Ok(total);
            }
            let manifests = self.inner.wiring.directory.live().await;
            let mut progressed = false;
            for d in &due {
                progressed |= self.handle(d, &manifests).await?;
                total += 1;
            }
            // A delivery left pending (store failure) would be taken again at
            // once; stop and let the worker back off.
            if !progressed || u32::try_from(due.len()).unwrap_or(u32::MAX) < self.inner.config.batch
            {
                return Ok(total);
            }
        }
    }

    /// One delivery. Returns whether it left the `due` set.
    async fn handle(&self, d: &Delivery, manifests: &[Manifest]) -> Result<bool, BusError> {
        let bus = self.inner.store.bus();
        let id = d.event.id().as_str();
        let now = self.now();
        let skip = |reason: String| async move {
            tracing::debug!(event = id, plugin = %d.subscriber, reason, "event not delivered");
            bus.mark_skipped(id, &d.subscriber, &reason, now).await
        };

        let Some(manifest) = find(manifests, &d.subscriber) else {
            skip("plugin is not live".into()).await?;
            return Ok(true);
        };
        let topic = d.event.topic().as_str();
        if !manifest.events.subscribes.iter().any(|t| t == topic) {
            skip("plugin no longer subscribes to the topic".into()).await?;
            return Ok(true);
        }
        if manifest.permissions.data_class_max < d.event.data_class() {
            skip("event data class is above the plugin's data_class_max".into()).await?;
            return Ok(true);
        }
        match self.inner.wiring.filter.admit(manifest, &d.event).await {
            Admission::Allow => {}
            Admission::Refuse(reason) => {
                skip(format!("filter: {reason}")).await?;
                return Ok(true);
            }
            Admission::Hold(reason) => {
                tracing::debug!(event = id, plugin = %d.subscriber, reason, "delivery held");
                let until = now
                    + chrono::Duration::from_std(crate::HOLD_FOR)
                        .unwrap_or(chrono::Duration::minutes(1));
                bus.defer(id, &d.subscriber, until).await?;
                return Ok(true);
            }
        }

        let attempts = d.attempts + 1;
        match self
            .inner
            .wiring
            .deliver
            .deliver(&d.subscriber, &d.event, now)
            .await
        {
            Ok(()) => bus.mark_delivered(id, &d.subscriber, attempts, now).await?,
            Err(DeliveryError { message, retryable }) => {
                let message = short_error(&message);
                let retry_at =
                    (retryable && attempts < self.inner.config.retry.max_attempts).then(|| {
                        let wait = self.inner.config.retry.delay(attempts);
                        now + chrono::Duration::from_std(wait).unwrap_or(chrono::Duration::hours(1))
                    });
                tracing::warn!(
                    event = id,
                    topic,
                    plugin = %d.subscriber,
                    attempts,
                    dead = retry_at.is_none(),
                    "delivery failed: {message}"
                );
                bus.record_failure(id, &d.subscriber, attempts, &message, retry_at, now)
                    .await?;
            }
        }
        Ok(true)
    }

    // ----- scheduler ------------------------------------------------------

    /// Brings the `schedules` table in line with the live manifests: new
    /// schedules start (first fire after now), schedules whose `every` or
    /// `at` changed restart, and schedules of plugins that are gone or no
    /// longer declare them are removed. A version switch or rollback that
    /// keeps a schedule unchanged keeps its next fire time.
    pub async fn reconcile_schedules(&self) -> Result<(), BusError> {
        let manifests = self.inner.wiring.directory.live().await;
        let bus = self.inner.store.bus();
        let rows = bus.schedules().await?;
        let now = self.now();
        let tz = self.inner.config.timezone;
        let mut wanted = BTreeSet::new();
        for m in &manifests {
            for s in &m.schedules {
                wanted.insert((m.id.to_string(), s.name.clone()));
                let current = rows
                    .iter()
                    .find(|r| r.plugin == m.id.as_str() && r.name == s.name);
                if current.is_some_and(|r| r.every == s.every && r.at == s.at) {
                    continue;
                }
                let Some(cadence) = Cadence::parse(&s.every, s.at.as_deref()) else {
                    tracing::warn!(plugin = %m.id, schedule = s.name, "schedule has a bad interval; not started");
                    continue;
                };
                bus.put_schedule(
                    m.id.as_str(),
                    &s.name,
                    &s.every,
                    s.at.as_deref(),
                    cadence.first(tz, now),
                )
                .await?;
            }
        }
        for r in rows {
            if !wanted.contains(&(r.plugin.clone(), r.name.clone())) {
                bus.delete_schedule(&r.plugin, &r.name).await?;
            }
        }
        Ok(())
    }

    /// Fires every schedule whose time has come: one `schedule.<plugin>.<name>`
    /// event per subject, in one transaction with moving the schedule on. A
    /// schedule that is overdue (the server was down) fires once, not once
    /// per missed slot, and continues from the next slot ahead. Returns the
    /// number of events made.
    pub async fn fire_due_schedules(&self) -> Result<u32, BusError> {
        let bus = self.inner.store.bus();
        let now = self.now();
        let tz = self.inner.config.timezone;
        let due: Vec<ScheduleRow> = bus
            .schedules()
            .await?
            .into_iter()
            .filter(|r| r.next_fire_at <= now)
            .collect();
        if due.is_empty() {
            return Ok(0);
        }
        let manifests = self.inner.wiring.directory.live().await;
        let mut made = 0;
        for row in due {
            let Ok(plugin) = PluginId::parse(&row.plugin) else {
                continue;
            };
            let Some(manifest) = find(&manifests, &plugin) else {
                continue;
            };
            let Some(schedule) = manifest.schedules.iter().find(|s| s.name == row.name) else {
                continue;
            };
            let Some(cadence) = Cadence::parse(&row.every, row.at.as_deref()) else {
                continue;
            };
            let topic = Topic::parse(manifest.schedule_topic(schedule))?;
            let subscribers = if manifest
                .events
                .subscribes
                .iter()
                .any(|t| t == topic.as_str())
            {
                vec![plugin.clone()]
            } else {
                Vec::new()
            };
            let late = now - row.next_fire_at > LATE_AFTER;
            let mut events = Vec::new();
            if !subscribers.is_empty() {
                for subject in self.inner.wiring.subjects.subjects(manifest).await {
                    events.push((
                        Event::new(
                            new_event_id(now)?,
                            topic.clone(),
                            subject,
                            PluginId::parse(CORE_SOURCE)?,
                            DataClass::Public,
                            now,
                            json!({
                                "schedule": row.name,
                                "scheduled_for": row.next_fire_at
                                    .with_timezone(&tz)
                                    .to_rfc3339(),
                                "late": late,
                            }),
                        )?,
                        subscribers.clone(),
                    ));
                }
            }
            let next = cadence.after(tz, row.next_fire_at, now);
            if bus
                .fire_schedule(&row.plugin, &row.name, row.next_fire_at, next, &events, now)
                .await?
            {
                made += u32::try_from(events.len()).unwrap_or(u32::MAX);
            }
        }
        if made > 0 {
            self.inner.wake.notify_one();
        }
        Ok(made)
    }

    // ----- one pass, the worker, housekeeping -------------------------------

    /// One pass: reconcile schedules, fire due ones, deliver what is due.
    pub async fn tick(&self) -> Result<TickReport, BusError> {
        self.reconcile_schedules().await?;
        let fired = self.fire_due_schedules().await?;
        let processed = self.process_due().await?;
        Ok(TickReport { fired, processed })
    }

    /// Prunes events accepted more than the retention period ago whose
    /// deliveries are all finished (ARCHITECTURE section 14). Returns the
    /// number removed.
    pub async fn sweep(&self) -> Result<u64, BusError> {
        let keep = chrono::Duration::from_std(self.inner.config.retention)
            .unwrap_or(chrono::Duration::days(90));
        Ok(self.inner.store.bus().prune(self.now() - keep).await?)
    }

    /// How long the worker may sleep: until the next retry or schedule is
    /// due, within [`MIN_IDLE`] and [`MAX_IDLE`].
    async fn idle(&self) -> Duration {
        let bus = self.inner.store.bus();
        let now = self.now();
        let mut next = bus.next_due().await.ok().flatten();
        if let Ok(rows) = bus.schedules().await {
            let sched = rows.iter().map(|r| r.next_fire_at).min();
            next = match (next, sched) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        next.map_or(MAX_IDLE, |t| {
            (t - now)
                .to_std()
                .unwrap_or(Duration::ZERO)
                .clamp(MIN_IDLE, MAX_IDLE)
        })
    }

    /// Starts the worker: delivers, retries, fires schedules and prunes until
    /// the task is aborted. Pending deliveries from before a restart are
    /// picked up on the first pass. Store errors are logged and the pass is
    /// tried again after a pause.
    #[must_use]
    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let bus = self.clone();
        tokio::spawn(async move {
            let mut last_sweep: Option<chrono::DateTime<Utc>> = None;
            loop {
                match bus.tick().await {
                    Ok(report) if report.fired + report.processed > 0 => {
                        tracing::debug!(
                            fired = report.fired,
                            processed = report.processed,
                            "bus pass"
                        );
                    }
                    Ok(_) => {}
                    Err(e) => tracing::error!(error = %e, "bus pass failed"),
                }
                let now = (bus.inner.clock)().with_timezone(&Utc);
                if last_sweep.is_none_or(|t| now - t >= SWEEP_EVERY) {
                    last_sweep = Some(now);
                    match bus.sweep().await {
                        Ok(n) if n > 0 => tracing::info!(count = n, "old events removed"),
                        Ok(_) => {}
                        Err(e) => tracing::error!(error = %e, "event sweep failed"),
                    }
                }
                let wait = bus.idle().await;
                let _ = tokio::time::timeout(wait, bus.inner.wake.notified()).await;
            }
        })
    }

    // ----- failure hooks for the System screen (WP-2.8) ---------------------

    /// The dead-letter list, newest first.
    pub async fn dead_letters(&self) -> Result<Vec<DeadLetter>, BusError> {
        Ok(self.inner.store.bus().dead_letters().await?)
    }

    /// Queues a dead delivery again with no attempts used. Returns whether
    /// there was one.
    pub async fn retry_dead(&self, event_id: &str, plugin: &PluginId) -> Result<bool, BusError> {
        let found = self
            .inner
            .store
            .bus()
            .retry_dead(event_id, plugin, self.now())
            .await?;
        if found {
            self.inner.wake.notify_one();
        }
        Ok(found)
    }

    /// Gives up on a dead delivery. Returns whether there was one.
    pub async fn discard_dead(&self, event_id: &str, plugin: &PluginId) -> Result<bool, BusError> {
        Ok(self
            .inner
            .store
            .bus()
            .discard_dead(event_id, plugin)
            .await?)
    }

    /// Wakes the worker now, for example after a suspended plugin resumed
    /// and its held deliveries should go out without waiting.
    pub fn wake(&self) {
        self.inner.wake.notify_one();
    }

    /// Failed delivery attempts per plugin in the last `window`, most first.
    /// WP-2.8 combines this with call failures to suspend a plugin after
    /// five in ten minutes.
    pub async fn failure_counts(&self, window: Duration) -> Result<Vec<(String, u32)>, BusError> {
        let since = self.now()
            - chrono::Duration::from_std(window).unwrap_or(chrono::Duration::minutes(10));
        Ok(self.inner.store.bus().failure_counts(since).await?)
    }

    /// Deliveries per state, for the System screen.
    pub async fn counts(&self) -> Result<Vec<(DeliveryState, u64)>, BusError> {
        Ok(self.inner.store.bus().counts().await?)
    }
}
