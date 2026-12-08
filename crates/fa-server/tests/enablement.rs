//! Enablement end to end (WP-2.2): availability, per-subject switches,
//! invisible-and-inert, children, money, households and deleting data.
//!
//! Four plugins share the template's code with different manifests:
//! `template` (everyone, member), `adults-notes` (adults), `money-notes`
//! (family `money`) and `home-notes` (household).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use fa_core::{HouseholdId, MemberId, Mode, Role};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-04T05:00:00Z";

fn template_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/_template")
}

fn template_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fa-server-template");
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
            .arg(template_dir().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .status()
            .expect("run cargo");
        assert!(status.success(), "building the template failed");
        target.join("wasm32-wasip2/release/fa_plugin_template.wasm")
    })
}

/// Installs the template code under `id` with the given manifest fields.
fn install(data: &Path, id: &str, family: &str, audience: &str, scope: &str) {
    let manifest = std::fs::read_to_string(template_dir().join("manifest.toml"))
        .unwrap()
        .replace(
            "id          = \"template\"",
            &format!("id          = \"{id}\""),
        )
        .replace(
            "family      = \"examples\"",
            &format!("family      = \"{family}\""),
        )
        .replace(
            "audience    = \"everyone\"",
            &format!("audience    = \"{audience}\""),
        )
        .replace(
            "scope       = \"member\"",
            &format!("scope       = \"{scope}\""),
        );
    // The `sens-` and `health-` test plugins store sensitive data.
    let manifest = if id.starts_with("sens-") || id.starts_with("health-") {
        manifest.replace(
            "data_class_max = \"personal\"",
            "data_class_max = \"sensitive\"",
        )
    } else {
        manifest
    };
    let dir = data.join("plugins").join(id).join("0.1.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(template_wasm(), dir.join("plugin.wasm")).unwrap();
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

async fn setup() -> Env {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    install(data.path(), "template", "examples", "everyone", "member");
    install(data.path(), "adults-notes", "examples", "adults", "member");
    install(data.path(), "money-notes", "money", "everyone", "member");
    // Sensitive plugins: health may be on for a child (DECISIONS 462); a
    // sensitive money or unknown-family plugin may not.
    install(data.path(), "health-notes", "health", "everyone", "member");
    install(data.path(), "sens-money", "money", "everyone", "member");
    install(data.path(), "sens-other", "examples", "everyone", "member");
    install(
        data.path(),
        "home-notes",
        "examples",
        "everyone",
        "household",
    );

    let store = Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_mom", Role::Adult),
        ("m_other", Role::Adult),
        ("m_gran", Role::Adult),
        ("m_kid", Role::Child),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.into(),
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
    let mid = |s: &str| MemberId::parse(s).unwrap();
    store
        .relations()
        .link_guardian(&mid("m_mom"), &mid("m_kid"), now)
        .await
        .unwrap();
    for (h, members) in [
        ("h_home", vec!["m_mom", "m_kid"]),
        ("h_gran", vec!["m_gran"]),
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
    plugins.attach_bus(fa_server::bus::build(
        store.clone(),
        plugins.registry().clone(),
        chrono_tz::America::Los_Angeles,
        clock.clone(),
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.timezone = chrono_tz::America::Los_Angeles;
    let state = AppState::new(store.clone(), config, clock.clone()).unwrap();
    state.set_plugins(plugins);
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
    // Approve every plugin's first version.
    let admin = env.sign_in("m_admin", true).await;
    for id in [
        "template",
        "adults-notes",
        "money-notes",
        "home-notes",
        "health-notes",
        "sens-money",
        "sens-other",
    ] {
        let (status, body) = env
            .send(
                "POST",
                &admin,
                &format!("/api/admin/plugins/{id}/versions/0.1.0/approve"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    env
}

impl Env {
    async fn sign_in(&self, id: &str, google: bool) -> Who {
        let now = (self.clock)();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: MemberId::parse(id).unwrap(),
                    expires_at: now + chrono::Duration::days(1),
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

    /// An admin makes `plugin` available.
    async fn available(&self, plugin: &str) {
        let admin = self.sign_in("m_admin", true).await;
        let (status, body) = self
            .send(
                "PUT",
                &admin,
                &format!("/api/admin/availability/{plugin}"),
                json!({ "available": true }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn turn_on(&self, who: &Who, plugin: &str, subject: &str) -> (StatusCode, Value) {
        self.send(
            "PUT",
            who,
            &format!("/api/enablement/{plugin}"),
            json!({ "subject": subject, "on": true }),
        )
        .await
    }

    async fn turn_off(
        &self,
        who: &Who,
        plugin: &str,
        subject: &str,
        data: &str,
    ) -> (StatusCode, Value) {
        self.send(
            "PUT",
            who,
            &format!("/api/enablement/{plugin}"),
            json!({ "subject": subject, "on": false, "data": data }),
        )
        .await
    }

    async fn status_of(&self, who: &Who, path: &str) -> StatusCode {
        self.get(who, path).await.0
    }

    async fn upload(&self, who: &Who, bytes: &[u8]) -> (StatusCode, Value) {
        let boundary = "fa-test-boundary-7d3a";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"plugin\"\r\n\r\ntemplate\r\n").as_bytes(),
        );
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let resp = self
            .http
            .post(format!("{}/api/files", self.base))
            .header("cookie", &who.cookie)
            .header("origin", &self.base)
            .header("x-csrf-token", &who.csrf)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    async fn add_note(&self, who: &Who, plugin: &str, query: &str) -> StatusCode {
        self.send(
            "POST",
            who,
            &format!("/api/plugins/{plugin}/action/add_note{query}"),
            json!({ "payload": { "text": "remember" } }),
        )
        .await
        .0
    }
}

async fn plugin_ids(env: &Env, who: &Who) -> Vec<String> {
    let (_, list) = env.get(who, "/api/plugins").await;
    list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn unavailable_and_off_plugins_are_invisible_and_inert_for_everyone() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", true).await;
    let kid = env.sign_in("m_kid", false).await;

    // Unavailable to the family: nothing answers, for anyone.
    for who in [&mom, &kid] {
        assert!(plugin_ids(&env, who).await.is_empty());
        for path in [
            "/api/plugins/template/view/home",
            "/api/plugins/template/summary",
        ] {
            assert_eq!(env.status_of(who, path).await, StatusCode::NOT_FOUND);
        }
        assert_eq!(
            env.add_note(who, "template", "").await,
            StatusCode::NOT_FOUND
        );
    }
    let (_, mine) = env.get(&mom, "/api/enablement").await;
    assert!(
        mine["subjects"][0]["plugins"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        env.turn_on(&mom, "template", "m_mom").await.0,
        StatusCode::NOT_FOUND,
        "cannot turn on what the family does not have"
    );

    // Available but off: the same, and the offer is listed for turning on.
    env.available("template").await;
    assert!(plugin_ids(&env, &mom).await.is_empty());
    for path in [
        "/api/plugins/template/view/home",
        "/api/plugins/template/summary",
    ] {
        assert_eq!(env.status_of(&mom, path).await, StatusCode::NOT_FOUND);
    }
    assert_eq!(
        env.add_note(&mom, "template", "").await,
        StatusCode::NOT_FOUND
    );
    let (_, mine) = env.get(&mom, "/api/enablement").await;
    assert_eq!(mine["subjects"][0]["plugins"][0]["id"], "template");
    assert_eq!(mine["subjects"][0]["plugins"][0]["on"], false);

    // On for mom only.
    assert_eq!(
        env.turn_on(&mom, "template", "m_mom").await.0,
        StatusCode::OK
    );
    assert_eq!(plugin_ids(&env, &mom).await, vec!["template"]);
    assert_eq!(env.add_note(&mom, "template", "").await, StatusCode::OK);
    assert_eq!(
        env.status_of(&mom, "/api/plugins/template/summary").await,
        StatusCode::OK
    );
    assert!(plugin_ids(&env, &kid).await.is_empty());
    assert_eq!(
        env.status_of(&kid, "/api/plugins/template/view/home").await,
        StatusCode::NOT_FOUND
    );

    // Off with keep: invisible at once, data still stored; on again restores it.
    let (status, body) = env.turn_off(&mom, "template", "m_mom", "keep").await;
    assert_eq!((status, &body["on"]), (StatusCode::OK, &json!(false)));
    assert!(plugin_ids(&env, &mom).await.is_empty());
    assert_eq!(
        env.status_of(&mom, "/api/plugins/template/view/home").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.add_note(&mom, "template", "").await,
        StatusCode::NOT_FOUND
    );
    let id = fa_core::PluginId::parse("template").unwrap();
    let kept = env.store.records().count(&id).await.unwrap();
    assert!(kept > 0);
    env.turn_on(&mom, "template", "m_mom").await;
    let (_, view) = env.get(&mom, "/api/plugins/template/view/home").await;
    assert!(view.to_string().contains("remember"), "{view}");

    // Off with delete removes the plugin's records for her.
    let (status, body) = env.turn_off(&mom, "template", "m_mom", "delete").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deleted"]["records"], kept);
    assert_eq!(env.store.records().count(&id).await.unwrap(), 0);

    // Withdrawing from the family turns it off for everyone, keeping data.
    env.turn_on(&mom, "template", "m_mom").await;
    env.add_note(&mom, "template", "").await;
    let admin = env.sign_in("m_admin", true).await;
    let (status, body) = env
        .send(
            "PUT",
            &admin,
            "/api/admin/availability/template",
            json!({ "available": false }),
        )
        .await;
    assert_eq!(
        (status, body["turned_off"].as_i64()),
        (StatusCode::OK, Some(1))
    );
    assert!(plugin_ids(&env, &mom).await.is_empty());
    assert_eq!(
        env.status_of(&mom, "/api/plugins/template/view/home").await,
        StatusCode::NOT_FOUND
    );
    assert!(env.store.records().count(&id).await.unwrap() > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_off_must_say_what_happens_to_the_data() {
    let env = setup().await;
    env.available("template").await;
    let mom = env.sign_in("m_mom", true).await;
    env.turn_on(&mom, "template", "m_mom").await;
    for body in [
        json!({ "subject": "m_mom", "on": false }),
        json!({ "subject": "m_mom", "on": false, "data": "burn" }),
        json!({ "subject": "m_mom", "on": true, "data": "keep" }),
        json!({ "subject": "nonsense", "on": true }),
    ] {
        let (status, _) = env
            .send("PUT", &mom, "/api/enablement/template", body)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(plugin_ids(&env, &mom).await, vec!["template"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn availability_is_an_admin_change_from_a_google_session() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", true).await;
    let pin_admin = env.sign_in("m_admin", false).await;
    let body = json!({ "available": true });
    assert_eq!(
        env.send(
            "PUT",
            &mom,
            "/api/admin/availability/template",
            body.clone()
        )
        .await,
        (StatusCode::FORBIDDEN, json!({ "error": "not_admin" }))
    );
    assert_eq!(
        env.send(
            "PUT",
            &pin_admin,
            "/api/admin/availability/template",
            body.clone()
        )
        .await,
        (
            StatusCode::FORBIDDEN,
            json!({ "error": "google_sign_in_required" })
        )
    );
    // A PIN session may read.
    let (status, list) = env.get(&pin_admin, "/api/admin/availability").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["plugins"].as_array().unwrap().len(), 7);
    assert_eq!(
        env.get(&mom, "/api/admin/availability").await.0,
        StatusCode::FORBIDDEN
    );
    // Not a live plugin.
    let admin = env.sign_in("m_admin", true).await;
    assert_eq!(
        env.send("PUT", &admin, "/api/admin/availability/nope", body)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_enables_for_a_child_and_the_child_cannot() {
    let env = setup().await;
    env.available("template").await;
    let mom = env.sign_in("m_mom", true).await;
    let other = env.sign_in("m_other", true).await;
    let kid = env.sign_in("m_kid", false).await;

    // The child cannot turn it on for themselves, and an adult who is not a
    // guardian does not even see the child.
    assert_eq!(
        env.turn_on(&kid, "template", "m_kid").await,
        (StatusCode::FORBIDDEN, json!({ "error": "guardian_only" }))
    );
    assert_eq!(
        env.turn_on(&other, "template", "m_kid").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.turn_on(&mom, "template", "m_mom").await.0,
        StatusCode::OK
    );
    assert!(plugin_ids(&env, &kid).await.is_empty());

    assert_eq!(
        env.turn_on(&mom, "template", "m_kid").await.0,
        StatusCode::OK
    );
    assert_eq!(plugin_ids(&env, &kid).await, vec!["template"]);
    assert_eq!(env.add_note(&kid, "template", "").await, StatusCode::OK);
    // Turning it on for the child did not turn it on for the other adult.
    assert!(plugin_ids(&env, &other).await.is_empty());

    // The child sees their own list but cannot change it.
    let (_, mine) = env.get(&kid, "/api/enablement").await;
    assert_eq!(mine["subjects"].as_array().unwrap().len(), 1);
    assert_eq!(mine["subjects"][0]["can_change"], false);
    // The guardian lists themselves and the child.
    let (_, theirs) = env.get(&mom, "/api/enablement").await;
    let kinds: Vec<_> = theirs["subjects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["relation"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, vec!["self", "child", "household"]);
    assert_eq!(
        env.turn_off(&kid, "template", "m_kid", "keep").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        env.turn_off(&mom, "template", "m_kid", "keep").await.0,
        StatusCode::OK
    );
    assert!(plugin_ids(&env, &kid).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_may_turn_a_sensitive_health_plugin_on_for_a_child_but_not_a_sensitive_money_one()
 {
    let env = setup().await;
    for p in ["health-notes", "sens-money", "sens-other"] {
        env.available(p).await;
    }
    let mom = env.sign_in("m_mom", true).await;
    let kid = env.sign_in("m_kid", false).await;

    // Sensitive and family `money`, or sensitive with a family that is not
    // `health`: still a money plugin, refused for a child.
    for plugin in ["sens-money", "sens-other"] {
        assert_eq!(
            env.turn_on(&mom, plugin, "m_kid").await,
            (StatusCode::CONFLICT, json!({ "error": "not_eligible" })),
            "{plugin}"
        );
    }
    // A sensitive health plugin is allowed (DECISIONS 462).
    assert_eq!(
        env.turn_on(&mom, "health-notes", "m_kid").await.0,
        StatusCode::OK
    );
    assert_eq!(plugin_ids(&env, &kid).await, vec!["health-notes"]);
    // The child cannot turn it off for themselves.
    assert_ne!(
        env.turn_off(&kid, "health-notes", "m_kid", "keep").await.0,
        StatusCode::OK
    );
    // Adults may have all of them.
    for plugin in ["health-notes", "sens-money", "sens-other"] {
        assert_eq!(env.turn_on(&mom, plugin, "m_mom").await.0, StatusCode::OK);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn audience_and_money_rules_hold_for_children() {
    let env = setup().await;
    for p in ["adults-notes", "money-notes", "template"] {
        env.available(p).await;
    }
    let mom = env.sign_in("m_mom", true).await;
    let kid = env.sign_in("m_kid", false).await;

    // Adults-only never on for a child; money never on for a child.
    for plugin in ["adults-notes", "money-notes"] {
        assert_eq!(
            env.turn_on(&mom, plugin, "m_kid").await,
            (StatusCode::CONFLICT, json!({ "error": "not_eligible" })),
            "{plugin}"
        );
    }
    assert_eq!(
        env.turn_on(&mom, "template", "m_kid").await.0,
        StatusCode::OK
    );
    // They are not even offered for the child.
    let (_, theirs) = env.get(&mom, "/api/enablement").await;
    let child_plugins: Vec<_> = theirs["subjects"][1]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(child_plugins, vec!["template"]);

    // Adults may have both.
    for plugin in ["adults-notes", "money-notes"] {
        assert_eq!(env.turn_on(&mom, plugin, "m_mom").await.0, StatusCode::OK);
    }
    assert_eq!(
        plugin_ids(&env, &mom).await,
        vec!["adults-notes", "money-notes"]
    );

    // A stored switch does not outlive eligibility: even if one were forced
    // in, the child's plugin list and calls stay closed.
    let by = MemberId::parse("m_mom").unwrap();
    for plugin in ["adults-notes", "money-notes"] {
        env.store
            .enablement()
            .enable(
                &fa_core::PluginId::parse(plugin).unwrap(),
                &fa_core::Subject::parse("m_kid").unwrap(),
                &by,
                (env.clock)(),
            )
            .await
            .unwrap();
        assert_eq!(
            env.status_of(&kid, &format!("/api/plugins/{plugin}/view/home"))
                .await,
            StatusCode::NOT_FOUND,
            "{plugin}"
        );
    }
    assert_eq!(plugin_ids(&env, &kid).await, vec!["template"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn household_plugins_are_on_per_household() {
    let env = setup().await;
    env.available("home-notes").await;
    env.available("template").await;
    let mom = env.sign_in("m_mom", true).await;
    let gran = env.sign_in("m_gran", true).await;
    let kid = env.sign_in("m_kid", false).await;

    // Scope decides what the subject may be.
    assert_eq!(
        env.turn_on(&mom, "home-notes", "m_mom").await,
        (StatusCode::CONFLICT, json!({ "error": "not_eligible" }))
    );
    assert_eq!(
        env.turn_on(&mom, "template", "h_home").await,
        (StatusCode::CONFLICT, json!({ "error": "not_eligible" }))
    );
    // Only a household's own adult may switch it; a child of it may not; the
    // other household's adult sees nothing.
    assert_eq!(
        env.turn_on(&gran, "home-notes", "h_home").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.turn_on(&kid, "home-notes", "h_home").await,
        (StatusCode::FORBIDDEN, json!({ "error": "adults_only" }))
    );
    assert_eq!(
        env.turn_on(&mom, "home-notes", "h_home").await.0,
        StatusCode::OK
    );

    // On for h_home only: the home's adult uses it, the other household does not.
    let (_, list) = env.get(&mom, "/api/plugins").await;
    assert_eq!(list["plugins"][0]["id"], "home-notes");
    assert_eq!(list["plugins"][0]["subjects"], json!(["h_home"]));
    assert_eq!(
        env.add_note(&mom, "home-notes", "?subject=h_home").await,
        StatusCode::OK
    );
    let (status, view) = env.get(&mom, "/api/plugins/home-notes/view/home").await;
    assert_eq!(status, StatusCode::OK, "defaults to the only household");
    assert_eq!(view["subject"], "h_home");
    assert!(plugin_ids(&env, &gran).await.is_empty());
    for path in [
        "/api/plugins/home-notes/view/home?subject=h_home",
        "/api/plugins/home-notes/view/home?subject=h_gran",
        "/api/plugins/home-notes/view/home",
    ] {
        assert_eq!(
            env.status_of(&gran, path).await,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    // The child of the household is not an owner: it is not in their list,
    // and by default they see its summary only (WP-2.3, DESIGN_SPEC 5).
    assert!(plugin_ids(&env, &kid).await.is_empty());
    let (status, view) = env
        .get(&kid, "/api/plugins/home-notes/view/home?subject=h_home")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["level"], "summary");
    assert!(view.get("screen").is_none());
    // The adult of h_home cannot use it for h_gran, which is off.
    assert_eq!(
        env.status_of(&mom, "/api/plugins/home-notes/view/home?subject=h_gran")
            .await,
        StatusCode::NOT_FOUND
    );

    // Each household is separate (scenario 9): turn it on for h_gran too, and
    // off with delete for h_home; h_gran is untouched.
    assert_eq!(
        env.turn_on(&gran, "home-notes", "h_gran").await.0,
        StatusCode::OK
    );
    assert_eq!(env.add_note(&gran, "home-notes", "").await, StatusCode::OK);
    let (status, body) = env.turn_off(&mom, "home-notes", "h_home", "delete").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["deleted"]["records"].as_i64() > Some(0));
    assert_eq!(
        env.status_of(&mom, "/api/plugins/home-notes/view/home?subject=h_home")
            .await,
        StatusCode::NOT_FOUND
    );
    let (status, view) = env.get(&gran, "/api/plugins/home-notes/view/home").await;
    assert_eq!(status, StatusCode::OK);
    assert!(view.to_string().contains("remember"), "{view}");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_follow_the_switch_and_go_with_deleted_data() {
    let env = setup().await;
    env.available("template").await;
    let mom = env.sign_in("m_mom", true).await;
    let png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
    assert_eq!(env.upload(&mom, png).await.0, StatusCode::NOT_FOUND);
    env.turn_on(&mom, "template", "m_mom").await;
    let (status, file) = env.upload(&mom, png).await;
    assert_eq!(status, StatusCode::CREATED, "{file}");
    let id = file["id"].as_str().unwrap().to_owned();
    assert_eq!(
        env.status_of(&mom, &format!("/api/files/{id}")).await,
        StatusCode::OK
    );

    // Off with keep: the file is unreachable but stored.
    env.turn_off(&mom, "template", "m_mom", "keep").await;
    assert_eq!(
        env.status_of(&mom, &format!("/api/files/{id}")).await,
        StatusCode::NOT_FOUND
    );
    let fid = fa_core::FileId::parse(&id).unwrap();
    assert!(env.store.files().get(&fid).await.unwrap().is_some());
    assert_eq!(env.upload(&mom, png).await.0, StatusCode::NOT_FOUND);

    // Off with delete: gone.
    env.turn_on(&mom, "template", "m_mom").await;
    let (_, body) = env.turn_off(&mom, "template", "m_mom", "delete").await;
    assert_eq!(body["deleted"]["files"], 1);
    assert!(env.store.files().get(&fid).await.unwrap().is_none());
}

async fn count_events(env: &Env, topic: &str) -> i64 {
    let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM events WHERE topic = ?")
        .bind(topic)
        .fetch_one(env.store.pool())
        .await
        .unwrap();
    n.0
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_a_plugin_on_publishes_one_event_and_off_publishes_none() {
    let env = setup().await;
    env.available("template").await;
    let mom = env.sign_in("m_mom", true).await;
    let (status, out) = env.turn_on(&mom, "template", "m_mom").await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(count_events(&env, "member.plugin.enabled").await, 1);
    // Already on: nothing new. Turning off sends no `.disabled` event.
    env.turn_on(&mom, "template", "m_mom").await;
    assert_eq!(count_events(&env, "member.plugin.enabled").await, 1);
    env.turn_off(&mom, "template", "m_mom", "keep").await;
    assert_eq!(count_events(&env, "member.plugin.disabled").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugins_tasks_follow_its_switch_through_the_api() {
    use fa_core::{DataClass, Subject, TaskId};
    use fa_store::{Task, TaskState};
    let env = setup().await;
    env.available("template").await;
    let mom = env.sign_in("m_mom", true).await;
    env.turn_on(&mom, "template", "m_mom").await;
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    let task = Task {
        id: TaskId::parse("tsk_plug").unwrap(),
        owner: Subject::parse("m_mom").unwrap(),
        source: "template".into(),
        source_ref: "r".into(),
        occurrence: 1,
        assignee: MemberId::parse("m_mom").unwrap(),
        requester: None,
        approver: None,
        title: "From the plugin".into(),
        public_title: None,
        data_class: DataClass::Personal,
        severity: "info".into(),
        due: None,
        anchor_due: None,
        recurrence: None,
        link: None,
        state: TaskState::Open,
        external_calendar_id: None,
        reminded_at: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    };
    env.store.tasks().insert(&task).await.unwrap();
    let shown = |v: &Value| v["tasks"].as_array().unwrap().len();
    let (_, v) = env.get(&mom, "/api/tasks?filter=upcoming&scope=mine").await;
    let (_, w) = env.get(&mom, "/api/tasks?filter=today").await;
    assert_eq!(shown(&v) + shown(&w), 1, "{v} {w}");
    // Off, data kept: hidden. On again: back.
    env.turn_off(&mom, "template", "m_mom", "keep").await;
    let (_, v) = env.get(&mom, "/api/tasks?filter=upcoming&scope=mine").await;
    let (_, w) = env.get(&mom, "/api/tasks?filter=today").await;
    assert_eq!(shown(&v) + shown(&w), 0, "{v} {w}");
    env.turn_on(&mom, "template", "m_mom").await;
    assert!(env.store.tasks().get(&task.id).await.unwrap().is_some());
    // Off and delete: gone for good, even after turning it on again.
    env.turn_off(&mom, "template", "m_mom", "delete").await;
    env.turn_on(&mom, "template", "m_mom").await;
    assert!(env.store.tasks().get(&task.id).await.unwrap().is_none());
}
