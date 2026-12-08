//! Voice end to end (WP-4.6): the audio route, the voice status, the System
//! line and the per-member limits, against a fake speech server.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::Multipart;
use axum::routing::{get, post};
use fa_core::{MemberId, Mode, Role};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, SpeechConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const NOW: &str = "2027-01-12T17:00:00Z";
const SECRET_WORDS: &str = "pay the plumber four hundred";

/// The fake speech server: what it was sent, and whether it fails.
#[derive(Default)]
struct Fake {
    calls: AtomicUsize,
    fail: AtomicBool,
    seen: Mutex<Vec<(String, Vec<u8>)>>,
}

async fn fake_speech() -> (String, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    let f = fake.clone();
    let g = fake.clone();
    let app = Router::new()
        .route(
            "/v1/audio/transcriptions",
            post(move |mut m: Multipart| {
                let f = f.clone();
                async move {
                    f.calls.fetch_add(1, Ordering::SeqCst);
                    while let Some(field) = m.next_field().await.unwrap() {
                        let name = field.name().unwrap().to_owned();
                        let bytes = field.bytes().await.unwrap().to_vec();
                        f.seen.lock().unwrap().push((name, bytes));
                    }
                    if f.fail.load(Ordering::SeqCst) {
                        return (
                            StatusCode::BAD_GATEWAY,
                            "model exploded: secret detail".into(),
                        );
                    }
                    (
                        StatusCode::OK,
                        json!({ "text": format!("  {SECRET_WORDS} ") }).to_string(),
                    )
                }
            }),
        )
        .layer(axum::extract::DefaultBodyLimit::disable())
        .route(
            "/health",
            get(move || {
                let g = g.clone();
                async move {
                    if g.fail.load(Ordering::SeqCst) {
                        StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        StatusCode::OK
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, fake)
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

struct Options {
    speech: Option<String>,
    health_ttl: Duration,
    audio_per_minute: u32,
    text_per_minute: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            speech: None,
            health_ttl: Duration::ZERO,
            audio_per_minute: 100,
            text_per_minute: 100,
        }
    }
}

fn mid(id: &str) -> MemberId {
    MemberId::parse(id).unwrap()
}

async fn setup(options: Options) -> Env {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
        .await
        .unwrap();
    let now = chrono::DateTime::parse_from_rfc3339(NOW).unwrap();
    for (id, role) in [
        ("m_admin", Role::Admin),
        ("m_mom", Role::Adult),
        ("m_dad", Role::Adult),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: mid(id),
                    name: id.trim_start_matches("m_").into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                now,
            )
            .await
            .unwrap();
    }
    let clock: Clock = Arc::new(move || now);
    let plugins = Plugins::open(store.clone(), data.path(), "UTC")
        .await
        .unwrap();
    plugins.scan(&clock).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.data_dir = data.path().to_owned();
    config.intake_limits.audio_per_minute = options.audio_per_minute;
    config.intake_limits.text_per_minute = options.text_per_minute;
    if let Some(url) = options.speech {
        let mut speech = SpeechConfig::new(Url::parse(&url).unwrap(), Some("small".into()));
        speech.health_ttl = options.health_ttl;
        speech.timeout = Duration::from_secs(5);
        config.speech = Some(speech);
    }
    let state = AppState::new(store.clone(), config, clock.clone()).unwrap();
    state.set_plugins(plugins);
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Env {
        base,
        store,
        http: reqwest::Client::new(),
        clock,
        _data: data,
        _web: web,
    }
}

impl Env {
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

    /// Posts raw bytes; `who` is `None` for no session.
    async fn audio(
        &self,
        who: Option<&Who>,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .post(format!("{}/api/intake/audio", self.base))
            .header("origin", &self.base)
            .header("content-type", content_type)
            .body(body);
        if let Some(w) = who {
            req = req
                .header("cookie", &w.cookie)
                .header("x-csrf-token", &w.csrf);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    async fn intake(&self, who: &Who, text: &str) -> StatusCode {
        self.http
            .post(format!("{}/api/intake", self.base))
            .header("cookie", &who.cookie)
            .header("origin", &self.base)
            .header("x-csrf-token", &who.csrf)
            .json(&json!({ "text": text }))
            .send()
            .await
            .unwrap()
            .status()
    }

    /// Row counts of every table, to show a call stored nothing.
    async fn row_counts(&self) -> Vec<(String, i64)> {
        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .fetch_all(self.store.pool())
        .await
        .unwrap();
        let mut out = Vec::new();
        for (name,) in tables {
            let (n,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM \"{name}\""
            )))
            .fetch_one(self.store.pool())
            .await
            .unwrap();
            out.push((name, n));
        }
        out
    }
}

#[tokio::test]
async fn transcribes_a_recording_and_stores_nothing() {
    let (url, fake) = fake_speech().await;
    let env = setup(Options {
        speech: Some(url),
        ..Options::default()
    })
    .await;
    let mom = env.sign_in("m_mom").await;
    let before = env.row_counts().await;
    let files_before = std::fs::read_dir(env._data.path()).unwrap().count();

    let (status, body) = env
        .audio(Some(&mom), "audio/webm;codecs=opus", b"OPUSDATA".to_vec())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "text": SECRET_WORDS }));
    {
        let seen = fake.seen.lock().unwrap();
        let get = |n: &str| seen.iter().find(|f| f.0 == n).unwrap().1.clone();
        assert_eq!(get("file"), b"OPUSDATA");
        assert_eq!(get("model"), b"small");
        assert_eq!(get("response_format"), b"json");
    }

    // The same row counts everywhere (sessions and the audit trail included)
    // and nothing new in the data folder.
    assert_eq!(env.row_counts().await, before);
    assert_eq!(
        std::fs::read_dir(env._data.path()).unwrap().count(),
        files_before
    );
    let (_, voice) = env.get(&mom, "/api/intake/voice").await;
    assert_eq!(voice, json!({ "available": true }));
}

#[tokio::test]
async fn needs_a_session_and_an_allowed_type_and_size() {
    let (url, fake) = fake_speech().await;
    let env = setup(Options {
        speech: Some(url),
        ..Options::default()
    })
    .await;
    let mom = env.sign_in("m_mom").await;

    let (status, _) = env.audio(None, "audio/webm", b"x".to_vec()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let unsigned = env
        .http
        .get(format!("{}/api/intake/voice", env.base))
        .send()
        .await
        .unwrap();
    assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED);

    for bad in ["text/plain", "application/json", "video/webm", ""] {
        let (status, body) = env.audio(Some(&mom), bad, b"x".to_vec()).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{bad}");
        assert_eq!(body["error"], "unsupported_type");
    }
    let (status, body) = env.audio(Some(&mom), "audio/ogg", Vec::new()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid"))
    );
    let (status, body) = env
        .audio(Some(&mom), "audio/mp4", vec![0; 5 * 1024 * 1024 + 1])
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::PAYLOAD_TOO_LARGE, Some("too_large"))
    );
    // Exactly the limit is accepted.
    let (status, _) = env
        .audio(Some(&mom), "audio/mp4", vec![0; 5 * 1024 * 1024])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        fake.calls.load(Ordering::SeqCst),
        1,
        "refused clips never reach the speech server"
    );
}

#[tokio::test]
async fn without_a_speech_server_the_route_is_not_found_and_voice_is_off() {
    let env = setup(Options::default()).await;
    let mom = env.sign_in("m_mom").await;
    let (status, body) = env.audio(Some(&mom), "audio/webm", b"x".to_vec()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("not_found"))
    );
    let (_, voice) = env.get(&mom, "/api/intake/voice").await;
    assert_eq!(voice, json!({ "available": false }));
    let admin = env.sign_in("m_admin").await;
    let (_, system) = env.get(&admin, "/api/admin/system").await;
    assert_eq!(system["speech"]["state"], "not_configured");
}

#[tokio::test]
async fn a_failing_speech_server_gives_a_generic_503_and_hides_the_button() {
    let (url, fake) = fake_speech().await;
    let env = setup(Options {
        speech: Some(url),
        health_ttl: Duration::from_secs(60),
        ..Options::default()
    })
    .await;
    let mom = env.sign_in("m_mom").await;
    let admin = env.sign_in("m_admin").await;
    let (_, voice) = env.get(&mom, "/api/intake/voice").await;
    assert_eq!(voice["available"], true);
    let (_, system) = env.get(&admin, "/api/admin/system").await;
    assert_eq!(system["speech"]["state"], "ok");
    assert_eq!(system["speech"]["model"], "small");

    fake.fail.store(true, Ordering::SeqCst);
    let resp = env
        .http
        .post(format!("{}/api/intake/audio", env.base))
        .header("cookie", &mom.cookie)
        .header("origin", &env.base)
        .header("x-csrf-token", &mom.csrf)
        .header("content-type", "audio/wav")
        .body(b"RIFF".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let text = resp.text().await.unwrap();
    assert_eq!(text, r#"{"error":"voice_unavailable"}"#);
    assert!(!text.contains("secret detail"));

    // The failed call is the last outcome, so the button goes away.
    let (_, voice) = env.get(&mom, "/api/intake/voice").await;
    assert_eq!(voice["available"], false);
    let (_, system) = env.get(&admin, "/api/admin/system").await;
    assert_eq!(system["speech"]["state"], "unreachable");
}

#[tokio::test]
async fn health_is_probed_when_no_call_has_been_made() {
    let (url, fake) = fake_speech().await;
    let env = setup(Options {
        speech: Some(url),
        ..Options::default()
    })
    .await;
    let mom = env.sign_in("m_mom").await;
    fake.fail.store(true, Ordering::SeqCst);
    let (_, voice) = env.get(&mom, "/api/intake/voice").await;
    assert_eq!(voice["available"], false);
    fake.fail.store(false, Ordering::SeqCst);
    let (_, voice) = env.get(&mom, "/api/intake/voice").await;
    assert_eq!(voice["available"], true);
}

#[tokio::test]
async fn each_member_has_their_own_limits_on_audio_and_text() {
    let (url, _) = fake_speech().await;
    let env = setup(Options {
        speech: Some(url),
        audio_per_minute: 2,
        text_per_minute: 2,
        ..Options::default()
    })
    .await;
    let mom = env.sign_in("m_mom").await;
    let dad = env.sign_in("m_dad").await;
    for _ in 0..2 {
        let (status, _) = env.audio(Some(&mom), "audio/ogg", b"x".to_vec()).await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, body) = env.audio(Some(&mom), "audio/ogg", b"x".to_vec()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited"))
    );
    let (status, _) = env.audio(Some(&dad), "audio/ogg", b"x".to_vec()).await;
    assert_eq!(status, StatusCode::OK, "another member is not affected");

    for _ in 0..2 {
        assert_eq!(env.intake(&mom, "buy milk").await, StatusCode::OK);
    }
    assert_eq!(
        env.intake(&mom, "buy milk").await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(env.intake(&dad, "buy milk").await, StatusCode::OK);
    // The text limit does not use up the audio limit, nor the reverse.
    let (status, _) = env.audio(Some(&dad), "audio/ogg", b"x".to_vec()).await;
    assert_eq!(status, StatusCode::OK);
}
