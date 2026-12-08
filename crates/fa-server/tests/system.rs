//! Failure handling end to end (WP-2.8): suspension after repeated failures,
//! what a suspended plugin does and does not do, dead letters, the System
//! routes and the live stream. The misbehaving plugin is fa-host's test
//! fixture; the second plugin is the template, to show others keep working.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fa_core::{Event, EventId, MemberId, Mode, PluginId, Role, Subject, Topic};
use fa_server::health::{AdminAlerts, SuspensionAlert};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{DeliveryState, MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn build(manifest: PathBuf, target: &str, artifact: &str) -> PathBuf {
    let target = manifest_dir().join("../../target").join(target);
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
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building {} failed", manifest.display());
    target.join("wasm32-wasip2/release").join(artifact)
}

fn template_dir() -> PathBuf {
    manifest_dir().join("../../plugins/_template")
}

fn fixture_dir() -> PathBuf {
    manifest_dir().join("../fa-host/tests/fixture")
}

fn template_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            template_dir().join("Cargo.toml"),
            "fa-server-template",
            "fa_plugin_template.wasm",
        )
    })
}

fn fixture_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            fixture_dir().join("Cargo.toml"),
            "fa-server-fixture",
            "fa_host_fixture.wasm",
        )
    })
}

fn install(data: &Path, id: &str, dir: &Path, wasm: &Path) {
    let target = data.join("plugins").join(id).join("0.1.0");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::copy(dir.join("manifest.toml"), target.join("manifest.toml")).unwrap();
    std::fs::copy(wasm, target.join("plugin.wasm")).unwrap();
}

fn t(s: &str) -> chrono::DateTime<chrono::FixedOffset> {
    chrono::DateTime::parse_from_rfc3339(s).unwrap()
}

const START: &str = "2027-01-04T09:00:00Z";

/// Records the alerts it is given.
#[derive(Default)]
struct Alerts(Mutex<Vec<SuspensionAlert>>);

impl AdminAlerts for Alerts {
    fn plugin_suspended<'a>(&'a self, alert: &'a SuspensionAlert) -> fa_bus::BoxFuture<'a, ()> {
        Box::pin(async move { self.0.lock().unwrap().push(alert.clone()) })
    }
}

struct Env {
    base: String,
    store: Store,
    plugins: Plugins,
    bus: fa_bus::Bus,
    now: Arc<Mutex<chrono::DateTime<chrono::FixedOffset>>>,
    alerts: Arc<Alerts>,
    data: tempfile::TempDir,
    http: reqwest::Client,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

impl Env {
    fn advance(&self, minutes: f64) {
        let mut now = self.now.lock().unwrap();
        *now += chrono::Duration::milliseconds((minutes * 60_000.0) as i64);
    }

    async fn sign_in(&self, id: &str) -> Who {
        self.session(id, true).await
    }

    /// A session with no Google sign-in, as PIN login makes (DECISIONS 116).
    async fn sign_in_by_pin(&self, id: &str) -> Who {
        self.session(id, false).await
    }

    async fn session(&self, id: &str, google: bool) -> Who {
        let now = *self.now.lock().unwrap();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: MemberId::parse(id).unwrap(),
                    expires_at: now + chrono::Duration::days(30),
                    google_auth_at: google.then_some(now),
                },
                now,
            )
            .await
            .unwrap();
        let cookie = format!("fa_session={}", token.as_str());
        let me: Value = self
            .http
            .get(format!("{}/api/me", self.base))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        Who {
            cookie,
            csrf: me["csrf_token"].as_str().unwrap().to_owned(),
        }
    }

    async fn get(&self, who: &Who, path: &str) -> (StatusCode, Value) {
        let resp = self
            .http
            .get(format!("{}{path}", self.base))
            .header("cookie", &who.cookie)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
        let resp = self
            .http
            .post(format!("{}{path}", self.base))
            .header("cookie", &who.cookie)
            .header("origin", &self.base)
            .header("x-csrf-token", &who.csrf)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    /// A call that always fails in a way that counts: the fixture's `bad`
    /// view returns a screen that breaks the schema.
    async fn fail_once(&self, who: &Who) -> StatusCode {
        self.get(who, "/api/plugins/fixture/view/bad").await.0
    }

    async fn is_suspended(&self, admin: &Who, plugin: &str) -> bool {
        let (_, system) = self.get(admin, "/api/admin/system").await;
        system["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == plugin && p["state"] == "suspended")
    }

    async fn delivery(&self, event: &str) -> (DeliveryState, u32) {
        let (state, attempts, _) = self
            .store
            .bus()
            .delivery_state(event, &PluginId::parse("fixture").unwrap())
            .await
            .unwrap()
            .unwrap();
        (state, attempts)
    }
}

async fn env() -> Env {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    install(data.path(), "fixture", &fixture_dir(), fixture_wasm());
    install(data.path(), "template", &template_dir(), template_wasm());

    let store = Store::open_in_memory(&MasterKey::from_bytes([6; 32]))
        .await
        .unwrap();
    let start = t(START);
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_adult", Role::Adult),
        ("m_adult2", Role::Adult),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                start,
            )
            .await
            .unwrap();
    }
    let now = Arc::new(Mutex::new(start));
    let clock: Clock = {
        let now = now.clone();
        Arc::new(move || *now.lock().unwrap())
    };
    let plugins = Plugins::open_with_clock(store.clone(), data.path(), "UTC", clock.clone())
        .await
        .unwrap();
    let alerts = Arc::new(Alerts::default());
    plugins.set_admin_alerts(alerts.clone());
    plugins.scan(&clock).await;
    let bus = fa_server::bus::build(
        store.clone(),
        plugins.registry().clone(),
        chrono_tz::Tz::UTC,
        clock.clone(),
    );
    plugins.attach_bus(bus.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.data_dir = data.path().to_owned();
    let state = AppState::new(store.clone(), config, clock.clone()).unwrap();
    state.set_plugins(plugins.clone());
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let env = Env {
        base,
        store,
        plugins,
        bus,
        now,
        alerts,
        data,
        http: reqwest::Client::new(),
        _web: web,
    };
    let admin = env.sign_in("m_admin").await;
    for plugin in ["fixture", "template"] {
        let (status, _) = env
            .post(
                &admin,
                &format!("/api/admin/plugins/{plugin}/versions/0.1.0/approve"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "approving {plugin}");
        // Plugins are off until made available and turned on (WP-2.2).
        let id = PluginId::parse(plugin).unwrap();
        let by = MemberId::parse("m_admin").unwrap();
        let now = t(START);
        let enablement = env.store.enablement();
        enablement.make_available(&id, &by, now).await.unwrap();
        for member in ["m_admin", "m_adult", "m_adult2"] {
            enablement
                .enable(&id, &Subject::parse(member).unwrap(), &by, now)
                .await
                .unwrap();
        }
    }
    env
}

#[tokio::test(flavor = "multi_thread")]
async fn five_failures_in_ten_minutes_suspend_the_plugin_and_only_that_one() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let ana = env.sign_in("m_adult").await;
    for i in 0..5 {
        assert!(
            !env.is_suspended(&admin, "fixture").await,
            "before failure {i}"
        );
        assert_eq!(env.fail_once(&ana).await, StatusCode::BAD_GATEWAY);
        env.advance(2.0);
    }
    assert!(env.is_suspended(&admin, "fixture").await);

    // Members get a clear state, not data; nothing runs.
    let (status, body) = env.get(&ana, "/api/plugins/fixture/view/home").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "plugin_suspended");
    let (status, _) = env
        .post(&ana, "/api/plugins/fixture/action/add", json!({}))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, list) = env.get(&ana, "/api/plugins").await;
    let listed = |id: &str| {
        list["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == id)
    };
    assert!(!listed("fixture"), "a suspended plugin is not listed");
    assert!(listed("template"));

    // The other plugin keeps working.
    let (status, _) = env.get(&ana, "/api/plugins/template/view/home").await;
    assert_eq!(status, StatusCode::OK);

    // The admins were told, once.
    assert_eq!(env.alerts.0.lock().unwrap().len(), 1);
    assert_eq!(env.alerts.0.lock().unwrap()[0].plugin, "fixture");
    let (n,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM events WHERE topic = 'core.plugin.suspended'")
            .fetch_one(env.store.pool())
            .await
            .unwrap();
    assert_eq!(n, 1, "one core event, for the one admin");

    // Non-admins are told nothing about it beyond the paused state.
    assert_eq!(
        env.get(&ana, "/api/admin/system").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn five_failures_in_eleven_minutes_do_not() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let ana = env.sign_in("m_adult").await;
    for _ in 0..5 {
        env.fail_once(&ana).await;
        env.advance(2.75);
    }
    // The first failure was 11 minutes before the fifth.
    assert!(!env.is_suspended(&admin, "fixture").await);
    let (status, _) = env.get(&ana, "/api/plugins/fixture/view/home").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_input_and_refusals_do_not_count() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let ana = env.sign_in("m_adult").await;
    for _ in 0..8 {
        // The fixture's `fail` action answers `invalid`.
        let (status, _) = env
            .post(&ana, "/api/plugins/fixture/action/fail", json!({}))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert!(!env.is_suspended(&admin, "fixture").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn suspended_plugin_receives_nothing_and_resuming_releases_it() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let ana = env.sign_in("m_adult").await;

    // An event is queued for the fixture, then it is suspended.
    let (_, published) = env
        .post(&ana, "/api/plugins/fixture/action/publish", json!({}))
        .await;
    let event = published["result"]["message"].as_str().unwrap().to_owned();
    for _ in 0..5 {
        env.fail_once(&ana).await;
    }
    assert!(env.is_suspended(&admin, "fixture").await);

    // The bus holds it: no attempt is made and it is not dead-lettered.
    env.advance(1.5);
    env.bus.tick().await.unwrap();
    assert_eq!(env.delivery(&event).await, (DeliveryState::Pending, 0));
    // Nothing is written by the plugin either.
    let (n,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM events WHERE topic = 'schedule.fixture.tick'")
            .fetch_one(env.store.pool())
            .await
            .unwrap();
    env.advance(20.0);
    env.bus.tick().await.unwrap();
    let (after,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM events WHERE topic = 'schedule.fixture.tick'")
            .fetch_one(env.store.pool())
            .await
            .unwrap();
    assert_eq!(n, after, "no schedule fired while suspended");
    assert_eq!(env.delivery(&event).await, (DeliveryState::Pending, 0));
    assert!(env.bus.dead_letters().await.unwrap().is_empty());

    // Resuming (admin only) lets the held event through and schedules fire again.
    assert_eq!(
        env.post(&ana, "/api/admin/plugins/fixture/resume", json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert!(env.is_suspended(&admin, "fixture").await);
    let (status, _) = env
        .post(&admin, "/api/admin/plugins/fixture/resume", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!env.is_suspended(&admin, "fixture").await);
    assert_eq!(
        env.get(&ana, "/api/plugins/fixture/view/home").await.0,
        StatusCode::OK
    );
    env.advance(1.5);
    env.bus.tick().await.unwrap();
    assert_eq!(env.delivery(&event).await.0, DeliveryState::Delivered);
    env.advance(20.0);
    env.bus.tick().await.unwrap();
    let (fired,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM events WHERE topic = 'schedule.fixture.tick'")
            .fetch_one(env.store.pool())
            .await
            .unwrap();
    assert!(fired > n, "schedules fire again after the resume");
    // Resuming cleared the failure window: it takes five new failures.
    assert_eq!(
        env.post(&admin, "/api/admin/plugins/fixture/resume", json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND,
        "not suspended any more"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn suspension_survives_a_restart() {
    let env = env().await;
    let ana = env.sign_in("m_adult").await;
    for _ in 0..5 {
        env.fail_once(&ana).await;
    }
    let again = Plugins::open_with_clock(
        env.store.clone(),
        env.data.path(),
        "UTC",
        Arc::new(|| t(START)),
    )
    .await
    .unwrap();
    let id = PluginId::parse("fixture").unwrap();
    assert!(again.health().is_suspended(&id));
    assert!(again.registry().runtime().is_suspended(&id));
    assert!(
        !again
            .health()
            .is_suspended(&PluginId::parse("template").unwrap())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rolling_back_or_switching_version_lifts_the_suspension() {
    let env = env().await;
    let ana = env.sign_in("m_adult").await;
    for _ in 0..5 {
        env.fail_once(&ana).await;
    }
    let id = PluginId::parse("fixture").unwrap();
    assert!(env.plugins.health().is_suspended(&id));
    env.plugins.switched("fixture", "0.2.0").await;
    assert!(!env.plugins.health().is_suspended(&id));
}

fn dead_event(id: &str, owner: &str) -> Event {
    Event::new(
        EventId::parse(id).unwrap(),
        Topic::parse("note.added").unwrap(),
        Subject::parse(owner).unwrap(),
        PluginId::parse("fixture").unwrap(),
        fa_core::DataClass::Personal,
        t(START),
        json!({ "secret": "never shown" }),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_letters_are_listed_without_payload_and_can_be_retried_or_discarded() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let ana = env.sign_in("m_adult").await;
    let fixture = PluginId::parse("fixture").unwrap();
    let now = t(START);
    for id in ["evt_dead1", "evt_dead2"] {
        let event = dead_event(id, "m_adult");
        env.store
            .bus()
            .enqueue(&event, std::slice::from_ref(&fixture), now)
            .await
            .unwrap();
        env.store
            .bus()
            .record_failure(id, &fixture, 5, "boom\nwith newline", None, now)
            .await
            .unwrap();
    }

    let (status, list) = env.get(&admin, "/api/admin/dead-letters").await;
    assert_eq!(status, StatusCode::OK);
    let rows = list["dead_letters"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let row = &rows[0];
    assert_eq!(row["topic"], "note.added");
    assert_eq!(row["plugin"], "fixture");
    assert_eq!(row["owner_kind"], "member");
    assert_eq!(row["attempts"], 5);
    assert!(!list.to_string().contains("never shown"), "no payload");
    assert!(!list.to_string().contains("m_adult"), "no owner id");

    // Non-admins: 404 on every route.
    assert_eq!(
        env.get(&ana, "/api/admin/dead-letters").await.0,
        StatusCode::NOT_FOUND
    );
    for verb in ["retry", "discard"] {
        let path = format!("/api/admin/dead-letters/evt_dead1/fixture/{verb}");
        assert_eq!(
            env.post(&ana, &path, json!({})).await.0,
            StatusCode::NOT_FOUND
        );
    }

    // Retry re-delivers.
    let (status, _) = env
        .post(
            &admin,
            "/api/admin/dead-letters/evt_dead1/fixture/retry",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    env.bus.tick().await.unwrap();
    assert_eq!(env.delivery("evt_dead1").await.0, DeliveryState::Delivered);
    // Discard gives up.
    let (status, _) = env
        .post(
            &admin,
            "/api/admin/dead-letters/evt_dead2/fixture/discard",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(env.delivery("evt_dead2").await.0, DeliveryState::Discarded);
    let (_, list) = env.get(&admin, "/api/admin/dead-letters").await;
    assert!(list["dead_letters"].as_array().unwrap().is_empty());
    // Doing it twice finds nothing.
    let (status, _) = env
        .post(
            &admin,
            "/api/admin/dead-letters/evt_dead2/fixture/discard",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn system_summary_has_every_part_and_is_admin_only() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let ana = env.sign_in("m_adult").await;
    let (status, s) = env.get(&admin, "/api/admin/system").await;
    assert_eq!(status, StatusCode::OK);
    let fixture = s["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "fixture")
        .unwrap();
    assert_eq!(fixture["state"], "active");
    assert_eq!(fixture["failures_recent"], 0);
    assert_eq!(
        s["suspension_rule"],
        json!({ "failures": 5, "window_minutes": 10 })
    );
    assert_eq!(s["bus"]["dead_letters"], 0);
    assert_eq!(s["backup"]["state"], "unknown");
    assert_eq!(s["drive_backup"]["state"], "not_connected");
    assert!(s["disk"]["free_bytes"].as_u64().unwrap() > 0);
    assert_eq!(s["ai_spend"]["state"], "not_configured");
    assert_eq!(s["local_model"]["state"], "not_configured");
    assert_eq!(s["speech"]["state"], "not_configured");
    env.fail_once(&ana).await;
    let (_, s) = env.get(&admin, "/api/admin/system").await;
    let fixture = s["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "fixture")
        .unwrap();
    assert_eq!(fixture["failures_recent"], 1);
    assert_eq!(
        env.get(&ana, "/api/admin/system").await.0,
        StatusCode::NOT_FOUND
    );
}

/// Reads the stream until `needle` appears, or fails after a few seconds.
async fn read_until(resp: &mut reqwest::Response, seen: &mut String, needle: &str) {
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while !seen.contains(needle) {
            let Some(chunk) = resp.chunk().await.unwrap() else {
                break;
            };
            seen.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await;
    assert!(
        found.is_ok() && seen.contains(needle),
        "stream lacked {needle:?}: {seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn open_screens_hear_about_event_handling_and_suspension() {
    let env = env().await;
    let ana = env.sign_in("m_adult").await;
    let other = env.sign_in("m_adult2").await;
    let mut stream = env
        .http
        .get(format!("{}/api/stream", env.base))
        .header("cookie", &ana.cookie)
        .send()
        .await
        .unwrap();
    let mut other_stream = env
        .http
        .get(format!("{}/api/stream", env.base))
        .header("cookie", &other.cookie)
        .send()
        .await
        .unwrap();
    let mut seen = String::new();

    // A record written while handling an event (not by a browser action).
    env.post(&ana, "/api/plugins/fixture/action/publish", json!({}))
        .await;
    env.bus.tick().await.unwrap();
    read_until(&mut stream, &mut seen, "event: record").await;
    assert!(seen.contains(r#""plugin":"fixture""#));
    assert!(!seen.contains("last"), "no record content");

    // Suspension reaches everyone, with no more than the plugin and state.
    for _ in 0..5 {
        env.fail_once(&ana).await;
    }
    read_until(&mut stream, &mut seen, "event: plugin_state").await;
    assert!(seen.contains(r#""state":"suspended""#));
    let mut other_seen = String::new();
    read_until(&mut other_stream, &mut other_seen, "event: plugin_state").await;
    assert!(
        !other_seen.contains("event: record"),
        "another member's record changes are not announced"
    );
}

/// DECISIONS 116 and 190: an admin on a PIN session may look at the System
/// screen but not change anything; non-admins do not see the routes at all.
#[tokio::test(flavor = "multi_thread")]
async fn system_changes_need_a_google_session() {
    let env = env().await;
    let pin_admin = env.sign_in_by_pin("m_admin").await;
    let adult = env.sign_in("m_adult").await;
    assert_eq!(
        env.get(&pin_admin, "/api/admin/system").await.0,
        StatusCode::OK,
        "reading is allowed"
    );
    for path in [
        "/api/admin/dead-letters/evt_01JEXAMPLE/fixture/retry",
        "/api/admin/dead-letters/evt_01JEXAMPLE/fixture/discard",
        "/api/admin/plugins/fixture/resume",
    ] {
        let (status, body) = env.post(&pin_admin, path, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body["error"], "google_sign_in_required", "{path}");
        let (status, _) = env.post(&adult, path, json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path} for a non-admin");
    }
}

/// Integration of WP-2.8 with WP-2.6: a suspension reaches every admin's
/// inbox as one "action needed" item, and nobody else's.
#[tokio::test]
async fn suspension_alert_reaches_admins_inboxes_only() {
    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let start = t(START);
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_admin2", Role::Admin),
        ("m_adult", Role::Adult),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: None,
                },
                start,
            )
            .await
            .unwrap();
    }
    let clock: Clock = Arc::new(move || start);
    let notifier = fa_notify::Notifier::new(
        store.clone(),
        fa_notify::Config::new(chrono_tz::Tz::UTC, "https://family.example"),
        clock,
    );
    let alerts = fa_server::health::NotifyAlerts(notifier.clone());
    alerts
        .plugin_suspended(&SuspensionAlert {
            plugin: "fixture".into(),
            failures: 5,
            at: start,
        })
        .await;
    for (id, expected) in [("m_admin", 1), ("m_admin2", 1), ("m_adult", 0)] {
        let member = MemberId::parse(id).unwrap();
        assert_eq!(
            notifier.unread_count(&member).await.unwrap(),
            expected,
            "{id}"
        );
    }

    // Integration of WP-2.5 with WP-2.6: a task reminder lands in the
    // member's inbox under the outward title it was given, with its class.
    use fa_bus::TaskReminders as _;
    let reminders = fa_server::notify::TaskNotices(notifier.clone());
    let adult = MemberId::parse("m_adult").unwrap();
    reminders
        .remind(&fa_bus::TaskReminder {
            task_id: fa_core::TaskId::parse("tsk_01JEXAMPLE").unwrap(),
            member: adult.clone(),
            kind: fa_bus::ReminderKind::Due,
            title: fa_bus::GENERIC_TITLE.into(),
            data_class: fa_core::DataClass::Sensitive,
            due: None,
        })
        .await;
    let page = notifier.list(&adult, false, None, 10).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].title, fa_bus::GENERIC_TITLE);
    assert_eq!(page.items[0].data_class, fa_core::DataClass::Sensitive);
    assert_eq!(page.items[0].source, "tasks");
}
