//! Member data export and deletion routes (WP-6.4), end to end.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use fa_core::{DataClass, MemberId, Mode, PluginId, Role, Subject};
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, PutOptions, RecordScope, Store};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use url::Url;

/// Monday 7 December 2026, 10:00 UTC.
const START: i64 = 1_796_637_600;

struct Env {
    base: String,
    store: Store,
    http: reqwest::Client,
    clock_secs: Arc<AtomicI64>,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

fn now_at(secs: i64) -> fa_core::Timestamp {
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap()
        .fixed_offset()
}

async fn env() -> Env {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([6; 32]))
        .await
        .unwrap();
    let clock_secs = Arc::new(AtomicI64::new(START));
    let clock: Clock = {
        let secs = clock_secs.clone();
        Arc::new(move || now_at(secs.load(Ordering::SeqCst)))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    let state = AppState::new(store.clone(), config, clock).unwrap();
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Env {
        base,
        store,
        http: reqwest::Client::new(),
        clock_secs,
        _web: web,
    }
}

impl Env {
    fn now(&self) -> fa_core::Timestamp {
        now_at(self.clock_secs.load(Ordering::SeqCst))
    }

    async fn member(&self, id: &str, role: Role) -> MemberId {
        let mid = MemberId::parse(id).unwrap();
        self.store
            .members()
            .insert(
                NewMember {
                    id: mid.clone(),
                    name: id.trim_start_matches("m_").to_owned(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                self.now(),
            )
            .await
            .unwrap();
        mid
    }

    async fn sign_in_at(&self, id: &str, google: Option<fa_core::Timestamp>) -> Who {
        let now = self.now();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: MemberId::parse(id).unwrap(),
                    expires_at: now + chrono::Duration::days(1),
                    google_auth_at: google,
                },
                now,
            )
            .await
            .unwrap();
        let cookie = format!("fa_session={}", token.as_str());
        let me = self
            .http
            .get(format!("{}/api/me", self.base))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        let body: Value = me.json().await.unwrap();
        Who {
            cookie,
            csrf: body["csrf_token"].as_str().unwrap().to_owned(),
        }
    }

    /// A session that began with a Google sign-in just now.
    async fn sign_in(&self, id: &str) -> Who {
        self.sign_in_at(id, Some(self.now())).await
    }

    async fn post_raw(&self, who: &Who, path: &str, body: Value) -> reqwest::Response {
        self.http
            .request(Method::POST, format!("{}{path}", self.base))
            .header("cookie", &who.cookie)
            .header("origin", &self.base)
            .header("x-csrf-token", &who.csrf)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn post(&self, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
        let resp = self.post_raw(who, path, body).await;
        let status = resp.status();
        (status, resp.json().await.unwrap_or(Value::Null))
    }
}

async fn put_secret(env: &Env, member: &str) {
    env.store
        .records()
        .put(
            &RecordScope::owner(
                PluginId::parse("notes").unwrap(),
                Subject::Member(MemberId::parse(member).unwrap()),
            ),
            "items",
            "r1",
            &json!({"text": format!("secret of {member}")}),
            PutOptions {
                data_class: DataClass::Sensitive,
                private: false,
                schema: 1,
            },
            env.now(),
        )
        .await
        .unwrap();
}

/// Admin Ana, admin Ben, adult Nan.
async fn family() -> Env {
    let env = env().await;
    env.member("m_ana", Role::Admin).await;
    env.member("m_ben", Role::Admin).await;
    env.member("m_nan", Role::Adult).await;
    put_secret(&env, "m_nan").await;
    put_secret(&env, "m_ben").await;
    env
}

#[tokio::test]
async fn an_admin_downloads_the_archive_and_it_is_audited() {
    let env = family().await;
    let ana = env.sign_in("m_ana").await;
    let resp = env
        .post_raw(&ana, "/api/members/m_nan/export", json!({}))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-type"], "application/x-tar");
    assert!(
        resp.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("nan")
    );
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let bytes = resp.bytes().await.unwrap();
    let mut text = String::new();
    for e in tar::Archive::new(bytes.as_ref()).entries().unwrap() {
        std::io::Read::read_to_string(&mut e.unwrap(), &mut text).unwrap();
    }
    assert!(text.contains("secret of m_nan"));
    assert!(!text.contains("secret of m_ben"));
    let log = env
        .store
        .audit()
        .for_subject(
            &Subject::Member(MemberId::parse("m_nan").unwrap()),
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].actor, Some(MemberId::parse("m_ana").unwrap()));
    // Unknown member.
    let (status, _) = env.post(&ana, "/api/members/m_zed/export", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn non_admins_and_stale_sign_ins_are_refused() {
    let env = family().await;
    let nan = env.sign_in("m_nan").await;
    for (path, body) in [
        ("/api/members/m_nan/export", json!({})),
        ("/api/members/m_ben/delete", json!({"name": "ben"})),
    ] {
        let (status, body) = env.post(&nan, path, body).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("not_admin")),
            "{path}"
        );
    }
    // No Google sign-in at all (a PIN session).
    let pin = env.sign_in_at("m_ana", None).await;
    let (status, body) = env.post(&pin, "/api/members/m_nan/export", json!({})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("google_sign_in_required"))
    );
    // A sign-in older than 15 minutes.
    let ana = env.sign_in("m_ana").await;
    env.clock_secs.fetch_add(16 * 60, Ordering::SeqCst);
    for (path, body) in [
        ("/api/members/m_nan/export", json!({})),
        ("/api/members/m_nan/delete", json!({"name": "nan"})),
    ] {
        let (status, body) = env.post(&ana, path, body).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("recent_sign_in_required")),
            "{path}"
        );
    }
    assert!(
        env.store
            .members()
            .get(&MemberId::parse("m_nan").unwrap())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn delete_needs_the_name_and_refuses_the_last_admin() {
    let env = family().await;
    let ana = env.sign_in("m_ana").await;
    let (status, body) = env
        .post(&ana, "/api/members/m_nan/delete", json!({"name": "Nana"}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("name_mismatch"))
    );
    let (status, body) = env
        .post(&ana, "/api/members/m_nan/delete", json!({"name": "nan"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["deleted"], "m_nan");
    assert!(body["backups"].as_str().unwrap().contains("backups"));
    let nan = MemberId::parse("m_nan").unwrap();
    assert!(env.store.members().get(&nan).await.unwrap().is_none());
    assert!(
        env.store
            .records()
            .subjects(&PluginId::parse("notes").unwrap())
            .await
            .unwrap()
            .iter()
            .all(|s| s.as_str() != "m_nan")
    );
    // Ben's data is untouched.
    assert_eq!(
        env.store
            .records()
            .count(&PluginId::parse("notes").unwrap())
            .await
            .unwrap(),
        1
    );

    // Ana deletes Ben, leaving herself the only admin; then she cannot go.
    let (status, _) = env
        .post(&ana, "/api/members/m_ben/delete", json!({"name": "ben"}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = env
        .post(&ana, "/api/members/m_ana/delete", json!({"name": "ana"}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("last_admin"))
    );
    assert!(
        env.store
            .members()
            .get(&MemberId::parse("m_ana").unwrap())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn the_routes_sit_behind_the_csrf_checks() {
    let env = family().await;
    let ana = env.sign_in("m_ana").await;
    let resp = env
        .http
        .post(format!("{}/api/members/m_nan/export", env.base))
        .header("cookie", &ana.cookie)
        .header("origin", &env.base)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let resp = env
        .http
        .post(format!("{}/api/members/m_nan/delete", env.base))
        .header("cookie", &ana.cookie)
        .header("origin", "http://evil.example")
        .header("x-csrf-token", &ana.csrf)
        .json(&json!({"name": "nan"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(
        env.store
            .members()
            .get(&MemberId::parse("m_nan").unwrap())
            .await
            .unwrap()
            .is_some()
    );
}
