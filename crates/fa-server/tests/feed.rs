//! The family feed end to end (WP-6.6; DESIGN_SPEC section 7).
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

use fa_core::{
    Audience, ConsentLevel, DataClass, HouseholdId, MemberId, Mode, PluginId, Role, Subject,
};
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
    state: AppState,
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
    let app = router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let env = Env {
        base,
        store,
        http: reqwest::Client::new(),
        clock,
        notifier,
        state,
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
// Helpers for the feed.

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

impl Env {
    /// Stores a `goal.milestone.reached` event as the bus would. `false`
    /// when the bus already had that event (a redelivery).
    async fn milestone(&self, id: &str, owner: &str, plugin: &str, title: &str) -> bool {
        let event = fa_core::Event::new(
            fa_core::EventId::parse(id).unwrap(),
            fa_core::Topic::parse("goal.milestone.reached").unwrap(),
            sub(owner),
            pid(plugin),
            DataClass::Personal,
            at(),
            json!({ "plugin": plugin, "title": title }),
        )
        .unwrap();
        self.store.bus().enqueue(&event, &[], at()).await.unwrap()
    }

    /// Stores a `health.checkin.missed` event (no payload) from `plugin`
    /// about `owner`, `days` days before now.
    async fn missed(&self, id: &str, owner: &str, plugin: &str, days: i64) {
        let event = fa_core::Event::new(
            fa_core::EventId::parse(id).unwrap(),
            fa_core::Topic::parse("health.checkin.missed").unwrap(),
            sub(owner),
            pid(plugin),
            DataClass::Personal,
            at() - chrono::Duration::days(days),
            json!({}),
        )
        .unwrap();
        self.store.bus().enqueue(&event, &[], at()).await.unwrap();
    }

    /// Titles in `member`'s inbox, newest first, with their data class.
    async fn titles(&self, member: &str) -> Vec<(String, bool)> {
        self.notifier
            .list(&mid(member), false, None, 50)
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|i| (i.title, i.data_class.is_sensitive()))
            .collect()
    }

    /// The feed as `who` sees it, each item checked against the schema.
    async fn feed(&self, who: &Who) -> Vec<Value> {
        let (status, body) = self.get(who, "/api/feed?limit=100").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let entries = body["entries"].as_array().unwrap().clone();
        for e in &entries {
            fa_contract::validate(fa_contract::Schema::FeedItem, &e["item"])
                .unwrap_or_else(|err| panic!("{err}: {}", e["item"]));
        }
        entries
    }

    /// The ids of the items `who` sees, newest first.
    async fn ids(&self, who: &Who) -> Vec<String> {
        self.feed(who)
            .await
            .iter()
            .map(|e| e["item"]["id"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn texts(&self, who: &Who) -> Vec<String> {
        self.feed(who)
            .await
            .iter()
            .map(|e| e["item"]["text"].as_str().unwrap().to_owned())
            .collect()
    }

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

    async fn inbox(&self, member: &str) -> Vec<fa_notify::InboxItem> {
        self.notifier
            .list(&mid(member), false, None, 50)
            .await
            .unwrap()
            .items
    }

    async fn note(&self, who: &Who, to: &str, text: &str) -> (StatusCode, Value) {
        self.send(
            "POST",
            who,
            "/api/feed/notes",
            json!({ "to": to, "text": text }),
        )
        .await
    }

    async fn ask(&self, who: &Who, to: &str, plugin: &str, level: &str) -> (StatusCode, Value) {
        self.send(
            "POST",
            who,
            "/api/feed/asks",
            json!({ "to": to, "plugin": plugin, "level": level }),
        )
        .await
    }

    async fn answer(&self, who: &Who, id: &str, verb: &str) -> (StatusCode, Value) {
        self.send(
            "POST",
            who,
            &format!("/api/feed/asks/{id}/{verb}"),
            json!({}),
        )
        .await
    }

    async fn explicit(&self, owner: &str, plugin: &str, audience: &str) -> Option<ConsentLevel> {
        self.store
            .consent()
            .for_plugin(&sub(owner), &pid(plugin))
            .await
            .unwrap()
            .into_iter()
            .find(|g| g.audience.to_string() == audience)
            .map(|g| g.level)
    }
}

// ---------------------------------------------------------------------
// Milestones

#[tokio::test]
async fn milestone_follows_the_owners_current_level() {
    let env = setup().await;
    let (mom, admin, gran, gramps, kid) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
        env.sign_in("m_kid", true).await,
    );
    assert!(
        env.milestone("evt_M1", "m_mom", "general", "Typing milestone")
            .await
    );

    // The owner, a household adult (Full by default) and grandparents
    // (Summary by default) see it; so does a child viewer.
    for who in [&mom, &admin, &gran, &gramps, &kid] {
        assert_eq!(env.texts(who).await, ["Typing milestone"]);
    }
    let e = &env.feed(&gran).await[0];
    assert_eq!(e["item"]["kind"], "milestone");
    assert_eq!(e["item"]["from"], "m_mom");
    assert_eq!(e["item"]["to"], "family");
    assert_eq!(e["item"]["plugin"], "general");
    assert_eq!(e["from_name"], "mom");

    // Private hides it from that viewer only, and the old item follows.
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Private)
        .await;
    assert!(env.ids(&gran).await.is_empty());
    assert_eq!(env.ids(&gramps).await.len(), 1);
    // Summary and Full show it again; lowering hides it again.
    for level in [ConsentLevel::Summary, ConsentLevel::Full] {
        env.grant("m_mom", "general", "m_gran", level).await;
        assert_eq!(env.ids(&gran).await.len(), 1);
    }
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Private)
        .await;
    assert!(env.ids(&gran).await.is_empty());
    // The owner always sees it.
    assert_eq!(env.ids(&mom).await.len(), 1);

    // Turning the plugin off for the owner shows nothing, to anyone.
    env.store
        .enablement()
        .disable(&pid("general"), &sub("m_mom"))
        .await
        .unwrap();
    for who in [&mom, &admin, &gramps] {
        assert!(env.ids(who).await.is_empty());
    }
}

#[tokio::test]
async fn a_childs_milestones_are_always_for_its_guardians() {
    let env = setup().await;
    let (mom, admin, gran, gramps) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
    );
    env.milestone("evt_K1", "m_kid", "general", "Typing milestone")
        .await;
    for who in [&mom, &admin, &gran, &gramps] {
        assert_eq!(env.ids(who).await.len(), 1);
    }
    // The child cannot hide it from a guardian, only from others.
    env.grant("m_kid", "general", "everyone", ConsentLevel::Private)
        .await;
    env.grant("m_kid", "general", "m_gramps", ConsentLevel::Private)
        .await;
    assert_eq!(env.ids(&mom).await.len(), 1);
    assert_eq!(env.ids(&admin).await.len(), 1);
    assert!(env.ids(&gramps).await.is_empty());
}

#[tokio::test]
async fn a_sensitive_plugins_milestone_has_generic_text() {
    let env = setup().await;
    let (mom, admin, gran) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_gran", true).await,
    );
    env.milestone("evt_H1", "m_mom", "health", "Blood pressure target met")
        .await;
    env.milestone("evt_H2", "m_mom", "money", "Debt cleared: 12,000")
        .await;
    // Health and money are Private to others by default.
    assert!(env.ids(&admin).await.is_empty());
    assert!(env.ids(&gran).await.is_empty());
    env.grant("m_mom", "health", "m_admin", ConsentLevel::Summary)
        .await;
    env.grant("m_mom", "money", "m_admin", ConsentLevel::Full)
        .await;
    assert_eq!(
        env.texts(&admin).await,
        ["Reached a money milestone", "Reached a health milestone"]
    );
    assert_eq!(env.texts(&mom).await.len(), 2);
    for who in [&mom, &admin] {
        let raw = serde_json::to_string(&env.feed(who).await).unwrap();
        assert!(!raw.contains("Blood") && !raw.contains("12,000"), "{raw}");
    }
    // Nothing of the title is stored.
    for row in env.store.feed().page(None, 10).await.unwrap() {
        assert!(row.data_class.is_sensitive());
        assert_eq!(row.text, "");
    }
}

#[tokio::test]
async fn a_redelivered_event_makes_one_item() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", true).await;
    assert!(
        env.milestone("evt_R1", "m_mom", "general", "Typing milestone")
            .await
    );
    assert_eq!(env.ids(&mom).await.len(), 1);
    // The bus keeps one copy however often it is published again.
    assert!(
        !env.milestone("evt_R1", "m_mom", "general", "Typing milestone")
            .await
    );
    assert_eq!(env.ids(&mom).await.len(), 1);
    assert_eq!(env.store.feed().page(None, 10).await.unwrap().len(), 1);
    // Looking again changes nothing, and the next event adds one.
    assert_eq!(env.ids(&mom).await.len(), 1);
    env.milestone("evt_R2", "m_mom", "general", "Reading milestone")
        .await;
    assert_eq!(env.ids(&mom).await.len(), 2);
}

// ---------------------------------------------------------------------
// Cheers

#[tokio::test]
async fn a_cheer_is_one_per_member_can_be_undone_and_tells_the_owner() {
    let env = setup().await;
    let (gran, gramps) = (
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
    );
    env.milestone("evt_C1", "m_mom", "general", "Typing milestone")
        .await;
    let id = env.ids(&gran).await.remove(0);
    let path = format!("/api/feed/{id}/cheer");

    let (status, body) = env.send("POST", &gran, &path, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["item"]["reactions"],
        json!([{ "by": "m_gran", "kind": "cheer" }])
    );
    assert_eq!(body["cheered_by_me"], true);
    // Again: still one cheer, still one notice.
    let (_, body) = env.send("POST", &gran, &path, json!({})).await;
    assert_eq!(body["item"]["reactions"].as_array().unwrap().len(), 1);
    let inbox = env.inbox("m_mom").await;
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].title, "gran cheered you on");
    assert!(!inbox[0].body.contains("Typing"));
    // Others see the cheer; undo takes it away.
    let seen = env.feed(&gramps).await;
    assert_eq!(seen[0]["item"]["reactions"].as_array().unwrap().len(), 1);
    assert_eq!(seen[0]["cheered_by_me"], false);
    let (status, body) = env.send("DELETE", &gran, &path, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["item"]["reactions"].as_array().unwrap().is_empty());
    // Someone who cannot see the item cannot cheer it.
    env.grant("m_mom", "general", "m_gramps", ConsentLevel::Private)
        .await;
    let (status, _) = env.send("POST", &gramps, &path, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------
// Notes

#[tokio::test]
async fn notes_reach_recipients_and_a_childs_guardians_only() {
    let env = setup().await;
    let (mom, admin, kid, gran, gramps) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_kid", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
    );
    // A note to a child: sender, child and both guardians; not the other
    // grandparent.
    let (status, body) = env.note(&gran, "m_kid", "Well done on the piano").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for who in [&gran, &kid, &mom, &admin] {
        assert_eq!(env.texts(who).await, ["Well done on the piano"]);
    }
    assert!(env.ids(&gramps).await.is_empty());
    let inbox = env.inbox("m_kid").await;
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].title, "New note from gran");
    assert!(!inbox[0].body.contains("piano"));
    assert!(env.inbox("m_gramps").await.is_empty());
    let row = &env.store.feed().page(None, 1).await.unwrap()[0];
    assert!(!row.data_class.is_sensitive());

    // A note from the child to a grandparent: its guardians read it too.
    let (status, _) = env.note(&kid, "m_gran", "Thank you").await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(env.texts(&mom).await.contains(&"Thank you".to_owned()));
    assert!(env.texts(&admin).await.contains(&"Thank you".to_owned()));
    assert!(!env.texts(&gramps).await.contains(&"Thank you".to_owned()));

    // A note to a household: its members, not the others.
    env.note(&mom, "h_gran", "Dinner on Sunday").await;
    for who in [&gran, &gramps, &mom] {
        assert!(
            env.texts(who)
                .await
                .contains(&"Dinner on Sunday".to_owned())
        );
    }
    for who in [&admin, &kid] {
        assert!(
            !env.texts(who)
                .await
                .contains(&"Dinner on Sunday".to_owned())
        );
    }
    // A note to the family: everyone.
    env.note(&gramps, "family", "Happy new year").await;
    for who in [&mom, &admin, &kid, &gran, &gramps] {
        assert!(env.texts(who).await.contains(&"Happy new year".to_owned()));
    }
    // A note between adults stays between them.
    env.note(&mom, "m_gran", "Private plan").await;
    for who in [&gramps, &admin, &kid] {
        assert!(!env.texts(who).await.contains(&"Private plan".to_owned()));
    }
}

#[tokio::test]
async fn notes_are_checked() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", true).await;
    // The composer's recipients: everyone else, and the households.
    let (status, body) = env.get(&mom, "/api/feed/people").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["members"].as_array().unwrap().len(), 4);
    assert_eq!(body["households"].as_array().unwrap().len(), 2);
    assert_eq!(
        env.note(&mom, "m_gran", "").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        env.note(&mom, "m_gran", "   ").await.0,
        StatusCode::BAD_REQUEST
    );
    let long = "x".repeat(1001);
    assert_eq!(
        env.note(&mom, "m_gran", &long).await.0,
        StatusCode::BAD_REQUEST
    );
    let ok = "x".repeat(1000);
    assert_eq!(env.note(&mom, "m_gran", &ok).await.0, StatusCode::CREATED);
    assert_eq!(
        env.note(&mom, "m_mom", "me").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        env.note(&mom, "someone@example.org", "hi").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        env.note(&mom, "m_nobody", "hi").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.note(&mom, "h_nowhere", "hi").await.0,
        StatusCode::NOT_FOUND
    );
    // A state-changing request needs the cross-site token.
    let resp = env
        .http
        .post(format!("{}/api/feed/notes", env.base))
        .header("cookie", &mom.cookie)
        .header("origin", &env.base)
        .json(&json!({ "to": "family", "text": "hi" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // And the feed needs a session.
    let resp = env
        .http
        .get(format!("{}/api/feed", env.base))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------
// Ask to see

#[tokio::test]
async fn approving_sets_the_level_and_declining_does_not() {
    let env = setup().await;
    let (mom, admin, gran, gramps) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
    );
    let (status, body) = env.ask(&gramps, "m_mom", "general", "full").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["item"]["kind"], "ask_to_see");
    assert_eq!(body["item"]["state"], "pending");
    assert_eq!(body["item"]["plugin"], "general");
    assert_eq!(body["item"]["level"], "full");
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    // The same request again is the same item, with no second notice.
    let (status, again) = env.ask(&gramps, "m_mom", "general", "full").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["item"]["id"], id.as_str());
    let inbox = env.inbox("m_mom").await;
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].title, "gramps asked to see more");

    // Only the asker and the owner see it; nothing changed yet.
    assert_eq!(env.ids(&mom).await, std::slice::from_ref(&id));
    assert_eq!(env.ids(&gramps).await, std::slice::from_ref(&id));
    assert!(env.ids(&gran).await.is_empty());
    assert!(env.ids(&admin).await.is_empty());
    assert_eq!(env.feed(&mom).await[0]["can_decide"], true);
    assert_eq!(env.feed(&gramps).await[0]["can_decide"], false);
    assert_eq!(env.explicit("m_mom", "general", "m_gramps").await, None);

    // Not the asker, not another member: `404`.
    for who in [&gramps, &gran, &admin] {
        assert_eq!(
            env.answer(who, &id, "approve").await.0,
            StatusCode::NOT_FOUND
        );
    }
    // Without a recent Google sign-in, no change to sharing.
    let mom_pin = env.sign_in("m_mom", false).await;
    assert_eq!(
        env.answer(&mom_pin, &id, "approve").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(env.explicit("m_mom", "general", "m_gramps").await, None);

    let (status, body) = env.answer(&mom, &id, "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["item"]["state"], "approved");
    assert_eq!(
        env.explicit("m_mom", "general", "m_gramps").await,
        Some(ConsentLevel::Full)
    );
    let audit = env
        .store
        .audit()
        .for_subject(&sub("m_mom"), None, 1)
        .await
        .unwrap();
    assert_eq!(audit[0].action, "sharing_changed");
    assert_eq!(
        env.inbox("m_gramps").await[0].title,
        "mom approved your request"
    );
    // Answered once.
    assert_eq!(
        env.answer(&mom, &id, "decline").await.0,
        StatusCode::CONFLICT
    );

    // Declining changes nothing.
    let (_, body) = env.ask(&gran, "m_mom", "general", "full").await;
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    let (status, body) = env.answer(&mom, &id, "decline").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["item"]["state"], "declined");
    assert_eq!(env.explicit("m_mom", "general", "m_gran").await, None);
    assert_eq!(
        env.inbox("m_gran").await[0].title,
        "mom declined your request"
    );
    assert_eq!(
        env.answer(&mom, &id, "approve").await.0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn approving_never_lowers_a_level() {
    let env = setup().await;
    let (mom, gran) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_gran", true).await,
    );
    let (_, body) = env.ask(&gran, "m_mom", "general", "full").await;
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    // Full is set some other way before the answer: approving keeps it.
    env.grant("m_mom", "general", "m_gran", ConsentLevel::Full)
        .await;
    assert_eq!(env.answer(&mom, &id, "approve").await.0, StatusCode::OK);
    assert_eq!(
        env.explicit("m_mom", "general", "m_gran").await,
        Some(ConsentLevel::Full)
    );
    // Asking for what one already has is refused.
    let (status, _) = env.ask(&gran, "m_mom", "general", "summary").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_child_cannot_ask_for_more_than_a_money_summary() {
    let env = setup().await;
    let (mom, kid) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_kid", true).await,
    );
    let (status, body) = env.ask(&kid, "m_mom", "money", "full").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "fixed_rule");
    assert!(env.ids(&mom).await.is_empty());
    // A Summary of money may be asked for; approving it sets Summary.
    let (status, body) = env.ask(&kid, "m_mom", "money", "summary").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    assert_eq!(env.answer(&mom, &id, "approve").await.0, StatusCode::OK);
    assert_eq!(
        env.explicit("m_mom", "money", "m_kid").await,
        Some(ConsentLevel::Summary)
    );
}

#[tokio::test]
async fn a_request_about_a_child_goes_to_its_guardians() {
    let env = setup().await;
    let (mom, admin, gran, gramps, kid) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_admin", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
        env.sign_in("m_kid", true).await,
    );
    let (status, body) = env.ask(&gramps, "m_kid", "general", "full").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    // The child does not decide; both guardians see and may answer.
    assert!(env.ids(&kid).await.is_empty());
    assert!(env.ids(&gran).await.is_empty());
    assert_eq!(
        env.answer(&kid, &id, "approve").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(env.ids(&mom).await, std::slice::from_ref(&id));
    assert_eq!(env.ids(&admin).await, std::slice::from_ref(&id));
    assert_eq!(env.answer(&admin, &id, "approve").await.0, StatusCode::OK);
    assert_eq!(
        env.explicit("m_kid", "general", "m_gramps").await,
        Some(ConsentLevel::Full)
    );

    // A child's own request is visible to its guardians.
    let (_, body) = env.ask(&kid, "m_gran", "general", "full").await;
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    assert_eq!(env.ids(&mom).await[0], id);
    assert_eq!(env.ids(&admin).await[0], id);
    assert_eq!(env.feed(&mom).await[0]["can_decide"], false);
    assert!(!env.ids(&gramps).await.contains(&id));
}

#[tokio::test]
async fn a_household_plugin_request_goes_to_the_households_adults() {
    let env = setup().await;
    let (mom, gran, gramps) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_gran", true).await,
        env.sign_in("m_gramps", true).await,
    );
    let (status, body) = env.ask(&mom, "h_gran", "home", "summary").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["item"]["id"].as_str().unwrap().to_owned();
    assert_eq!(env.ids(&gran).await, std::slice::from_ref(&id));
    assert_eq!(env.inbox("m_gran").await.len(), 1);
    assert_eq!(env.inbox("m_gramps").await.len(), 1);
    assert_eq!(env.answer(&gramps, &id, "approve").await.0, StatusCode::OK);
    assert_eq!(
        env.explicit("h_gran", "home", "m_mom").await,
        Some(ConsentLevel::Summary)
    );
    // A member plugin cannot be asked of a household, nor a household
    // plugin of a member; one's own household is not asked.
    for (to, plugin, level) in [
        ("h_gran", "general", "full"),
        ("m_gran", "home", "full"),
        ("h_home", "home", "full"),
        ("m_mom", "general", "full"),
        ("m_gran", "general", "private"),
    ] {
        assert_eq!(
            env.ask(&mom, to, plugin, level).await.0,
            StatusCode::BAD_REQUEST,
            "{to} {plugin} {level}"
        );
    }
}

#[tokio::test]
async fn a_request_does_not_show_whether_the_owner_uses_the_plugin() {
    let env = setup().await;
    let admin = env.sign_in("m_admin", true).await;
    // gran uses health; gramps does not.
    env.store
        .enablement()
        .disable(&pid("health"), &sub("m_gramps"))
        .await
        .unwrap();
    let (s1, b1) = env.ask(&admin, "m_gran", "health", "summary").await;
    let (s2, b2) = env.ask(&admin, "m_gramps", "health", "summary").await;
    assert_eq!((s1, s2), (StatusCode::CREATED, StatusCode::CREATED));
    let keys = |v: &Value| {
        let mut k: Vec<_> = v["item"].as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&b1), keys(&b2));
    assert_eq!(b1["item"]["text"], b2["item"]["text"]);
    assert_eq!(b1["item"]["state"], b2["item"]["state"]);
    // A plugin that is not available to the family is `404` for everyone.
    for to in ["m_gran", "m_gramps"] {
        assert_eq!(
            env.ask(&admin, to, "ghost", "summary").await.0,
            StatusCode::NOT_FOUND
        );
    }
    env.store
        .enablement()
        .make_unavailable(&pid("general"))
        .await
        .unwrap();
    assert_eq!(
        env.ask(&admin, "m_gran", "general", "full").await.0,
        StatusCode::NOT_FOUND
    );
}

// ---------------------------------------------------------------------
// Discovery

#[tokio::test]
async fn discovery_shows_use_without_data_and_only_when_chosen() {
    let env = setup().await;
    let (mom, gramps, kid) = (
        env.sign_in("m_mom", true).await,
        env.sign_in("m_gramps", true).await,
        env.sign_in("m_kid", true).await,
    );
    let users = |body: &Value, plugin: &str| -> Vec<String> {
        body["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == plugin)
            .unwrap()["users"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // Any member browses what is available; nobody is listed by default.
    let (status, body) = env.get(&gramps, "/api/feed/discovery").await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = body["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["general", "health", "home", "joint", "money"]);
    assert!(users(&body, "health").is_empty());
    let (_, body) = env.get(&kid, "/api/feed/discovery").await;
    assert_eq!(body["plugins"].as_array().unwrap().len(), 5);

    // Mom says the family may see she uses health; it is Private to gramps.
    let put = |on: bool| json!({ "discoverable": on });
    let (status, _) = env
        .send("PUT", &mom, "/api/feed/discovery/health", put(true))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = env.get(&gramps, "/api/feed/discovery").await;
    assert_eq!(users(&body, "health"), ["mom"]);
    assert!(users(&body, "general").is_empty());
    let health = body["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "health")
        .unwrap()
        .clone();
    assert_eq!(health["users"][0], json!({ "id": "m_mom", "name": "mom" }));
    let (_, own) = env.get(&mom, "/api/feed/discovery").await;
    let mine = own["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "health")
        .unwrap();
    assert_eq!(mine["discoverable"], true);
    assert!(mine["users"].as_array().unwrap().is_empty());

    // Off again.
    env.send("PUT", &mom, "/api/feed/discovery/health", put(false))
        .await;
    let (_, body) = env.get(&gramps, "/api/feed/discovery").await;
    assert!(users(&body, "health").is_empty());

    // Turning the plugin off removes it, and it does not come back by itself.
    env.send("PUT", &mom, "/api/feed/discovery/health", put(true))
        .await;
    env.store
        .enablement()
        .disable(&pid("health"), &sub("m_mom"))
        .await
        .unwrap();
    let (_, body) = env.get(&gramps, "/api/feed/discovery").await;
    assert!(users(&body, "health").is_empty());
    env.store
        .enablement()
        .enable(&pid("health"), &sub("m_mom"), &mid("m_admin"), at())
        .await
        .unwrap();
    let (_, body) = env.get(&gramps, "/api/feed/discovery").await;
    assert!(users(&body, "health").is_empty());

    // Not on, a child, or not available: refused.
    env.store
        .enablement()
        .disable(&pid("general"), &sub("m_mom"))
        .await
        .unwrap();
    let (status, _) = env
        .send("PUT", &mom, "/api/feed/discovery/general", put(true))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = env
        .send("PUT", &kid, "/api/feed/discovery/general", put(true))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = env
        .send("PUT", &mom, "/api/feed/discovery/ghost", put(true))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------
// Missed check-ins (DECISIONS 556): told to whoever sees the plugin.

#[tokio::test]
async fn a_missed_check_in_is_told_to_those_who_see_the_plugin_once() {
    let env = setup().await;
    env.missed("evt_C1", "m_mom", "health", 0).await;
    // Health is Private to others by default: nobody is told.
    assert_eq!(
        fa_server::checkins::announce_missed(&env.state)
            .await
            .unwrap(),
        0
    );
    for m in ["m_admin", "m_gran", "m_kid", "m_mom"] {
        assert!(env.titles(m).await.is_empty(), "{m}");
    }

    env.grant("m_mom", "health", "m_admin", ConsentLevel::Summary)
        .await;
    env.missed("evt_C2", "m_mom", "health", 0).await;
    assert_eq!(
        fa_server::checkins::announce_missed(&env.state)
            .await
            .unwrap(),
        1
    );
    // The member's name, nothing of the habit; sensitive, so outside the
    // server it goes only under a generic title.
    assert_eq!(
        env.titles("m_admin").await,
        [("mom has not checked in for a few days".to_owned(), true)]
    );
    for m in ["m_gran", "m_gramps", "m_kid", "m_mom"] {
        assert!(env.titles(m).await.is_empty(), "{m}");
    }
    // Seen once: a second round tells nobody again.
    assert_eq!(
        fa_server::checkins::announce_missed(&env.state)
            .await
            .unwrap(),
        0
    );
    assert_eq!(env.titles("m_admin").await.len(), 1);
}

#[tokio::test]
async fn an_old_or_unknown_missed_check_in_tells_nobody() {
    let env = setup().await;
    env.grant("m_mom", "health", "m_admin", ConsentLevel::Full)
        .await;
    // Three days old: stale after an outage.
    env.missed("evt_C3", "m_mom", "health", 3).await;
    // A plugin that is not installed.
    env.missed("evt_C4", "m_mom", "nope", 0).await;
    // The plugin turned off for the owner: Off for everyone.
    env.store
        .enablement()
        .disable(&pid("health"), &sub("m_mom"))
        .await
        .unwrap();
    env.missed("evt_C5", "m_mom", "health", 0).await;
    assert_eq!(
        fa_server::checkins::announce_missed(&env.state)
            .await
            .unwrap(),
        0
    );
    assert!(env.titles("m_admin").await.is_empty());
}
