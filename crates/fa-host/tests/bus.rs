//! The bus over the real host: a plugin publishes through `bus.publish`, the
//! bus delivers to a subscribing plugin's real `handle_event`, and a schedule
//! fires into it. The plugin is `tests/fixture`; the consent filter and the
//! subject list are simple fakes (the real ones live in `fa-server`).

use std::sync::{Arc, Mutex, OnceLock};

use chrono::DateTime;
use fa_bus::{
    Admission, BoxFuture, Bus, Clock, Config, Deliver, DeliveryError, DeliveryFilter,
    DeliveryState, PluginDirectory, ScheduleSubjects, Wiring,
};
use fa_contract::Manifest;
use fa_core::{Event, MemberId, Mode, PluginId, Role, Subject, Timestamp};
use fa_host::{CallContext, Limits, LoadedPlugin, Observer, Runtime, Viewer};
use fa_store::{MasterKey, RecordScope, Store, Visibility};
use serde_json::json;

mod common;
use common::{fixture_dir, fixture_wasm};

/// Takes published events into the bus, as the server's observer does.
struct ToBus(Arc<OnceLock<Bus>>);

impl Observer for ToBus {
    fn publish<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let bus = self.0.get().ok_or("no bus")?;
            bus.publish(event)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }
}

/// Directory, delivery, filter and subjects over one loaded plugin.
struct Host {
    runtime: Runtime,
    plugin: LoadedPlugin,
    refuse: Mutex<bool>,
}

impl PluginDirectory for Host {
    fn live(&self) -> BoxFuture<'_, Vec<Manifest>> {
        Box::pin(async { vec![self.plugin.manifest().clone()] })
    }
}

impl Deliver for Host {
    fn deliver<'a>(
        &'a self,
        _plugin: &'a PluginId,
        event: &'a Event,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), DeliveryError>> {
        Box::pin(async move {
            let ctx = CallContext::system(event.owner().clone(), now, "UTC");
            self.runtime
                .handle_event(&self.plugin, &ctx, event)
                .await
                .map_err(|e| DeliveryError::retry(e.to_string()))
        })
    }
}

impl DeliveryFilter for Host {
    fn admit<'a>(&'a self, _s: &'a Manifest, _e: &'a Event) -> BoxFuture<'a, Admission> {
        Box::pin(async move {
            if *self.refuse.lock().unwrap() {
                Admission::Refuse("test".into())
            } else {
                Admission::Allow
            }
        })
    }
}

impl ScheduleSubjects for Host {
    fn subjects<'a>(&'a self, _p: &'a Manifest) -> BoxFuture<'a, Vec<Subject>> {
        Box::pin(async { vec![Subject::parse("m_alice").unwrap()] })
    }
}

fn t(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_events_and_schedules_reach_a_real_plugin() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_wasm(), dir.path().join("plugin.wasm")).unwrap();
    std::fs::copy(
        fixture_dir().join("manifest.toml"),
        dir.path().join("manifest.toml"),
    )
    .unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
        .await
        .unwrap();
    let slot = Arc::new(OnceLock::new());
    let runtime = Runtime::new(
        store.clone(),
        Arc::new(ToBus(slot.clone())),
        Limits::default(),
    )
    .unwrap();
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    let host = Arc::new(Host {
        runtime: runtime.clone(),
        plugin: plugin.clone(),
        refuse: Mutex::new(false),
    });

    let now = Arc::new(Mutex::new(t("2027-01-02T09:00:00Z")));
    let clock: Clock = {
        let now = now.clone();
        Arc::new(move || *now.lock().unwrap())
    };
    let bus = Bus::new(
        store.clone(),
        Config::new(chrono_tz::UTC),
        clock,
        Wiring {
            directory: host.clone(),
            deliver: host.clone(),
            filter: host.clone(),
            subjects: host.clone(),
        },
    );
    slot.set(bus.clone()).unwrap();

    let alice = Subject::parse("m_alice").unwrap();
    let ctx = CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse("m_alice").unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        subject: alice.clone(),
        visibility: Visibility::Owner,
        now: t("2027-01-02T09:00:00Z"),
        timezone: "UTC".into(),
    };
    let scope = RecordScope::owner(PluginId::parse("fixture").unwrap(), alice);
    let last = || async {
        store
            .records()
            .get(&scope, "events", "last")
            .await
            .unwrap()
            .map(|r| r.body)
    };

    // The plugin publishes `note.added`; it is stored but not yet handled.
    let out = runtime
        .action(&plugin, &ctx, "publish", &json!({"note": "n1"}))
        .await
        .unwrap();
    let id = out["message"].as_str().unwrap().to_owned();
    assert!(id.starts_with("evt_"));
    assert!(store.bus().event(&id).await.unwrap().is_some());
    assert_eq!(last().await, None);

    // The bus hands it to the plugin's own `handle_event` (it subscribes to
    // its own topic), as the system, for the event's owner.
    let report = bus.tick().await.unwrap();
    assert_eq!(report.processed, 1);
    assert_eq!(last().await, Some(json!({"topic": "note.added"})));
    let fixture = PluginId::parse("fixture").unwrap();
    assert_eq!(
        store
            .bus()
            .delivery_state(&id, &fixture)
            .await
            .unwrap()
            .unwrap()
            .0,
        DeliveryState::Delivered
    );

    // The 15-minute schedule starts at the first tick and fires 15 minutes later.
    assert_eq!(store.bus().schedules().await.unwrap().len(), 1);
    *now.lock().unwrap() = t("2027-01-02T09:15:00Z");
    let report = bus.tick().await.unwrap();
    assert_eq!((report.fired, report.processed), (1, 1));
    assert_eq!(
        last().await,
        Some(json!({"topic": "schedule.fixture.tick"}))
    );

    // A refused delivery never reaches the plugin.
    *host.refuse.lock().unwrap() = true;
    let out = runtime
        .action(&plugin, &ctx, "publish", &json!({"note": "n1"}))
        .await
        .unwrap();
    let blocked = out["message"].as_str().unwrap().to_owned();
    bus.tick().await.unwrap();
    assert_eq!(
        last().await,
        Some(json!({"topic": "schedule.fixture.tick"}))
    );
    assert_eq!(
        store
            .bus()
            .delivery_state(&blocked, &fixture)
            .await
            .unwrap()
            .unwrap()
            .0,
        DeliveryState::Skipped
    );
}
