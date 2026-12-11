//! The Reviewer end to end (WP-6.1): reviews assembled from plugins' `report`
//! exports, with consent decided by the server only.
//!
//! The family: `h_home` holds the parents `m_admin` (an admin) and `m_mom`
//! and their child `m_kid` (both parents are guardians); `h_gran` holds the
//! grandparents `m_gran` and `m_gramps`. One test plugin (`tests/review_plugin`)
//! is installed under several ids: `general` (family `growth`), `money`
//! (family `money`), `home` (a household plugin) and three that misbehave
//! for `m_mom`: `flaky` (the call fails), `badsec` (an invalid section) and
//! `blank` (an empty section).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use fa_core::{DataClass, HouseholdId, MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, PutOptions, RecordScope, Store, Visibility};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-04T05:00:00Z";
const SUBJECTS: [&str; 7] = [
    "m_admin", "m_mom", "m_kid", "m_gran", "m_gramps", "h_home", "h_gran",
];
const PLUGINS: [&str; 6] = ["general", "money", "home", "flaky", "badsec", "blank"];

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

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/review_plugin")
}

fn plugin_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            &fixture_dir().join("Cargo.toml"),
            "fa-server-review",
            "fa_server_review_fixture.wasm",
        )
    })
}

/// Installs the review plugin's code under `id` with the given family and scope.
fn install(data: &Path, id: &str, family: &str, scope: &str) {
    let manifest = std::fs::read_to_string(fixture_dir().join("manifest.toml"))
        .unwrap()
        .replace(
            "id          = \"reviewed\"",
            &format!("id          = \"{id}\""),
        )
        .replace(
            "family      = \"growth\"",
            &format!("family      = \"{family}\""),
        )
        .replace(
            "scope       = \"member\"",
            &format!("scope       = \"{scope}\""),
        );
    let dir = data.join("plugins").join(id).join("0.1.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(plugin_wasm(), dir.join("plugin.wasm")).unwrap();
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

/// Is the plugin on for the subject?
fn on(plugin: &str, subject: &str) -> bool {
    match plugin {
        "home" => subject.starts_with("h_"),
        "money" => subject.starts_with("m_") && subject != "m_kid",
        _ => subject.starts_with("m_"),
    }
}

struct Env {
    base: String,
    store: Store,
    http: reqwest::Client,
    clock: Clock,
    notifier: fa_notify::Notifier,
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
    for id in ["flaky", "badsec", "blank"] {
        install(data.path(), id, "growth", "member");
    }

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
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let env = Env {
        base,
        store,
        http: reqwest::Client::new(),
        clock,
        notifier,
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

    async fn share(
        &self,
        who: &Who,
        plugin: &str,
        subject: &str,
        audience: &str,
        level: &str,
    ) -> (StatusCode, Value) {
        self.send(
            "PUT",
            who,
            &format!("/api/sharing/{plugin}"),
            json!({ "subject": subject, "audience": audience, "level": level }),
        )
        .await
    }

    /// The newest audit entry about `subject`.
    async fn last_audit(&self, subject: &str) -> Option<fa_store::AuditEntry> {
        self.store
            .audit()
            .for_subject(&sub(subject), None, 1)
            .await
            .unwrap()
            .pop()
    }
}

// ---------------------------------------------------------------------

fn find<'a>(review: &'a Value, plugin: &str, subject: &str) -> Option<&'a Value> {
    review["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["plugin"] == plugin && e["subject"] == subject)
}

fn has_plugin(review: &Value, plugin: &str) -> bool {
    review["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["plugin"] == plugin)
}

/// Makes `flaky`, `badsec` and `blank` misbehave for `m_mom`.
async fn break_plugins(env: &Env) {
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (plugin, mode) in [
        ("flaky", "error"),
        ("badsec", "invalid"),
        ("blank", "empty"),
    ] {
        env.store
            .records()
            .put(
                &RecordScope {
                    plugin: pid(plugin),
                    subject: sub("m_mom"),
                    visibility: Visibility::Owner,
                },
                "cfg",
                "mode",
                &json!({ "mode": mode }),
                PutOptions {
                    data_class: DataClass::Personal,
                    private: false,
                    schema: 1,
                },
                now,
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn own_review_has_full_sections_and_skips_what_fails() {
    let env = setup().await;
    break_plugins(&env).await;
    let mom = env.sign_in("m_mom", false).await;
    let (status, review) = env.get(&mom, "/api/reviews?period=2026-12").await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["period"], "2026-12");
    assert_eq!(review["label"], "December 2026");
    assert_eq!(review["subject"], "m_mom");

    assert_eq!(find(&review, "general", "m_mom").unwrap()["level"], "full");
    let section = &find(&review, "general", "m_mom").unwrap()["section"];
    assert_eq!(section["title"], "Reviewed");
    assert_eq!(section["highlights"][0], "Highlight for m_mom in 2026-12");
    assert_eq!(section["numbers"][0]["label"], "Entries");
    assert_eq!(section["next_steps"][0], "Plan the next one");
    // Her own money plugin, and the household plugin of a household she is an adult of.
    assert!(find(&review, "money", "m_mom").unwrap()["section"].is_object());
    assert!(find(&review, "home", "h_home").unwrap()["section"].is_object());
    // The failing, invalid and empty ones are left out; the review still came.
    for p in ["flaky", "badsec", "blank"] {
        assert!(!has_plugin(&review, p), "{p}");
    }
    // Nothing about someone else, and no audit entry for her own data.
    assert!(
        review["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["subject"] == "m_mom" || e["subject"] == "h_home")
    );
    assert!(env.last_audit("m_mom").await.is_none());
    // Quarters and years work too, and the current month.
    for p in ["2026-Q4", "2026", "2027-01"] {
        let (status, r) = env.get(&mom, &format!("/api/reviews?period={p}")).await;
        assert_eq!(status, StatusCode::OK, "{p}");
        assert_eq!(r["subject"], "m_mom");
        assert!(has_plugin(&r, "general"));
    }
}

#[tokio::test]
async fn someone_elses_review_follows_their_sharing() {
    let env = setup().await;
    let gran = env.sign_in("m_gran", false).await;
    let mom_g = env.sign_in("m_mom", true).await;

    // Default for a grandparent: mom's general plugin at Summary, money private.
    let (status, review) = env
        .get(&gran, "/api/reviews?period=2026-12&subject=m_mom")
        .await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["subject_name"], "mom");
    let general = find(&review, "general", "m_mom").unwrap();
    assert_eq!(general["level"], "summary");
    assert!(general.get("section").is_none());
    assert_eq!(general["summary"]["headline"], "Doing fine");
    // Private: nothing, not even the plugin's name.
    assert!(!has_plugin(&review, "money"));
    assert!(!review.to_string().contains("Highlight for"));
    // A Summary view is not audited.
    assert!(env.last_audit("m_mom").await.is_none());

    // Mom shares general in full with her: the section, and an audit entry.
    let (status, _) = env
        .share(&mom_g, "general", "m_mom", "m_gran", "full")
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, review) = env
        .get(&gran, "/api/reviews?period=2026-12&subject=m_mom")
        .await;
    let general = find(&review, "general", "m_mom").unwrap();
    assert_eq!(general["level"], "full");
    assert_eq!(
        general["section"]["highlights"][0],
        "Highlight for m_mom in 2026-12"
    );
    let audit = env.last_audit("m_mom").await.unwrap();
    assert_eq!(audit.action.as_str(), "view");
    assert_eq!(audit.detail, "review 2026-12");
    assert_eq!(audit.actor, Some(mid("m_gran")));
    assert_eq!(audit.plugin.as_deref(), Some("general"));

    // Money at Summary: the card only; at Private again: gone.
    env.share(&mom_g, "money", "m_mom", "m_gran", "summary")
        .await;
    let (_, review) = env
        .get(&gran, "/api/reviews?period=2026-12&subject=m_mom")
        .await;
    let money = find(&review, "money", "m_mom").unwrap();
    assert_eq!(money["level"], "summary");
    assert!(money.get("section").is_none());
    env.share(&mom_g, "money", "m_mom", "m_gran", "private")
        .await;
    let (_, review) = env
        .get(&gran, "/api/reviews?period=2026-12&subject=m_mom")
        .await;
    assert!(!has_plugin(&review, "money"));

    // Unknown members are 404, a malformed id too.
    for s in ["m_nobody", "nonsense"] {
        let (status, _) = env
            .get(&gran, &format!("/api/reviews?period=2026-12&subject={s}"))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{s}");
    }
}

#[tokio::test]
async fn a_guardian_sees_the_childs_review_in_full_and_it_is_audited() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", false).await;
    let (status, review) = env
        .get(&mom, "/api/reviews?period=2026-Q4&subject=m_kid")
        .await;
    assert_eq!(status, StatusCode::OK, "{review}");
    let general = find(&review, "general", "m_kid").unwrap();
    assert_eq!(general["level"], "full");
    assert_eq!(
        general["section"]["highlights"][0],
        "Highlight for m_kid in 2026-Q4"
    );
    // The child has no money plugin at all.
    assert!(!has_plugin(&review, "money"));
    let audit = env.last_audit("m_kid").await.unwrap();
    assert_eq!(audit.via.as_deref(), Some("guardian"));
    assert_eq!(audit.detail, "review 2026-Q4");
}

#[tokio::test]
async fn a_child_never_gets_money_above_status_words() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", true).await;
    // Mom shares her money plugin in full with everyone.
    let (status, _) = env.share(&mom, "money", "m_mom", "everyone", "full").await;
    assert_eq!(status, StatusCode::OK);
    env.share(&mom, "general", "m_mom", "everyone", "full")
        .await;

    let kid = env.sign_in("m_kid", false).await;
    let (_, review) = env
        .get(&kid, "/api/reviews?period=2026-12&subject=m_mom")
        .await;
    let money = find(&review, "money", "m_mom").unwrap();
    assert_eq!(money["level"], "summary");
    assert!(money.get("section").is_none());
    assert_eq!(
        money["summary"],
        json!({ "status": "ok", "headline": "On track" })
    );
    // Other plugins can still be Full for the child viewer.
    assert!(find(&review, "general", "m_mom").unwrap()["section"].is_object());

    // The child's own review: no money plugin on, so none shown.
    let (_, own) = env.get(&kid, "/api/reviews?period=2026-12").await;
    assert!(!has_plugin(&own, "money"));
    assert!(find(&own, "general", "m_kid").unwrap()["section"].is_object());
}

#[tokio::test]
async fn the_family_review_shows_each_person_what_they_may_see() {
    let env = setup().await;
    let gran = env.sign_in("m_gran", false).await;
    let (status, review) = env
        .get(&gran, "/api/reviews?period=2026-12&subject=family")
        .await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(review["subject"], "family");
    // Her own household: full for both grandparents' general plugin.
    assert_eq!(find(&review, "general", "m_gran").unwrap()["level"], "full");
    assert_eq!(
        find(&review, "general", "m_gramps").unwrap()["level"],
        "full"
    );
    assert!(find(&review, "home", "h_gran").unwrap()["section"].is_object());
    // The other household: private by default; its members at Summary.
    assert!(find(&review, "home", "h_home").is_none());
    assert_eq!(
        find(&review, "general", "m_mom").unwrap()["level"],
        "summary"
    );
    // Money of others is private, and her own is hers.
    assert!(find(&review, "money", "m_mom").is_none());
    assert!(find(&review, "money", "m_gran").unwrap()["section"].is_object());
    // The grandchild: Summary only.
    assert_eq!(
        find(&review, "general", "m_kid").unwrap()["level"],
        "summary"
    );

    // Mom, a guardian and a household adult, sees much more.
    let mom = env.sign_in("m_mom", false).await;
    let (_, review) = env
        .get(&mom, "/api/reviews?period=2026-12&subject=family")
        .await;
    assert_eq!(find(&review, "general", "m_kid").unwrap()["level"], "full");
    assert_eq!(
        find(&review, "general", "m_admin").unwrap()["level"],
        "full"
    );
    assert!(find(&review, "money", "m_admin").is_none());
    assert!(find(&review, "home", "h_gran").is_none());
}

#[tokio::test]
async fn bad_periods_are_refused() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", false).await;
    for p in [
        "2026-13", "2026-Q5", "abc", "2026-1", "99999", "2027-02", "2027-Q2", "2028",
    ] {
        let (status, body) = env.get(&mom, &format!("/api/reviews?period={p}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{p}: {body}");
    }
    let (status, _) = env.get(&mom, "/api/reviews").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Signed out: no review.
    let resp = env
        .http
        .get(format!("{}/api/reviews?period=2026-12", env.base))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn lists_periods_and_who_to_pick() {
    let env = setup().await;
    let mom = env.sign_in("m_mom", false).await;
    let (status, body) = env.get(&mom, "/api/reviews/periods").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["periods"]["month"][0]["id"], "2027-01");
    assert_eq!(body["periods"]["month"][1]["id"], "2026-12");
    assert_eq!(body["periods"]["month"][1]["label"], "December 2026");
    assert_eq!(body["periods"]["quarter"][1]["id"], "2026-Q4");
    assert_eq!(body["periods"]["year"][1]["id"], "2026");
    let subjects = body["subjects"].as_array().unwrap();
    assert_eq!(subjects[0]["id"], "m_mom");
    assert_eq!(subjects[0]["kind"], "self");
    assert_eq!(subjects.last().unwrap()["id"], "family");
    assert_eq!(subjects.len(), 6);
}

#[tokio::test]
async fn members_are_told_once_per_period_with_no_content() {
    let env = setup().await;
    let tz = chrono_tz::America::Los_Angeles;
    let first = chrono::DateTime::parse_from_rfc3339("2027-01-01T20:00:00Z").unwrap();
    // Not the first day: nothing.
    assert_eq!(
        fa_server::reviews::announce_due(&env.store, &env.notifier, (env.clock)(), tz).await,
        0
    );
    // January 1st: month, quarter and year, for each of five members.
    let sent = fa_server::reviews::announce_due(&env.store, &env.notifier, first, tz).await;
    assert_eq!(sent, 15);
    // Again later the same day: nothing new.
    let later = first + chrono::Duration::hours(2);
    assert_eq!(
        fa_server::reviews::announce_due(&env.store, &env.notifier, later, tz).await,
        0
    );
    let items = env
        .store
        .notifications()
        .list(&mid("m_mom"), false, None, 20)
        .await
        .unwrap();
    assert_eq!(items.len(), 3);
    let all = items
        .iter()
        .map(|i| i.content.clone())
        .collect::<Vec<_>>()
        .join("\n");
    for title in [
        "Your December 2026 review is ready",
        "Your Q4 2026 review is ready",
        "Your 2026 review is ready",
    ] {
        assert!(all.contains(title), "{title}: {all}");
    }
    assert!(
        items
            .iter()
            .all(|i| i.data_class == DataClass::Public && i.source == "core")
    );
    assert!(all.contains("\"app\":\"/reviews\""), "{all}");
}

#[tokio::test]
async fn a_kid_mode_viewer_gets_no_money_figures_even_for_their_own_data() {
    let env = setup().await;
    let now = (env.clock)();
    env.store
        .members()
        .set_mode(&mid("m_mom"), Mode::Kid, now)
        .await
        .unwrap();
    let mom = env.sign_in("m_mom", false).await;
    let (_, review) = env.get(&mom, "/api/reviews?period=2026-12").await;
    let money = find(&review, "money", "m_mom").unwrap();
    assert!(money.get("section").is_none());
    assert_eq!(money["summary"]["headline"], "On track");
    assert!(find(&review, "general", "m_mom").unwrap()["section"].is_object());
}
