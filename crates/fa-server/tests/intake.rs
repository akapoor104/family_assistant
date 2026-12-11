//! The intake box end to end (WP-4.5; ARCHITECTURE 5.4).
//!
//! The family: `h_home` holds the adults `m_mom` and `m_dad` and the child
//! `m_kid`; `h_other` holds `m_other`. The real `home-maintenance` and
//! `car-care` plugins are installed; Home maintenance is on for `h_home`,
//! Car care for `h_home` only when a test asks. There is no gateway, so
//! routing runs on the manifests' intents alone.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use fa_core::{HouseholdId, MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-12T17:00:00Z";

fn build(name: &str, artifact: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target").join("fa-server-intake");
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

fn wasm(name: &'static str, artifact: &'static str) -> PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    static CAR: OnceLock<PathBuf> = OnceLock::new();
    let cell = if name == "home-maintenance" {
        &HOME
    } else {
        &CAR
    };
    cell.get_or_init(|| build(name, artifact)).clone()
}

fn mid(id: &str) -> MemberId {
    MemberId::parse(id).unwrap()
}

struct Env {
    base: String,
    store: Store,
    http: reqwest::Client,
    clock: Clock,
    _data: tempfile::TempDir,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

/// A shipped plugin's version, from its manifest.
fn version(id: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins")
        .join(id)
        .join("manifest.toml");
    let text = std::fs::read_to_string(path).unwrap();
    fa_contract::Manifest::from_toml(&text)
        .unwrap()
        .version
        .to_string()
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
    for (id, artifact) in [
        ("home-maintenance", "fa_plugin_home_maintenance.wasm"),
        ("car-care", "fa_plugin_car_care.wasm"),
    ] {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins")
            .join(id);
        let dir = data.path().join("plugins").join(id).join(version(id));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(src.join("manifest.toml"), dir.join("manifest.toml")).unwrap();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        for f in std::fs::read_dir(src.join("assets")).unwrap() {
            let f = f.unwrap();
            std::fs::copy(f.path(), dir.join("assets").join(f.file_name())).unwrap();
        }
        std::fs::copy(
            wasm(
                if id == "car-care" {
                    "car-care"
                } else {
                    "home-maintenance"
                },
                artifact,
            ),
            dir.join("plugin.wasm"),
        )
        .unwrap();
    }

    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_mom", Role::Adult),
        ("m_dad", Role::Adult),
        ("m_kid", Role::Child),
        ("m_other", Role::Adult),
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
                now,
            )
            .await
            .unwrap();
    }
    for (h, members) in [
        ("h_home", &["m_admin", "m_mom", "m_dad", "m_kid"][..]),
        ("h_other", &["m_other"][..]),
    ] {
        let h = HouseholdId::parse(h).unwrap();
        store
            .households()
            .insert(&h, h.as_str(), now)
            .await
            .unwrap();
        for m in members {
            store
                .households()
                .add_member(&h, &mid(m), now)
                .await
                .unwrap();
        }
    }

    let clock: Clock = Arc::new(move || now);
    let plugins = Plugins::open(store.clone(), data.path(), "America/Los_Angeles")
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
    plugins.attach_bus(bus);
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
        http: reqwest::Client::new(),
        clock,
        _data: data,
        _web: web,
    };
    let admin = env.sign_in("m_admin").await;
    for id in ["home-maintenance", "car-care"] {
        let (status, body) = env
            .send(
                "POST",
                &admin,
                &format!("/api/admin/plugins/{id}/versions/{}/approve", version(id)),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        env.store
            .enablement()
            .make_available(&PluginId::parse(id).unwrap(), &mid("m_admin"), now)
            .await
            .unwrap();
    }
    env.enable("home-maintenance", "h_home").await;
    env
}

impl Env {
    async fn enable(&self, plugin: &str, subject: &str) {
        self.store
            .enablement()
            .enable(
                &PluginId::parse(plugin).unwrap(),
                &Subject::parse(subject).unwrap(),
                &mid("m_admin"),
                (self.clock)(),
            )
            .await
            .unwrap();
    }

    async fn sign_in(&self, id: &str) -> Who {
        let now = (self.clock)();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: mid(id),
                    expires_at: now + chrono::Duration::days(1),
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

    async fn send(&self, method: &str, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
        let resp = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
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

    async fn intake(&self, who: &Who, body: Value) -> (StatusCode, Value) {
        self.send("POST", who, "/api/intake", body).await
    }

    async fn task_count(&self, who: &Who) -> usize {
        let mut n = 0;
        for filter in ["today", "upcoming", "done", "requests"] {
            let (_, body) = self.get(who, &format!("/api/tasks?filter={filter}")).await;
            n += body["tasks"].as_array().map_or(0, Vec::len);
        }
        n
    }
}

#[tokio::test]
async fn household_plugin_answers_for_the_household_and_saves_only_on_confirm() {
    let env = setup().await;
    let mom = env.sign_in("m_mom").await;
    let (status, body) = env
        .intake(&mom, json!({ "text": "clean the dryer vent in March" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["kind"], "confirm");
    assert_eq!(body["plugin"], "home-maintenance");
    assert_eq!(body["subject"], "h_home");
    assert_eq!(body["card"]["action"], "add_reminder");
    assert_eq!(body["card"]["payload"]["due"], "2027-03-01");
    // Nothing is saved yet.
    assert_eq!(env.task_count(&mom).await, 0);

    // Confirm: the ordinary action route.
    let (status, done) = env
        .send(
            "POST",
            &mom,
            "/api/plugins/home-maintenance/action/add_reminder?subject=h_home",
            json!({ "payload": body["card"]["payload"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(env.task_count(&mom).await, 1);
}

#[tokio::test]
async fn only_plugins_that_are_on_are_asked() {
    let env = setup().await;
    // Car care is off for everyone: tire text is a plain task.
    let mom = env.sign_in("m_mom").await;
    let (_, body) = env
        .intake(&mom, json!({ "text": "rotate the tires in March" }))
        .await;
    assert_eq!(body["kind"], "task");
    assert_eq!(body["task"]["title"], "rotate the tires in March");
    // Home maintenance is on for h_home only.
    let other = env.sign_in("m_other").await;
    let (_, body) = env
        .intake(&other, json!({ "text": "clean the dryer vent" }))
        .await;
    assert_eq!(body["kind"], "task");
    // A child is not an adult of the household, so cannot use its plugin.
    let kid = env.sign_in("m_kid").await;
    let (_, body) = env
        .intake(&kid, json!({ "text": "clean the dryer vent" }))
        .await;
    assert_eq!(body["kind"], "task");
}

#[tokio::test]
async fn a_question_is_asked_at_most_twice_and_the_text_is_never_saved() {
    let env = setup().await;
    env.enable("car-care", "h_home").await;
    let mom = env.sign_in("m_mom").await;
    for (name, odometer) in [("Civic", 1000), ("Pickup", 2000)] {
        let (status, body) = env
            .send(
                "POST",
                &mom,
                "/api/plugins/car-care/action/add_vehicle?subject=h_home",
                json!({ "payload": { "name": name, "unit": "miles", "odometer": odometer } }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let before = env.task_count(&mom).await;

    let text = "oil change in March zebra-marker-81723";
    let (_, body) = env.intake(&mom, json!({ "text": text })).await;
    assert_eq!(body["kind"], "ask", "{body}");
    assert_eq!(body["ask"], "Which car?");
    assert_eq!(body["round"], 1);

    // An answer that names no car: asked once more.
    let followup = |answer: &str, round: u8| json!({ "text": text, "followup": { "plugin": "car-care", "answer": answer, "round": round } });
    let (_, body) = env.intake(&mom, followup("hmm", 1)).await;
    assert_eq!(body["kind"], "ask");
    assert_eq!(body["round"], 2);
    // The second answer is the last: no third question, a plain task.
    let (_, body) = env.intake(&mom, followup("hmm", 2)).await;
    assert_eq!(body["kind"], "task");
    assert_eq!(body["task"]["title"], text);
    let (status, _) = env.intake(&mom, followup("hmm", 3)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A good answer on round 1 gives the card.
    let (_, body) = env.intake(&mom, followup("Pickup", 1)).await;
    assert_eq!(body["kind"], "confirm", "{body}");
    assert_eq!(body["card"]["payload"]["due"], "2027-03-01");

    // Nothing was saved by any of it (no tasks, and no audit entry holds the text).
    assert_eq!(env.task_count(&mom).await, before);
    for subject in ["m_mom", "h_home"] {
        let rows = env
            .store
            .audit()
            .for_subject(&Subject::parse(subject).unwrap(), None, 100)
            .await
            .unwrap();
        assert!(!format!("{rows:?}").contains("zebra-marker-81723"));
    }
}

#[tokio::test]
async fn sensitive_text_is_offered_as_a_task_with_a_generic_public_title() {
    let env = setup().await;
    let mom = env.sign_in("m_mom").await;
    let (_, body) = env
        .intake(&mom, json!({ "text": "refill my insulin prescription" }))
        .await;
    assert_eq!(body["kind"], "task");
    assert_eq!(body["task"]["data_class"], "sensitive");
    assert_eq!(body["task"]["public_title"], "Private reminder");
}

#[tokio::test]
async fn bad_requests_and_signed_out_callers_are_refused() {
    let env = setup().await;
    let mom = env.sign_in("m_mom").await;
    let (status, _) = env.intake(&mom, json!({ "text": "   " })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = env.intake(&mom, json!({ "text": "x".repeat(501) })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // A follow-up to a plugin that is not on is not found.
    let (status, _) = env
        .intake(
            &mom,
            json!({ "text": "x", "followup": { "plugin": "car-care", "answer": "a", "round": 1 } }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let nobody = Who {
        cookie: String::new(),
        csrf: String::new(),
    };
    let (status, _) = env.intake(&nobody, json!({ "text": "x" })).await;
    assert!(status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN);
}
