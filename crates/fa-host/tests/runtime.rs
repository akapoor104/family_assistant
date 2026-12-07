//! The runtime against a real component: `tests/fixture`, built here for
//! `wasm32-wasip2` (the first run compiles it, later runs reuse the build).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::DateTime;
use fa_contract::Version;
use fa_core::{DataClass, Event, MemberId, Mode, PluginId, Role, Subject, Timestamp};
use fa_host::{
    CallContext, CallError, Limits, LoadError, LoadedPlugin, Observer, PluginErrorKind, Runtime,
    Viewer,
};
use fa_store::{MasterKey, RecordScope, Store, Visibility};
use serde_json::{Value, json};

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture")
}

/// Builds the fixture once per test binary and returns the `.wasm` path.
fn fixture_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fa-host-fixture");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = Command::new(cargo)
            .args([
                "build",
                "--release",
                "--locked",
                "--target",
                "wasm32-wasip2",
            ])
            .arg("--manifest-path")
            .arg(fixture_dir().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .status()
            .expect("run cargo");
        assert!(status.success(), "building the fixture plugin failed");
        target.join("wasm32-wasip2/release/fa_host_fixture.wasm")
    })
}

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Event>>,
    changes: Mutex<Vec<(PluginId, Subject)>>,
}

impl Observer for Recorder {
    fn record_changed(&self, plugin: &PluginId, subject: &Subject) {
        self.changes
            .lock()
            .unwrap()
            .push((plugin.clone(), subject.clone()));
    }
    fn published(&self, event: &Event) {
        self.events.lock().unwrap().push(event.clone());
    }
}

struct Fixture {
    runtime: Runtime,
    plugin: LoadedPlugin,
    recorder: Arc<Recorder>,
    _dir: tempfile::TempDir,
}

const NOW: &str = "2027-01-02T09:30:00-08:00";

fn now() -> Timestamp {
    DateTime::parse_from_rfc3339(NOW).unwrap()
}

async fn fixture_with(limits: Limits) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_wasm(), dir.path().join("plugin.wasm")).unwrap();
    std::fs::copy(
        fixture_dir().join("manifest.toml"),
        dir.path().join("manifest.toml"),
    )
    .unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
        .await
        .unwrap();
    let recorder = Arc::new(Recorder::default());
    let runtime = Runtime::new(store, recorder.clone(), limits).unwrap();
    let plugin = runtime.load_dir(dir.path()).await.unwrap();
    Fixture {
        runtime,
        plugin,
        recorder,
        _dir: dir,
    }
}

async fn fixture() -> Fixture {
    fixture_with(Limits {
        call_timeout: Duration::from_millis(500),
        ..Limits::default()
    })
    .await
}

fn member_ctx(id: &str) -> CallContext {
    CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse(id).unwrap(),
            role: Role::Adult,
            mode: Mode::Standard,
        },
        subject: Subject::parse(id).unwrap(),
        visibility: Visibility::Owner,
        now: now(),
        timezone: "America/Los_Angeles".into(),
    }
}

impl Fixture {
    async fn action(
        &self,
        ctx: &CallContext,
        name: &str,
        payload: Value,
    ) -> Result<Value, CallError> {
        self.runtime.action(&self.plugin, ctx, name, &payload).await
    }
    async fn render(&self, ctx: &CallContext, view: &str) -> Result<Value, CallError> {
        self.runtime
            .render(&self.plugin, ctx, view, &json!({}))
            .await
    }
}

fn plugin_error(r: Result<Value, CallError>) -> PluginErrorKind {
    match r {
        Err(CallError::Plugin { kind, .. }) => kind,
        other => panic!("expected a plugin error, got {other:?}"),
    }
}

#[tokio::test]
async fn loads_and_keeps_manifest_and_hash() {
    let f = fixture().await;
    assert_eq!(f.plugin.manifest().id.as_str(), "fixture");
    assert_eq!(f.plugin.hash().len(), 64);
    assert_eq!(f.plugin.timeout(), Duration::from_millis(500));
}

#[tokio::test]
async fn records_round_trip_through_the_store_service() {
    let f = fixture().await;
    let ctx = member_ctx("m_parent1");
    let page = f.render(&ctx, "home").await.unwrap();
    assert_eq!(page["title"], "m_parent1 notes=0");

    let saved = f
        .action(&ctx, "add", json!({ "text": "milk" }))
        .await
        .unwrap();
    assert_eq!(saved, json!({ "ok": true, "message": "saved" }));
    assert_eq!(
        f.render(&ctx, "home").await.unwrap()["title"],
        "m_parent1 notes=1"
    );
    assert_eq!(
        f.action(&ctx, "get", json!({})).await.unwrap()["message"],
        "found=true"
    );

    let scope = RecordScope::owner(PluginId::parse("fixture").unwrap(), ctx.subject.clone());
    let record = f
        .runtime
        .store()
        .records()
        .get(&scope, "notes", "n1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.body, json!({ "text": "milk" }));
    assert_eq!(record.data_class, DataClass::Personal);
    assert_eq!(record.updated_at, now());
    assert_eq!(f.recorder.changes.lock().unwrap().len(), 1);

    assert_eq!(
        f.action(&ctx, "delete", json!({})).await.unwrap()["message"],
        "deleted=true"
    );
    assert_eq!(
        f.render(&ctx, "home").await.unwrap()["title"],
        "m_parent1 notes=0"
    );
}

#[tokio::test]
async fn subjects_do_not_see_each_others_records() {
    let f = fixture().await;
    let a = member_ctx("m_parent1");
    let b = member_ctx("m_parent2");
    f.action(&a, "add", json!({})).await.unwrap();
    assert_eq!(
        f.render(&b, "home").await.unwrap()["title"],
        "m_parent2 notes=0"
    );
    assert_eq!(
        f.action(&b, "get", json!({})).await.unwrap()["message"],
        "found=false"
    );
}

#[tokio::test]
async fn private_records_follow_the_call_visibility() {
    let f = fixture().await;
    let owner = member_ctx("m_kid1");
    f.action(&owner, "add_private", json!({})).await.unwrap();
    assert_eq!(
        f.render(&owner, "home").await.unwrap()["title"],
        "m_kid1 notes=1"
    );
    let other = CallContext {
        visibility: Visibility::OthersView,
        ..owner.clone()
    };
    assert_eq!(
        f.render(&other, "home").await.unwrap()["title"],
        "m_kid1 notes=0"
    );
}

#[tokio::test]
async fn the_sandbox_has_no_files_environment_network_or_real_clock() {
    let f = fixture().await;
    let title = f.render(&member_ctx("m_parent1"), "probe").await.unwrap()["title"]
        .as_str()
        .unwrap()
        .to_owned();
    let secs = now().timestamp();
    assert!(
        title.starts_with(&format!("clock={secs} fs=false env=0 net=false")),
        "{title}"
    );
    assert!(
        title.ends_with(&format!("now={}", now().to_rfc3339())),
        "{title}"
    );
}

#[tokio::test]
async fn runaway_code_is_stopped_by_the_time_limit() {
    let f = fixture().await;
    let started = Instant::now();
    let result = f.render(&member_ctx("m_parent1"), "spin").await;
    assert!(matches!(result, Err(CallError::Timeout)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    // The runtime still works afterwards.
    assert!(f.render(&member_ctx("m_parent1"), "home").await.is_ok());
}

#[tokio::test]
async fn memory_is_capped() {
    let f = fixture_with(Limits {
        memory_bytes: 16 * 1024 * 1024,
        ..Limits::default()
    })
    .await;
    let result = f.render(&member_ctx("m_parent1"), "hog").await;
    assert!(matches!(result, Err(CallError::Trap(_))), "{result:?}");
}

#[tokio::test]
async fn results_are_validated() {
    let f = fixture().await;
    let ctx = member_ctx("m_parent1");
    assert!(matches!(
        f.render(&ctx, "bad").await,
        Err(CallError::BadOutput(_))
    ));
    assert!(matches!(
        f.action(&ctx, "garbage", json!({})).await,
        Err(CallError::BadOutput(_))
    ));
    assert!(matches!(
        f.render(&ctx, "nope").await,
        Err(CallError::Undeclared(_))
    ));

    let kid = CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse("m_kid1").unwrap(),
            role: Role::Child,
            mode: Mode::Kid,
        },
        ..member_ctx("m_kid1")
    };
    assert!(matches!(
        f.render(&kid, "grown_ups").await,
        Err(CallError::Undeclared(_))
    ));
    assert!(f.render(&member_ctx("m_kid1"), "grown_ups").await.is_ok());

    let summary = f.runtime.summary(&f.plugin, &ctx).await.unwrap();
    assert_eq!(summary["status"], "ok");
    let report = f.runtime.report(&f.plugin, &ctx, "2026-Q4").await.unwrap();
    assert_eq!(report["period"], "2026-Q4");
    let intake = f.runtime.intake(&f.plugin, &ctx, "hello").await.unwrap();
    assert_eq!(intake, json!({ "claim": false }));
}

#[tokio::test]
async fn plugin_errors_and_panics_are_reported() {
    let f = fixture().await;
    let ctx = member_ctx("m_parent1");
    assert_eq!(
        plugin_error(f.action(&ctx, "fail", json!({})).await),
        PluginErrorKind::Invalid
    );
    assert!(matches!(
        f.action(&ctx, "panic", json!({})).await,
        Err(CallError::Trap(_))
    ));
}

#[tokio::test]
async fn permissions_are_enforced() {
    let f = fixture().await;
    let ctx = member_ctx("m_parent1");
    // data_class_max is personal.
    assert_eq!(
        plugin_error(f.action(&ctx, "put_sensitive", json!({})).await),
        PluginErrorKind::Denied
    );
    // tasks is granted but not built yet; decide is not granted.
    assert_eq!(
        f.action(&ctx, "services", json!({})).await.unwrap()["message"],
        "tasks=unavailable decide=denied"
    );
}

#[tokio::test]
async fn events_are_checked_and_handed_to_the_observer() {
    let f = fixture().await;
    let ctx = member_ctx("m_parent1");
    let id = f.action(&ctx, "publish", json!({})).await.unwrap()["message"]
        .as_str()
        .unwrap()
        .to_owned();
    {
        let events = f.recorder.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.id().as_str(), id);
        assert_eq!(e.topic().as_str(), "note.added");
        assert_eq!(e.owner().as_str(), "m_parent1");
        assert_eq!(e.source().as_str(), "fixture");
        assert_eq!(e.data_class(), DataClass::Personal);
        assert_eq!(e.at(), now());
        assert_eq!(e.payload(), &json!({ "note": "n1" }));
    }
    assert_eq!(
        plugin_error(f.action(&ctx, "publish_undeclared", json!({})).await),
        PluginErrorKind::Denied
    );
    assert_eq!(
        plugin_error(f.action(&ctx, "publish_sensitive", json!({})).await),
        PluginErrorKind::Invalid
    );
    assert_eq!(f.recorder.events.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn events_are_delivered_to_handle_event() {
    let f = fixture().await;
    let subject = Subject::parse("m_parent1").unwrap();
    let ctx = CallContext::system(subject.clone(), now(), "UTC");
    let event: Event = serde_json::from_value(json!({
        "id": "evt_01", "topic": "schedule.fixture.daily", "owner": "m_parent1",
        "source": "core", "data_class": "personal", "at": NOW, "payload": {}
    }))
    .unwrap();
    f.runtime
        .handle_event(&f.plugin, &ctx, &event)
        .await
        .unwrap();
    let scope = RecordScope::owner(PluginId::parse("fixture").unwrap(), subject);
    let last = f
        .runtime
        .store()
        .records()
        .get(&scope, "events", "last")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(last.body, json!({ "topic": "schedule.fixture.daily" }));
}

#[tokio::test]
async fn migrate_runs_per_subject_and_can_fail() {
    let f = fixture().await;
    let ctx = member_ctx("m_parent1");
    f.action(&ctx, "add", json!({ "v": 1 })).await.unwrap();
    let system = CallContext::system(ctx.subject.clone(), now(), "UTC");
    f.runtime
        .migrate(&f.plugin, &system, &Version::parse("0.0.9").unwrap())
        .await
        .unwrap();
    let scope = RecordScope::owner(PluginId::parse("fixture").unwrap(), ctx.subject.clone());
    let record = f
        .runtime
        .store()
        .records()
        .get(&scope, "notes", "n1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (record.schema, record.body),
        (2, json!({ "migrated": true }))
    );
    let failed = f
        .runtime
        .migrate(&f.plugin, &system, &Version::parse("9.9.9").unwrap())
        .await;
    assert!(matches!(
        failed,
        Err(CallError::Plugin {
            kind: PluginErrorKind::Failed,
            ..
        })
    ));
}

#[tokio::test]
async fn heavy_logging_is_capped_without_failing() {
    let f = fixture().await;
    assert!(
        f.action(&member_ctx("m_parent1"), "log", json!({}))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn concurrent_calls_each_get_their_own_instance() {
    let f = Arc::new(fixture().await);
    let mut handles = Vec::new();
    for i in 0..16 {
        let f = Arc::clone(&f);
        handles.push(tokio::spawn(async move {
            let ctx = member_ctx(&format!("m_member{i}"));
            f.action(&ctx, "add", json!({ "i": i })).await.unwrap();
            f.render(&ctx, "home").await.unwrap()["title"].clone()
        }));
    }
    for (i, h) in handles.into_iter().enumerate() {
        assert_eq!(h.await.unwrap(), format!("m_member{i} notes=1"));
    }
}

#[tokio::test]
async fn refuses_bad_plugins_at_load() {
    let store = Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
        .await
        .unwrap();
    let runtime = Runtime::new(store, Arc::new(fa_host::NoObserver), Limits::default()).unwrap();
    let manifest = std::fs::read_to_string(fixture_dir().join("manifest.toml")).unwrap();
    let wasm = std::fs::read(fixture_wasm()).unwrap();

    assert!(matches!(
        runtime.load(&manifest, b"\0asm junk", None),
        Err(LoadError::Component(_))
    ));
    assert!(matches!(
        runtime.load(
            &manifest.replace("contract    = \"0.1\"", "contract    = \"7.0\""),
            &wasm,
            None
        ),
        Err(LoadError::Manifest(_))
    ));
    // A core module, not a component.
    assert!(matches!(
        runtime.load(&manifest, &[0, 0x61, 0x73, 0x6d, 1, 0, 0, 0], None),
        Err(LoadError::Component(_))
    ));
    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(
        runtime.load_dir(empty.path()).await,
        Err(LoadError::Read("manifest.toml", _))
    ));
}
