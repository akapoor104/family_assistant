//! Feedback end to end (WP-6.7; DESIGN_SPEC section 7, scenario 12).
//!
//! The family: `h_home` holds the parents `m_admin` and `m_mom` and their
//! child `m_kid` (both parents are guardians); `h_gran` holds the
//! grandparents `m_gran` and `m_gramps`. The template plugin's code is
//! installed as `general` (growth), `health`, `money` (all per member) and
//! `home` (a household plugin).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use fa_core::{Audience, ConsentLevel, HouseholdId, MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-04T05:00:00Z";

const SUBJECTS: [&str; 7] = [
    "m_admin", "m_mom", "m_kid", "m_gran", "m_gramps", "h_home", "h_gran",
];
const PLUGINS: [&str; 5] = ["general", "health", "money", "home", "joint"];

fn build(manifest: &Path, target_name: &str, artifact: &str) -> PathBuf {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(target_name);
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
        .arg(manifest)
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building {} failed", manifest.display());
    target.join("wasm32-wasip2/release").join(artifact)
}

fn template_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/_template")
}

fn template_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            &template_dir().join("Cargo.toml"),
            "fa-server-template",
            "fa_plugin_template.wasm",
        )
    })
}

/// Installs the template code under `id` with the given family and scope.
fn install(data: &Path, id: &str, family: &str, scope: &str) {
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
            "scope       = \"member\"",
            &format!("scope       = \"{scope}\""),
        );
    let manifest = format!("{manifest}\n[events]\nsubscribes = [\"feedback.received\"]\n");
    let dir = data.join("plugins").join(id).join("0.1.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(template_wasm(), dir.join("plugin.wasm")).unwrap();
}

fn mid(id: &str) -> MemberId {
    MemberId::parse(id).unwrap()
}

fn sub(id: &str) -> Subject {
    Subject::parse(id).unwrap()
}

fn pid(id: &str) -> PluginId {
    PluginId::parse(id).unwrap()
}

struct Env {
    base: String,
    store: Store,
    http: reqwest::Client,
    clock: Clock,
    notifier: fa_notify::Notifier,
    bus: fa_bus::Bus,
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
    install(data.path(), "general", "growth", "member");
    install(data.path(), "health", "health", "member");
    install(data.path(), "money", "money", "member");
    install(data.path(), "home", "home", "household");
    install(data.path(), "joint", "money", "household");

    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_mom", Role::Adult),
        ("m_kid", Role::Child),
        ("m_gran", Role::Adult),
        ("m_gramps", Role::Adult),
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
    for g in ["m_admin", "m_mom"] {
        store
            .relations()
            .link_guardian(&mid(g), &mid("m_kid"), now)
            .await
            .unwrap();
    }
    for (h, members) in [
        ("h_home", &["m_admin", "m_mom", "m_kid"][..]),
        ("h_gran", &["m_gran", "m_gramps"][..]),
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
    plugins.attach_bus(bus.clone());
    let notifier = fa_notify::Notifier::new(
        store.clone(),
        fa_notify::Config::new(chrono_tz::Tz::UTC, "https://family.example"),
        clock.clone(),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.timezone = chrono_tz::America::Los_Angeles;
    let state = AppState::new(store.clone(), config, clock.clone()).unwrap();
    state.set_plugins(plugins);
    state.set_notifier(notifier.clone());
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let env = Env {
        base,
        store,
        http: reqwest::Client::new(),
        clock,
        notifier,
        bus,
        _data: data,
        _web: web,
    };
    let admin = env.sign_in("m_admin", true).await;
    for id in PLUGINS {
        let (status, body) = env
            .send(
                "POST",
                &admin,
                &format!("/api/admin/plugins/{id}/versions/0.1.0/approve"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let plugin = pid(id);
        env.store
            .enablement()
            .make_available(&plugin, &mid("m_admin"), now)
            .await
            .unwrap();
        // On wherever it may be (`eligible` is the server's; the store
        // refuses nothing, so the scope and money rules are applied here).
        for s in SUBJECTS {
            if on(id, s) {
                env.store
                    .enablement()
                    .enable(&plugin, &sub(s), &mid("m_admin"), now)
                    .await
                    .unwrap();
            }
        }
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
                    member_id: mid(id),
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
}

// ---------------------------------------------------------------------
// Helpers.

/// Member plugins are on for every member but the child's money; the
/// household plugins for households (`joint` is money, so households only).
fn on(plugin: &str, subject: &str) -> bool {
    if matches!(plugin, "home" | "joint") {
        subject.starts_with("h_")
    } else {
        subject.starts_with("m_") && !(subject == "m_kid" && plugin == "money")
    }
}

fn at() -> fa_core::Timestamp {
    chrono::DateTime::parse_from_rfc3339(NOW).unwrap()
}

/// The template plugin's name, which the notices and notes use.
const NAME: &str = "Notes (template)";

impl Env {
    async fn grant(&self, owner: &str, plugin: &str, audience: &str, level: ConsentLevel) {
        self.store
            .consent()
            .set(
                &sub(owner),
                &pid(plugin),
                &Audience::parse(audience).unwrap(),
                level,
                &mid("m_admin"),
                at(),
            )
            .await
            .unwrap();
    }

    fn path(plugin: &str, subject: &str) -> String {
        format!("/api/plugins/{plugin}/view/home/feedback?subject={subject}")
    }

    async fn comment(
        &self,
        who: &Who,
        plugin: &str,
        subject: &str,
        text: &str,
    ) -> (StatusCode, Value) {
        self.send(
            "POST",
            who,
            &Self::path(plugin, subject),
            json!({ "kind": "comment", "text": text }),
        )
        .await
    }

    async fn cheer(&self, who: &Who, plugin: &str, subject: &str) -> (StatusCode, Value) {
        self.send(
            "POST",
            who,
            &Self::path(plugin, subject),
            json!({ "kind": "cheer" }),
        )
        .await
    }

    /// The listing, each item checked against the schema.
    async fn list(&self, who: &Who, plugin: &str, subject: &str) -> (StatusCode, Value) {
        let (status, body) = self.get(who, &Self::path(plugin, subject)).await;
        for item in body["items"].as_array().into_iter().flatten() {
            fa_contract::validate(fa_contract::Schema::Feedback, item)
                .unwrap_or_else(|err| panic!("{err}: {item}"));
        }
        (status, body)
    }

    async fn inbox(&self, member: &str) -> Vec<fa_notify::InboxItem> {
        self.notifier
            .list(&mid(member), false, None, 50)
            .await
            .unwrap()
            .items
    }

    async fn feed_texts(&self, who: &Who) -> Vec<String> {
        let (status, body) = self.get(who, "/api/feed?limit=100").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["item"]["text"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The `feedback.received` event stored for feedback `id`, if any.
    async fn event_of(&self, id: &str) -> Option<fa_core::Event> {
        let evt = format!("evt_{}", id.trim_start_matches("fb_"));
        self.store.bus().event(&evt).await.unwrap()
    }
}

// ---------------------------------------------------------------------
// Leaving and listing

#[tokio::test]
async fn a_full_viewer_comments_and_cheers_and_the_owner_reads_it() {
    let env = setup().await;
    let (mom, admin) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
    );
    // A household adult holds Full on a general plugin by default.
    let (status, body) = env
        .comment(&admin, "general", "m_mom", "  Nice work  ")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    fa_contract::validate(fa_contract::Schema::Feedback, &body).unwrap();
    assert_eq!(body["text"], "Nice work");
    assert_eq!(body["from"], "m_admin");
    assert_eq!(body["subject"], "m_mom");
    let (status, body) = env.cheer(&admin, "general", "m_mom").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    fa_contract::validate(fa_contract::Schema::Feedback, &body).unwrap();
    assert!(body.get("text").is_none());

    // The owner sees both, newest first, and may not answer on own screen.
    let (status, body) = env.list(&mom, "general", "m_mom").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["can_leave"], false);
    assert_eq!(body["owner"], true);
    let kinds: Vec<_> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["cheer", "comment"]);
    // The poster sees them too and may leave more.
    let (_, body) = env.list(&admin, "general", "m_mom").await;
    assert_eq!(body["can_leave"], true);
    assert_eq!(body["items"].as_array().unwrap().len(), 2);

    // The owner is told, without the text; the cheer is announced by its note.
    let inbox = env.inbox("m_mom").await;
    let titles: Vec<_> = inbox.iter().map(|i| i.title.as_str()).collect();
    assert!(
        titles.contains(&format!("New comment on your {NAME}").as_str()),
        "{titles:?}"
    );
    assert!(inbox.iter().all(|i| !i.body.contains("Nice work")));
    assert!(inbox.iter().all(|i| !i.title.contains("Nice work")));
}

#[tokio::test]
async fn only_the_full_view_may_leave_feedback() {
    let env = setup().await;
    let (mom, gran, gramps, kid) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
        env.sign_in("m_kid", true).await,
    );
    // Grandparents hold Summary by default: refused, and the list is hidden.
    for who in [&gran, &gramps] {
        assert_eq!(
            env.comment(who, "general", "m_mom", "hi").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            env.cheer(who, "general", "m_mom").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            env.list(who, "general", "m_mom").await.0,
            StatusCode::NOT_FOUND
        );
    }
    // Private: refused the same way.
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Private)
        .await;
    assert_eq!(
        env.cheer(&gran, "general", "m_mom").await.0,
        StatusCode::NOT_FOUND
    );
    // The owner cannot leave feedback on their own screen.
    let (status, body) = env.comment(&mom, "general", "m_mom", "me").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        env.cheer(&mom, "general", "m_mom").await.0,
        StatusCode::FORBIDDEN
    );
    // Nor an adult of the household on the household's screen.
    assert_eq!(
        env.cheer(&mom, "home", "h_home").await.0,
        StatusCode::FORBIDDEN
    );
    // A child with no grant sees nothing of a parent's screen.
    assert_eq!(
        env.cheer(&kid, "general", "m_mom").await.0,
        StatusCode::NOT_FOUND
    );
    // Nothing was stored.
    let (_, body) = env.list(&mom, "general", "m_mom").await;
    assert!(body["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn lowering_the_level_refuses_later_posts() {
    let env = setup().await;
    let (mom, gran) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_gran", true).await,
    );
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Full)
        .await;
    assert_eq!(
        env.comment(&gran, "general", "m_mom", "first").await.0,
        StatusCode::CREATED
    );
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Summary)
        .await;
    assert_eq!(
        env.comment(&gran, "general", "m_mom", "second").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.list(&gran, "general", "m_mom").await.0,
        StatusCode::NOT_FOUND
    );
    let (_, body) = env.list(&mom, "general", "m_mom").await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    // Turning the plugin off for the owner hides everything.
    env.store
        .enablement()
        .disable(&pid("general"), &sub("m_mom"))
        .await
        .unwrap();
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Full)
        .await;
    assert_eq!(
        env.cheer(&gran, "general", "m_mom").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let env = setup().await;
    let admin = env.sign_in("m_admin", true).await;
    for text in ["", "   ", &"x".repeat(1001), "a\u{7}b"] {
        assert_eq!(
            env.comment(&admin, "general", "m_mom", text).await.0,
            StatusCode::BAD_REQUEST,
            "{text:?}"
        );
    }
    assert_eq!(
        env.comment(&admin, "general", "m_mom", &"x".repeat(1000))
            .await
            .0,
        StatusCode::CREATED
    );
    for body in [
        json!({ "kind": "cheer", "text": "x" }),
        json!({ "kind": "comment" }),
        json!({ "kind": "shrug" }),
        json!({ "kind": "cheer", "extra": 1 }),
    ] {
        let (status, _) = env
            .send("POST", &admin, &Env::path("general", "m_mom"), body)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    // An unknown view or plugin is not found.
    let (status, _) = env
        .send(
            "POST",
            &admin,
            "/api/plugins/general/view/nope/feedback?subject=m_mom",
            json!({ "kind": "cheer" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        env.cheer(&admin, "nothing", "m_mom").await.0,
        StatusCode::NOT_FOUND
    );
}

// ---------------------------------------------------------------------
// Scenario 12 and delivery

#[tokio::test]
async fn a_guardians_cheer_shows_in_the_childs_feed() {
    let env = setup().await;
    let (mom, admin, kid) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_kid", true).await,
    );
    // Guardians always hold a child's data at Full.
    let (status, body) = env.cheer(&mom, "general", "m_kid").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let expected = format!("mom cheered your progress in {NAME}");
    assert_eq!(env.feed_texts(&kid).await, std::slice::from_ref(&expected));
    // The other guardian sees the child's feed item too.
    assert!(env.feed_texts(&admin).await.contains(&expected));
    assert!(env.feed_texts(&mom).await.contains(&expected));
    // The child (the owner) reads what was left and may not leave any.
    let (status, body) = env.list(&kid, "general", "m_kid").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["can_leave"], false);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    // The other guardian reads it as well.
    let (_, body) = env.list(&admin, "general", "m_kid").await;
    assert_eq!(body["can_leave"], true);
    assert_eq!(body["items"][0]["from"], "m_mom");
}

#[tokio::test]
async fn feedback_received_reaches_the_plugin() {
    let env = setup().await;
    let admin = env.sign_in("m_admin", true).await;
    let (status, body) = env.comment(&admin, "general", "m_mom", "Well done").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().unwrap();
    let event = env.event_of(id).await.expect("event stored");
    assert_eq!(event.topic().as_str(), "feedback.received");
    assert_eq!(event.owner(), &sub("m_mom"));
    assert_eq!(event.source().as_str(), "core");
    assert!(!event.data_class().is_sensitive());
    // The payload is the feedback object, schema and all.
    assert_eq!(event.payload(), &body);
    fa_contract::validate(fa_contract::Schema::Feedback, event.payload()).unwrap();
    // Queued for that plugin alone.
    assert!(
        env.store
            .bus()
            .delivery_state(event.id().as_str(), &pid("general"))
            .await
            .unwrap()
            .is_some()
    );
    for other in ["health", "money", "home", "joint"] {
        assert!(
            env.store
                .bus()
                .delivery_state(event.id().as_str(), &pid(other))
                .await
                .unwrap()
                .is_none()
        );
    }
    // The bus delivers it through its usual filter.
    env.bus.process_due().await.unwrap();
    let (state, _, error) = env
        .store
        .bus()
        .delivery_state(event.id().as_str(), &pid("general"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(state, fa_store::DeliveryState::Delivered),
        "{state:?} {error:?}"
    );
}

#[tokio::test]
async fn a_sensitive_plugins_event_and_notice_carry_no_text() {
    let env = setup().await;
    let (mom, admin) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
    );
    // Money is Private to other adults until the owner shares it.
    assert_eq!(
        env.comment(&admin, "money", "m_mom", "secret words")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    env.grant("m_mom", "money", "m_admin", ConsentLevel::Full)
        .await;
    let (status, body) = env.comment(&admin, "money", "m_mom", "secret words").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().unwrap();
    // The text is stored and shown to those allowed to read it...
    let (_, listed) = env.list(&mom, "money", "m_mom").await;
    assert_eq!(listed["items"][0]["text"], "secret words");
    let stored = env
        .store
        .feedback()
        .list(&pid("money"), "home", &sub("m_mom"))
        .await
        .unwrap();
    assert!(stored[0].data_class.is_sensitive());
    // ...but the event has the fact, kind and id only.
    let event = env.event_of(id).await.expect("event stored");
    assert!(!event.data_class().is_sensitive());
    assert_eq!(event.payload()["id"], id);
    assert_eq!(event.payload()["kind"], "comment");
    assert_eq!(event.payload()["from"], "m_admin");
    assert!(event.payload().get("text").is_none());
    assert!(!event.payload().to_string().contains("secret"));
    // The notice is generic too.
    let inbox = env.inbox("m_mom").await;
    assert!(
        inbox
            .iter()
            .any(|i| i.title == format!("New comment on your {NAME}"))
    );
    assert!(
        inbox
            .iter()
            .all(|i| !i.title.contains("secret") && !i.body.contains("secret"))
    );
    // A cheer on a money screen does not name the plugin in the feed.
    assert_eq!(
        env.cheer(&admin, "money", "m_mom").await.0,
        StatusCode::CREATED
    );
    let texts = env.feed_texts(&mom).await;
    assert!(
        texts.contains(&"admin cheered you on".to_owned()),
        "{texts:?}"
    );
}

#[tokio::test]
async fn a_household_screen_is_for_its_adults_to_read() {
    let env = setup().await;
    let (mom, gran) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_gran", true).await,
    );
    env.grant("h_home", "home", "m_gran", ConsentLevel::Full)
        .await;
    let (status, body) = env
        .send(
            "POST",
            &gran,
            "/api/plugins/home/view/home/feedback?subject=h_home",
            json!({ "kind": "cheer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = env.list(&mom, "home", "h_home").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    // Its adults get the cheer as a feed note.
    assert!(
        env.feed_texts(&mom)
            .await
            .iter()
            .any(|t| t.starts_with("gran cheered"))
    );
}
