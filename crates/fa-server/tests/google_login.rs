//! Google sign-in end to end against a fake identity provider.
//!
//! The fake provider serves discovery, an authorize endpoint that signs in
//! whichever user the test chose, a token endpoint that checks the client
//! secret and PKCE verifier, and its signing keys. The server runs the real
//! router on a loopback port; the test plays the browser, following redirects
//! and carrying cookies by hand.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::{Form, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fa_core::{MemberId, Mode, Role};
use fa_server::{AppState, Clock, GoogleConfig, LoginLimits, SecretString, ServerConfig, router};
use fa_store::{MasterKey, NewMember, Store};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::header::{COOKIE, LOCATION, ORIGIN, SET_COOKIE};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

const CLIENT_ID: &str = "family-client";
const CLIENT_SECRET: &str = "client-secret";
const KID: &str = "test-key-1";

// ---------------------------------------------------------------- fake IdP

struct Keys {
    signing: EncodingKey,
    other: EncodingKey,
    n: String,
    e: String,
}

/// RSA key generation is slow in debug builds, so it happens once per run.
fn keys() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| {
        use rsa::pkcs1::EncodeRsaPrivateKey;
        use rsa::traits::PublicKeyParts;
        use rsa::{Generate, PrivateKey};
        let der = |k: &PrivateKey| EncodingKey::from_rsa_der(k.to_pkcs1_der().unwrap().as_bytes());
        let b64 = |bytes: &[u8]| {
            let first = bytes.iter().position(|b| *b != 0).unwrap_or(bytes.len());
            URL_SAFE_NO_PAD.encode(&bytes[first..])
        };
        let signing = PrivateKey::generate();
        let other = PrivateKey::generate();
        Keys {
            n: b64(&signing.n().to_be_bytes()),
            e: b64(&signing.e().to_be_bytes()),
            signing: der(&signing),
            other: der(&other),
        }
    })
}

#[derive(Clone, Copy)]
struct User {
    sub: &'static str,
    email: &'static str,
    verified: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Tamper {
    #[default]
    None,
    WrongNonce,
    WrongAudience,
    WrongIssuer,
    OtherKey,
    Expired,
    NoKeyId,
}

struct Grant {
    nonce: String,
    challenge: String,
    redirect_uri: String,
}

struct Idp {
    base: String,
    user: Mutex<User>,
    tamper: Mutex<Tamper>,
    grants: Mutex<HashMap<String, Grant>>,
    next_code: AtomicI64,
}

#[derive(Deserialize)]
struct AuthorizeParams {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: String,
    nonce: String,
    code_challenge: String,
    code_challenge_method: String,
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: String,
    code: String,
    redirect_uri: String,
    client_id: String,
    client_secret: String,
    code_verifier: String,
}

async fn discovery(State(idp): State<Arc<Idp>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "issuer": idp.base,
        "authorization_endpoint": format!("{}/authorize", idp.base),
        "token_endpoint": format!("{}/token", idp.base),
        "jwks_uri": format!("{}/jwks", idp.base),
    }))
}

async fn authorize(
    State(idp): State<Arc<Idp>>,
    Query(p): Query<AuthorizeParams>,
) -> impl IntoResponse {
    assert_eq!(p.response_type, "code");
    assert_eq!(p.client_id, CLIENT_ID);
    assert_eq!(p.code_challenge_method, "S256");
    assert!(p.scope.split(' ').any(|s| s == "openid"));
    let code = format!("code-{}", idp.next_code.fetch_add(1, Ordering::SeqCst));
    idp.grants.lock().unwrap().insert(
        code.clone(),
        Grant {
            nonce: p.nonce,
            challenge: p.code_challenge,
            redirect_uri: p.redirect_uri.clone(),
        },
    );
    let mut back = Url::parse(&p.redirect_uri).unwrap();
    back.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &p.state);
    Redirect::to(back.as_str())
}

async fn token(State(idp): State<Arc<Idp>>, Form(f): Form<TokenForm>) -> impl IntoResponse {
    let Some(grant) = idp.grants.lock().unwrap().remove(&f.code) else {
        return (StatusCode::BAD_REQUEST, "unknown code").into_response();
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(f.code_verifier.as_bytes()));
    if f.grant_type != "authorization_code"
        || f.client_id != CLIENT_ID
        || f.client_secret != CLIENT_SECRET
        || f.redirect_uri != grant.redirect_uri
        || challenge != grant.challenge
    {
        return (StatusCode::BAD_REQUEST, "invalid_grant").into_response();
    }
    let user = *idp.user.lock().unwrap();
    let tamper = *idp.tamper.lock().unwrap();
    let now = chrono::Utc::now().timestamp();
    let (iat, exp) = if tamper == Tamper::Expired {
        (now - 7200, now - 3600)
    } else {
        (now, now + 3600)
    };
    let claims = serde_json::json!({
        "iss": if tamper == Tamper::WrongIssuer { "https://evil.example" } else { idp.base.as_str() },
        "aud": if tamper == Tamper::WrongAudience { "someone-else" } else { CLIENT_ID },
        "azp": CLIENT_ID,
        "sub": user.sub,
        "email": user.email,
        "email_verified": user.verified,
        "nonce": if tamper == Tamper::WrongNonce { "not-the-nonce".to_owned() } else { grant.nonce },
        "iat": iat,
        "exp": exp,
    });
    let mut header = Header::new(Algorithm::RS256);
    if tamper != Tamper::NoKeyId {
        header.kid = Some(KID.into());
    }
    let key = if tamper == Tamper::OtherKey {
        &keys().other
    } else {
        &keys().signing
    };
    let id_token = jsonwebtoken::encode(&header, &claims, key).unwrap();
    Json(serde_json::json!({
        "access_token": "unused",
        "token_type": "Bearer",
        "expires_in": 3600,
        "id_token": id_token,
    }))
    .into_response()
}

async fn jwks() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "keys": [{ "kty": "RSA", "use": "sig", "alg": "RS256", "kid": KID, "n": keys().n, "e": keys().e }]
    }))
}

async fn spawn_idp() -> Arc<Idp> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let idp = Arc::new(Idp {
        base: format!("http://{}", listener.local_addr().unwrap()),
        user: Mutex::new(PARENT),
        tamper: Mutex::new(Tamper::None),
        grants: Mutex::new(HashMap::new()),
        next_code: AtomicI64::new(1),
    });
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route("/jwks", get(jwks))
        .with_state(idp.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    idp
}

// ---------------------------------------------------------------- harness

const PARENT: User = User {
    sub: "google-sub-parent",
    email: "Parent.One@Example.org",
    verified: true,
};

struct Env {
    base: String,
    idp: Arc<Idp>,
    store: Store,
    http: reqwest::Client,
    /// Seconds added to the server's clock.
    offset: Arc<AtomicI64>,
    _web: tempfile::TempDir,
}

struct Options {
    google: bool,
    limits: LoginLimits,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            google: true,
            limits: LoginLimits::default(),
        }
    }
}

fn write_web(dir: &Path) {
    std::fs::write(dir.join("index.html"), "<!doctype html><title>home</title>").unwrap();
    std::fs::write(dir.join("200.html"), "<!doctype html><title>shell</title>").unwrap();
}

async fn env(options: Options) -> Env {
    // Generate the keys before any request: done lazily inside the fake
    // provider's handlers, a slow (loaded) machine can exceed the server's
    // HTTP timeout and fail every sign-in waiting on them.
    tokio::task::spawn_blocking(keys).await.unwrap();
    let idp = spawn_idp().await;
    let web = tempfile::tempdir().unwrap();
    write_web(web.path());
    let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());

    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.login_limits = options.limits;
    if options.google {
        config.google = Some(GoogleConfig {
            issuer: Url::parse(&idp.base).unwrap(),
            client_id: CLIENT_ID.into(),
            client_secret: SecretString::new(CLIENT_SECRET),
        });
    }
    let offset = Arc::new(AtomicI64::new(0));
    let clock: Clock = {
        let offset = offset.clone();
        Arc::new(move || {
            (chrono::Utc::now() + chrono::Duration::seconds(offset.load(Ordering::SeqCst)))
                .fixed_offset()
        })
    };
    let state = AppState::new(store.clone(), config, clock).unwrap();
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    Env {
        base,
        idp,
        store,
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
        offset,
        _web: web,
    }
}

fn cookie(resp: &reqwest::Response, name: &str) -> Option<String> {
    resp.headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| c.strip_prefix(&format!("{name}=")))
        .map(|rest| rest.split(';').next().unwrap_or("").to_owned())
}

fn location(resp: &reqwest::Response) -> String {
    resp.headers()
        .get(LOCATION)
        .unwrap_or_else(|| panic!("no Location on {}", resp.status()))
        .to_str()
        .unwrap()
        .to_owned()
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Session(String),
    Refused(String),
}

impl Outcome {
    fn session(self) -> String {
        match self {
            Self::Session(s) => s,
            Self::Refused(r) => panic!("sign-in refused: {r}"),
        }
    }
}

impl Env {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn add_member(&self, id: &str, email: &str, role: Role) {
        self.store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.trim_start_matches("m_").into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(email.into()),
                },
                chrono::Utc::now().fixed_offset(),
            )
            .await
            .unwrap();
    }

    /// Leaves for the provider: returns the authorize URL and the login cookie.
    async fn start(&self) -> (String, String) {
        let resp = self
            .http
            .get(self.url("/auth/google/start"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        let login = cookie(&resp, "fa_login").expect("login cookie");
        (location(&resp), login)
    }

    /// The provider signs the user in and sends the browser back.
    async fn authorize(&self, authorize_url: &str) -> String {
        let resp = self.http.get(authorize_url).send().await.unwrap();
        assert!(resp.status().is_redirection());
        location(&resp)
    }

    async fn finish(&self, callback: &str, cookies: &[(&str, &str)]) -> Outcome {
        let header: Vec<String> = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut req = self.http.get(callback);
        if !header.is_empty() {
            req = req.header(COOKIE, header.join("; "));
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        let set = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(
            set.iter()
                .any(|c| c.starts_with("fa_login=;") && c.contains("Max-Age=0")),
            "login cookie cleared: {set:?}"
        );
        let to = location(&resp);
        match cookie(&resp, "fa_session") {
            Some(s) => {
                assert_eq!(to, "/");
                Outcome::Session(s)
            }
            None => Outcome::Refused(
                to.strip_prefix("/?login_error=")
                    .unwrap_or_else(|| panic!("unexpected redirect {to}"))
                    .to_owned(),
            ),
        }
    }

    async fn sign_in(&self, user: User) -> Outcome {
        *self.idp.user.lock().unwrap() = user;
        let (authorize_url, login) = self.start().await;
        let callback = self.authorize(&authorize_url).await;
        self.finish(&callback, &[("fa_login", &login)]).await
    }

    async fn me(&self, session: &str) -> reqwest::Response {
        self.http
            .get(self.url("/api/me"))
            .header(COOKIE, format!("fa_session={session}"))
            .send()
            .await
            .unwrap()
    }

    fn advance_days(&self, days: i64) {
        self.offset.fetch_add(days * 86_400, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn allow_listed_member_signs_in_and_out() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;

    let session = env.sign_in(PARENT).await.session();

    let me = env.me(&session).await;
    assert_eq!(me.status(), StatusCode::OK);
    assert_eq!(
        me.headers().get("cache-control").unwrap(),
        "no-store",
        "API answers are never cached"
    );
    let body: serde_json::Value = me.json().await.unwrap();
    assert_eq!(body["member"]["id"], "m_parent1");
    assert_eq!(
        body["member"]["role"],
        serde_json::to_value(Role::Admin).unwrap()
    );
    assert_eq!(
        body["member"]["mode"],
        serde_json::to_value(Mode::Standard).unwrap()
    );
    let csrf = body["csrf_token"].as_str().unwrap().to_owned();
    assert_eq!(csrf.len(), 43);

    let member = env
        .store
        .members()
        .get(&MemberId::parse("m_parent1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(member.google_subject.as_deref(), Some(PARENT.sub));

    // Sign-out needs the same origin and the session's token.
    let logout = |origin: Option<&str>, token: Option<&str>| {
        let mut req = env
            .http
            .post(env.url("/auth/logout"))
            .header(COOKIE, format!("fa_session={session}"));
        if let Some(o) = origin {
            req = req.header(ORIGIN, o);
        }
        if let Some(t) = token {
            req = req.header("x-csrf-token", t);
        }
        req.send()
    };
    let r = logout(None, Some(&csrf)).await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "no origin information");
    let r = logout(Some("https://evil.example"), Some(&csrf))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "foreign origin");
    let r = logout(Some(&env.base), None).await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "missing token");
    let r = logout(Some(&env.base), Some("wrong")).await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "wrong token");
    assert_eq!(
        env.me(&session).await.status(),
        StatusCode::OK,
        "still signed in"
    );

    let r = logout(Some(&env.base), Some(&csrf)).await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        r.headers().get("clear-site-data").unwrap(),
        "\"cache\", \"storage\""
    );
    assert_eq!(cookie(&r, "fa_session").as_deref(), Some(""));
    assert_eq!(env.me(&session).await.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn second_sign_in_reuses_binding_and_replaces_the_session() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;
    let first = env.sign_in(PARENT).await.session();

    *env.idp.user.lock().unwrap() = PARENT;
    let (authorize_url, login) = env.start().await;
    let callback = env.authorize(&authorize_url).await;
    let second = env
        .finish(&callback, &[("fa_login", &login), ("fa_session", &first)])
        .await
        .session();
    assert_ne!(first, second);
    assert_eq!(env.me(&first).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(env.me(&second).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn email_not_on_the_allow_list_is_refused() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;
    let stranger = User {
        sub: "google-sub-stranger",
        email: "stranger@example.org",
        verified: true,
    };
    assert_eq!(
        env.sign_in(stranger).await,
        Outcome::Refused("not_allowed".into())
    );
    assert_eq!(
        env.store
            .members()
            .by_google_subject(stranger.sub)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn unverified_email_is_refused() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;
    let unverified = User {
        verified: false,
        ..PARENT
    };
    assert_eq!(
        env.sign_in(unverified).await,
        Outcome::Refused("failed".into())
    );
}

#[tokio::test]
async fn tampered_id_tokens_are_refused() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;
    for tamper in [
        Tamper::WrongNonce,
        Tamper::WrongAudience,
        Tamper::WrongIssuer,
        Tamper::OtherKey,
        Tamper::Expired,
        Tamper::NoKeyId,
    ] {
        *env.idp.tamper.lock().unwrap() = tamper;
        assert_eq!(
            env.sign_in(PARENT).await,
            Outcome::Refused("failed".into()),
            "{tamper:?}"
        );
    }
    *env.idp.tamper.lock().unwrap() = Tamper::None;
    env.sign_in(PARENT).await.session();
}

#[tokio::test]
async fn a_different_google_account_with_the_same_email_is_refused() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;
    env.sign_in(PARENT).await.session();
    let recycled = User {
        sub: "google-sub-new-owner",
        ..PARENT
    };
    assert_eq!(
        env.sign_in(recycled).await,
        Outcome::Refused("not_allowed".into())
    );
}

#[tokio::test]
async fn callback_must_match_the_browser_and_is_single_use() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;

    // Another browser (no login cookie) cannot complete this sign-in.
    let (authorize_url, login) = env.start().await;
    let callback = env.authorize(&authorize_url).await;
    assert_eq!(
        env.finish(&callback, &[]).await,
        Outcome::Refused("expired".into())
    );
    // A login cookie from a different attempt does not match.
    let (_, other_login) = env.start().await;
    assert_eq!(
        env.finish(&callback, &[("fa_login", &other_login)]).await,
        Outcome::Refused("failed".into())
    );
    // The right browser succeeds once; a replay finds nothing pending.
    env.finish(&callback, &[("fa_login", &login)])
        .await
        .session();
    assert_eq!(
        env.finish(&callback, &[("fa_login", &login)]).await,
        Outcome::Refused("expired".into())
    );

    // The provider reporting an error (user pressed cancel).
    let (_, login) = env.start().await;
    let cancelled = env.url("/auth/google/callback?error=access_denied&state=x");
    assert_eq!(
        env.finish(&cancelled, &[("fa_login", &login)]).await,
        Outcome::Refused("cancelled".into())
    );
}

#[tokio::test]
async fn sessions_slide_and_expire_on_the_server() {
    let env = env(Options::default()).await;
    env.add_member("m_parent1", "parent.one@example.org", Role::Admin)
        .await;
    let session = env.sign_in(PARENT).await.session();
    env.advance_days(20);
    assert_eq!(
        env.me(&session).await.status(),
        StatusCode::OK,
        "use extends it"
    );
    env.advance_days(20);
    assert_eq!(
        env.me(&session).await.status(),
        StatusCode::OK,
        "40 days, still in use"
    );
    env.advance_days(31);
    assert_eq!(
        env.me(&session).await.status(),
        StatusCode::UNAUTHORIZED,
        "idle too long"
    );
}

#[tokio::test]
async fn login_routes_are_rate_limited() {
    let env = env(Options {
        limits: LoginLimits {
            per_client: 3,
            global: 100,
            window: std::time::Duration::from_secs(3600),
        },
        ..Options::default()
    })
    .await;
    for _ in 0..3 {
        env.start().await;
    }
    let resp = env
        .http
        .get(env.url("/auth/google/start"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let resp = env
        .http
        .get(env.url("/auth/google/callback?code=c&state=s"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    // Other routes are not limited.
    let resp = env.http.get(env.url("/api/health")).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn sign_in_off_without_google_settings() {
    let env = env(Options {
        google: false,
        ..Options::default()
    })
    .await;
    let resp = env
        .http
        .get(env.url("/auth/google/start"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "sign_in_not_configured");
}

#[tokio::test]
async fn serves_the_web_app_health_and_api_errors() {
    let env = env(Options::default()).await;
    let get = |path: &str| env.http.get(env.url(path)).send();

    let home = get("/").await.unwrap();
    assert_eq!(home.status(), StatusCode::OK);
    assert_eq!(
        home.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(home.headers().get("x-frame-options").unwrap(), "DENY");
    assert!(home.text().await.unwrap().contains("<title>home</title>"));

    let deep = get("/settings/members").await.unwrap();
    assert_eq!(
        deep.status(),
        StatusCode::OK,
        "client-side route gets the shell"
    );
    assert!(deep.text().await.unwrap().contains("<title>shell</title>"));

    let health = get("/api/health").await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(
        health.json::<serde_json::Value>().await.unwrap()["status"],
        "ok"
    );

    let missing = get("/api/does-not-exist").await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        missing.json::<serde_json::Value>().await.unwrap()["error"],
        "not_found"
    );

    let anonymous = get("/api/me").await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let bogus = env.me("not-a-real-session").await;
    assert_eq!(bogus.status(), StatusCode::UNAUTHORIZED);

    // State-changing requests from another site are refused before routing.
    let forged = env
        .http
        .post(env.url("/api/anything"))
        .header(ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);
}
