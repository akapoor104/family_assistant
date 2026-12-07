//! Bus tests with a fake plugin host and a movable clock.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::DateTime;
use fa_contract::Manifest;
use fa_core::{DataClass, Event, EventId, PluginId, Subject, Timestamp, Topic};
use fa_store::{MasterKey, Store};
use serde_json::json;

use crate::*;

const ALICE: &str = "m_alice";
const BOB: &str = "m_bob";

fn t(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

fn plugin(id: &str) -> PluginId {
    PluginId::parse(id).unwrap()
}

fn manifest(
    id: &str,
    subscribes: &[&str],
    schedule: Option<(&str, &str)>,
    class: &str,
) -> Manifest {
    let list = |items: &[&str]| {
        items
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut subs: Vec<String> = subscribes.iter().map(|s| (*s).to_owned()).collect();
    let mut sched = String::new();
    if let Some((every, at)) = schedule {
        subs.push(format!("schedule.{id}.daily"));
        sched = format!("[[schedules]]\nname = \"daily\"\nevery = \"{every}\"\nat = \"{at}\"\n");
    }
    let subs: Vec<&str> = subs.iter().map(String::as_str).collect();
    Manifest::from_toml(&format!(
        r#"
id = "{id}"
contract = "0.1"
name = "Test {id}"
version = "0.1.0"
family = "test"
archetypes = ["tracker"]
audience = "everyone"
scope = "member"
description = "Bus test."

[permissions]
services = ["store", "bus"]
data_class_max = "{class}"

[events]
publishes = ["note.added"]
subscribes = [{subs}]

{sched}

[[views]]
id = "home"
title = "Home"
"#,
        subs = list(&subs),
    ))
    .unwrap()
}

#[derive(Default)]
struct Fakes {
    manifests: Mutex<Vec<Manifest>>,
    /// Answers for the next deliveries, in order; empty means success.
    results: Mutex<VecDeque<Result<(), DeliveryError>>>,
    delivered: Mutex<Vec<(String, String, String)>>,
    payloads: Mutex<Vec<serde_json::Value>>,
    refuse: Mutex<Vec<String>>,
    subjects: Mutex<Vec<Subject>>,
}

impl PluginDirectory for Fakes {
    fn live(&self) -> BoxFuture<'_, Vec<Manifest>> {
        Box::pin(async { self.manifests.lock().unwrap().clone() })
    }
}

impl Deliver for Fakes {
    fn deliver<'a>(
        &'a self,
        plugin: &'a PluginId,
        event: &'a Event,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), DeliveryError>> {
        Box::pin(async move {
            self.payloads.lock().unwrap().push(event.payload().clone());
            self.delivered.lock().unwrap().push((
                plugin.to_string(),
                event.topic().to_string(),
                format!("{}|{}", event.owner(), now.to_rfc3339()),
            ));
            self.results.lock().unwrap().pop_front().unwrap_or(Ok(()))
        })
    }
}

impl DeliveryFilter for Fakes {
    fn admit<'a>(
        &'a self,
        subscriber: &'a Manifest,
        _event: &'a Event,
    ) -> BoxFuture<'a, Admission> {
        Box::pin(async move {
            if self
                .refuse
                .lock()
                .unwrap()
                .contains(&subscriber.id.to_string())
            {
                Admission::Refuse("no consent".into())
            } else {
                Admission::Allow
            }
        })
    }
}

impl ScheduleSubjects for Fakes {
    fn subjects<'a>(&'a self, _plugin: &'a Manifest) -> BoxFuture<'a, Vec<Subject>> {
        Box::pin(async { self.subjects.lock().unwrap().clone() })
    }
}

struct Rig {
    bus: Bus,
    store: Store,
    fakes: Arc<Fakes>,
    now: Arc<Mutex<Timestamp>>,
}

impl Rig {
    async fn new(tz: chrono_tz::Tz, start: &str) -> Self {
        let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
            .await
            .unwrap();
        Self::over(store, tz, start, Arc::new(Fakes::default()))
    }

    fn over(store: Store, tz: chrono_tz::Tz, start: &str, fakes: Arc<Fakes>) -> Self {
        let now = Arc::new(Mutex::new(t(start)));
        let clock: Clock = {
            let now = Arc::clone(&now);
            Arc::new(move || *now.lock().unwrap())
        };
        let wiring = Wiring {
            directory: fakes.clone(),
            deliver: fakes.clone(),
            filter: fakes.clone(),
            subjects: fakes.clone(),
        };
        let bus = Bus::new(store.clone(), Config::new(tz), clock, wiring);
        Self {
            bus,
            store,
            fakes,
            now,
        }
    }

    fn set_plugins(&self, manifests: Vec<Manifest>) {
        *self.fakes.manifests.lock().unwrap() = manifests;
    }

    fn set_now(&self, s: &str) {
        *self.now.lock().unwrap() = t(s);
    }

    fn advance(&self, d: Duration) {
        let mut now = self.now.lock().unwrap();
        *now += chrono::Duration::from_std(d).unwrap();
    }

    fn delivered(&self) -> Vec<(String, String, String)> {
        self.fakes.delivered.lock().unwrap().clone()
    }

    async fn state(&self, event: &str, plugin: &str) -> (DeliveryState, u32, Option<String>) {
        self.store
            .bus()
            .delivery_state(event, &PluginId::parse(plugin).unwrap())
            .await
            .unwrap()
            .unwrap()
    }
}

fn event(id: &str, topic: &str, owner: &str, class: DataClass) -> Event {
    Event::new(
        EventId::parse(id).unwrap(),
        Topic::parse(topic).unwrap(),
        Subject::parse(owner).unwrap(),
        plugin("source"),
        class,
        t("2027-01-10T12:00:00Z"),
        json!({"n": 1}),
    )
    .unwrap()
}

const UTC: chrono_tz::Tz = chrono_tz::UTC;

#[tokio::test]
async fn publish_reaches_subscribers_only() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![
        manifest("alpha", &["note.added"], None, "personal"),
        manifest("beta", &["other.thing"], None, "personal"),
    ]);
    let e = event("evt_1", "note.added", ALICE, DataClass::Personal);
    assert!(rig.bus.publish(&e).await.unwrap());
    assert_eq!(rig.bus.process_due().await.unwrap(), 1);

    let calls = rig.delivered();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "alpha");
    assert_eq!(calls[0].1, "note.added");
    assert!(calls[0].2.starts_with("m_alice|"));
    assert_eq!(
        rig.state("evt_1", "alpha").await.0,
        DeliveryState::Delivered
    );

    // Stored as published, and delivered once.
    assert_eq!(rig.store.bus().event("evt_1").await.unwrap().unwrap(), e);
    assert_eq!(rig.bus.process_due().await.unwrap(), 0);
}

#[tokio::test]
async fn publishing_the_same_event_twice_makes_one_delivery() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "personal")]);
    let e = event("evt_1", "note.added", ALICE, DataClass::Personal);
    assert!(rig.bus.publish(&e).await.unwrap());
    assert!(!rig.bus.publish(&e).await.unwrap());
    rig.bus.process_due().await.unwrap();
    assert_eq!(rig.delivered().len(), 1);
}

#[tokio::test]
async fn retries_with_backoff_then_succeeds() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "personal")]);
    rig.fakes.results.lock().unwrap().extend([
        Err(DeliveryError::retry("boom")),
        Err(DeliveryError::retry("boom again")),
    ]);
    rig.bus
        .publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();

    rig.bus.process_due().await.unwrap();
    assert_eq!(rig.delivered().len(), 1);
    let (state, attempts, error) = rig.state("evt_1", "alpha").await;
    assert_eq!((state, attempts), (DeliveryState::Pending, 1));
    assert_eq!(error.as_deref(), Some("boom"));

    // Not due yet: the first wait is 30 s.
    rig.advance(Duration::from_secs(29));
    assert_eq!(rig.bus.process_due().await.unwrap(), 0);
    rig.advance(Duration::from_secs(2));
    rig.bus.process_due().await.unwrap();
    assert_eq!(rig.delivered().len(), 2);
    assert_eq!(rig.state("evt_1", "alpha").await.1, 2);

    // The second wait is 2 minutes; then it works.
    rig.advance(Duration::from_secs(119));
    assert_eq!(rig.bus.process_due().await.unwrap(), 0);
    rig.advance(Duration::from_secs(2));
    rig.bus.process_due().await.unwrap();
    assert_eq!(rig.delivered().len(), 3);
    let (state, attempts, _) = rig.state("evt_1", "alpha").await;
    assert_eq!((state, attempts), (DeliveryState::Delivered, 3));
    assert!(rig.bus.dead_letters().await.unwrap().is_empty());

    let counts = rig
        .bus
        .failure_counts(Duration::from_secs(600))
        .await
        .unwrap();
    assert_eq!(counts, vec![("alpha".to_owned(), 2)]);
}

#[tokio::test]
async fn exhausted_retries_become_a_dead_letter_that_can_be_retried_or_discarded() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "personal")]);
    rig.fakes
        .results
        .lock()
        .unwrap()
        .extend((0..5).map(|_| Err(DeliveryError::retry("always\nfails"))));
    rig.bus
        .publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    for _ in 0..5 {
        rig.bus.process_due().await.unwrap();
        rig.advance(Duration::from_secs(3601));
    }
    assert_eq!(rig.delivered().len(), 5);
    assert_eq!(rig.state("evt_1", "alpha").await.0, DeliveryState::Dead);
    // Nothing more is tried.
    assert_eq!(rig.bus.process_due().await.unwrap(), 0);

    let dead = rig.bus.dead_letters().await.unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].event_id, "evt_1");
    assert_eq!(dead[0].topic, "note.added");
    assert_eq!(dead[0].subscriber, "alpha");
    assert_eq!(dead[0].attempts, 5);
    assert_eq!(dead[0].error, "always fails");

    // Retry: goes through (the fake succeeds now) with a fresh count.
    assert!(rig.bus.retry_dead("evt_1", &plugin("alpha")).await.unwrap());
    assert!(rig.bus.dead_letters().await.unwrap().is_empty());
    rig.bus.process_due().await.unwrap();
    assert_eq!(
        rig.state("evt_1", "alpha").await.0,
        DeliveryState::Delivered
    );
    assert!(!rig.bus.retry_dead("evt_1", &plugin("alpha")).await.unwrap());

    // Discard: a second event that dies and is given up on.
    rig.fakes
        .results
        .lock()
        .unwrap()
        .push_back(Err(DeliveryError::permanent("invalid event")));
    rig.bus
        .publish(&event("evt_2", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    rig.bus.process_due().await.unwrap();
    // A permanent error is dead after one attempt.
    assert_eq!(
        rig.state("evt_2", "alpha").await,
        (DeliveryState::Dead, 1, Some("invalid event".into()))
    );
    assert!(
        rig.bus
            .discard_dead("evt_2", &plugin("alpha"))
            .await
            .unwrap()
    );
    assert!(rig.bus.dead_letters().await.unwrap().is_empty());
    assert_eq!(
        rig.state("evt_2", "alpha").await.0,
        DeliveryState::Discarded
    );
}

#[tokio::test]
async fn pending_deliveries_resume_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fa.db");
    let key = MasterKey::from_bytes([3; 32]);
    let first = Store::open(&path, &key).await.unwrap();
    let rig = Rig::over(
        first.clone(),
        UTC,
        "2027-01-10T12:00:00Z",
        Arc::new(Fakes::default()),
    );
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "personal")]);
    rig.bus
        .publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    rig.bus
        .publish(&event("evt_2", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    // Both fail once and wait for their retry.
    rig.fakes.results.lock().unwrap().extend([
        Err(DeliveryError::retry("down")),
        Err(DeliveryError::retry("down")),
    ]);
    rig.bus.process_due().await.unwrap();
    drop(rig);
    first.close().await;

    // A new process over the same file.
    let second = Store::open(&path, &key).await.unwrap();
    let rig = Rig::over(
        second,
        UTC,
        "2027-01-10T12:10:00Z",
        Arc::new(Fakes::default()),
    );
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "personal")]);
    rig.bus.process_due().await.unwrap();
    let mut got: Vec<_> = rig.delivered().into_iter().map(|d| d.1).collect();
    got.sort();
    assert_eq!(got.len(), 2);
    assert_eq!(
        rig.state("evt_1", "alpha").await.0,
        DeliveryState::Delivered
    );
    assert_eq!(
        rig.state("evt_2", "alpha").await.0,
        DeliveryState::Delivered
    );
}

#[tokio::test]
async fn the_filter_can_block_delivery() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![
        manifest("alpha", &["note.added"], None, "personal"),
        manifest("beta", &["note.added"], None, "personal"),
    ]);
    rig.fakes.refuse.lock().unwrap().push("alpha".into());
    rig.bus
        .publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    rig.bus.process_due().await.unwrap();
    let who: Vec<_> = rig.delivered().into_iter().map(|d| d.0).collect();
    assert_eq!(who, ["beta"]);
    let (state, _, why) = rig.state("evt_1", "alpha").await;
    assert_eq!(state, DeliveryState::Skipped);
    assert_eq!(why.as_deref(), Some("filter: no consent"));
}

#[tokio::test]
async fn a_plugin_that_stores_less_does_not_receive_stricter_events() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "public")]);
    rig.bus
        .publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    rig.bus
        .publish(&event("evt_2", "note.added", ALICE, DataClass::Public))
        .await
        .unwrap();
    rig.bus.process_due().await.unwrap();
    assert_eq!(rig.delivered().len(), 1);
    assert_eq!(rig.state("evt_1", "alpha").await.0, DeliveryState::Skipped);
    assert_eq!(
        rig.state("evt_2", "alpha").await.0,
        DeliveryState::Delivered
    );
}

#[tokio::test]
async fn a_plugin_that_went_away_or_stopped_subscribing_gets_nothing() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![
        manifest("alpha", &["note.added"], None, "personal"),
        manifest("beta", &["note.added"], None, "personal"),
    ]);
    rig.bus
        .publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    // alpha is gone; beta's new version dropped the subscription.
    rig.set_plugins(vec![manifest("beta", &[], None, "personal")]);
    rig.bus.process_due().await.unwrap();
    assert!(rig.delivered().is_empty());
    assert_eq!(rig.state("evt_1", "alpha").await.0, DeliveryState::Skipped);
    assert_eq!(rig.state("evt_1", "beta").await.0, DeliveryState::Skipped);
}

#[tokio::test]
async fn core_events_have_source_core_and_sensitive_is_refused() {
    let rig = Rig::new(UTC, "2027-01-10T12:00:00Z").await;
    rig.set_plugins(vec![manifest("alpha", &["member.added"], None, "personal")]);
    let id = rig
        .bus
        .publish_core(
            "member.added",
            Subject::parse(ALICE).unwrap(),
            DataClass::Personal,
            json!({}),
        )
        .await
        .unwrap();
    let stored = rig.store.bus().event(id.as_str()).await.unwrap().unwrap();
    assert_eq!(stored.source().as_str(), "core");
    rig.bus.process_due().await.unwrap();
    assert_eq!(rig.delivered().len(), 1);

    let refused = rig
        .bus
        .publish_core(
            "core.thing",
            Subject::parse(ALICE).unwrap(),
            DataClass::Sensitive,
            json!({}),
        )
        .await;
    assert!(matches!(refused, Err(BusError::Core(_))));
}

#[tokio::test]
async fn schedule_fires_at_the_local_time_across_a_clock_change() {
    let tz = chrono_tz::America::New_York;
    // Friday evening before the clocks go forward on Sunday 2027-03-14.
    let rig = Rig::new(tz, "2027-03-12T20:00:00-05:00").await;
    rig.set_plugins(vec![manifest(
        "alpha",
        &[],
        Some(("1d", "07:00")),
        "personal",
    )]);
    *rig.fakes.subjects.lock().unwrap() = vec![Subject::parse(ALICE).unwrap()];
    let report = rig.bus.tick().await.unwrap();
    assert_eq!(report, TickReport::default());
    let rows = rig.store.bus().schedules().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].next_fire_at, t("2027-03-13T12:00:00Z"));

    for (now, fires_at_utc) in [
        ("2027-03-13T11:59:59Z", None),
        ("2027-03-13T12:00:00Z", Some("2027-03-14T11:00:00Z")),
        ("2027-03-14T10:59:59Z", None),
        ("2027-03-14T11:00:00Z", Some("2027-03-15T11:00:00Z")),
    ] {
        rig.set_now(now);
        let report = rig.bus.tick().await.unwrap();
        match fires_at_utc {
            None => assert_eq!(report.fired, 0, "at {now}"),
            Some(next) => {
                assert_eq!(report.fired, 1, "at {now}");
                assert_eq!(report.processed, 1);
                let rows = rig.store.bus().schedules().await.unwrap();
                assert_eq!(rows[0].next_fire_at, t(next), "after {now}");
            }
        }
    }
    let calls = rig.delivered();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "alpha");
    assert_eq!(calls[0].1, "schedule.alpha.daily");
    // ctx.now is in the family time zone, and the owner is the subject.
    assert_eq!(calls[0].2, "m_alice|2027-03-13T07:00:00-05:00");
    assert_eq!(calls[1].2, "m_alice|2027-03-14T07:00:00-04:00");
}

#[tokio::test]
async fn a_schedule_missed_during_downtime_fires_once() {
    let rig = Rig::new(UTC, "2027-01-10T00:00:00Z").await;
    rig.set_plugins(vec![manifest(
        "alpha",
        &[],
        Some(("1d", "07:00")),
        "personal",
    )]);
    *rig.fakes.subjects.lock().unwrap() = vec![Subject::parse(ALICE).unwrap()];
    rig.bus.tick().await.unwrap();

    // Down for four days.
    rig.set_now("2027-01-14T20:00:00Z");
    let report = rig.bus.tick().await.unwrap();
    assert_eq!((report.fired, report.processed), (1, 1));
    let rows = rig.store.bus().schedules().await.unwrap();
    assert_eq!(rows[0].next_fire_at, t("2027-01-15T07:00:00Z"));
    assert_eq!(rig.bus.tick().await.unwrap(), TickReport::default());

    // The event says it is late and for which slot.
    let payloads = rig.fakes.payloads.lock().unwrap().clone();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0]["late"], true);
    assert_eq!(payloads[0]["schedule"], "daily");
    assert_eq!(payloads[0]["scheduled_for"], "2027-01-10T07:00:00+00:00");
}

#[tokio::test]
async fn a_schedule_fires_for_every_subject_the_seam_names() {
    let rig = Rig::new(UTC, "2027-01-10T00:00:00Z").await;
    rig.set_plugins(vec![manifest(
        "alpha",
        &[],
        Some(("1d", "07:00")),
        "personal",
    )]);
    *rig.fakes.subjects.lock().unwrap() =
        vec![Subject::parse(ALICE).unwrap(), Subject::parse(BOB).unwrap()];
    rig.bus.tick().await.unwrap();
    rig.set_now("2027-01-10T07:00:00Z");
    let report = rig.bus.tick().await.unwrap();
    assert_eq!((report.fired, report.processed), (2, 2));
    let owners: Vec<_> = rig
        .delivered()
        .into_iter()
        .map(|d| d.2.split('|').next().unwrap().to_owned())
        .collect();
    assert!(owners.contains(&ALICE.to_owned()) && owners.contains(&BOB.to_owned()));

    // With nobody enabled the schedule still moves on and makes no events.
    rig.fakes.subjects.lock().unwrap().clear();
    rig.set_now("2027-01-11T07:00:00Z");
    let report = rig.bus.tick().await.unwrap();
    assert_eq!(report, TickReport::default());
    assert_eq!(
        rig.store.bus().schedules().await.unwrap()[0].next_fire_at,
        t("2027-01-12T07:00:00Z")
    );
}

#[tokio::test]
async fn schedules_follow_version_switches_and_removals() {
    let rig = Rig::new(UTC, "2027-01-10T00:00:00Z").await;
    rig.set_plugins(vec![manifest(
        "alpha",
        &[],
        Some(("1d", "07:00")),
        "personal",
    )]);
    rig.bus.reconcile_schedules().await.unwrap();
    let before = rig.store.bus().schedules().await.unwrap();
    assert_eq!(before[0].next_fire_at, t("2027-01-10T07:00:00Z"));

    // Same schedule in a new version: untouched, even a day later.
    rig.set_now("2027-01-10T01:00:00Z");
    rig.bus.reconcile_schedules().await.unwrap();
    assert_eq!(rig.store.bus().schedules().await.unwrap(), before);

    // The new version moves it to 09:00: restarted.
    rig.set_plugins(vec![manifest(
        "alpha",
        &[],
        Some(("1d", "09:00")),
        "personal",
    )]);
    rig.bus.reconcile_schedules().await.unwrap();
    let after = rig.store.bus().schedules().await.unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].at.as_deref(), Some("09:00"));
    assert_eq!(after[0].next_fire_at, t("2027-01-10T09:00:00Z"));

    // A version without the schedule (or a plugin that is gone) removes it.
    rig.set_plugins(vec![manifest("alpha", &[], None, "personal")]);
    rig.bus.reconcile_schedules().await.unwrap();
    assert!(rig.store.bus().schedules().await.unwrap().is_empty());
}

#[tokio::test]
async fn old_finished_events_are_pruned_and_unfinished_ones_kept() {
    let rig = Rig::new(UTC, "2027-01-01T00:00:00Z").await;
    rig.set_plugins(vec![manifest("alpha", &["note.added"], None, "personal")]);
    rig.bus
        .publish(&event("evt_done", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    rig.bus.process_due().await.unwrap();
    rig.fakes
        .results
        .lock()
        .unwrap()
        .push_back(Err(DeliveryError::retry("down")));
    rig.bus
        .publish(&event(
            "evt_stuck",
            "note.added",
            ALICE,
            DataClass::Personal,
        ))
        .await
        .unwrap();
    rig.bus.process_due().await.unwrap();

    rig.set_now("2027-03-15T00:00:00Z");
    assert_eq!(rig.bus.sweep().await.unwrap(), 0, "74 days is too soon");
    rig.set_now("2027-04-15T00:00:00Z");
    assert_eq!(rig.bus.sweep().await.unwrap(), 1);
    assert!(rig.store.bus().event("evt_done").await.unwrap().is_none());
    assert!(rig.store.bus().event("evt_stuck").await.unwrap().is_some());
}

#[tokio::test]
async fn the_worker_delivers_what_is_published() {
    // Real clock and real waiting, but only for a moment.
    let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
        .await
        .unwrap();
    let fakes = Arc::new(Fakes::default());
    let wiring = Wiring {
        directory: fakes.clone(),
        deliver: fakes.clone(),
        filter: fakes.clone(),
        subjects: fakes.clone(),
    };
    let clock: Clock = Arc::new(|| chrono::Utc::now().fixed_offset());
    let bus = Bus::new(store, Config::new(UTC), clock, wiring);
    *fakes.manifests.lock().unwrap() = vec![manifest("alpha", &["note.added"], None, "personal")];
    let worker = bus.spawn();
    bus.publish(&event("evt_1", "note.added", ALICE, DataClass::Personal))
        .await
        .unwrap();
    for _ in 0..100 {
        if !fakes.delivered.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    worker.abort();
    assert_eq!(fakes.delivered.lock().unwrap().len(), 1);
}

mod tasks_tests;
