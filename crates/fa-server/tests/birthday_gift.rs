//! The birthday to gift chain end to end (M5, ROADMAP; DECISIONS 463).
//!
//! The real `event-planner` and `shopper` plugins are installed and on for
//! `m_mom`. Mom keeps a birthday plan for herself (member scope); the daily
//! schedule publishes `event.birthday.upcoming` inside the lead time; the bus
//! delivers it to Mom's `shopper`, which opens a private gift need and a
//! "Choose a gift" task. The event carries no name.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use fa_core::{HouseholdId, MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

/// 09:00 in Los Angeles; the birthday is 20 days away.
const START: &str = "2027-01-12T17:00:00Z";
const PLUGINS: [(&str, &str); 2] = [
    ("event-planner", "fa_plugin_event_planner.wasm"),
    ("shopper", "fa_plugin_shopper.wasm"),
];

fn build(name: &str, artifact: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target").join("fa-server-birthday-gift");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "--release", "--target", "wasm32-wasip2"])
        .arg("--manifest-path")
        .arg(root.join("plugins").join(name).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building {name} failed");
    target.join("wasm32-wasip2/release").join(artifact)
}

fn wasm(name: &str, artifact: &str) -> PathBuf {
    static PLANNER: OnceLock<PathBuf> = OnceLock::new();
    static SHOPPER: OnceLock<PathBuf> = OnceLock::new();
    let cell = if name == "shopper" {
        &SHOPPER
    } else {
        &PLANNER
    };
    cell.get_or_init(|| build(name, artifact)).clone()
}

fn mid(id: &str) -> MemberId {
    MemberId::parse(id).unwrap()
}

struct Env {
    base: String,
    store: Store,
    bus: fa_bus::Bus,
    http: reqwest::Client,
    now: Arc<Mutex<chrono::DateTime<chrono::FixedOffset>>>,
    _data: tempfile::TempDir,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

async fn setup() -> Env {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info")
        .with_test_writer()
        .try_init();
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    for (id, artifact) in PLUGINS {
        let dir = data.path().join("plugins").join(id).join("0.1.0");
        std::fs::create_dir_all(&dir).unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins")
            .join(id);
        std::fs::copy(src.join("manifest.toml"), dir.join("manifest.toml")).unwrap();
        std::fs::copy(wasm(id, artifact), dir.join("plugin.wasm")).unwrap();
    }

    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let start = chrono::DateTime::parse_from_rfc3339(START).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_mom", Role::Adult),
        ("m_kid", Role::Child),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: mid(id),
                    name: id.trim_start_matches("m_").into(),
                    role,
                    mode: if role == Role::Child {
                        Mode::Kid
                    } else {
                        Mode::Standard
                    },
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                start,
            )
            .await
            .unwrap();
    }
    let h = HouseholdId::parse("h_home").unwrap();
    store
        .households()
        .insert(&h, "h_home", start)
        .await
        .unwrap();
    for m in ["m_admin", "m_mom", "m_kid"] {
        store
            .households()
            .add_member(&h, &mid(m), start)
            .await
            .unwrap();
    }

    let now = Arc::new(Mutex::new(start));
    let clock: Clock = {
        let now = now.clone();
        Arc::new(move || *now.lock().unwrap())
    };
    let plugins = Plugins::open_with_clock(
        store.clone(),
        data.path(),
        "America/Los_Angeles",
        clock.clone(),
    )
    .await
    .unwrap();
    plugins.scan(&clock).await;
    let bus = fa_server::bus::build(
        store.clone(),
        plugins.registry().clone(),
        chrono_tz::America::Los_Angeles,
        clock.clone(),
    );
    let tasks = fa_bus::Tasks::new(store.clone(), chrono_tz::America::Los_Angeles);
    tasks.attach_bus(bus.clone());
    plugins.attach_tasks(tasks.clone());
    plugins.attach_bus(bus.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.timezone = chrono_tz::America::Los_Angeles;
    let state = AppState::new(store.clone(), config, clock.clone()).unwrap();
    state.set_plugins(plugins);
    state.set_tasks(tasks);
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let env = Env {
        base,
        store,
        bus,
        http: reqwest::Client::new(),
        now,
        _data: data,
        _web: web,
    };
    let admin = env.sign_in("m_admin").await;
    for (id, _) in PLUGINS {
        let (status, body) = env
            .send(
                &admin,
                &format!("/api/admin/plugins/{id}/versions/0.1.0/approve"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "approving {id}: {body}");
        let plugin = PluginId::parse(id).unwrap();
        env.store
            .enablement()
            .make_available(&plugin, &mid("m_admin"), start)
            .await
            .unwrap();
        env.store
            .enablement()
            .enable(
                &plugin,
                &Subject::parse("m_mom").unwrap(),
                &mid("m_admin"),
                start,
            )
            .await
            .unwrap();
    }
    env
}

impl Env {
    fn advance_hours(&self, hours: i64) {
        *self.now.lock().unwrap() += chrono::Duration::hours(hours);
    }

    async fn sign_in(&self, id: &str) -> Who {
        let now = *self.now.lock().unwrap();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: mid(id),
                    expires_at: now + chrono::Duration::days(30),
                    google_auth_at: Some(now),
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

    async fn send(&self, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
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

    /// Every task title Mom can see, in any list.
    async fn task_titles(&self, who: &Who) -> Vec<String> {
        let mut out = Vec::new();
        for filter in ["today", "upcoming", "done", "requests"] {
            let (_, body) = self.get(who, &format!("/api/tasks?filter={filter}")).await;
            for t in body["tasks"].as_array().into_iter().flatten() {
                out.push(t["title"].as_str().unwrap_or_default().to_owned());
            }
        }
        out
    }

    async fn birthday_events(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT owner, source, payload FROM events WHERE topic = 'event.birthday.upcoming'",
        )
        .fetch_all(self.store.pool())
        .await
        .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_birthday_plan_becomes_a_gift_need_in_the_planners_shopper() {
    let env = setup().await;
    let mom = env.sign_in("m_mom").await;

    // Mom keeps a birthday plan for herself; the person is not a member, so
    // the plan names them and the event will carry only the plan's `p_` ref.
    let (status, body) = env
        .send(
            &mom,
            "/api/plugins/event-planner/action/add_plan?subject=m_mom",
            json!({ "payload": {
                "kind": "birthday",
                "title": "Zephyrine's party",
                "who": "Zephyrine",
                "date": "2027-02-01",
                "birth_year": 2016,
                "lead_days": 21
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The next morning the daily schedule runs; then the bus delivers what it
    // published. A few ticks over a day let both happen.
    for _ in 0..24 {
        env.advance_hours(1);
        env.bus.tick().await.unwrap();
    }

    let events = env.birthday_events().await;
    assert_eq!(events.len(), 1, "one birthday event: {events:?}");
    let (owner, source, payload) = &events[0];
    assert_eq!(owner, "m_mom");
    assert_eq!(source, "event-planner");
    let payload: Value = serde_json::from_str(payload).unwrap();
    assert_eq!(payload["date"], "2027-02-01");
    assert_eq!(payload["turning"], 11);
    assert!(payload["person"].as_str().unwrap().starts_with("p_"));
    assert!(
        !payload.to_string().contains("Zephyrine"),
        "no name in the event: {payload}"
    );

    // Mom's shopper opened a gift need and a task to choose a gift.
    let titles = env.task_titles(&mom).await;
    assert!(
        titles.iter().any(|t| t.contains("Choose a gift")),
        "a gift task for Mom: {titles:?}"
    );
    let (status, view) = env
        .get(&mom, "/api/plugins/shopper/view/home?subject=m_mom")
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert!(
        view.to_string().contains("11"),
        "the gift need knows the age: {view}"
    );

    // A second day does not publish the same birthday again.
    for _ in 0..24 {
        env.advance_hours(1);
        env.bus.tick().await.unwrap();
    }
    assert_eq!(env.birthday_events().await.len(), 1);
    let gift_tasks = env
        .task_titles(&mom)
        .await
        .into_iter()
        .filter(|t| t.contains("Choose a gift"))
        .count();
    assert_eq!(gift_tasks, 1, "one gift task only");
}

/// A household plan's birthday reaches each adult of the household who has
/// `shopper` on, and nobody else (DECISIONS 463, 882).
#[tokio::test(flavor = "multi_thread")]
async fn a_household_birthday_reaches_each_adults_shopper() {
    let env = setup().await;
    let start = chrono::DateTime::parse_from_rfc3339(START).unwrap();
    let enable = |plugin: &'static str, subject: &'static str| {
        let store = env.store.clone();
        async move {
            store
                .enablement()
                .enable(
                    &PluginId::parse(plugin).unwrap(),
                    &Subject::parse(subject).unwrap(),
                    &mid("m_admin"),
                    start,
                )
                .await
                .unwrap();
        }
    };
    enable("event-planner", "h_home").await;
    enable("shopper", "m_admin").await;
    let mom = env.sign_in("m_mom").await;
    let admin = env.sign_in("m_admin").await;

    let (status, body) = env
        .send(
            &mom,
            "/api/plugins/event-planner/action/add_plan?subject=h_home",
            json!({ "payload": {
                "kind": "birthday",
                "title": "Zephyrine's party",
                "who": "Zephyrine",
                "date": "2027-02-01",
                "birth_year": 2016,
                "lead_days": 21
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for _ in 0..24 {
        env.advance_hours(1);
        env.bus.tick().await.unwrap();
    }

    let events = env.birthday_events().await;
    assert_eq!(events.len(), 1, "one birthday event: {events:?}");
    assert_eq!(events[0].0, "h_home");
    assert!(!events[0].2.contains("Zephyrine"));
    for who in [&mom, &admin] {
        let gifts = env
            .task_titles(who)
            .await
            .into_iter()
            .filter(|t| t.contains("Choose a gift"))
            .count();
        assert_eq!(gifts, 1, "one gift task for each adult with shopper on");
    }
}
