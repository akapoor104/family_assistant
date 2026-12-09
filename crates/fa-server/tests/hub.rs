//! Hub displays end to end (WP-6.2; DESIGN_SPEC sections 2 and 8).
//!
//! The family: `h_home` holds `m_admin` (admin), `m_mom` and `m_kid`;
//! `h_gran` holds `m_gran`. The template plugin's code is installed as
//! `general` (member), `money` (member, family money) and `home` (household).
//! The display belongs to `h_home`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use fa_core::{Audience, ConsentLevel, HouseholdId, MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-04T17:00:00Z";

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
    time: Arc<Mutex<fa_core::Timestamp>>,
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
    install(data.path(), "money", "money", "member");
    install(data.path(), "home", "home", "household");

    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_mom", Role::Adult),
        ("m_kid", Role::Child),
        ("m_gran", Role::Adult),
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
        ("h_gran", &["m_gran"][..]),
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

    let time = Arc::new(Mutex::new(now));
    let clock: Clock = {
        let time = time.clone();
        Arc::new(move || *time.lock().unwrap())
    };
    let plugins = Plugins::open(store.clone(), data.path(), "America/Los_Angeles")
        .await
        .unwrap();
    plugins.scan(&clock).await;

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
        time,
        _data: data,
        _web: web,
    };
    let admin = env.sign_in("m_admin").await;
    for id in ["general", "money", "home"] {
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
        for s in ["m_admin", "m_mom", "m_kid", "m_gran", "h_home", "h_gran"] {
            let ok = if id == "home" {
                s.starts_with("h_")
            } else {
                s.starts_with("m_") && !(s == "m_kid" && id == "money")
            };
            if ok {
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
    fn now(&self) -> fa_core::Timestamp {
        *self.time.lock().unwrap()
    }

    fn advance(&self, minutes: i64) {
        let mut t = self.time.lock().unwrap();
        *t += chrono::Duration::minutes(minutes);
    }

    async fn sign_in(&self, id: &str) -> Who {
        let now = self.now();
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

    /// GET with an arbitrary cookie header (a display's, or none).
    async fn get_with(&self, cookie: Option<&str>, path: &str) -> (StatusCode, Value) {
        let mut req = self.http.get(format!("{}{path}", self.base));
        if let Some(c) = cookie {
            req = req.header("cookie", c);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    /// An admin makes a display; returns its id and enrol code.
    async fn create_display(&self, admin: &Who, household: &str) -> (String, String) {
        let (status, body) = self
            .send(
                "POST",
                admin,
                "/api/hub/displays",
                json!({ "name": "Kitchen", "household_id": household }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        (
            body["display"]["id"].as_str().unwrap().to_owned(),
            body["enrol_code"].as_str().unwrap().to_owned(),
        )
    }

    /// Redeems a code the way the display's browser does (no session, no CSRF
    /// token); answers the status and the hub cookie.
    async fn redeem(&self, code: &str) -> (StatusCode, Option<String>) {
        let resp = self
            .http
            .post(format!("{}/api/hub/enrol", self.base))
            .header("origin", &self.base)
            .json(&json!({ "code": code }))
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let cookie = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|v| v.starts_with("fa_hub="))
            .map(|v| {
                assert!(v.contains("HttpOnly"), "{v}");
                assert!(v.contains("SameSite=Strict"), "{v}");
                assert!(v.contains("Path=/"), "{v}");
                v.split(';').next().unwrap().to_owned()
            });
        (status, cookie)
    }

    /// A display of `h_home`, enrolled; returns its cookie and id.
    async fn enrolled_display(&self) -> (String, String) {
        let admin = self.sign_in("m_admin").await;
        let (id, code) = self.create_display(&admin, "h_home").await;
        let (status, cookie) = self.redeem(&code).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        (cookie.unwrap(), id)
    }

    async fn share(&self, subject: &str, plugin: &str, audience: &str, level: ConsentLevel) {
        self.store
            .consent()
            .set(
                &sub(subject),
                &pid(plugin),
                &Audience::parse(audience).unwrap(),
                level,
                &mid("m_admin"),
                self.now(),
            )
            .await
            .unwrap();
    }
}

/// Is there a card of `plugin` for `subject` on the page?
fn has(page: &Value, plugin: &str, subject: &str) -> bool {
    page["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["plugin"] == plugin && c["subject"] == subject)
}

#[tokio::test(flavor = "multi_thread")]
async fn enrol_then_the_page_shows_the_household() {
    let env = setup().await;
    let admin = env.sign_in("m_admin").await;
    let (id, code) = env.create_display(&admin, "h_home").await;
    // Not usable before the code is redeemed.
    assert_eq!(
        env.get_with(None, "/api/hub").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, cookie) = env.redeem(&code).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let cookie = cookie.unwrap();
    let (status, page) = env.get_with(Some(&cookie), "/api/hub").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["household"]["id"], "h_home");
    assert_eq!(page["display"]["id"], id);
    // The server clock, in the family's zone (17:00 UTC is 09:00 in winter).
    assert!(
        page["now"]
            .as_str()
            .unwrap()
            .starts_with("2027-01-04T09:00:00-08:00")
    );
    // The code works once.
    assert_eq!(env.redeem(&code).await.0, StatusCode::NOT_FOUND);
    // The admin sees the display as enrolled, and never a secret.
    let (_, list) = env
        .send("GET", &admin, "/api/hub/displays", json!({}))
        .await;
    assert_eq!(list["displays"][0]["state"], "enrolled");
    assert!(!list.to_string().contains(&code));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_or_unknown_code_is_refused() {
    let env = setup().await;
    let admin = env.sign_in("m_admin").await;
    let (_, code) = env.create_display(&admin, "h_home").await;
    env.advance(11);
    let (status, cookie) = env.redeem(&code).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(cookie.is_none());
    assert_eq!(env.redeem("not-a-code").await.0, StatusCode::NOT_FOUND);
    let admin = env.sign_in("m_admin").await;
    let (_, list) = env
        .send("GET", &admin, "/api/hub/displays", json!({}))
        .await;
    assert_eq!(list["displays"][0]["state"], "expired");
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_ends_the_display_at_once() {
    let env = setup().await;
    let (cookie, id) = env.enrolled_display().await;
    assert_eq!(
        env.get_with(Some(&cookie), "/api/hub").await.0,
        StatusCode::OK
    );
    let admin = env.sign_in("m_admin").await;
    let (status, body) = env
        .send(
            "POST",
            &admin,
            &format!("/api/hub/displays/{id}/revoke"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "revoked");
    assert_eq!(
        env.get_with(Some(&cookie), "/api/hub").await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_admin_manages_displays() {
    let env = setup().await;
    let mom = env.sign_in("m_mom").await;
    let (status, _) = env
        .send(
            "POST",
            &mom,
            "/api/hub/displays",
            json!({ "name": "Kitchen", "household_id": "h_home" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        env.send("GET", &mom, "/api/hub/displays", json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let admin = env.sign_in("m_admin").await;
    let (status, _) = env
        .send(
            "POST",
            &admin,
            "/api/hub/displays",
            json!({ "name": "Kitchen", "household_id": "h_nowhere" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_display_credential_opens_nothing_else() {
    let env = setup().await;
    let (cookie, _) = env.enrolled_display().await;
    for path in [
        "/api/me",
        "/api/tasks",
        "/api/tasks/today",
        "/api/plugins",
        "/api/plugins/home/view?subject=h_home",
        "/api/plugins/home/summary?subject=h_home",
        "/api/devices",
        "/api/hub/displays",
        "/api/members",
        "/api/files/fil_x",
        "/api/stream",
        "/api/notifications",
    ] {
        let (status, _) = env.get_with(Some(&cookie), path).await;
        assert!(
            matches!(status, StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND),
            "{path}: {status}"
        );
    }
    // Nothing that changes anything, either.
    let resp = env
        .http
        .post(format!("{}/api/tasks", env.base))
        .header("cookie", &cookie)
        .header("origin", &env.base)
        .json(&json!({ "title": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // And the page refuses a member's session: it is the display's alone.
    let mom = env.sign_in("m_mom").await;
    assert_eq!(
        env.get_with(Some(&mom.cookie), "/api/hub").await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cards_follow_what_owners_share_and_never_exceed_summary() {
    let env = setup().await;
    let (cookie, _) = env.enrolled_display().await;
    for s in ["m_mom", "m_admin"] {
        // A note, so a card has something to count.
        let who = env.sign_in(s).await;
        let (status, body) = env
            .send(
                "POST",
                &who,
                &format!("/api/plugins/general/action/add_note?subject={s}"),
                json!({ "payload": { "text": "private words" } }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (_, page) = env.get_with(Some(&cookie), "/api/hub").await;
    // Own household's plugin: Summary by default. Member data: nothing unshared.
    assert!(has(&page, "home", "h_home"), "{page}");
    assert!(!has(&page, "general", "m_mom"));
    assert!(!has(&page, "general", "m_admin"));
    // The other household's data is absent unless shared with this one.
    assert!(!has(&page, "home", "h_gran"));
    assert!(!has(&page, "general", "m_gran"));
    // A plugin that is off for a subject shows nothing for it.
    assert!(!has(&page, "money", "m_kid"));

    // Summary and Full shares both give a summary card, and only that.
    env.share("m_mom", "general", "h_home", ConsentLevel::Full)
        .await;
    env.share("m_admin", "general", "h_home", ConsentLevel::Summary)
        .await;
    env.share("h_gran", "home", "h_home", ConsentLevel::Summary)
        .await;
    // Shared with a member, not with the display.
    env.share("m_gran", "general", "m_admin", ConsentLevel::Full)
        .await;
    let (_, page) = env.get_with(Some(&cookie), "/api/hub").await;
    assert!(has(&page, "general", "m_mom"), "{page}");
    assert!(has(&page, "general", "m_admin"));
    assert!(has(&page, "home", "h_gran"));
    assert!(!has(&page, "general", "m_gran"));
    for c in page["cards"].as_array().unwrap() {
        assert!(c["card"]["status"].is_string(), "{c}");
        assert!(
            c["card"].get("screen").is_none() && c["card"].get("view").is_none(),
            "{c}"
        );
    }
    assert!(!page.to_string().contains("private words"));

    // Withdrawn again: gone on the next refresh.
    env.share("m_mom", "general", "h_home", ConsentLevel::Private)
        .await;
    let (_, page) = env.get_with(Some(&cookie), "/api/hub").await;
    assert!(!has(&page, "general", "m_mom"));
}

#[tokio::test(flavor = "multi_thread")]
async fn money_shows_status_words_only() {
    let env = setup().await;
    let (cookie, _) = env.enrolled_display().await;
    let who = env.sign_in("m_mom").await;
    for _ in 0..2 {
        env.send(
            "POST",
            &who,
            "/api/plugins/money/action/add_note?subject=m_mom",
            json!({ "payload": { "text": "rent 1500" } }),
        )
        .await;
    }
    // Private by default: absent.
    let (_, page) = env.get_with(Some(&cookie), "/api/hub").await;
    assert!(!has(&page, "money", "m_mom"));
    env.share("m_mom", "money", "h_home", ConsentLevel::Full)
        .await;
    let (_, page) = env.get_with(Some(&cookie), "/api/hub").await;
    let card = page["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["plugin"] == "money")
        .expect("money card");
    let mut keys: Vec<&String> = card["card"].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["headline", "status"], "{card}");
    assert!(
        [
            "On track",
            "Needs a look",
            "Needs attention now",
            "Nothing to show"
        ]
        .contains(&card["card"]["headline"].as_str().unwrap())
    );
    assert!(!page.to_string().contains("1500"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tasks_are_todays_and_sensitive_ones_are_generic() {
    let env = setup().await;
    let (cookie, _) = env.enrolled_display().await;
    let mom = env.sign_in("m_mom").await;
    for body in [
        json!({ "title": "Buy milk", "due": "2027-01-04" }),
        json!({ "title": "Pay the tax debt", "due": "2027-01-04", "data_class": "sensitive" }),
        json!({ "title": "Chemo appointment", "due": "2027-01-04", "data_class": "sensitive", "public_title": "Appointment" }),
        json!({ "title": "Next week", "due": "2027-01-12" }),
    ] {
        let (status, b) = env.send("POST", &mom, "/api/tasks", body).await;
        assert_eq!(status, StatusCode::CREATED, "{b}");
    }
    // A task of the other household.
    let gran = env.sign_in("m_gran").await;
    env.send(
        "POST",
        &gran,
        "/api/tasks",
        json!({ "title": "Gran's garden", "due": "2027-01-04" }),
    )
    .await;
    let (_, page) = env.get_with(Some(&cookie), "/api/hub").await;
    let titles: Vec<&str> = page["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert!(titles.contains(&"Buy milk"), "{titles:?}");
    assert!(titles.contains(&"Appointment"), "{titles:?}");
    assert!(titles.contains(&"Private reminder"), "{titles:?}");
    assert_eq!(titles.len(), 3, "{titles:?}");
    let text = page.to_string();
    for secret in ["tax debt", "Chemo", "Gran's garden", "Next week"] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn enrolling_is_rate_limited() {
    let env = setup().await;
    let mut limited = false;
    for _ in 0..200 {
        if env.redeem("nope").await.0 == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
    }
    assert!(limited, "no rate limit after 200 attempts");
}
