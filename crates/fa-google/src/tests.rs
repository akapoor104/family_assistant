//! OAuth client and access tokens against a local fake of Google's endpoints.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Form, Json, Router};
use chrono::DateTime;
use fa_core::{MemberId, Mode, Role};
use fa_store::{MasterKey, NewMember};
use serde_json::{Value, json};

use super::*;

fn at(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

#[derive(Default)]
struct Fake {
    /// Form bodies received, by path.
    seen: Vec<(String, HashMap<String, String>)>,
    /// `refresh_token` grant answers `invalid_grant`.
    revoked: bool,
    /// Every call answers `503`.
    down: bool,
    refreshes: u32,
}

type Shared = Arc<Mutex<Fake>>;

async fn token(
    State(f): State<Shared>,
    Form(form): Form<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let mut f = f.lock().unwrap();
    f.seen.push(("token".into(), form.clone()));
    if f.down {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
    }
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => (
            StatusCode::OK,
            Json(json!({
                "access_token": "at-code",
                "refresh_token": "rt-new",
                "expires_in": 3599,
                "scope": "https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/tasks",
            })),
        ),
        _ if f.revoked => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        ),
        _ => {
            f.refreshes += 1;
            (
                StatusCode::OK,
                Json(json!({"access_token": format!("at-{}", f.refreshes), "expires_in": 3599})),
            )
        }
    }
}

async fn revoke(State(f): State<Shared>, Form(form): Form<HashMap<String, String>>) -> StatusCode {
    let mut f = f.lock().unwrap();
    f.seen.push(("revoke".into(), form));
    if f.down {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    }
}

async fn serve() -> (GoogleEndpoints, Shared) {
    let shared: Shared = Arc::default();
    let app = Router::new()
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let u = |p: &str| Url::parse(&format!("{base}{p}")).unwrap();
    (
        GoogleEndpoints {
            auth_url: u("/auth"),
            token_url: u("/token"),
            revoke_url: u("/revoke"),
            api_base: u("/"),
        },
        shared,
    )
}

async fn world() -> (GoogleAccess, Shared, Store, MemberId) {
    let (endpoints, fake) = serve().await;
    let store = Store::open_in_memory(&MasterKey::from_bytes([4; 32]))
        .await
        .unwrap();
    let member = MemberId::parse("m_parent1").unwrap();
    store
        .members()
        .insert(
            NewMember {
                id: member.clone(),
                name: "Parent".into(),
                role: Role::Adult,
                mode: Mode::Standard,
                birth_year: None,
                email: Some("parent@example.org".into()),
            },
            at("2026-12-07T10:00:00Z"),
        )
        .await
        .unwrap();
    let oauth = OAuthClient::new("client-id", "client-secret", endpoints).unwrap();
    (GoogleAccess::new(oauth, store.clone()), fake, store, member)
}

fn scopes(s: &[GoogleScope]) -> BTreeSet<GoogleScope> {
    s.iter().copied().collect()
}

#[test]
fn consent_url_is_incremental_offline_and_pkce() {
    let oauth = OAuthClient::new("cid", "sec", GoogleEndpoints::default()).unwrap();
    let pkce = Pkce {
        state: "st".into(),
        verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
    };
    let redirect = Url::parse("https://family.example.org/auth/google/callback").unwrap();
    let url = oauth.authorization_url(
        &scopes(&[GoogleScope::Tasks, GoogleScope::Calendar]),
        &redirect,
        &pkce,
        Some("a@example.org"),
    );
    let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    assert_eq!(q["include_granted_scopes"], "true");
    assert_eq!(q["access_type"], "offline");
    assert_eq!(q["prompt"], "consent");
    assert_eq!(
        q["code_challenge"],
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    assert_eq!(q["login_hint"], "a@example.org");
    // Only what was asked for, and no sign-in scopes.
    assert_eq!(
        q["scope"],
        "https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/tasks"
    );
    assert!(!q["scope"].contains("openid"));
}

#[tokio::test]
async fn code_exchange_reports_the_scopes_actually_granted() {
    let (access, fake, ..) = world().await;
    let pkce = Pkce::generate().unwrap();
    let redirect = Url::parse("https://family.example.org/auth/google/callback").unwrap();
    let grant = access
        .oauth()
        .exchange_code("the-code", &pkce, &redirect)
        .await
        .unwrap();
    assert_eq!(grant.refresh_token.as_deref(), Some("rt-new"));
    assert_eq!(
        grant.scopes,
        scopes(&[GoogleScope::Calendar, GoogleScope::Tasks])
    );
    let seen = fake.lock().unwrap();
    let form = &seen.seen[0].1;
    assert_eq!(form["code"], "the-code");
    assert_eq!(form["code_verifier"], pkce.verifier);
    assert_eq!(form["client_secret"], "client-secret");
}

#[tokio::test]
async fn access_tokens_are_cached_until_near_expiry() {
    let (access, fake, store, member) = world().await;
    let t0 = at("2026-12-07T10:00:00Z");
    store
        .google()
        .connect(&member, &scopes(&[GoogleScope::Calendar]), Some("rt-1"), t0)
        .await
        .unwrap();
    let a = access
        .access_token(&member, GoogleScope::Calendar, t0)
        .await
        .unwrap();
    let b = access
        .access_token(&member, GoogleScope::Calendar, at("2026-12-07T10:30:00Z"))
        .await
        .unwrap();
    assert_eq!(a, b);
    assert_eq!(fake.lock().unwrap().refreshes, 1);
    let c = access
        .access_token(&member, GoogleScope::Calendar, at("2026-12-07T11:30:00Z"))
        .await
        .unwrap();
    assert_ne!(a, c);
    // The stored refresh token was what was sent.
    assert_eq!(fake.lock().unwrap().seen[0].1["refresh_token"], "rt-1");
    // A scope the member did not turn on is refused without asking Google.
    assert!(matches!(
        access.access_token(&member, GoogleScope::Drive, t0).await,
        Err(AccessError::NotConnected)
    ));
}

#[tokio::test]
async fn a_revoked_grant_is_marked_broken() {
    let (access, fake, store, member) = world().await;
    let t0 = at("2026-12-07T10:00:00Z");
    store
        .google()
        .connect(&member, &scopes(&[GoogleScope::Tasks]), Some("rt-1"), t0)
        .await
        .unwrap();
    fake.lock().unwrap().revoked = true;
    let err = access
        .access_token(&member, GoogleScope::Tasks, t0)
        .await
        .unwrap_err();
    assert!(matches!(err, AccessError::Revoked), "{err:?}");
    assert!(!err.is_transient());
    assert_eq!(
        store.google().get(&member).await.unwrap().unwrap().status,
        GrantStatus::Broken
    );
    // Later calls fail fast, without another request.
    let calls = fake.lock().unwrap().seen.len();
    assert!(matches!(
        access.access_token(&member, GoogleScope::Tasks, t0).await,
        Err(AccessError::Broken)
    ));
    assert_eq!(fake.lock().unwrap().seen.len(), calls);
}

#[tokio::test]
async fn an_outage_is_transient_and_leaves_the_grant_alone() {
    let (access, fake, store, member) = world().await;
    let t0 = at("2026-12-07T10:00:00Z");
    store
        .google()
        .connect(&member, &scopes(&[GoogleScope::Tasks]), Some("rt-1"), t0)
        .await
        .unwrap();
    fake.lock().unwrap().down = true;
    let err = access
        .access_token(&member, GoogleScope::Tasks, t0)
        .await
        .unwrap_err();
    assert!(err.is_transient(), "{err:?}");
    assert_eq!(
        store.google().get(&member).await.unwrap().unwrap().status,
        GrantStatus::Ok
    );
}

#[tokio::test]
async fn disconnect_revokes_only_when_the_last_scope_goes() {
    let (access, fake, store, member) = world().await;
    let t0 = at("2026-12-07T10:00:00Z");
    store
        .google()
        .connect(
            &member,
            &scopes(&[GoogleScope::Calendar, GoogleScope::Tasks]),
            Some("rt-1"),
            t0,
        )
        .await
        .unwrap();
    access
        .disconnect(&member, &scopes(&[GoogleScope::Calendar]), t0)
        .await
        .unwrap();
    assert!(
        fake.lock().unwrap().seen.is_empty(),
        "token still needed for Tasks"
    );
    assert!(
        store
            .google()
            .refresh_token(&member)
            .await
            .unwrap()
            .is_some()
    );

    // Google is down: nothing is deleted, so the member can try again.
    fake.lock().unwrap().down = true;
    let err = access
        .disconnect(&member, &scopes(&[GoogleScope::Tasks]), t0)
        .await
        .unwrap_err();
    assert!(err.is_transient());
    assert!(store.google().get(&member).await.unwrap().is_some());

    fake.lock().unwrap().down = false;
    access
        .disconnect(&member, &scopes(&[GoogleScope::Tasks]), t0)
        .await
        .unwrap();
    let revoked = {
        let seen = fake.lock().unwrap();
        let revoke = seen.seen.iter().rfind(|(p, _)| p == "revoke").unwrap();
        revoke.1["token"].clone()
    };
    assert_eq!(revoked, "rt-1");
    assert!(store.google().get(&member).await.unwrap().is_none());
    assert!(
        store
            .google()
            .refresh_token(&member)
            .await
            .unwrap()
            .is_none()
    );
    assert!(store.secrets().names().await.unwrap().is_empty());
}

#[test]
fn errors_and_debug_output_carry_no_tokens() {
    let t = AccessToken {
        token: "super-secret".into(),
        expires_at: at("2026-12-07T10:00:00Z"),
    };
    assert!(!format!("{t:?}").contains("super-secret"));
    let oauth = OAuthClient::new("cid", "very-secret", GoogleEndpoints::default()).unwrap();
    assert!(!format!("{oauth:?}").contains("very-secret"));
}
