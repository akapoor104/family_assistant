//! Connecting Google Calendar from Settings (WP-3.3), end to end through the
//! router against a fake Google: the consent URL, the callback on the same
//! address as sign-in, the first sync, and disconnecting (revoke and delete).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode as AxStatus;
use axum::routing::{delete, post};
use axum::{Form, Json, Router};
use fa_core::{DataClass, MemberId, Mode, Role, Subject, TaskId};
use fa_google::GoogleEndpoints;
use fa_notify::{Config, Notifier};
use fa_server::{AppState, Clock, GoogleConfig, SecretString, ServerConfig, router};
use fa_store::{GoogleScope, MasterKey, NewMember, NewSession, Store, Task, TaskState};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use url::Url;

/// Monday 7 December 2026, 10:00 UTC.
const START: i64 = 1_796_637_600;

fn now() -> fa_core::Timestamp {
    chrono::DateTime::from_timestamp(START, 0)
        .unwrap()
        .fixed_offset()
}

#[derive(Default)]
struct Fake {
    token_calls: Vec<HashMap<String, String>>,
    revoked: Vec<String>,
    events: Vec<(String, Value)>,
    deleted: Vec<String>,
    revoke_down: bool,
    /// The scope Google says was granted (default: calendar).
    scope: Option<String>,
}

type Shared = Arc<Mutex<Fake>>;

async fn token(State(f): State<Shared>, Form(form): Form<HashMap<String, String>>) -> Json<Value> {
    let mut f = f.lock().unwrap();
    f.token_calls.push(form.clone());
    if form["grant_type"] == "authorization_code" {
        Json(json!({
            "access_token": "at-code",
            "refresh_token": "rt-1",
            "expires_in": 3599,
            "scope": f.scope.clone().unwrap_or_else(|| "https://www.googleapis.com/auth/calendar.events".into()),
        }))
    } else {
        Json(json!({"access_token": "at-refreshed", "expires_in": 3599}))
    }
}

async fn revoke(State(f): State<Shared>, Form(form): Form<HashMap<String, String>>) -> AxStatus {
    let mut f = f.lock().unwrap();
    if f.revoke_down {
        return AxStatus::SERVICE_UNAVAILABLE;
    }
    f.revoked.push(form["token"].clone());
    AxStatus::OK
}

async fn create_event(State(f): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    let mut f = f.lock().unwrap();
    let id = format!("ev{}", f.events.len() + 1);
    f.events.push((id.clone(), body));
    Json(json!({"id": id}))
}

async fn delete_event(
    State(f): State<Shared>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> AxStatus {
    f.lock().unwrap().deleted.push(id);
    AxStatus::NO_CONTENT
}

struct Env {
    base: String,
    store: Store,
    fake: Shared,
    http: reqwest::Client,
    _web: tempfile::TempDir,
}

async fn env() -> Env {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();

    // The fake Google.
    let fake: Shared = Arc::default();
    let g = Router::new()
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .route("/calendar/v3/calendars/primary/events", post(create_event))
        .route(
            "/calendar/v3/calendars/primary/events/{id}",
            delete(delete_event),
        )
        .with_state(fake.clone());
    let gl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let google = format!("http://{}", gl.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(gl, g).await.unwrap() });

    let store = Store::open_in_memory(&MasterKey::from_bytes([8; 32]))
        .await
        .unwrap();
    let clock: Clock = Arc::new(now);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.google = Some(GoogleConfig {
        issuer: Url::parse(&google).unwrap(),
        client_id: "client-id".into(),
        client_secret: SecretString::new("client-secret"),
    });
    let u = |p: &str| Url::parse(&format!("{google}{p}")).unwrap();
    config.google_endpoints = GoogleEndpoints {
        auth_url: u("/auth"),
        token_url: u("/token"),
        revoke_url: u("/revoke"),
        api_base: u("/"),
    };
    let notifier = Notifier::new(
        store.clone(),
        Config::new(config.timezone, base.clone()),
        clock.clone(),
    );
    let support =
        fa_server::google::build(store.clone(), &config, notifier, clock.clone()).unwrap();
    let state = AppState::new(store.clone(), config, clock).unwrap();
    state.set_google(support.unwrap());
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Env {
        base,
        store,
        fake,
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
        _web: web,
    }
}

struct Who {
    id: MemberId,
    cookie: String,
    csrf: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
    location: Option<String>,
}

impl Env {
    async fn member(&self, id: &str, google_sign_in: bool) -> Who {
        let mid = MemberId::parse(id).unwrap();
        self.store
            .members()
            .insert(
                NewMember {
                    id: mid.clone(),
                    name: id.trim_start_matches("m_").to_owned(),
                    role: Role::Adult,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                now(),
            )
            .await
            .unwrap();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: mid.clone(),
                    expires_at: now() + chrono::Duration::days(1),
                    google_auth_at: google_sign_in.then(now),
                },
                now(),
            )
            .await
            .unwrap();
        let cookie = format!("fa_session={}", token.as_str());
        let me = self.send(Method::GET, "/api/me", &cookie, None, None).await;
        Who {
            id: mid,
            csrf: me.body["csrf_token"].as_str().unwrap().to_owned(),
            cookie,
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        cookie: &str,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> Reply {
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.base))
            .header("cookie", cookie);
        if method != Method::GET {
            req = req.header("origin", &self.base);
        }
        if let Some(t) = csrf {
            req = req.header("x-csrf-token", t);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let location = resp
            .headers()
            .get("location")
            .map(|v| v.to_str().unwrap().to_owned());
        Reply {
            status,
            body: resp.json().await.unwrap_or(Value::Null),
            location,
        }
    }

    async fn api(&self, w: &Who, method: Method, path: &str, body: Option<Value>) -> Reply {
        self.send(method, path, &w.cookie, Some(&w.csrf), body)
            .await
    }

    /// Starts a consent and returns Google's `state` for the callback.
    async fn start(&self, w: &Who, features: &[&str]) -> (String, HashMap<String, String>) {
        let r = self
            .api(
                w,
                Method::POST,
                "/api/google/connect",
                Some(json!({"features": features})),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        let url = Url::parse(r.body["url"].as_str().unwrap()).unwrap();
        let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
        (q["state"].clone(), q)
    }

    async fn add_task(&self, who: &MemberId, title: &str, class: DataClass) {
        self.store
            .tasks()
            .insert(&Task {
                id: TaskId::parse("tsk_one").unwrap(),
                owner: Subject::from(who.clone()),
                source: "core".into(),
                source_ref: "tsk_one".into(),
                occurrence: 1,
                assignee: who.clone(),
                requester: None,
                approver: None,
                title: title.into(),
                public_title: None,
                data_class: class,
                severity: "info".into(),
                due: Some("2026-12-10".into()),
                anchor_due: Some("2026-12-10".into()),
                recurrence: None,
                link: None,
                state: TaskState::Open,
                external_calendar_id: None,
                reminded_at: None,
                completed_at: None,
                created_at: now(),
                updated_at: now(),
            })
            .await
            .unwrap();
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..100 {
        if ready() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn consent_is_incremental_callback_connects_and_the_first_sync_runs() {
    let env = env().await;
    let w = env.member("m_parent1", true).await;

    // Nothing is connected, and nothing was asked of Google.
    let r = env.api(&w, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["available"], true);
    assert_eq!(r.body["can_connect"], true);
    assert_eq!(r.body["features"][0]["name"], "calendar");
    assert_eq!(r.body["features"][0]["connected"], false);
    assert!(env.fake.lock().unwrap().token_calls.is_empty());

    env.add_task(&w.id, "Statin refill, Dr Okafor", DataClass::Sensitive)
        .await;

    let (state, q) = env.start(&w, &["calendar"]).await;
    assert_eq!(q["include_granted_scopes"], "true");
    assert_eq!(q["access_type"], "offline");
    assert_eq!(
        q["scope"],
        "https://www.googleapis.com/auth/calendar.events"
    );
    assert_eq!(
        q["redirect_uri"],
        format!("{}/auth/google/callback", env.base)
    );
    assert_eq!(q["login_hint"], "m_parent1@example.org");
    assert!(env.store.google().get(&w.id).await.unwrap().is_none());

    // Google sends the browser back to the sign-in callback address.
    let r = env
        .send(
            Method::GET,
            &format!("/auth/google/callback?code=the-code&state={state}"),
            &w.cookie,
            None,
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location.as_deref(), Some("/settings?google=connected"));
    let grant = env.store.google().get(&w.id).await.unwrap().unwrap();
    assert_eq!(grant.scopes, [GoogleScope::Calendar].into());
    assert_eq!(
        env.store
            .google()
            .refresh_token(&w.id)
            .await
            .unwrap()
            .unwrap()
            .as_slice(),
        b"rt-1"
    );
    {
        let f = env.fake.lock().unwrap();
        assert_eq!(f.token_calls[0]["code"], "the-code");
        assert_eq!(f.token_calls[0]["client_secret"], "client-secret");
    }
    // The state is single use.
    let again = env
        .send(
            Method::GET,
            &format!("/auth/google/callback?code=the-code&state={state}"),
            &w.cookie,
            None,
            None,
        )
        .await;
    assert!(again.location.unwrap().starts_with("/?login_error="));

    // The first sync runs by itself, and the sensitive task goes out generic.
    until("the first event", || {
        !env.fake.lock().unwrap().events.is_empty()
    })
    .await;
    let body = env.fake.lock().unwrap().events[0].1.to_string();
    assert!(body.contains("Private reminder"), "{body}");
    assert!(
        !body.contains("Statin") && !body.contains("Okafor"),
        "{body}"
    );

    let r = env.api(&w, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["features"][0]["connected"], true);
    assert_eq!(r.body["features"][1]["connected"], false);
    assert_eq!(r.body["features"][0]["broken"], false);

    // Disconnect: the event is removed, the token revoked and deleted.
    let r = env
        .api(&w, Method::DELETE, "/api/google/calendar", None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["cleaned"], true);
    {
        let f = env.fake.lock().unwrap();
        assert_eq!(f.deleted, ["ev1"]);
        assert_eq!(f.revoked, ["rt-1"]);
    }
    assert!(env.store.google().get(&w.id).await.unwrap().is_none());
    assert!(env.store.secrets().names().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_revoke_keeps_the_token_so_the_member_can_try_again() {
    let env = env().await;
    let w = env.member("m_parent1", true).await;
    let (state, _) = env.start(&w, &["calendar"]).await;
    env.send(
        Method::GET,
        &format!("/auth/google/callback?code=c&state={state}"),
        &w.cookie,
        None,
        None,
    )
    .await;
    env.fake.lock().unwrap().revoke_down = true;
    let r = env
        .api(&w, Method::DELETE, "/api/google/calendar", None)
        .await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY);
    assert!(env.store.google().get(&w.id).await.unwrap().is_some());
    env.fake.lock().unwrap().revoke_down = false;
    let r = env
        .api(&w, Method::DELETE, "/api/google/calendar", None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(env.store.google().get(&w.id).await.unwrap().is_none());
}

#[tokio::test]
async fn an_admin_connects_drive_backup_alone_and_one_admin_at_a_time() {
    let env = env().await;
    let admin = env.member("m_admin1", true).await;
    let admin2 = env.member("m_admin2", true).await;
    let adult = env.member("m_adult1", true).await;
    for id in [&admin.id, &admin2.id] {
        env.store
            .members()
            .set_role(id, Role::Admin, now())
            .await
            .unwrap();
    }
    env.fake.lock().unwrap().scope = Some("https://www.googleapis.com/auth/drive.file".into());

    // Drive is for admins only, and a consent of its own.
    let r = env
        .api(
            &adult,
            Method::POST,
            "/api/google/connect",
            Some(json!({"features": ["drive"]})),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = env
        .api(
            &admin,
            Method::POST,
            "/api/google/connect",
            Some(json!({"features": ["drive", "calendar"]})),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = env.api(&adult, Method::GET, "/api/google", None).await;
    assert!(r.body.get("drive").is_none());
    let r = env.api(&admin, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["drive"]["connected"], false);

    // Only the narrow scope is asked for.
    let (state, q) = env.start(&admin, &["drive"]).await;
    assert_eq!(q["scope"], "https://www.googleapis.com/auth/drive.file");
    let r = env
        .send(
            Method::GET,
            &format!("/auth/google/callback?code=c&state={state}"),
            &admin.cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        r.location.as_deref(),
        Some("/settings/system?drive=connected")
    );
    let grant = env.store.google().get(&admin.id).await.unwrap().unwrap();
    assert_eq!(grant.scopes, [GoogleScope::Drive].into());

    let r = env.api(&admin, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["drive"]["connected"], true);
    assert_eq!(r.body["drive"]["mine"], true);
    assert_eq!(r.body["drive"]["failure"], Value::Null);
    let r = env.api(&admin2, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["drive"]["connected"], true);
    assert_eq!(r.body["drive"]["mine"], false);

    // A second admin cannot take it over, nor switch it off.
    let r = env
        .api(
            &admin2,
            Method::POST,
            "/api/google/connect",
            Some(json!({"features": ["drive"]})),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.body["error"], "drive_connected_by_another_admin");
    env.store
        .drive_backup()
        .record_failure(now(), fa_store::DriveFailure::Unreachable)
        .await
        .unwrap();
    let r = env
        .api(&admin2, Method::DELETE, "/api/google/drive", None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(env.store.google().get(&admin.id).await.unwrap().is_some());
    assert!(env.store.drive_backup().state().await.unwrap().failing());

    // How the last copy went shows to the admin, as a code.
    let r = env.api(&admin, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["drive"]["failure"], "unreachable");

    // Turning it off revokes the token and forgets the status.
    let r = env
        .api(&admin, Method::DELETE, "/api/google/drive", None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(env.store.google().get(&admin.id).await.unwrap().is_none());
    assert_eq!(env.fake.lock().unwrap().revoked, ["rt-1"]);
    assert!(!env.store.drive_backup().state().await.unwrap().failing());
}

#[tokio::test]
async fn refusals() {
    let env = env().await;
    let w = env.member("m_parent1", true).await;
    let other = env.member("m_parent2", true).await;
    let pin = env.member("m_pinuser", false).await;

    // A session without Google sign-in (a PIN session) cannot connect.
    let r = env
        .api(
            &pin,
            Method::POST,
            "/api/google/connect",
            Some(json!({"features": ["calendar"]})),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.body["error"], "google_sign_in_required");
    let r = env.api(&pin, Method::GET, "/api/google", None).await;
    assert_eq!(r.body["can_connect"], false);

    // Only calendar and tasks from Settings; nothing empty or unknown.
    for features in [json!([]), json!(["drive"]), json!(["calendar", "mail"])] {
        let r = env
            .api(
                &w,
                Method::POST,
                "/api/google/connect",
                Some(json!({"features": features})),
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{features}");
    }
    let r = env.api(&w, Method::DELETE, "/api/google/drive", None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // The callback must come back in the browser of the member who asked.
    let (state, _) = env.start(&w, &["calendar"]).await;
    let r = env
        .send(
            Method::GET,
            &format!("/auth/google/callback?code=c&state={state}"),
            &other.cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        r.location.as_deref(),
        Some("/settings?google_error=expired")
    );
    assert!(env.store.google().get(&w.id).await.unwrap().is_none());
    assert!(env.store.google().get(&other.id).await.unwrap().is_none());
    assert!(env.fake.lock().unwrap().token_calls.is_empty());

    // Declining on Google's page connects nothing.
    let (state, _) = env.start(&w, &["calendar"]).await;
    let r = env
        .send(
            Method::GET,
            &format!("/auth/google/callback?error=access_denied&state={state}"),
            &w.cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        r.location.as_deref(),
        Some("/settings?google_error=cancelled")
    );
    assert!(env.store.google().get(&w.id).await.unwrap().is_none());

    // Not signed in at all.
    let r = env
        .http
        .get(format!("{}/api/google", env.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}
