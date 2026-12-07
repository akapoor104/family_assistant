//! Members, households, guardian links, devices, PIN login and delegate
//! grants, end to end through the router (WP-2.1).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use fa_core::{MemberId, Mode, PluginId, Role};
use fa_server::{AppState, Clock, LoginLimits, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::{Method, StatusCode, header::HeaderMap};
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

struct Reply {
    status: StatusCode,
    body: Value,
    headers: HeaderMap,
}

fn now_at(secs: i64) -> fa_core::Timestamp {
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap()
        .fixed_offset()
}

async fn env() -> Env {
    env_with(|_| {}).await
}

async fn env_with(tweak: impl FnOnce(&mut ServerConfig)) -> Env {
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
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    tweak(&mut config);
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

    fn advance(&self, minutes: i64) {
        self.clock_secs.fetch_add(minutes * 60, Ordering::SeqCst);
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
                    mode: if role == Role::Child {
                        Mode::Kid
                    } else {
                        Mode::Standard
                    },
                    birth_year: None,
                    email: (role != Role::Child).then(|| format!("{id}@example.org")),
                },
                self.now(),
            )
            .await
            .unwrap();
        mid
    }

    async fn who_from_cookie(&self, cookie: String) -> Who {
        let me = self
            .send(Method::GET, "/api/me", Some(&cookie), None, None)
            .await;
        assert_eq!(me.status, StatusCode::OK, "{:?}", me.body);
        Who {
            cookie,
            csrf: me.body["csrf_token"].as_str().unwrap().to_owned(),
        }
    }

    /// A session that began with a Google sign-in just now.
    async fn sign_in(&self, id: &str) -> Who {
        let now = self.now();
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: MemberId::parse(id).unwrap(),
                    expires_at: now + chrono::Duration::days(1),
                    google_auth_at: Some(now),
                },
                now,
            )
            .await
            .unwrap();
        self.who_from_cookie(format!("fa_session={}", token.as_str()))
            .await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        cookie: Option<&str>,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> Reply {
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.base));
        if let Some(c) = cookie {
            req = req.header("cookie", c);
        }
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
        let headers = resp.headers().clone();
        let body = resp.json().await.unwrap_or(Value::Null);
        Reply {
            status,
            body,
            headers,
        }
    }

    async fn get(&self, who: &Who, path: &str) -> Reply {
        self.send(Method::GET, path, Some(&who.cookie), None, None)
            .await
    }

    async fn post(&self, who: &Who, path: &str, body: Value) -> Reply {
        self.send(
            Method::POST,
            path,
            Some(&who.cookie),
            Some(&who.csrf),
            Some(body),
        )
        .await
    }

    async fn delete(&self, who: &Who, path: &str) -> Reply {
        self.send(
            Method::DELETE,
            path,
            Some(&who.cookie),
            Some(&who.csrf),
            None,
        )
        .await
    }

    /// Enrols the browser of `admin` as a shared device; returns its cookie.
    async fn enrol_shared(&self, admin: &Who) -> String {
        let r = self
            .post(
                admin,
                "/api/devices",
                json!({"name": "Kitchen", "kind": "shared"}),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
        device_cookie(&r)
    }

    async fn pin_login(&self, device: &str, member: &str, pin: &str) -> Reply {
        self.send(
            Method::POST,
            "/api/pin/login",
            Some(device),
            None,
            Some(json!({"member_id": member, "pin": pin})),
        )
        .await
    }

    async fn profiles(&self, device: &str) -> Reply {
        self.send(Method::GET, "/api/pin/profiles", Some(device), None, None)
            .await
    }
}

fn set_cookie(r: &Reply, name: &str) -> Option<String> {
    r.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(str::to_owned)
}

fn device_cookie(r: &Reply) -> String {
    let c = set_cookie(r, "fa_device").expect("device cookie");
    c.split(';').next().unwrap().to_owned()
}

fn session_cookie(r: &Reply) -> String {
    let c = set_cookie(r, "fa_session").expect("session cookie");
    c.split(';').next().unwrap().to_owned()
}

/// Admin Ana, adult Ben, adult Nan (grandparent), child Kit guarded by Ana.
struct Family {
    env: Env,
}

async fn family() -> Family {
    let env = env().await;
    env.member("m_ana", Role::Admin).await;
    env.member("m_ben", Role::Adult).await;
    env.member("m_nan", Role::Adult).await;
    let kit = env.member("m_kit", Role::Child).await;
    env.store
        .relations()
        .link_guardian(&MemberId::parse("m_ana").unwrap(), &kit, env.now())
        .await
        .unwrap();
    Family { env }
}

// ------------------------------------------------------------------ members

#[tokio::test]
async fn admin_invites_adults_with_email_and_children_without() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;

    let r = env
        .post(
            &ana,
            "/api/members",
            json!({"name": "Zed", "role": "adult", "email": " Zed@Example.org "}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["role"], "adult");
    assert_eq!(r.body["email"], "zed@example.org");
    // On the allow-list now.
    assert!(
        env.store
            .members()
            .by_email("zed@example.org")
            .await
            .unwrap()
            .is_some()
    );

    let r = env
        .post(
            &ana,
            "/api/members",
            json!({"name": "Pip", "role": "child", "birth_year": 2020, "guardians": ["m_ana", "m_ben"]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["mode"], "kid");
    assert_eq!(r.body["email"], Value::Null);
    assert_eq!(r.body["guardians"], json!(["m_ana", "m_ben"]));

    // Children get no email; adults need one; guardians must be adults.
    for bad in [
        json!({"name": "Pip", "role": "child", "email": "p@example.org"}),
        json!({"name": "Zed", "role": "adult"}),
        json!({"name": "Zed", "role": "adult", "email": "nonsense"}),
        json!({"name": "", "role": "adult", "email": "a@b.co"}),
        json!({"name": "Pip", "role": "child", "guardians": ["m_kit"]}),
        json!({"name": "Zed", "role": "wizard", "email": "z@b.co"}),
    ] {
        let r = env.post(&ana, "/api/members", bad.clone()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(r.body["error"], "invalid");
    }
    let dup = env
        .post(
            &ana,
            "/api/members",
            json!({"name": "Ben2", "role": "adult", "email": "m_ben@example.org"}),
        )
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);

    // Only admins invite.
    let ben = env.sign_in("m_ben").await;
    let r = env
        .post(
            &ben,
            "/api/members",
            json!({"name": "X", "role": "adult", "email": "x@b.co"}),
        )
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_admin"))
    );
}

#[tokio::test]
async fn roles_change_but_children_stay_children_and_the_last_admin_stays() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;

    let r = env
        .post(&ana, "/api/members/m_ben/role", json!({"role": "admin"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["role"], "admin");
    // Children cannot be admins, and adults cannot become children.
    for (id, role) in [("m_kit", "admin"), ("m_kit", "adult"), ("m_nan", "child")] {
        let r = env
            .post(
                &ana,
                &format!("/api/members/{id}/role"),
                json!({"role": role}),
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{id} {role}");
    }
    // Two admins: one may step down; the last may not.
    let r = env
        .post(&ana, "/api/members/m_ana/role", json!({"role": "adult"}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let ben = env.sign_in("m_ben").await;
    let r = env
        .post(&ben, "/api/members/m_ben/role", json!({"role": "adult"}))
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::CONFLICT, Some("last_admin"))
    );
}

#[tokio::test]
async fn modes_follow_who_may_set_them() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let ben = env.sign_in("m_ben").await;
    let nan = env.sign_in("m_nan").await;
    let kit_path = "/api/members/m_kit/mode";

    // A child's mode: the guardian only. Not an admin who is no guardian, not the child.
    let r = env.post(&ana, kit_path, json!({"mode": "standard"})).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["mode"], "standard");
    let other_admin = {
        env.member("m_zoe", Role::Admin).await;
        env.sign_in("m_zoe").await
    };
    let r = env
        .post(&other_admin, kit_path, json!({"mode": "kid"}))
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("guardian_only"))
    );
    // Not visible to an unrelated adult at all.
    let r = env.post(&ben, kit_path, json!({"mode": "kid"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Adults pick their own mode, nobody else's.
    let r = env
        .post(&nan, "/api/members/m_nan/mode", json!({"mode": "senior"}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["mode"], "senior");
    let r = env
        .post(&ana, "/api/members/m_nan/mode", json!({"mode": "kid"}))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = env
        .post(&ben, "/api/members/m_nan/mode", json!({"mode": "kid"}))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn members_are_listed_by_what_the_viewer_may_see() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let ben = env.sign_in("m_ben").await;

    let all = env.get(&ana, "/api/members").await;
    assert_eq!(all.body["members"].as_array().unwrap().len(), 4);
    assert!(all.body["members"][0]["email"].is_string());

    let mine = env.get(&ben, "/api/members").await;
    let ids: Vec<_> = mine.body["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["m_ben"]);
    assert_eq!(
        mine.body["members"][0]["email"],
        Value::Null,
        "emails are for admins"
    );

    let kit = env.sign_in("m_kit").await;
    let own = env.get(&kit, "/api/members").await;
    assert_eq!(own.body["members"].as_array().unwrap().len(), 1);

    // Guardians see their child.
    let guardian_view = env.get(&ana, "/api/members").await;
    assert!(
        guardian_view.body["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "m_kit")
    );
}

// ------------------------------------------------------------------- CSRF

#[tokio::test]
async fn every_new_state_changing_route_is_behind_the_csrf_checks() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let routes = [
        (Method::POST, "/api/members"),
        (Method::POST, "/api/members/m_ben/role"),
        (Method::POST, "/api/members/m_ben/mode"),
        (Method::POST, "/api/members/m_ben/pin-allowed"),
        (Method::POST, "/api/members/m_kit/pin"),
        (Method::POST, "/api/members/m_kit/unlock"),
        (Method::POST, "/api/members/m_kit/guardians"),
        (Method::DELETE, "/api/members/m_kit/guardians/m_ana"),
        (Method::POST, "/api/households"),
        (Method::POST, "/api/households/h_x/rename"),
        (Method::POST, "/api/households/h_x/members"),
        (Method::DELETE, "/api/households/h_x/members/m_ana"),
        (Method::POST, "/api/devices"),
        (Method::POST, "/api/devices/dev_x/revoke"),
        (Method::POST, "/api/delegates"),
        (Method::DELETE, "/api/delegates/dlg_x"),
    ];
    for (method, path) in routes {
        // No token.
        let r = env
            .send(
                method.clone(),
                path,
                Some(&ana.cookie),
                None,
                Some(json!({})),
            )
            .await;
        assert_eq!(
            (r.status, r.body["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("csrf")),
            "{method} {path}"
        );
        // Wrong origin.
        let resp = env
            .http
            .request(method.clone(), format!("{}{path}", env.base))
            .header("cookie", &ana.cookie)
            .header("origin", "https://evil.example")
            .header("x-csrf-token", &ana.csrf)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{method} {path}");
    }
}

// -------------------------------------------------------------- households

#[tokio::test]
async fn households_and_membership() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let ben = env.sign_in("m_ben").await;

    let home = env
        .post(&ana, "/api/households", json!({"name": " Home "}))
        .await;
    assert_eq!(home.status, StatusCode::CREATED, "{:?}", home.body);
    assert_eq!(home.body["name"], "Home");
    let home_id = home.body["id"].as_str().unwrap().to_owned();
    assert!(home_id.starts_with("h_"));
    let nans = env
        .post(&ana, "/api/households", json!({"name": "Grandparents"}))
        .await;
    let nans_id = nans.body["id"].as_str().unwrap().to_owned();

    for (h, m) in [
        (&home_id, "m_ana"),
        (&home_id, "m_ben"),
        (&home_id, "m_kit"),
        (&nans_id, "m_nan"),
    ] {
        let r = env
            .post(
                &ana,
                &format!("/api/households/{h}/members"),
                json!({"member_id": m}),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    }
    let r = env
        .post(
            &ana,
            &format!("/api/households/{home_id}/rename"),
            json!({"name": "Our home"}),
        )
        .await;
    assert_eq!(r.body["name"], "Our home");
    assert_eq!(r.body["members"].as_array().unwrap().len(), 3);

    // Missing household or member.
    let r = env
        .post(
            &ana,
            "/api/households/h_nope/members",
            json!({"member_id": "m_ana"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env
        .post(
            &ana,
            &format!("/api/households/{home_id}/members"),
            json!({"member_id": "m_nobody"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Admins see both homes; a member sees only their own; others look absent.
    assert_eq!(
        env.get(&ana, "/api/households").await.body["households"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let theirs = env.get(&ben, "/api/households").await;
    let list = theirs.body["households"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], home_id.as_str());

    // Only admins change them.
    for r in [
        env.post(&ben, "/api/households", json!({"name": "X"}))
            .await,
        env.post(
            &ben,
            &format!("/api/households/{home_id}/rename"),
            json!({"name": "X"}),
        )
        .await,
        env.post(
            &ben,
            &format!("/api/households/{home_id}/members"),
            json!({"member_id": "m_nan"}),
        )
        .await,
        env.delete(&ben, &format!("/api/households/{home_id}/members/m_kit"))
            .await,
    ] {
        assert_eq!(r.status, StatusCode::FORBIDDEN);
    }

    let r = env
        .delete(&ana, &format!("/api/households/{home_id}/members/m_kit"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["members"].as_array().unwrap().len(), 2);
    let r = env
        .delete(&ana, &format!("/api/households/{home_id}/members/m_kit"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // The relationship API sees it.
    let hid = fa_core::HouseholdId::parse(home_id).unwrap();
    assert!(
        env.store
            .relations()
            .is_adult_of_household(&MemberId::parse("m_ben").unwrap(), &hid)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn guardian_links() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;

    let r = env
        .post(
            &ana,
            "/api/members/m_kit/guardians",
            json!({"guardian_id": "m_ben"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["guardians"], json!(["m_ana", "m_ben"]));
    assert!(
        env.store
            .relations()
            .is_guardian_of(
                &MemberId::parse("m_ben").unwrap(),
                &MemberId::parse("m_kit").unwrap()
            )
            .await
            .unwrap()
    );

    // Guardians are adults; only children have them.
    let r = env
        .post(
            &ana,
            "/api/members/m_kit/guardians",
            json!({"guardian_id": "m_kit"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = env
        .post(
            &ana,
            "/api/members/m_ben/guardians",
            json!({"guardian_id": "m_nan"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = env
        .post(
            &ana,
            "/api/members/m_kit/guardians",
            json!({"guardian_id": "m_nobody"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let r = env.delete(&ana, "/api/members/m_kit/guardians/m_ben").await;
    assert_eq!(r.status, StatusCode::OK);
    let r = env.delete(&ana, "/api/members/m_kit/guardians/m_ben").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.delete(&ana, "/api/members/m_kit/guardians/m_ana").await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::CONFLICT, Some("last_guardian"))
    );

    let ben = env.sign_in("m_ben").await;
    let r = env
        .post(
            &ben,
            "/api/members/m_kit/guardians",
            json!({"guardian_id": "m_ben"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "admin-only");
}

// ----------------------------------------------------------------- devices

#[tokio::test]
async fn enrolling_sets_a_strict_http_only_cookie_and_revoking_ends_it() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let ben = env.sign_in("m_ben").await;

    let r = env
        .post(
            &ana,
            "/api/devices",
            json!({"name": "Kitchen tablet", "kind": "shared"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let raw = set_cookie(&r, "fa_device").unwrap();
    assert!(
        raw.contains("HttpOnly") && raw.contains("SameSite=Strict"),
        "{raw}"
    );
    let id = r.body["id"].as_str().unwrap().to_owned();
    let device = device_cookie(&r);
    // The token is not in the body or stored.
    assert!(
        !r.body
            .to_string()
            .contains(device.split('=').nth(1).unwrap())
    );

    let list = env.get(&ana, "/api/devices").await;
    assert_eq!(list.body["devices"][0]["name"], "Kitchen tablet");
    assert_eq!(
        env.get(&ben, "/api/devices").await.status,
        StatusCode::FORBIDDEN
    );

    // "Enrol this device" status.
    let here = env
        .send(
            Method::GET,
            "/api/devices/current",
            Some(&format!("{}; {device}", ana.cookie)),
            None,
            None,
        )
        .await;
    assert_eq!(here.body["device"]["name"], "Kitchen tablet");
    assert_eq!(
        env.get(&ana, "/api/devices/current").await.body["device"],
        Value::Null
    );

    // Personal devices need an owner; shared ones have none.
    for bad in [
        json!({"name": "Phone", "kind": "personal"}),
        json!({"name": "Hall", "kind": "shared", "member_id": "m_kit"}),
        json!({"name": "", "kind": "shared"}),
        json!({"name": "X", "kind": "wall"}),
    ] {
        assert_eq!(
            env.post(&ana, "/api/devices", bad).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let r = env
        .post(
            &ana,
            "/api/devices",
            json!({"name": "P", "kind": "personal", "member_id": "m_nobody"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let r = env
        .post(&ben, &format!("/api/devices/{id}/revoke"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = env
        .post(&ana, &format!("/api/devices/{id}/revoke"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body["revoked_at"].is_string());
    assert_eq!(
        env.profiles(&device).await.status,
        StatusCode::NOT_FOUND,
        "revoked devices are not enrolled"
    );
    let r = env
        .post(&ana, &format!("/api/devices/{id}/revoke"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

// --------------------------------------------------------------------- PIN

async fn set_kit_pin(env: &Env, ana: &Who, pin: &str) {
    let r = env
        .post(ana, "/api/members/m_kit/pin", json!({"pin": pin}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["pin"]["set"], true);
}

#[tokio::test]
async fn a_child_signs_in_with_a_pin_on_an_enrolled_device() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;
    let device = env.enrol_shared(&ana).await;

    let p = env.profiles(&device).await;
    assert_eq!(p.status, StatusCode::OK, "{:?}", p.body);
    assert_eq!(p.body["device"]["kind"], "shared");
    let profiles = p.body["profiles"].as_array().unwrap();
    assert_eq!(
        profiles.len(),
        1,
        "only profiles that may use a PIN, and have one"
    );
    assert_eq!(profiles[0]["id"], "m_kit");
    assert_eq!(profiles[0]["locked"], false);

    let wrong = env.pin_login(&device, "m_kit", "1111").await;
    assert_eq!(
        (wrong.status, wrong.body["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_pin"))
    );

    let ok = env.pin_login(&device, "m_kit", "4821").await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT);
    let cookie = session_cookie(&ok);
    let kit = env.who_from_cookie(cookie).await;
    let me = env.get(&kit, "/api/me").await;
    assert_eq!(me.body["member"]["id"], "m_kit");
    assert_eq!(me.body["pin_session"], true);
    assert_eq!(me.body["shared_device"], true);

    // The PIN is stored only as an Argon2id hash.
    let stored = env
        .store
        .members()
        .get(&MemberId::parse("m_kit").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.pin_hash.unwrap().starts_with("$argon2id$"));
}

#[tokio::test]
async fn pin_login_needs_an_enrolled_device() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;

    // No cookie, a made-up cookie: not enrolled, and no hint about profiles.
    for cookie in [None, Some("fa_device=not-a-real-token")] {
        let r = env
            .send(
                Method::POST,
                "/api/pin/login",
                cookie,
                None,
                Some(json!({"member_id": "m_kit", "pin": "4821"})),
            )
            .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        let r = env
            .send(Method::GET, "/api/pin/profiles", cookie, None, None)
            .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
    // A Google session is not an enrolled device.
    let r = env
        .send(
            Method::POST,
            "/api/pin/login",
            Some(&ana.cookie),
            None,
            Some(json!({"member_id": "m_kit", "pin": "4821"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn five_wrong_pins_lock_the_profile_until_a_guardian_unlocks_it() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;
    let device = env.enrol_shared(&ana).await;

    for n in 1..=4 {
        let r = env.pin_login(&device, "m_kit", "0000").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "attempt {n}");
    }
    let fifth = env.pin_login(&device, "m_kit", "0000").await;
    assert_eq!(
        (fifth.status, fifth.body["error"].as_str()),
        (StatusCode::LOCKED, Some("locked"))
    );
    // Even the right PIN does not get in while locked.
    assert_eq!(
        env.pin_login(&device, "m_kit", "4821").await.status,
        StatusCode::LOCKED
    );
    let p = env.profiles(&device).await;
    assert_eq!(p.body["profiles"][0]["locked"], true);
    let status = env.get(&ana, "/api/members").await;
    let kit = status.body["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "m_kit")
        .unwrap()
        .clone();
    assert_eq!(kit["pin"]["locked"], true);

    // Not a child's own session, not another adult, not an admin who is no guardian.
    let ben = env.sign_in("m_ben").await;
    assert_eq!(
        env.post(&ben, "/api/members/m_kit/unlock", json!({}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    env.member("m_zoe", Role::Admin).await;
    let zoe = env.sign_in("m_zoe").await;
    let r = env.post(&zoe, "/api/members/m_kit/unlock", json!({})).await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("guardian_only"))
    );

    let r = env.post(&ana, "/api/members/m_kit/unlock", json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["pin"]["locked"], false);
    assert_eq!(
        env.pin_login(&device, "m_kit", "4821").await.status,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn a_success_resets_the_count_and_parallel_guesses_cannot_pass_the_lock() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;
    let device = env.enrol_shared(&ana).await;

    for _ in 0..4 {
        env.pin_login(&device, "m_kit", "0000").await;
    }
    assert_eq!(
        env.pin_login(&device, "m_kit", "4821").await.status,
        StatusCode::NO_CONTENT
    );
    for _ in 0..4 {
        assert_eq!(
            env.pin_login(&device, "m_kit", "0000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // The count started over: now a burst of guesses.
    let env = Arc::new(env);
    let device = Arc::new(device);
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let (env, device) = (env.clone(), device.clone());
        tasks.push(tokio::spawn(async move {
            env.pin_login(&device, "m_kit", "0000").await.status
        }));
    }
    let mut wrong = 0;
    let mut locked = 0;
    for t in tasks {
        match t.await.unwrap() {
            StatusCode::UNAUTHORIZED => wrong += 1,
            StatusCode::LOCKED => locked += 1,
            other => panic!("unexpected {other}"),
        }
    }
    assert_eq!(wrong + locked, 8);
    assert_eq!(
        wrong, 0,
        "four wrong attempts were already counted, so the next one locks"
    );
    assert!(locked >= 7);
}

#[tokio::test]
async fn adults_use_a_pin_only_once_allowed_and_a_pin_session_is_not_a_google_sign_in() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let nan = env.sign_in("m_nan").await;
    let device = env.enrol_shared(&ana).await;

    // Not allowed yet: cannot set a PIN.
    let r = env
        .post(&nan, "/api/members/m_nan/pin", json!({"pin": "2468"}))
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("pin_not_allowed"))
    );
    // Only admins allow it, and only for adults.
    assert_eq!(
        env.post(
            &nan,
            "/api/members/m_nan/pin-allowed",
            json!({"allowed": true})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        env.post(
            &ana,
            "/api/members/m_kit/pin-allowed",
            json!({"allowed": true})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    let r = env
        .post(
            &ana,
            "/api/members/m_nan/pin-allowed",
            json!({"allowed": true}),
        )
        .await;
    assert_eq!(r.body["pin"]["allowed"], true);

    // Setting one needs a recent Google sign-in, for yourself only.
    assert_eq!(
        env.post(&ana, "/api/members/m_nan/pin", json!({"pin": "2468"}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        env.post(&nan, "/api/members/m_nan/pin", json!({"pin": "12"}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    env.advance(20);
    let stale = env
        .post(&nan, "/api/members/m_nan/pin", json!({"pin": "2468"}))
        .await;
    assert_eq!(
        (stale.status, stale.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("recent_sign_in_required"))
    );
    let nan = env.sign_in("m_nan").await;
    assert_eq!(
        env.post(&nan, "/api/members/m_nan/pin", json!({"pin": "2468"}))
            .await
            .status,
        StatusCode::OK
    );

    let p = env.profiles(&device).await;
    assert_eq!(p.body["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(p.body["profiles"][0]["id"], "m_nan");
    let ok = env.pin_login(&device, "m_nan", "2468").await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT);
    let pin_nan = env.who_from_cookie(session_cookie(&ok)).await;

    // The PIN session does not count as a recent Google sign-in.
    env.post(
        &env.sign_in("m_nan").await,
        "/api/members/m_nan/pin-allowed",
        json!({"allowed": true}),
    )
    .await;
    let r = env
        .post(&pin_nan, "/api/members/m_nan/pin", json!({"pin": "1357"}))
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("recent_sign_in_required"))
    );
    let r = env
        .post(
            &pin_nan,
            "/api/delegates",
            json!({"delegate_id": "m_ben", "plugin": "health"}),
        )
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("recent_sign_in_required"))
    );
    // The session itself says so.
    let session = env
        .store
        .sessions()
        .find(
            &fa_store::SessionToken::from_cookie(pin_nan.cookie.trim_start_matches("fa_session=")),
            env.now(),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(session.google_auth_at.is_none());

    // Turning the flag off ends PIN sign-in.
    env.post(
        &ana,
        "/api/members/m_nan/pin-allowed",
        json!({"allowed": false}),
    )
    .await;
    assert_eq!(
        env.pin_login(&device, "m_nan", "2468").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(
        env.profiles(&device).await.body["profiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn an_admins_pin_session_can_look_but_not_change() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let device = env.enrol_shared(&ana).await;
    env.post(
        &ana,
        "/api/members/m_ana/pin-allowed",
        json!({"allowed": true}),
    )
    .await;
    env.post(&ana, "/api/members/m_ana/pin", json!({"pin": "9999"}))
        .await;
    let ok = env.pin_login(&device, "m_ana", "9999").await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT);
    let pin_ana = env.who_from_cookie(session_cookie(&ok)).await;

    assert_eq!(
        env.get(&pin_ana, "/api/members").await.status,
        StatusCode::OK
    );
    for r in [
        env.post(
            &pin_ana,
            "/api/members",
            json!({"name": "X", "role": "adult", "email": "x@b.co"}),
        )
        .await,
        env.post(
            &pin_ana,
            "/api/devices",
            json!({"name": "X", "kind": "shared"}),
        )
        .await,
        env.post(&pin_ana, "/api/households", json!({"name": "X"}))
            .await,
        env.post(
            &pin_ana,
            "/api/members/m_ben/role",
            json!({"role": "admin"}),
        )
        .await,
    ] {
        assert_eq!(
            (r.status, r.body["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("google_sign_in_required"))
        );
    }
}

#[tokio::test]
async fn personal_devices_offer_only_their_owner_and_revoking_ends_pin_sessions() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;
    env.post(
        &ana,
        "/api/members/m_nan/pin-allowed",
        json!({"allowed": true}),
    )
    .await;
    let nan = env.sign_in("m_nan").await;
    env.post(&nan, "/api/members/m_nan/pin", json!({"pin": "2468"}))
        .await;

    let r = env
        .post(
            &ana,
            "/api/devices",
            json!({"name": "Kit's tablet", "kind": "personal", "member_id": "m_kit"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let id = r.body["id"].as_str().unwrap().to_owned();
    let device = device_cookie(&r);

    let p = env.profiles(&device).await;
    let ids: Vec<_> = p.body["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["m_kit"]);
    // Nan's profile is not offered here, and says the same as a wrong PIN.
    let r = env.pin_login(&device, "m_nan", "2468").await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_pin"))
    );

    let ok = env.pin_login(&device, "m_kit", "4821").await;
    let kit = env.who_from_cookie(session_cookie(&ok)).await;
    let me = env.get(&kit, "/api/me").await;
    assert_eq!(
        (
            me.body["pin_session"].as_bool(),
            me.body["shared_device"].as_bool()
        ),
        (Some(true), Some(false))
    );

    env.post(&ana, &format!("/api/devices/{id}/revoke"), json!({}))
        .await;
    assert_eq!(
        env.get(&kit, "/api/me").await.status,
        StatusCode::UNAUTHORIZED,
        "its PIN sessions end with it"
    );
    assert_eq!(
        env.pin_login(&device, "m_kit", "4821").await.status,
        StatusCode::NOT_FOUND
    );
    // Google sessions are untouched.
    assert_eq!(env.get(&ana, "/api/me").await.status, StatusCode::OK);
}

#[tokio::test]
async fn pin_attempts_share_the_login_rate_limit() {
    let env = env_with(|c| {
        c.login_limits = LoginLimits {
            per_client: 3,
            global: 100,
            window: Duration::from_secs(3600),
        };
    })
    .await;
    env.member("m_ana", Role::Admin).await;
    env.member("m_kit", Role::Child).await;
    let ana = env.sign_in("m_ana").await;
    let device = env.enrol_shared(&ana).await;
    for _ in 0..3 {
        assert_eq!(
            env.pin_login(&device, "m_kit", "0000").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let r = env.pin_login(&device, "m_kit", "0000").await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited"))
    );
    assert_eq!(
        env.profiles(&device).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_stale_session_cookie_does_not_block_pin_login() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;
    let device = env.enrol_shared(&ana).await;
    let both = format!("fa_session=expired-token; {device}");
    let ok = env.pin_login(&both, "m_kit", "4821").await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT);
    // But login still needs the origin check.
    let r = env
        .http
        .post(format!("{}/api/pin/login", env.base))
        .header("cookie", &device)
        .header("origin", "https://evil.example")
        .json(&json!({"member_id": "m_kit", "pin": "4821"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn pin_sessions_idle_out_sooner() {
    let env = env_with(|c| c.pin_session_ttl = chrono::Duration::hours(1)).await;
    env.member("m_ana", Role::Admin).await;
    let kit = env.member("m_kit", Role::Child).await;
    env.store
        .relations()
        .link_guardian(&MemberId::parse("m_ana").unwrap(), &kit, env.now())
        .await
        .unwrap();
    let ana = env.sign_in("m_ana").await;
    set_kit_pin(&env, &ana, "4821").await;
    let device = env.enrol_shared(&ana).await;
    let ok = env.pin_login(&device, "m_kit", "4821").await;
    let kit = env.who_from_cookie(session_cookie(&ok)).await;
    env.advance(50);
    assert_eq!(
        env.get(&kit, "/api/me").await.status,
        StatusCode::OK,
        "use extends it by an hour"
    );
    env.advance(50);
    assert_eq!(env.get(&kit, "/api/me").await.status, StatusCode::OK);
    env.advance(70);
    assert_eq!(
        env.get(&kit, "/api/me").await.status,
        StatusCode::UNAUTHORIZED
    );
    // A Google session is still good after the same time.
    assert_eq!(env.get(&ana, "/api/me").await.status, StatusCode::OK);
}

// --------------------------------------------------------------- delegates

#[tokio::test]
async fn delegate_grants_are_given_listed_and_withdrawn() {
    let Family { env } = family().await;
    let nan = env.sign_in("m_nan").await;
    let ben = env.sign_in("m_ben").await;

    let r = env
        .post(
            &nan,
            "/api/delegates",
            json!({"delegate_id": "m_ben", "plugin": "health"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["delegate"]["name"], "ben");
    let id = r.body["id"].as_str().unwrap().to_owned();
    assert!(
        env.store
            .relations()
            .has_delegate_grant(
                &MemberId::parse("m_nan").unwrap(),
                &MemberId::parse("m_ben").unwrap(),
                &PluginId::parse("health").unwrap()
            )
            .await
            .unwrap()
    );

    let mine = env.get(&nan, "/api/delegates").await;
    assert_eq!(mine.body["given"][0]["plugin"], "health");
    assert_eq!(mine.body["received"], json!([]));
    let adults: Vec<_> = mine.body["adults"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(adults, ["m_ana", "m_ben"]);
    let theirs = env.get(&ben, "/api/delegates").await;
    assert_eq!(theirs.body["received"][0]["owner"]["id"], "m_nan");
    assert_eq!(theirs.body["given"], json!([]));

    // Duplicates, children, yourself, bad plugin ids, strangers.
    let dup = env
        .post(
            &nan,
            "/api/delegates",
            json!({"delegate_id": "m_ben", "plugin": "health"}),
        )
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
    for (body, status) in [
        (
            json!({"delegate_id": "m_kit", "plugin": "health"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"delegate_id": "m_nan", "plugin": "health"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"delegate_id": "m_ben", "plugin": "Not A Plugin"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"delegate_id": "m_nobody", "plugin": "health"}),
            StatusCode::NOT_FOUND,
        ),
    ] {
        assert_eq!(
            env.post(&nan, "/api/delegates", body.clone()).await.status,
            status,
            "{body}"
        );
    }

    // Only the owner can withdraw; a stranger's attempt looks like nothing is there.
    let r = env.delete(&ben, &format!("/api/delegates/{id}")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.delete(&nan, &format!("/api/delegates/{id}")).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        env.delete(&nan, &format!("/api/delegates/{id}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert!(
        !env.store
            .relations()
            .has_delegate_grant(
                &MemberId::parse("m_nan").unwrap(),
                &MemberId::parse("m_ben").unwrap(),
                &PluginId::parse("health").unwrap()
            )
            .await
            .unwrap()
    );
    assert_eq!(
        env.get(&ben, "/api/delegates").await.body["received"],
        json!([])
    );
}

#[tokio::test]
async fn children_have_no_delegates_and_granting_needs_a_recent_google_sign_in() {
    let Family { env } = family().await;
    let kit = env.sign_in("m_kit").await;
    assert_eq!(
        env.get(&kit, "/api/delegates").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        env.post(
            &kit,
            "/api/delegates",
            json!({"delegate_id": "m_ben", "plugin": "health"})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );

    let nan = env.sign_in("m_nan").await;
    env.advance(16);
    let r = env
        .post(
            &nan,
            "/api/delegates",
            json!({"delegate_id": "m_ben", "plugin": "health"}),
        )
        .await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("recent_sign_in_required"))
    );
    // Reading and withdrawing never need it.
    assert_eq!(env.get(&nan, "/api/delegates").await.status, StatusCode::OK);
}

// ---------------------------------------------------------------------- me

#[tokio::test]
async fn me_lists_households_and_children() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let h = env
        .post(&ana, "/api/households", json!({"name": "Home"}))
        .await;
    let hid = h.body["id"].as_str().unwrap();
    env.post(
        &ana,
        &format!("/api/households/{hid}/members"),
        json!({"member_id": "m_ana"}),
    )
    .await;
    let me = env.get(&ana, "/api/me").await;
    assert_eq!(me.body["households"][0]["name"], "Home");
    assert_eq!(me.body["children"], json!([{"id": "m_kit", "name": "kit"}]));
    assert_eq!(me.body["pin_session"], false);
    assert_eq!(me.body["shared_device"], false);
    assert_eq!(me.body["member"]["role"], "admin");
}

#[tokio::test]
async fn push_is_not_registered_from_a_shared_device_or_a_pin_session() {
    let Family { env } = family().await;
    let ana = env.sign_in("m_ana").await;
    let device = env.enrol_shared(&ana).await;
    let body =
        json!({"endpoint": "https://fcm.googleapis.com/x", "keys": {"p256dh": "a", "auth": "b"}});
    let path = "/api/notifications/push/subscriptions";

    // A Google session in a browser enrolled as a shared device.
    let on_tablet = Who {
        cookie: format!("{}; {device}", ana.cookie),
        csrf: ana.csrf.clone(),
    };
    let r = env.post(&on_tablet, path, body.clone()).await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("shared_device"))
    );

    // A PIN session, even without the device cookie in the request.
    env.post(
        &ana,
        "/api/members/m_ana/pin-allowed",
        json!({"allowed": true}),
    )
    .await;
    env.post(&ana, "/api/members/m_ana/pin", json!({"pin": "9999"}))
        .await;
    let ok = env.pin_login(&device, "m_ana", "9999").await;
    let pin_ana = env.who_from_cookie(session_cookie(&ok)).await;
    let r = env.post(&pin_ana, path, body.clone()).await;
    assert_eq!(
        (r.status, r.body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("shared_device"))
    );

    // An ordinary Google session is not refused for this reason.
    let r = env.post(&ana, path, body).await;
    assert_ne!(r.body["error"].as_str(), Some("shared_device"));
}
