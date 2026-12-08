//! The AI budget in the server (WP-4.3): the admin routes (non-admins see
//! nothing), the System screen's `ai_spend`, and the 80% and 100% notices to
//! admins. No plugin is installed: the budget needs only the gateway.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use fa_core::{MemberId, Mode, PluginId, Role};
use fa_gateway::{
    Budget, BudgetConfig, CallKind, Gateway, Guard, Pricing, Providers, Step, Tuning, Usage,
};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, ServerConfig, router};
use fa_store::{MasterKey, NewMember, NewSession, Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

const PACK: &str = include_str!("../../fa-gateway/data/pricing.json");

fn t(s: &str) -> chrono::DateTime<chrono::FixedOffset> {
    chrono::DateTime::parse_from_rfc3339(s).unwrap()
}

/// A model server that only needs a name, so the gateway has a hosted step.
struct Named;

impl fa_gateway::Provider for Named {
    fn name(&self) -> &'static str {
        "anthropic"
    }
    fn model(&self) -> &str {
        "claude-sonnet-5-5"
    }
}

struct Env {
    base: String,
    store: Store,
    gateway: Gateway,
    http: reqwest::Client,
    _data: tempfile::TempDir,
    _web: tempfile::TempDir,
}

struct Who {
    cookie: String,
    csrf: String,
}

impl Env {
    async fn session(&self, id: &str, google: bool) -> Who {
        let now = t("2027-01-04T09:00:00Z");
        let (token, _) = self
            .store
            .sessions()
            .create(
                NewSession {
                    member_id: MemberId::parse(id).unwrap(),
                    expires_at: now + chrono::Duration::days(30),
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

    async fn put(&self, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
        let resp = self
            .http
            .put(format!("{}{path}", self.base))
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

    /// The titles in a member's inbox.
    async fn inbox(&self, id: &str) -> Vec<String> {
        let items = self
            .store
            .notifications()
            .list(&MemberId::parse(id).unwrap(), false, None, 50)
            .await
            .unwrap();
        items
            .iter()
            .map(|i| {
                let c: Value = serde_json::from_str(&i.content).unwrap();
                c["title"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    async fn spend(&self, plugin: &str, input_tokens: u64) {
        self.gateway
            .budget()
            .record(
                Step::Cloud,
                &PluginId::parse(plugin).unwrap(),
                CallKind::Generate,
                "claude-sonnet-5-5",
                &Usage {
                    input_tokens,
                    ..Usage::default()
                },
            )
            .await;
    }
}

async fn env(reviewed: bool) -> Env {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(web.path().join("200.html"), "<!doctype html>").unwrap();
    let store = Store::open_in_memory(&MasterKey::from_bytes([8; 32]))
        .await
        .unwrap();
    let start = t("2027-01-04T09:00:00Z");
    for (id, role) in [("m_admin", Role::Admin), ("m_adult", Role::Adult)] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                start,
            )
            .await
            .unwrap();
    }
    let now = Arc::new(Mutex::new(start));
    let clock: Clock = {
        let now = now.clone();
        Arc::new(move || *now.lock().unwrap())
    };
    let pack = if reviewed {
        PACK.replace("\"reviewer\": null", "\"reviewer\": \"Test Reviewer\"")
    } else {
        PACK.to_owned()
    };
    let budget = Budget::with_store(
        store.clone(),
        clock.clone(),
        BudgetConfig {
            pricing: Pricing::parse(&pack).unwrap(),
            ..BudgetConfig::default()
        },
    );
    let gateway = Gateway::with_providers(
        store.clone(),
        clock.clone(),
        Providers {
            cloud: Some(Arc::new(Named)),
            ..Providers::default()
        },
        Guard::new(),
        budget.clone(),
        Tuning::default(),
    );
    let plugins = Plugins::open_with_clock(store.clone(), data.path(), "UTC", clock.clone())
        .await
        .unwrap();
    plugins.attach_gateway(gateway.clone());

    // Notices go to the admins' inbox through a real notifier.
    let notifier = fa_notify::Notifier::new(
        store.clone(),
        fa_notify::Config::new(chrono_tz::Tz::UTC, "http://localhost"),
        clock.clone(),
    );
    budget.set_notices(Arc::new(fa_server::budget_api::BudgetAlerts(notifier)));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    config.data_dir = data.path().to_owned();
    let state = AppState::new(store.clone(), config, clock).unwrap();
    state.set_plugins(plugins);
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Env {
        base,
        store,
        gateway,
        http: reqwest::Client::new(),
        _data: data,
        _web: web,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_admins_see_or_change_the_budget() {
    let env = env(true).await;
    let adult = env.session("m_adult", true).await;
    let admin_pin = env.session("m_admin", false).await;
    let admin = env.session("m_admin", true).await;

    // A non-admin gets 404, as if there were no such routes.
    assert_eq!(
        env.get(&adult, "/api/admin/ai/budget").await.0,
        StatusCode::NOT_FOUND
    );
    let (status, _) = env
        .put(&adult, "/api/admin/ai/budget", json!({"family_usd": 100}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An admin on a PIN session may look but not change.
    assert_eq!(
        env.get(&admin_pin, "/api/admin/ai/budget").await.0,
        StatusCode::OK
    );
    let (status, body) = env
        .put(
            &admin_pin,
            "/api/admin/ai/budget",
            json!({"family_usd": 100}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "google_sign_in_required");

    // Nothing changed.
    let (_, b) = env.get(&admin, "/api/admin/ai/budget").await;
    assert_eq!(b["caps"]["family_usd"], 20.0);
    assert_eq!(b["caps"]["research_usd"], 8.0);
    assert_eq!(b["caps"]["research_daily_limit"], 10);
    assert_eq!(b["state"], "ok");
    assert_eq!(b["month"], "2027-01");
    assert_eq!(b["pricing"]["state"], "reviewed");
    assert_eq!(b["hosted"], json!({"available": true, "reason": null}));
    assert_eq!(
        b["steps"],
        json!([{"step": "cloud", "model": "claude-sonnet-5-5", "priced": true}])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_edits_the_caps_and_bad_edits_are_refused() {
    let env = env(true).await;
    let admin = env.session("m_admin", true).await;
    let (status, b) = env
        .put(
            &admin,
            "/api/admin/ai/budget",
            json!({
                "family_usd": 30,
                "research_usd": 10.5,
                "research_daily_limit": 4,
                "plugins": {"gifts": 2.25}
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{b}");
    assert_eq!(b["caps"]["family_usd"], 30.0);
    assert_eq!(b["caps"]["research_usd"], 10.5);
    assert_eq!(b["caps"]["research_daily_limit"], 4);
    assert_eq!(b["caps"]["plugins"], json!({"gifts": 2.25}));
    assert_eq!(b["defaults"]["family_usd"], 20.0);

    for bad in [
        json!({"research_usd": 31}),
        json!({"family_usd": -1}),
        json!({"family_usd": 1_000_000}),
        json!({"plugins": {"gifts": 31}}),
        json!({"plugins": {"Not A Plugin": 1}}),
        json!({"research_daily_limit": 100_000}),
    ] {
        let (status, body) = env.put(&admin, "/api/admin/ai/budget", bad.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(body["error"], "invalid");
    }
    // An unknown field is refused, not ignored.
    let (status, _) = env
        .put(&admin, "/api/admin/ai/budget", json!({"family": 5}))
        .await;
    assert!(status.is_client_error());
    let (_, b) = env.get(&admin, "/api/admin/ai/budget").await;
    assert_eq!(
        b["caps"]["family_usd"], 30.0,
        "refused edits changed nothing"
    );

    // The new cap is the one the budget enforces.
    env.spend("gifts", 20_000_000).await; // $40 of Sonnet input
    let (_, b) = env.get(&admin, "/api/admin/ai/budget").await;
    assert_eq!(b["state"], "stopped");
    assert_eq!(b["hosted"]["reason"], "monthly_cap");
    assert_eq!(b["spent"]["total_usd"], 40.0);
    assert_eq!(b["spent"]["by_plugin"][0]["plugin"], "gifts");
    let (_, s) = env.get(&admin, "/api/admin/system").await;
    assert_eq!(s["ai_spend"]["state"], "unavailable");
    assert_eq!(s["ai_spend"]["reason"], "monthly_cap");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreviewed_pack_is_said_on_both_screens() {
    let env = env(false).await;
    let admin = env.session("m_admin", true).await;
    let (_, b) = env.get(&admin, "/api/admin/ai/budget").await;
    assert_eq!(b["pricing"]["state"], "unreviewed");
    assert!(b["pricing"]["reviewer"].is_null());
    assert_eq!(b["pricing"]["checked_on"], "2026-12-08");
    assert_eq!(b["hosted"]["available"], false);
    assert_eq!(b["hosted"]["reason"], "pricing_unreviewed");
    let (_, s) = env.get(&admin, "/api/admin/system").await;
    assert_eq!(s["ai_spend"]["state"], "unavailable");
    assert_eq!(s["ai_spend"]["reason"], "pricing_unreviewed");
    assert_eq!(s["ai_spend"]["pricing"], "unreviewed");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_screen_shows_the_month() {
    let env = env(true).await;
    let admin = env.session("m_admin", true).await;
    env.spend("gifts", 3_000_000).await; // $6 of $20
    let (_, s) = env.get(&admin, "/api/admin/system").await;
    let spend = &s["ai_spend"];
    assert_eq!(spend["state"], "ok");
    assert_eq!(spend["spent_usd"], 6.0);
    assert_eq!(spend["cap_usd"], 20.0);
    assert_eq!(spend["percent"], 30);
    assert_eq!(spend["summary"], "$6.00 of $20.00");
}

#[tokio::test(flavor = "multi_thread")]
async fn admins_are_told_once_at_eighty_percent_and_once_at_the_limit() {
    let env = env(true).await;
    env.spend("gifts", 7_000_000).await; // $14
    assert!(env.inbox("m_admin").await.is_empty());
    env.spend("gifts", 2_000_000).await; // $18: 90%
    env.spend("trips", 500_000).await; // $19
    assert_eq!(env.inbox("m_admin").await, ["AI budget: 80% used"]);
    env.spend("gifts", 500_000).await; // $20: the limit
    env.spend("gifts", 10).await;
    assert_eq!(
        env.inbox("m_admin").await,
        ["AI budget: limit reached", "AI budget: 80% used"]
    );
    // Only admins are told, and the text holds amounts, not plugins.
    assert!(env.inbox("m_adult").await.is_empty());
    let items = env
        .store
        .notifications()
        .list(&MemberId::parse("m_admin").unwrap(), false, None, 10)
        .await
        .unwrap();
    for i in &items {
        assert_eq!(i.data_class, fa_core::DataClass::Public);
        assert!(!i.content.contains("gifts") && !i.content.contains("trips"));
    }
}
