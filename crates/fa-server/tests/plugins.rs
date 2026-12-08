//! Plugin routes end to end: the template plugin installed into a data
//! folder, approved by an admin, used through the API, hot-swapped and
//! rolled back.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fa_core::{MemberId, Mode, PluginId, Role, Subject};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, RecordScope, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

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

fn install(data: &Path, version: &str) {
    let manifest = std::fs::read_to_string(template_dir().join("manifest.toml"))
        .unwrap()
        .replace(
            "version     = \"0.1.0\"",
            &format!("version     = \"{version}\""),
        );
    let dir = data.join("plugins/template").join(version);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(template_wasm(), dir.join("plugin.wasm")).unwrap();
}

/// Monday 4 January 2027, 05:00 UTC: still Sunday the 3rd in Los Angeles.
const NOW: &str = "2027-01-04T05:00:00Z";

struct Env {
    base: String,
    data: tempfile::TempDir,
    store: Store,
    plugins: Plugins,
    clock: Clock,
    http: reqwest::Client,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

async fn env() -> Env {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    install(data.path(), "0.1.0");

    let store = Store::open_in_memory(&MasterKey::from_bytes([4; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_adult", Role::Adult),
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
    let clock: Clock = Arc::new(move || now);
    let plugins = Plugins::open(store.clone(), data.path(), "America/Los_Angeles")
        .await
        .unwrap();
    plugins.scan(&clock).await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.timezone = chrono_tz::America::Los_Angeles;
    let state = AppState::new(store.clone(), config, clock.clone()).unwrap();
    state.set_plugins(plugins.clone());
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    Env {
        base,
        data,
        store,
        plugins,
        clock,
        http: reqwest::Client::new(),
        _web: web,
    }
}

impl Env {
    /// Makes `plugin` available and turns it on for `members`, as the
    /// enablement routes would (they are tested in tests/enablement.rs).
    async fn turn_on(&self, plugin: &str, members: &[&str]) {
        let by = MemberId::parse("m_admin").unwrap();
        let now = (self.clock)();
        let id = PluginId::parse(plugin).unwrap();
        self.store
            .enablement()
            .make_available(&id, &by, now)
            .await
            .unwrap();
        for m in members {
            self.store
                .enablement()
                .enable(&id, &Subject::parse(*m).unwrap(), &by, now)
                .await
                .unwrap();
        }
    }

    async fn sign_in(&self, id: &str) -> Who {
        self.sign_in_as(id, true).await
    }

    async fn sign_in_as(&self, id: &str, google: bool) -> Who {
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

    /// `POST /api/files` with the given text fields and one file.
    async fn upload(
        &self,
        who: &Who,
        fields: &[(&str, &str)],
        file: (&str, &str, &[u8]),
    ) -> (StatusCode, Value) {
        let boundary = "fa-test-boundary-7d3a";
        let mut body = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(
                format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
            );
        }
        let (name, media_type, bytes) = file;
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {media_type}\r\n\r\n").as_bytes(),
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

    async fn raw_get(&self, who: &Who, path: &str) -> reqwest::Response {
        self.http
            .get(format!("{}{path}", self.base))
            .header("cookie", &who.cookie)
            .send()
            .await
            .unwrap()
    }
}

/// Whether any object in `tree` has every key/value of `fragment`.
fn contains(tree: &Value, fragment: &Value) -> bool {
    let matches = match (tree, fragment) {
        (Value::Object(t), Value::Object(f)) => f.iter().all(|(k, v)| t.get(k) == Some(v)),
        _ => false,
    };
    matches
        || match tree {
            Value::Object(m) => m.values().any(|v| contains(v, fragment)),
            Value::Array(a) => a.iter().any(|v| contains(v, fragment)),
            _ => false,
        }
}

#[tokio::test(flavor = "multi_thread")]
async fn template_lifecycle_through_the_api() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let adult = env.sign_in("m_adult").await;

    // Installed but not approved: invisible, inert.
    assert_eq!(
        env.get(&adult, "/api/plugins").await,
        (StatusCode::OK, json!({ "plugins": [] }))
    );
    assert_eq!(
        env.get(&adult, "/api/plugins/template/view/home").await.0,
        StatusCode::NOT_FOUND
    );

    // Only admins see and approve installs.
    assert_eq!(
        env.get(&adult, "/api/admin/plugins").await,
        (StatusCode::FORBIDDEN, json!({ "error": "not_admin" }))
    );
    let (status, list) = env.get(&admin, "/api/admin/plugins").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["plugins"][0]["state"], "pending_approval");
    assert_eq!(
        list["plugins"][0]["versions"][0]["state"],
        "pending_approval"
    );
    assert_eq!(
        list["plugins"][0]["versions"][0]["new_permissions"],
        json!(["data_class:personal", "service:files", "service:store"])
    );
    let (status, approved) = env
        .post(
            &admin,
            "/api/admin/plugins/template/versions/0.1.0/approve",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(
        (
            approved["state"].as_str(),
            approved["live_version"].as_str()
        ),
        (Some("active"), Some("0.1.0"))
    );

    // Live but nothing is on: still invisible and inert.
    assert_eq!(
        env.get(&adult, "/api/plugins").await,
        (StatusCode::OK, json!({ "plugins": [] }))
    );
    assert_eq!(
        env.get(&adult, "/api/plugins/template/view/home").await.0,
        StatusCode::NOT_FOUND
    );
    env.turn_on("template", &["m_admin", "m_adult"]).await;

    // Listed for members, with its views.
    let (_, list) = env.get(&adult, "/api/plugins").await;
    assert_eq!(list["plugins"][0]["id"], "template");
    assert_eq!(list["plugins"][0]["views"][0]["id"], "home");

    // First use.
    let (status, view) = env.get(&adult, "/api/plugins/template/view/home").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (
            view["level"].as_str(),
            view["subject"].as_str(),
            view["version"].as_str()
        ),
        (Some("full"), Some("m_adult"), Some("0.1.0"))
    );
    assert!(contains(
        &view["screen"],
        &json!({ "type": "empty", "title": "No notes yet" })
    ));

    // Actions need the cross-site token.
    let resp = env
        .http
        .post(format!("{}/api/plugins/template/action/add_note", env.base))
        .header("cookie", &adult.cookie)
        .header("origin", &env.base)
        .json(&json!({ "payload": { "text": "x" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let (status, done) = env
        .post(
            &adult,
            "/api/plugins/template/action/add_note",
            json!({ "payload": { "text": "Buy milk" } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(
        done["result"],
        json!({ "ok": true, "message": "Note added" })
    );

    // The plugin's clock is the family's: Sunday the 3rd in Los Angeles.
    let scope = RecordScope::owner(
        PluginId::parse("template").unwrap(),
        Subject::parse("m_adult").unwrap(),
    );
    let note = env
        .store
        .records()
        .get(&scope, "notes", "n1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.body["added"], "2027-01-03");

    let (_, view) = env.get(&adult, "/api/plugins/template/view/home").await;
    assert!(contains(
        &view["screen"],
        &json!({ "type": "stat", "label": "Open notes", "value": 1 })
    ));
    let (_, card) = env.get(&adult, "/api/plugins/template/summary").await;
    assert_eq!(card["summary"]["headline"], "1 open note");

    // Errors.
    let invalid = json!({ "error": "invalid" });
    assert_eq!(
        env.post(
            &adult,
            "/api/plugins/template/action/add_note",
            json!({ "payload": { "text": " " } })
        )
        .await,
        (StatusCode::BAD_REQUEST, invalid.clone())
    );
    assert_eq!(
        env.post(
            &adult,
            "/api/plugins/template/action/add_note",
            json!({ "payload": [1] })
        )
        .await,
        (StatusCode::BAD_REQUEST, invalid.clone())
    );
    assert_eq!(
        env.get(&adult, "/api/plugins/template/view/home?params=%5B%5D")
            .await,
        (StatusCode::BAD_REQUEST, invalid)
    );
    assert_eq!(
        env.get(&adult, "/api/plugins/template/view/nope").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.get(&adult, "/api/plugins/nope/view/home").await.0,
        StatusCode::NOT_FOUND
    );

    // Another adult's data, outside their household: Summary by default
    // (WP-2.3, DESIGN_SPEC 5), so the card and no screen, and no acting.
    let (status, other) = env
        .get(&admin, "/api/plugins/template/view/home?subject=m_adult")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other["level"], "summary");
    assert!(other.get("screen").is_none());
    assert_eq!(
        env.post(
            &admin,
            "/api/plugins/template/action/delete_note?subject=m_adult",
            json!({ "payload": { "id": "n1" } })
        )
        .await,
        (StatusCode::FORBIDDEN, json!({ "error": "forbidden" }))
    );
    let (_, admins_view) = env.get(&admin, "/api/plugins/template/view/home").await;
    assert!(
        contains(&admins_view["screen"], &json!({ "type": "empty" })),
        "each member has their own notes"
    );

    // Hot-swap to 0.2.0: same permissions, so live at the next scan.
    install(env.data.path(), "0.2.0");
    env.plugins.scan(&env.clock).await;
    let (_, view) = env.get(&adult, "/api/plugins/template/view/home").await;
    assert_eq!(view["version"], "0.2.0");
    assert!(
        contains(&view["screen"], &json!({ "title": "Buy milk" })),
        "records carry over"
    );

    // Rollback, previewed first.
    let (status, preview) = env
        .get(&admin, "/api/admin/plugins/template/rollback")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        preview,
        json!({ "plugin": "template", "from": "0.2.0", "to": "0.1.0", "records_lost": 0 })
    );
    assert_eq!(
        env.post(&adult, "/api/admin/plugins/template/rollback", json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, after) = env
        .post(&admin, "/api/admin/plugins/template/rollback", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["live_version"], "0.1.0");
    let (_, view) = env.get(&adult, "/api/plugins/template/view/home").await;
    assert_eq!(view["version"], "0.1.0");
    assert_eq!(
        env.get(&admin, "/api/admin/plugins/template/rollback")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stream_tells_a_member_about_their_own_records() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let adult = env.sign_in("m_adult").await;
    env.post(
        &admin,
        "/api/admin/plugins/template/versions/0.1.0/approve",
        json!({}),
    )
    .await;
    env.turn_on("template", &["m_adult"]).await;

    let mut stream = env
        .http
        .get(format!("{}/api/stream", env.base))
        .header("cookie", &adult.cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    assert!(
        stream.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );

    // Someone else's write is not announced; the member's own is.
    env.post(
        &admin,
        "/api/plugins/template/action/add_note",
        json!({ "payload": { "text": "Admin's" } }),
    )
    .await;
    env.post(
        &adult,
        "/api/plugins/template/action/add_note",
        json!({ "payload": { "text": "Mine" } }),
    )
    .await;

    let mut text = String::new();
    let read = async {
        while !text.contains("event: record") {
            let chunk = stream.chunk().await.unwrap().expect("stream open");
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
    };
    tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .expect("a record message");
    assert!(
        text.contains(r#"{"plugin":"template","subject":"m_adult"}"#),
        "{text}"
    );
    assert!(!text.contains("m_admin"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_session_nothing_is_served() {
    let env = env().await;
    let resp = env
        .http
        .get(format!("{}/api/plugins", env.base))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = env
        .http
        .get(format!("{}/api/stream", env.base))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn attachments_through_the_template() {
    let env = env().await;
    let admin = env.sign_in("m_admin").await;
    let adult = env.sign_in("m_adult").await;
    let text: &[u8] = b"Fridge warranty: until 2029.";
    let plugin = [("plugin", "template")];

    // Nothing is accepted for a plugin that is not live.
    assert_eq!(
        env.upload(&adult, &plugin, ("w.txt", "text/plain", text))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    env.post(
        &admin,
        "/api/admin/plugins/template/versions/0.1.0/approve",
        json!({}),
    )
    .await;
    env.turn_on("template", &["m_admin", "m_adult"]).await;

    // Limits: type by content and by declaration, data class, subject, size.
    let exe: &[u8] = b"MZ\x90\0\x03\0\0\0";
    assert_eq!(
        env.upload(&adult, &plugin, ("a.exe", "application/octet-stream", exe))
            .await,
        (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({ "error": "unsupported_type" })
        )
    );
    assert_eq!(
        env.upload(&adult, &plugin, ("w.png", "image/png", text))
            .await
            .0,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    // A browser declares a `.json` file as `application/json`: accepted when
    // the content is text and stored as text/plain; not for other content.
    let json_file: &[u8] = br#"{"format":"family-assistant/summary"}"#;
    let (status, file) = env
        .upload(&adult, &plugin, ("s.json", "application/json", json_file))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{file}");
    assert_eq!(file["type"], "text/plain");
    assert_eq!(
        env.upload(&adult, &plugin, ("a.json", "application/json", exe))
            .await
            .0,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        env.upload(
            &adult,
            &[("plugin", "template"), ("data_class", "sensitive")],
            ("w.txt", "text/plain", text)
        )
        .await,
        (StatusCode::BAD_REQUEST, json!({ "error": "invalid" })),
        "stricter than the plugin's data_class_max"
    );
    assert_eq!(
        env.upload(
            &adult,
            &[("plugin", "template"), ("subject", "m_admin")],
            ("w.txt", "text/plain", text)
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "another adult's plugin is visible at Summary, but only they may add to it"
    );
    let big = vec![b'a'; fa_store::MAX_FILE_BYTES + 1];
    assert_eq!(
        env.upload(&adult, &plugin, ("big.txt", "text/plain", &big))
            .await,
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "error": "too_large" })
        )
    );

    // Upload, then attach to a note.
    let (status, file) = env
        .upload(
            &adult,
            &plugin,
            ("../Fridge warranty.txt", "text/plain", text),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{file}");
    assert_eq!(file["name"], "Fridge warranty.txt");
    assert_eq!(file["type"], "text/plain");
    assert_eq!(file["uploaded_by"], "m_adult");
    let id = file["id"].as_str().unwrap().to_owned();
    let url = format!("/api/files/{id}");

    let resp = env.raw_get(&adult, &url).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-type"], "text/plain; charset=utf-8");
    assert_eq!(resp.headers()["content-security-policy"], "sandbox");
    assert!(
        resp.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );
    assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
    assert_eq!(&resp.bytes().await.unwrap()[..], text);
    assert_eq!(
        env.raw_get(&admin, &url).await.status(),
        StatusCode::NOT_FOUND,
        "another member's file"
    );

    let (status, done) = env
        .post(
            &adult,
            "/api/plugins/template/action/add_note",
            json!({ "payload": { "text": "Fridge", "attachment": file } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    let (_, view) = env
        .get(
            &adult,
            "/api/plugins/template/view/note?params=%7B%22id%22%3A%22n1%22%7D",
        )
        .await;
    assert!(
        contains(
            &view["screen"],
            &json!({ "id": id, "name": "Fridge warranty.txt", "type": "text/plain" })
        ),
        "{view}"
    );

    // Someone else's file id is refused by the plugin (the host hides it).
    let (_, others) = env
        .upload(&admin, &plugin, ("x.txt", "text/plain", text))
        .await;
    assert_eq!(
        env.post(
            &adult,
            "/api/plugins/template/action/add_note",
            json!({ "payload": { "text": "x", "attachment": others["id"] } })
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Deleting the note deletes its file.
    env.post(
        &adult,
        "/api/plugins/template/action/delete_note",
        json!({ "payload": { "id": "n1" } }),
    )
    .await;
    assert_eq!(
        env.raw_get(&adult, &url).await.status(),
        StatusCode::NOT_FOUND
    );

    // A file can also be deleted directly, with the cross-site token.
    let (_, loose) = env
        .upload(&adult, &plugin, ("y.txt", "text/plain", text))
        .await;
    let loose_url = format!("{}/api/files/{}", env.base, loose["id"].as_str().unwrap());
    let refused = env
        .http
        .delete(&loose_url)
        .header("cookie", &adult.cookie)
        .header("origin", &env.base)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let deleted = env
        .http
        .delete(&loose_url)
        .header("cookie", &adult.cookie)
        .header("origin", &env.base)
        .header("x-csrf-token", &adult.csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn approve_and_rollback_need_a_google_session() {
    let env = env().await;
    let pin_admin = env.sign_in_as("m_admin", false).await;
    for path in [
        "/api/admin/plugins/template/versions/0.1.0/approve",
        "/api/admin/plugins/template/rollback",
    ] {
        let (status, body) = env.post(&pin_admin, path, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body, json!({ "error": "google_sign_in_required" }));
    }
}
