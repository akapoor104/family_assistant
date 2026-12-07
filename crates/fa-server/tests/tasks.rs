//! Tasks routes end to end through the router (WP-2.5): the Today list, the
//! approver flow, requests, and `404` for members who may not see a task.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use fa_core::{HouseholdId, MemberId, Mode, Role};
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use url::Url;

/// Monday 7 December 2026, 10:00 UTC.
const START: i64 = 1_796_637_600;

struct Env {
    base: String,
    store: Store,
    http: reqwest::Client,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
}

fn now() -> fa_core::Timestamp {
    chrono::DateTime::from_timestamp(START, 0)
        .unwrap()
        .fixed_offset()
}

async fn env() -> Env {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([8; 32]))
        .await
        .unwrap();
    let secs = Arc::new(AtomicI64::new(START));
    let clock: Clock = Arc::new(move || {
        chrono::DateTime::from_timestamp(secs.load(Ordering::SeqCst), 0)
            .unwrap()
            .fixed_offset()
    });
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
        _web: web,
    }
}

impl Env {
    async fn member(&self, id: &str, role: Role) -> Who {
        let mid = MemberId::parse(id).unwrap();
        self.store
            .members()
            .insert(
                NewMember {
                    id: mid.clone(),
                    name: id.trim_start_matches("m_").to_owned(),
                    role,
                    mode: if role == Role::Child {
                        Mode::Kid
                    } else {
                        Mode::Standard
                    },
                    birth_year: None,
                    email: (role != Role::Child).then(|| format!("{id}@example.org")),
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
                    member_id: mid,
                    expires_at: now() + chrono::Duration::days(1),
                    google_auth_at: Some(now()),
                },
                now(),
            )
            .await
            .unwrap();
        let cookie = format!("fa_session={}", token.as_str());
        let me = self.send(Method::GET, "/api/me", &cookie, None, None).await;
        Who {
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
        Reply {
            status,
            body: resp.json().await.unwrap_or(Value::Null),
        }
    }

    async fn get(&self, w: &Who, path: &str) -> Reply {
        self.send(Method::GET, path, &w.cookie, None, None).await
    }
    async fn post(&self, w: &Who, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, &w.cookie, Some(&w.csrf), Some(body))
            .await
    }
    async fn patch(&self, w: &Who, path: &str, body: Value) -> Reply {
        self.send(Method::PATCH, path, &w.cookie, Some(&w.csrf), Some(body))
            .await
    }
    async fn delete(&self, w: &Who, path: &str) -> Reply {
        self.send(Method::DELETE, path, &w.cookie, Some(&w.csrf), None)
            .await
    }
}

fn id_of(r: &Reply) -> String {
    r.body["id"].as_str().unwrap().to_owned()
}

/// Mom (guardian of the kid), dad, the kid, and an unrelated adult.
async fn family(e: &Env) -> (Who, Who, Who, Who) {
    let mom = e.member("m_mom", Role::Adult).await;
    let dad = e.member("m_dad", Role::Adult).await;
    let kid = e.member("m_kid", Role::Child).await;
    let other = e.member("m_other", Role::Adult).await;
    let home = HouseholdId::parse("h_home").unwrap();
    e.store
        .households()
        .insert(&home, "Home", now())
        .await
        .unwrap();
    for m in ["m_mom", "m_dad", "m_kid"] {
        e.store
            .households()
            .add_member(&home, &MemberId::parse(m).unwrap(), now())
            .await
            .unwrap();
    }
    e.store
        .relations()
        .link_guardian(
            &MemberId::parse("m_mom").unwrap(),
            &MemberId::parse("m_kid").unwrap(),
            now(),
        )
        .await
        .unwrap();
    (mom, dad, kid, other)
}

#[tokio::test]
async fn signed_out_gets_401() {
    let e = env().await;
    let r = e
        .send(
            Method::GET,
            "/api/tasks/today",
            "fa_session=nope",
            None,
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn today_list_with_approval_flow() {
    let e = env().await;
    let (mom, dad, kid, other) = family(&e).await;

    // Mom asks the kid to clean their room by today; she approves.
    let made = e
        .post(
            &mom,
            "/api/tasks",
            json!({ "title": "Clean your room", "assignee": "m_kid", "approver": "m_mom", "due": "2026-12-07" }),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    assert_eq!(made.body["state"], "open");
    let id = id_of(&made);

    let today = e.get(&kid, "/api/tasks/today").await;
    assert_eq!(today.status, StatusCode::OK);
    assert_eq!(today.body["today"].as_array().unwrap().len(), 1);
    assert_eq!(today.body["today"][0]["title"], "Clean your room");
    assert_eq!(today.body["today"][0]["can_complete"], true);
    assert_eq!(today.body["today"][0]["can_approve"], false);

    // The kid cannot approve; dad and the stranger cannot see the task at all.
    assert_eq!(
        e.post(&kid, &format!("/api/tasks/{id}/approve"), json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    for who in [&dad, &other] {
        assert_eq!(
            e.get(who, &format!("/api/tasks/{id}")).await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            e.post(who, &format!("/api/tasks/{id}/complete"), json!({}))
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }

    let done = e
        .post(&kid, &format!("/api/tasks/{id}/complete"), json!({}))
        .await;
    assert_eq!(done.body["state"], "awaiting_approval");
    // Gone from the kid's Today, present on mom's as an approval.
    let today = e.get(&kid, "/api/tasks/today").await;
    assert!(today.body["today"].as_array().unwrap().is_empty());
    let moms = e.get(&mom, "/api/tasks/today").await;
    assert_eq!(moms.body["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(moms.body["approvals"][0]["can_approve"], true);

    // Send back, finish again, approve.
    let back = e
        .post(&mom, &format!("/api/tasks/{id}/send-back"), json!({}))
        .await;
    assert_eq!(back.body["state"], "open");
    e.post(&kid, &format!("/api/tasks/{id}/complete"), json!({}))
        .await;
    let ok = e
        .post(&mom, &format!("/api/tasks/{id}/approve"), json!({}))
        .await;
    assert_eq!(ok.body["state"], "done");
    assert_eq!(
        e.post(&mom, &format!("/api/tasks/{id}/approve"), json!({}))
            .await
            .status,
        StatusCode::CONFLICT
    );
    let kids_today = e.get(&kid, "/api/tasks/today").await;
    assert_eq!(kids_today.body["done_today"], 1);
    let done_list = e.get(&kid, "/api/tasks?filter=done").await;
    assert_eq!(done_list.body["tasks"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn requests_outside_the_household_are_accepted_or_declined() {
    let e = env().await;
    let (mom, _dad, _kid, other) = family(&e).await;
    let asked = e
        .post(
            &mom,
            "/api/tasks",
            json!({ "title": "Water the plants", "assignee": "m_other" }),
        )
        .await;
    assert_eq!(asked.body["state"], "requested");
    let id = id_of(&asked);
    let theirs = e.get(&other, "/api/tasks/today").await;
    assert_eq!(theirs.body["requests"].as_array().unwrap().len(), 1);
    assert_eq!(theirs.body["requests"][0]["can_answer"], true);
    // The requester cannot answer for them.
    assert_eq!(
        e.post(&mom, &format!("/api/tasks/{id}/accept"), json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let ok = e
        .post(&other, &format!("/api/tasks/{id}/accept"), json!({}))
        .await;
    assert_eq!(ok.body["state"], "open");

    let second = e
        .post(
            &mom,
            "/api/tasks",
            json!({ "title": "Mow", "assignee": "m_other" }),
        )
        .await;
    let no = e
        .post(
            &other,
            &format!("/api/tasks/{}/decline", id_of(&second)),
            json!({}),
        )
        .await;
    assert_eq!(no.body["state"], "declined");
    // The requester sees both under "created".
    let created = e
        .get(&mom, "/api/tasks?filter=upcoming&scope=created")
        .await;
    assert_eq!(created.body["tasks"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn guardians_see_their_childrens_tasks_and_plain_tasks_are_editable() {
    let e = env().await;
    let (mom, dad, kid, _other) = family(&e).await;
    let made = e
        .post(
            &kid,
            "/api/tasks",
            json!({ "title": "Homework", "due": "2026-12-09" }),
        )
        .await;
    let id = id_of(&made);
    let moms = e
        .get(&mom, "/api/tasks?filter=upcoming&scope=children")
        .await;
    assert_eq!(moms.body["tasks"].as_array().unwrap().len(), 1);
    let dads = e
        .get(&dad, "/api/tasks?filter=upcoming&scope=children")
        .await;
    assert!(dads.body["tasks"].as_array().unwrap().is_empty());
    assert_eq!(
        e.get(&dad, &format!("/api/tasks/{id}")).await.status,
        StatusCode::NOT_FOUND
    );

    // Only the creator edits and deletes.
    assert_eq!(
        e.patch(&mom, &format!("/api/tasks/{id}"), json!({ "title": "x" }))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let edited = e
        .patch(
            &kid,
            &format!("/api/tasks/{id}"),
            json!({ "title": "Maths homework", "due": null }),
        )
        .await;
    assert_eq!(edited.body["title"], "Maths homework");
    assert_eq!(edited.body["due"], Value::Null);
    assert_eq!(
        e.patch(
            &kid,
            &format!("/api/tasks/{id}"),
            json!({ "assignee": "m_mom" })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        e.delete(&kid, &format!("/api/tasks/{id}")).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        e.get(&kid, &format!("/api/tasks/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn sensitive_plain_tasks_are_sealed_and_input_is_validated() {
    let e = env().await;
    let (mom, _dad, kid, _other) = family(&e).await;
    let made = e
        .post(
            &mom,
            "/api/tasks",
            json!({ "title": "Test results at 3", "data_class": "sensitive", "assignee": "m_kid", "approver": "m_mom" }),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    // The creator (owner) sees the real title; the kid (assignee) does not.
    assert_eq!(made.body["title"], "Test results at 3");
    let id = id_of(&made);
    assert_eq!(
        e.get(&kid, &format!("/api/tasks/{id}")).await.body["title"],
        "Private reminder"
    );
    // The title in the database is sealed.
    let task = e
        .store
        .tasks()
        .get(&fa_core::TaskId::parse(&id).unwrap())
        .await
        .unwrap()
        .unwrap();
    let (plain, sealed) = e
        .store
        .tasks()
        .stored_title(&task.id)
        .await
        .unwrap()
        .unwrap();
    assert!(plain.is_none() && sealed.is_some());
    // Bad input is a 400.
    assert_eq!(
        e.post(
            &mom,
            "/api/tasks",
            json!({ "title": "x", "approver": "m_other" })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        e.post(&mom, "/api/tasks", json!({ "nope": 1 }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        e.get(&mom, "/api/tasks?filter=sometime").await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_sensitive_title_is_for_its_owner_only() {
    use fa_core::{DataClass, Subject, TaskId};
    use fa_store::{Task, TaskState};
    let e = env().await;
    let (mom, dad, kid, _other) = family(&e).await;
    let mk = |id: &str, owner: &str| Task {
        id: TaskId::parse(id).unwrap(),
        owner: Subject::parse(owner).unwrap(),
        source: "core".into(),
        source_ref: id.into(),
        occurrence: 1,
        assignee: MemberId::parse("m_kid").unwrap(),
        requester: None,
        approver: None,
        title: "Dose of the secret medicine".into(),
        public_title: Some("Health reminder".into()),
        data_class: DataClass::Sensitive,
        severity: "info".into(),
        due: Some("2026-12-07".into()),
        anchor_due: None,
        recurrence: None,
        link: None,
        state: TaskState::Open,
        external_calendar_id: None,
        reminded_at: None,
        completed_at: None,
        created_at: now(),
        updated_at: now(),
    };
    // Mom's own sensitive task for the kid, and one owned by the household.
    e.store.tasks().insert(&mk("tsk_m", "m_mom")).await.unwrap();
    e.store
        .tasks()
        .insert(&mk("tsk_h", "h_home"))
        .await
        .unwrap();

    // The assignee is not the owner: outward title, and no `source`.
    let r = e.get(&kid, "/api/tasks?filter=today").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let rows = r.body["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{}", r.body);
    for row in rows {
        assert_eq!(row["title"], "Health reminder");
        assert!(row["source"].is_null());
    }
    // Mom owns one and is an adult of the household that owns the other.
    let r = e.get(&mom, "/api/tasks?filter=today&scope=children").await;
    let rows = r.body["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{}", r.body);
    for row in rows {
        assert_eq!(row["title"], "Dose of the secret medicine");
        assert_eq!(row["source"], "core");
    }
    // Dad is an adult of the household too, so he sees only that one's title.
    let r = e.get(&dad, "/api/tasks?filter=today&scope=children").await;
    for row in r.body["tasks"].as_array().unwrap() {
        assert_eq!(row["title"], "Health reminder");
    }
}
