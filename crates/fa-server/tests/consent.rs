//! Consent and audit end to end (WP-2.3; DESIGN_SPEC section 5,
//! ARCHITECTURE sections 5.1, 5.2 and 6).
//!
//! The family: `h_home` holds the parents `m_admin` (an admin) and `m_mom`
//! and their child `m_kid` (both parents are guardians); `h_gran` holds the
//! grandparents `m_gran` and `m_gramps`. The template plugin's code is
//! installed under five manifests: `general` (family `growth`), `health`
//! (family `health`), `money` (family `money`), all per member, and the
//! household plugins `home` (family `home`) and `joint` (family `money`).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use fa_core::{DataClass, HouseholdId, MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{
    MasterKey, NewDelegation, NewFile, NewMember, NewSession, PutOptions, RecordScope, Store,
    Visibility,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-04T05:00:00Z";

const MEMBERS: [&str; 5] = ["m_admin", "m_mom", "m_kid", "m_gran", "m_gramps"];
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

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../fa-host/tests/fixture")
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

fn fixture_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            &fixture_dir().join("Cargo.toml"),
            "fa-server-fixture",
            "fa_host_fixture.wasm",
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

/// Installs the fa-host fixture as `reporter`, which may read the summaries
/// of `general` and `money` through `peer`.
fn install_reporter(data: &Path) {
    let manifest = std::fs::read_to_string(fixture_dir().join("manifest.toml"))
        .unwrap()
        .replace("id          = \"fixture\"", "id          = \"reporter\"")
        .replace("schedule.fixture.tick", "schedule.reporter.tick")
        .replace(
            "services       = [\"store\", \"bus\", \"tasks\", \"log\"]",
            "services       = [\"store\", \"bus\", \"tasks\", \"log\", \"peer\"]\npeers = [\"general\", \"money\"]",
        );
    let dir = data.join("plugins").join("reporter").join("0.1.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(fixture_wasm(), dir.join("plugin.wasm")).unwrap();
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
    _data: tempfile::TempDir,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

async fn setup(with_reporter: bool) -> Env {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    install(data.path(), "general", "growth", "member");
    install(data.path(), "health", "health", "member");
    install(data.path(), "money", "money", "member");
    install(data.path(), "home", "home", "household");
    install(data.path(), "joint", "money", "household");
    if with_reporter {
        install_reporter(data.path());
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
    let mut ids = PLUGINS.to_vec();
    if with_reporter {
        ids.push("reporter");
    }
    for id in ids {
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
            if on(id, s) || (id == "reporter" && s.starts_with("m_")) {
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

    async fn add_note(&self, who: &Who, plugin: &str, subject: &str, text: &str) -> StatusCode {
        self.send(
            "POST",
            who,
            &format!("/api/plugins/{plugin}/action/add_note?subject={subject}"),
            json!({ "payload": { "text": text } }),
        )
        .await
        .0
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
// The expected outcome, written from DESIGN_SPEC section 5 for this family
// without asking the server's code.

fn household_of(member: &str) -> &'static str {
    if ["m_admin", "m_mom", "m_kid"].contains(&member) {
        "h_home"
    } else {
        "h_gran"
    }
}

fn is_adult(member: &str) -> bool {
    member != "m_kid"
}

fn is_household_plugin(plugin: &str) -> bool {
    matches!(plugin, "home" | "joint")
}

fn is_money(plugin: &str) -> bool {
    matches!(plugin, "money" | "joint")
}

fn private_by_default(plugin: &str) -> bool {
    matches!(plugin, "money" | "health" | "joint")
}

/// Is the plugin on for the subject? Member plugins for members (never
/// money for the child), household plugins for households.
fn on(plugin: &str, subject: &str) -> bool {
    if is_household_plugin(plugin) {
        subject.starts_with("h_")
    } else {
        subject.starts_with("m_") && !(subject == "m_kid" && is_money(plugin))
    }
}

fn default_level(viewer: &str, subject: &str, plugin: &str) -> &'static str {
    if subject.starts_with("h_") {
        if private_by_default(plugin) {
            "private"
        } else if household_of(viewer) == subject {
            "summary"
        } else {
            "private"
        }
    } else if subject == "m_kid" {
        // Full to guardians (fixed), Summary to grandparents.
        if household_of(viewer) == "h_gran" {
            "summary"
        } else {
            "private"
        }
    } else if private_by_default(plugin) {
        "private"
    } else if is_adult(viewer) && household_of(viewer) == household_of(subject) {
        "full"
    } else {
        "summary"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    NotFound,
    Summary { words_only: bool },
    Render,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Expect {
    seen: Seen,
    /// `via` of the audit entry a view writes.
    view_audit: Option<&'static str>,
    /// What an action answers: 400 means it reached the plugin (which
    /// refuses the unknown action), 403 visible but not allowed, 404 not visible.
    act: u16,
    /// `via` of the audit entry an action writes.
    act_audit: Option<&'static str>,
}

/// `level` is the owner's level for `everyone`, or `default` for none.
fn expect(viewer: &str, subject: &str, plugin: &str, level: &str) -> Expect {
    let nothing = Expect {
        seen: Seen::NotFound,
        view_audit: None,
        act: 404,
        act_audit: None,
    };
    if !on(plugin, subject) {
        return nothing;
    }
    let owner = viewer == subject || (is_adult(viewer) && household_of(viewer) == subject);
    if owner {
        return Expect {
            seen: Seen::Render,
            view_audit: None,
            act: 400,
            act_audit: None,
        };
    }
    let fixed = if subject == "m_kid" && ["m_admin", "m_mom"].contains(&viewer) {
        Some("guardian")
    } else if viewer == "m_gramps" && subject == "m_gran" {
        // The delegate grant the table sets up.
        Some("delegate")
    } else {
        None
    };
    if let Some(via) = fixed {
        return Expect {
            seen: Seen::Render,
            view_audit: Some(via),
            act: 400,
            act_audit: Some(via),
        };
    }
    let (mut level, via) = match level {
        "default" => (default_level(viewer, subject, plugin), "default"),
        other => (other, "grant"),
    };
    let words_only = viewer == "m_kid" && is_money(plugin);
    if words_only && level == "full" {
        level = "summary";
    }
    match level {
        "private" => nothing,
        "summary" => Expect {
            seen: Seen::Summary { words_only },
            view_audit: None,
            act: 403,
            act_audit: None,
        },
        _ => Expect {
            seen: Seen::Render,
            view_audit: Some(via),
            act: 403,
            act_audit: None,
        },
    }
}

/// Every viewer (admin, adult, child; as guardian, delegate, other-household
/// adult and same-household child) × every subject (self, another member,
/// a child, their own household, the other household) × every plugin kind
/// (money, health, general, household, household money) × every level the
/// owner gives everyone (private, summary, full, none so the default
/// applies): the routed outcome and the audit entry it writes.
#[tokio::test(flavor = "multi_thread")]
async fn every_role_household_and_delegate_pairing() {
    let env = setup(false).await;
    let now = (env.clock)();
    for plugin in PLUGINS {
        env.store
            .delegations()
            .grant(
                NewDelegation {
                    id: format!("dlg_{plugin}"),
                    owner: mid("m_gran"),
                    delegate: mid("m_gramps"),
                    plugin: pid(plugin),
                },
                now,
            )
            .await
            .unwrap();
    }
    let mut sessions = Vec::new();
    for m in MEMBERS {
        sessions.push((m, env.sign_in(m, true).await));
    }
    let mut checked = 0;
    for level in ["default", "private", "summary", "full"] {
        for subject in SUBJECTS {
            for plugin in PLUGINS {
                let (owner, plugin_id) = (sub(subject), pid(plugin));
                let everyone = fa_core::Audience::Everyone;
                match level {
                    "default" => {
                        env.store
                            .consent()
                            .clear(&owner, &plugin_id, &everyone)
                            .await
                            .unwrap();
                    }
                    l => env
                        .store
                        .consent()
                        .set(
                            &owner,
                            &plugin_id,
                            &everyone,
                            fa_store::parse_level(l).unwrap(),
                            &mid("m_admin"),
                            now,
                        )
                        .await
                        .unwrap(),
                }
            }
        }
        for (viewer, who) in &sessions {
            for subject in SUBJECTS {
                for plugin in PLUGINS {
                    let want = expect(viewer, subject, plugin, level);
                    let case = format!("{viewer} → {subject} in {plugin} at {level}: {want:?}");

                    let before = env.last_audit(subject).await.map(|e| e.id);
                    let (status, body) = env
                        .get(
                            who,
                            &format!("/api/plugins/{plugin}/view/home?subject={subject}"),
                        )
                        .await;
                    let seen = match (status, body["level"].as_str()) {
                        (StatusCode::NOT_FOUND, _) => Seen::NotFound,
                        (StatusCode::OK, Some("full")) => {
                            assert!(body["screen"].is_object(), "{case}");
                            Seen::Render
                        }
                        (StatusCode::OK, Some("summary")) => {
                            assert!(body.get("screen").is_none(), "{case}");
                            let card = &body["summary"];
                            Seen::Summary {
                                words_only: card.get("metrics").is_none()
                                    && !card.to_string().chars().any(|c| c.is_ascii_digit()),
                            }
                        }
                        other => panic!("{case}: unexpected {other:?} {body}"),
                    };
                    match want.seen {
                        // A card without numbers may happen by chance; only
                        // a child's money card must have none.
                        Seen::Summary { words_only: false } => {
                            assert!(matches!(seen, Seen::Summary { .. }), "{case}: got {seen:?}");
                        }
                        _ => assert_eq!(seen, want.seen, "{case}"),
                    }
                    let after = env.last_audit(subject).await;
                    match want.view_audit {
                        None => assert_eq!(after.map(|e| e.id), before, "{case}: view audited"),
                        Some(via) => {
                            let e = after.expect("view audited");
                            assert!(Some(e.id) > before, "{case}: view not audited");
                            assert_eq!(
                                (e.action.as_str(), e.via.as_deref(), e.plugin.as_deref()),
                                ("view", Some(via), Some(plugin)),
                                "{case}"
                            );
                            assert_eq!(e.actor, Some(mid(viewer)), "{case}");
                            assert_eq!(e.detail, "home", "{case}");
                        }
                    }

                    let before = env.last_audit(subject).await.map(|e| e.id);
                    let (status, _) = env
                        .send(
                            "POST",
                            who,
                            &format!("/api/plugins/{plugin}/action/noop?subject={subject}"),
                            json!({ "payload": {} }),
                        )
                        .await;
                    assert_eq!(status.as_u16(), want.act, "{case}: action");
                    let after = env.last_audit(subject).await;
                    match want.act_audit {
                        None => assert_eq!(after.map(|e| e.id), before, "{case}: action audited"),
                        Some(via) => {
                            let e = after.expect("action audited");
                            assert!(Some(e.id) > before, "{case}: action not audited");
                            assert_eq!(
                                (e.action.as_str(), e.via.as_deref(), e.detail.as_str()),
                                ("act", Some(via), "noop"),
                                "{case}"
                            );
                        }
                    }
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 4 * MEMBERS.len() * SUBJECTS.len() * PLUGINS.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn grants_cannot_override_the_fixed_rules() {
    let env = setup(false).await;
    let mom = env.sign_in("m_mom", true).await;
    let admin = env.sign_in("m_admin", true).await;
    let kid = env.sign_in("m_kid", false).await;

    // A guardian cannot shut the other guardian out of their child's data.
    assert_eq!(
        env.share(&mom, "general", "m_kid", "m_admin", "private")
            .await,
        (StatusCode::CONFLICT, json!({ "error": "fixed_rule" }))
    );
    // A broader grant is stored but cannot lower a guardian either.
    for audience in ["parents", "adults", "everyone", "h_home"] {
        assert_eq!(
            env.share(&mom, "general", "m_kid", audience, "private")
                .await
                .0,
            StatusCode::OK
        );
    }
    let (status, view) = env
        .get(&admin, "/api/plugins/general/view/home?subject=m_kid")
        .await;
    assert_eq!(
        (status, view["level"].as_str()),
        (StatusCode::OK, Some("full"))
    );

    // A child never gets a money plugin at Full by name...
    assert_eq!(
        env.share(&mom, "money", "m_mom", "m_kid", "full").await,
        (StatusCode::CONFLICT, json!({ "error": "fixed_rule" }))
    );
    // ...nor through a group: the grant is kept, the child is capped at
    // Summary with status words only.
    assert_eq!(
        env.add_note(&mom, "money", "m_mom", "Mortgage 2400").await,
        StatusCode::OK
    );
    assert_eq!(
        env.add_note(&mom, "money", "m_mom", "Car 310").await,
        StatusCode::OK
    );
    assert_eq!(
        env.share(&mom, "money", "m_mom", "everyone", "full")
            .await
            .0,
        StatusCode::OK
    );
    let (status, own) = env.get(&mom, "/api/plugins/money/summary").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(own["summary"]["headline"], "2 open notes");
    for path in [
        "/api/plugins/money/view/home?subject=m_mom",
        "/api/plugins/money/summary?subject=m_mom",
    ] {
        let (status, body) = env.get(&kid, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(
            body["summary"],
            json!({ "status": "attention", "headline": "Needs a look" }),
            "{path}"
        );
        assert!(
            !body["summary"]
                .to_string()
                .chars()
                .any(|c| c.is_ascii_digit())
        );
    }
    // The grandparents, adults, see the money at Full.
    let gran = env.sign_in("m_gran", false).await;
    let (_, view) = env
        .get(&gran, "/api/plugins/money/view/home?subject=m_mom")
        .await;
    assert_eq!(view["level"], "full");
    assert!(view["screen"].to_string().contains("Mortgage 2400"));
}

#[tokio::test(flavor = "multi_thread")]
async fn private_records_and_their_files_stay_hidden_at_full() {
    let env = setup(false).await;
    let now = (env.clock)();
    let mom = env.sign_in("m_mom", true).await;
    let admin = env.sign_in("m_admin", true).await;

    // Mom's notes: one shared, one marked private, each with a file.
    let scope = RecordScope {
        plugin: pid("general"),
        subject: sub("m_mom"),
        visibility: Visibility::Owner,
    };
    let mut files = Vec::new();
    for _ in 0..2 {
        let f = env
            .store
            .files()
            .put(
                NewFile {
                    plugin: pid("general"),
                    subject: sub("m_mom"),
                    name: "a.txt".into(),
                    data_class: DataClass::Personal,
                    uploaded_by: mid("m_mom"),
                },
                b"file text",
                now,
            )
            .await
            .unwrap();
        files.push(f.id);
    }
    for (id, text, private, file) in [
        ("n1", "Shared item", false, &files[0]),
        ("n2", "SECRET-ITEM", true, &files[1]),
    ] {
        env.store
            .records()
            .put(
                &scope,
                "notes",
                id,
                &json!({ "text": text, "done": false, "attachment": { "id": file } }),
                PutOptions {
                    data_class: DataClass::Personal,
                    private,
                    schema: 1,
                },
                now,
            )
            .await
            .unwrap();
    }

    // The other parent has Full by default (same household), but not the
    // private item.
    let (_, theirs) = env
        .get(&admin, "/api/plugins/general/view/home?subject=m_mom")
        .await;
    assert_eq!(theirs["level"], "full");
    let screen = theirs["screen"].to_string();
    assert!(screen.contains("Shared item"));
    assert!(!screen.contains("SECRET-ITEM"));
    let (_, own) = env.get(&mom, "/api/plugins/general/view/home").await;
    assert!(own["screen"].to_string().contains("SECRET-ITEM"));

    // Files: the shared one opens (and is audited), the private one is absent.
    let open = |who: &Who, id: &str| {
        let req = env
            .http
            .get(format!("{}/api/files/{id}", env.base))
            .header("cookie", &who.cookie);
        async move { req.send().await.unwrap().status() }
    };
    assert_eq!(open(&admin, files[0].as_str()).await, StatusCode::OK);
    let e = env.last_audit("m_mom").await.unwrap();
    assert_eq!(
        (e.action.as_str(), e.via.as_deref()),
        ("file_open", Some("default"))
    );
    assert_eq!(e.detail, files[0].as_str());
    assert_eq!(open(&admin, files[1].as_str()).await, StatusCode::NOT_FOUND);
    assert_eq!(open(&mom, files[1].as_str()).await, StatusCode::OK);
    // Seeing is not acting: the other parent cannot delete mom's file.
    let (status, _) = env
        .send(
            "DELETE",
            &admin,
            &format!("/api/files/{}", files[0]),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A guardian is treated as the owner: the child's private items show.
    let kid_scope = RecordScope {
        plugin: pid("general"),
        subject: sub("m_kid"),
        visibility: Visibility::Owner,
    };
    env.store
        .records()
        .put(
            &kid_scope,
            "notes",
            "k1",
            &json!({ "text": "KID-PRIVATE", "done": false }),
            PutOptions {
                data_class: DataClass::Personal,
                private: true,
                schema: 1,
            },
            now,
        )
        .await
        .unwrap();
    let (_, guardian) = env
        .get(&mom, "/api/plugins/general/view/home?subject=m_kid")
        .await;
    assert!(guardian["screen"].to_string().contains("KID-PRIVATE"));
    // The grandparents see the child's general plugin at Summary only.
    let gran = env.sign_in("m_gran", false).await;
    let (_, card) = env
        .get(&gran, "/api/plugins/general/view/home?subject=m_kid")
        .await;
    assert_eq!(card["level"], "summary");
    assert!(!card.to_string().contains("KID-PRIVATE"));
}

#[tokio::test(flavor = "multi_thread")]
async fn delegate_actions_are_audited_and_stop_when_withdrawn() {
    let env = setup(false).await;
    let gran = env.sign_in("m_gran", true).await;
    let gramps = env.sign_in("m_gramps", true).await;

    // Health is Private by default, even to the household.
    assert_eq!(
        env.add_note(&gramps, "health", "m_gran", "Eye check-up")
            .await,
        StatusCode::NOT_FOUND
    );
    let (status, grant) = env
        .send(
            "POST",
            &gran,
            "/api/delegates",
            json!({ "delegate_id": "m_gramps", "plugin": "health" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let e = env.last_audit("m_gran").await.unwrap();
    assert_eq!(
        (
            e.action.as_str(),
            e.via.as_deref(),
            e.plugin.as_deref(),
            e.detail.as_str()
        ),
        (
            "delegate_granted",
            Some("owner"),
            Some("health"),
            "m_gramps"
        )
    );

    assert_eq!(
        env.add_note(&gramps, "health", "m_gran", "Eye check-up")
            .await,
        StatusCode::OK
    );
    let e = env.last_audit("m_gran").await.unwrap();
    assert_eq!(
        (e.action.as_str(), e.via.as_deref(), e.detail.as_str()),
        ("act", Some("delegate"), "add_note")
    );
    assert_eq!(e.actor, Some(mid("m_gramps")));
    assert!(!e.detail.contains("Eye"), "no payload in the log");
    let (_, view) = env
        .get(&gramps, "/api/plugins/health/view/home?subject=m_gran")
        .await;
    assert!(view["screen"].to_string().contains("Eye check-up"));
    // Only that plugin.
    assert_eq!(
        env.add_note(&gramps, "money", "m_gran", "x").await,
        StatusCode::NOT_FOUND
    );

    // The owner reads the log; the delegate may not.
    let (status, log) = env.get(&gran, "/api/audit").await;
    assert_eq!(status, StatusCode::OK);
    let actions: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["view", "act", "delegate_granted"]);
    assert_eq!(log["entries"][0]["actor"]["name"], "gramps");
    assert_eq!(
        env.get(&gramps, "/api/audit?subject=m_gran").await.0,
        StatusCode::NOT_FOUND
    );

    // Withdrawn: refused at once, and the withdrawal is logged.
    let (status, _) = env
        .send(
            "DELETE",
            &gran,
            &format!("/api/delegates/{}", grant["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let e = env.last_audit("m_gran").await.unwrap();
    assert_eq!(e.action, "delegate_withdrawn");
    assert_eq!(
        env.add_note(&gramps, "health", "m_gran", "again").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.get(&gramps, "/api/plugins/health/view/home?subject=m_gran")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sharing_changes_need_a_recent_sign_in_and_tell_the_other_adult() {
    let env = setup(false).await;
    let mom = env.sign_in("m_mom", true).await;
    let mom_pin = env.sign_in("m_mom", false).await;
    let kid = env.sign_in("m_kid", false).await;
    let gran = env.sign_in("m_gran", true).await;

    assert_eq!(
        env.share(&mom_pin, "home", "h_home", "h_gran", "summary")
            .await,
        (
            StatusCode::FORBIDDEN,
            json!({ "error": "recent_sign_in_required" })
        )
    );
    assert_eq!(
        env.share(&kid, "general", "m_kid", "m_gran", "full").await,
        (StatusCode::FORBIDDEN, json!({ "error": "guardian_only" }))
    );
    assert_eq!(
        env.share(&kid, "home", "h_home", "h_gran", "full").await,
        (StatusCode::FORBIDDEN, json!({ "error": "adults_only" }))
    );
    assert_eq!(
        env.share(&gran, "home", "h_home", "h_gran", "full").await.0,
        StatusCode::NOT_FOUND
    );
    for (body_audience, level) in [
        ("nobody", "full"),
        ("h_gran", "partial"),
        ("h_home", "full"),
    ] {
        assert_eq!(
            env.share(&mom, "home", "h_home", body_audience, level)
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "{body_audience} {level}"
        );
    }
    assert_eq!(
        env.share(&mom, "money", "h_home", "h_gran", "full").await.0,
        StatusCode::CONFLICT,
        "a member plugin is not for a household"
    );

    let (status, entry) = env.share(&mom, "home", "h_home", "h_gran", "summary").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(entry["grants"][0]["audience"], "h_gran");
    assert_eq!(entry["grants"][0]["level"], "summary");
    assert_eq!(entry["grants"][0]["set_by"], "m_mom");
    let gran_row = entry["people"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "m_gran")
        .unwrap();
    assert_eq!(gran_row["level"], "summary");
    assert_eq!(gran_row["why"], "grant");

    // The other adult of the household is told; the one who changed it is not.
    let admin_inbox = env
        .notifier
        .list(&mid("m_admin"), false, None, 10)
        .await
        .unwrap();
    assert_eq!(admin_inbox.items.len(), 1);
    assert_eq!(admin_inbox.items[0].title, "Sharing changed");
    assert!(admin_inbox.items[0].body.contains("mom"));
    assert_eq!(env.notifier.unread_count(&mid("m_mom")).await.unwrap(), 0);
    assert_eq!(env.notifier.unread_count(&mid("m_kid")).await.unwrap(), 0);
    let e = env.last_audit("h_home").await.unwrap();
    assert_eq!(
        (e.action.as_str(), e.detail.as_str()),
        ("sharing_changed", "h_gran=summary")
    );

    // Back to the default.
    let (status, entry) = env.share(&mom, "home", "h_home", "h_gran", "default").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(entry["grants"], json!([]));

    // The sharing list: what mom manages, and the audiences.
    let (_, list) = env.get(&mom, "/api/sharing").await;
    let ids: Vec<&str> = list["subjects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["m_mom", "m_kid", "h_home"]);
    let kid_plugins: Vec<&str> = list["subjects"][1]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        kid_plugins,
        ["general", "health"],
        "no money plugin for a child"
    );
    assert!(
        list["audiences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["audience"] == "grandparents")
    );
    // A child manages nothing.
    let (_, none) = env.get(&kid, "/api/sharing").await;
    assert_eq!(none["subjects"], json!([]));
    // Household adults read the household's log; its child does not.
    assert_eq!(
        env.get(&mom, "/api/audit?subject=h_home").await.0,
        StatusCode::OK
    );
    assert_eq!(
        env.get(&kid, "/api/audit?subject=h_home").await.0,
        StatusCode::NOT_FOUND
    );
    // Guardians read the child's log; the child reads their own.
    assert_eq!(
        env.get(&mom, "/api/audit?subject=m_kid").await.0,
        StatusCode::OK
    );
    assert_eq!(env.get(&kid, "/api/audit").await.0, StatusCode::OK);
}

/// DESIGN_SPEC scenario 3: a parent turns on Health Coach, shares it at
/// Summary with the other parent, who sees a status line and no details.
#[tokio::test(flavor = "multi_thread")]
async fn scenario_3_summary_for_the_other_parent() {
    let env = setup(false).await;
    let mom = env.sign_in("m_mom", true).await;
    let admin = env.sign_in("m_admin", true).await;
    let gran = env.sign_in("m_gran", true).await;
    assert_eq!(
        env.add_note(&mom, "health", "m_mom", "Walk 30 minutes")
            .await,
        StatusCode::OK
    );

    // Private by default, even to the other parent, and absent from the Family view.
    assert_eq!(
        env.get(&admin, "/api/plugins/health/view/home?subject=m_mom")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let mom_health = |family: &Value| {
        family["cards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["plugin"] == "health" && c["subject"] == "m_mom")
    };
    let (_, family) = env.get(&admin, "/api/family").await;
    assert!(!mom_health(&family));
    // The child's health is there: the guardian sees it at Full.
    assert!(
        family["cards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["plugin"] == "health" && c["subject"] == "m_kid" && c["level"] == "full")
    );

    assert_eq!(
        env.share(&mom, "health", "m_mom", "m_admin", "summary")
            .await
            .0,
        StatusCode::OK
    );
    let (status, view) = env
        .get(&admin, "/api/plugins/health/view/home?subject=m_mom")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["level"], "summary");
    assert_eq!(view["summary"]["headline"], "1 open note");
    assert!(view.get("screen").is_none());
    assert!(!view.to_string().contains("Walk"));
    assert_eq!(
        env.send(
            "POST",
            &admin,
            "/api/plugins/health/action/add_note?subject=m_mom",
            json!({ "payload": { "text": "x" } })
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    // No Full view happened, so nothing in mom's log but her change.
    let (_, log) = env.get(&mom, "/api/audit").await;
    assert_eq!(log["entries"][0]["action"], "sharing_changed");
    assert_eq!(log["entries"].as_array().unwrap().len(), 1);

    let (_, family) = env.get(&admin, "/api/family").await;
    let card = family["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["plugin"] == "health" && c["subject"] == "m_mom")
        .expect("health card");
    assert_eq!(card["subject_name"], "mom");
    assert_eq!(card["level"], "summary");
    assert_eq!(card["summary"]["headline"], "1 open note");
    // Others still see nothing of it.
    let (_, family) = env.get(&gran, "/api/family").await;
    assert!(!mom_health(&family));
    assert_eq!(
        env.get(&gran, "/api/plugins/health/summary?subject=m_mom")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

/// DESIGN_SPEC scenario 9: each household's Home Maintenance holds its own
/// items; neither sees the other's unless it chooses to share.
#[tokio::test(flavor = "multi_thread")]
async fn scenario_9_households_are_separate_until_shared() {
    let env = setup(false).await;
    let mom = env.sign_in("m_mom", true).await;
    let gran = env.sign_in("m_gran", true).await;
    let gramps = env.sign_in("m_gramps", true).await;
    assert_eq!(
        env.add_note(&mom, "home", "h_home", "Gutters").await,
        StatusCode::OK
    );
    assert_eq!(
        env.add_note(&gran, "home", "h_gran", "Boiler").await,
        StatusCode::OK
    );

    let (_, ours) = env
        .get(&mom, "/api/plugins/home/view/home?subject=h_home")
        .await;
    let ours = ours["screen"].to_string();
    assert!(ours.contains("Gutters") && !ours.contains("Boiler"));
    let (_, theirs) = env
        .get(&gran, "/api/plugins/home/view/home?subject=h_gran")
        .await;
    let theirs = theirs["screen"].to_string();
    assert!(theirs.contains("Boiler") && !theirs.contains("Gutters"));
    for (who, other) in [(&mom, "h_gran"), (&gran, "h_home")] {
        for path in ["view/home", "summary"] {
            assert_eq!(
                env.get(who, &format!("/api/plugins/home/{path}?subject={other}"))
                    .await
                    .0,
                StatusCode::NOT_FOUND
            );
        }
    }
    let (_, family) = env.get(&gran, "/api/family").await;
    assert!(
        !family["cards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["subject"] == "h_home")
    );

    // The parents' household shares its summary with the grandparents' household.
    assert_eq!(
        env.share(&mom, "home", "h_home", "h_gran", "summary")
            .await
            .0,
        StatusCode::OK
    );
    for who in [&gran, &gramps] {
        let (status, view) = env
            .get(who, "/api/plugins/home/view/home?subject=h_home")
            .await;
        assert_eq!(
            (status, view["level"].as_str()),
            (StatusCode::OK, Some("summary"))
        );
        assert!(!view.to_string().contains("Gutters"));
        let (_, family) = env.get(who, "/api/family").await;
        let card = family["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["subject"] == "h_home" && c["plugin"] == "home")
            .expect("shared card");
        assert_eq!(card["subject_kind"], "household");
        assert_eq!(card["level"], "summary");
    }
    // The other way round is still closed.
    assert_eq!(
        env.get(&mom, "/api/plugins/home/view/home?subject=h_gran")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    // A household's child sees its summary by default, not its screen.
    let kid = env.sign_in("m_kid", false).await;
    let (_, view) = env
        .get(&kid, "/api/plugins/home/view/home?subject=h_home")
        .await;
    assert_eq!(view["level"], "summary");
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_summaries_follow_the_viewers_consent() {
    let env = setup(true).await;
    let mom = env.sign_in("m_mom", true).await;
    let gran = env.sign_in("m_gran", true).await;
    let gramps = env.sign_in("m_gramps", true).await;
    let now = (env.clock)();
    assert_eq!(
        env.add_note(&mom, "general", "m_mom", "Plan party").await,
        StatusCode::OK
    );
    assert_eq!(
        env.add_note(&mom, "general", "m_kid", "Homework").await,
        StatusCode::OK
    );
    assert_eq!(
        env.add_note(&gran, "general", "m_gran", "Garden").await,
        StatusCode::OK
    );

    // The owner reads their own summaries.
    let card: Value = serde_json::from_str(&peer(&env, &mom, "m_mom", "general").await).unwrap();
    assert_eq!(card["headline"], "1 open note");
    let card: Value = serde_json::from_str(&peer(&env, &mom, "m_mom", "money").await).unwrap();
    assert_eq!(card["headline"], "No open notes");
    // A guardian acting for the child: general is Full, money is off for a child.
    let card: Value = serde_json::from_str(&peer(&env, &mom, "m_kid", "general").await).unwrap();
    assert_eq!(card["headline"], "1 open note");
    assert_eq!(peer(&env, &mom, "m_kid", "money").await, "none");
    // A delegate for the reporter only: the peer still goes by the
    // delegate's own consent for each plugin.
    env.store
        .delegations()
        .grant(
            NewDelegation {
                id: "dlg_reporter".into(),
                owner: mid("m_gran"),
                delegate: mid("m_gramps"),
                plugin: pid("reporter"),
            },
            now,
        )
        .await
        .unwrap();
    let card: Value =
        serde_json::from_str(&peer(&env, &gramps, "m_gran", "general").await).unwrap();
    assert_eq!(
        card["headline"], "1 open note",
        "Full by default in the household"
    );
    assert_eq!(
        peer(&env, &gramps, "m_gran", "money").await,
        "none",
        "money is Private by default"
    );
    // Not listed in the manifest: refused by the host before consent.
    assert_eq!(peer(&env, &mom, "m_mom", "health").await, "error=denied");
}

/// The reporter's `peer` action for `plugin`, as `who` on `subject`.
async fn peer(env: &Env, who: &Who, subject: &str, plugin: &str) -> String {
    let (status, out) = env
        .send(
            "POST",
            who,
            &format!("/api/plugins/reporter/action/peer?subject={subject}"),
            json!({ "payload": { "id": plugin } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    out["result"]["message"].as_str().unwrap().to_owned()
}
